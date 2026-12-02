//! MIRROR mode on the guest side (see `terobit_v1_abi::ecs::mirror`).
//!
//! Each mirrored query owns a [`Store`]: the header the host reads, the
//! handle column, one data column per term and a dirty bitset per Write term.
//! Stores live in a thread local for the life of the module, boxed so the
//! header never moves. Columns only move in the reserve export, which the
//! host calls during a sync, and which refuses while a [`Mirror`] is alive.

use core::{cell::RefCell, fmt, marker::PhantomData, ptr::NonNull};

/// a Write column split for writing: its index, data words, dirty bitset
/// words, and row count
type WritableColumn<'a> = (usize, &'a mut [u32], &'a mut [u64], usize);

use terobit_v1_abi::{
    ecs::{
        direct::{QueryTerm as AbiTerm, ACCESS_WRITE},
        mirror::{
            component_size, dirty_words, MIRROR_BAD_HEADER, MIRROR_BUSY, MIRROR_FLAG_RESYNCED,
            MIRROR_HEADER_LEN, MIRROR_NO_ROW, MIRROR_RESERVE_FAILED, MIRROR_TOO_MANY_BYTES,
            MIRROR_TOO_MANY_ROWS,
        },
    },
    handles::Handle,
};

use super::{encode_terms, host, query_id, Query, QueryError, QueryFilter};
use crate::ecs::{components::Component, Entity};

/// Word index of each header field; see the ABI's header table.
mod word {
    pub const CAPACITY: usize = 0;
    pub const HANDLES: usize = 1;
    pub const TERM_COUNT: usize = 2;
    pub const BUSY: usize = 3;
    pub const LEN: usize = 4;
    pub const SYNC_CODE: usize = 5;
    pub const FLAGS: usize = 6;
    pub const ADDED: usize = 7;
    pub const REMOVED: usize = 8;
    pub const WRITEBACK_CODE: usize = 9;
    pub const WRITTEN: usize = 10;
    pub const REJECTED: usize = 11;
    pub const FIRST_BAD_ROW: usize = 12;
    pub const COLUMNS: usize = 13;
}

const _: () = assert!(word::COLUMNS * 4 == MIRROR_HEADER_LEN);

/// One term's column.
struct Column {
    id: u32,
    access: u32,
    /// `u32` words per row; every component is a whole number of them.
    words: usize,
    data: Vec<u32>,
    /// Only for Write terms.
    dirty: Vec<u64>,
}

/// One mirrored query's memory.
struct Store {
    header: Box<[u32]>,
    handles: Vec<Handle>,
    columns: Vec<Column>,
    /// The host accepted the mirror.
    registered: bool,
    /// A [`Mirror`] is alive.
    borrowed: bool,
}

impl Store {
    /// A store for `terms`, or `None` if one names a component this SDK
    /// doesn't know the size of.
    fn new(terms: &[AbiTerm]) -> Option<Self> {
        let mut columns = Vec::with_capacity(terms.len());
        for term in terms {
            let size = component_size(term.component)?;
            if size % 4 != 0 {
                return None;
            }
            columns.push(Column {
                id: term.component,
                access: term.access,
                words: size / 4,
                data: Vec::new(),
                dirty: Vec::new(),
            });
        }
        let mut store = Self {
            header: vec![0; word::COLUMNS + 2 * terms.len()].into_boxed_slice(),
            handles: Vec::new(),
            columns,
            registered: false,
            borrowed: false,
        };
        store.set_word(word::TERM_COUNT, crate::abi::u32_of(terms.len()));
        store.set_word(word::FIRST_BAD_ROW, MIRROR_NO_ROW);
        store.publish();
        Some(store)
    }

    const fn capacity(&self) -> usize {
        self.handles.len()
    }

    /// Sets header word `at`. The header is sized for every word its
    /// terms need, so `at` is always in range.
    fn set_word(&mut self, at: usize, value: u32) {
        if let Some(slot) = self.header.get_mut(at) {
            *slot = value;
        }
    }

    /// Writes capacity and every pointer into the header.
    fn publish(&mut self) {
        self.set_word(word::CAPACITY, crate::abi::u32_of(self.capacity()));
        self.set_word(word::HANDLES, crate::abi::addr_u32(self.handles.as_ptr()));
        for i in 0..self.columns.len() {
            let Some(column) = self.columns.get(i) else {
                continue;
            };
            let data = crate::abi::addr_u32(column.data.as_ptr());
            let dirty = if column.access == ACCESS_WRITE {
                crate::abi::addr_u32(column.dirty.as_ptr())
            } else {
                0
            };
            let at = word::COLUMNS + 2 * i;
            self.set_word(at, data);
            self.set_word(at + 1, dirty);
        }
    }

    /// Grows every column to hold at least `rows` rows. Fails, changing
    /// nothing, while borrowed or if memory runs out.
    fn grow(&mut self, rows: usize) -> bool {
        if self.borrowed {
            return false;
        }
        if rows <= self.capacity() {
            return true;
        }
        let capacity = rows.max(self.capacity().saturating_mul(2)).max(16);
        let extra = capacity - self.capacity();
        // reserve everything first, so a failure leaves the header as it was
        if self.handles.try_reserve_exact(extra).is_err() {
            return false;
        }
        for column in &mut self.columns {
            let data = capacity * column.words - column.data.len();
            if column.data.try_reserve_exact(data).is_err() {
                return false;
            }
            if column.access == ACCESS_WRITE {
                let words = dirty_words(capacity) - column.dirty.len();
                if column.dirty.try_reserve_exact(words).is_err() {
                    return false;
                }
            }
        }
        self.handles.resize(capacity, Handle::default());
        for column in &mut self.columns {
            column.data.resize(capacity * column.words, 0);
            if column.access == ACCESS_WRITE {
                column.dirty.resize(dirty_words(capacity), 0);
            }
        }
        self.publish();
        true
    }

    /// A field the host writes. Read volatile: it changes during host calls.
    fn host(&self, at: usize) -> u32 {
        self.header
            .get(at)
            .map_or(0, |field| unsafe { core::ptr::read_volatile(field) })
    }

    fn set_busy(&mut self, busy: bool) {
        self.borrowed = busy;
        if let Some(field) = self.header.get_mut(word::BUSY) {
            // SAFETY: in bounds, and the host reads it during host calls
            unsafe { core::ptr::write_volatile(field, u32::from(busy)) };
        }
    }

    /// Rows the host says are valid, never more than every column holds.
    fn len(&self) -> usize {
        (self.host(word::LEN) as usize).min(self.capacity())
    }
}

thread_local! {
    /// Stores by query id. Boxed so a store, and its header, never move.
    static STORES: RefCell<Vec<Option<Box<Store>>>> = const { RefCell::new(Vec::new()) };
}

/// `Ok` for `0`, the error otherwise.
const fn result(code: i32) -> Result<(), QueryError> {
    match code {
        0 => Ok(()),
        code => Err(QueryError::from_code(code)),
    }
}

/// Codes after which the host keeps the query mirrored.
const fn stays_mirrored(code: i32) -> bool {
    matches!(
        code,
        0 | MIRROR_BAD_HEADER
            | MIRROR_TOO_MANY_ROWS
            | MIRROR_TOO_MANY_BYTES
            | MIRROR_RESERVE_FAILED
            | MIRROR_BUSY
    )
}

/// The rows of `F` copied into this module's memory, read and written
/// without host calls. See `terobit_v1_abi::ecs::mirror`.
///
/// ```rust,ignore
/// let mut cubes = Mirror::<(Read<Mesh>, Write<Transform>)>::open()?;
/// for t in cubes.iter_mut::<Transform>()? {
///     t.translation[1] += 0.1;
/// }
/// ```
///
/// The host updates the rows before every stage and after
/// [`Commands::flush`](crate::ecs::Commands::flush), and writes Write
/// components back after the stage. Only rows handed out mutably (by
/// [`get_mut`](Self::get_mut) or [`iter_mut`](Self::iter_mut)) are written
/// back; there is no way to change a row without marking it.
///
/// Rows are not stable across stages: rows that stopped matching are
/// swap-removed and new ones appended. Use [`handles`](Self::handles) for
/// identity.
///
/// Get a `Mirror` each stage and drop it before the stage returns. While one
/// is alive it is busy: another `Mirror` of the same query fails with
/// [`QueryError::Busy`], and a flush skips it.
pub struct Mirror<F: QueryFilter> {
    store: NonNull<Store>,
    _filter: PhantomData<F>,
}

impl<F: QueryFilter> fmt::Debug for Mirror<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mirror").field("len", &self.len()).finish()
    }
}

impl<F: QueryFilter + 'static> Mirror<F> {
    /// The mirror of `F`. The first call registers `F`, lays out its columns
    /// and has the host fill them; later calls only borrow them.
    ///
    /// Fails if the host rejected the mirror, or with [`QueryError::Busy`] if
    /// another `Mirror` of the same query is alive. A mirror whose last sync
    /// failed is still returned, empty; see [`status`](Self::status).
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn open() -> Result<Self, QueryError> {
        let id = query_id::<F>()?;
        let index = usize::try_from(id).map_err(|_| QueryError::UnknownQuery)?;
        let mut store = STORES.with_borrow_mut(|stores| {
            if stores.len() <= index {
                stores.resize_with(index + 1, || None);
            }
            let slot = stores.get_mut(index).ok_or(QueryError::UnknownQuery)?;
            if slot.is_none() {
                let terms = encode_terms(F::TERMS);
                *slot = Some(Box::new(
                    Store::new(&terms).ok_or(QueryError::UnknownComponent)?,
                ));
            }
            match slot.as_mut() {
                Some(store) if store.borrowed => Err(QueryError::Busy),
                Some(store) => Ok(NonNull::from(&mut **store)),
                None => Err(QueryError::NotRegistered),
            }
        })?;

        // SAFETY: the store is boxed in `STORES` and never dropped, and no
        // reference to it is alive: `STORES` isn't borrowed here
        if !unsafe { store.as_ref() }.registered {
            let header = unsafe { store.as_ref() }.header.as_ptr();
            let header = crate::abi::addr_u32(header).cast_signed();
            let code = host::mirror_register(id, header);
            // SAFETY: as above; the host's reserve call has returned
            let store = unsafe { store.as_mut() };
            store.registered = stays_mirrored(code);
            if !store.registered {
                return Err(QueryError::from_code(code));
            }
        }
        // SAFETY: as above
        unsafe { store.as_mut() }.set_busy(true);
        Ok(Self {
            store,
            _filter: PhantomData,
        })
    }
}

impl<F: QueryFilter + 'static> Query<F> {
    /// Switches to MIRROR mode: the same as [`Mirror::open`]. Prefer calling
    /// that directly, which skips binding a DIRECT view first.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn mirror(self) -> Result<Mirror<F>, QueryError> {
        Mirror::open()
    }
}

/// How the host's last sync and writeback of a mirror went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MirrorStatus {
    /// The last sync; on an error the mirror is empty until one succeeds.
    pub sync: Result<(), QueryError>,
    /// The last writeback: an error if it didn't run, or why its first bad
    /// row was rejected.
    pub writeback: Result<(), QueryError>,
    /// Dirty rows applied by the last writeback, summed over Write columns.
    pub written: u32,
    /// Dirty rows the last writeback rejected.
    pub rejected: u32,
    /// The first rejected row, if any.
    pub first_bad_row: Option<u32>,
}

/// What the last sync changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MirrorChanges {
    /// Rows appended at the end.
    pub added: u32,
    /// Rows swap-removed.
    pub removed: u32,
    /// Every row was rewritten, so any row may have moved.
    pub resynced: bool,
}

impl<F: QueryFilter> Mirror<F> {
    const fn store(&self) -> &Store {
        // SAFETY: the store lives for the life of the module, and this
        // `Mirror` is its only borrower while alive (`borrowed`)
        unsafe { self.store.as_ref() }
    }

    const fn store_mut(&mut self) -> &mut Store {
        // SAFETY: as in `store`, and `&mut self` makes this the only borrow
        unsafe { self.store.as_mut() }
    }

    /// Number of rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.store().len()
    }

    /// whether there are no rows
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The entity in each row; the identity of a row.
    #[must_use]
    pub fn handles(&self) -> &[Entity] {
        let store = self.store();
        let handles = store.handles.get(..store.len()).unwrap_or_default();
        // SAFETY: `Entity` is a `repr(transparent)` `Handle`
        unsafe { core::slice::from_raw_parts(handles.as_ptr().cast::<Entity>(), handles.len()) }
    }

    /// The entity in `row`.
    #[must_use]
    pub fn entity(&self, row: usize) -> Option<Entity> {
        self.handles().get(row).copied()
    }

    fn column(&self, id: u32) -> Result<(usize, &Column), QueryError> {
        self.store()
            .columns
            .iter()
            .enumerate()
            .find(|(_, c)| c.id == id)
            .ok_or(QueryError::NotInQuery)
    }

    /// Every row's `C`, for any term of the query (With, Read or Write).
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn read<C: Component + bytemuck::Pod>(&self) -> Result<&[C], QueryError> {
        let len = self.len();
        let (_, column) = self.column(C::ID)?;
        let words = column
            .data
            .get(..len * column.words)
            .ok_or(QueryError::BadLength)?;
        bytemuck::try_cast_slice(words).map_err(|_| QueryError::BadLength)
    }

    /// `row`'s `C`.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn get<C: Component + bytemuck::Pod>(&self, row: usize) -> Result<&C, QueryError> {
        self.read::<C>()?.get(row).ok_or(QueryError::RowOutOfRange)
    }

    /// A Write column and its dirty bitset, split.
    fn writable(&mut self, id: u32) -> Result<WritableColumn<'_>, QueryError> {
        let len = self.len();
        let (index, column) = self.column(id)?;
        if column.access != ACCESS_WRITE {
            return Err(QueryError::NotWritable);
        }
        let column = self
            .store_mut()
            .columns
            .get_mut(index)
            .ok_or(QueryError::UnknownComponent)?;
        let words = column.words;
        let data = column
            .data
            .get_mut(..len * words)
            .ok_or(QueryError::BadLength)?;
        Ok((len, data, &mut column.dirty, words))
    }

    /// `row`'s `C`, marked dirty so the host writes it back. Needs `Write<C>`
    /// in the query.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn get_mut<C: Component + bytemuck::Pod>(
        &mut self,
        row: usize,
    ) -> Result<&mut C, QueryError> {
        let (len, data, dirty, words) = self.writable(C::ID)?;
        if row >= len {
            return Err(QueryError::RowOutOfRange);
        }
        let value = data
            .get_mut(row * words..(row + 1) * words)
            .ok_or(QueryError::RowOutOfRange)?;
        let value: &mut [C] =
            bytemuck::try_cast_slice_mut(value).map_err(|_| QueryError::BadLength)?;
        mark(dirty, row);
        value.first_mut().ok_or(QueryError::BadLength)
    }

    /// Every row's `C`, each marked dirty as it is handed out. Needs
    /// `Write<C>` in the query.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] if `C` isn't a `Write` term of the query.
    #[allow(
        clippy::iter_not_returning_iterator,
        reason = "public SDK API; the iterator is behind a Result for the access check"
    )]
    pub fn iter_mut<C: Component + bytemuck::Pod>(
        &mut self,
    ) -> Result<impl Iterator<Item = &mut C> + '_, QueryError> {
        let (_, data, dirty, _) = self.writable(C::ID)?;
        let values: &mut [C] =
            bytemuck::try_cast_slice_mut(data).map_err(|_| QueryError::BadLength)?;
        Ok(values.iter_mut().enumerate().map(move |(row, value)| {
            mark(dirty, row);
            value
        }))
    }

    /// How the last sync and writeback went.
    #[must_use]
    pub fn status(&self) -> MirrorStatus {
        let store = self.store();
        let first = store.host(word::FIRST_BAD_ROW);
        MirrorStatus {
            sync: result(store.host(word::SYNC_CODE).cast_signed()),
            writeback: result(store.host(word::WRITEBACK_CODE).cast_signed()),
            written: store.host(word::WRITTEN),
            rejected: store.host(word::REJECTED),
            first_bad_row: (first != MIRROR_NO_ROW).then_some(first),
        }
    }

    /// What the last sync changed.
    #[must_use]
    pub fn changes(&self) -> MirrorChanges {
        let store = self.store();
        MirrorChanges {
            added: store.host(word::ADDED),
            removed: store.host(word::REMOVED),
            resynced: store.host(word::FLAGS) & MIRROR_FLAG_RESYNCED != 0,
        }
    }
}

impl<F: QueryFilter> Drop for Mirror<F> {
    fn drop(&mut self) {
        self.store_mut().set_busy(false);
    }
}

fn mark(dirty: &mut [u64], row: usize) {
    if let Some(word) = dirty.get_mut(row / 64) {
        *word |= 1 << (row % 64);
    }
}

// Name matches `terobit_v1_abi::endpoints::MIRROR_RESERVE_ENDPOINT`.
/// grows mirror `query` to hold `rows` rows; called by the host. returns 0, or
/// -1 if it can't
#[unsafe(no_mangle)]
pub extern "C" fn _terobit_v1_mirror_reserve(query: i32, rows: i32) -> i32 {
    let (Ok(query), Ok(rows)) = (usize::try_from(query), usize::try_from(rows)) else {
        return -1;
    };
    STORES.with(|stores| {
        let Ok(mut stores) = stores.try_borrow_mut() else {
            return -1;
        };
        stores
            .get_mut(query)
            .and_then(Option::as_mut)
            .map_or(-1, |store| if store.grow(rows) { 0 } else { -1 })
    })
}

#[cfg(test)]
#[allow(
    clippy::used_underscore_items,
    reason = "tests call the exported wasm entry points directly"
)]
mod tests {
    use terobit_v1_abi::ecs::direct::{ACCESS_READ, ACCESS_WITH};

    use super::*;
    use crate::ecs::{
        components::{Mesh, Transform},
        Read, Write,
    };

    type Cubes = (Read<Mesh>, Write<Transform>);

    /// A registered mirror at `id`, as if the host had accepted it, holding
    /// `rows` rows.
    fn mirror(id: usize, rows: usize) -> Mirror<Cubes> {
        let terms = encode_terms(<Cubes as QueryFilter>::TERMS);
        let Some(mut store) = Store::new(&terms) else {
            panic!("store for known components");
        };
        store.registered = true;
        assert!(store.grow(rows));
        store.header[word::LEN] = crate::abi::u32_of(rows);
        let mut boxed = Box::new(store);
        let ptr = NonNull::from(&mut *boxed);
        STORES.with_borrow_mut(|stores| {
            if stores.len() <= id {
                stores.resize_with(id + 1, || None);
            }
            stores[id] = Some(boxed);
        });
        // SAFETY: just inserted, never dropped
        unsafe { (*ptr.as_ptr()).set_busy(true) };
        Mirror {
            store: ptr,
            _filter: PhantomData,
        }
    }

    #[test]
    fn a_store_publishes_its_layout() {
        let terms = [
            AbiTerm {
                access: ACCESS_WITH,
                component: Mesh::ID,
            },
            AbiTerm {
                access: ACCESS_WRITE,
                component: Transform::ID,
            },
        ];
        let Some(mut store) = Store::new(&terms) else {
            panic!("store for known components");
        };
        assert_eq!(store.header.len(), word::COLUMNS + 4);
        assert_eq!(store.header[word::TERM_COUNT], 2);
        assert!(store.grow(100));
        assert_eq!(store.capacity(), 100);
        assert_eq!(store.header[word::CAPACITY], 100);
        assert_eq!(store.columns[0].data.len(), 100 * 4);
        assert_eq!(store.columns[1].data.len(), 100 * 10);
        assert_eq!(store.columns[0].dirty, [] as [u64; 0]);
        assert_eq!(store.columns[1].dirty.len(), 2);
        assert_eq!(store.header[word::COLUMNS + 1], 0, "With has no bitset");

        // doubling, and refused while borrowed
        assert!(store.grow(101));
        assert_eq!(store.capacity(), 200);
        store.borrowed = true;
        assert!(!store.grow(500));
        assert_eq!(store.capacity(), 200);

        let unknown = [AbiTerm {
            access: ACCESS_READ,
            component: 0xbeef,
        }];
        assert!(Store::new(&unknown).is_none());
    }

    #[test]
    fn get_mut_and_iter_mut_mark_rows_dirty() {
        let mut m = mirror(200, 70);
        assert_eq!(m.len(), 70);
        assert!(m.store().columns[1].dirty.iter().all(|w| *w == 0));

        m.get_mut::<Transform>(3).map(|t| t.scale = [2.0; 3]).ok();
        m.get_mut::<Transform>(65).map(|t| t.scale = [3.0; 3]).ok();
        assert_eq!(m.store().columns[1].dirty, [1 << 3, 1 << 1]);
        assert_eq!(
            m.get::<Transform>(3).map(|t| t.scale),
            Ok(&[2.0; 3]).copied()
        );

        assert_eq!(m.get_mut::<Mesh>(0).err(), Some(QueryError::NotWritable));
        assert_eq!(
            m.get_mut::<Transform>(70).err(),
            Some(QueryError::RowOutOfRange)
        );
        assert_eq!(m.read::<Mesh>().map(<[_]>::len), Ok(70));

        let mut n = 0;
        if let Ok(rows) = m.iter_mut::<Transform>() {
            for t in rows {
                t.translation[0] = 1.0;
                n += 1;
            }
        }
        assert_eq!(n, 70);
        assert_eq!(m.store().columns[1].dirty, [u64::MAX, (1 << 6) - 1]);
    }

    #[test]
    fn a_scribbled_len_is_clamped_and_reserve_refuses_while_busy() {
        let mut m = mirror(201, 10);
        m.store_mut().header[word::LEN] = u32::MAX;
        assert_eq!(m.len(), 16);
        assert_eq!(m.handles().len(), 16);

        assert_eq!(_terobit_v1_mirror_reserve(201, 1_000), -1);
        drop(m);
        assert_eq!(_terobit_v1_mirror_reserve(201, 1_000), 0);
        assert_eq!(_terobit_v1_mirror_reserve(-1, 10), -1);
        assert_eq!(_terobit_v1_mirror_reserve(999, 10), -1);
        assert_eq!(_terobit_v1_mirror_reserve(201, -5), -1);
    }

    #[test]
    fn status_reads_the_host_fields() {
        let mut m = mirror(202, 1);
        let h = &mut m.store_mut().header;
        h[word::SYNC_CODE] = MIRROR_TOO_MANY_ROWS.cast_unsigned();
        h[word::WRITEBACK_CODE] = (-13i32).cast_unsigned();
        h[word::WRITTEN] = 4;
        h[word::REJECTED] = 1;
        h[word::FIRST_BAD_ROW] = 9;
        h[word::ADDED] = 2;
        h[word::FLAGS] = MIRROR_FLAG_RESYNCED;
        assert_eq!(
            m.status(),
            MirrorStatus {
                sync: Err(QueryError::TooManyRows),
                writeback: Err(QueryError::BadComponent),
                written: 4,
                rejected: 1,
                first_bad_row: Some(9),
            }
        );
        assert_eq!(
            m.changes(),
            MirrorChanges {
                added: 2,
                removed: 0,
                resynced: true,
            }
        );
    }
}
