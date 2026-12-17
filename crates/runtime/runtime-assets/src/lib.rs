//! Contains helper functions, methods, plugins, logic, and more for the asset
//! loading and handling part of the runtime. Also has 2 "sub" crates,
//! `runtime_assets_dir` and `runtime_assets_pack`.

mod plugins;
pub use plugins::*;

mod events;
pub use events::*;

pub mod assets_dir {
    #[allow(unused)]
    pub use runtime_assets_dir::*;
}

pub mod assets_pack {
    #[allow(unused)]
    pub use runtime_assets_pack::*;
}
