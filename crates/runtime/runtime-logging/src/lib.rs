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
