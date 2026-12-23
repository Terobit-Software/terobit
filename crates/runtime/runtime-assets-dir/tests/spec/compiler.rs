//! Spec: the build steps on `build_one_module`, and the docs on
//! `build_modules` and `build_side_modules`. Needs python, like the compiler.

use runtime_assets_dir::{
    compiler::{build_modules, build_side_modules, CompileError},
    types::{AssetHandle, ManifestSideV1},
};

use crate::common::{PackDir, BUILD_OK, TWO_SIDES};

/// A client pack whose only module, `mod1`, has the given `build.py`.
fn with_build_py(name: &str, script: &str) -> PackDir {
    PackDir::new(name)
        .file("manifest.toml", TWO_SIDES)
        .file("modules/mod1/build.py", script)
}

/// Builds `mod1` of a client pack.
fn build_mod1(dir: &PackDir) -> Result<(), CompileError> {
    let mut results = build_side_modules(&dir.source(ManifestSideV1::Client));
    assert_eq!(results.len(), 1, "expected one result for one module");
    results.remove(0)
}

#[test]
fn a_good_module_builds() {
    let dir = with_build_py("build_ok", BUILD_OK);
    build_mod1(&dir).unwrap();
    assert!(dir.root.join("modules/mod1/module.wasm").is_file());
}

#[test]
fn an_unknown_handle_is_an_error() {
    let dir = with_build_py("build_unknown", BUILD_OK);
    let results = build_modules(
        &dir.source(ManifestSideV1::Client),
        vec![AssetHandle::from("basic:nope")],
    );
    assert!(
        matches!(
            results.as_slice(),
            [Err(CompileError::FailedToResolveHandleToPath { handle })] if handle.handle() == "nope"
        ),
        "{results:?}"
    );
}

#[test]
fn a_missing_module_directory_has_its_own_error() {
    let dir = PackDir::new("build_no_dir").file("manifest.toml", TWO_SIDES);
    let e = build_mod1(&dir).unwrap_err();
    assert!(
        matches!(&e, CompileError::ModuleDirectoryDoesNotExist { path }
            if *path == dir.root.join("modules/mod1")),
        "{e:?}"
    );
}

#[test]
fn a_missing_build_py_is_an_error() {
    let dir = PackDir::new("build_no_script")
        .file("manifest.toml", TWO_SIDES)
        .file("modules/mod1/src/lib.rs", "");
    let e = build_mod1(&dir).unwrap_err();
    assert!(
        matches!(&e, CompileError::BuildDotPyDoesNotExist { parent_dir }
            if *parent_dir == dir.root.join("modules/mod1")),
        "{e:?}"
    );
}

#[test]
fn a_nonzero_exit_code_is_reported() {
    let dir = with_build_py("build_exit_3", "import sys\nsys.exit(3)\n");
    let e = build_mod1(&dir).unwrap_err();
    assert!(
        matches!(
            e,
            CompileError::BuildScriptDidNotExitWithZero { exit_code: 3 }
        ),
        "{e:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_killed_build_has_no_exit_code() {
    let dir = with_build_py(
        "build_killed",
        "import os, signal\nos.kill(os.getpid(), signal.SIGKILL)\n",
    );
    let e = build_mod1(&dir).unwrap_err();
    assert!(matches!(e, CompileError::NoExitCode {}), "{e:?}");
}

#[test]
fn a_build_without_module_wasm_is_an_error() {
    let dir = with_build_py("build_no_wasm", "pass\n");
    let e = build_mod1(&dir).unwrap_err();
    assert!(
        matches!(&e, CompileError::ModuleDotWasmDoesNotExist { parent_dir }
            if *parent_dir == dir.root.join("modules/mod1")),
        "{e:?}"
    );
}

#[test]
fn one_failure_does_not_stop_the_rest() {
    let dir = with_build_py("build_continue", BUILD_OK);
    let results = build_modules(
        &dir.source(ManifestSideV1::Client),
        vec![
            AssetHandle::from("basic:nope"),
            AssetHandle::from("basic:mod1"),
        ],
    );
    assert_eq!(results.len(), 2);
    assert!(results[0].is_err());
    assert!(results[1].is_ok(), "{:?}", results[1]);
    assert!(dir.root.join("modules/mod1/module.wasm").is_file());
}

#[test]
fn no_modules_means_no_results() {
    let dir = PackDir::new("build_none").file("manifest.toml", TWO_SIDES);
    assert!(build_modules(&dir.source(ManifestSideV1::Client), Vec::new()).is_empty());
}

#[test]
fn only_the_manifests_side_is_built() {
    let dir = with_build_py("build_side", BUILD_OK).file("modules/mod2/build.py", BUILD_OK);
    let results = build_side_modules(&dir.source(ManifestSideV1::Server));
    assert_eq!(results.len(), 1);
    assert!(dir.root.join("modules/mod2/module.wasm").is_file());
    assert!(!dir.root.join("modules/mod1/module.wasm").exists());
}
