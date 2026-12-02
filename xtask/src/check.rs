use regex::Regex;
use snafu::{ensure, ResultExt, Snafu};

#[derive(Debug, Snafu)]
pub enum VerisonCheckError {
    // error
    #[snafu(display("failed to read root key"))]
    Error { v: String },
}

pub fn run_version_check() -> Result<&'static str, VerisonCheckError> {
    let current_toml = include_str!("../../Cargo.toml");
    Ok("ok")
}

pub fn run() {
    tracing::info!("Checking workspace version...");
    match run_version_check() {
        Ok(v) => {
            if v == "ok" {
                tracing::info!("OK")
            } else {
                tracing::warn!(v)
            }
        }
        Err(e) => {
            tracing::error!("Ran into error when checking version, {}", e.to_string())
        }
    };
}
