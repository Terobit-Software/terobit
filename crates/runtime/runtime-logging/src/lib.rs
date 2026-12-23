//! Logging to the terminal and to a log file, set up once at startup with
//! [`init_logging`].

use std::path::PathBuf;

use snafu::{Report, ResultExt, Snafu};
use tracing_appender::{non_blocking::WorkerGuard, rolling};
use tracing_subscriber::{filter::LevelFilter, fmt, layer::SubscriberExt, EnvFilter, Layer};

/// the log file couldn't be set up, logging falls back to the terminal only
#[derive(Debug, Snafu)]
pub enum LoggingError {
    /// environment variable `var` is needed to find the log directory, but it
    /// isn't set or isn't valid unicode
    #[snafu(display(
        "environment variable `{var}` is needed to find the log directory, but it isn't set or isn't valid unicode"
    ))]
    MissingEnv {
        /// the environment variable
        var: &'static str,
        /// the error underneath
        source: std::env::VarError,
    },

    /// failed to create log directory `path`
    #[snafu(display("failed to create log directory `{}`", path.display()))]
    CreateLogDir {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },
}

fn env(var: &'static str) -> Result<String, LoggingError> {
    std::env::var(var).context(MissingEnvSnafu { var })
}

#[inline]
/// Returns the directory where log files should be stored, `<first>/<last>`
/// under each OS's usual folder. capitalized on macOS, lowercase elsewhere
fn get_log_directory(
    first_name: &'static str,
    last_name: &'static str,
) -> Result<PathBuf, LoggingError> {
    #[cfg(target_os = "macos")]
    {
        Ok(
            PathBuf::from(format!("/Users/{}/Library/Logs", env("USER")?))
                .join(first_name)
                .join(last_name),
        )
    }
    // $XDG_DATA_HOME, falling back to ~/.local/share per the XDG base directory
    // spec
    #[cfg(target_os = "linux")]
    {
        let base = match std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|dir| !dir.is_empty())
        {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(env("HOME")?).join(".local").join("share"),
        };
        Ok(base
            .join(first_name.to_lowercase())
            .join(last_name.to_lowercase())
            .join("logs"))
    }
    #[cfg(target_os = "windows")]
    {
        Ok(PathBuf::from(env("LOCALAPPDATA")?)
            .join(first_name.to_lowercase())
            .join(last_name.to_lowercase())
            .join("logs"))
    }
}

/// `<first>-<last>.log`, lowercase
fn log_file_name(first_name: &str, last_name: &str) -> String {
    format!(
        "{}-{}.log",
        first_name.to_lowercase(),
        last_name.to_lowercase()
    )
}

fn panic_hook(info: &std::panic::PanicHookInfo<'_>) {
    let payload = info.payload();

    // Extract the panic message if it's a string slice or an owned String
    let message = payload.downcast_ref::<&str>().map_or_else(
        || {
            payload
                .downcast_ref::<String>()
                .map_or("Box<dyn Any>", |s| s.as_str())
        },
        |s| *s,
    );

    let location = info.location().map_or_else(
        || "unknown location".to_owned(),
        |loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()),
    );

    // Emit standard tracing error event
    tracing::error!(target: "panic", message = %message, location = %location, "A PANIC occurred");
}

/// which events are logged: `RUST_LOG` if it's set (for example
/// `RUST_LOG=runtime_assets=debug` or `RUST_LOG=trace`), otherwise INFO and
/// up. invalid directives in `RUST_LOG` are skipped, not fatal
fn level_filter() -> EnvFilter {
    let directives = std::env::var(EnvFilter::DEFAULT_ENV).ok();
    level_filter_from(directives.as_deref())
}

/// `level_filter` for the given `RUST_LOG` value. whatever the user typed,
/// this never fails: bad directives are skipped, and with none left the
/// level is INFO
fn level_filter_from(directives: Option<&str>) -> EnvFilter {
    EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .parse_lossy(directives.unwrap_or_default())
}

/// creates the log directory and a daily rolling, non blocking writer into it
fn file_writer(
    first_name: &'static str,
    last_name: &'static str,
) -> Result<
    (
        tracing_appender::non_blocking::NonBlocking,
        WorkerGuard,
        PathBuf,
    ),
    LoggingError,
> {
    let log_dir = get_log_directory(first_name, last_name)?;
    std::fs::create_dir_all(&log_dir).context(CreateLogDirSnafu { path: &log_dir })?;

    // daily rotation: creates terobit-client.log.2026-09-04, etc.
    let file_appender = rolling::daily(&log_dir, log_file_name(first_name, last_name));
    let (writer, guard) = tracing_appender::non_blocking(file_appender);
    Ok((writer, guard, log_dir))
}

/// both names should be formatted as `Name`, NOT `name` or `NAME`. Only the
/// first letter should be capitalized, macOS log folders use them as given
///
/// never fails: if the log file can't be set up, logs only go to the terminal
/// and a warning says why. the returned guard must stay alive for the whole
/// program or buffered file logs get dropped, it is `None` when there is no log
/// file
pub fn init_logging(first_name: &'static str, last_name: &'static str) -> Option<WorkerGuard> {
    let (file_layer, guard, file_result) = match file_writer(first_name, last_name) {
        Ok((writer, guard, log_dir)) => (
            // no color in the file
            Some(
                fmt::layer()
                    .with_writer(writer)
                    .with_ansi(false)
                    .with_filter(level_filter()),
            ),
            Some(guard),
            Ok(log_dir),
        ),
        Err(e) => (None, None, Err(e)),
    };

    // init subscriber
    let subscriber = tracing_subscriber::registry()
        // this one for terminal, color
        .with(fmt::layer().with_filter(level_filter()))
        .with(file_layer);

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        panic_hook(panic_info);
        prev_hook(panic_info);
    }));

    // only fails if a subscriber is already set, which then gets these logs
    // instead
    if let Err(e) = tracing::subscriber::set_global_default(subscriber) {
        tracing::warn!(
            "Logging for {first_name}{last_name} wasn't set up because a global tracing subscriber is already set, logs go to that one instead: {}",
            Report::from_error(&e)
        );
    }

    match file_result {
        Ok(log_dir) => tracing::info!("Logging to the terminal and {}", log_dir.display()),
        Err(e) => tracing::warn!(
            "Logging to the terminal only, logs from this run won't be saved to a file: {}",
            Report::from_error(&e)
        ),
    }

    guard
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use tracing::Level;

    use super::*;

    // Names and folders

    #[test]
    fn log_file_name_is_lowercase() {
        assert_eq!(log_file_name("Terobit", "Client"), "terobit-client.log");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_log_directory_keeps_capitalization() {
        let user = std::env::var("USER").unwrap();
        assert_eq!(
            get_log_directory("Terobit", "Client").unwrap(),
            PathBuf::from(format!("/Users/{user}/Library/Logs/Terobit/Client"))
        );
    }

    #[test]
    fn a_missing_variable_is_named_in_the_error() {
        let e = env("TEROBIT_TEST_NEVER_SET").unwrap_err();
        assert!(e.to_string().contains("TEROBIT_TEST_NEVER_SET"), "{e}");
        assert!(matches!(e, LoggingError::MissingEnv { .. }));
    }

    // Levels

    /// Whether `$target` logs at `$level` with this `RUST_LOG`.
    macro_rules! logs {
        ($rust_log:expr, $target:literal, $level:expr) => {{
            let subscriber = tracing_subscriber::registry().with(level_filter_from($rust_log));
            tracing::subscriber::with_default(subscriber, || {
                tracing::enabled!(target: $target, $level)
            })
        }};
    }

    #[test]
    fn default_level_is_info() {
        assert!(logs!(None, "runtime_assets", Level::INFO));
        assert!(!logs!(None, "runtime_assets", Level::DEBUG));
    }

    #[test]
    fn empty_rust_log_is_info() {
        assert!(logs!(Some(""), "runtime_assets", Level::INFO));
        assert!(!logs!(Some(""), "runtime_assets", Level::DEBUG));
    }

    #[test]
    fn rust_log_can_raise_everything() {
        assert!(logs!(Some("trace"), "runtime_assets", Level::TRACE));
    }

    #[test]
    fn rust_log_can_raise_one_target() {
        let v = Some("runtime_assets=debug");
        assert!(logs!(v, "runtime_assets", Level::DEBUG));
        assert!(!logs!(v, "runtime_assets", Level::TRACE));
        assert!(!logs!(v, "something_else", Level::DEBUG));
    }

    #[test]
    fn only_bad_directives_fall_back_to_info() {
        for bad in ["runtime_assets=loud", "=====", "a=b=c"] {
            assert!(logs!(Some(bad), "runtime_assets", Level::INFO), "`{bad}`");
            assert!(!logs!(Some(bad), "runtime_assets", Level::DEBUG), "`{bad}`");
        }
    }

    #[test]
    fn bad_directives_do_not_affect_good_ones() {
        let v = Some("nope=loud,runtime_assets=debug");
        assert!(logs!(v, "runtime_assets", Level::DEBUG));
    }

    // `init_logging` sets process-wide state and reads the environment, so
    // these run in a child process. Without the variables the log directory
    // can't be found, so no real log file is ever touched.

    const CHILD: &str = "TEROBIT_LOGGING_TEST_CHILD";

    /// Reruns the named test as the child and returns what it printed.
    fn run_child(test: &str) -> String {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("tests::{test}"), "--nocapture"])
            .env(CHILD, "1")
            .env_remove("RUST_LOG")
            .env_remove("USER")
            .env_remove("HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("LOCALAPPDATA")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "child failed:\n{text}");
        text
    }

    fn is_child() -> bool {
        std::env::var_os(CHILD).is_some()
    }

    #[test]
    fn without_a_log_directory_it_warns_and_uses_the_terminal() {
        if is_child() {
            assert!(init_logging("Terobit", "Test").is_none());
            tracing::info!("still logging");
            return;
        }
        let text = run_child("without_a_log_directory_it_warns_and_uses_the_terminal");
        assert!(text.contains("WARN"), "{text}");
        assert!(
            text.contains("environment variable"),
            "should say why:\n{text}"
        );
        assert!(text.contains("still logging"), "{text}");
    }

    #[test]
    fn a_second_init_does_not_fail() {
        if is_child() {
            let _ = init_logging("Terobit", "Test");
            let _ = init_logging("Terobit", "Test");
            tracing::info!("still logging");
            return;
        }
        let text = run_child("a_second_init_does_not_fail");
        assert!(text.contains("already set"), "{text}");
        assert!(text.contains("still logging"), "{text}");
    }

    #[test]
    fn panics_are_logged_with_message_and_location() {
        if is_child() {
            let _ = init_logging("Terobit", "Test");
            assert!(std::panic::catch_unwind(|| panic!("boom {}", 42)).is_err());
            return;
        }
        let text = run_child("panics_are_logged_with_message_and_location");
        let line = text
            .lines()
            .find(|l| l.contains("A PANIC occurred"))
            .unwrap_or_else(|| panic!("the panic wasn't logged:\n{text}"));
        assert!(line.contains("ERROR"), "{line}");
        assert!(line.contains("boom 42"), "{line}");
        assert!(line.contains("lib.rs:"), "{line}");
    }
}
