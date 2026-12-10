//! The trusted compile-time builtin (designs C, C2, D, D2) and the host data
//! it reads through `store-data-address`.
//!
//! Everything in this file is trusted code base: a bug here can break the
//! sandbox. The builtin WAT is generated from the Rust layout below with
//! `offset_of!`, so the offsets it uses can't drift from the host struct.

pub mod direct;

use std::mem::{offset_of, size_of};

/// Number of column slots. Column indices from the guest are masked with
/// `COLS - 1`, so this must be a power of two.
pub const COLS: usize = 4;
/// Number of field slots per column. Field indices are masked the same way.
pub const FIELDS: usize = 4;

/// One column the guest may access: `rows` rows of `stride` bytes at `ptr`.
///
/// Invariants the host must uphold whenever a guest call is running (checked
/// by [`ColDesc::set`]):
/// - `ptr..ptr+len` is valid for reads, `ptr..ptr+wlen` for writes (`wlen` is
///   0 for read-only columns, so every store traps).
/// - `ptr`, `stride` and every `offs[i]` are multiples of 4 (natural
///   alignment of the 4-byte accesses).
/// - every `offs[i]` names an initialized 4-byte field (never padding) for
///   every row it can reach, and `rows * stride <= len`.
/// - `dirty..dirty+dirty_len` is valid for writes (or `dirty_len == 0`).
/// - nothing else accesses this memory while the guest runs.
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, Default)]
pub struct ColDesc {
    pub ptr: u64,
    pub len: u64,
    pub wlen: u64,
    pub stride: u64,
    pub rows: u64,
    pub dirty: u64,
    pub dirty_len: u64,
    pub offs: [u32; FIELDS],
}

/// Header at offset 0 of the store data. Holds raw pointers only during a
/// guest call; [`Header::clear`] runs after every call.
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, Default)]
pub struct Header {
    pub cols: [ColDesc; COLS],
    /// Command buffer: records of `CMD_SIZE` bytes.
    pub cmd_ptr: u64,
    pub cmd_cap_bytes: u64,
    pub cmd_len: u64,
}

/// Bytes per structural command record: op, a, x, y, z (5 × u32).
pub const CMD_SIZE: u64 = 20;

// Layout assertions: the generated WAT depends on these.
const _: () = {
    assert!(size_of::<ColDesc>() == 72);
    assert!(offset_of!(ColDesc, ptr) == 0);
    assert!(offset_of!(ColDesc, len) == 8);
    assert!(offset_of!(ColDesc, wlen) == 16);
    assert!(offset_of!(ColDesc, stride) == 24);
    assert!(offset_of!(ColDesc, rows) == 32);
    assert!(offset_of!(ColDesc, dirty) == 40);
    assert!(offset_of!(ColDesc, dirty_len) == 48);
    assert!(offset_of!(ColDesc, offs) == 56);
    assert!(offset_of!(Header, cols) == 0);
    assert!(COLS.is_power_of_two() && FIELDS.is_power_of_two());
    assert!(std::mem::align_of::<Header>() == 8);
};

impl ColDesc {
    /// Describe a column, checking the invariants the builtin relies on.
    /// Panics (host bug, never guest-controlled) if they don't hold.
    ///
    /// # Safety
    /// `ptr` must be valid for `len` bytes of reads, and for writes if
    /// `writable`, until [`Header::clear`] is called; likewise `dirty` for
    /// `dirty_len` bytes. Nothing else may access them in that time.
    pub unsafe fn set(
        ptr: *const u8,
        len: usize,
        writable: bool,
        stride: usize,
        rows: usize,
        offs: [u32; FIELDS],
        dirty: Option<&mut [u8]>,
    ) -> Self {
        assert!(ptr as usize % 4 == 0, "column pointer must be 4-aligned");
        assert!(stride % 4 == 0 && stride > 0 && stride < u32::MAX as usize);
        assert!(rows.checked_mul(stride).is_some_and(|b| b <= len), "rows*stride exceeds len");
        assert!(rows <= u32::MAX as usize);
        for o in offs {
            // The host must point every slot at an initialized 4-byte field
            // (never padding). The guest can't choose offsets, only slots.
            assert!(o % 4 == 0, "field offset must be 4-aligned");
        }
        let (dirty, dirty_len) = match dirty {
            Some(d) => (d.as_mut_ptr() as u64, d.len() as u64),
            None => (0, 0),
        };
        Self {
            ptr: ptr as u64,
            len: len as u64,
            wlen: if writable { len as u64 } else { 0 },
            stride: stride as u64,
            rows: rows as u64,
            dirty,
            dirty_len,
            offs,
        }
    }
}

impl Header {
    /// Drop every pointer. Run after each guest call so no builtin can reach
    /// stale host memory.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Builtin flavours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltinOpts {
    /// C2/D2: `set-f32` traps on NaN/Inf and marks a per-row dirty byte.
    pub validate_and_dirty: bool,
    /// Bake column strides and field offsets into the builtin as constants.
    /// The host must then bind only columns matching this layout
    /// ([`Layout::check`]); `ColDesc.stride`/`offs` are ignored by the guest.
    pub fixed: Option<Layout>,
}

/// Compile-time column layout: stride and field offsets per column slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub stride: [u16; COLS],
    pub offs: [[u8; FIELDS]; COLS],
}

impl Layout {
    /// Panics if a bound column doesn't match the compiled layout (host bug).
    pub fn check(&self, col: usize, d: &ColDesc) {
        if d.rows == 0 && d.len == 0 {
            return;
        }
        assert_eq!(d.stride, u64::from(self.stride[col]), "column {col} stride differs from compiled layout");
        for f in 0..FIELDS {
            assert_eq!(d.offs[f], u32::from(self.offs[col][f]), "column {col} field {f} offset differs");
        }
    }
    fn strides_const(&self) -> u64 {
        (0..COLS).map(|c| u64::from(self.stride[c]) << (16 * c)).sum()
    }
    fn offs_const(&self, half: usize) -> u64 {
        (0..8).map(|k| u64::from(self.offs[(half * 8 + k) / FIELDS][(half * 8 + k) % FIELDS]) << (8 * k)).sum()
    }
}
const _: () = assert!(COLS * FIELDS == 16 && COLS * 16 <= 64);

/// Generate the builtin component text for the `ugc:ecs/data` interface.
pub fn builtin_wat(o: BuiltinOpts) -> String {
    let desc = size_of::<ColDesc>();
    let mask_c = COLS - 1;
    let mask_f = FIELDS - 1;
    let o_len = offset_of!(ColDesc, len);
    let o_wlen = offset_of!(ColDesc, wlen);
    let o_stride = offset_of!(ColDesc, stride);
    let o_rows = offset_of!(ColDesc, rows);
    let o_dirty = offset_of!(ColDesc, dirty);
    let o_dirty_len = offset_of!(ColDesc, dirty_len);
    let o_offs = offset_of!(ColDesc, offs);
    let h_cmd_ptr = offset_of!(Header, cmd_ptr);
    let h_cmd_cap = offset_of!(Header, cmd_cap_bytes);
    let h_cmd_len = offset_of!(Header, cmd_len);

    // `$at` computes the byte offset of (row, field) inside a column:
    // row * stride + offs[field & mask]. Both factors are < 2^32 so the
    // product can't overflow u64; the checked intrinsics then bound it by the
    // column length (and trap on overflow of offset + 4).
    let set_body = if o.validate_and_dirty {
        format!(
            r#"
      ;; reject NaN and +-Inf
      (if (i32.or (f32.ne (local.get $v) (local.get $v))
                  (f32.eq (f32.abs (local.get $v)) (f32.const inf)))
        (then unreachable))
      (call $cs32 (call $ld64 (local.get $d)) (call $at (local.get $d) (local.get $col) (local.get $row) (local.get $field))
                  (call $ld64 (i64.add (local.get $d) (i64.const {o_wlen})))
                  (i32.reinterpret_f32 (local.get $v)))
      (call $cs8 (call $ld64 (i64.add (local.get $d) (i64.const {o_dirty})))
                 (i64.extend_i32_u (local.get $row))
                 (call $ld64 (i64.add (local.get $d) (i64.const {o_dirty_len})))
                 (i32.const 1))"#
        )
    } else {
        format!(
            r#"
      (call $cs32 (call $ld64 (local.get $d)) (call $at (local.get $d) (local.get $col) (local.get $row) (local.get $field))
                  (call $ld64 (i64.add (local.get $d) (i64.const {o_wlen})))
                  (i32.reinterpret_f32 (local.get $v)))"#
        )
    };

    let at_fn = match o.fixed {
        None => format!(
            r#"    ;; Byte offset of (row, field) in the column: row * stride + offs[field].
    (func $at (param $d i64) (param $col i32) (param $row i32) (param $field i32) (result i64)
      (i64.add
        (i64.mul (i64.extend_i32_u (local.get $row))
                 (call $ld64 (i64.add (local.get $d) (i64.const {o_stride}))))
        (i64.extend_i32_u
          (call $ld32 (i64.add (local.get $d)
            (i64.add (i64.const {o_offs})
              (i64.shl (i64.extend_i32_u (i32.and (local.get $field) (i32.const {mask_f}))) (i64.const 2))))))))"#
        ),
        Some(l) => {
            let strides = l.strides_const();
            let lo = l.offs_const(0);
            let hi = l.offs_const(1);
            format!(
                r#"    ;; Fixed layout: stride and offsets are constants packed into
    ;; immediates, so with constant col/field they fold away after inlining.
    (func $at (param $d i64) (param $col i32) (param $row i32) (param $field i32) (result i64)
      (local $k i32)
      (local.set $k (i32.or (i32.shl (i32.and (local.get $col) (i32.const {mask_c})) (i32.const 2))
                            (i32.and (local.get $field) (i32.const {mask_f}))))
      (i64.add
        (i64.mul (i64.extend_i32_u (local.get $row))
                 (i64.and (i64.shr_u (i64.const {strides})
                                     (i64.extend_i32_u (i32.shl (i32.and (local.get $col) (i32.const {mask_c})) (i32.const 4))))
                          (i64.const 0xffff)))
        (i64.and (i64.shr_u (select (i64.const {lo}) (i64.const {hi}) (i32.lt_u (local.get $k) (i32.const 8)))
                            (i64.extend_i32_u (i32.shl (i32.and (local.get $k) (i32.const 7)) (i32.const 3))))
                 (i64.const 0xff))))"#
            )
        }
    };
    format!(
        r#"
(component
  (import "unsafe-intrinsics" (instance $i
    (export "store-data-address" (func (result u64)))
    (export "u32-native-load" (func (param "pointer" u64) (result u32)))
    (export "u64-native-load" (func (param "pointer" u64) (result u64)))
    (export "u64-native-store" (func (param "pointer" u64) (param "value" u64)))
    (export "u32-checked-native-load" (func (param "base" u64) (param "offset" u64) (param "length" u64) (result u32)))
    (export "u32-checked-native-store" (func (param "base" u64) (param "offset" u64) (param "length" u64) (param "value" u32)))
    (export "u8-checked-native-store" (func (param "base" u64) (param "offset" u64) (param "length" u64) (param "value" u8)))
  ))
  (core func $sda (canon lower (func $i "store-data-address")))
  (core func $ld32 (canon lower (func $i "u32-native-load")))
  (core func $ld64 (canon lower (func $i "u64-native-load")))
  (core func $st64 (canon lower (func $i "u64-native-store")))
  (core func $cl32 (canon lower (func $i "u32-checked-native-load")))
  (core func $cs32 (canon lower (func $i "u32-checked-native-store")))
  (core func $cs8 (canon lower (func $i "u8-checked-native-store")))
  (core module $m
    (import "" "sda" (func $sda (result i64)))
    (import "" "ld32" (func $ld32 (param i64) (result i32)))
    (import "" "ld64" (func $ld64 (param i64) (result i64)))
    (import "" "st64" (func $st64 (param i64 i64)))
    (import "" "cl32" (func $cl32 (param i64 i64 i64) (result i32)))
    (import "" "cs32" (func $cs32 (param i64 i64 i64 i32)))
    (import "" "cs8" (func $cs8 (param i64 i64 i64 i32)))

    ;; Address of the (masked) column descriptor inside the store data.
    (func $desc (param $col i32) (result i64)
      (i64.add (call $sda)
               (i64.mul (i64.extend_i32_u (i32.and (local.get $col) (i32.const {mask_c})))
                        (i64.const {desc}))))
{at_fn}
    (func (export "rows") (param $col i32) (result i32)
      (i32.wrap_i64 (call $ld64 (i64.add (call $desc (local.get $col)) (i64.const {o_rows})))))

    (func (export "get-u32") (param $col i32) (param $row i32) (param $field i32) (result i32)
      (local $d i64) (local.set $d (call $desc (local.get $col)))
      (call $cl32 (call $ld64 (local.get $d)) (call $at (local.get $d) (local.get $col) (local.get $row) (local.get $field))
                  (call $ld64 (i64.add (local.get $d) (i64.const {o_len})))))

    (func (export "get-f32") (param $col i32) (param $row i32) (param $field i32) (result f32)
      (local $d i64) (local.set $d (call $desc (local.get $col)))
      (f32.reinterpret_i32
        (call $cl32 (call $ld64 (local.get $d)) (call $at (local.get $d) (local.get $col) (local.get $row) (local.get $field))
                    (call $ld64 (i64.add (local.get $d) (i64.const {o_len}))))))

    (func (export "set-f32") (param $col i32) (param $row i32) (param $field i32) (param $v f32)
      (local $d i64) (local.set $d (call $desc (local.get $col))){set_body})

    ;; Append a command record; traps when the buffer is full (per-frame cap).
    (func (export "cmd") (param $op i32) (param $a i32) (param $x f32) (param $y f32) (param $z f32)
      (local $s i64) (local $n i64) (local $p i64) (local $cap i64) (local $o i64)
      (local.set $s (call $sda))
      (local.set $p (call $ld64 (i64.add (local.get $s) (i64.const {h_cmd_ptr}))))
      (local.set $cap (call $ld64 (i64.add (local.get $s) (i64.const {h_cmd_cap}))))
      (local.set $n (call $ld64 (i64.add (local.get $s) (i64.const {h_cmd_len}))))
      (local.set $o (i64.mul (local.get $n) (i64.const {CMD_SIZE})))
      ;; store the last word first: if it is in bounds, all earlier words are.
      (call $cs32 (local.get $p) (i64.add (local.get $o) (i64.const 16)) (local.get $cap) (i32.reinterpret_f32 (local.get $z)))
      (call $cs32 (local.get $p) (local.get $o) (local.get $cap) (local.get $op))
      (call $cs32 (local.get $p) (i64.add (local.get $o) (i64.const 4)) (local.get $cap) (local.get $a))
      (call $cs32 (local.get $p) (i64.add (local.get $o) (i64.const 8)) (local.get $cap) (i32.reinterpret_f32 (local.get $x)))
      (call $cs32 (local.get $p) (i64.add (local.get $o) (i64.const 12)) (local.get $cap) (i32.reinterpret_f32 (local.get $y)))
      (call $st64 (i64.add (local.get $s) (i64.const {h_cmd_len})) (i64.add (local.get $n) (i64.const 1))))
  )
  (core instance $inst (instantiate $m (with "" (instance
      (export "sda" (func $sda)) (export "ld32" (func $ld32)) (export "ld64" (func $ld64))
      (export "st64" (func $st64)) (export "cl32" (func $cl32)) (export "cs32" (func $cs32))
      (export "cs8" (func $cs8))))))
  (func (export "rows") (param "col" u32) (result u32) (canon lift (core func $inst "rows")))
  (func (export "get-f32") (param "col" u32) (param "row" u32) (param "field" u32) (result f32)
    (canon lift (core func $inst "get-f32")))
  (func (export "set-f32") (param "col" u32) (param "row" u32) (param "field" u32) (param "v" f32)
    (canon lift (core func $inst "set-f32")))
  (func (export "get-u32") (param "col" u32) (param "row" u32) (param "field" u32) (result u32)
    (canon lift (core func $inst "get-u32")))
  (func (export "cmd") (param "op" u32) (param "a" u32) (param "x" f32) (param "y" f32) (param "z" f32)
    (canon lift (core func $inst "cmd")))
)
"#
    )
}
