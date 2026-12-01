//! Timing the host writes into the guest before stages (see
//! `endpoints::FRAME_INFO_PTR_ENDPOINT`).
//!
//! A frame runs the stages in this order: 0 to 4 physics ticks, each one
//! pre-physics then post-physics, then pre-render, then (at the start of the
//! next frame) post-render. The frame fields are written once per frame,
//! before that frame's first physics tick (or its pre-render when it has
//! none). The tick fields are written again before every physics stage call.
//! Post-render sees the values of the frame it finishes.
//!
//! Simulation code in the physics stages should advance by
//! `fixed_delta_secs`, never `delta_secs`: a frame may run several ticks or
//! none.

/// `#[repr(C)]` and `Pod`, 48 bytes with no padding and 8-byte alignment, so
/// the host writes it into guest memory as raw bytes.
///
/// | offset | field               | type  |
/// |--------|---------------------|-------|
/// | 0      | `delta_secs`        | `f64` |
/// | 8      | `elapsed_secs`      | `f64` |
/// | 16     | `frame`             | `u64` |
/// | 24     | `tick`              | `u64` |
/// | 32     | `fixed_delta_secs`  | `f64` |
/// | 40     | `ticks_this_frame`  | `u32` |
/// | 44     | `overstep_fraction` | `f32` |
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FrameInfo {
    /// Frame field. Seconds of game time since the previous frame. For the
    /// render stages.
    pub delta_secs: f64,
    /// Frame field. Seconds of game time since the module was loaded.
    pub elapsed_secs: f64,
    /// Frame field. Number of frames since the module was loaded, starting
    /// at 0.
    pub frame: u64,
    /// Tick field. Physics ticks since the module was loaded. In the physics
    /// stages, the tick being run, starting at 1; in the render stages, the
    /// last completed one (0 before the first).
    pub tick: u64,
    /// Tick field. Seconds one physics tick simulates, `1 / tick_rate`. What
    /// the physics stages should advance by. Valid in every stage.
    pub fixed_delta_secs: f64,
    /// Frame field. Physics ticks this frame runs: 0 to 4 under the realm's
    /// tick cap. The physics stages are each called this many times.
    pub ticks_this_frame: u32,
    /// Frame field. How far from the last tick to the next this frame is
    /// drawn, in `[0, 1)`. For the render stages, to draw between ticks.
    pub overstep_fraction: f32,
}

/// Byte length of [`FrameInfo`].
pub const FRAME_INFO_LEN: usize = core::mem::size_of::<FrameInfo>();

const _: () = assert!(FRAME_INFO_LEN == 48);
const _: () = assert!(core::mem::align_of::<FrameInfo>() == 8);
const _: () = assert!(core::mem::offset_of!(FrameInfo, delta_secs) == 0);
const _: () = assert!(core::mem::offset_of!(FrameInfo, elapsed_secs) == 8);
const _: () = assert!(core::mem::offset_of!(FrameInfo, frame) == 16);
const _: () = assert!(core::mem::offset_of!(FrameInfo, tick) == 24);
const _: () = assert!(core::mem::offset_of!(FrameInfo, fixed_delta_secs) == 32);
const _: () = assert!(core::mem::offset_of!(FrameInfo, ticks_this_frame) == 40);
const _: () = assert!(core::mem::offset_of!(FrameInfo, overstep_fraction) == 44);
