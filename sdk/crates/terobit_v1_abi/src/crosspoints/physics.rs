//! Physics query crosspoints. See [`crate::ecs::physics`] for the layouts,
//! what each query sees and what every `QUERY_*` code means.
//!
//! Each takes a pointer to a [`QueryRequest`](crate::ecs::physics::QueryRequest)
//! and an output buffer of [`QueryHit`](crate::ecs::physics::QueryHit)s with
//! its byte length, and returns how many hits it wrote (from 0 to as many as
//! fit, at most `MAX_QUERY_HITS`) or a negative code. Every call counts
//! against `MAX_PHYSICS_QUERIES_PER_STAGE`.
//!
//! Errors, for all: `QUERY_OUT_OF_BOUNDS`, `QUERY_BAD_REQUEST`,
//! `QUERY_BUFFER_TOO_SMALL`, `QUERY_LIMIT_REACHED`, `QUERY_UNAVAILABLE`.

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "terobit_v1")]
unsafe extern "C" {
    /// The nearest collider a ray hits: `position`, `direction`,
    /// `max_distance`, groups and flags.
    ///
    /// `fn(i32, i32, i32)` -> `i32`
    ///
    /// (request pointer, hits pointer, hits byte length) -> (0 or 1 hits)
    pub fn raycast(request_ptr: i32, hits_ptr: i32, hits_len: i32) -> i32;

    /// Every collider a ray passes through, nearest first. Hits past what
    /// the buffer holds are dropped.
    ///
    /// `fn(i32, i32, i32)` -> `i32`
    ///
    /// (request pointer, hits pointer, hits byte length) -> (hits written)
    pub fn raycast_all(request_ptr: i32, hits_ptr: i32, hits_len: i32) -> i32;

    /// The first collider a shape at `position` and `rotation` hits as it
    /// sweeps along `direction` for up to `max_distance`, without turning.
    /// A shape that starts touching something hits it at distance 0.
    ///
    /// `fn(i32, i32, i32)` -> `i32`
    ///
    /// (request pointer, hits pointer, hits byte length) -> (0 or 1 hits)
    pub fn shapecast(request_ptr: i32, hits_ptr: i32, hits_len: i32) -> i32;

    /// Every collider touching a shape at `position` and `rotation`, in the
    /// order they were spawned. Hits past what the buffer holds are dropped.
    ///
    /// `fn(i32, i32, i32)` -> `i32`
    ///
    /// (request pointer, hits pointer, hits byte length) -> (hits written)
    pub fn overlap(request_ptr: i32, hits_ptr: i32, hits_len: i32) -> i32;
}
