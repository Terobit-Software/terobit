//! Checks the documented behavior of `LoadPackFromPathEvent` and
//! `PackSuccessfullyLoadedEvent`. Needs python to build the modules.

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use bevy::{
        app::{App, TaskPoolPlugin},
        prelude::{On, ResMut, Resource},
    };
    use runtime_assets::{
        assets_dir::{types::AssetHandle, PackRegistry},
        LoadPackFromPathEvent, PackSuccessfullyLoadedEvent, RuntimeAssetsPlugins,
    };

    /// `(namespace, module handles)` of every successful load.
    #[derive(Resource, Default)]
    struct Loaded(Vec<(String, Vec<String>)>);

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((TaskPoolPlugin::default(), RuntimeAssetsPlugins));
        app.init_resource::<Loaded>();
        app.add_observer(
            |event: On<PackSuccessfullyLoadedEvent>, mut loaded: ResMut<Loaded>| {
                let modules = event.modules.iter().map(ToString::to_string).collect();
                loaded.0.push((event.namespace.clone(), modules));
            },
        );
        app
    }

    fn load(app: &mut App, path: &Path) {
        app.world_mut().trigger(LoadPackFromPathEvent {
            path: path.to_path_buf(),
        });
        app.world_mut().flush();
    }

    fn loaded(app: &App) -> &[(String, Vec<String>)] {
        &app.world().resource::<Loaded>().0
    }

    fn is_registered(app: &App, namespace: &str) -> bool {
        app.world()
            .resource::<PackRegistry>()
            .resolve_entry(&AssetHandle::from(format!("{namespace}:any")))
            .is_some()
    }

    /// A pack whose client module `cmod` runs `build_py`. The server module
    /// has no files, so building it would fail.
    fn pack(name: &str, namespace: &str, build_py: &str) -> PathBuf {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        fs::create_dir_all(root.join("cmod")).unwrap();
        fs::write(root.join("cmod/build.py"), build_py).unwrap();
        fs::write(
            root.join("manifest.toml"),
            format!(
                r#"
[package]
realm_id = 1
version = 1
access = "free"
namespace = "{namespace}"
[client]
modules = {{ cmod = {{ path = "cmod" }} }}
assets = {{}}
[server]
modules = {{ smod = {{ path = "smod" }} }}
assets = {{}}
"#
            ),
        )
        .unwrap();
        root
    }

    const BUILD_OK: &str = "\
from pathlib import Path
(Path(__file__).resolve().parent / 'module.wasm').write_bytes(b'built')
";

    #[test]
    fn plugins_add_an_empty_registry() {
        let app = app();
        assert!(app.world().contains_resource::<PackRegistry>());
        assert!(!is_registered(&app, "basic"));
    }

    #[test]
    fn loading_a_directory_builds_registers_and_announces_it() {
        let root = pack("load_ok", "basic", BUILD_OK);
        let mut app = app();
        load(&mut app, &root);
        assert_eq!(
            loaded(&app),
            [("basic".to_owned(), vec!["basic:cmod".to_owned()])]
        );
        assert!(is_registered(&app, "basic"));
        assert!(
            root.join("cmod/module.wasm").is_file(),
            "the module wasn't built"
        );
    }

    #[test]
    fn a_missing_path_loads_nothing() {
        let mut app = app();
        load(
            &mut app,
            &Path::new(env!("CARGO_TARGET_TMPDIR")).join("load_no_such_dir"),
        );
        assert!(loaded(&app).is_empty());
    }

    #[test]
    fn a_directory_without_a_manifest_loads_nothing() {
        let root = pack("load_no_manifest", "basic", BUILD_OK);
        fs::remove_file(root.join("manifest.toml")).unwrap();
        let mut app = app();
        load(&mut app, &root);
        assert!(loaded(&app).is_empty());
        assert!(!is_registered(&app, "basic"));
    }

    #[test]
    fn a_failed_build_is_not_registered_or_announced() {
        let root = pack("load_bad_build", "basic", "import sys\nsys.exit(1)\n");
        let mut app = app();
        load(&mut app, &root);
        assert!(loaded(&app).is_empty());
        assert!(!is_registered(&app, "basic"));
    }

    #[test]
    fn a_taken_namespace_is_not_announced_again() {
        let first = pack("load_dup_a", "basic", BUILD_OK);
        let second = pack("load_dup_b", "basic", BUILD_OK);
        let mut app = app();
        load(&mut app, &first);
        load(&mut app, &second);
        assert_eq!(loaded(&app).len(), 1);
    }

    #[test]
    fn packs_with_different_namespaces_both_load() {
        let first = pack("load_two_a", "first", BUILD_OK);
        let second = pack("load_two_b", "second", BUILD_OK);
        let mut app = app();
        load(&mut app, &first);
        load(&mut app, &second);
        assert_eq!(loaded(&app).len(), 2);
        assert!(is_registered(&app, "first"));
        assert!(is_registered(&app, "second"));
    }

    #[test]
    fn a_failed_load_does_not_block_the_next_one() {
        let bad = pack("load_retry_bad", "basic", "import sys\nsys.exit(1)\n");
        let good = pack("load_retry_good", "basic", BUILD_OK);
        let mut app = app();
        load(&mut app, &bad);
        load(&mut app, &good);
        assert_eq!(loaded(&app).len(), 1);
    }
}
