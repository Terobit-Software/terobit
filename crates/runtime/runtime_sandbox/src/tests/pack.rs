//! modules loaded from a real `.tbpk` through `PackRegistry`, the way the
//! plugin loads them: pack read, then every module read, checked, compiled and
//! instantiated

use std::path::{Path, PathBuf};

use bevy::app::App;
use bevy::time::Time;
use runtime_assets::pack::Target;
use runtime_assets::pack::writers::PackWriter;
use runtime_assets::{LoadPackFileEvent, RuntimePackConfig, RuntimePackReaderPlugin};

use crate::{RuntimeSandboxPlugin, RuntimeSandboxResource};

/// a module whose `_terobit_v1_main` stores 42 at address 0, so a test can
/// tell main ran. hand encoded, so the test needs no wat parser
const STORES_42: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version 1
    0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // types: () -> ()
    0x03, 0x02, 0x01, 0x00, // functions: one of type 0
    0x05, 0x03, 0x01, 0x00, 0x01, // memory: min 1 page
    0x07, 0x1d, 0x02, // exports: two
    0x06, b'm', b'e', b'm', b'o', b'r', b'y', 0x02, 0x00, // "memory", memory 0
    0x10, b'_', b't', b'e', b'r', b'o', b'b', b'i', b't', b'_', b'v', b'1', b'_', b'm', b'a', b'i',
    b'n', 0x00, 0x00, // "_terobit_v1_main", function 0
    0x0a, 0x0b, 0x01, 0x09, 0x00, // code: one body, no locals
    0x41, 0x00, 0x41, 0x2a, 0x36, 0x02, 0x00, // i32.store (0, 42)
    0x0b, // end
];

/// a temp path, removed (file or dir) when dropped
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_file(&self.0);
    }
}

fn temp(name: &str) -> Temp {
    Temp(std::env::temp_dir().join(format!(
        "terobit_sandbox_pack_{}_{name}",
        std::process::id()
    )))
}

/// packs a dev directory holding one client module, `self:main`
fn module_pack(dir: &Temp, out: &Path) {
    let modules = dir.0.join("modules");
    std::fs::create_dir_all(&modules).unwrap();
    std::fs::write(modules.join("main.wasm"), STORES_42).unwrap();
    std::fs::write(
        dir.0.join("manifest.toml"),
        "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n\
         [client.modules]\n\"self:main\" = \"modules/main.wasm\"\n",
    )
    .unwrap();
    let mut writer = PackWriter::new();
    writer.load_manifest(dir.0.join("manifest.toml")).unwrap();
    writer.build_tbpk(Target::Client).unwrap();
    writer.write_tbpk_out(out).unwrap();
}

/// the pack reader and sandbox, without the render and update systems, which
/// need resources a headless test doesn't have. the test drives the observers
/// by hand
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((RuntimePackReaderPlugin, RuntimeSandboxPlugin));
    app.insert_resource(Time::<()>::default());
    let mut config = app.world_mut().resource_mut::<RuntimePackConfig>();
    config.set_allow_unsigned(true);
    config.set_require_verified_signature(false);
    app
}

/// triggers a pack load and applies the commands each observer queues: pack
/// read, then one load per module, then the loads themselves
fn load_pack(app: &mut App, path: &Path) {
    app.world_mut().trigger(LoadPackFileEvent {
        path: path.into(),
        target: Target::Client,
    });
    for _ in 0..4 {
        app.world_mut().flush();
    }
}

#[test]
fn module_loads_from_an_archive_and_runs_main() {
    let dir = temp("module_dir");
    let pack = temp("module.tbpk");
    module_pack(&dir, &pack.0);

    let mut app = app();
    load_pack(&mut app, &pack.0);

    let world = app.world_mut();
    let mut sandbox = world.resource_mut::<RuntimeSandboxResource>();
    let RuntimeSandboxResource { instances, .. } = &mut *sandbox;
    assert_eq!(instances.len(), 1, "the module wasn't loaded");
    let module = &mut instances[0];
    assert!(!module.poisoned);
    let memory = module
        .instance
        .get_memory(&mut module.store, "memory")
        .unwrap();
    assert_eq!(memory.data(&module.store)[..4], 42u32.to_le_bytes());
}

#[test]
fn nothing_loads_from_an_archive_the_config_refuses() {
    let dir = temp("refused_dir");
    let pack = temp("refused.tbpk");
    module_pack(&dir, &pack.0);

    let mut app = app();
    app.world_mut()
        .resource_mut::<RuntimePackConfig>()
        .set_allow_unsigned(false);
    load_pack(&mut app, &pack.0);

    assert!(
        app.world()
            .resource::<RuntimeSandboxResource>()
            .instances
            .is_empty()
    );
}
