use core::cell::Cell;
use std::time::Duration;

/// Timing for the current stage: the frame's, and the physics tick's.
///
/// A frame runs 0 to 4 physics ticks, calling pre-physics and post-physics
/// once per tick, then pre-render; post-render runs at the start of the next
/// frame with the values of the frame it finishes. In the physics stages,
/// advance the simulation by [`fixed_delta`](Self::fixed_delta), never
/// [`delta`](Self::delta).
///
/// `#[repr(C)]` and `Pod` so the host can write it straight into guest memory
/// as raw bytes (48 bytes, no padding).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FrameInfo {
    delta_secs: f64,
    elapsed_secs: f64,
    frame: u64,
    tick: u64,
    fixed_delta_secs: f64,
    ticks_this_frame: u32,
    overstep_fraction: f32,
}

impl FrameInfo {
    /// Fetches the timing the host wrote for the current stage.
    pub fn get() -> Self {
        FRAME_INFO.with(Cell::get)
    }

    /// Game time since the previous frame. For the render stages; the physics
    /// stages should use [`fixed_delta`](Self::fixed_delta).
    #[must_use]
    pub fn delta(&self) -> Duration {
        Duration::from_secs_f64(self.delta_secs)
    }

    /// Game time since the previous frame, in seconds. See
    /// [`delta`](Self::delta).
    #[must_use]
    pub const fn delta_secs(&self) -> f64 {
        self.delta_secs
    }

    /// Game time since the module was loaded.
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        Duration::from_secs_f64(self.elapsed_secs)
    }

    /// Game time since the module was loaded, in seconds.
    #[must_use]
    pub const fn elapsed_secs(&self) -> f64 {
        self.elapsed_secs
    }

    /// Number of frames since the module was loaded, starting at 0.
    #[must_use]
    pub const fn frame(&self) -> u64 {
        self.frame
    }

    /// Physics ticks since the module was loaded. In pre-physics and
    /// post-physics, the tick being run, starting at 1. In the render stages,
    /// the last completed one, 0 before the first.
    #[must_use]
    pub const fn tick(&self) -> u64 {
        self.tick
    }

    /// Time one physics tick simulates, `1 / tick_rate`. What the physics
    /// stages should advance by.
    #[must_use]
    pub fn fixed_delta(&self) -> Duration {
        Duration::from_secs_f64(self.fixed_delta_secs)
    }

    /// Time one physics tick simulates, in seconds. See
    /// [`fixed_delta`](Self::fixed_delta).
    #[must_use]
    pub const fn fixed_delta_secs(&self) -> f64 {
        self.fixed_delta_secs
    }

    /// Physics ticks this frame runs, 0 to 4 under the realm's tick cap: how
    /// many times the physics stages are called this frame.
    #[must_use]
    pub const fn ticks_this_frame(&self) -> u32 {
        self.ticks_this_frame
    }

    /// How far from the last physics tick to the next this frame is drawn,
    /// in `[0, 1)`. For the render stages, to draw between ticks.
    #[must_use]
    pub const fn overstep_fraction(&self) -> f32 {
        self.overstep_fraction
    }
}

// the layout must be the ABI's exactly
const _: () = assert!(size_of::<FrameInfo>() == size_of::<terobit_v1_abi::frame_info::FrameInfo>());
const _: () =
    assert!(align_of::<FrameInfo>() == align_of::<terobit_v1_abi::frame_info::FrameInfo>());
macro_rules! same_offset {
    ($($field:ident),*) => {$(
        const _: () = assert!(
            core::mem::offset_of!(FrameInfo, $field)
                == core::mem::offset_of!(terobit_v1_abi::frame_info::FrameInfo, $field)
        );
    )*};
}
same_offset!(
    delta_secs,
    elapsed_secs,
    frame,
    tick,
    fixed_delta_secs,
    ticks_this_frame,
    overstep_fraction
);

thread_local! {
    /// Drop spot the host writes the current [`FrameInfo`] into.
    static FRAME_INFO: Cell<FrameInfo> = const {
        Cell::new(FrameInfo {
            delta_secs: 0.0,
            elapsed_secs: 0.0,
            frame: 0,
            tick: 0,
            fixed_delta_secs: 0.0,
            ticks_this_frame: 0,
            overstep_fraction: 0.0,
        })
    };
}

// Export the host uses to find the drop spot.
// Name matches `terobit_v1_abi::endpoints::FRAME_INFO_PTR_ENDPOINT`.

/// where frame info lives in guest memory; called by the host
#[unsafe(no_mangle)]
pub extern "C" fn _terobit_v1_frame_info_ptr() -> i32 {
    FRAME_INFO.with(|info| info.as_ptr() as i32)
}
