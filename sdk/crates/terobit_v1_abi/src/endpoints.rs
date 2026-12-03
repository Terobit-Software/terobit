/// Called after the module is loaded and host resources are initialized.
///
/// `fn()` -> `()`
///
/// (nothing) -> (nothing)
pub const MAIN_ENTRYPOINT: &str = "_terobit_v1_main";

// update order, each frame:
//   1. 0 to 4 physics ticks, each one: a. pre-physics b. the physics step c.
//      post-physics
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
