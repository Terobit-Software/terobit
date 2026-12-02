//! Queries over this module's own entities, read and written in DIRECT mode
//! (see `terobit_v1_abi::ecs::direct`).

use core::{
    any::TypeId,
    cell::{Cell, RefCell},
    fmt,
    marker::PhantomData,
};

use terobit_v1_abi::{
    ecs::{
        direct::{
            QueryTerm as AbiTerm, ACCESS_READ, ACCESS_WITH, ACCESS_WRITE, DIRECT_BAD_COMPONENT,
            DIRECT_BAD_LENGTH, DIRECT_BAD_TERM, DIRECT_CONFLICTING_ACCESS,
            DIRECT_DUPLICATE_COMPONENT, DIRECT_NOT_IN_QUERY, DIRECT_NOT_WRITABLE,
            DIRECT_OUT_OF_BOUNDS, DIRECT_RANGE_TOO_LARGE, DIRECT_ROW_GONE, DIRECT_ROW_OUT_OF_RANGE,
            DIRECT_STALE_VIEW, DIRECT_TOO_MANY_QUERIES, DIRECT_UNAVAILABLE,
            DIRECT_UNKNOWN_COMPONENT, DIRECT_UNKNOWN_QUERY, MAX_RANGE_ROWS,
        },
        mirror::{
            MIRROR_BAD_HEADER, MIRROR_BUSY, MIRROR_NOT_REGISTERED, MIRROR_RESERVE_FAILED,
            MIRROR_TOO_MANY_BYTES, MIRROR_TOO_MANY_ROWS,
        },
    },
    handles::{Handle, HANDLE_LEN},
};

use crate::ecs::{
    components::{Component, ComponentId, Components},
    Entity, Read, With, Write,
};

mod host;
mod mirror;
pub use mirror::*;

/// What a query needs from a set of components.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// the entity must have it; it can't be read or written
    With,
    /// the entity must have it; it can be read
    Read,
    /// the entity must have it; it can be read and written
    Write,
}

/// One part of a query filter, e.g. `Write<Mesh>` -> `{ Write, [Mesh::ID] }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Term {
    /// what the query needs from these components
    pub access: Access,
    /// the components' ids
    pub components: &'static [ComponentId],
}

/// A single modifier: `With<T>`, `Read<T>` or `Write<T>`.
pub trait QueryTerm {
    /// the term this modifier adds
    const TERM: Term;
}

impl<T: Components> QueryTerm for With<T> {
    const TERM: Term = Term {
        access: Access::With,
        components: T::IDS,
    };
}

impl<T: Components> QueryTerm for Read<T> {
    const TERM: Term = Term {
        access: Access::Read,
        components: T::IDS,
    };
}

impl<T: Components> QueryTerm for Write<T> {
    const TERM: Term = Term {
        access: Access::Write,
        components: T::IDS,
    };
}

/// One modifier or a tuple of modifiers, e.g. `(With<(Name, Transform)>,
/// Write<Mesh>)`.
pub trait QueryFilter {
    /// every term in the filter
    const TERMS: &'static [Term];
}

impl<T: QueryTerm> QueryFilter for T {
    const TERMS: &'static [Term] = &[T::TERM];
}

macro_rules! impl_query_filter_for_tuple {
    ($($t:ident),+) => {
        impl<$($t: QueryTerm),+> QueryFilter for ($($t,)+) {
            const TERMS: &'static [Term] = &[$($t::TERM),+];
        }
    };
}

impl_query_filter_for_tuple!(A);
impl_query_filter_for_tuple!(A, B);
impl_query_filter_for_tuple!(A, B, C);
impl_query_filter_for_tuple!(A, B, C, D);
impl_query_filter_for_tuple!(A, B, C, D, E);
impl_query_filter_for_tuple!(A, B, C, D, E, F);
impl_query_filter_for_tuple!(A, B, C, D, E, F, G);
impl_query_filter_for_tuple!(A, B, C, D, E, F, G, H);

/// Why a query call failed. See `terobit_v1_abi::ecs::direct` for what each
/// means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryError {
    /// a pointer and length reached outside guest memory
    OutOfBounds,
    /// a length didn't match what the call needs
    BadLength,
    /// a term has an unknown access
    BadTerm,
    /// a component id isn't known
    UnknownComponent,
    /// the filter names the same component twice
    DuplicateComponent,
    /// the filter asks for two accesses to one component
    ConflictingAccess,
    /// the module has registered as many queries as allowed
    TooManyQueries,
    /// the query id was never registered
    UnknownQuery,
    /// The view was bound in an earlier stage, before a flush, or the query
    /// was bound again since. Call [`Query::query`] again.
    StaleView,
    /// the row is past the bound rows
    RowOutOfRange,
    /// the component isn't in the filter
    NotInQuery,
    /// the component's term isn't `Write`
    NotWritable,
    /// a written component value is invalid
    BadComponent,
    /// the row's entity was despawned or lost the component
    RowGone,
    /// the range has more rows than one call may copy
    RangeTooLarge,
    /// the call isn't available in this stage
    Unavailable,
    /// A mirror's header was rejected.
    BadHeader,
    /// A mirror would need more rows than the host allows.
    TooManyRows,
    /// This module's mirrors would need more memory than the host allows.
    TooManyBytes,
    /// A mirror couldn't grow its columns.
    ReserveFailed,
    /// The mirror is already borrowed: another [`Mirror`] of the same query
    /// is alive, or one was alive during a flush.
    Busy,
    /// the mirror isn't registered with the host
    NotRegistered,
    /// A code this SDK doesn't know, from a newer host.
    Other(i32),
}

impl QueryError {
    pub(crate) const fn from_code(code: i32) -> Self {
        match code {
            DIRECT_OUT_OF_BOUNDS => Self::OutOfBounds,
            DIRECT_BAD_LENGTH => Self::BadLength,
            DIRECT_BAD_TERM => Self::BadTerm,
            DIRECT_UNKNOWN_COMPONENT => Self::UnknownComponent,
            DIRECT_DUPLICATE_COMPONENT => Self::DuplicateComponent,
            DIRECT_CONFLICTING_ACCESS => Self::ConflictingAccess,
            DIRECT_TOO_MANY_QUERIES => Self::TooManyQueries,
            DIRECT_UNKNOWN_QUERY => Self::UnknownQuery,
            DIRECT_STALE_VIEW => Self::StaleView,
            DIRECT_ROW_OUT_OF_RANGE => Self::RowOutOfRange,
            DIRECT_NOT_IN_QUERY => Self::NotInQuery,
            DIRECT_NOT_WRITABLE => Self::NotWritable,
            DIRECT_BAD_COMPONENT => Self::BadComponent,
            DIRECT_ROW_GONE => Self::RowGone,
            DIRECT_RANGE_TOO_LARGE => Self::RangeTooLarge,
            DIRECT_UNAVAILABLE => Self::Unavailable,
            MIRROR_BAD_HEADER => Self::BadHeader,
            MIRROR_TOO_MANY_ROWS => Self::TooManyRows,
            MIRROR_TOO_MANY_BYTES => Self::TooManyBytes,
            MIRROR_RESERVE_FAILED => Self::ReserveFailed,
            MIRROR_BUSY => Self::Busy,
            MIRROR_NOT_REGISTERED => Self::NotRegistered,
            code => Self::Other(code),
        }
    }
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "query call failed: {self:?}")
    }
}

impl core::error::Error for QueryError {}

/// `Ok` for a status of 0, the error otherwise.
const fn check(code: i32) -> Result<(), QueryError> {
    match code {
        0 => Ok(()),
        code => Err(QueryError::from_code(code)),
    }
}

/// A row index or count as the host takes it.
fn as_i32(n: usize) -> Result<i32, QueryError> {
    i32::try_from(n).map_err(|_| QueryError::RowOutOfRange)
}

thread_local! {
    /// Query ids registered so far, per filter type.
    static IDS: RefCell<Vec<(TypeId, i32)>> = const { RefCell::new(Vec::new()) };
    /// For each query id, the serial of its newest bind. An older [`Query`]
    /// of the same id is stale.
    static BINDS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static NEXT_SERIAL: Cell<u64> = const { Cell::new(1) };
}

/// `F`'s terms in the ABI encoding, one per component.
#[must_use]
pub fn encode_terms(terms: &[Term]) -> Vec<AbiTerm> {
    terms
        .iter()
        .flat_map(|term| {
            let access = match term.access {
                Access::With => ACCESS_WITH,
                Access::Read => ACCESS_READ,
                Access::Write => ACCESS_WRITE,
            };
            term.components
                .iter()
                .map(move |&component| AbiTerm { access, component })
        })
        .collect()
}

/// `F`'s query id, registering it on first use.
///
/// # Errors
///
/// Returns a [`QueryError`] saying what failed.
pub fn query_id<F: QueryFilter + 'static>() -> Result<i32, QueryError> {
    let key = TypeId::of::<F>();
    if let Some(id) = IDS.with_borrow(|ids| ids.iter().find(|(k, _)| *k == key).map(|e| e.1)) {
        return Ok(id);
    }
    let terms = encode_terms(F::TERMS);
    let bytes: &[u8] = bytemuck::cast_slice(&terms);
    let id = host::query_register(bytes.as_ptr() as i32, crate::abi::i32_of(bytes.len()));
    if id < 0 {
        return Err(QueryError::from_code(id));
    }
    IDS.with_borrow_mut(|ids| ids.push((key, id)));
    Ok(id)
}

/// Records a new bind of `id` and returns its serial.
fn record_bind(id: i32) -> u64 {
    let serial = NEXT_SERIAL.get();
    NEXT_SERIAL.set(serial + 1);
    BINDS.with_borrow_mut(|binds| {
        let index = crate::abi::usize_of(id);
        if binds.len() <= index {
            binds.resize(index + 1, 0);
        }
        if let Some(bind) = binds.get_mut(index) {
            *bind = serial;
        }
    });
    serial
}

/// The entities of this module that match `F`, bound for this stage.
///
/// ```rust,ignore
/// let cubes = Query::<(Read<Mesh>, Write<Transform>)>::query()?;
/// for row in cubes.rows() {
///     let mut t: Transform = row.get()?;
///     t.translation[1] += 0.1;
///     row.set(&t)?;
/// }
/// ```
///
/// Only entities this module spawned are ever rows. Rows are in a stable
/// order within a stage, but the view itself only lasts that stage: it goes
/// stale when the stage returns, on [`Commands::flush`](crate::ecs::Commands::flush),
/// and when the same query is bound again. Each call on a stale view returns
/// [`QueryError::StaleView`]; call [`query`](Self::query) again.
///
/// `get` needs `Read<C>` or `Write<C>` in `F`, `set` needs `Write<C>`.
pub struct Query<F: QueryFilter> {
    id: i32,
    serial: u64,
    len: usize,
    direct: bool,
    _filter: PhantomData<F>,
}

impl<F: QueryFilter> fmt::Debug for Query<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Query")
            .field("id", &self.id)
            .field("len", &self.len)
            .field("direct", &self.direct)
            .finish_non_exhaustive()
    }
}

impl<F: QueryFilter + 'static> Query<F> {
    /// Binds the rows that match `F` now. Registers `F` with the host the
    /// first time any `Query<F>` is used, so nothing needs to happen in
    /// `main`.
    ///
    /// A `Query` is always read in DIRECT mode, whether or not
    /// [`direct`](Self::direct) is called. For MIRROR mode use
    /// [`Mirror::open`] (or [`mirror`](Self::mirror)) instead.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] if the host refuses the filter or the bind.
    #[allow(
        clippy::self_named_constructors,
        reason = "public SDK API: `Query::<F>::query()` reads as intended"
    )]
    pub fn query() -> Result<Self, QueryError> {
        let id = query_id::<F>()?;
        let rows = host::view_bind(id);
        if rows < 0 {
            return Err(QueryError::from_code(rows));
        }
        Ok(Self {
            id,
            serial: record_bind(id),
            len: crate::abi::usize_of(rows),
            direct: false,
            _filter: PhantomData,
        })
    }
}

impl<F: QueryFilter> Query<F> {
    /// Reads this query in DIRECT mode: every `get` and `set` is a host call
    /// on the live component. A `Query` is always DIRECT, so this only makes
    /// that explicit; MIRROR mode is [`Mirror`].
    #[must_use]
    pub const fn direct(mut self) -> Self {
        self.direct = true;
        self
    }

    /// Number of rows.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// whether there are no rows
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Every row, in order.
    pub fn rows(&self) -> impl Iterator<Item = Row<'_, F>> + '_ {
        (0..self.len).map(move |index| Row { query: self, index })
    }

    /// One row, if `index < len()`.
    #[must_use]
    pub fn row(&self, index: usize) -> Option<Row<'_, F>> {
        (index < self.len).then_some(Row { query: self, index })
    }

    /// Fails with [`QueryError::StaleView`] if the query was bound again since.
    fn fresh(&self) -> Result<(), QueryError> {
        let newest = BINDS.with_borrow(|binds| binds.get(crate::abi::usize_of(self.id)).copied());
        if newest == Some(self.serial) {
            Ok(())
        } else {
            Err(QueryError::StaleView)
        }
    }

    /// The entity in `row`.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn entity(&self, row: usize) -> Result<Entity, QueryError> {
        self.fresh()?;
        let mut bytes = [0u8; HANDLE_LEN];
        check(host::row_handle(
            self.id,
            as_i32(row)?,
            bytes.as_mut_ptr() as i32,
        ))?;
        Ok(Entity::from_handle(Handle::from_le_bytes(bytes)))
    }

    /// Reads `C` from `row`.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn get<C: Component + bytemuck::Pod>(&self, row: usize) -> Result<C, QueryError> {
        self.fresh()?;
        let mut value = C::zeroed();
        let bytes = bytemuck::bytes_of_mut(&mut value);
        check(host::get(
            self.id,
            as_i32(row)?,
            C::ID.cast_signed(),
            bytes.as_mut_ptr() as i32,
            crate::abi::i32_of(bytes.len()),
        ))?;
        Ok(value)
    }

    /// Writes `value` as `row`'s `C`. The host checks it as it checks a spawn.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn set<C: Component + bytemuck::Pod>(
        &self,
        row: usize,
        value: &C,
    ) -> Result<(), QueryError> {
        self.fresh()?;
        let bytes = bytemuck::bytes_of(value);
        check(host::set(
            self.id,
            as_i32(row)?,
            C::ID.cast_signed(),
            bytes.as_ptr() as i32,
            crate::abi::i32_of(bytes.len()),
        ))
    }

    /// Reads `C` from rows `first..first + out.len()` into `out`. Split into
    /// host calls of at most `MAX_RANGE_ROWS` rows each; on an error, chunks
    /// before the failing one are already read.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn get_range<C: Component + bytemuck::Pod>(
        &self,
        first: usize,
        out: &mut [C],
    ) -> Result<(), QueryError> {
        self.fresh()?;
        let mut row = first;
        for chunk in out.chunks_mut(MAX_RANGE_ROWS) {
            let count = chunk.len();
            let bytes: &mut [u8] = bytemuck::cast_slice_mut(chunk);
            check(host::get_range(
                self.id,
                C::ID.cast_signed(),
                as_i32(row)?,
                crate::abi::i32_of(count),
                bytes.as_mut_ptr() as i32,
                crate::abi::i32_of(bytes.len()),
            ))?;
            row += count;
        }
        Ok(())
    }

    /// Reads `C` from every row.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn get_all<C: Component + bytemuck::Pod>(&self) -> Result<Vec<C>, QueryError> {
        let mut out = vec![C::zeroed(); self.len];
        self.get_range(0, &mut out)?;
        Ok(out)
    }

    /// Writes `values` as `C` of rows `first..first + values.len()`. Split
    /// into host calls of at most `MAX_RANGE_ROWS` rows each; each call is
    /// all or nothing, but on an error chunks before the failing one are
    /// already written.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn set_range<C: Component + bytemuck::Pod>(
        &self,
        first: usize,
        values: &[C],
    ) -> Result<(), QueryError> {
        self.fresh()?;
        let mut row = first;
        for chunk in values.chunks(MAX_RANGE_ROWS) {
            let bytes: &[u8] = bytemuck::cast_slice(chunk);
            check(host::set_range(
                self.id,
                C::ID.cast_signed(),
                as_i32(row)?,
                crate::abi::i32_of(chunk.len()),
                bytes.as_ptr() as i32,
                crate::abi::i32_of(bytes.len()),
            ))?;
            row += chunk.len();
        }
        Ok(())
    }
}

/// One row of a [`Query`], from [`Query::rows`] or [`Query::row`].
pub struct Row<'q, F: QueryFilter> {
    query: &'q Query<F>,
    index: usize,
}

impl<F: QueryFilter> Row<'_, F> {
    /// The row's index in its query.
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// The entity in this row.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn entity(&self) -> Result<Entity, QueryError> {
        self.query.entity(self.index)
    }

    /// Reads `C`. See [`Query::get`].
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn get<C: Component + bytemuck::Pod>(&self) -> Result<C, QueryError> {
        self.query.get(self.index)
    }

    /// Writes `C`. See [`Query::set`].
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] saying what failed.
    pub fn set<C: Component + bytemuck::Pod>(&self, value: &C) -> Result<(), QueryError> {
        self.query.set(self.index, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs::components::{Mesh, Transform};

    #[test]
    fn terms_flatten_one_per_component() {
        let terms = encode_terms(<(With<Mesh>, Write<(Transform, Mesh)>)>::TERMS);
        assert_eq!(
            terms,
            vec![
                AbiTerm {
                    access: ACCESS_WITH,
                    component: Mesh::ID,
                },
                AbiTerm {
                    access: ACCESS_WRITE,
                    component: Transform::ID,
                },
                AbiTerm {
                    access: ACCESS_WRITE,
                    component: Mesh::ID,
                },
            ]
        );
        let bytes: &[u8] = bytemuck::cast_slice(&terms);
        assert_eq!(&bytes[..8], &[0, 0, 0, 0, 2, 0, 0, 0]);
    }

    #[test]
    fn codes_map_to_errors() {
        assert_eq!(check(0), Ok(()));
        assert_eq!(check(DIRECT_STALE_VIEW), Err(QueryError::StaleView));
        assert_eq!(check(DIRECT_NOT_WRITABLE), Err(QueryError::NotWritable));
        assert_eq!(check(-999), Err(QueryError::Other(-999)));
        // a positive code from a confused host is still an error
        assert_eq!(check(7), Err(QueryError::Other(7)));
    }

    #[test]
    fn an_older_bind_is_stale() {
        type Q = Query<Read<Transform>>;
        let older = Q {
            id: 3,
            serial: record_bind(3),
            len: 1,
            direct: false,
            _filter: PhantomData,
        };
        assert_eq!(older.fresh(), Ok(()));
        let newer = Q {
            serial: record_bind(3),
            ..older
        };
        assert_eq!(newer.fresh(), Ok(()));
        assert_eq!(older.fresh(), Err(QueryError::StaleView));
        // and fails before any host call
        assert_eq!(older.get::<Transform>(0), Err(QueryError::StaleView));
        assert_eq!(older.entity(0).err(), Some(QueryError::StaleView));
    }

    #[test]
    fn rows_iterate_in_order() {
        let q = Query::<Read<Transform>> {
            id: 0,
            serial: 0,
            len: 3,
            direct: false,
            _filter: PhantomData,
        }
        .direct();
        assert!(q.direct);
        assert_eq!(q.rows().map(|r| r.index()).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(q.row(3).is_none());
    }
}
