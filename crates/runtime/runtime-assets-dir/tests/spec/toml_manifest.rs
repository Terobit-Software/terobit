//! Spec: `TomlManifestV1`, its field docs and `AccessLevelV1`.

use std::{error::Error, path::Path};

use runtime_assets_dir::{AccessLevelV1, TomlManifestV1};

use crate::common::{PackDir, TWO_SIDES};

fn package(access: &str) -> String {
    TWO_SIDES.replace("access = \"free\"", &format!("access = \"{access}\""))
}

#[test]
fn reads_the_package_section() {
    let dir = PackDir::new("toml_package").file("manifest.toml", TWO_SIDES);
    let toml = TomlManifestV1::from_path(&dir.manifest_path()).unwrap();
    assert_eq!(toml.package.realm_id, 7);
    assert_eq!(toml.package.version, 3);
    assert_eq!(toml.package.namespace, "basic");
    assert!(matches!(toml.package.access, AccessLevelV1::Free));
}

#[test]
fn keeps_each_side_separate() {
    let dir = PackDir::new("toml_sides").file("manifest.toml", TWO_SIDES);
    let toml = TomlManifestV1::from_path(&dir.manifest_path()).unwrap();
    assert!(toml.client.modules.contains_key("mod1"));
    assert!(!toml.client.modules.contains_key("mod2"));
    assert!(toml.client.assets.contains_key("asset1"));
    assert!(!toml.client.assets.contains_key("asset2"));
    assert!(toml.server.modules.contains_key("mod2"));
    assert!(!toml.server.modules.contains_key("mod1"));
    assert!(toml.server.assets.contains_key("asset2"));
    assert!(!toml.server.assets.contains_key("asset1"));
}

#[test]
fn resource_paths_stay_relative() {
    let dir = PackDir::new("toml_relative").file("manifest.toml", TWO_SIDES);
    let toml = TomlManifestV1::from_path(&dir.manifest_path()).unwrap();
    assert_eq!(toml.client.modules["mod1"].path, Path::new("modules/mod1"));
    assert_eq!(
        toml.server.assets["asset2"].path,
        Path::new("assets/two.txt")
    );
}

#[test]
fn licensed_access_is_read_from_the_file() {
    let dir = PackDir::new("toml_licensed").file("manifest.toml", package("licensed"));
    let toml = TomlManifestV1::from_path(&dir.manifest_path()).unwrap();
    assert!(matches!(toml.package.access, AccessLevelV1::Licensed));
}

#[test]
fn access_level_names() {
    assert!(matches!(AccessLevelV1::from("free"), AccessLevelV1::Free));
    assert!(matches!(
        AccessLevelV1::from("licensed"),
        AccessLevelV1::Licensed
    ));
    assert!(matches!(
        AccessLevelV1::from("restricted"),
        AccessLevelV1::Licensed
    ));
}

#[test]
fn unknown_access_level_defaults_to_free() {
    assert!(matches!(
        AccessLevelV1::from("nonsense"),
        AccessLevelV1::Free
    ));
    assert!(matches!(AccessLevelV1::from(""), AccessLevelV1::Free));
}

#[test]
fn missing_file_is_an_error_naming_the_path() {
    let path = PackDir::new("toml_missing").manifest_path();
    let e = TomlManifestV1::from_path(&path).unwrap_err();
    assert!(e.to_string().contains(&path.display().to_string()), "{e}");
    assert!(
        e.source().is_some(),
        "the io error should be kept as the source"
    );
}

#[test]
fn invalid_toml_is_an_error_naming_the_path() {
    let dir = PackDir::new("toml_invalid").file("manifest.toml", "[package\nnope");
    let path = dir.manifest_path();
    let e = TomlManifestV1::from_path(&path).unwrap_err();
    assert!(e.to_string().contains(&path.display().to_string()), "{e}");
    assert!(
        e.source().is_some(),
        "the toml error should be kept as the source"
    );
}

#[test]
fn missing_package_fields_are_errors() {
    for (i, line) in [
        "realm_id = 7",
        "version = 3",
        "access = \"free\"",
        "namespace = \"basic\"",
    ]
    .iter()
    .enumerate()
    {
        let dir = PackDir::new(&format!("toml_missing_field_{i}"))
            .file("manifest.toml", TWO_SIDES.replace(line, ""));
        assert!(
            TomlManifestV1::from_path(&dir.manifest_path()).is_err(),
            "a manifest without `{line}` should be an error"
        );
    }
}

#[test]
fn ids_must_be_unsigned_integers() {
    for (i, bad) in ["realm_id = -1", "realm_id = 1.5", "realm_id = \"7\""]
        .iter()
        .enumerate()
    {
        let dir = PackDir::new(&format!("toml_bad_id_{i}"))
            .file("manifest.toml", TWO_SIDES.replace("realm_id = 7", bad));
        assert!(
            TomlManifestV1::from_path(&dir.manifest_path()).is_err(),
            "`{bad}` should be an error"
        );
    }
}
