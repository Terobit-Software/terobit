use bevy::{
    ecs::system::{Res, ResMut},
    prelude::On,
};
use runtime_assets::{
    assets_dir::{types::AssetHandle, PackRegistry},
    PackSuccessfullyLoadedEvent,
};
use runtime_consts::sandbox::loading::MODULE_ABI_SUPPORT;
use tracing::error;

use crate::{ModuleEntry, RuntimeSandboxResources};

fn load_module(
    handle: &AssetHandle,
    resources: &mut RuntimeSandboxResources,
    registry: &PackRegistry,
) {
    tracing::info!(
        "Loading a module with handle: `{}` into the sandbox",
        handle
    );

    let Some((path, entry)) = registry.resolve_handle_and_entry(handle) else {
        error!(
            "Could not resolve handle to path while loading module, handle was `{}`",
            handle
        );
        return;
    };

    let Some(data) = entry.source.resolve_path(path) else {
        error!(
            "Could not resolve handle to source while loading module, handle was `{}` and path was `{}`",
            handle,
            path.display()
        );
        return;
    };

    let module = match wasmtime::Module::from_binary(&resources.engine, &data) {
        Ok(v) => v,
        Err(e) => {
            error!("Failed to create module from binary, error {e}");
            return;
        }
    };

    let systems = module
        .exports()
        .filter_map(|v| {
            v.name()
                .strip_prefix(terobit_abi::exports::SYSTEM_FN_PREFIX)?
                .strip_suffix(terobit_abi::exports::SYSTEM_META_FN_SUFFIX)
                .map(str::to_owned)
        })
        .collect::<Vec<String>>();

    let instance = match resources.linker.instantiate(&mut resources.store, &module) {
        Ok(v) => v,
        Err(e) => {
            error!("Failed to create instantiate from module, error {e}");
            return;
        }
    };

    let major_v: i32 = match instance
        .get_typed_func(&mut resources.store, terobit_abi::exports::VERSION_MAJOR_FN)
    {
        Ok(func) => match func.call(&mut resources.store, ()) {
            Ok(v) => v,
            Err(e) => {
                error!("Failed to call abi function, error {e}");
                return;
            }
        },
        Err(e) => {
            error!("Failed to get typed func for abi, error {e}");
            return;
        }
    };

    if !MODULE_ABI_SUPPORT.contains(&major_v) {
        error!(
            "Abi version is outside of range of `{:?}`, expected value within range, found {}",
            MODULE_ABI_SUPPORT, major_v
        );
        return;
    }

    let entry = ModuleEntry {
        instance,
        system_names: systems,
    };

    resources.entries.push(entry);

    tracing::info!(
        "Module with handle: `{}` and abi version: `{}` successfully loaded into the sandbox",
        handle,
        major_v
    );
}

pub(crate) fn new_pack_loaded_observer(
    event: On<PackSuccessfullyLoadedEvent>,
    registry: Res<PackRegistry>,
    mut resources: ResMut<RuntimeSandboxResources>,
) {
    let modules = &event.modules;

    for module in modules {
        load_module(module, &mut resources, &registry);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        path::{Path, PathBuf},
    };

    use bevy::app::App;
    use runtime_assets::assets_dir::{
        types::{
            ManifestLoadError, ManifestLoadInfoV1, ManifestRequestV1, ManifestSideV1,
            ManifestTypeV1, ManifestV1,
        },
        AccessLevelV1,
    };

    use super::*;
    use crate::RuntimeSandboxPlugin;

    /// An in-memory pack. A module of `None` has a path but no data.
    struct FakePack {
        namespace: &'static str,
        modules: HashMap<&'static str, (PathBuf, Option<Vec<u8>>)>,
    }

    impl FakePack {
        fn new(namespace: &'static str, modules: &[(&'static str, Option<Vec<u8>>)]) -> Self {
            Self {
                namespace,
                modules: modules
                    .iter()
                    .map(|(name, data)| (*name, (PathBuf::from(name), data.clone())))
                    .collect(),
            }
        }
    }

    impl ManifestV1 for FakePack {
        fn access_level(&self) -> &AccessLevelV1 {
            &AccessLevelV1::Free
        }
        fn manifest_type(&self) -> &ManifestTypeV1 {
            &ManifestTypeV1::Source
        }
        fn resolve_handle(&self, handle: &AssetHandle) -> Option<&Path> {
            self.modules.get(handle.handle()).map(|m| m.0.as_path())
        }
        fn resolve_path(&self, path: &Path) -> Option<Vec<u8>> {
            self.modules.values().find(|m| m.0 == path)?.1.clone()
        }
        fn from_absolute_path(
            path: &Path,
            _info: ManifestLoadInfoV1,
        ) -> Result<Self, ManifestLoadError> {
            Err(ManifestLoadError::NoParentDirectory {
                path: path.to_path_buf(),
            })
        }
        fn get_request(&self) -> ManifestRequestV1 {
            ManifestRequestV1 {
                namespace: self.namespace.to_owned(),
            }
        }
        fn list_modules(&self) -> Vec<AssetHandle> {
            Vec::new()
        }
        fn list_assets(&self) -> Vec<AssetHandle> {
            Vec::new()
        }
        fn represents(&self) -> &ManifestSideV1 {
            &ManifestSideV1::Client
        }
    }

    /// Lengths here are always under 128, so they fit in one LEB128 byte.
    fn len(n: usize) -> u8 {
        let n = u8::try_from(n).unwrap();
        assert!(n < 128);
        n
    }

    fn section(id: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![id, len(body.len())];
        out.extend(body);
        out
    }

    /// Encodes an `i32.const` operand, which wasm stores as signed LEB128.
    fn sleb128(mut n: i32) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = n.to_le_bytes()[0] & 0x7f;
            n >>= 7;
            let sign_bit_set = byte & 0x40 != 0;
            if (n == 0 && !sign_bit_set) || (n == -1 && sign_bit_set) {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    /// A valid wasm module with one empty function, exported under every name.
    /// With a version, it also exports a version function returning it.
    fn wasm_with_version(version: Option<i32>, exports: &[&str]) -> Vec<u8> {
        let mut functions: Vec<(&str, u8)> = exports.iter().map(|name| (*name, 0)).collect();
        if version.is_some() {
            functions.push((terobit_abi::exports::VERSION_MAJOR_FN, 1));
        }

        let mut names = vec![len(functions.len())];
        for (name, index) in functions {
            names.push(len(name.len()));
            names.extend(name.as_bytes());
            names.extend([0, index]);
        }

        let mut version_body = vec![0, 0x41]; // no locals, i32.const
        version_body.extend(sleb128(version.unwrap_or_default()));
        version_body.push(0x0b);
        let mut code = vec![2, 2, 0, 0x0b]; // two bodies, the first is empty
        code.push(len(version_body.len()));
        code.extend(version_body);

        let mut out = b"\0asm\x01\0\0\0".to_vec();
        // type 0: () -> (), type 1: () -> i32
        out.extend(section(1, &[2, 0x60, 0, 0, 0x60, 0, 1, 0x7f]));
        out.extend(section(3, &[2, 0, 1])); // function n has type n
        out.extend(section(7, &names));
        out.extend(section(10, &code));
        out
    }

    /// A module with a supported version, exporting every name.
    fn wasm(exports: &[&str]) -> Vec<u8> {
        wasm_with_version(Some(*MODULE_ABI_SUPPORT.start()), exports)
    }

    /// A valid wasm module importing a function the host doesn't provide.
    fn wasm_with_missing_import() -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        out.extend(section(1, &[1, 0x60, 0, 0]));
        out.extend(section(2, &[1, 1, b'x', 1, b'y', 0, 0]));
        out
    }

    fn app_with(packs: Vec<FakePack>) -> App {
        let mut registry = PackRegistry::default();
        for pack in packs {
            registry.insert_entry(pack).unwrap();
        }
        let mut app = App::new();
        app.insert_resource(registry);
        app.add_plugins(RuntimeSandboxPlugin);
        app
    }

    /// Announces a pack as loaded, with these modules.
    fn announce(app: &mut App, namespace: &str, modules: &[&str]) {
        app.world_mut().trigger(PackSuccessfullyLoadedEvent {
            namespace: namespace.to_owned(),
            modules: modules
                .iter()
                .map(|m| AssetHandle::new(namespace.to_owned(), (*m).to_owned()))
                .collect(),
        });
        app.world_mut().flush();
    }

    /// The system names of every registered module, in order.
    fn systems(app: &App) -> Vec<Vec<String>> {
        app.world()
            .resource::<RuntimeSandboxResources>()
            .entries
            .iter()
            .map(|e| e.system_names.clone())
            .collect()
    }

    /// Loads one module and returns the registered system names.
    fn load_one(data: Option<Vec<u8>>) -> Vec<Vec<String>> {
        let mut app = app_with(vec![FakePack::new("basic", &[("a", data)])]);
        announce(&mut app, "basic", &["a"]);
        systems(&app)
    }

    #[test]
    fn starts_with_no_modules() {
        assert!(systems(&app_with(Vec::new())).is_empty());
    }

    #[test]
    fn system_name_comes_from_its_meta_export() {
        let data = wasm(&["__system_move_cubes_meta", "__system_move_cubes_entry"]);
        assert_eq!(load_one(Some(data)), [["move_cubes"]]);
    }

    #[test]
    fn every_system_in_a_module_is_found() {
        let data = wasm(&["__system_a_meta", "__system_b_meta", "__system_c_meta"]);
        let mut found = load_one(Some(data)).remove(0);
        found.sort();
        assert_eq!(found, ["a", "b", "c"]);
    }

    #[test]
    fn exports_that_are_not_systems_are_ignored() {
        let data = wasm(&[
            "__system_only_entry",
            "other_meta",
            "add",
            "__system_real_meta",
        ]);
        assert_eq!(load_one(Some(data)), [["real"]]);
    }

    #[test]
    fn a_system_name_may_contain_the_affixes() {
        let data = wasm(&["__system_a_meta_meta"]);
        assert_eq!(load_one(Some(data)), [["a_meta"]]);
    }

    #[test]
    fn a_module_without_systems_is_still_registered() {
        assert_eq!(load_one(Some(wasm(&["add"]))), [Vec::<String>::new()]);
    }

    #[test]
    fn invalid_wasm_is_not_registered() {
        for bad in [Vec::new(), b"not wasm".to_vec(), b"\0asm".to_vec()] {
            assert!(load_one(Some(bad)).is_empty());
        }
    }

    #[test]
    fn a_module_with_an_unknown_import_is_not_registered() {
        assert!(load_one(Some(wasm_with_missing_import())).is_empty());
    }

    #[test]
    fn every_supported_version_is_registered() {
        for version in MODULE_ABI_SUPPORT {
            let data = wasm_with_version(Some(version), &["__system_a_meta"]);
            assert_eq!(load_one(Some(data)), [["a"]], "version {version}");
        }
    }

    #[test]
    fn a_version_below_the_supported_range_is_not_registered() {
        for version in [MODULE_ABI_SUPPORT.start() - 1, i32::MIN] {
            let data = wasm_with_version(Some(version), &["__system_a_meta"]);
            assert!(load_one(Some(data)).is_empty(), "version {version}");
        }
    }

    #[test]
    fn a_version_above_the_supported_range_is_not_registered() {
        for version in [MODULE_ABI_SUPPORT.end() + 1, i32::MAX] {
            let data = wasm_with_version(Some(version), &["__system_a_meta"]);
            assert!(load_one(Some(data)).is_empty(), "version {version}");
        }
    }

    #[test]
    fn a_module_without_a_version_is_not_registered() {
        let data = wasm_with_version(None, &["__system_a_meta"]);
        assert!(load_one(Some(data)).is_empty());
    }

    #[test]
    fn a_module_without_data_is_not_registered() {
        assert!(load_one(None).is_empty());
    }

    #[test]
    fn unknown_handles_are_not_registered() {
        let mut app = app_with(vec![FakePack::new("basic", &[])]);
        announce(&mut app, "basic", &["nope"]);
        announce(&mut app, "missing", &["nope"]);
        assert!(systems(&app).is_empty());
    }

    #[test]
    fn a_bad_module_does_not_stop_the_rest() {
        let mut app = app_with(vec![FakePack::new(
            "basic",
            &[
                ("bad", Some(b"not wasm".to_vec())),
                ("good", Some(wasm(&["__system_good_meta"]))),
            ],
        )]);
        announce(&mut app, "basic", &["bad", "good"]);
        assert_eq!(systems(&app), [["good"]]);
    }

    #[test]
    fn modules_from_several_packs_are_all_kept() {
        let mut app = app_with(vec![
            FakePack::new("first", &[("a", Some(wasm(&["__system_one_meta"])))]),
            FakePack::new("second", &[("a", Some(wasm(&["__system_two_meta"])))]),
        ]);
        announce(&mut app, "first", &["a"]);
        announce(&mut app, "second", &["a"]);
        assert_eq!(systems(&app), [["one"], ["two"]]);
    }
}
