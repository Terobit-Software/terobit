//! Loading for the zero-copy D2 path.
//!
//! A script built with `ugc-sdk/backend-direct` is a core module whose only
//! imports are the four functions of `ugc:ecs/data`. The host:
//! 1. wraps it into a component, with a WIT world generated from its
//!    exports (`componentize`; production would do this at pack build time);
//! 2. compiles it with the trusted builtin (`ugc_builtin::direct`) linked in
//!    at compile time, so builtin calls inline into the guest;
//! 3. points the builtin's column descriptors straight at Bevy's table
//!    columns for each run (`SysCtx::direct_run_apply` in `lib.rs`).

use anyhow::{Context, anyhow, bail, ensure};
use ugc_builtin::direct::{Header, WIT_INTERFACE};
use wasmtime::component::{Component, Instance as CInstance, Linker, TypedFunc as CTypedFunc};
use wasmtime::{CodeBuilder, Engine, Store, StoreLimits};

pub(crate) const IMPORT_MODULE: &str = "ugc:ecs/data";
const IMPORT_NAMES: [&str; 5] = ["rows", "info", "get-u32", "get-row", "set-u32"];

/// Store data. The builtin finds `Header` at offset 0 through
/// `store-data-address`.
#[repr(C)]
pub(crate) struct DirectState {
    pub h: Header,
    pub limits: StoreLimits,
}
const _: () = assert!(std::mem::offset_of!(DirectState, h) == 0);

pub(crate) struct DirectInst {
    pub store: Store<DirectState>,
    pub out: CTypedFunc<(), (Vec<u8>,)>,
}

pub(crate) type DirectRun = CTypedFunc<(f64, f32, u32), ()>;

/// Does this core module target the direct path (imports `ugc:ecs/data`)?
pub(crate) fn wants_direct(wasm: &[u8]) -> bool {
    for p in wasmparser::Parser::new(0).parse_all(wasm) {
        if let Ok(wasmparser::Payload::ImportSection(r)) = p {
            for imp in r.into_imports().flatten() {
                if imp.module == IMPORT_MODULE {
                    return true;
                }
            }
        }
    }
    false
}

/// Exports and imports of a direct-path core module, checked.
fn scan(wasm: &[u8]) -> anyhow::Result<Vec<String>> {
    let mut exports = Vec::new();
    for p in wasmparser::Parser::new(0).parse_all(wasm) {
        match p.context("parsing script")? {
            wasmparser::Payload::Version { encoding: wasmparser::Encoding::Component, .. } => {
                bail!("submit the core module; the host builds the component")
            }
            wasmparser::Payload::ImportSection(r) => {
                for imp in r.into_imports() {
                    let imp = imp?;
                    ensure!(
                        imp.module == IMPORT_MODULE && IMPORT_NAMES.contains(&imp.name),
                        "direct scripts may import only {IMPORT_MODULE} {IMPORT_NAMES:?}, this one imports {}::{}",
                        imp.module,
                        imp.name
                    );
                }
            }
            // The store allows two memories (guest + builtin); keep the guest
            // to one so it can't double its memory budget. Imports are
            // functions only (checked above by name, then by wit-component).
            wasmparser::Payload::MemorySection(r) => {
                ensure!(r.count() <= 1, "direct scripts may define at most one memory");
            }
            wasmparser::Payload::ExportSection(r) => {
                for e in r {
                    exports.push(e?.name.to_owned());
                }
            }
            _ => {}
        }
    }
    let systems: Vec<String> = exports.iter().filter_map(|e| e.strip_prefix("ugc-meta-").map(str::to_owned)).collect();
    for s in &systems {
        ensure!(exports.contains(&format!("ugc-run-{s}")), "system {s} has metadata but no run export");
    }
    ensure!(!systems.is_empty(), "script exports no systems");
    Ok(systems)
}

/// Wrap a direct-path core module into a component. Returns the bytes and
/// the system names (kebab-case, in export order).
pub(crate) fn componentize(core: &[u8]) -> anyhow::Result<(Vec<u8>, Vec<String>)> {
    let systems = scan(core)?;
    let mut wit = format!("package ugc:ecs;\n{WIT_INTERFACE}\nworld script {{\n  import data;\n");
    wit.push_str("  export ugc-abi: func() -> u32;\n  export ugc-out: func() -> list<u8>;\n");
    for s in &systems {
        wit.push_str(&format!("  export ugc-meta-{s}: func() -> list<u8>;\n"));
        wit.push_str(&format!("  export ugc-run-{s}: func(elapsed: f64, dt: f32, frame: u32);\n"));
    }
    wit.push_str("}\n");
    let mut resolve = wit_parser::Resolve::default();
    let pkg = resolve.push_str("script.wit", &wit).map_err(|e| anyhow!("system names must be kebab-case words: {e:#}"))?;
    let world = resolve.select_world(&[pkg], Some("script"))?;
    let mut bytes = core.to_vec();
    wit_component::embed_component_metadata(&mut bytes, &resolve, world, wit_component::StringEncoding::UTF8, false)?;
    let c = wit_component::ComponentEncoder::default().module(&bytes)?.validate(true).encode().context("building the script component")?;
    Ok((c, systems))
}

/// Compile a componentized script with the builtin linked in.
pub(crate) fn compile(engine: &Engine, component: &[u8]) -> anyhow::Result<Component> {
    let wat = ugc_builtin::direct::builtin_wat();
    let mut b = CodeBuilder::new(engine);
    // SAFETY: the builtin is first-party trusted code (`ugc_builtin::direct`)
    // that touches host memory only through the bounds-checked intrinsics,
    // within descriptors whose invariants `Col::set` checks.
    unsafe {
        b.expose_unsafe_intrinsics("unsafe-intrinsics");
        b.compile_time_builtins_binary_or_text(IMPORT_MODULE, wat.as_bytes(), None)?;
    }
    b.wasm_binary_or_text(component, None)?;
    b.compile_component().map_err(|e| anyhow!("compiling script: {e:#}"))
}

pub(crate) fn instantiate(engine: &Engine, c: &Component, limits: StoreLimits, budget: u64) -> anyhow::Result<(Store<DirectState>, CInstance)> {
    let mut store = Store::new(engine, DirectState { h: Header::default(), limits });
    store.limiter(|s| &mut s.limits);
    store.set_epoch_deadline(budget);
    let linker = Linker::<DirectState>::new(engine);
    let inst = linker.instantiate(&mut store, c).map_err(|e| anyhow!("instantiating script: {e:#}"))?;
    Ok((store, inst))
}

/// Byte offsets in Bevy's `Transform` of the guest mirror's ten words
/// (translation xyz, rotation xyzw, scale xyz). Unused word slots repeat
/// word 0, so every slot names an initialized word.
pub(crate) fn transform_words() -> [u32; 16] {
    use bevy_transform::components::Transform;
    use std::mem::offset_of;
    let t = offset_of!(Transform, translation) as u32;
    let r = offset_of!(Transform, rotation) as u32;
    let s = offset_of!(Transform, scale) as u32;
    let w = [t, t + 4, t + 8, r, r + 4, r + 8, r + 12, s, s + 4, s + 8];
    std::array::from_fn(|i| if i < w.len() { w[i] } else { t })
}
