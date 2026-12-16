//! Launch and attention bounce curve.
//!
//! The motion is two upward hops inside `duration_ms`: a full hop, then a
//! smaller rebound, both returning to zero. The result is a unitless lift in
//! `0.0..=1.0` that callers scale by icon size.

/// Share of the duration used by the first hop. The rest is the rebound.
const FIRST_HOP: f64 = 0.65;

/// Peak of the second hop relative to the first.
const REBOUND_SCALE: f64 = 0.4;

/// Positive cross-axis lift for a launch or attention bounce.
///
/// Returns `0` when `duration_ms` is `0`, at `elapsed_ms == 0`, and once
/// `elapsed_ms >= duration_ms`.
#[must_use]
pub fn bounce_offset(elapsed_ms: u64, duration_ms: u64) -> f64 {
    if duration_ms == 0 || elapsed_ms == 0 || elapsed_ms >= duration_ms {
        return 0.0;
    }
    let t = (elapsed_ms as f64) / (duration_ms as f64);
    if !t.is_finite() {
        return 0.0;
    }
    if t < FIRST_HOP {
        (t / FIRST_HOP * std::f64::consts::PI).sin()
    } else {
        let rebound = (t - FIRST_HOP) / (1.0 - FIRST_HOP);
        REBOUND_SCALE * (rebound * std::f64::consts::PI).sin()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f64, expected: f64) {
        let diff = (actual - expected).abs();
        assert!(
            diff <= 1e-9,
            "expected {expected}, got {actual} (diff {diff})"
        );
    }

    #[test]
    fn bounce_is_two_hops_that_start_and_end_at_rest() {
        assert!(bounce_offset(0, 1_000).abs() <= 1e-12);
        assert!(bounce_offset(1_000, 1_000).abs() <= 1e-12);
        assert!(bounce_offset(1_001, 1_000).abs() <= 1e-12);
        assert!(bounce_offset(10, 0).abs() <= 1e-12);

        // First hop midpoint (t = 0.325) and rebound midpoint (t = 0.825).
        approx(bounce_offset(325, 1_000), 1.0);
        approx(bounce_offset(650, 1_000), 0.0);
        approx(bounce_offset(825, 1_000), REBOUND_SCALE);

        let mut first_peak = 0.0_f64;
        let mut second_peak = 0.0_f64;
        for elapsed in 0..=1_000 {
            let offset = bounce_offset(elapsed, 1_000);
            assert!(offset.is_finite());
            assert!((0.0..=1.0).contains(&offset));
            if elapsed <= 650 {
                first_peak = first_peak.max(offset);
            } else {
                second_peak = second_peak.max(offset);
            }
        }
        assert!(first_peak > second_peak);
        assert!((first_peak - 1.0).abs() <= 1e-9);
        assert!((second_peak - REBOUND_SCALE).abs() <= 1e-3);
    }
}
