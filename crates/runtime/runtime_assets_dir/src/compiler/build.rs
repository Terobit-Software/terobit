use std::{path::PathBuf, process::Command};

use bevy::ecs::name;
use snafu::{NoneError, OptionExt, ResultExt, Snafu};
use which::which;

use crate::types::{AssetHandle, ManifestSideV1, ManifestV1, SourceManifestV1};

#[allow(missing_docs)]
#[derive(Debug, Snafu)]
pub enum CompileError {
    #[snafu(display("Could not resolve handle `{}` to a path", handle))]
    FailedToResolveHandleToPath { handle: AssetHandle },

    #[snafu(display("Could not find directory at path `{}`", path.display()))]
    ModuleDirectoryDoesNotExist { path: PathBuf },

    #[snafu(display("The file build.py does not exist in `{}`", parent_dir.display()))]
    BuildDotPyDoesNotExist { parent_dir: PathBuf },

    #[snafu(display(
        "Could not find a python installation at either `py`, `python`, or `python3`"
    ))]
    CouldNotFindPythonInstallation {},

    #[snafu(display(
        "Build script did not exit with `0`, instead exited with `{}`",
        exit_code
    ))]
    BuildScriptDidNotExitWithZero { exit_code: i32 },

    #[snafu(display("The final product `module.wasm` does not exist in {}", parent_dir.display()))]
    ModuleDotWasmDoesNotExist { parent_dir: PathBuf },

    #[snafu(display("Failed to execute python on build.py"))]
    FailedToExecuteBuildDotPy { source: std::io::Error },

    #[snafu(display("When executing build.py, it exited with no exit code"))]
    NoExitCode {},
}

/// Builds one module.
///
/// Steps:
///
/// 1. Resolves the handle to a path.
/// 2. Checks that the directory exists and has a `build.py` inside.
/// 3. Runs build.py and ensures it passes with exit code `0`.
/// 4. Ensures a file inside of the module directory exists called
///    `module.wasm`.
///
/// If any of these fails, the build fails with a [`CompileError`].
fn build_one_module(manifest: &SourceManifestV1, module: &AssetHandle) -> Result<(), CompileError> {
    tracing::info!("Building module with handle {}", module);

    let path_to_module = manifest.root.join(manifest.resolve_handle(module).context(
        FailedToResolveHandleToPathSnafu {
            handle: module.clone(),
        },
    )?);

    if !path_to_module.join("build.py").exists() {
        return BuildDotPyDoesNotExistSnafu {
            parent_dir: path_to_module,
        }
        .fail();
    }

    let py_install = find_python();
    if py_install == "" {
        return CouldNotFindPythonInstallationSnafu {}.fail();
    }

    let result = Command::new(py_install)
        .arg(path_to_module.join("build.py"))
        .status()
        .context(FailedToExecuteBuildDotPySnafu {})?
        .code()
        .context(NoExitCodeSnafu {})?;

    if result != 0 {
        return BuildScriptDidNotExitWithZeroSnafu { exit_code: result }.fail();
    }

    if !path_to_module.join("module.wasm").exists() {
        return ModuleDotWasmDoesNotExistSnafu {
            parent_dir: path_to_module,
        }
        .fail();
    }

    Ok(())
}

/// Helper for [`build_one_module`].
fn find_python() -> String {
    #[cfg(windows)]
    let candidates = ["python3", "python", "py"];

    #[cfg(not(windows))]
    let candidates = ["python3", "python"];

    for cmd in candidates {
        if let Ok(path) = which(cmd) {
            let output = Command::new(&path)
                .args(["-c", "import sys; print(sys.executable)"])
                .output();

            if let Ok(out) = output {
                if out.status.success() {
                    let real_path = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !real_path.is_empty() {
                        tracing::info!("Found python path, lives at `{}`", real_path);
                        return real_path;
                    }
                }
            }
        }
    }

    tracing::error!("A python interpreter path was requested, but none was found");
    String::new()
}

/// Builds every module in the list, one by one and returns `Vec<Result>` with a
/// compile error. Does not stop or full-fail on one failure.
pub fn build_modules(
    manifest: &SourceManifestV1,
    modules: Vec<AssetHandle>,
) -> Vec<Result<(), CompileError>> {
    modules
        .iter()
        .map(|h| build_one_module(manifest, h))
        .collect()
}

/// Builds every listed module from a [`SourceManifestV1`] for its side.
pub fn build_side_modules(manifest: &SourceManifestV1) -> Vec<Result<(), CompileError>> {
    let namespace = &manifest.toml.package.namespace;

    tracing::info!(
        "Building modules for the side `{:?}` for manifest with namespace of `{}`...",
        manifest.side,
        namespace
    );

    let side = manifest.get_side_ref();

    let keys = side.modules.keys();

    tracing::info!("Building {} module(s)...", keys.len());

    let modules = keys
        .map(|key| AssetHandle::new(namespace.clone(), key.clone()))
        .collect::<Vec<AssetHandle>>();

    build_modules(manifest, modules)
}
