//! Queries over this module's own entities: [`Query`] (Bevy-style, see
//! `data`) and [`Mirror`], the column store it reads from.

use core::{
    any::TypeId,
    cell::RefCell,
    fmt,
};

use terobit_v1_abi::{
    ecs::{
        direct::{
            QueryTerm as AbiTerm, ACCESS_READ, ACCESS_WITH, ACCESS_WRITE, DIRECT_BAD_COMPONENT,
            DIRECT_BAD_LENGTH, DIRECT_BAD_TERM, DIRECT_CONFLICTING_ACCESS,
            DIRECT_DUPLICATE_COMPONENT, DIRECT_NOT_IN_QUERY, DIRECT_NOT_WRITABLE,
            DIRECT_OUT_OF_BOUNDS, DIRECT_RANGE_TOO_LARGE, DIRECT_ROW_GONE, DIRECT_ROW_OUT_OF_RANGE,
            DIRECT_STALE_VIEW, DIRECT_TOO_MANY_QUERIES, DIRECT_UNAVAILABLE,
            DIRECT_UNKNOWN_COMPONENT, DIRECT_UNKNOWN_QUERY,
        },
        mirror::{
            MIRROR_BAD_HEADER, MIRROR_BUSY, MIRROR_NOT_REGISTERED, MIRROR_RESERVE_FAILED,
            MIRROR_TOO_MANY_BYTES, MIRROR_TOO_MANY_ROWS,
        },
    },
};

use crate::ecs::{
    components::{ComponentId, Components},
    Read, With, Write,
};

mod data;
pub use data::*;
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
/// Write<Mesh>)`: the term list a [`Mirror`] is opened with.
pub trait QueryTerms {
    /// every term in the filter
    const TERMS: &'static [Term];
}

impl<T: QueryTerm> QueryTerms for T {
    const TERMS: &'static [Term] = &[T::TERM];
}

macro_rules! impl_query_terms_for_tuple {
    ($($t:ident),+) => {
        impl<$($t: QueryTerm),+> QueryTerms for ($($t,)+) {
            const TERMS: &'static [Term] = &[$($t::TERM),+];
        }
    };
}

impl_query_terms_for_tuple!(A);
impl_query_terms_for_tuple!(A, B);
impl_query_terms_for_tuple!(A, B, C);
impl_query_terms_for_tuple!(A, B, C, D);
impl_query_terms_for_tuple!(A, B, C, D, E);
impl_query_terms_for_tuple!(A, B, C, D, E, F);
impl_query_terms_for_tuple!(A, B, C, D, E, F, G);
impl_query_terms_for_tuple!(A, B, C, D, E, F, G, H);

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

thread_local! {
    /// Query ids registered so far, per filter type.
    static IDS: RefCell<Vec<(TypeId, i32)>> = const { RefCell::new(Vec::new()) };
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
pub fn query_id<F: QueryTerms + 'static>() -> Result<i32, QueryError> {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `Ok` for a status of 0, the error otherwise.
    const fn check(code: i32) -> Result<(), QueryError> {
        match code {
            0 => Ok(()),
            code => Err(QueryError::from_code(code)),
        }
    }

    use crate::ecs::components::{Component, Mesh, Transform};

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
}
