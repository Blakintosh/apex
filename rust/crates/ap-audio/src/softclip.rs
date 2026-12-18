//! Keeps the mix inside full scale (C# `SoftClipSampleProvider`, AP-SND-12). Overlapping notetrack sounds sum past ±1
//! (a reload's foley and mag sounds land on the same frames), which the device would hard-clip. Samples under the
//! knee pass untouched; above it a tanh curve bends them towards ±1 without reaching it. It is per sample with no
//! envelope, so quiet sounds are never ducked by loud ones, and the curve meets the straight line with the same
//! slope, so the bend adds no click.

/// Where the bend starts.
pub const KNEE: f32 = 0.8;

/// One sample through the curve.
#[must_use]
pub fn shape(x: f32) -> f32 {
    let a = x.abs();
    if a <= KNEE || x.is_nan() {
        return x;
    }
    let room = 1.0 - KNEE;
    // tanh never exceeds 1, so this never exceeds KNEE + room = 1 (it reaches it only where float rounding says so).
    (KNEE + room * ((a - KNEE) / room).tanh()).copysign(x)
}

/// Every sample of `samples` through [`shape`].
pub fn process(samples: &mut [f32]) {
    for s in samples {
        *s = shape(*s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_snd_12_unchanged_up_to_the_knee() {
        for x in [0.0, 0.3, -0.3, 0.8, -0.8] {
            assert_eq!(shape(x), x);
        }
    }

    #[test]
    fn ap_snd_12_bends_above_the_knee_and_never_passes_one() {
        // Golden values computed with the C# expression `0.8f + 0.2f * MathF.Tanh((a - 0.8f) / 0.2f)`.
        let golden = [(0.9_f32, 0.8 + 0.2 * (0.5_f32).tanh()), (1.0, 0.8 + 0.2 * (1.0_f32).tanh())];
        for (x, want) in golden {
            assert!((shape(x) - want).abs() < 1e-6);
            assert!((shape(-x) + want).abs() < 1e-6);
        }
        for x in [1.0_f32, 2.0, 10.0, 1e6, f32::INFINITY] {
            assert!(shape(x) <= 1.0 && shape(x) > KNEE);
            assert!(shape(-x) >= -1.0);
        }
    }

    #[test]
    fn ap_snd_12_slope_matches_at_the_knee_and_nan_passes() {
        let eps = 1e-3_f32;
        let slope = (shape(KNEE + eps) - KNEE) / eps;
        assert!((slope - 1.0).abs() < 0.01, "{slope}");
        assert!(shape(f32::NAN).is_nan());
    }

    #[test]
    fn ap_snd_12_quiet_sounds_are_not_ducked_by_loud_ones() {
        let mut mix = [0.1_f32, 3.0, 0.1];
        process(&mut mix);
        assert_eq!(mix[0], 0.1);
        assert_eq!(mix[2], 0.1);
    }
}
