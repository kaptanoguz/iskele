//! Closed-form unit-mass spring-damper.
//!
//! `x'' + 2 ζ ω x' + ω² x = ω² target`, with `ω = sqrt(stiffness)` and
//! `ζ = damping`. `iskele_core::MagnificationConfig::spring_damping` is this
//! damping ratio: `1.0` is critically damped. `dt_secs` is clamped to
//! [`MAX_SPRING_DT`] so a stalled frame cannot skip the motion or overflow
//! the exponent.

use iskele_core::SpringState;

/// Largest timestep integrated by one [`step_spring`] call, in seconds.
const MAX_SPRING_DT: f64 = 0.1;

/// `|ζ - 1|` below this uses the critically damped closed form.
const CRITICAL_BAND: f64 = 1.0e-3;

/// Angular frequencies above this snap to the target (UI springs are far smaller).
const MAX_OMEGA: f64 = 1.0e6;

pub(crate) fn step_spring(
    state: SpringState,
    target: f64,
    dt_secs: f64,
    stiffness: f64,
    damping: f64,
) -> SpringState {
    if !target.is_finite() {
        return finite_state(state, 0.0);
    }
    let value = if state.value.is_finite() {
        state.value
    } else {
        target
    };
    let velocity = if state.velocity.is_finite() {
        state.velocity
    } else {
        0.0
    };
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return SpringState { value, velocity };
    }
    if !stiffness.is_finite() || stiffness <= 0.0 {
        return SpringState {
            value: target,
            velocity: 0.0,
        };
    }

    let omega = stiffness.sqrt();
    if !omega.is_finite() || omega > MAX_OMEGA {
        return SpringState {
            value: target,
            velocity: 0.0,
        };
    }
    let zeta = if damping.is_finite() {
        damping.clamp(0.0, 1_000.0)
    } else {
        1.0
    };
    let dt = dt_secs.min(MAX_SPRING_DT);
    let offset = value - target;

    let (next_offset, next_velocity) = if (zeta - 1.0).abs() <= CRITICAL_BAND {
        critical(offset, velocity, omega, dt)
    } else if zeta < 1.0 {
        underdamped(offset, velocity, omega, zeta, dt)
    } else {
        overdamped(offset, velocity, omega, zeta, dt)
    };

    if !next_offset.is_finite() || !next_velocity.is_finite() {
        return SpringState {
            value: target,
            velocity: 0.0,
        };
    }
    SpringState {
        value: target + next_offset,
        velocity: next_velocity,
    }
}

fn finite_state(state: SpringState, fallback: f64) -> SpringState {
    SpringState {
        value: if state.value.is_finite() {
            state.value
        } else {
            fallback
        },
        velocity: if state.velocity.is_finite() {
            state.velocity
        } else {
            0.0
        },
    }
}

/// `y = (y0 + (v0 + ω y0) t) e^{-ω t}`.
fn critical(offset: f64, velocity: f64, omega: f64, dt: f64) -> (f64, f64) {
    let decay = (-omega * dt).exp();
    let slope = velocity + omega * offset;
    let growing = offset + slope * dt;
    let next_offset = decay * growing;
    let next_velocity = decay * (slope - omega * growing);
    (next_offset, next_velocity)
}

fn underdamped(offset: f64, velocity: f64, omega: f64, zeta: f64, dt: f64) -> (f64, f64) {
    let omega_d = omega * (1.0 - zeta * zeta).sqrt();
    if !omega_d.is_finite() || omega_d <= f64::EPSILON {
        return critical(offset, velocity, omega, dt);
    }
    let decay = (-zeta * omega * dt).exp();
    let cos = (omega_d * dt).cos();
    let sin = (omega_d * dt).sin();
    let sine_coeff = (velocity + zeta * omega * offset) / omega_d;
    let next_offset = decay * (offset * cos + sine_coeff * sin);
    let next_velocity = decay
        * ((-zeta * omega * offset + sine_coeff * omega_d) * cos
            + (-zeta * omega * sine_coeff - offset * omega_d) * sin);
    (next_offset, next_velocity)
}

fn overdamped(offset: f64, velocity: f64, omega: f64, zeta: f64, dt: f64) -> (f64, f64) {
    let spread = (zeta * zeta - 1.0).sqrt();
    if !spread.is_finite() {
        return critical(offset, velocity, omega, dt);
    }
    let slow = omega * (-zeta + spread);
    let fast = omega * (-zeta - spread);
    let denom = slow - fast;
    if !denom.is_finite() || denom.abs() <= f64::EPSILON {
        return critical(offset, velocity, omega, dt);
    }
    let slow_coeff = (velocity - fast * offset) / denom;
    let fast_coeff = offset - slow_coeff;
    let slow_exp = (slow * dt).exp();
    let fast_exp = (fast * dt).exp();
    let next_offset = slow_coeff * slow_exp + fast_coeff * fast_exp;
    let next_velocity = slow_coeff * slow * slow_exp + fast_coeff * fast * fast_exp;
    (next_offset, next_velocity)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f64, expected: f64) {
        let diff = (actual - expected).abs();
        assert!(
            diff <= 1e-6,
            "expected {expected}, got {actual} (diff {diff})"
        );
    }

    #[test]
    fn critical_step_matches_closed_form() {
        // ω = 10, dt = 0.1, y0 = -10, v0 = 0 → y = e^{-1} * -20.
        let next = step_spring(
            SpringState {
                value: 0.0,
                velocity: 0.0,
            },
            10.0,
            0.1,
            100.0,
            1.0,
        );
        let decay = (-1.0_f64).exp();
        approx(next.value, 10.0 + decay * -20.0);
        approx(next.velocity, decay * 100.0);
    }

    #[test]
    fn critical_spring_converges_without_overshoot_or_nan() {
        let mut state = SpringState {
            value: 0.0,
            velocity: 0.0,
        };
        let target = 80.0;
        let mut previous = state.value;
        for _ in 0..240 {
            state = step_spring(state, target, 1.0 / 60.0, 320.0, 1.0);
            assert!(state.value.is_finite());
            assert!(state.velocity.is_finite());
            assert!(state.value + 1e-6 >= previous);
            assert!(state.value <= target + 1e-6);
            assert!(state.velocity >= -1e-6);
            previous = state.value;
        }
        assert!((state.value - target).abs() < 1e-3);
        assert!(state.velocity.abs() < 1e-2);
    }

    #[test]
    fn default_overdamped_ratio_moves_toward_target_without_overshoot() {
        // `MagnificationConfig::spring_damping` defaults to 26 (strongly overdamped).
        let mut state = SpringState {
            value: 0.0,
            velocity: 0.0,
        };
        let mut previous = 0.0;
        for _ in 0..180 {
            state = step_spring(state, 80.0, 1.0 / 60.0, 320.0, 26.0);
            assert!(state.value.is_finite() && state.velocity.is_finite());
            assert!(state.value + 1e-6 >= previous);
            assert!(state.value < 80.0);
            previous = state.value;
        }
        assert!(state.value > 20.0);
    }

    #[test]
    fn underdamped_custom_ratio_stays_finite() {
        let mut state = SpringState {
            value: 0.0,
            velocity: 0.0,
        };
        let mut peak = 0.0_f64;
        for _ in 0..180 {
            state = step_spring(state, 50.0, 1.0 / 120.0, 320.0, 0.15);
            assert!(state.value.is_finite() && state.velocity.is_finite());
            peak = peak.max(state.value);
        }
        assert!(peak > 50.0);
        assert!((state.value - 50.0).abs() < 5.0);
    }

    #[test]
    fn bad_timesteps_and_states_stay_finite() {
        let start = SpringState {
            value: 4.0,
            velocity: 1.0,
        };
        let held = step_spring(start, 9.0, -0.5, 320.0, 1.0);
        approx(held.value, 4.0);
        approx(held.velocity, 1.0);

        let non_finite_dt = step_spring(start, 9.0, f64::INFINITY, 320.0, 1.0);
        approx(non_finite_dt.value, 4.0);

        let huge = step_spring(start, 9.0, 1.0e9, 320.0, 1.0);
        let clamped = step_spring(start, 9.0, MAX_SPRING_DT, 320.0, 1.0);
        approx(huge.value, clamped.value);
        approx(huge.velocity, clamped.velocity);
        assert!((huge.value - 9.0).abs() > 0.5);

        let snapped = step_spring(start, 9.0, 0.016, 0.0, 1.0);
        approx(snapped.value, 9.0);
        approx(snapped.velocity, 0.0);

        let recovered = step_spring(
            SpringState {
                value: f64::NAN,
                velocity: f64::NAN,
            },
            9.0,
            0.016,
            320.0,
            1.0,
        );
        assert!(recovered.value.is_finite() && recovered.velocity.is_finite());

        let blown = step_spring(
            SpringState {
                value: 0.0,
                velocity: 1.0e308,
            },
            1.0,
            0.05,
            320.0,
            1.0,
        );
        assert!(blown.value.is_finite() && blown.velocity.is_finite());
    }

    #[test]
    fn resting_spring_stays_at_target() {
        let state = SpringState {
            value: 12.0,
            velocity: 0.0,
        };
        let next = step_spring(state, 12.0, 1.0 / 60.0, 320.0, 1.0);
        approx(next.value, 12.0);
        approx(next.velocity, 0.0);
    }
}
