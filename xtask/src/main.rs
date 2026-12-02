//! Workspace tasks, run with `cargo xtask <command>` (or `cargo x`) from the
//! workspace root

mod check;
mod keygen;
mod modules;
mod pkgen;
mod regen;
mod root;
mod run;

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use snafu::{Report, ResultExt, Snafu};
use tracing::{error, info};

/// `(first, last)` names passed to `init_logging`
const LOG_NAME: (&str, &str) = ("Terobit", "Xtask");

/// Terobit workspace tasks
#[derive(Debug, Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Build and run a binary
    #[command(subcommand, visible_alias = "r")]
    Run(run::RunCommand),

    /// Build a pack's modules, optionally package it, then run a binary on it
    #[command(subcommand, name = "runbuild", visible_aliases = ["rb", "br"])]
    RunBuild(run::RunBuildCommand),

    /// Build .tbpk packs from a dev directory's manifest.toml
    Pkgen(pkgen::PkgenArgs),

    /// Make a dev signing key certified by the insecure dev root, for signing
    /// test packs. Never certifies with any other root
    Keygen(keygen::KeygenArgs),

    /// Offline root key tasks: make a root key, log its public half, and
    /// certify signing keys. Only run on a machine that never touches a network
    #[command(subcommand)]
    Root(root::RootCommand),

    /// Write generated example dev directories for testing pkgen and the
    /// chunker
    Regen(regen::RegenArgs),

    /// Pre-push to origin checks. Runs what CI does.
    Check,
}

/// a task failed
#[derive(Debug, Snafu)]
enum TaskError {
    /// run failed
    #[snafu(display("run failed"))]
    Run {
        /// the error underneath
        source: run::RunError,
    },

    /// regen failed
    #[snafu(display("regen failed"))]
    Regen {
        /// the error underneath
        source: regen::RegenError,
    },

    /// pkgen failed
    #[snafu(display("pkgen failed"))]
    Pkgen {
        /// the error underneath
        source: pkgen::PkgenError,
    },

    /// keygen failed
    #[snafu(display("keygen failed"))]
    Keygen {
        /// the error underneath
        source: keygen::KeygenError,
    },

    /// root failed
    #[snafu(display("root failed"))]
    Root {
        /// the error underneath
        source: root::RootError,
    },

    /// check failed
    #[snafu(display("check failed"))]
    Check {
        /// the error underneath
        source: check::CheckError,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    // returning ExitCode (instead of process::exit) lets the guard drop and
    // flush logs
    let _guard = runtime_logging::init_logging(LOG_NAME.0, LOG_NAME.1);

    let result = match cli.command {
        Command::Run(command) => run::run(command).context(RunSnafu),
        Command::RunBuild(command) => run::run_build(command).context(RunSnafu),
        Command::Pkgen(args) => pkgen::run(&args).map(drop).context(PkgenSnafu),
        Command::Keygen(args) if args.uncertified => keygen::run_uncertified(&args)
            .map(drop)
            .context(KeygenSnafu),
        Command::Keygen(args) => keygen::run(&args).map(drop).context(KeygenSnafu),
        Command::Root(command) => root::run(&command).context(RootSnafu),
        Command::Regen(args) => regen::run(&args).context(RegenSnafu),
        Command::Check => check::run().context(CheckSnafu),
    };

    match result {
        Ok(()) => {
            info!("Task succeeded");
            ExitCode::SUCCESS
        }
        Err(e) => {
            error!("Task failed: {}", Report::from_error(&e));
            ExitCode::FAILURE
        }
    }
}
