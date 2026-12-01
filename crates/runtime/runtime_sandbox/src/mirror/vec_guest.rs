//! A guest made of a plain byte vector, for tests and benches: it lays out
//! mirror headers and grows columns the way the SDK does, without wasm.

use std::collections::HashMap;

use terobit_v1_abi::{
    ecs::mirror::{
        MIRROR_COLUMN_LEN, MIRROR_HEADER_LEN, MirrorColumn, MirrorHeader, dirty_words,
        mirror_header_len,
    },
    handles::{HANDLE_LEN, Handle},
};

use super::{MirrorGuest, ReserveError};
use crate::{commands::util::decode_components::ComponentKind, direct::Access};

/// What the reserve export does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReserveMode {
    /// Grows to exactly the rows asked for, moving every column.
    Grow,
    /// Returns -1.
    Refuse,
    /// Returns 0 without growing.
    Lie,
    /// Isn't exported.
    Missing,
    /// Traps.
    Trap,
}

/// One mirror the guest laid out.
#[derive(Debug, Clone)]
struct Laid {
    header: u32,
    terms: Vec<(Access, ComponentKind)>,
}

/// Guest memory as a vector, with a bump allocator.
#[derive(Debug)]
pub struct VecGuest {
    pub memory: Vec<u8>,
    next: usize,
    mirrors: HashMap<u32, Laid>,
    pub mode: ReserveMode,
    pub reserves: u32,
}

impl VecGuest {
    /// `start` bytes are left for whatever else the test puts in memory.
    #[must_use]
    pub fn new(start: usize) -> Self {
        Self {
            memory: vec![0; start],
            next: start.next_multiple_of(8),
            mirrors: HashMap::new(),
            mode: ReserveMode::Grow,
            reserves: 0,
        }
    }

    fn alloc(&mut self, len: usize) -> u32 {
        let at = self.next;
        self.next = (at + len).next_multiple_of(8);
        if self.memory.len() < self.next {
            self.memory.resize(self.next, 0);
        }
        crate::abi::u32_of(at)
    }

    /// Lays out an empty header for `query` and returns its address.
    pub fn add_mirror(&mut self, query: u32, terms: &[(Access, ComponentKind)]) -> u32 {
        let header = self.alloc(mirror_header_len(terms.len()));
        let fixed = MirrorHeader {
            term_count: crate::abi::u32_of(terms.len()),
            ..MirrorHeader::default()
        };
        self.write(header, bytemuck::bytes_of(&fixed));
        self.mirrors.insert(
            query,
            Laid {
                header,
                terms: terms.to_vec(),
            },
        );
        header
    }

    #[must_use]
    pub fn header_ptr(&self, query: u32) -> u32 {
        self.mirrors.get(&query).map_or(0, |m| m.header)
    }

    pub fn write(&mut self, at: u32, bytes: &[u8]) {
        let at = at as usize;
        if let Some(dst) = self.memory.get_mut(at..at.saturating_add(bytes.len())) {
            dst.copy_from_slice(bytes);
        }
    }

    #[must_use]
    pub fn read<T: bytemuck::Pod>(&self, at: u32) -> T {
        let at = at as usize;
        self.memory
            .get(at..at.saturating_add(size_of::<T>()))
            .map_or_else(T::zeroed, |bytes| bytemuck::pod_read_unaligned(bytes))
    }

    #[must_use]
    pub fn header(&self, query: u32) -> MirrorHeader {
        self.read(self.header_ptr(query))
    }

    pub fn set_header(&mut self, query: u32, header: MirrorHeader) {
        let at = self.header_ptr(query);
        self.write(at, bytemuck::bytes_of(&header));
    }

    #[must_use]
    pub fn column(&self, query: u32, term: usize) -> MirrorColumn {
        self.read(self.header_ptr(query).saturating_add(crate::abi::u32_of(
            MIRROR_HEADER_LEN + term * MIRROR_COLUMN_LEN,
        )))
    }

    pub fn set_column(&mut self, query: u32, term: usize, column: MirrorColumn) {
        let at = self.header_ptr(query).saturating_add(crate::abi::u32_of(
            MIRROR_HEADER_LEN + term * MIRROR_COLUMN_LEN,
        ));
        self.write(at, bytemuck::bytes_of(&column));
    }

    /// The handle column, `..len`. The header is guest memory, so `len` is
    /// clamped to `capacity` and to what fits in memory.
    #[must_use]
    pub fn handles(&self, query: u32) -> Vec<Handle> {
        let h = self.header(query);
        let fits = self.memory.len().saturating_sub(h.handles_ptr as usize) / HANDLE_LEN;
        let rows = (h.len.min(h.capacity) as usize).min(fits);
        (0..rows)
            .map(|row| {
                self.read(
                    h.handles_ptr
                        .saturating_add(crate::abi::u32_of(row * HANDLE_LEN)),
                )
            })
            .collect()
    }

    /// `row` of term `term`'s column as `T`.
    #[must_use]
    pub fn value<T: bytemuck::Pod>(&self, query: u32, term: usize, row: u32) -> T {
        let data = self.column(query, term).data_ptr;
        self.read(data.saturating_add(row.saturating_mul(crate::abi::u32_of(size_of::<T>()))))
    }

    /// Writes `row` of term `term`, and sets its dirty bit if `dirty`.
    pub fn set_value<T: bytemuck::Pod>(
        &mut self,
        query: u32,
        term: usize,
        row: u32,
        value: T,
        dirty: bool,
    ) {
        let column = self.column(query, term);
        self.write(
            column
                .data_ptr
                .saturating_add(row.saturating_mul(crate::abi::u32_of(size_of::<T>()))),
            bytemuck::bytes_of(&value),
        );
        if dirty {
            self.mark(query, term, row);
        }
    }

    /// Sets `row`'s dirty bit in term `term`'s bitset.
    pub fn mark(&mut self, query: u32, term: usize, row: u32) {
        let at = self
            .column(query, term)
            .dirty_ptr
            .saturating_add((row / 64).saturating_mul(8));
        let word: u64 = self.read(at);
        self.write(at, &(word | 1 << (row % 64)).to_le_bytes());
    }

    /// The dirty bitset of term `term`, `..dirty_words(capacity)`.
    #[must_use]
    pub fn dirty(&self, query: u32, term: usize) -> Vec<u64> {
        let capacity = (self.header(query).capacity as usize).min(self.memory.len() * 8);
        let at = self.column(query, term).dirty_ptr;
        (0..dirty_words(capacity))
            .map(|w| self.read(at.saturating_add(crate::abi::u32_of(w) * 8)))
            .collect()
    }

    fn grow(&mut self, query: u32, rows: u32) -> bool {
        let Some(laid) = self.mirrors.get(&query).cloned() else {
            return false;
        };
        let rows_usize = rows as usize;
        let handles = self.alloc(rows_usize * HANDLE_LEN);
        let mut columns = Vec::new();
        for (access, kind) in &laid.terms {
            let data = self.alloc(rows_usize * kind.size());
            let dirty = match access {
                Access::Write => self.alloc(dirty_words(rows_usize) * 8),
                _ => 0,
            };
            columns.push(MirrorColumn {
                data_ptr: data,
                dirty_ptr: dirty,
            });
        }
        let mut header = self.header(query);
        header.capacity = rows;
        header.handles_ptr = handles;
        self.set_header(query, header);
        for (term, column) in columns.into_iter().enumerate() {
            self.set_column(query, term, column);
        }
        true
    }
}

impl MirrorGuest for VecGuest {
    fn memory(&mut self) -> &mut [u8] {
        &mut self.memory
    }

    fn reserve(&mut self, query: u32, rows: u32) -> Result<i32, ReserveError> {
        self.reserves += 1;
        match self.mode {
            ReserveMode::Grow => Ok(if self.grow(query, rows) { 0 } else { -1 }),
            ReserveMode::Refuse => Ok(-1),
            ReserveMode::Lie => Ok(0),
            ReserveMode::Missing => Err(ReserveError::Missing),
            ReserveMode::Trap => Err(ReserveError::Trapped(wasmtime::Error::msg(
                "test guest reserve trapped",
            ))),
        }
    }
}
