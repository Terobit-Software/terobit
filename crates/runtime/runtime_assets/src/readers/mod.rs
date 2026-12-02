mod tbpk;
pub use tbpk::*;

mod archive;
pub use archive::*;

mod pread;

pub mod dev_files;
pub use dev_files::DevFileError;

mod signature;
pub use signature::RevokedKeys;

mod chunk_cache;

mod plugin;
pub use plugin::*;

mod header;
pub use header::*;

mod manifest_reader;
pub use manifest_reader::*;

#[cfg(test)]
mod golden_tests;

#[cfg(feature = "fuzzing")]
#[allow(
    clippy::panic,
    clippy::indexing_slicing,
    reason = "fuzz harness: a panic is how a found bug is reported"
)]
pub mod fuzz;

#[cfg(test)]
#[cfg(feature = "writer")]
mod example_tests;
