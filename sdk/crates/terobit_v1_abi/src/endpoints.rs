/// Called after the script is loaded and host resources are initialized.
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const MAIN_ENTRYPOINT: &str = "_terobit_v1_main";

// update order:
//   1. pre-physics
//   2. post-physics
//   3. pre-render
//   4. post-render

/// Called every frame before rendering, but after post-physics. Update stage 3.
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const PRE_RENDER_ENTRYPOINT: &str = "_terobit_v1_pre_render_update";

/// Called every frame after rendering and physics. Update stage 4 (final).
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const POST_RENDER_ENTRYPOINT: &str = "_terobit_v1_post_render_update";

/// Called before rendering and physics. Update stage 1 (first).
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const PRE_PHYSICS_ENTRYPOINT: &str = "_terobit_v1_pre_physics_update";

/// Called every frame after physics, but before pre-rendering. Update stage 2.
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const POST_PHYSICS_ENTRYPOINT: &str = "_terobit_v1_post_physics_update";

// command buffer:
//   at the end of every cycle the host reads `len` bytes from `ptr`,
//   applies them, then calls `clear`.

/// Pointer to the start of the command buffer in guest memory.
///
/// `fn()` -> `i32`
///
/// (nothing) -> (pointer to command buffer)
pub const COMMANDS_PTR_ENDPOINT: &str = "_terobit_v1_commands_ptr";

/// Byte length of the command buffer.
///
/// `fn()` -> `i32`
///
/// (nothing) -> (byte length of command buffer)
pub const COMMANDS_LEN_ENDPOINT: &str = "_terobit_v1_commands_len";

/// Empties the command buffer. Called by the host after it has read it.
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const COMMANDS_CLEAR_ENDPOINT: &str = "_terobit_v1_commands_clear";

// frame info buffer:
//   before each frame's first update stage the host writes one
//   `crate::frame_info::FrameInfo` to `ptr`.

/// Pointer to the start of the frame info buffer in guest memory.
///
/// `fn()` -> `i32`
///
/// (nothing) -> (pointer to frame info buffer)
pub const FRAME_INFO_PTR_ENDPOINT: &str = "_terobit_v1_frame_info_ptr";

// handle pool:
//   the host reads the pointer once at load, then refills the pool before
//   main, before each update stage and after each command apply.

/// Pointer to the start of the handle pool in guest memory. See
/// [`crate::handles::HandlePool`] for the layout.
///
/// `fn()` -> `i32`
///
/// (nothing) -> (pointer to handle pool)
pub const HANDLE_POOL_PTR_ENDPOINT: &str = "_terobit_v1_handle_pool_ptr";
