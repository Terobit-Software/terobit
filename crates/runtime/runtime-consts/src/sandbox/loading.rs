use std::ops::RangeInclusive;

/// The range which the sandbox currently supports, anything outside is
/// considered unsupported.
pub const MODULE_ABI_SUPPORT: RangeInclusive<i32> = 0..=1;
