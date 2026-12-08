//! Contains the `ResourceV*` traits every pack type must implement. Across the
//! board, there is only V1 versions because this engine is in very early
//! development, so versions past 1 do not make sense yet.

/// What every resource in a pack must provide.
pub trait ResourceV1 {
    /// The length of `data`.
    fn data_length(&self) -> u64;
    /// The raw data carried by the resource.
    fn data(&self) -> &[u8];
}
