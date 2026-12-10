//! Builtin v2, for the D2 path through the real plugin (`ugc-host`).
//!
//! Compared with the harness builtin in the parent module:
//! - 64 column slots and 16 words per column. A slot is one column of one
//!   Bevy table, so a query spanning several tables uses several slots, and
//!   `Transform` (10 words) fits.
//! - An `info` table the host fills with the query/slot directory.
//! - Only four functions: `rows`, `info`, `get-u32`, `set-u32`. Floats travel
//!   as bits. Per column, `validate` makes `set-u32` trap on NaN/Inf bit
//!   patterns, so no non-finite float reaches an engine column.
//! - Every store marks the row's dirty byte, which the host reads after the
//!   run to set change ticks and repair engine components.
//!
//! Everything here is trusted code base, like the parent module.

use std::mem::{offset_of, size_of};

/// Column slots. Masked with `SLOTS - 1`.
pub const SLOTS: usize = 64;
/// 4-byte words per column. Masked with `WORDS - 1`.
pub const WORDS: usize = 16;
/// `info` entries. Masked with `INFO - 1`.
pub const INFO: usize = 256;

/// One column of one table. Same invariants as [`crate::ColDesc`], plus:
/// every `offs[i]` (all 16) names an initialized 4-byte word of the
/// component for every row.
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, Default)]
pub struct Col {
    pub ptr: u64,
    pub len: u64,
    pub wlen: u64,
    pub stride: u64,
    pub rows: u64,
    pub dirty: u64,
    pub dirty_len: u64,
    /// Bit 0: stores must be finite f32 bit patterns.
    pub validate: u64,
    pub offs: [u32; WORDS],
}

/// Store data header (offset 0). Raw pointers only while a guest call runs;
/// [`Header::clear`] after every call.
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug)]
pub struct Header {
    pub cols: [Col; SLOTS],
    pub info: [u32; INFO],
}

impl Default for Header {
    fn default() -> Self {
        Header { cols: [Col::default(); SLOTS], info: [0; INFO] }
    }
}

const _: () = {
    assert!(size_of::<Col>() == 128);
    assert!(offset_of!(Col, ptr) == 0);
    assert!(offset_of!(Col, len) == 8);
    assert!(offset_of!(Col, wlen) == 16);
    assert!(offset_of!(Col, stride) == 24);
    assert!(offset_of!(Col, rows) == 32);
    assert!(offset_of!(Col, dirty) == 40);
    assert!(offset_of!(Col, dirty_len) == 48);
    assert!(offset_of!(Col, validate) == 56);
    assert!(offset_of!(Col, offs) == 64);
    assert!(offset_of!(Header, cols) == 0);
    assert!(offset_of!(Header, info) == SLOTS * 128);
    assert!(SLOTS.is_power_of_two() && WORDS.is_power_of_two() && INFO.is_power_of_two());
};

impl Col {
    /// Describe a column, checking the invariants the builtin relies on.
    /// Panics on a host bug.
    ///
    /// # Safety
    /// `ptr` must be valid for `rows * stride` bytes of reads (and writes if
    /// `writable`), and `dirty` for `dirty.len()` bytes of writes, until
    /// [`Header::clear`]; nothing else may access them meanwhile. Every
    /// `offs[i]` must name an initialized 4-byte word of each row.
    pub unsafe fn set(
        ptr: *const u8,
        stride: usize,
        rows: usize,
        writable: bool,
        validate: bool,
        offs: [u32; WORDS],
        dirty: Option<&mut [u8]>,
    ) -> Self {
        let len = rows.checked_mul(stride).expect("rows*stride overflows");
        assert!(ptr as usize % 4 == 0 || len == 0, "column pointer must be 4-aligned");
        assert!(stride % 4 == 0 && stride > 0 && stride < u32::MAX as usize);
        assert!(rows <= u32::MAX as usize);
        for o in offs {
            assert!(o % 4 == 0 && (o as usize) + 4 <= stride, "field offset must be an aligned word inside the row");
        }
        let (dirty, dirty_len) = match dirty {
            Some(d) => {
                assert!(d.len() >= rows, "dirty buffer shorter than the column");
                (d.as_mut_ptr() as u64, d.len() as u64)
            }
            None => {
                assert!(!writable, "a writable column needs a dirty buffer");
                (0, 0)
            }
        };
        Col {
            ptr: ptr as u64,
            len: len as u64,
            wlen: if writable { len as u64 } else { 0 },
            stride: stride as u64,
            rows: rows as u64,
            dirty,
            dirty_len,
            validate: validate as u64,
            offs,
        }
    }
}

impl Header {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// WIT for the interface the builtin implements.
pub const WIT_INTERFACE: &str = r#"
interface data {
  rows: func(col: u32) -> u32;
  info: func(i: u32) -> u32;
  get-u32: func(col: u32, row: u32, field: u32) -> u32;
  /// All WORDS words of a row in one call (words past the type's size
  /// repeat valid words; ignore them).
  get-row: func(col: u32, row: u32) -> tuple<u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32>;
  set-u32: func(col: u32, row: u32, field: u32, v: u32);
}
"#;

/// Generate the builtin component text.
pub fn builtin_wat() -> String {
    let desc = size_of::<Col>();
    let mask_c = SLOTS - 1;
    let mask_f = WORDS - 1;
    let mask_i = INFO - 1;
    let o_len = offset_of!(Col, len);
    let o_wlen = offset_of!(Col, wlen);
    let o_stride = offset_of!(Col, stride);
    let o_rows = offset_of!(Col, rows);
    let o_dirty = offset_of!(Col, dirty);
    let o_dirty_len = offset_of!(Col, dirty_len);
    let o_validate = offset_of!(Col, validate);
    let o_offs = offset_of!(Col, offs);
    let o_info = offset_of!(Header, info);
    let tup = vec!["u32"; WORDS].join(" ");
    // One bounds check per row (base + stride <= len); each word is then
    // read unchecked at base + offs[i], in bounds because Col::set asserted
    // offs[i] + 4 <= stride.
    let row_body: String = (0..WORDS)
        .map(|i| {
            format!(
                "      (i32.store offset={} (i32.const 0) (call $ld32 (i64.add (local.get $p) (i64.extend_i32_u (call $ld32 (i64.add (local.get $d) (i64.const {})))))))\n",
                i * 4,
                o_offs + i * 4
            )
        })
        .collect();
    format!(
        r#"
(component
  (import "unsafe-intrinsics" (instance $i
    (export "store-data-address" (func (result u64)))
    (export "u32-native-load" (func (param "pointer" u64) (result u32)))
    (export "u64-native-load" (func (param "pointer" u64) (result u64)))
    (export "u32-checked-native-load" (func (param "base" u64) (param "offset" u64) (param "length" u64) (result u32)))
    (export "u32-checked-native-store" (func (param "base" u64) (param "offset" u64) (param "length" u64) (param "value" u32)))
    (export "u8-checked-native-store" (func (param "base" u64) (param "offset" u64) (param "length" u64) (param "value" u8)))
  ))
  (core func $sda (canon lower (func $i "store-data-address")))
  (core func $ld32 (canon lower (func $i "u32-native-load")))
  (core func $ld64 (canon lower (func $i "u64-native-load")))
  (core func $cl32 (canon lower (func $i "u32-checked-native-load")))
  (core func $cs32 (canon lower (func $i "u32-checked-native-store")))
  (core func $cs8 (canon lower (func $i "u8-checked-native-store")))
  (core module $m
    (import "" "sda" (func $sda (result i64)))
    (import "" "ld32" (func $ld32 (param i64) (result i32)))
    (import "" "ld64" (func $ld64 (param i64) (result i64)))
    (import "" "cl32" (func $cl32 (param i64 i64 i64) (result i32)))
    (import "" "cs32" (func $cs32 (param i64 i64 i64 i32)))
    (import "" "cs8" (func $cs8 (param i64 i64 i64 i32)))

    (func $desc (param $col i32) (result i64)
      (i64.add (call $sda)
               (i64.mul (i64.extend_i32_u (i32.and (local.get $col) (i32.const {mask_c})))
                        (i64.const {desc}))))
    ;; row * stride + offs[field & mask]; both factors < 2^32, so no overflow.
    ;; The checked intrinsics then bound offset + 4 by the column length.
    (func $at (param $d i64) (param $row i32) (param $field i32) (result i64)
      (i64.add
        (i64.mul (i64.extend_i32_u (local.get $row))
                 (call $ld64 (i64.add (local.get $d) (i64.const {o_stride}))))
        (i64.extend_i32_u
          (call $ld32 (i64.add (local.get $d)
            (i64.add (i64.const {o_offs})
              (i64.shl (i64.extend_i32_u (i32.and (local.get $field) (i32.const {mask_f}))) (i64.const 2))))))))

    (func (export "rows") (param $col i32) (result i32)
      (i32.wrap_i64 (call $ld64 (i64.add (call $desc (local.get $col)) (i64.const {o_rows})))))

    (func (export "info") (param $i i32) (result i32)
      (call $ld32 (i64.add (call $sda)
        (i64.add (i64.const {o_info})
          (i64.shl (i64.extend_i32_u (i32.and (local.get $i) (i32.const {mask_i}))) (i64.const 2))))))

    (func (export "get-u32") (param $col i32) (param $row i32) (param $field i32) (result i32)
      (local $d i64) (local.set $d (call $desc (local.get $col)))
      (call $cl32 (call $ld64 (local.get $d)) (call $at (local.get $d) (local.get $row) (local.get $field))
                  (call $ld64 (i64.add (local.get $d) (i64.const {o_len})))))

    ;; One call, WORDS checked loads, staged in this module's memory for the
    ;; lift adapter to copy into the guest's return area.
    (memory (export "mem") 1)
    (func (export "get-row") (param $col i32) (param $row i32) (result i32)
      (local $d i64) (local $p i64) (local $base i64) (local $len i64) (local $stride i64)
      (local.set $d (call $desc (local.get $col)))
      (local.set $p (call $ld64 (local.get $d)))
      (local.set $len (call $ld64 (i64.add (local.get $d) (i64.const {o_len}))))
      (local.set $stride (call $ld64 (i64.add (local.get $d) (i64.const {o_stride}))))
      (local.set $base (i64.mul (i64.extend_i32_u (local.get $row)) (local.get $stride)))
      ;; row < 2^32 and stride < 2^32: no overflow. An empty (cleared or
      ;; never set) descriptor has stride 0 and must trap too.
      (if (i32.or (i64.eqz (local.get $stride))
                  (i64.gt_u (i64.add (local.get $base) (local.get $stride)) (local.get $len)))
        (then unreachable))
      (local.set $p (i64.add (local.get $p) (local.get $base)))
{row_body}      (i32.const 0))

    (func (export "set-u32") (param $col i32) (param $row i32) (param $field i32) (param $v i32)
      (local $d i64) (local.set $d (call $desc (local.get $col)))
      ;; Validated columns: exponent all ones means NaN or +-Inf.
      (if (i32.and
            (i32.wrap_i64 (call $ld64 (i64.add (local.get $d) (i64.const {o_validate}))))
            (i32.eq (i32.and (local.get $v) (i32.const 0x7f800000)) (i32.const 0x7f800000)))
        (then unreachable))
      (call $cs32 (call $ld64 (local.get $d)) (call $at (local.get $d) (local.get $row) (local.get $field))
                  (call $ld64 (i64.add (local.get $d) (i64.const {o_wlen})))
                  (local.get $v))
      (call $cs8 (call $ld64 (i64.add (local.get $d) (i64.const {o_dirty})))
                 (i64.extend_i32_u (local.get $row))
                 (call $ld64 (i64.add (local.get $d) (i64.const {o_dirty_len})))
                 (i32.const 1)))
  )
  (core instance $inst (instantiate $m (with "" (instance
      (export "sda" (func $sda)) (export "ld32" (func $ld32)) (export "ld64" (func $ld64))
      (export "cl32" (func $cl32)) (export "cs32" (func $cs32)) (export "cs8" (func $cs8))))))
  (func (export "rows") (param "col" u32) (result u32) (canon lift (core func $inst "rows")))
  (func (export "info") (param "i" u32) (result u32) (canon lift (core func $inst "info")))
  (func (export "get-u32") (param "col" u32) (param "row" u32) (param "field" u32) (result u32)
    (canon lift (core func $inst "get-u32")))
  (alias core export $inst "mem" (core memory $mem))
  (func (export "get-row") (param "col" u32) (param "row" u32) (result (tuple {tup}))
    (canon lift (core func $inst "get-row") (memory $mem)))
  (func (export "set-u32") (param "col" u32) (param "row" u32) (param "field" u32) (param "v" u32)
    (canon lift (core func $inst "set-u32")))
)
"#
    )
}
