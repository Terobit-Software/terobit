//! builds a dev directory's modules before they're packed or run.
//!
//! a module path like `modules/client/main.wasm` can have a source folder next
//! to it, the same path without `.wasm` (`modules/client/main/`). if that
//! folder has a `build.py`, it's run from inside the folder as `python
//! build.py` (`python build.py --final` for final builds, `python3` instead of
//! `python` outside Windows) and must write `module.wasm` into the folder,
//! which is then copied over `main.wasm`. without the folder, the `.wasm`
//! already there is used as is

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use runtime_assets::ManifestSource;
use runtime_assets::pack::Target;
use runtime_consts::pack::MODULE_EXTENSION;
use snafu::{ResultExt, Snafu, ensure};
use tracing::{info, warn};

/// module that builds a module's source folder
pub const BUILD_SCRIPT: &str = "build.py";

/// interpreter `BUILD_SCRIPT` runs with, most Unix installs only have `python3`
const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// file `BUILD_SCRIPT` writes into the source folder
pub const BUILD_OUTPUT: &str = "module.wasm";

/// flag passed to `BUILD_SCRIPT` for final builds
pub const FINAL_FLAG: &str = "--final";

/// a module couldn't be built or found
#[derive(Debug, Snafu)]
pub enum ModuleError {
    /// failed to remove the old build output `path`
    #[snafu(display("failed to remove the old build output `{}`", path.display()))]
    RemoveOld {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: io::Error,
    },

    /// failed to start `command` in `dir`, is `PYTHON` on PATH?
    #[snafu(display("failed to start `{command}` in `{}`, is `{PYTHON}` on PATH?", dir.display()))]
    StartBuild {
        /// the command that was run
        command: String,
        /// the directory involved
        dir: PathBuf,
        /// the error underneath
        source: io::Error,
    },

    /// `command` in `dir` failed with `status`, see its output above
    #[snafu(display(
        "`{command}` in `{}` failed with {status}, see its output above",
        dir.display()
    ))]
    BuildFailed {
        /// the command that was run
        command: String,
        /// the directory involved
        dir: PathBuf,
        /// how it exited
        status: ExitStatus,
    },

    /// `command` in `dir` succeeded but didn't write `output`, `BUILD_SCRIPT`
    /// must write its output there
    #[snafu(display(
        "`{command}` in `{}` succeeded but didn't write `{}`, {BUILD_SCRIPT} must write its output there",
        dir.display(),
        output.display()
    ))]
    NoOutput {
        /// the command that was run
        command: String,
        /// the directory involved
        dir: PathBuf,
        /// where its output went
        output: PathBuf,
    },

    /// failed to copy the built module from `from` to `to`
    #[snafu(display("failed to copy the built module from `{}` to `{}`", from.display(), to.display()))]
    CopyOutput {
        /// the source path
        from: PathBuf,
        /// the destination path
        to: PathBuf,
        /// the error underneath
        source: io::Error,
    },

    /// `target` module `id` points to `wasm`, which doesn't exist, and there's
    /// no `dir` folder with a `BUILD_SCRIPT` to build it
    #[snafu(display(
        "{target:?} module `{id}` points to `{}`, which doesn't exist, and there's no `{}` folder with a {BUILD_SCRIPT} to build it",
        wasm.display(),
        dir.display()
    ))]
    Missing {
        /// the side, client or server, being read or built
        target: Target,
        /// the id involved
        id: String,
        /// the wasm file
        wasm: PathBuf,
        /// the directory involved
        dir: PathBuf,
    },
}

/// builds every module one side of the manifest runs, see the module doc. stops
/// at the first module that fails
#[tracing::instrument(skip_all, fields(?target, is_final))]
pub fn build_side(
    source: &ManifestSource,
    target: Target,
    is_final: bool,
) -> Result<(), ModuleError> {
    let root = source.get_root();
    for (id, path) in source.modules_for(target) {
        let wasm = root.join(path);
        // the manifest only accepts paths ending in MODULE_EXTENSION
        let dir = root.join(path.strip_suffix(MODULE_EXTENSION).unwrap_or(path));
        let build_script = dir.join(BUILD_SCRIPT);

        if build_script.is_file() {
            build_one(&dir, &wasm, is_final)?;
            continue;
        }
        if dir.is_dir() {
            warn!(
                "{target:?} module `{id}` has a source folder `{}` but no {BUILD_SCRIPT} in it, using `{}` as is",
                dir.display(),
                wasm.display()
            );
        }
        ensure!(
            wasm.is_file(),
            MissingSnafu {
                target,
                id,
                wasm,
                dir
            }
        );
        info!(
            "{target:?} module `{id}` has no source folder, using `{}` as is",
            wasm.display()
        );
    }
    Ok(())
}

/// runs `BUILD_SCRIPT` in `dir` and copies its output to `wasm`
fn build_one(dir: &Path, wasm: &Path, is_final: bool) -> Result<(), ModuleError> {
    // a stale output would hide a build script that stopped writing one
    let output = dir.join(BUILD_OUTPUT);
    if output.exists() {
        fs::remove_file(&output).context(RemoveOldSnafu { path: &output })?;
    }

    let mut args = vec![BUILD_SCRIPT];
    if is_final {
        args.push(FINAL_FLAG);
    }
    let command = format!("{PYTHON} {}", args.join(" "));
    info!("Building module with `{command}` in {}...", dir.display());
    let status = Command::new(PYTHON)
        .args(&args)
        .current_dir(dir)
        .status()
        .context(StartBuildSnafu {
            command: &command,
            dir,
        })?;
    ensure!(
        status.success(),
        BuildFailedSnafu {
            command,
            dir,
            status
        }
    );
    ensure!(
        output.is_file(),
        NoOutputSnafu {
            command,
            dir,
            output
        }
    );

    fs::copy(&output, wasm).context(CopyOutputSnafu {
        from: &output,
        to: wasm,
    })?;
    info!("Copied {} to {}", output.display(), wasm.display());
    Ok(())
}
