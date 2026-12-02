//! `cargo x check`: what CI checks before a PR can land, run locally.
//!
//! - the version check from `.github/workflows/version.yml`: every PR into
//!   `main` must change the `[workspace.package]` version in `/Cargo.toml`, so
//!   this fails if it still matches `main`'s (see CONVENTIONS.md, "Bump the
//!   version")
//! - the `check` job from `.github/workflows/ci.yml`: the nightly format check,
//!   then `cargo check` of the whole workspace with the ci profile
//!
//! It stops at the first that fails. Cargo's own output goes straight to
//! the terminal.

use std::{path::Path, process::Command};

use regex::Regex;
use snafu::{ensure, OptionExt, ResultExt, Snafu};
use tracing::{info, warn};

/// the branch PRs land in
const MAIN: &str = "main";
/// where `main` is fetched from
const REMOTE: &str = "origin";

/// the version check failed, or the version wasn't bumped
#[derive(Debug, Snafu)]
pub enum VersionCheckError {
    /// the workspace Cargo.toml couldn't be read
    #[snafu(display("failed to read {path}"))]
    ReadToml {
        path: String,
        source: std::io::Error,
    },

    /// the pattern that finds a table's version didn't compile
    #[snafu(display("failed to build the pattern for the [{table}] version"))]
    Pattern { table: String, source: regex::Error },

    /// the workspace Cargo.toml has no `[workspace.package]` version
    #[snafu(display("no [workspace.package] version in Cargo.toml"))]
    NoVersion,

    /// git couldn't be run
    #[snafu(display("failed to run `git {args}`"))]
    Git {
        args: String,
        source: std::io::Error,
    },

    /// git ran and failed
    #[snafu(display("`git {args}` failed: {stderr}"))]
    GitFailed { args: String, stderr: String },

    /// `main`'s Cargo.toml has no `[workspace.package]` version
    #[snafu(display("no [workspace.package] version in {REMOTE}/{MAIN}'s Cargo.toml"))]
    NoMainVersion,

    /// the version is the same as main's
    #[snafu(display(
        "the version is still {version}, the same as {REMOTE}/{MAIN}; bump [workspace.package] version in Cargo.toml"
    ))]
    NotBumped { version: String },
}

/// the version this branch has and the one `main` has
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Versions {
    pub ours: String,
    pub main: String,
}

/// the `version` in `[table]` of `toml`, if it has one. like CI's awk, it
/// only looks between the table's header and the next one
fn table_version<'a>(toml: &'a str, table: &str) -> Result<Option<&'a str>, VersionCheckError> {
    let re = Regex::new(&format!(
        r#"(?m)^\[{}\][^\n]*\n(?:(?:[^\[\n][^\n]*)?\n)*?[ \t]*version[ \t]*=[ \t]*"([^"]+)""#,
        regex::escape(table)
    ))
    .context(PatternSnafu { table })?;
    Ok(re.captures(toml).and_then(|c| c.get(1)).map(|m| m.as_str()))
}

/// runs `git args` in `root`, returning its stdout
fn git(root: &Path, args: &[&str]) -> Result<String, VersionCheckError> {
    let shown = args.join(" ");
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .context(GitSnafu { args: &shown })?;
    ensure!(
        output.status.success(),
        GitFailedSnafu {
            args: shown,
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        }
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// the `[workspace.package]` version in `main`'s Cargo.toml
fn main_version(root: &Path) -> Result<String, VersionCheckError> {
    let toml = git(root, &["show", &format!("{REMOTE}/{MAIN}:Cargo.toml")])?;
    table_version(&toml, "workspace.package")?
        .map(str::to_owned)
        .context(NoMainVersionSnafu)
}

/// compares the workspace version in `root` with `main`'s, after fetching
/// `main`. a failed fetch (offline) only warns and compares against the
/// last fetched `main`
pub fn run_version_check(root: &Path) -> Result<Versions, VersionCheckError> {
    let path = root.join("Cargo.toml");
    let toml = std::fs::read_to_string(&path).context(ReadTomlSnafu {
        path: path.display().to_string(),
    })?;
    let ours = table_version(&toml, "workspace.package")?
        .context(NoVersionSnafu)?
        .to_owned();

    if let Err(e) = git(root, &["fetch", "--no-tags", REMOTE, MAIN]) {
        warn!(
            "Couldn't fetch {REMOTE}/{MAIN}, comparing against the last fetched one: {}",
            snafu::Report::from_error(&e)
        );
    }
    let main = main_version(root)?;
    ensure!(ours != main, NotBumpedSnafu { version: ours });
    Ok(Versions { ours, main })
}

/// the commands of CI's `check` job, in order. fmt is nightly because
/// rustfmt.toml uses unstable options
const CHECK_JOB: [&[&str]; 2] = [
    &["+nightly", "fmt", "--all", "--check"],
    &["check", "--workspace", "--all-targets", "--profile", "ci"],
];

/// a check failed
#[derive(Debug, Snafu)]
pub enum CheckError {
    #[snafu(display("version check failed"))]
    Version { source: VersionCheckError },

    /// cargo couldn't be run
    #[snafu(display("failed to run `cargo {args}`"))]
    Cargo {
        args: String,
        source: std::io::Error,
    },

    /// a cargo command ran and failed
    #[snafu(display("`cargo {args}` failed with {status}"))]
    CargoFailed {
        args: String,
        status: std::process::ExitStatus,
    },
}

/// runs `cargo args` in `root`, its output going to the terminal
fn cargo(root: &Path, args: &[&str]) -> Result<(), CheckError> {
    let shown = args.join(" ");
    info!("Running `cargo {shown}`...");
    let status = Command::new("cargo")
        .args(args)
        .current_dir(root)
        .status()
        .context(CargoSnafu { args: &shown })?;
    ensure!(
        status.success(),
        CargoFailedSnafu {
            args: shown,
            status
        }
    );
    Ok(())
}

/// runs every check, from the workspace root wherever cargo is run from
pub fn run() -> Result<(), CheckError> {
    // xtask/ is always one level under the root
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap_or(manifest_dir);

    info!("Checking the workspace version...");
    let Versions { ours, main } = run_version_check(root).context(VersionSnafu)?;
    info!("Version {main} -> {ours}");

    for args in CHECK_JOB {
        cargo(root, args)?;
    }
    info!("Every check passed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_tables_version_and_no_other() {
        let toml = r#"
[package]
name = "x"
version = "9.9.9"

[workspace.package]
publish = false
# a comment
version = "0.0.3"

[workspace.dependencies]
version = "1.0.0"
"#;
        assert_eq!(
            table_version(toml, "workspace.package").ok(),
            Some(Some("0.0.3"))
        );
        assert_eq!(table_version(toml, "package").ok(), Some(Some("9.9.9")));
        // only inside its own table
        let none = "[workspace.package]\npublish = false\n\n[other]\nversion = \"1\"\n";
        assert_eq!(table_version(none, "workspace.package").ok(), Some(None));
        assert_eq!(table_version("", "package").ok(), Some(None));
    }

    #[test]
    fn reads_this_workspaces_version() {
        let toml = include_str!("../../Cargo.toml");
        let version = table_version(toml, "workspace.package").ok().flatten();
        assert!(version.is_some_and(|v| !v.is_empty()));
    }
}
