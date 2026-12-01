use runtime_consts::physics::{
    DEFAULT_GRAVITY, DEFAULT_TICK_RATE, MAX_GRAVITY, MAX_TICK_RATE, MIN_TICK_RATE,
};
use snafu::{Snafu, ensure};

/// a realm's physics settings, from the `[physics]` table of `manifest.toml`.
///
/// the same in both packs of a realm, and always present in a v1 manifest: a
/// source manifest without the table, or without a field, gets the defaults
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct PhysicsV1 {
    /// physics ticks per second, from `MIN_TICK_RATE` to `MAX_TICK_RATE`
    pub tick_rate: u32,
    /// gravity in m/s², `[x, y, z]`. every part finite, and the magnitude at
    /// most `MAX_GRAVITY`
    pub gravity: [f32; 3],
}

impl Default for PhysicsV1 {
    fn default() -> Self {
        Self {
            tick_rate: DEFAULT_TICK_RATE,
            gravity: DEFAULT_GRAVITY,
        }
    }
}

/// physics settings out of range. checked when `manifest.toml` is loaded and
/// again when a pack's manifest is decoded, since pack bytes are untrusted
#[derive(Debug, Snafu, PartialEq)]
#[snafu(visibility(pub(crate)))]
pub enum PhysicsSettingsError {
    /// `physics.tick_rate` is `tick_rate` Hz, but it must be from
    /// `MIN_TICK_RATE` to `MAX_TICK_RATE` Hz
    #[snafu(display(
        "`physics.tick_rate` is {tick_rate} Hz, but it must be from {MIN_TICK_RATE} to {MAX_TICK_RATE} Hz"
    ))]
    TickRateOutOfRange {
        /// the tick rate given
        tick_rate: u32,
    },

    /// `physics.gravity` is `gravity`, but every part must be a finite number
    #[snafu(display("`physics.gravity` is {gravity:?}, but every part must be a finite number"))]
    GravityNotFinite {
        /// the gravity given
        gravity: [f32; 3],
    },

    /// `physics.gravity` is `gravity`, a magnitude of `magnitude` m/s², but the
    /// most allowed is `MAX_GRAVITY` m/s²
    #[snafu(display(
        "`physics.gravity` is {gravity:?}, a magnitude of {magnitude} m/s², but the most allowed is {MAX_GRAVITY} m/s²"
    ))]
    GravityTooStrong {
        /// the gravity given
        gravity: [f32; 3],
        /// the magnitude given
        magnitude: f64,
    },
}

impl PhysicsV1 {
    /// the rules every manifest's physics settings must follow
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsSettingsError`] saying what failed.
    pub fn validate(&self) -> Result<(), PhysicsSettingsError> {
        ensure!(
            (MIN_TICK_RATE..=MAX_TICK_RATE).contains(&self.tick_rate),
            TickRateOutOfRangeSnafu {
                tick_rate: self.tick_rate
            }
        );
        let gravity = self.gravity;
        ensure!(
            gravity.iter().all(|v| v.is_finite()),
            GravityNotFiniteSnafu { gravity }
        );
        // in f64, so squaring a large finite f32 can't overflow to infinity
        let magnitude = gravity
            .iter()
            .map(|&v| f64::from(v) * f64::from(v))
            .sum::<f64>()
            .sqrt();
        ensure!(
            magnitude <= f64::from(MAX_GRAVITY),
            GravityTooStrongSnafu { gravity, magnitude }
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(tick_rate: u32, gravity: [f32; 3]) -> PhysicsV1 {
        PhysicsV1 { tick_rate, gravity }
    }

    #[test]
    fn defaults_are_the_constants_and_valid() {
        let physics = PhysicsV1::default();
        assert_eq!(physics.tick_rate, DEFAULT_TICK_RATE);
        assert_eq!(physics.gravity, DEFAULT_GRAVITY);
        assert_eq!(physics.validate(), Ok(()));
    }

    #[test]
    fn tick_rate_bounds_are_inclusive() {
        for ok in [
            MIN_TICK_RATE,
            MIN_TICK_RATE + 1,
            60,
            MAX_TICK_RATE - 1,
            MAX_TICK_RATE,
        ] {
            assert_eq!(with(ok, DEFAULT_GRAVITY).validate(), Ok(()), "{ok}");
        }
        for bad in [0, 1, MIN_TICK_RATE - 1, MAX_TICK_RATE + 1, u32::MAX] {
            assert_eq!(
                with(bad, DEFAULT_GRAVITY).validate(),
                Err(PhysicsSettingsError::TickRateOutOfRange { tick_rate: bad }),
                "{bad}"
            );
        }
    }

    #[test]
    fn gravity_up_to_the_max_is_allowed_on_every_axis() {
        for axis in 0..3 {
            for value in [MAX_GRAVITY, -MAX_GRAVITY, 0.0, -0.0, f32::MIN_POSITIVE] {
                let mut gravity = [0.0; 3];
                gravity[axis] = value;
                assert_eq!(with(60, gravity).validate(), Ok(()), "{gravity:?}");
            }
        }
        // zero gravity is a valid choice
        assert_eq!(with(60, [0.0; 3]).validate(), Ok(()));
    }

    #[test]
    fn gravity_past_the_max_is_refused() {
        let just_over = f32::from_bits(MAX_GRAVITY.to_bits() + 1);
        for gravity in [
            [just_over, 0.0, 0.0],
            [0.0, -just_over, 0.0],
            [0.0, 0.0, 1_000.0],
            // each part is under the max, the magnitude isn't
            [60.0, 60.0, 60.0],
            [f32::MAX, f32::MAX, f32::MAX],
            [f32::MIN, 0.0, 0.0],
        ] {
            assert!(
                matches!(
                    with(60, gravity).validate(),
                    Err(PhysicsSettingsError::GravityTooStrong { .. })
                ),
                "{gravity:?}"
            );
        }
    }

    #[test]
    fn nan_and_infinite_gravity_is_refused() {
        for bad in [f32::NAN, -f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for axis in 0..3 {
                let mut gravity = [0.0; 3];
                gravity[axis] = bad;
                assert!(
                    matches!(
                        with(60, gravity).validate(),
                        Err(PhysicsSettingsError::GravityNotFinite { .. })
                    ),
                    "{gravity:?}"
                );
            }
        }
        // a nan whose payload isn't the default one
        let odd_nan = f32::from_bits(0x7fc0_1234);
        assert!(with(60, [0.0, odd_nan, 0.0]).validate().is_err());
    }

    #[test]
    fn a_bad_tick_rate_is_reported_before_bad_gravity() {
        assert!(matches!(
            with(0, [f32::NAN; 3]).validate(),
            Err(PhysicsSettingsError::TickRateOutOfRange { .. })
        ));
    }

    #[test]
    fn errors_name_the_field() {
        let rate = with(0, DEFAULT_GRAVITY).validate().unwrap_err().to_string();
        assert!(rate.contains("physics.tick_rate"), "{rate}");
        let nan = with(60, [f32::NAN; 3]).validate().unwrap_err().to_string();
        assert!(nan.contains("physics.gravity"), "{nan}");
        let strong = with(60, [0.0, -500.0, 0.0])
            .validate()
            .unwrap_err()
            .to_string();
        assert!(strong.contains("physics.gravity"), "{strong}");
    }
}
