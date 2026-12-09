//! Randomized test of the trusted builtin (D2 data path): a guest calling
//! the builtin with arbitrary column/row/field/value arguments must never
//! read or write outside the host buffers the `Header` describes. Each
//! buffer is surrounded by canaries that are checked after every call.
//!
//! Iterations: `UGC_FUZZ_ITERS` (default 20000 per configuration).

use anyhow::Result;
use ugc_builtin::{BuiltinOpts, COLS, ColDesc, FIELDS, Header, Layout, builtin_wat};
use wasmtime::component::{Component, Linker, TypedFunc};
use wasmtime::{CodeBuilder, Config, Engine, Store};

const WIT: &str = r#"
package ugc:ecs;
interface data {
  rows: func(col: u32) -> u32;
  get-f32: func(col: u32, row: u32, field: u32) -> f32;
  set-f32: func(col: u32, row: u32, field: u32, v: f32);
  get-u32: func(col: u32, row: u32, field: u32) -> u32;
  cmd: func(op: u32, a: u32, x: f32, y: f32, z: f32);
}
world fuzz {
  import data;
  export poke: func(op: u32, col: u32, row: u32, field: u32, v: f32) -> f32;
}
"#;

const GUEST: &str = r#"(module
  (import "ugc:ecs/data" "rows" (func $rows (param i32) (result i32)))
  (import "ugc:ecs/data" "get-f32" (func $get (param i32 i32 i32) (result f32)))
  (import "ugc:ecs/data" "set-f32" (func $set (param i32 i32 i32 f32)))
  (import "ugc:ecs/data" "get-u32" (func $getu (param i32 i32 i32) (result i32)))
  (import "ugc:ecs/data" "cmd" (func $cmd (param i32 i32 f32 f32 f32)))
  (memory (export "memory") 1)
  (func (export "poke") (param $op i32) (param $c i32) (param $r i32) (param $f i32) (param $v f32) (result f32)
    (block $b4 (block $b3 (block $b2 (block $b1 (block $b0
      (br_table $b0 $b1 $b2 $b3 $b4 (i32.and (local.get $op) (i32.const 7))))
      (return (call $get (local.get $c) (local.get $r) (local.get $f))))
      (call $set (local.get $c) (local.get $r) (local.get $f) (local.get $v)) (return (f32.const 0)))
      (return (f32.convert_i32_u (call $rows (local.get $c)))))
      (return (f32.reinterpret_i32 (call $getu (local.get $c) (local.get $r) (local.get $f)))))
    (call $cmd (local.get $c) (local.get $r) (local.get $v) (local.get $v) (local.get $v))
    (f32.const 0)))
"#;

#[repr(C)]
struct S {
    h: Header,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    /// Mostly small, sometimes edge-of-range values.
    fn arg(&mut self) -> u32 {
        match self.below(8) {
            0 => u32::MAX - self.below(4) as u32,
            1 => self.next() as u32,
            2 => 1 << self.below(32),
            _ => self.below(24) as u32,
        }
    }
}

const CANARY: u32 = 0xDEAD_BEEF;
const GUARD: usize = 64; // u32 words on each side

struct Buf {
    words: Vec<u32>,
    data_len: usize, // bytes
}

impl Buf {
    fn new(bytes: usize) -> Self {
        let mut words = vec![CANARY; GUARD * 2 + bytes.div_ceil(4)];
        for w in &mut words[GUARD..GUARD + bytes.div_ceil(4)] {
            *w = 0;
        }
        Buf { words, data_len: bytes }
    }
    fn ptr(&mut self) -> *mut u8 {
        self.words[GUARD..].as_mut_ptr().cast()
    }
    fn check(&self, what: &str) {
        let n = self.data_len.div_ceil(4);
        assert!(self.words[..GUARD].iter().all(|&w| w == CANARY), "{what}: underrun");
        assert!(self.words[GUARD + n..].iter().all(|&w| w == CANARY), "{what}: overrun");
    }
}

fn component(engine: &Engine, opts: BuiltinOpts) -> Result<Component> {
    let mut resolve = wit_parser::Resolve::default();
    let pkg = resolve.push_str("fuzz.wit", WIT)?;
    let world = resolve.select_world(&[pkg], Some("fuzz"))?;
    let mut core = wat::parse_str(GUEST)?;
    wit_component::embed_component_metadata(&mut core, &resolve, world, wit_component::StringEncoding::UTF8, false)?;
    let guest = wit_component::ComponentEncoder::default().module(&core)?.validate(true).encode()?;
    let builtin = builtin_wat(opts);
    let mut b = CodeBuilder::new(engine);
    // SAFETY: the builtin under test is the trusted component; that it only
    // touches memory inside the descriptors is exactly what this checks.
    unsafe {
        b.expose_unsafe_intrinsics("unsafe-intrinsics");
        b.compile_time_builtins_binary_or_text("ugc:ecs/data", builtin.as_bytes(), None)?;
    }
    b.wasm_binary_or_text(&guest, None)?;
    Ok(b.compile_component()?)
}

fn fuzz(opts: BuiltinOpts, seed: u64) -> Result<(u64, u64)> {
    let iters: u64 = std::env::var("UGC_FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let mut c = Config::new();
    c.epoch_interruption(false);
    let engine = Engine::new(&c)?;
    let comp = component(&engine, opts)?;
    let linker = Linker::<S>::new(&engine);
    let pre = linker.instantiate_pre(&comp)?;
    let mut rng = Rng(seed);
    let (mut ok, mut traps) = (0u64, 0u64);
    let mut done = 0;
    while done < iters {
        // A fresh store and layout every 500 calls (a trap poisons the instance).
        let mut st = Store::new(&engine, S { h: Header::default() });
        let mut bufs: Vec<(Buf, Buf)> = Vec::new();
        for col in 0..COLS {
            let (stride, offs) = match opts.fixed {
                Some(l) => (l.stride[col] as usize, l.offs[col].map(u32::from)),
                None => {
                    let stride = 4 * (1 + rng.below(12) as usize);
                    // Any 4-aligned offset, including ones past the stride.
                    (stride, std::array::from_fn::<u32, FIELDS, _>(|_| 4 * rng.below(16) as u32))
                }
            };
            let rows = rng.below(20) as usize;
            let len = rows * stride + 4 * rng.below(3) as usize;
            let mut data = Buf::new(len);
            let mut dirty = Buf::new(rows);
            let writable = rng.below(3) != 0;
            // SAFETY: the buffers outlive the store (dropped after it).
            let d = unsafe {
                let p = dirty.ptr();
                ColDesc::set(
                    data.ptr(),
                    len,
                    writable,
                    stride,
                    rows,
                    offs,
                    Some(std::slice::from_raw_parts_mut(p, rows)),
                )
            };
            st.data_mut().h.cols[col] = d;
            bufs.push((data, dirty));
        }
        let mut cmd = Buf::new(20 * rng.below(4) as usize);
        st.data_mut().h.cmd_ptr = cmd.ptr() as u64;
        st.data_mut().h.cmd_cap_bytes = cmd.data_len as u64;
        let inst = pre.instantiate(&mut st)?;
        let poke: TypedFunc<(u32, u32, u32, u32, f32), (f32,)> = inst.get_typed_func(&mut st, "poke")?;
        for _ in 0..500 {
            let v = match rng.below(5) {
                0 => f32::NAN,
                1 => f32::INFINITY,
                _ => rng.below(1000) as f32 * 0.5,
            };
            let (op, col, row, field) = (rng.below(5) as u32, rng.arg(), rng.arg(), rng.arg());
            match poke.call(&mut st, (op, col, row, field, v)) {
                Ok(_) => ok += 1,
                Err(_) => {
                    traps += 1;
                    done += 1;
                    break;
                }
            }
            done += 1;
            for (i, (d, y)) in bufs.iter().enumerate() {
                d.check(&format!("col {i} data"));
                y.check(&format!("col {i} dirty"));
            }
            cmd.check("cmd");
        }
        drop(st);
        let _ = &mut cmd;
    }
    Ok((ok, traps))
}

#[test]
fn builtin_stays_in_bounds_plain() -> Result<()> {
    let (ok, traps) = fuzz(BuiltinOpts { validate_and_dirty: false, fixed: None }, 0x1234_5678_9abc_def1)?;
    eprintln!("plain: {ok} calls ok, {traps} trapped");
    assert!(ok > 0 && traps > 0);
    Ok(())
}

#[test]
fn builtin_stays_in_bounds_validating() -> Result<()> {
    let (ok, traps) = fuzz(BuiltinOpts { validate_and_dirty: true, fixed: None }, 0x0fed_cba9_8765_4321)?;
    eprintln!("validating: {ok} calls ok, {traps} trapped");
    assert!(ok > 0 && traps > 0);
    Ok(())
}

#[test]
fn builtin_stays_in_bounds_fixed_layout() -> Result<()> {
    let l = Layout { stride: [12, 40, 4, 8], offs: [[0, 4, 8, 0], [0, 4, 8, 36], [0; 4], [0, 4, 4, 0]] };
    let (ok, traps) = fuzz(BuiltinOpts { validate_and_dirty: true, fixed: Some(l) }, 0x5555_aaaa_1234_9876)?;
    eprintln!("fixed: {ok} calls ok, {traps} trapped");
    assert!(ok > 0 && traps > 0);
    Ok(())
}
