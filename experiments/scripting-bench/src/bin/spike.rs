//! Phase 0 spike: can a guest component use a host-authored compile-time
//! builtin (backed by Wasmtime's unsafe intrinsics) to read and write a host
//! buffer in place, and does it work under Cranelift (with and without
//! inlining) and under Pulley?

use anyhow::Result;
use std::time::Instant;
use wasmtime::component::{Component, Linker};
use wasmtime::{CodeBuilder, Config, Engine, Store};

/// Data the builtin reaches through `store-data-address`.
#[repr(C, align(8))]
struct Host {
    ptr: u64,
    len: u64,
}
const _: () = {
    assert!(std::mem::offset_of!(Host, ptr) == 0);
    assert!(std::mem::offset_of!(Host, len) == 8);
};

const BUILTIN: &str = r#"
(component
  (import "unsafe-intrinsics" (instance $i
    (export "store-data-address" (func (result u64)))
    (export "u64-native-load" (func (param "pointer" u64) (result u64)))
    (export "u32-checked-native-load" (func (param "base" u64) (param "offset" u64) (param "length" u64) (result u32)))
    (export "u32-checked-native-store" (func (param "base" u64) (param "offset" u64) (param "length" u64) (param "value" u32)))
  ))
  (core func $sda (canon lower (func $i "store-data-address")))
  (core func $ld64 (canon lower (func $i "u64-native-load")))
  (core func $cl32 (canon lower (func $i "u32-checked-native-load")))
  (core func $cs32 (canon lower (func $i "u32-checked-native-store")))
  (core module $m
    (import "" "sda" (func $sda (result i64)))
    (import "" "ld64" (func $ld64 (param i64) (result i64)))
    (import "" "cl32" (func $cl32 (param i64 i64 i64) (result i32)))
    (import "" "cs32" (func $cs32 (param i64 i64 i64 i32)))
    (func (export "len") (result i32)
      (i32.wrap_i64 (i64.shr_u (call $ld64 (i64.add (call $sda) (i64.const 8))) (i64.const 2))))
    (func (export "get") (param $i i32) (result f32)
      (local $s i64) (local.set $s (call $sda))
      (f32.reinterpret_i32 (call $cl32 (call $ld64 (local.get $s))
                                       (i64.shl (i64.extend_i32_u (local.get $i)) (i64.const 2))
                                       (call $ld64 (i64.add (local.get $s) (i64.const 8))))))
    (func (export "set") (param $i i32) (param $v f32)
      (local $s i64) (local.set $s (call $sda))
      (call $cs32 (call $ld64 (local.get $s))
                  (i64.shl (i64.extend_i32_u (local.get $i)) (i64.const 2))
                  (call $ld64 (i64.add (local.get $s) (i64.const 8)))
                  (i32.reinterpret_f32 (local.get $v))))
  )
  (core instance $inst (instantiate $m (with "" (instance
      (export "sda" (func $sda)) (export "ld64" (func $ld64))
      (export "cl32" (func $cl32)) (export "cs32" (func $cs32))))))
  (func (export "len") (result u32) (canon lift (core func $inst "len")))
  (func (export "get") (param "i" u32) (result f32) (canon lift (core func $inst "get")))
  (func (export "set") (param "i" u32) (param "v" f32) (canon lift (core func $inst "set")))
)
"#;

const GUEST: &str = r#"
(component
  (import "buf" (instance $b
    (export "len" (func (result u32)))
    (export "get" (func (param "i" u32) (result f32)))
    (export "set" (func (param "i" u32) (param "v" f32)))))
  (core func $len (canon lower (func $b "len")))
  (core func $get (canon lower (func $b "get")))
  (core func $set (canon lower (func $b "set")))
  (core module $m
    (import "" "len" (func $len (result i32)))
    (import "" "get" (func $get (param i32) (result f32)))
    (import "" "set" (func $set (param i32 f32)))
    (func (export "run") (param $k f32) (param $oob i32)
      (local $i i32) (local $n i32)
      (local.set $n (call $len))
      (block $done (loop $l
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (call $set (local.get $i) (f32.add (call $get (local.get $i)) (local.get $k)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $l)))
      (if (local.get $oob) (then (drop (call $get (local.get $n)))))))
  (core instance $inst (instantiate $m (with "" (instance
      (export "len" (func $len)) (export "get" (func $get)) (export "set" (func $set))))))
  (func (export "run") (param "k" f32) (param "oob" u32) (canon lift (core func $inst "run")))
)
"#;

fn run(label: &str, mut cfg: Config) -> Result<()> {
    let engine = Engine::new(&cfg)?;
    let mut b = CodeBuilder::new(&engine);
    // SAFETY: BUILTIN is first-party; it only dereferences `Host.ptr` through
    // checked loads/stores bounded by `Host.len`, and the host keeps those valid.
    unsafe {
        b.expose_unsafe_intrinsics("unsafe-intrinsics");
        b.compile_time_builtins_binary_or_text("buf", BUILTIN.as_bytes(), None)?;
    }
    b.wasm_binary_or_text(GUEST.as_bytes(), None)?;
    let t = Instant::now();
    let comp: Component = b.compile_component()?;
    let compile = t.elapsed();

    let mut data = vec![1.0f32; 100_000];
    let mut store = Store::new(&engine, Host { ptr: data.as_mut_ptr() as u64, len: (data.len() * 4) as u64 });
    let linker = Linker::new(&engine);
    let inst = linker.instantiate(&mut store, &comp)?;
    let f = inst.get_typed_func::<(f32, u32), ()>(&mut store, "run")?;
    f.call(&mut store, (1.0, 0))?;
    let t = Instant::now();
    for _ in 0..20 {
        f.call(&mut store, (1.0, 0))?;
    }
    let per = t.elapsed() / 20;
    let oob = f.call(&mut store, (0.0, 1));
    store.data_mut().ptr = 0;
    store.data_mut().len = 0;
    println!(
        "{label:28} compile {compile:>10.2?}  100k get+set {per:>10.2?} ({:.2} ns/elem)  data[0]={}  oob_trapped={}",
        per.as_nanos() as f64 / 1e5,
        data[0],
        oob.is_err()
    );
    let _ = &mut cfg;
    Ok(())
}

fn main() -> Result<()> {
    for (label, inl) in [
        ("cranelift inlining=Yes", wasmtime::Inlining::Yes),
        ("cranelift inlining=Intrinsics", wasmtime::Inlining::Intrinsics),
        ("cranelift inlining=No", wasmtime::Inlining::No),
    ] {
        let mut c = Config::new();
        c.compiler_inlining(inl);
        run(label, c)?;
    }
    let mut c = Config::new();
    c.target("pulley64")?;
    c.compiler_inlining(wasmtime::Inlining::Yes);
    match run("pulley64 inlining=Yes", c) {
        Ok(()) => {}
        Err(e) => println!("pulley64: FAILED: {e:?}"),
    }
    Ok(())
}
