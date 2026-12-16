//! Builtin components, defined and managed by the host.

/// Components defined by the host, guest components cannot share the same name.
pub const BUILTIN_COMPONENTS: [&'static str; 1] = ["Transform"];
