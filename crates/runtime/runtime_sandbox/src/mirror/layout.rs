//! Reads and checks a mirror's header from guest memory. Nothing here keeps
//! a value between calls: every sync and writeback reads the header again.

use std::ops::Range;

use snafu::{ensure, OptionExt, Snafu};
use terobit_v1_abi::{
    ecs::mirror::{
        dirty_words, mirror_header_len, MirrorColumn, MirrorHeader, MIRROR_COLUMN_LEN,
        MIRROR_HEADER_LEN,
    },
    handles::HANDLE_LEN,
};

use crate::{commands::util::decode_components::ComponentKind, direct::Access};

/// Why a header was rejected.
#[derive(Debug, Snafu, PartialEq, Eq)]
pub enum LayoutError {
    /// header `ptr`+`len` is out of guest memory bounds (`memory_len` bytes)
    #[snafu(display("header {ptr}+{len} is out of guest memory bounds ({memory_len} bytes)"))]
    HeaderOutOfBounds {
        /// the guest pointer involved
        ptr: u32,
        /// length in bytes
        len: usize,
        /// the guest memory's length in bytes
        memory_len: usize,
    },

    /// header says `got` terms, the query has `expected`
    #[snafu(display("header says {got} terms, the query has {expected}"))]
    TermCount {
        /// what was expected
        expected: usize,
        /// what was given
        got: u32,
    },

    /// `what` of `capacity` rows at `ptr` is out of guest memory bounds
    /// (`memory_len` bytes)
    #[snafu(display(
        "{what} of {capacity} rows at {ptr} is out of guest memory bounds ({memory_len} bytes)"
    ))]
    ColumnOutOfBounds {
        /// what was being read or allocated
        what: &'static str,
        /// the guest pointer involved
        ptr: u32,
        /// the capacity available
        capacity: u32,
        /// the guest memory's length in bytes
        memory_len: usize,
    },

    /// `a` and `b` overlap
    #[snafu(display("{a} and {b} overlap"))]
    Overlap {
        /// the first entry
        a: &'static str,
        /// the second entry
        b: &'static str,
    },
}

/// One term's column as the header describes it, checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Column {
    /// the component the column holds
    pub kind: ComponentKind,
    /// how the query uses it
    pub access: Access,
    /// where the column's values start in guest memory
    pub data: u32,
    /// The dirty bitset, for Write terms only.
    pub dirty: Option<u32>,
}

/// A header that passed every check. Only valid until the guest runs again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// rows every column has room for
    pub capacity: u32,
    /// where the handle column starts in guest memory
    pub handles: u32,
    /// whether the guest holds references into the columns
    pub busy: bool,
    /// one column per query term
    pub columns: Vec<Column>,
}

impl Layout {
    /// Same capacity and pointers, so rows already copied are still there.
    #[must_use]
    pub fn same_place(&self, other: &Self) -> bool {
        self.capacity == other.capacity
            && self.handles == other.handles
            && self.columns == other.columns
    }
}

/// `ptr..ptr + len` of guest memory, if it fits.
#[must_use]
pub fn span(memory_len: usize, ptr: u32, len: usize) -> Option<Range<usize>> {
    let start = ptr as usize;
    let end = start.checked_add(len)?;
    (end <= memory_len).then_some(start..end)
}

/// Reads the header at `ptr` for a query with `terms`, and checks it.
///
/// # Errors
///
/// Returns a [`LayoutError`] saying what failed.
pub fn read_layout(
    memory: &[u8],
    ptr: u32,
    terms: &[(Access, ComponentKind)],
) -> Result<Layout, LayoutError> {
    let memory_len = memory.len();
    let header_len = mirror_header_len(terms.len());
    let header_span = span(memory_len, ptr, header_len).context(HeaderOutOfBoundsSnafu {
        ptr,
        len: header_len,
        memory_len,
    })?;
    let bytes = memory
        .get(header_span.clone())
        .context(HeaderOutOfBoundsSnafu {
            ptr,
            len: header_len,
            memory_len,
        })?;
    let (fixed, columns) = bytes.split_at(MIRROR_HEADER_LEN);
    let header: MirrorHeader = bytemuck::pod_read_unaligned(fixed);
    ensure!(
        header.term_count as usize == terms.len(),
        TermCountSnafu {
            expected: terms.len(),
            got: header.term_count,
        }
    );

    let capacity = header.capacity;
    let rows = capacity as usize;
    // every range the host may write, named for errors
    let mut spans: Vec<(&'static str, Range<usize>)> = vec![("header", header_span)];
    let mut claim = |what: &'static str, ptr: u32, len: Option<usize>| {
        let range =
            len.and_then(|len| span(memory_len, ptr, len))
                .context(ColumnOutOfBoundsSnafu {
                    what,
                    ptr,
                    capacity,
                    memory_len,
                })?;
        spans.push((what, range));
        Ok::<(), LayoutError>(())
    };

    claim(
        "handle column",
        header.handles_ptr,
        rows.checked_mul(HANDLE_LEN),
    )?;
    let mut out = Vec::with_capacity(terms.len());
    for ((access, kind), raw) in terms.iter().zip(columns.as_chunks::<MIRROR_COLUMN_LEN>().0) {
        let column: MirrorColumn = bytemuck::pod_read_unaligned(raw.as_slice());
        claim(
            "data column",
            column.data_ptr,
            rows.checked_mul(kind.size()),
        )?;
        let dirty = match access {
            Access::Write => {
                claim(
                    "dirty bitset",
                    column.dirty_ptr,
                    dirty_words(rows).checked_mul(8),
                )?;
                Some(column.dirty_ptr)
            }
            Access::Read | Access::With => None,
        };
        out.push(Column {
            kind: *kind,
            access: *access,
            data: column.data_ptr,
            dirty,
        });
    }

    // empty ranges hold nothing, so they can't overlap anything
    spans.retain(|(_, range)| !range.is_empty());
    spans.sort_by_key(|(_, range)| range.start);
    for pair in spans.windows(2) {
        let [(a, first), (b, second)] = pair else {
            continue;
        };
        ensure!(first.end <= second.start, OverlapSnafu { a: *a, b: *b });
    }

    Ok(Layout {
        capacity,
        handles: header.handles_ptr,
        busy: header.busy != 0,
        columns: out,
    })
}

/// Bytes the columns of `rows` rows take for `terms`.
#[must_use]
pub fn mirror_bytes(terms: &[(Access, ComponentKind)], rows: u32) -> u64 {
    let rows = u64::from(rows);
    let mut bytes = rows * HANDLE_LEN as u64;
    for (access, kind) in terms {
        bytes += rows * kind.size() as u64;
        if *access == Access::Write {
            bytes += dirty_words(crate::abi::usize_of(rows)) as u64 * 8;
        }
    }
    bytes
}
