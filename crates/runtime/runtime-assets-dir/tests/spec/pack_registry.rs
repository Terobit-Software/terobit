//! Spec: the method docs on `PackRegistry`.

use std::path::Path;

use runtime_assets_dir::{
    types::{AssetHandle, ManifestSideV1, SourceManifestV1},
    PackRegistry, PackRegistryInsertError,
};

use crate::common::{PackDir, TWO_SIDES};

/// A client pack with the given namespace.
fn pack(dir: &str, namespace: &str) -> SourceManifestV1 {
    PackDir::new(dir)
        .file(
            "manifest.toml",
            TWO_SIDES.replace("\"basic\"", &format!("\"{namespace}\"")),
        )
        .source(ManifestSideV1::Client)
}

#[test]
fn empty_registry_resolves_nothing() {
    let r = PackRegistry::default();
    let h = AssetHandle::from("basic:asset1");
    assert!(r.resolve_handle(&h).is_none());
    assert!(r.resolve_handle_and_entry(&h).is_none());
    assert!(r.resolve_entry(&h).is_none());
}

#[test]
fn inserted_pack_resolves() {
    let mut r = PackRegistry::default();
    r.insert_entry(pack("reg_insert", "basic")).unwrap();
    let h = AssetHandle::from("basic:asset1");
    assert_eq!(r.resolve_handle(&h), Some(Path::new("assets/one.txt")));

    let (path, entry) = r.resolve_handle_and_entry(&h).unwrap();
    assert_eq!(path, Path::new("assets/one.txt"));
    assert_eq!(entry.source.get_request().namespace, "basic");
}

#[test]
fn unknown_handle_resolves_to_its_entry_but_no_path() {
    let mut r = PackRegistry::default();
    r.insert_entry(pack("reg_unknown", "basic")).unwrap();
    let h = AssetHandle::from("basic:nope");
    assert!(r.resolve_handle(&h).is_none());
    assert!(r.resolve_handle_and_entry(&h).is_none());
    assert!(r.resolve_entry(&h).is_some());
}

#[test]
fn unknown_namespace_resolves_to_nothing() {
    let mut r = PackRegistry::default();
    r.insert_entry(pack("reg_unknown_ns", "basic")).unwrap();
    let h = AssetHandle::from("other:asset1");
    assert!(r.resolve_handle(&h).is_none());
    assert!(r.resolve_entry(&h).is_none());
}

#[test]
fn each_namespace_resolves_to_its_own_pack() {
    let mut r = PackRegistry::default();
    r.insert_entry(pack("reg_two_a", "first")).unwrap();
    r.insert_entry(pack("reg_two_b", "second")).unwrap();
    for ns in ["first", "second"] {
        let entry = r
            .resolve_entry(&AssetHandle::from(format!("{ns}:asset1")))
            .unwrap();
        assert_eq!(entry.source.get_request().namespace, ns);
    }
}

#[test]
fn a_taken_namespace_is_rejected() {
    let mut r = PackRegistry::default();
    r.insert_entry(pack("reg_taken_a", "basic")).unwrap();
    let e = r.insert_entry(pack("reg_taken_b", "basic")).unwrap_err();
    let PackRegistryInsertError::NamespaceTaken { namespace } = e;
    assert_eq!(namespace, "basic");
}

/// Namespaces are first-come-first-served.
#[test]
fn the_first_pack_keeps_a_contested_namespace() {
    let first = PackDir::new("reg_first").file(
        "manifest.toml",
        TWO_SIDES.replace("assets/one.txt", "assets/first.txt"),
    );
    let mut r = PackRegistry::default();
    r.insert_entry(first.source(ManifestSideV1::Client))
        .unwrap();
    assert!(r.insert_entry(pack("reg_second", "basic")).is_err());
    assert_eq!(
        r.resolve_handle(&AssetHandle::from("basic:asset1")),
        Some(Path::new("assets/first.txt"))
    );
}
