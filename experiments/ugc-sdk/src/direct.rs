//! `backend-direct`: the zero-copy D2 path.
//!
//! Same script source as the staged backend. Query items read and write
//! Bevy's table columns in place through the trusted builtin `ugc:ecs/data`,
//! which the host links in at compile time:
//! - `rows(slot)`: rows in a column slot;
//! - `info(i)`: the host's slot directory; query `q` uses slots
//!   `info(2q) + t * (ncols + 1) + k` for table `t`, where `k = 0` is the
//!   entity column and `k = 1 + c` is column `c`; `info(2q + 1)` is the
//!   table count;
//! - `get-u32` / `set-u32 (slot, row, word)`: one 4-byte word.
//!
//! `Ref<T>` and `Mut<T>` hold a local copy. `Mut` writes back only the words
//! that changed, when it is dropped; the builtin marks the row dirty, and the
//! host sets change ticks and repairs engine components after the run.
//!
//! Exports (component, kebab-case): `ugc-abi`, `ugc-out`, and per system
//! `ugc-meta-<sys>` and `ugc-run-<sys>(elapsed: f64, dt: f32, frame: u32)`.

use super::*;
use core::mem::{MaybeUninit, size_of};

#[link(wasm_import_module = "ugc:ecs/data")]
unsafe extern "C" {
    #[link_name = "rows"]
    safe fn b_rows(col: u32) -> u32;
    #[link_name = "info"]
    safe fn b_info(i: u32) -> u32;
    #[link_name = "get-u32"]
    safe fn b_get(col: u32, row: u32, field: u32) -> u32;
    /// Writes 16 words to `out` (the canonical ABI's return area).
    #[link_name = "get-row"]
    fn b_row(col: u32, row: u32, out: *mut [u32; 16]);
    #[link_name = "set-u32"]
    safe fn b_set(col: u32, row: u32, field: u32, v: u32);
}

#[unsafe(export_name = "ugc-abi")]
pub extern "C" fn ugc_abi() -> u32 {
    ABI_VERSION
}

#[unsafe(export_name = "ugc-out")]
pub extern "C" fn ugc_out() -> u32 {
    // SAFETY: single-threaded.
    unsafe { rt().out_desc.as_mut_ptr() as u32 }
}

#[doc(hidden)]
pub fn set_globals(elapsed: f64, dt: f32, frame: u32) {
    // SAFETY: single-threaded.
    let g = unsafe { &mut rt().globals };
    g.elapsed = elapsed;
    g.dt = dt;
    g.frame = frame;
}

/// Return area for `ugc-meta-*` (a `list<u8>` result: `[ptr, len]`).
#[doc(hidden)]
pub fn meta_ret(packed: u64) -> u32 {
    // SAFETY: single-threaded.
    let rt = unsafe { rt() };
    rt.meta_ret = [(packed >> 32) as u32, packed as u32];
    rt.meta_ret.as_ptr() as u32
}

fn check_words<T>() {
    assert!(size_of::<T>() % 4 == 0 && size_of::<T>() <= 64, "ugc: direct components must be a multiple of 4 bytes, at most 64");
}

/// Components of at least this many words are read with one `get-row` call
/// instead of one `get-u32` per word: measured, a row read costs about as
/// much as five single-word calls.
const ROW_MIN_WORDS: usize = 6;

#[inline(always)]
fn load<T: Pod>(slot: u32, row: u32) -> T {
    let mut v = MaybeUninit::<T>::uninit();
    let p = v.as_mut_ptr().cast::<u32>();
    if size_of::<T>() / 4 >= ROW_MIN_WORDS {
        let mut buf = MaybeUninit::<[u32; 16]>::uninit();
        // SAFETY: the import writes all 16 words of `buf`; size_of::<T>() <= 64
        // (check_words), so the copy stays inside both.
        unsafe {
            b_row(slot, row, buf.as_mut_ptr());
            core::ptr::copy_nonoverlapping(buf.as_ptr().cast::<u8>(), p.cast::<u8>(), size_of::<T>());
            return v.assume_init();
        }
    }
    for w in 0..size_of::<T>() / 4 {
        // SAFETY: w * 4 + 4 <= size_of::<T>().
        unsafe { p.add(w).write_unaligned(b_get(slot, row, w as u32)) };
    }
    // SAFETY: every byte written; Pod accepts any bit pattern.
    unsafe { v.assume_init() }
}

#[inline(always)]
fn word<T: Pod>(v: &T, w: usize) -> u32 {
    // SAFETY: w * 4 + 4 <= size_of::<T>(); Pod has no padding.
    unsafe { (v as *const T).cast::<u32>().add(w).read_unaligned() }
}

#[doc(hidden)]
#[derive(Clone, Copy, Default)]
pub struct QBufView {
    first: u32,
    ntab: u32,
    ncols: u32,
    /// Entity slot of the table being read.
    base: u32,
}

impl QBufView {
    fn base_of(&self, t: u32) -> u32 {
        self.first + t * (self.ncols + 1)
    }
}

/// Read access to one component of one row: a local copy.
pub struct Ref<'a, T> {
    v: T,
    _p: PhantomData<&'a T>,
}
impl<T> Deref for Ref<'_, T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        &self.v
    }
}
impl<T: Copy> Ref<'_, T> {
    pub fn get(&self) -> T {
        self.v
    }
}

/// Mutable access to one component of one row: a local copy, written back
/// word by word (changed words only) when dropped.
pub struct Mut<'a, T: Pod> {
    v: T,
    orig: T,
    slot: u32,
    row: u32,
    _p: PhantomData<&'a mut T>,
}
impl<T: Pod> Deref for Mut<'_, T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        &self.v
    }
}
impl<T: Pod> DerefMut for Mut<'_, T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.v
    }
}
impl<T: Pod> Mut<'_, T> {
    /// Same as assigning: only changed words are written back.
    pub fn set_if_neq(&mut self, v: T) {
        self.v = v;
    }
}
impl<T: Pod> Drop for Mut<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        for w in 0..size_of::<T>() / 4 {
            let n = word(&self.v, w);
            if n != word(&self.orig, w) {
                b_set(self.slot, self.row, w as u32, n);
            }
        }
    }
}

unsafe impl<T: Component> QueryData for &T {
    type Item<'a> = Ref<'a, T>;
    type State = u32;
    fn describe(m: &mut QMeta) {
        check_words::<T>();
        m.col::<T>(false);
    }
    #[inline(always)]
    unsafe fn state(q: &QBufView, col: &mut usize) -> u32 {
        *col += 1;
        q.base + *col as u32
    }
    #[inline(always)]
    unsafe fn at<'a>(s: u32, row: usize) -> Ref<'a, T> {
        Ref { v: load(s, row as u32), _p: PhantomData }
    }
}

unsafe impl<T: Component> QueryData for &mut T {
    type Item<'a> = Mut<'a, T>;
    type State = u32;
    fn describe(m: &mut QMeta) {
        check_words::<T>();
        m.col::<T>(true);
    }
    #[inline(always)]
    unsafe fn state(q: &QBufView, col: &mut usize) -> u32 {
        *col += 1;
        q.base + *col as u32
    }
    #[inline(always)]
    unsafe fn at<'a>(s: u32, row: usize) -> Mut<'a, T> {
        let v: T = load(s, row as u32);
        Mut { v, orig: v, slot: s, row: row as u32, _p: PhantomData }
    }
}

unsafe impl QueryData for Entity {
    type Item<'a> = Entity;
    type State = u32;
    fn describe(_: &mut QMeta) {}
    #[inline(always)]
    unsafe fn state(q: &QBufView, _: &mut usize) -> u32 {
        q.base
    }
    #[inline(always)]
    unsafe fn at<'a>(s: u32, row: usize) -> Self::Item<'a> {
        let r = row as u32;
        Entity(b_get(s, r, 0) as u64 | (b_get(s, r, 1) as u64) << 32)
    }
}

unsafe impl<D: QueryData, F: QueryFilter> SystemParam for Query<'_, D, F> {
    fn describe(m: &mut Meta) {
        describe_query::<D, F>(m);
    }
    unsafe fn fetch() -> Self {
        let id = next_slot();
        // SAFETY: single-threaded; each query slot is fetched once per run.
        let q = unsafe { &mut rt().queries[id] };
        q.dindex = None;
        let view = QBufView { first: b_info(2 * id as u32), ntab: b_info(2 * id as u32 + 1), ncols: q.cols.len() as u32, base: 0 };
        Query { q, view, _p: PhantomData }
    }
}

impl<D: QueryData, F: QueryFilter> Query<'_, D, F> {
    pub fn len(&self) -> usize {
        (0..self.view.ntab).map(|t| b_rows(self.view.base_of(t)) as usize).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline(always)]
    fn rows_iter(&self) -> impl Iterator<Item = D::Item<'_>> {
        let v = self.view;
        (0..v.ntab).flat_map(move |t| {
            let base = v.base_of(t);
            let rows = b_rows(base) as usize;
            // SAFETY: the host's directory names this table's slots.
            let s = unsafe { D::state(&QBufView { base, ..v }, &mut 0) };
            // SAFETY: r < rows of this table.
            (0..rows).map(move |r| unsafe { D::at(s, r) })
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = D::Item<'_>>
    where
        D: ReadOnlyQueryData,
    {
        self.rows_iter()
    }

    /// Every row once, so writable items never alias.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = D::Item<'_>> {
        self.rows_iter()
    }

    fn row_of(&mut self, e: Entity) -> Option<(u32, usize)> {
        let v = self.view;
        let idx = self.q.dindex.get_or_insert_with(|| {
            let mut m = HashMap::with_hasher(FastHash::default());
            for t in 0..v.ntab {
                let base = v.base_of(t);
                for r in 0..b_rows(base) {
                    let bits = b_get(base, r, 0) as u64 | (b_get(base, r, 1) as u64) << 32;
                    m.insert(bits, (base, r));
                }
            }
            m
        });
        idx.get(&e.0).map(|&(b, r)| (b, r as usize))
    }

    fn at(&self, base: u32, row: usize) -> D::Item<'_> {
        // SAFETY: (base, row) came from the directory.
        unsafe { D::at(D::state(&QBufView { base, ..self.view }, &mut 0), row) }
    }

    pub fn get(&mut self, e: Entity) -> Option<D::Item<'_>>
    where
        D: ReadOnlyQueryData,
    {
        let (b, r) = self.row_of(e)?;
        Some(self.at(b, r))
    }

    pub fn get_mut(&mut self, e: Entity) -> Option<D::Item<'_>> {
        let (b, r) = self.row_of(e)?;
        Some(self.at(b, r))
    }

    pub fn contains(&mut self, e: Entity) -> bool {
        self.row_of(e).is_some()
    }

    pub fn single_mut(&mut self) -> Option<D::Item<'_>> {
        if self.len() != 1 {
            return None;
        }
        let b = (0..self.view.ntab).map(|t| self.view.base_of(t)).find(|&b| b_rows(b) == 1)?;
        Some(self.at(b, 0))
    }
}
