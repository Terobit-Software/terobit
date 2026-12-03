//! Bevy-style queries: the query's type says what each row yields.
//!
//! ```rust,ignore
//! let mut q = Query::<(Entity, &Transform, &mut Velocity), With<Player>>::query()?;
//! for (entity, transform, mut velocity) in &mut q {
//!     velocity.linear[1] += transform.translation[1];
//! }
//! ```
//!
//! A [`Query`] is backed by the same column store as [`Mirror`](super::Mirror):
//! `&T` reads a column in place, and `&mut T` yields a [`Mut`] that marks its
//! row dirty for writeback only when written through.
//!
//! SCAFFOLD: every body is `todo!()`, and the fetch types, [`Columns`] and
//! [`Mut`] have placeholder fields. Their real layout is still to be written.

#![allow(
    clippy::todo,
    dead_code,
    unused_variables,
    reason = "scaffold: signatures only, bodies and fields are written by hand"
)]

use core::{
    fmt,
    marker::PhantomData,
    ops::{Deref, DerefMut},
    ptr::NonNull,
};

use super::{mirror::Store, MirrorChanges, MirrorStatus, QueryError, Term};
use crate::ecs::{
    components::{Component, Components},
    Entity, With,
};

// ---------------------------------------------------------------------------
// Data
// ---------------------------------------------------------------------------

/// The columns of an opened [`Query`], handed to [`QueryData::init_fetch`].
pub struct Columns<'w> {
    store: NonNull<Store>,
    _store: PhantomData<&'w mut Store>,
}

/// What a [`Query`] yields per row: `&T`, `&mut T`, [`Entity`], or a tuple of
/// them.
///
/// # Safety
///
/// [`terms`](Self::terms) must list every component [`fetch`](Self::fetch)
/// touches, with the access it needs (the host rejects conflicting access at
/// registration). `fetch` must only hand out mutable access to its own row,
/// so items of different rows never alias.
pub unsafe trait QueryData {
    /// What one row yields, e.g. `(&'w Transform, Mut<'w, Velocity>)`.
    type Item<'w>;

    /// What `fetch` needs to build an item, set up once per iteration, e.g.
    /// pointers to the columns.
    type Fetch<'w>;

    /// Appends the terms this data needs to `out`.
    fn terms(out: &mut Vec<Term>);

    /// Finds this data's columns in `columns`.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] if a column is missing or has the wrong
    /// access.
    fn init_fetch<'w>(columns: &Columns<'w>) -> Result<Self::Fetch<'w>, QueryError>;

    /// Builds `row`'s item.
    ///
    /// # Safety
    ///
    /// `row` is below the query's length, and no other item for `row` built
    /// from the same `fetch` is alive.
    unsafe fn fetch<'w>(fetch: &Self::Fetch<'w>, row: usize) -> Self::Item<'w>;
}

/// [`QueryData`] that never writes, so it can be fetched through `&Query`.
///
/// # Safety
///
/// Every term listed by [`QueryData::terms`] is With or Read.
pub unsafe trait ReadOnlyQueryData: QueryData {}

/// [`QueryData::Fetch`] for `&T`.
pub struct ReadFetch<'w, T> {
    _column: PhantomData<&'w [T]>,
}

/// [`QueryData::Fetch`] for `&mut T`.
pub struct WriteFetch<'w, T> {
    _column: PhantomData<&'w mut [T]>,
}

/// [`QueryData::Fetch`] for [`Entity`].
pub struct EntityFetch<'w> {
    _handles: PhantomData<&'w [Entity]>,
}

// SAFETY: scaffold; must uphold the trait's contract once written
unsafe impl<T: Component + bytemuck::Pod> QueryData for &T {
    type Item<'w> = &'w T;
    type Fetch<'w> = ReadFetch<'w, T>;

    fn terms(out: &mut Vec<Term>) {
        todo!()
    }

    fn init_fetch<'w>(columns: &Columns<'w>) -> Result<Self::Fetch<'w>, QueryError> {
        todo!()
    }

    unsafe fn fetch<'w>(fetch: &Self::Fetch<'w>, row: usize) -> Self::Item<'w> {
        todo!()
    }
}

// SAFETY: `&T` only reads
unsafe impl<T: Component + bytemuck::Pod> ReadOnlyQueryData for &T {}

// SAFETY: scaffold; must uphold the trait's contract once written
unsafe impl<T: Component + bytemuck::Pod> QueryData for &mut T {
    type Item<'w> = Mut<'w, T>;
    type Fetch<'w> = WriteFetch<'w, T>;

    fn terms(out: &mut Vec<Term>) {
        todo!()
    }

    fn init_fetch<'w>(columns: &Columns<'w>) -> Result<Self::Fetch<'w>, QueryError> {
        todo!()
    }

    unsafe fn fetch<'w>(fetch: &Self::Fetch<'w>, row: usize) -> Self::Item<'w> {
        todo!()
    }
}

// SAFETY: scaffold; must uphold the trait's contract once written
unsafe impl QueryData for Entity {
    type Item<'w> = Self;
    type Fetch<'w> = EntityFetch<'w>;

    fn terms(out: &mut Vec<Term>) {
        todo!()
    }

    fn init_fetch<'w>(columns: &Columns<'w>) -> Result<Self::Fetch<'w>, QueryError> {
        todo!()
    }

    unsafe fn fetch<'w>(fetch: &Self::Fetch<'w>, row: usize) -> Self::Item<'w> {
        todo!()
    }
}

// SAFETY: the handle column is never written by the guest
unsafe impl ReadOnlyQueryData for Entity {}

macro_rules! impl_query_data_for_tuple {
    ($($t:ident),+) => {
        // SAFETY: scaffold; must uphold the trait's contract once written
        unsafe impl<$($t: QueryData),+> QueryData for ($($t,)+) {
            type Item<'w> = ($($t::Item<'w>,)+);
            type Fetch<'w> = ($($t::Fetch<'w>,)+);

            fn terms(out: &mut Vec<Term>) {
                todo!()
            }

            fn init_fetch<'w>(columns: &Columns<'w>) -> Result<Self::Fetch<'w>, QueryError> {
                todo!()
            }

            unsafe fn fetch<'w>(fetch: &Self::Fetch<'w>, row: usize) -> Self::Item<'w> {
                todo!()
            }
        }

        // SAFETY: every element only reads
        unsafe impl<$($t: ReadOnlyQueryData),+> ReadOnlyQueryData for ($($t,)+) {}
    };
}

impl_query_data_for_tuple!(A);
impl_query_data_for_tuple!(A, B);
impl_query_data_for_tuple!(A, B, C);
impl_query_data_for_tuple!(A, B, C, D);
impl_query_data_for_tuple!(A, B, C, D, E);
impl_query_data_for_tuple!(A, B, C, D, E, F);
impl_query_data_for_tuple!(A, B, C, D, E, F, G);
impl_query_data_for_tuple!(A, B, C, D, E, F, G, H);

// ---------------------------------------------------------------------------
// Mut
// ---------------------------------------------------------------------------

/// A row's `T` from a `&mut T` query term. Reading doesn't mark the row;
/// the first write through [`DerefMut`] marks it dirty so the host writes it
/// back after the stage.
pub struct Mut<'w, T> {
    _value: PhantomData<&'w mut T>,
}

impl<T> Deref for Mut<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        todo!()
    }
}

impl<T> DerefMut for Mut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        todo!()
    }
}

impl<T: fmt::Debug> fmt::Debug for Mut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

// ---------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------

/// Which rows a [`Query`] matches, without yielding anything: `()`,
/// `With<T>`, or a tuple of them.
pub trait QueryFilter {
    /// Appends the terms this filter needs to `out`.
    fn terms(out: &mut Vec<Term>);
}

impl QueryFilter for () {
    fn terms(out: &mut Vec<Term>) {
        todo!()
    }
}

impl<T: Components> QueryFilter for With<T> {
    fn terms(out: &mut Vec<Term>) {
        todo!()
    }
}

macro_rules! impl_query_filter_for_tuple {
    ($($t:ident),+) => {
        impl<$($t: QueryFilter),+> QueryFilter for ($($t,)+) {
            fn terms(out: &mut Vec<Term>) {
                todo!()
            }
        }
    };
}

impl_query_filter_for_tuple!(A);
impl_query_filter_for_tuple!(A, B);
impl_query_filter_for_tuple!(A, B, C);
impl_query_filter_for_tuple!(A, B, C, D);

// ---------------------------------------------------------------------------
// Query
// ---------------------------------------------------------------------------

/// The entities of this module that match `D` and `F`, with `D` fetched per
/// row. See the [module docs](self).
///
/// Get one each stage and drop it before the stage returns; while it is
/// alive the query is busy, like a [`Mirror`](super::Mirror).
pub struct Query<D: QueryData, F: QueryFilter = ()> {
    store: NonNull<Store>,
    _query: QueryMarker<D, F>,
}

/// Ties a [`Query`] to `D` and `F` without owning either.
type QueryMarker<D, F> = PhantomData<(fn() -> D, fn() -> F)>;

impl<D: QueryData + 'static, F: QueryFilter + 'static> Query<D, F> {
    /// Opens the rows that match `D` and `F`. Registers the query with the
    /// host on first use.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] if the host refuses the query, or
    /// [`QueryError::Busy`] if another `Query` of it is alive.
    #[allow(
        clippy::self_named_constructors,
        reason = "public SDK API: `Query::<D, F>::query()` reads as intended"
    )]
    pub fn query() -> Result<Self, QueryError> {
        todo!()
    }
}

impl<D: QueryData, F: QueryFilter> Query<D, F> {
    /// Number of rows.
    #[must_use]
    pub fn len(&self) -> usize {
        todo!()
    }

    /// Whether there are no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every row's item, read-only.
    #[must_use]
    pub fn iter(&self) -> QueryIter<'_, D>
    where
        D: ReadOnlyQueryData,
    {
        todo!()
    }

    /// Every row's item.
    #[must_use]
    pub fn iter_mut(&mut self) -> QueryIter<'_, D> {
        todo!()
    }

    /// `entity`'s item, read-only.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] if `entity` isn't a row of this query.
    pub fn get(&self, entity: Entity) -> Result<D::Item<'_>, QueryError>
    where
        D: ReadOnlyQueryData,
    {
        todo!()
    }

    /// `entity`'s item.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] if `entity` isn't a row of this query.
    pub fn get_mut(&mut self, entity: Entity) -> Result<D::Item<'_>, QueryError> {
        todo!()
    }

    /// The only row's item, read-only.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] if there isn't exactly one row.
    pub fn single(&self) -> Result<D::Item<'_>, QueryError>
    where
        D: ReadOnlyQueryData,
    {
        todo!()
    }

    /// The only row's item.
    ///
    /// # Errors
    ///
    /// Returns a [`QueryError`] if there isn't exactly one row.
    pub fn single_mut(&mut self) -> Result<D::Item<'_>, QueryError> {
        todo!()
    }

    /// How the last sync and writeback went.
    #[must_use]
    pub fn status(&self) -> MirrorStatus {
        todo!()
    }

    /// What the last sync changed.
    #[must_use]
    pub fn changes(&self) -> MirrorChanges {
        todo!()
    }
}

impl<D: QueryData, F: QueryFilter> Drop for Query<D, F> {
    fn drop(&mut self) {
        todo!()
    }
}

impl<D: QueryData, F: QueryFilter> fmt::Debug for Query<D, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Query").field("len", &self.len()).finish()
    }
}

impl<'q, D: ReadOnlyQueryData, F: QueryFilter> IntoIterator for &'q Query<D, F> {
    type Item = D::Item<'q>;
    type IntoIter = QueryIter<'q, D>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'q, D: QueryData, F: QueryFilter> IntoIterator for &'q mut Query<D, F> {
    type Item = D::Item<'q>;
    type IntoIter = QueryIter<'q, D>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

/// Iterator over a [`Query`]'s items, from [`Query::iter`] or
/// [`Query::iter_mut`].
pub struct QueryIter<'w, D: QueryData> {
    fetch: D::Fetch<'w>,
    row: usize,
    len: usize,
}

impl<'w, D: QueryData> Iterator for QueryIter<'w, D> {
    type Item = D::Item<'w>;

    fn next(&mut self) -> Option<Self::Item> {
        todo!()
    }
}
