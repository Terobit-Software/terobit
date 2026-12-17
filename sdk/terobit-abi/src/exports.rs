//! Names of the symbols a module exports for the host to look up.
//!
//! Per-system exports are built as `<prefix><system name><suffix>`, so a
//! system `move_cubes` exports `__system_move_cubes_meta`. Function exports
//! use the system name in lowercase and the metadata static uses it in
//! uppercase.

/// Start of every per-system function export.
pub const SYSTEM_FN_PREFIX: &str = "__system_";

/// End of the export returning a system's metadata, packed as
/// `pointer << 32 | length`.
pub const SYSTEM_META_FN_SUFFIX: &str = "_meta";

/// End of the export that runs a system.
pub const SYSTEM_ENTRY_FN_SUFFIX: &str = "_entry";

/// Start of the static holding a system's metadata text.
pub const SYSTEM_META_STATIC_PREFIX: &str = "__SYSTEM_";

/// End of the static holding a system's metadata text.
pub const SYSTEM_META_STATIC_SUFFIX: &str = "_META_CONST";

/// Export returning the major SDK version the module was built with.
pub const VERSION_MAJOR_FN: &str = "__terobit_version_major";
