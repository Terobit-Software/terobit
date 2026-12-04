use std::path::PathBuf;

use crate::types::AssetHandle;
use snafu::{ResultExt, Snafu};
use std::process::Command;
use which::which;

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
    BuildScriptDidNotExitWithZero { exit_code: u32 },

    #[snafu(display("The final product `module.wasm` does not exist in {}", parent_dir.display()))]
    ModuleDotWasmDoesNotExist { parent_dir: PathBuf },
}

/// Builds one module.
///
/// Steps:
///
/// 1. Resolves the handle to a path.
/// 2. Checks that the directory exists and has a `build.py` inside.
/// 3. Runs build.py and ensures it passes with exit code `0`.
/// 4. Ensures a file inside of the module directory exists called `module.wasm`.
///
/// If any of these fails, the build fails with a [`CompileError`].
fn build_one_module(module: &AssetHandle) -> Result<(), CompileError> {
    tracing::info!("Building module with handle {}", module);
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

/// Builds every module in the list, one by one and returns `Vec<Result>` with a compile error. Does not stop or full-fail on one failure.
pub fn build_modules(modules: Vec<AssetHandle>) -> Vec<Result<(), CompileError>> {
    modules.iter().map(|h| build_one_module(h)).collect()
}
