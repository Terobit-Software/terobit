//! `cargo x check`: what CI checks before a PR can land, run locally.
//!
//! - the version check from `.github/workflows/version.yml`: every PR into
//!   `main` must change the `[workspace.package]` version in `/Cargo.toml`, so
//!   this fails if it still matches `main`'s (see CONVENTIONS.md, "Bump the
//!   version")
//! - the `check` job from `.github/workflows/ci.yml`: the nightly format check,
//!   then `cargo check` of the whole workspace with the ci profile
//! - the `test` job from the same workflow: nextest over the whole workspace,
//!   then `client_dev` with its `dev` feature, both with the ci profile
//! - the `examples` job: each example's modules built and the client run on it
//!   for 10 seconds (`cargo x rb cl --run-for 10`), failing if it exits sooner.
//!   CI runs them in parallel under a virtual display; here they run one after
//!   another and open real windows
//!
//! It stops at the first that fails. Cargo's own output is kept: a passing
//! step logs one line (the tests their counts), and a failing one what cargo
//! said (the tests only the names of the ones that failed).

use std::{path::Path, process::Command};

use regex::Regex;
use snafu::{ensure, OptionExt, ResultExt, Snafu};
use tracing::{error, info, warn};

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

/// the commands of CI's `check` job, in order, with what each logs when it
/// passes. fmt is nightly because rustfmt.toml uses unstable options
const CHECK_JOB: [(&[&str], &str); 2] = [
    // rustfmt colours its diff whatever cargo's colour setting says
    (
        &[
            "+nightly", "fmt", "--all", "--check", "--", "--color", "never",
        ],
        "formatting is clean",
    ),
    (
        &["check", "--workspace", "--all-targets", "--profile", "ci"],
        "the workspace builds",
    ),
];

/// the examples CI's `examples` job runs, each from
/// `tests/examples/source_to_tbpk/<name>`
const EXAMPLES: [&str; 3] = ["hello_world1", "hello_cubes1", "physics_cubes1"];

/// seconds each example's client runs, like CI. building doesn't count
const EXAMPLE_SECS: &str = "10";

/// the commands of CI's `test` job, in order. needs cargo-nextest
const TEST_JOB: [&[&str]; 2] = [
    &[
        "nextest",
        "run",
        "--workspace",
        "--no-tests=pass",
        "--no-fail-fast",
        "--cargo-profile",
        "ci",
    ],
    &[
        "nextest",
        "run",
        "-p",
        "client_dev",
        "--features",
        "dev",
        "--no-fail-fast",
        "--cargo-profile",
        "ci",
    ],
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

    /// a test run failed
    #[snafu(display("`cargo {args}`: {summary}"))]
    TestsFailed { args: String, summary: String },
}

/// nextest's closing counts, `"725 passed, 4 skipped"`, as
/// `"725 tests passed, 4 skipped"`. None if `output` has no summary line
fn test_summary(output: &str) -> Option<String> {
    let counts = output
        .lines()
        .rev()
        .filter(|line| line.trim_start().starts_with("Summary"))
        .find_map(|line| line.split_once("tests run: ").map(|(_, counts)| counts))?
        .trim();
    // "0 tests run" has nothing after it
    if counts.is_empty() {
        return Some("no tests ran".to_owned());
    }
    Some(match counts.split_once(' ') {
        Some((n, rest)) => format!("{n} tests {rest}"),
        None => counts.to_owned(),
    })
}

/// the names of the tests nextest reports as failed, once each, in order
fn failed_tests(output: &str) -> Vec<&str> {
    let mut failed = Vec::new();
    for line in output.lines() {
        let line = line.trim_start();
        let Some(rest) = line
            .strip_prefix("FAIL ")
            .or_else(|| line.strip_prefix("TIMEOUT "))
        else {
            continue;
        };
        // "[   0.035s] (5/12) crate path::to::test", the duration and counter
        // optional
        let name = rest
            .rsplit_once(']')
            .map_or(rest, |(_, name)| name)
            .trim_start();
        let name = name.strip_prefix('(').map_or(name, |counted| {
            counted.split_once(") ").map_or(counted, |(_, n)| n)
        });
        if !name.is_empty() && !failed.contains(&name) {
            failed.push(name);
        }
    }
    failed
}

/// runs `cargo nextest args` in `root` with its output kept, logging only
/// the counts on success, and the failed tests (or, if it never got to the
/// tests, the whole output) on failure
fn tests(root: &Path, args: &[&str]) -> Result<(), CheckError> {
    let shown = args.join(" ");
    info!("Running `cargo {shown}`...");
    let output = Command::new("cargo")
        .args(args)
        .current_dir(root)
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .context(CargoSnafu { args: &shown })?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let summary = test_summary(&text);
    if output.status.success() {
        info!("{}", summary.as_deref().unwrap_or("tests passed"));
        return Ok(());
    }
    let Some(summary) = summary else {
        // a build error, or nextest missing: show what cargo said
        error!("{}", text.trim_end());
        return CargoFailedSnafu {
            args: shown,
            status: output.status,
        }
        .fail();
    };
    for name in failed_tests(&text) {
        error!("FAILED {name}");
    }
    TestsFailedSnafu {
        args: shown,
        summary,
    }
    .fail()
}

/// runs `cargo args` in `root` with its output kept: on success it logs
/// only `passed`, on failure everything cargo said (the format diff, the
/// compile errors)
fn cargo(root: &Path, args: &[&str], passed: &str) -> Result<(), CheckError> {
    let shown = args.join(" ");
    info!("Running `cargo {shown}`...");
    let output = Command::new("cargo")
        .args(args)
        .current_dir(root)
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .context(CargoSnafu { args: &shown })?;
    if output.status.success() {
        info!("{passed}");
        return Ok(());
    }
    error!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr).trim_end()
    );
    CargoFailedSnafu {
        args: shown,
        status: output.status,
    }
    .fail()
}

/// runs every check, from the workspace root wherever cargo is run from
pub fn run() -> Result<(), CheckError> {
    // xtask/ is always one level under the root
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap_or(manifest_dir);

    info!("Checking the workspace version...");
    let Versions { ours, main } = run_version_check(root).context(VersionSnafu)?;
    info!("Version {main} -> {ours}");

    for (args, passed) in CHECK_JOB {
        cargo(root, args, passed)?;
    }
    for args in TEST_JOB {
        tests(root, args)?;
    }
    for example in EXAMPLES {
        let manifest = format!("tests/examples/source_to_tbpk/{example}/manifest.toml");
        let args = [
            "x",
            "rb",
            "cl",
            "--manifest",
            &manifest,
            "--run-for",
            EXAMPLE_SECS,
        ];
        cargo(
            root,
            &args,
            &format!("{example} built and ran for {EXAMPLE_SECS} seconds"),
        )?;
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
    fn test_summaries_are_just_the_counts() {
        let passed = "    Starting 3 tests\n        PASS [   0.016s] (1/3) a b\n────────────\n     Summary [  22.529s] 725 tests run: 725 passed, 4 skipped\n";
        assert_eq!(
            test_summary(passed).as_deref(),
            Some("725 tests passed, 4 skipped")
        );
        let failed = "     Summary [   0.030s] 12 tests run: 10 passed, 2 failed, 83 skipped\n        FAIL [   0.035s] ( 5/12) runtime_physics tests::guard::one\n        FAIL [   0.067s] ( 9/12) runtime_physics tests::guard::two\n";
        assert_eq!(
            test_summary(failed).as_deref(),
            Some("10 tests passed, 2 failed, 83 skipped")
        );
        assert_eq!(
            failed_tests(failed),
            [
                "runtime_physics tests::guard::one",
                "runtime_physics tests::guard::two"
            ]
        );
        // the same failure listed during the run and again at the end
        let twice = format!("{failed}{failed}");
        assert_eq!(failed_tests(&twice).len(), 2);
        assert_eq!(test_summary("error[E0425]: oops\n"), None);
        assert_eq!(
            test_summary("     Summary [   0.001s] 0 tests run: \n").as_deref(),
            Some("no tests ran")
        );
    }

    #[test]
    fn reads_this_workspaces_version() {
        let toml = include_str!("../../Cargo.toml");
        let version = table_version(toml, "workspace.package").ok().flatten();
        assert!(version.is_some_and(|v| !v.is_empty()));
    }
}
