//! Spec: the `ManifestV1` trait docs, as implemented by `SourceManifestV1`.

use std::path::Path;

use runtime_assets_dir::{
    types::{
        AssetHandle, ManifestLoadError, ManifestLoadInfoV1, ManifestSideV1, ManifestTypeV1,
        ManifestV1, SourceManifestV1,
    },
    AccessLevelV1,
};

use crate::common::{sorted, PackDir, BUILD_OK, TWO_SIDES};

fn two_sides(name: &str) -> PackDir {
    PackDir::new(name).file("manifest.toml", TWO_SIDES)
}

fn load(dir: &PackDir, side: ManifestSideV1) -> Result<SourceManifestV1, ManifestLoadError> {
    SourceManifestV1::from_absolute_path(&dir.manifest_path(), ManifestLoadInfoV1 { side })
}

/// `TWO_SIDES` plus an asset for both sides.
fn with_shared() -> String {
    format!("{TWO_SIDES}\n[shared.assets]\nasset3 = {{ path = \"assets/three.txt\" }}\n")
}

// Listing

#[test]
fn lists_only_modules_of_its_side() {
    let dir = two_sides("src_list_modules");
    assert_eq!(
        sorted(&dir.source(ManifestSideV1::Client).list_modules()),
        ["basic:mod1"]
    );
    assert_eq!(
        sorted(&dir.source(ManifestSideV1::Server).list_modules()),
        ["basic:mod2"]
    );
}

#[test]
fn lists_only_assets_of_its_side() {
    let dir = two_sides("src_list_assets");
    assert_eq!(
        sorted(&dir.source(ManifestSideV1::Client).list_assets()),
        ["basic:asset1"]
    );
    assert_eq!(
        sorted(&dir.source(ManifestSideV1::Server).list_assets()),
        ["basic:asset2"]
    );
}

#[test]
fn every_listed_handle_resolves() {
    let dir = two_sides("src_listed_resolve");
    for side in [ManifestSideV1::Client, ManifestSideV1::Server] {
        let m = dir.source(side);
        for h in m.list_modules().iter().chain(&m.list_assets()) {
            assert!(
                m.resolve_handle(h).is_some(),
                "`{h}` is listed but doesn't resolve"
            );
        }
    }
}

// `basic1/manifest.toml` documents `[shared.assets]` as "Assets for both the
// client and server".

#[test]
fn shared_assets_are_listed_on_both_sides() {
    let dir = PackDir::new("src_shared_list").file("manifest.toml", with_shared());
    for side in [ManifestSideV1::Client, ManifestSideV1::Server] {
        let m = dir.source(side);
        let listed = sorted(&m.list_assets());
        assert!(
            listed.contains(&"basic:asset3".to_owned()),
            "missing for {:?}: {listed:?}",
            m.side
        );
    }
}

#[test]
fn shared_assets_resolve_on_both_sides() {
    let dir = PackDir::new("src_shared_resolve").file("manifest.toml", with_shared());
    for side in [ManifestSideV1::Client, ManifestSideV1::Server] {
        let m = dir.source(side);
        assert_eq!(
            m.resolve_handle(&AssetHandle::from("basic:asset3")),
            Some(Path::new("assets/three.txt")),
            "for {:?}",
            m.side
        );
    }
}

// Resolving

#[test]
fn resolves_modules_and_assets_to_their_paths() {
    let m = two_sides("src_resolve").source(ManifestSideV1::Client);
    assert_eq!(
        m.resolve_handle(&AssetHandle::from("basic:mod1")),
        Some(Path::new("modules/mod1"))
    );
    assert_eq!(
        m.resolve_handle(&AssetHandle::from("basic:asset1")),
        Some(Path::new("assets/one.txt"))
    );
}

#[test]
fn does_not_resolve_unknown_or_other_side_handles() {
    let m = two_sides("src_resolve_none").source(ManifestSideV1::Client);
    for h in ["basic:nope", "basic:mod2", "basic:asset2"] {
        assert!(
            m.resolve_handle(&AssetHandle::from(h)).is_none(),
            "`{h}` resolved"
        );
    }
}

#[test]
fn resolve_path_reads_a_file() {
    let m = two_sides("src_path_file")
        .file("assets/one.txt", b"\x00raw\xff")
        .source(ManifestSideV1::Client);
    assert_eq!(
        m.resolve_path(Path::new("assets/one.txt")).unwrap(),
        b"\x00raw\xff"
    );
}

#[test]
fn resolve_path_reads_module_wasm_from_a_directory() {
    let m = two_sides("src_path_dir")
        .file("modules/mod1/module.wasm", b"wasm")
        .source(ManifestSideV1::Client);
    assert_eq!(m.resolve_path(Path::new("modules/mod1")).unwrap(), b"wasm");
}

#[test]
fn resolve_path_is_none_when_nothing_is_there() {
    let m = two_sides("src_path_none")
        .file("modules/mod1/build.py", "")
        .source(ManifestSideV1::Client);
    assert!(m.resolve_path(Path::new("assets/one.txt")).is_none());
    assert!(
        m.resolve_path(Path::new("modules/mod1")).is_none(),
        "no module.wasm in there"
    );
}

// Metadata

#[test]
fn requests_the_namespace_from_the_toml() {
    let m = two_sides("src_request").source(ManifestSideV1::Client);
    assert_eq!(m.get_request().namespace, "basic");
}

#[test]
fn is_a_source_manifest_for_its_side() {
    let dir = two_sides("src_type");
    let client = dir.source(ManifestSideV1::Client);
    assert!(matches!(client.manifest_type(), ManifestTypeV1::Source));
    assert!(matches!(client.represents(), ManifestSideV1::Client));
    assert!(matches!(
        dir.source(ManifestSideV1::Server).represents(),
        ManifestSideV1::Server
    ));
}

#[test]
fn free_access_level_is_reported() {
    let m = two_sides("src_access_free").source(ManifestSideV1::Client);
    assert!(matches!(m.access_level(), AccessLevelV1::Free));
}

#[test]
fn licensed_access_level_is_reported() {
    let m = PackDir::new("src_access_licensed")
        .file(
            "manifest.toml",
            TWO_SIDES.replace("\"free\"", "\"licensed\""),
        )
        .source(ManifestSideV1::Client);
    assert!(matches!(m.access_level(), AccessLevelV1::Licensed));
}

// Loading

#[test]
fn loading_sets_root_to_the_manifest_folder() {
    let dir = two_sides("src_load_root").file("modules/mod1/build.py", BUILD_OK);
    assert_eq!(load(&dir, ManifestSideV1::Client).unwrap().root, dir.root);
}

#[test]
fn loading_builds_only_the_requested_side() {
    let dir = two_sides("src_load_side")
        .file("modules/mod1/build.py", BUILD_OK)
        .file("modules/mod2/build.py", BUILD_OK);
    let m = load(&dir, ManifestSideV1::Server).unwrap();
    assert!(matches!(m.represents(), ManifestSideV1::Server));
    assert!(dir.root.join("modules/mod2/module.wasm").is_file());
    assert!(!dir.root.join("modules/mod1/module.wasm").exists());
}

#[test]
fn loading_a_missing_manifest_is_a_source_manifest_error() {
    let dir = PackDir::new("src_load_missing");
    let e = load(&dir, ManifestSideV1::Client).unwrap_err();
    assert!(
        matches!(&e, ManifestLoadError::SourceManifest { path, .. } if *path == dir.manifest_path()),
        "{e:?}"
    );
}

#[test]
fn a_module_that_fails_to_build_fails_the_load() {
    let dir =
        two_sides("src_load_bad_build").file("modules/mod1/build.py", "import sys\nsys.exit(1)\n");
    let e = load(&dir, ManifestSideV1::Client).unwrap_err();
    assert!(
        matches!(&e, ManifestLoadError::SourcePrepFailure { path, .. } if *path == dir.manifest_path()),
        "{e:?}"
    );
}
