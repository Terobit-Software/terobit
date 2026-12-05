//! Contains helper functions, methods, plugins, logic, and more for the asset
//! loading and handling part of the runtime for directories.

mod readers;
pub mod types;

mod pack_registry;
pub use pack_registry::*;

#[allow(rust_analyzer::inactive_code)]
//#[cfg(feature = "compiler")]
pub mod compiler;

mod serde;
pub use serde::*;
