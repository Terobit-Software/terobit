//! the registry, `PackAssets` and the `pack://` source serving a built
//! `.tbpk`, in a headless Bevy app

use std::path::{Path, PathBuf};

use bevy::asset::io::{AssetReader, AssetReaderError, Reader};
use bevy::asset::{AssetLoader, LoadContext, LoadState, LoadedFolder};
use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::reflect::TypePath;

use crate::pack::writers::PackWriter;
use crate::pack::{AssetHandle, Target};
use crate::registry::{PackAssetReader, PackAssets, PackFileError, PackRegistry, UnknownHandle};
use crate::{LoadPackFileEvent, RuntimePackConfig, RuntimePackReaderPlugin};

fn basic1() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/examples/source_to_tbpk/basic1")
}

/// a temp path, removed (file or dir) when dropped
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("terobit_registry_{}_{name}", std::process::id())))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_file(&self.0);
    }
}

/// packs the client side of the dev directory `manifest` is in
fn pack(manifest: &Path, name: &str) -> Temp {
    let mut writer = PackWriter::new();
    writer.load_manifest(manifest.to_path_buf()).unwrap();
    writer.build_tbpk(Target::Client).unwrap();
    let out = Temp::new(name);
    writer.write_tbpk_out(&out.0).unwrap();
    out
}

#[derive(Asset, TypePath)]
struct Bytes(Vec<u8>);

#[derive(TypePath)]
struct BytesLoader;

impl AssetLoader for BytesLoader {
    type Asset = Bytes;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> Result<Bytes, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Ok(Bytes(bytes))
    }

    fn extensions(&self) -> &[&str] {
        &["obj", "mtl", "gif", "mp3", "txt"]
    }
}

/// a client app that reads unsigned archives, with `pack` loaded
fn app(pack: &Path) -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        RuntimePackReaderPlugin,
        AssetPlugin::default(),
    ))
    .init_asset::<Bytes>()
    .register_asset_loader(BytesLoader);
    app.finish();
    app.cleanup();
    {
        let mut config = app.world_mut().resource_mut::<RuntimePackConfig>();
        config.set_allow_unsigned(true);
        config.set_require_verified_signature(false);
    }
    load(&mut app, pack);
    app
}

fn load(app: &mut App, pack: &Path) {
    app.world_mut().trigger(LoadPackFileEvent {
        path: pack.into(),
        target: Target::Client,
    });
    app.update();
}

/// runs the app until `handle` settles, `None` if it failed
fn wait_for(app: &mut App, handle: &Handle<Bytes>) -> Option<Vec<u8>> {
    for _ in 0..10_000 {
        app.update();
        match app.world().resource::<AssetServer>().load_state(handle) {
            LoadState::Loaded => {
                let assets = app.world().resource::<Assets<Bytes>>();
                return assets.get(handle).map(|bytes| bytes.0.clone());
            }
            LoadState::Failed(_) => return None,
            _ => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
    panic!("asset didn't finish loading");
}

fn by_handle(app: &mut App, id: &str) -> Result<Handle<Bytes>, UnknownHandle> {
    let handle: AssetHandle = id.parse().unwrap();
    app.world_mut()
        .run_system_once(move |assets: PackAssets| assets.load(&handle))
        .unwrap()
}

fn by_path(app: &App, path: &str) -> Handle<Bytes> {
    app.world().resource::<AssetServer>().load(path.to_owned())
}

#[test]
fn assets_load_from_an_archive_by_handle_and_path() {
    let pack = pack(&basic1().join("manifest.toml"), "assets.tbpk");
    let mut app = app(&pack.0);

    for (id, path) in [
        ("self:cube", "meshes/mesh.obj"),
        ("self:cube/material", "meshes/mesh.mtl"),
        ("self:car", "images/car.gif"),
    ] {
        let expected = std::fs::read(basic1().join(path)).unwrap();
        let handle = by_handle(&mut app, id).unwrap();
        assert!(
            wait_for(&mut app, &handle) == Some(expected.clone()),
            "{id}"
        );
        let handle = by_path(&app, &format!("pack://{path}"));
        assert!(wait_for(&mut app, &handle) == Some(expected), "{path}");
    }
}

#[test]
fn every_client_asset_loads_at_once() {
    let pack = pack(&basic1().join("manifest.toml"), "many.tbpk");
    let mut app = app(&pack.0);
    let paths = ["meshes/mesh.obj", "meshes/mesh.mtl", "images/car.gif"];
    // started together, so the reads run on the blocking pool at once
    let handles: Vec<Handle<Bytes>> = paths
        .iter()
        .map(|path| by_path(&app, &format!("pack://{path}")))
        .collect();
    for (path, handle) in paths.iter().zip(&handles) {
        let expected = std::fs::read(basic1().join(path)).unwrap();
        assert!(wait_for(&mut app, handle) == Some(expected), "{path}");
    }
}

#[test]
fn concurrent_registry_reads_are_right() {
    let pack = pack(&basic1().join("manifest.toml"), "threads.tbpk");
    let app = app(&pack.0);
    let registry = app.world().resource::<PackRegistry>().clone();
    let paths = ["meshes/mesh.obj", "meshes/mesh.mtl", "images/car.gif"];
    let threads: Vec<_> = (0..12)
        .map(|i| {
            let registry = registry.clone();
            let path = paths[i % paths.len()];
            std::thread::spawn(move || {
                let expected = std::fs::read(basic1().join(path)).unwrap();
                for _ in 0..3 {
                    let got = registry.read(path).unwrap();
                    assert!(got == expected, "{path}");
                }
            })
        })
        .collect();
    for thread in threads {
        assert!(thread.join().is_ok(), "a reader thread panicked");
    }
}

#[test]
fn server_and_unknown_assets_dont_load() {
    let pack = pack(&basic1().join("manifest.toml"), "unknown.tbpk");
    let mut app = app(&pack.0);

    assert!(by_handle(&mut app, "self:music").is_err());
    assert!(by_handle(&mut app, "self:nope").is_err());
    for path in ["pack://audio/music.mp3", "pack://nope.txt"] {
        let handle = by_path(&app, path);
        assert!(wait_for(&mut app, &handle).is_none(), "{path}");
    }

    // paths Bevy itself won't hand to a reader, straight to the reader and
    // the registry
    let registry = app.world().resource::<PackRegistry>().clone();
    let reader = PackAssetReader(registry.clone());
    for path in [
        "audio/music.mp3",
        "nope.txt",
        "../manifest.toml",
        "meshes",
        "meshes/",
        "/meshes/mesh.obj",
        "",
    ] {
        let read = bevy::tasks::block_on(reader.read(Path::new(path))).err();
        assert!(
            matches!(read, Some(AssetReaderError::NotFound(_))),
            "{path}: {read:?}"
        );
        assert!(
            matches!(registry.read(path), Err(PackFileError::NotInPack { .. })),
            "{path}"
        );
    }
    assert!(matches!(
        registry.read_module(&"self:main".parse().unwrap()),
        Err(PackFileError::UnknownModule { .. })
    ));
}

#[test]
fn folders_load_from_the_manifest_file_list() {
    let pack = pack(&basic1().join("manifest.toml"), "folder.tbpk");
    let mut app = app(&pack.0);
    let folder: Handle<LoadedFolder> = app
        .world()
        .resource::<AssetServer>()
        .load_folder("pack://meshes");
    for _ in 0..10_000 {
        app.update();
        match app.world().resource::<AssetServer>().load_state(&folder) {
            LoadState::Loaded => break,
            LoadState::Failed(e) => panic!("{e}"),
            _ => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
    let folders = app.world().resource::<Assets<LoadedFolder>>();
    let loaded = folders.get(&folder).unwrap();
    let mut paths: Vec<String> = loaded
        .handles
        .iter()
        .filter_map(|h| h.path().map(|p| p.path().to_string_lossy().into_owned()))
        .collect();
    paths.sort();
    assert_eq!(paths, ["meshes/mesh.mtl", "meshes/mesh.obj"]);
}

#[test]
fn loading_a_second_pack_replaces_the_first() {
    let first = pack(&basic1().join("manifest.toml"), "first.tbpk");
    let dir = Temp::new("second_dir");
    std::fs::create_dir_all(&dir.0).unwrap();
    std::fs::write(dir.0.join("other.txt"), b"second pack").unwrap();
    std::fs::write(
        dir.0.join("manifest.toml"),
        "realm_id = 1\nowner_id = 1\npack_version = 2\naccess = \"free\"\n\
         [assets]\n\"self:other\" = \"other.txt\"\n",
    )
    .unwrap();
    let second = pack(&dir.0.join("manifest.toml"), "second.tbpk");

    let mut app = app(&first.0);
    // resolved, not loaded: once Bevy has loaded a path it serves it from its
    // own cache, whatever pack is loaded after
    let car: AssetHandle = "self:car".parse().unwrap();
    assert!(
        app.world()
            .resource::<PackRegistry>()
            .resolve(&car)
            .is_some()
    );
    // a source taken before the swap keeps reading the first pack
    let before = app.world().resource::<PackRegistry>().source();

    load(&mut app, &second.0);

    assert!(by_handle(&mut app, "self:car").is_err());
    assert!(by_handle(&mut app, "self:cube").is_err());
    let handle = by_path(&app, "pack://images/car.gif");
    assert!(wait_for(&mut app, &handle).is_none());
    let handle = by_handle(&mut app, "self:other").unwrap();
    assert_eq!(
        wait_for(&mut app, &handle).as_deref(),
        Some(&b"second pack"[..])
    );

    assert!(before.read("images/car.gif").is_ok());
}
