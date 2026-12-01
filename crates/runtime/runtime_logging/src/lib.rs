//! Logging to the terminal and to a log file, set up once at startup with
//! [`init_logging`].

use snafu::{Report, ResultExt, Snafu};
use std::path::PathBuf;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{Layer, fmt};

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
mod fn_tests {
    use super::*;

    #[test]
    #[cfg(target_os = "macos")]
    fn log_directory_macos() {
        let user = std::env::var("USER").unwrap();

        assert_eq!(
            get_log_directory("Terobit", "Client").unwrap(),
            PathBuf::from(format!("/Users/{user}/Library/Logs/Terobit/Client"))
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn log_directory_linux() {
        let base = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share"));
        let dir = get_log_directory("Terobit", "Client").unwrap();

        assert!(dir.is_absolute());
        assert!(!dir.to_string_lossy().contains('~'));
        assert_eq!(dir, base.join("terobit").join("client").join("logs"));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn log_directory_windows() {
        let base = std::env::var("LOCALAPPDATA").unwrap();

        assert_eq!(
            get_log_directory("Terobit", "Client").unwrap(),
            PathBuf::from(base)
                .join("terobit")
                .join("client")
                .join("logs")
        );
    }

    #[test]
    fn unset_or_empty_rust_log_is_info() {
        for directives in [None, Some(""), Some("   ")] {
            assert_eq!(
                level_filter_from(directives).max_level_hint(),
                Some(LevelFilter::INFO),
                "{directives:?}"
            );
        }
    }

    #[test]
    fn valid_rust_log_sets_the_level() {
        for (directives, level) in [
            ("debug", LevelFilter::DEBUG),
            ("trace", LevelFilter::TRACE),
            ("warn", LevelFilter::WARN),
            ("off", LevelFilter::OFF),
            ("runtime_assets=trace", LevelFilter::TRACE),
            ("info,runtime_assets::pack=debug", LevelFilter::DEBUG),
        ] {
            assert_eq!(
                level_filter_from(Some(directives)).max_level_hint(),
                Some(level),
                "{directives}"
            );
        }
    }

    #[test]
    fn a_bad_level_falls_back_to_info() {
        for directives in ["x=lol", "x=", "=debug", "debug=debug=debug"] {
            let hint = level_filter_from(Some(directives)).max_level_hint();
            assert!(hint.is_some(), "{directives:?}");
        }
        assert_eq!(
            level_filter_from(Some("x=lol")).max_level_hint(),
            Some(LevelFilter::INFO)
        );
    }

    #[test]
    fn garbage_rust_log_never_panics() {
        let huge = "a=debug,".repeat(10_000);
        for directives in [
            "not a level",
            "=",
            ",,,",
            "[",
            "[{",
            "a[b{c=d}]=e",
            "a[{=",
            "\0",
            "\u{1f4a9}=trace",
            "\u{feff}debug",
            huge.as_str(),
        ] {
            let _ = level_filter_from(Some(directives));
        }
    }

    #[test]
    fn default_level_is_info() {
        // only when RUST_LOG isn't set, which is how tests and the client run
        if std::env::var_os(EnvFilter::DEFAULT_ENV).is_none() {
            assert_eq!(level_filter().max_level_hint(), Some(LevelFilter::INFO));
        }
    }

    #[test]
    fn log_file_is_named_after_the_app() {
        assert_eq!(log_file_name("Terobit", "Client"), "terobit-client.log");
        assert_eq!(log_file_name("Tbpk", "Generator"), "tbpk-generator.log");
    }

    #[test]
    fn log_directory_differs_per_app() {
        assert_ne!(
            get_log_directory("Terobit", "Client").unwrap(),
            get_log_directory("Tbpk", "Generator").unwrap()
        );
    }
}
