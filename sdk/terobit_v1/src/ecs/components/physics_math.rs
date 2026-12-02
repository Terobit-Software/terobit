//! Clamping for the physics builders, so every value they produce is one
//! the host accepts.

/// `value` clamped into `min..=max`, or `fallback` if it is NaN.
pub const fn clamp(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_nan() {
        fallback
    } else {
        value.clamp(min, max)
    }
}

/// `v` with its length at most `max`, or zero if any part isn't finite.
/// Scaled a hair under `max`, so rounding never leaves it just over.
#[allow(
    clippy::suboptimal_flops,
    reason = "plain multiply-add keeps results identical on every target; wasm has no fused mul_add"
)]
pub fn clamp_length(v: [f32; 3], max: f32) -> [f32; 3] {
    if v.iter().any(|part| !part.is_finite()) {
        return [0.0; 3];
    }
    let [x, y, z] = v;
    let length = sqrt(x * x + y * y + z * z);
    if length <= max {
        v
    } else {
        let scale = max / length * 0.999_99;
        [x * scale, y * scale, z * scale]
    }
}

/// `f32::sqrt` without std's libm, which wasm32 doesn't link: Newton's
/// method from the bit trick's guess, exact to within an ulp or two for the
/// lengths clamping needs. An infinite input (a huge length) stays infinite.
fn sqrt(value: f32) -> f32 {
    if value <= 0.0 || !value.is_finite() {
        return if value.is_nan() { 0.0 } else { value.max(0.0) };
    }
    let mut guess = f32::from_bits((value.to_bits() >> 1) + 0x1fbd_1df5);
    for _ in 0..4 {
        guess = f32::midpoint(guess, value / guess);
    }
    guess
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqrt_matches_std() {
        for value in [1e-30, 0.25, 1.0, 2.0, 3.0e6, 1.0e30, f32::MAX] {
            let ours = sqrt(value);
            let std = value.sqrt();
            assert!(
                ((ours - std) / std).abs() < 1e-6,
                "{value}: {ours} vs {std}"
            );
        }
        assert_eq!(sqrt(0.0), 0.0);
        assert_eq!(sqrt(f32::INFINITY), f32::INFINITY);
    }

    #[test]
    fn clamped_lengths_are_never_over() {
        for max in [1.0, 1_000.0, 1.0e8, 1.0e9] {
            for v in [
                [max, max, max],
                [f32::MAX, 0.0, 0.0],
                [f32::MAX; 3],
                [-max * 2.0, 0.0, 0.0],
            ] {
                let [x, y, z] = clamp_length(v, max);
                let length = f64::from(x).hypot(f64::from(y)).hypot(f64::from(z));
                assert!(length <= f64::from(max), "{v:?} at {max}: {length}");
            }
        }
        assert_eq!(clamp_length([f32::NAN, 1.0, 1.0], 10.0), [0.0; 3]);
        assert_eq!(clamp_length([1.0, 2.0, 2.0], 10.0), [1.0, 2.0, 2.0]);
    }
}
