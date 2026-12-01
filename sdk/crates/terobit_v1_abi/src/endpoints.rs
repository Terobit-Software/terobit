/// Called after the module is loaded and host resources are initialized.
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const MAIN_ENTRYPOINT: &str = "_terobit_v1_main";

// update order, each frame:
//   1. 0 to 4 physics ticks, each one:
//      a. pre-physics
//      b. the physics step
//      c. post-physics
//   2. pre-render
//   3. post-render, at the start of the next frame
// the physics stages run once per tick, not once per frame: a frame may call
// them several times or not at all.

/// Called every frame before rendering, after the frame's physics ticks.
/// Update stage 3.
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const PRE_RENDER_ENTRYPOINT: &str = "_terobit_v1_pre_render_update";

/// Called every frame after it is rendered, at the start of the next one.
/// Update stage 4 (final).
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const POST_RENDER_ENTRYPOINT: &str = "_terobit_v1_post_render_update";

/// Called before each physics tick: 0 to 4 times a frame, once per tick.
/// Update stage 1 (first).
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const PRE_PHYSICS_ENTRYPOINT: &str = "_terobit_v1_pre_physics_update";

/// Called after each physics tick, before the next tick or pre-render: as
/// many times a frame as pre-physics. Update stage 2.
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
//   the host writes one `crate::frame_info::FrameInfo` to `ptr` once per
//   frame, before its first physics tick or its pre-render, and again before
//   every physics stage call with that tick's fields. see `crate::frame_info`.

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

// command status:
//   after every command buffer it reads (end of stage, main, or a flush) the
//   host writes one `crate::commands::CommandStatus` to `ptr`.

/// Pointer to the command status in guest memory. See
/// [`crate::commands::CommandStatus`] for the layout.
///
/// `fn()` -> `i32`
///
/// (nothing) -> (pointer to command status)
pub const COMMAND_STATUS_PTR_ENDPOINT: &str = "_terobit_v1_command_status_ptr";

// despawn notices:
//   before each update stage the host writes one
//   `crate::notices::DespawnNotices` to `ptr`.

/// Pointer to the despawn notices in guest memory. See
/// [`crate::notices::DespawnNotices`] for the layout.
///
/// `fn()` -> `i32`
///
/// (nothing) -> (pointer to despawn notices)
pub const DESPAWN_NOTICES_PTR_ENDPOINT: &str = "_terobit_v1_despawn_notices_ptr";

// contact notices:
//   before each update stage the host writes one
//   `crate::notices::ContactNotices` to `ptr`. a guest without this export
//   gets no contact notices.

/// Pointer to the contact notices in guest memory. See
/// [`crate::notices::ContactNotices`] for the layout.
///
/// `fn()` -> `i32`
///
/// (nothing) -> (pointer to contact notices)
pub const CONTACT_NOTICES_PTR_ENDPOINT: &str = "_terobit_v1_contact_notices_ptr";

// mirrors:
//   when a mirrored query needs more rows than its header's `capacity`, the
//   host asks the guest to grow its columns, then re-reads the whole header.
//   See `crate::ecs::mirror`.

/// Grows the columns of mirrored query `query` to hold at least `rows` rows,
/// then rewrites its header (`capacity` and the pointers). Called by the host
/// during a sync, never while the guest is running a stage.
///
/// `fn(i32, i32)` -> `i32`
///
/// (query id, rows needed) -> (0, or a negative value if it couldn't grow)
///
/// A guest that never mirrors a query doesn't need it. A trap here poisons
/// the module like any other.
pub const MIRROR_RESERVE_ENDPOINT: &str = "_terobit_v1_mirror_reserve";
