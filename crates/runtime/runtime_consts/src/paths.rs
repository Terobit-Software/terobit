//! folders used by the runtime tools, relative to the workspace root

/// where `cargo xtask pkgen` writes packs when `--out` isn't given
pub const TBPK_GENERATOR_OUT: &str = "out/tbpk_generator";

/// where `cargo xtask keygen` writes dev signing keys when `--out` isn't given
pub const DEV_KEYS_OUT: &str = "out/dev_keys";
