//! `cargo xtask run client`: builds the client and runs it from a clean
//! `out/client`, so runtime output never mixes with `target/` and the working
//! directory looks like an install. `cargo xtask runbuild client` builds a
//! pack's client modules (and packs it with `--package`) first, then does the
//! same

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    thread,
    time::{Duration, Instant},
};

use clap::Args;
use client_consts::{
    flags::{DEV, PACK_FILE},
    paths::{CLIENT_BIN, CLIENT_OUT},
};
use runtime_assets::{pack::Target, ManifestLoadError, ManifestSource};
use runtime_consts::{
    pack::{DEFAULT_CHUNK_SIZE, ZSTD_LEVEL},
    paths::TBPK_GENERATOR_OUT,
};
use snafu::{ensure, OptionExt, ResultExt, Snafu};
use tracing::{info, warn};

use crate::{
    modules::{self, ModuleError},
    pkgen::{self, PkgenArgs, PkgenError, TargetArg, ZstdLevel},
};

/// pack loaded when `--pack-file` isn't given, relative to the workspace root
const DEFAULT_PACK_FILE: &str = "tests/examples/source_to_tbpk/basic1";

#[derive(Debug, Args)]
pub struct ClientArgs {
    /// Build with the `release` profile and without the `dev` feature, and run
    /// without the dev flags
    #[arg(long = "final")]
    r#final: bool,

    /// Run without the dev flags
    #[arg(long)]
    strip_defaults: bool,

    /// Pack or dev directory the client loads, relative to the current
    /// directory
    #[arg(
        long,
        default_value = DEFAULT_PACK_FILE,
        conflicts_with_all = ["final", "strip_defaults"],
    )]
    pack_file: PathBuf,

    /// Stop the client after this many seconds and succeed, failing if it
    /// exits on its own first. For smoke tests like CI's examples job
    #[arg(long, value_name = "SECS")]
    run_for: Option<u64>,
}

#[derive(Debug, Args)]
pub struct RunBuildClientArgs {
    /// The pack's manifest.toml, relative to the current directory
    #[arg(long)]
    manifest: PathBuf,

    /// Build the client pack with pkgen and run that, instead of the dev
    /// directory
    #[arg(long)]
    package: bool,

    /// Build with the `release` profile and without the `dev` feature, run
    /// without the dev flags, and pass `--final` to each module's build.py
    #[arg(long = "final")]
    r#final: bool,

    /// Run without the dev flags
    #[arg(long)]
    strip_defaults: bool,

    /// Stop the client after this many seconds and succeed, failing if it
    /// exits on its own first. Building doesn't count. For smoke tests like
    /// CI's examples job
    #[arg(long, value_name = "SECS")]
    run_for: Option<u64>,
}

/// how long the client runs, and what the run settles on
#[derive(Debug, Clone, Copy)]
enum RunMode {
    /// until it exits; fails unless it exits successfully
    UntilExit,
    /// for this long, then it is stopped; fails if it exits first
    For(Duration),
}

impl RunMode {
    fn from_secs(run_for: Option<u64>) -> Self {
        run_for.map_or(Self::UntilExit, |secs| Self::For(Duration::from_secs(secs)))
    }
}

#[derive(Debug)]
enum BuildProfile {
    Release,
    ReleaseDev,
}

impl BuildProfile {
    /// name passed to `cargo build --profile`, also the directory under
    /// `target/` it builds to
    const fn name(&self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::ReleaseDev => "release-dev",
        }
    }
}

/// the client couldn't be built, staged or run
#[derive(Debug, Snafu)]
pub enum ClientError {
    /// failed to read the current directory, run this from the workspace root
    #[snafu(display("failed to read the current directory, run this from the workspace root"))]
    CurrentDir {
        /// the error underneath
        source: io::Error,
    },

    /// failed to start `command`, is cargo on PATH?
    #[snafu(display("failed to start `{command}`, is cargo on PATH?"))]
    StartBuild {
        /// the command that was run
        command: String,
        /// the error underneath
        source: io::Error,
    },

    /// `command` failed with `status`, not running the client, see the cargo
    /// output above
    #[snafu(display(
        "`{command}` failed with {status}, not running the client, see the cargo output above"
    ))]
    BuildFailed {
        /// the command that was run
        command: String,
        /// how it exited
        status: ExitStatus,
    },

    /// failed to clean the old output folder `path`
    #[snafu(display("failed to clean the old output folder `{}`", path.display()))]
    CleanOut {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: io::Error,
    },

    /// failed to create the output folder `path`
    #[snafu(display("failed to create the output folder `{}`", path.display()))]
    CreateOut {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: io::Error,
    },

    /// failed to copy assets from `from` to `to`
    #[snafu(display("failed to copy assets from `{}` to `{}`", from.display(), to.display()))]
    CopyAssets {
        /// the source path
        from: PathBuf,
        /// the destination path
        to: PathBuf,
        /// the error underneath
        source: io::Error,
    },

    /// failed to copy the built client from `from` to `to`
    #[snafu(display("failed to copy the built client from `{}` to `{}`", from.display(), to.display()))]
    CopyBin {
        /// the source path
        from: PathBuf,
        /// the destination path
        to: PathBuf,
        /// the error underneath
        source: io::Error,
    },

    /// failed to start the client `bin` with flags `flags`
    #[snafu(display("failed to start the client `{}` with flags {flags:?}", bin.display()))]
    StartClient {
        /// the binary
        bin: PathBuf,
        /// the flags passed to it
        flags: Vec<String>,
        /// the error underneath
        source: io::Error,
    },

    /// the client `bin` exited with `status`
    #[snafu(display("the client `{}` exited with {status}", bin.display()))]
    ClientFailed {
        /// the binary
        bin: PathBuf,
        /// how it exited
        status: ExitStatus,
    },

    /// failed to load manifest `path`
    #[snafu(display("failed to load manifest `{}`", path.display()))]
    LoadManifest {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        #[snafu(source(from(ManifestLoadError, Box::new)))]
        source: Box<ManifestLoadError>,
    },

    /// failed to build the client modules
    #[snafu(display("failed to build the client modules"))]
    BuildModules {
        /// the error underneath
        source: ModuleError,
    },

    /// failed to package `manifest`
    #[snafu(display("failed to package `{}`", manifest.display()))]
    Package {
        /// the manifest path
        manifest: PathBuf,
        /// the error underneath
        #[snafu(source(from(PkgenError, Box::new)))]
        source: Box<PkgenError>,
    },

    /// the client `bin` exited with `status` after `ran`, before its `run_for`
    /// time was up
    #[snafu(display(
        "the client `{}` exited with {status} after {ran:?}, before its {run_for:?} were up",
        bin.display()
    ))]
    ExitedEarly {
        /// the binary
        bin: PathBuf,
        /// how it exited
        status: ExitStatus,
        /// how long it ran
        ran: Duration,
        /// how long it was meant to run
        run_for: Duration,
    },

    /// failed to check on or stop the running client `bin`
    #[snafu(display("failed to check on or stop the running client `{}`", bin.display()))]
    WatchClient {
        /// the binary
        bin: PathBuf,
        /// the error underneath
        source: io::Error,
    },

    /// pkgen succeeded but returned no client pack, this is a bug in xtask
    #[snafu(display("pkgen succeeded but returned no client pack, this is a bug in xtask"))]
    NoClientPack,
}

/// `cargo xtask run client`
pub fn run(args: &ClientArgs) -> Result<(), ClientError> {
    let cwd = std::env::current_dir().context(CurrentDirSnafu)?;
    // absolute, since the client runs with out_dir as its working directory
    let pack_file = cwd.join(&args.pack_file);
    launch(
        &cwd,
        args.r#final,
        args.strip_defaults,
        &pack_file,
        RunMode::from_secs(args.run_for),
    )
}

/// `cargo xtask runbuild client`: builds the client modules into the dev
/// directory, or packs it with `--package` (which builds them too), then runs
/// the client on it
#[tracing::instrument(skip_all, fields(manifest = ?args.manifest, package = args.package, r#final = args.r#final))]
pub fn run_build(args: &RunBuildClientArgs) -> Result<(), ClientError> {
    let cwd = std::env::current_dir().context(CurrentDirSnafu)?;

    let pack_file = if args.package {
        let pkgen_args = PkgenArgs {
            manifest: args.manifest.clone(),
            out: PathBuf::from(TBPK_GENERATOR_OUT),
            target: TargetArg::Client,
            zstd_level: ZstdLevel(Some(ZSTD_LEVEL)),
            chunk_size: DEFAULT_CHUNK_SIZE,
            r#final: args.r#final,
            signing_key: None,
            certificate: None,
        };
        let packs = pkgen::run(&pkgen_args).context(PackageSnafu {
            manifest: &args.manifest,
        })?;
        packs.into_iter().next().context(NoClientPackSnafu)?
    } else {
        let source = ManifestSource::from_path(&args.manifest).context(LoadManifestSnafu {
            path: &args.manifest,
        })?;
        modules::build_side(&source, Target::Client, args.r#final).context(BuildModulesSnafu)?;
        source.get_root().to_path_buf()
    };
    if args.r#final || args.strip_defaults {
        // the client only loads a pack in dev mode, which these leave off
        warn!(
            "Running the client without --dev and --pack-file because of {}, it won't load {} or the modules just built",
            if args.r#final {
                "--final"
            } else {
                "--strip-defaults"
            },
            pack_file.display()
        );
    } else {
        info!("Running the client on {}", pack_file.display());
    }

    // absolute, since the client runs with out_dir as its working directory
    launch(
        &cwd,
        args.r#final,
        args.strip_defaults,
        &cwd.join(pack_file),
        RunMode::from_secs(args.run_for),
    )
}

/// builds the client, stages it in a clean `out/client` and runs it there with
/// the dev flags pointing at `pack_file` (an absolute path), unless `is_final`
/// or `strip_defaults`. `mode` says how long it runs
#[tracing::instrument(skip_all, fields(is_final, strip_defaults, pack_file = ?pack_file, ?mode))]
fn launch(
    cwd: &Path,
    is_final: bool,
    strip_defaults: bool,
    pack_file: &Path,
    mode: RunMode,
) -> Result<(), ClientError> {
    let assets_dir = cwd.join("bins").join(CLIENT_BIN).join("assets");
    let out_dir = cwd.join(CLIENT_OUT);
    info!("cwd: {cwd:?}, out dir: {out_dir:?}");

    let profile = if is_final {
        BuildProfile::Release
    } else {
        BuildProfile::ReleaseDev
    };
    info!("profile: {profile:?}");

    let pack_file = pack_file.to_string_lossy().into_owned();

    let mut flags: Vec<&str> = vec![];
    if !is_final && !strip_defaults {
        flags.extend([DEV, PACK_FILE, &pack_file]);
    }
    info!("client flags: {flags:?}");

    // Build the client, final builds never get developer mode
    let mut build_args = vec!["build", "--profile", profile.name(), "-p", CLIENT_BIN];
    if !is_final {
        build_args.extend(["--features", "dev"]);
    }
    let command = format!("cargo {}", build_args.join(" "));
    info!("Building client with `{command}`...");
    let build_status = Command::new("cargo")
        .args(&build_args)
        .status()
        .context(StartBuildSnafu { command: &command })?;
    ensure!(
        build_status.success(),
        BuildFailedSnafu {
            command,
            status: build_status
        }
    );

    // Recreate the output directory so stale files don't linger
    if out_dir.exists() {
        info!("Cleaning {out_dir:?}...");
        fs::remove_dir_all(&out_dir).context(CleanOutSnafu { path: &out_dir })?;
    }
    fs::create_dir_all(&out_dir).context(CreateOutSnafu { path: &out_dir })?;

    let out_assets = out_dir.join("assets");
    if assets_dir.exists() {
        info!("Copying assets...");
        copy_dir_all(&assets_dir, &out_assets).context(CopyAssetsSnafu {
            from: &assets_dir,
            to: &out_assets,
        })?;
    } else {
        warn!(
            "Assets folder {assets_dir:?} does not exist, the client will run without any of its bundled assets"
        );
    }

    let bin = format!("{CLIENT_BIN}{}", std::env::consts::EXE_SUFFIX);
    let built_bin = cwd.join("target").join(profile.name()).join(&bin);
    let out_bin = out_dir.join(&bin);
    info!("Copying {bin}...");
    fs::copy(&built_bin, &out_bin).context(CopyBinSnafu {
        from: &built_bin,
        to: &out_bin,
    })?;

    info!("Running {bin}...");
    let child = Command::new(&out_bin)
        .args(&flags)
        .current_dir(&out_dir)
        .spawn()
        .context(StartClientSnafu {
            bin: &out_bin,
            flags: flags
                .iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>(),
        })?;

    watch(child, mode, &bin, &out_bin)
}

/// waits on the running client `child` as `mode` says
fn watch(
    mut child: std::process::Child,
    mode: RunMode,
    bin: &str,
    out_bin: &Path,
) -> Result<(), ClientError> {
    match mode {
        RunMode::UntilExit => {
            let run_status = child.wait().context(WatchClientSnafu { bin: out_bin })?;
            ensure!(
                run_status.success(),
                ClientFailedSnafu {
                    bin: out_bin,
                    status: run_status
                }
            );
        }
        RunMode::For(run_for) => {
            let started = Instant::now();
            while started.elapsed() < run_for {
                if let Some(status) = child
                    .try_wait()
                    .context(WatchClientSnafu { bin: out_bin })?
                {
                    return ExitedEarlySnafu {
                        bin: out_bin,
                        status,
                        ran: started.elapsed(),
                        run_for,
                    }
                    .fail();
                }
                thread::sleep(Duration::from_millis(100));
            }
            info!("{bin} ran for {run_for:?} without exiting, stopping it");
            child.kill().context(WatchClientSnafu { bin: out_bin })?;
            child.wait().context(WatchClientSnafu { bin: out_bin })?;
        }
    }

    Ok(())
}

/// Recursively copy `src` into `dst`, creating `dst` if needed
fn copy_dir_all(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let dst_path = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&entry.path(), &dst_path)?;
        } else {
            fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}
