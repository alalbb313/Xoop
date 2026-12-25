//! The two bars remember the session maximum. Only labels and lamps adapt
//! to recent traffic in their own direction.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

// Background packets alone should not fill the entire gauge.
const FLOOR: u64 = 4096;

#[derive(Clone, Copy, Default)]
pub(super) struct BarScale(u64);

impl BarScale {
    pub fn fraction(self, rate: u64) -> f32 {
        (rate as f64 / self.0.max(FLOOR) as f64).min(1.) as f32
    }
}

// Desktop keeps this small table alive across meter restarts. Never keep
// the sampler, traffic counters or tracing session alive to remember a peak.
#[derive(Clone, Default)]
pub(in crate::desktop) struct SessionPeaks(Arc<Mutex<HashMap<u64, BarScale>>>);

impl SessionPeaks {
    pub(super) fn observe(&self, id: u64, (down, up): (u64, u64)) -> BarScale {
        let mut peaks = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let scale = peaks.entry(id).or_default();
        scale.0 = scale.0.max(down).max(up);
        *scale
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Scale {
    peak: f64,
    hold: f64,
}

impl Scale {
    pub fn observe(&mut self, rate: u64, elapsed: f64) {
        const HOLD: f64 = 10.;
        const HALF_LIFE: f64 = 12.;
        let rate = rate as f64;
        let decay = (elapsed - self.hold).max(0.);
        self.hold = (self.hold - elapsed).max(0.);
        self.peak = (self.peak * (-decay / HALF_LIFE).exp2()).max(FLOOR as f64);
        if rate >= self.peak {
            self.peak = rate;
            self.hold = HOLD;
        }
    }

    pub fn fraction(self, rate: u64) -> f32 {
        (rate as f64 / self.peak.max(1.)).min(1.) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directional_peaks_calibrate_and_decay_independently() {
        let (mut down, mut up) = (Scale::default(), Scale::default());
        down.observe(800_000, 1.);
        up.observe(10_000, 1.);
        down.observe(200_000, 1.);
        up.observe(20_000, 1.);
        assert_eq!(down.fraction(200_000), 0.25);
        assert_eq!(up.fraction(20_000), 1.);
        down.observe(0, 9.);
        assert_eq!(down.peak, 800_000.);
        down.observe(200_000, 12.);
        assert_eq!(down.fraction(200_000), 0.5);
        assert_eq!(up.peak, 20_000.);
        down.observe(200_000, 25.);
        assert_eq!(down.fraction(200_000), 1.);
        up.observe(0, 90.);
        assert!(up.fraction(100) < 0.05);
    }

    #[test]
    fn bars_only_grow_the_scale_and_only_for_the_current_adapter_and_session() {
        let session = SessionPeaks::default();
        let meter = session.clone();
        assert_eq!(meter.observe(1, (100_000_000, 0)).fraction(20_000_000), 0.2);
        assert_eq!(meter.observe(2, (0, 20_000_000)).fraction(20_000_000), 1.);
        drop(meter);
        let reopened = session.clone();
        assert_eq!(reopened.observe(1, (0, 0)).fraction(20_000_000), 0.2);
        assert_eq!(
            reopened
                .observe(1, (20_000_000, 200_000_000))
                .fraction(20_000_000),
            0.1
        );
        assert_eq!(reopened.observe(2, (0, 0)).fraction(10_000_000), 0.5);
        let fresh = SessionPeaks::default();
        assert_eq!(fresh.observe(1, (20_000_000, 0)).fraction(20_000_000), 1.);
        assert_eq!(fresh.observe(3, (100, 0)).fraction(100), 100. / 4096.);
    }

    #[test]
    fn uneven_samples_do_not_change_the_release_rate() {
        let run = |dt, n| {
            let mut s = Scale::default();
            s.observe(3_000_000, 0.);
            for _ in 0..n {
                s.observe(50_000, dt);
            }
            s.peak
        };
        assert!((run(0.24, 100) - run(1., 24)).abs() < 0.01);
    }
}
