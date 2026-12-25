//! Vertical motion of one Liquid Crystal lamp. The wind moves the equilibrium
//! height. Inertia and air resistance determine how the lamp follows it.
use std::f64::consts::TAU;

const TRAVEL: f32 = 7.; // 11px sprite in an 18px slot
const MAX_HZ: f32 = 11.5;

#[derive(Default)]
pub(super) struct Light {
    drive: f32,
    hz: f32,
    phase: f64,
    height: f32,
    velocity: f32,
}

impl Light {
    pub fn with_phase(phase: f64) -> Self {
        Self {
            phase,
            ..Self::default()
        }
    }

    pub fn moving(&self) -> bool {
        self.drive > 0. || self.height != 0. || self.velocity != 0.
    }

    pub fn displacement(&self) -> f32 {
        self.height
    }

    fn drive_for(level: f32) -> f32 {
        if level <= 0. {
            return 0.;
        }
        // A little lift near idle, then a rapidly accelerating oscillation.
        const IDLE_HZ: f32 = 0.18;
        const LINEAR_HZ: f32 = 1.42;
        IDLE_HZ + level * (LINEAR_HZ + (MAX_HZ - IDLE_HZ - LINEAR_HZ) * level)
    }

    pub fn advance(&mut self, level: f32, dt: f32, snap: bool) {
        if snap {
            // Resume without simulating a stale gust or replaying a landing.
            *self = Self::with_phase(self.phase);
        } else if self.moving() && dt > 0. {
            // The interval belongs to the previous reading. In particular,
            // a burst arriving after idle must start at the resting pose.
            // Keep the faster spring stable even on a 60 Hz surface.
            let steps = (dt * 960.).round().max(1.) as u32;
            let step = dt / steps as f32;
            for _ in 0..steps {
                self.step(step);
            }
        }

        self.drive = Self::drive_for(level);
    }

    fn step(&mut self, dt: f32) {
        let old_hz = self.hz;
        let response = if self.drive > old_hz { 0.052 } else { 0.095 };
        self.hz += (self.drive - self.hz) * (1. - (-dt / response).exp());
        if self.drive > 0. {
            // Slow drift changes the pace of the main eddy. The smaller,
            // faster fluctuations keep consecutive excursions different.
            let turn = TAU * f64::from((old_hz + self.hz) * 0.5 * dt);
            let angle = self.phase + 0.5 * turn;
            self.phase += turn;
            let drift = (0.347 * angle).sin();
            let sway = (angle + 0.67 * drift).sin();
            let ripple = (1.637 * angle).sin();
            let gust = (0.87 * sway + 0.08 * drift + 0.05 * ripple) as f32;

            // Center the fast swing near mid-travel so it can use almost
            // the entire strip without flattening against either end.
            let lift = TRAVEL * 0.53 * (1. - (-self.hz / 2.45).exp());
            let target = lift + gust * (lift * 0.85).min(TRAVEL - lift);
            let omega = 26. + 10. * self.hz;
            self.integrate(target, omega * omega, 1.4 * omega, 0., dt);
        } else if self.height > 0. {
            // With lift gone the foam coasts, then falls under gravity.
            let drag = 9. + self.velocity.abs();
            self.integrate(0., 0., drag, 220., dt);
        } else {
            // The skin has one compressed pose below the resting frame.
            self.integrate(0., 2300., 58., 0., dt);
            if self.height.abs() < 0.015 && self.velocity.abs() < 0.8 {
                self.height = 0.;
                self.velocity = 0.;
                self.hz = 0.;
            }
        }
        if self.height > TRAVEL || self.height < -1. {
            self.height = self.height.clamp(-1., TRAVEL);
            self.velocity = 0.;
        }
    }

    fn integrate(&mut self, target: f32, stiffness: f32, drag: f32, gravity: f32, dt: f32) {
        // Implicit midpoint for a damped mass, in skin pixels and seconds.
        let force = stiffness * (target - self.height) - drag * self.velocity - gravity;
        let dv = force * dt / (1. + 0.5 * drag * dt + 0.25 * stiffness * dt * dt);
        self.height += (self.velocity + 0.5 * dv) * dt;
        self.velocity += dv;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn higher_levels_accelerate_the_swing_and_use_more_travel() {
        let mut previous = 0;
        let mut previous_span = 0.;
        let mut half_peaks = 0;
        for level in [0.02, 0.25, 0.5, 0.75, 1.] {
            let mut light = Light::default();
            let mut peaks = 0;
            let mut low = TRAVEL;
            let mut high = 0_f32;
            light.advance(level, 0., false);
            for frame in 0..1440 {
                let rising = light.velocity > 0.;
                light.advance(level, 1. / 120., false);
                if frame >= 240 {
                    if rising && light.velocity <= 0. {
                        peaks += 1;
                    }
                    low = low.min(light.height);
                    high = high.max(light.height);
                }
            }
            assert!(peaks > previous);
            previous = peaks;
            assert!(low > 0. && high < TRAVEL);
            assert!(high - low > previous_span);
            previous_span = high - low;
            if level == 0.02 {
                assert!(high < 1.);
            } else if level == 0.5 {
                half_peaks = peaks;
            } else if level == 1. {
                assert!(peaks > 3 * half_peaks && peaks >= 100);
                assert!(high - low > 6.);
            }
        }
    }

    #[test]
    fn a_pause_preserves_momentum_and_a_full_stop_settles() {
        let mut light = Light::default();
        light.advance(0., 0.1, false);
        assert!(!light.moving());
        light.advance(1., 0.12, false);
        assert_eq!(light.height, 0.);
        for _ in 0..360 {
            light.advance(1., 1. / 120., false);
        }
        let before = (light.height, light.velocity);
        light.advance(0., 0., false);
        assert_eq!((light.height, light.velocity), before);
        light.advance(0., 1. / 120., false);
        assert!(light.moving() && light.height != before.0);
        let coasting = (light.height, light.velocity);
        light.advance(1., 0., false);
        assert_eq!((light.height, light.velocity), coasting);
        light.advance(0., 0., false);
        let mut contact = false;
        for _ in 0..120 {
            light.advance(0., 1. / 120., false);
            assert!((-1.0..=TRAVEL).contains(&light.height));
            contact |= light.height < 0.;
        }
        assert!(contact);
        assert!(!light.moving());
    }

    #[test]
    fn same_hover_at_different_refresh_rates_and_no_replay_after_sleep() {
        let run = |hz: u32| {
            let mut light = Light::default();
            light.advance(1., 0., false);
            for _ in 0..hz {
                light.advance(1., 1. / hz as f32, false);
            }
            light
        };
        let mut light = run(60);
        for hz in [60, 90, 120, 144, 165, 240] {
            let mut other = run(hz);
            assert!((light.height - other.height).abs() < 0.02);
            other.advance(0., 0., false);
            for _ in 0..hz {
                other.advance(0., 1. / hz as f32, false);
            }
            assert!(!other.moving());
        }
        light.advance(0., 5., true);
        assert_eq!(light.height, 0.);
        assert!(!light.moving());
    }
}
