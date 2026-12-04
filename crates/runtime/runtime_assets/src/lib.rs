//! Contains helper functions, methods, plugins, logic, and more for the asset
//! loading and handling part of the runtime. Also has 2 "sub" crates,
//! `runtime_assets_dir` and `runtime_assets_pack`.

mod plugins;
pub use plugins::*;

mod events;
pub use events::*;

mod pack_registry;
pub use pack_registry::*;
