//! the module loader against hostile modules, read from a dev directory the
//! way `--dev` reads them, so nothing checked them at pack time: the loader's
//! own import check, compile, instantiate and main budget are all that stand
//! between a module and the host
#![allow(clippy::similar_names, reason = "paired fixtures")]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::app::App;
use bevy::time::Time;
use runtime_assets::pack::Target;
use runtime_assets::{LoadPackFileEvent, RuntimePackConfig, RuntimePackReaderPlugin};
use runtime_consts::sandbox::{MAIN_WASM_BUDGET, WASM_CYCLE_BUDGET, WASM_MEMORY_LIMIT};

use crate::{RuntimeSandboxPlugin, RuntimeSandboxResource};

/// a dev directory, removed when dropped
struct Dev(PathBuf);

impl Drop for Dev {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// a dev directory holding the client modules `modules` (id, bytes), each
/// at `modules/<id>.wasm`
fn dev(name: &str, modules: &[(&str, Vec<u8>)]) -> Dev {
    let dir = Dev(std::env::temp_dir().join(format!(
        "terobit_sandbox_loader_{}_{name}",
        std::process::id()
    )));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(dir.0.join("modules")).unwrap();
    let mut manifest = String::from(
        "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n[client.modules]\n",
    );
    for (id, bytes) in modules {
        std::fs::write(dir.0.join(format!("modules/{id}.wasm")), bytes).unwrap();
        let _ = writeln!(manifest, "\"self:{id}\" = \"modules/{id}.wasm\"");
    }
    std::fs::write(dir.0.join("manifest.toml"), manifest).unwrap();
    dir
}

fn wat(text: &str) -> Vec<u8> {
    match wat::parse_str(text) {
        Ok(bytes) => bytes,
        Err(e) => panic!("bad test module: {e}"),
    }
}

/// a module whose main runs `body`, with one page of exported memory
fn with_main(body: &str) -> Vec<u8> {
    wat(&format!(
        r#"(module
            (memory (export "memory") 1)
            (func (export "_terobit_v1_main") {body}))"#
    ))
}

/// stores 42 at address 0, so a test can tell main ran
fn stores_42() -> Vec<u8> {
    with_main("i32.const 0 i32.const 42 i32.store")
}

/// the reader and sandbox, reading dev directories
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((RuntimePackReaderPlugin, RuntimeSandboxPlugin));
    app.insert_resource(Time::<()>::default());
    let mut config = app.world_mut().resource_mut::<RuntimePackConfig>();
    config.set_allow_dir_read(true);
    app
}

fn load(app: &mut App, dir: &Path) {
    app.world_mut().trigger(LoadPackFileEvent {
        path: dir.into(),
        target: Target::Client,
    });
    for _ in 0..4 {
        app.world_mut().flush();
    }
}

/// `(poisoned, first four bytes of memory)` of every loaded instance, in
/// load order
fn instances(app: &mut App) -> Vec<(bool, Option<u32>)> {
    let world = app.world_mut();
    let mut sandbox = world.resource_mut::<RuntimeSandboxResource>();
    let RuntimeSandboxResource { instances, .. } = &mut *sandbox;
    instances
        .iter_mut()
        .map(|module| {
            let word = (!module.poisoned)
                .then(|| module.instance.get_memory(&mut module.store, "memory"))
                .flatten()
                .and_then(|memory| {
                    let bytes = memory.data(&module.store).get(..4)?;
                    Some(u32::from_le_bytes(bytes.try_into().ok()?))
                });
            (module.poisoned, word)
        })
        .collect()
}

fn loads(name: &str, module: Vec<u8>) -> Vec<(bool, Option<u32>)> {
    let dir = dev(name, &[("main", module)]);
    let mut app = app();
    load(&mut app, &dir.0);
    instances(&mut app)
}

#[test]
fn a_good_module_loads_and_runs_main() {
    assert_eq!(loads("good", stores_42()), [(false, Some(42))]);
}

#[test]
fn bytes_that_arent_wasm_are_refused() {
    for (i, bytes) in [
        Vec::new(),
        b"not wasm at all".to_vec(),
        b"\0asm".to_vec(),
        b"\0asm\x01\0\0\0\x01\xff\xff\xff\xff\x0f".to_vec(),
        vec![0xff; 4096],
    ]
    .into_iter()
    .enumerate()
    {
        assert!(loads(&format!("garbage_{i}"), bytes).is_empty(), "case {i}");
    }
}

#[test]
fn a_foreign_import_is_refused_before_compiling() {
    for import in [
        r#"(import "env" "f" (func))"#,
        r#"(import "wasi_snapshot_preview1" "proc_exit" (func (param i32)))"#,
        r#"(import "env" "memory" (memory 1))"#,
    ] {
        let module = wat(&format!(
            r#"(module {import} (func (export "_terobit_v1_main")))"#
        ));
        assert!(loads("foreign", module).is_empty(), "{import}");
    }
}

#[test]
fn a_host_import_that_doesnt_exist_fails_to_link() {
    let module = wat(r#"(module
            (import "terobit_v1" "no_such_function" (func))
            (memory (export "memory") 1)
            (func (export "_terobit_v1_main")))"#);
    assert_eq!(
        loads("unknown_host_fn", module),
        [] as [(bool, std::option::Option<u32>); 0]
    );
}

#[test]
fn a_component_is_refused() {
    assert_eq!(
        loads("component", wat("(component)")),
        [] as [(bool, std::option::Option<u32>); 0]
    );
}

#[test]
fn a_module_that_doesnt_validate_is_refused() {
    // structurally fine, so the import check passes, but the body leaves an
    // i32 on the stack of a function returning nothing
    let module = wat(r#"(module (func (export "_terobit_v1_main") i32.const 1))"#);
    assert_eq!(
        loads("invalid", module),
        [] as [(bool, std::option::Option<u32>); 0]
    );
}

#[test]
fn a_module_without_main_is_kept_but_never_ran() {
    let module = wat(r#"(module (memory (export "memory") 1))"#);
    assert_eq!(loads("no_main", module), [(false, Some(0))]);
}

#[test]
fn a_main_with_the_wrong_signature_counts_as_no_main() {
    let module = wat(r#"(module
            (memory (export "memory") 1)
            (func (export "_terobit_v1_main") (param i32) (result i32)
                i32.const 0 i32.const 42 i32.store
                local.get 0))"#);
    // never called, so memory is untouched
    assert_eq!(loads("wrong_sig", module), [(false, Some(0))]);
}

#[test]
fn a_main_that_traps_poisons_the_module() {
    for (name, body) in [
        ("unreachable", "unreachable"),
        ("out_of_bounds", "i32.const -1 i32.const 1 i32.store"),
        ("divide_by_zero", "i32.const 1 i32.const 0 i32.div_s drop"),
        (
            "stack_overflow",
            "call 0", // main calls itself forever
        ),
    ] {
        let module = if name == "stack_overflow" {
            wat(
                r#"(module (memory (export "memory") 1) (func (export "_terobit_v1_main") call 0))"#,
            )
        } else {
            with_main(body)
        };
        assert_eq!(loads(name, module), [(true, None)], "{name}");
    }
}

#[test]
fn a_main_that_never_returns_is_stopped_by_its_budget() {
    let started = Instant::now();
    let result = loads("loop_main", with_main("(loop br 0)"));
    let took = started.elapsed();
    assert_eq!(result, [(true, None)]);
    assert!(
        took < MAIN_WASM_BUDGET + Duration::from_secs(10),
        "an endless main ran for {took:?}"
    );
}

#[test]
fn a_start_function_that_never_returns_is_stopped_by_its_budget() {
    let module = wat(r#"(module
            (memory (export "memory") 1)
            (func $spin (loop br 0))
            (start $spin)
            (func (export "_terobit_v1_main")))"#);
    let started = Instant::now();
    assert_eq!(
        loads("loop_start", module),
        [] as [(bool, std::option::Option<u32>); 0]
    );
    assert!(started.elapsed() < WASM_CYCLE_BUDGET + Duration::from_secs(10));
}

#[test]
fn a_memory_bigger_than_the_limit_is_refused() {
    let pages = WASM_MEMORY_LIMIT / 65_536 + 1;
    let module = wat(&format!(
        r#"(module (memory (export "memory") {pages}) (func (export "_terobit_v1_main")))"#
    ));
    assert_eq!(
        loads("huge_memory", module),
        [] as [(bool, std::option::Option<u32>); 0]
    );
}

#[test]
fn growing_memory_past_the_limit_fails_without_trapping() {
    // main stores what memory.grow returned: -1 is a refused grow
    let pages = WASM_MEMORY_LIMIT / 65_536;
    let module = with_main(&format!(
        "i32.const 0 i32.const {pages} memory.grow i32.store"
    ));
    assert_eq!(loads("grow_past", module), [(false, Some(u32::MAX))]);
}

#[test]
fn growing_memory_within_the_limit_works() {
    let module = with_main("i32.const 0 i32.const 16 memory.grow i32.store");
    // memory.grow returns the old size, one page
    assert_eq!(loads("grow_within", module), [(false, Some(1))]);
}

#[test]
fn a_bad_module_doesnt_stop_the_good_ones() {
    let dir = dev(
        "mixed",
        &[
            ("a_trap", with_main("unreachable")),
            ("b_good", stores_42()),
            ("c_garbage", b"nope".to_vec()),
            ("d_foreign", wat(r#"(module (import "env" "f" (func)))"#)),
        ],
    );
    let mut app = app();
    load(&mut app, &dir.0);
    // modules load in handle order; the garbage and foreign ones never do
    assert_eq!(instances(&mut app), [(true, None), (false, Some(42))]);
}

#[test]
fn a_declared_module_missing_from_the_directory_loads_nothing() {
    let dir = dev("missing", &[("main", stores_42())]);
    std::fs::remove_file(dir.0.join("modules/main.wasm")).unwrap();
    let mut app = app();
    load(&mut app, &dir.0);
    assert_eq!(
        instances(&mut app),
        [] as [(bool, std::option::Option<u32>); 0]
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_module_is_never_read() {
    let dir = dev("symlink", &[("main", stores_42())]);
    let outside = dir.0.with_extension("outside.wasm");
    std::fs::write(&outside, stores_42()).unwrap();
    let module = dir.0.join("modules/main.wasm");
    std::fs::remove_file(&module).unwrap();
    std::os::unix::fs::symlink(&outside, &module).unwrap();
    let mut app = app();
    load(&mut app, &dir.0);
    let _ = std::fs::remove_file(&outside);
    assert_eq!(
        instances(&mut app),
        [] as [(bool, std::option::Option<u32>); 0]
    );
}

#[test]
fn modules_cant_see_each_others_memory() {
    let reader = wat(r#"(module
            (memory (export "memory") 1)
            (func (export "_terobit_v1_main")
                i32.const 0
                i32.const 0 i32.load
                i32.const 1 i32.add
                i32.store))"#);
    let dir = dev("isolated", &[("a", reader.clone()), ("b", reader)]);
    let mut app = app();
    load(&mut app, &dir.0);
    // each saw its own zeroed memory, so each stored 1
    assert_eq!(instances(&mut app), [(false, Some(1)), (false, Some(1))]);
}
