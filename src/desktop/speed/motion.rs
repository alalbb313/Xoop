//! Use a single presentation time for all parts of one panel.
use super::{
    RATE_INTERVAL, Reading, SLOW_INTERVAL, digits,
    light::Light,
    scale::{BarScale, Scale},
};
use std::time::Instant;

pub(super) struct Number {
    pub text: String,
    pub value: Option<u64>,
}

impl Default for Number {
    fn default() -> Self {
        Self {
            // The longest Liquid Crystal field is five ASCII glyphs.
            text: String::with_capacity(5),
            value: None,
        }
    }
}

impl Number {
    fn update(&mut self, value: Option<u64>, format: fn(u64, &mut String) -> std::fmt::Result) {
        if self.value != value {
            self.value = value;
            self.text.clear();
            if let Some(value) = value {
                format(value, &mut self.text).expect("writing to a String cannot fail");
            }
        }
    }
}

#[derive(Default)]
struct Spring {
    position: f32,
    velocity: f32,
    target: f32,
}

impl Spring {
    // Displacement from the target and velocity of the bar after t seconds.
    fn response(delta: f32, velocity: f32, t: f32) -> (f32, f32) {
        let (sin, cos) = (14. * t).sin_cos();
        let decay = (-22. * t).exp();
        let b = (velocity + 22. * delta) / 14.;
        (
            decay * (delta * cos + b * sin),
            decay * (velocity * cos - (22. * b + 14. * delta) * sin),
        )
    }

    fn advance(&mut self, target: f32, dt: f32, snap: bool) {
        if snap {
            self.position = target;
            self.velocity = 0.;
        } else if self.moving() {
            // Integrate the old target up to now so a new reading after idle
            // starts here, with the current velocity. No fixed frame step.
            let (delta, velocity) = Self::response(self.position - self.target, self.velocity, dt);
            self.position = self.target + delta;
            self.velocity = velocity;
        }
        self.target = target;
        if (self.position - target).abs() < 0.0005 && self.velocity.abs() < 0.01 {
            self.position = target;
            self.velocity = 0.;
        }
    }

    fn moving(&self) -> bool {
        self.position != self.target || self.velocity != 0.
    }
}

#[derive(Default)]
pub(super) struct Flow {
    pub number: Number,
    last_sample: Option<Instant>,
    number_phase: f64,
    bar: Spring,
    light: Light,
}

impl Flow {
    fn update_number(&mut self, value: Option<u64>, level: f32, at: Instant, snap: bool) {
        if !snap && self.last_sample == Some(at) {
            return;
        }
        let last = self.last_sample.replace(at);
        let old = self.number.value.unwrap_or_default();
        let new = value.unwrap_or_default();
        // Clear immediately at zero and never carry a stale order of
        // magnitude through a sudden change such as 100M -> 100K.
        let jump = old.max(new) >= 1000 && old.max(new) / 10 >= old.min(new);
        // A directional peak consumes every sample, even if the worker woke a
        // millisecond early. An extra deadline here would drop samples.
        if !snap
            && old != 0
            && new != 0
            && !jump
            && level < 1.
            && let Some(last) = last
        {
            // One cycle takes ten samples at rest and one at full scale.
            // Retain fractional progress so the intermediate speeds are
            // independent of compositor frames and timer jitter.
            let ticks = SLOW_INTERVAL.as_secs_f64() / RATE_INTERVAL.as_secs_f64();
            let elapsed = at.saturating_duration_since(last).as_secs_f64();
            let level = f64::from(level);
            // Accelerate most near this direction's peak.
            let pace = 1. + (ticks - 1.) * level.powi(3);
            self.number_phase += elapsed / RATE_INTERVAL.as_secs_f64() * pace;
            if self.number_phase < ticks {
                return;
            }
            self.number_phase %= ticks;
        } else {
            self.number_phase = 0.;
        }
        self.number.update(value, digits::write_rate);
    }

    fn update(
        &mut self,
        value: Option<u64>,
        (direction, display): (Scale, BarScale),
        activity: u64,
        sampled_at: Instant,
        dt: f32,
        snap: bool,
    ) {
        let bytes = value.unwrap_or_default();
        // Only the bars share a scale. A large download must not slow
        // the upload label or its lamp, and vice versa.
        self.update_number(value, direction.fraction(bytes), sampled_at, snap);
        // Frame zero is blank. Non-zero traffic keeps at least one lit
        // segment, even when the other direction sets a much higher peak.
        let target = if bytes == 0 {
            0.
        } else {
            display.fraction(bytes).max(1. / 25.)
        };
        self.bar.advance(target, dt, snap);
        // Use the same directional peak with the most recent sample so a
        // burst can move the lamp before it fills the rolling window.
        let wind = if activity <= 512 {
            0.
        } else {
            direction.fraction(activity)
        };
        self.light.advance(wind, dt, snap);
    }

    pub fn light(&self) -> f32 {
        self.light.displacement()
    }

    pub fn bar_frame(&self) -> f32 {
        self.bar.position.clamp(0., 1.) * 25.
    }

    fn moving(&self) -> bool {
        self.bar.moving() || self.light.moving()
    }
}

pub(super) struct Motion {
    selected: Option<u64>,
    last: Option<Instant>,
    pub ping: Number,
    pub connections: Number,
    pub down: Flow,
    pub up: Flow,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            selected: None,
            last: None,
            ping: Number::default(),
            connections: Number::default(),
            down: Flow::default(),
            // Equal rates still produce two independent streams of air.
            up: Flow {
                light: Light::with_phase(2.4),
                ..Flow::default()
            },
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Cadence {
    Animate,
    Idle,
}

impl Motion {
    pub fn advance(&mut self, reading: Reading, now: Instant) -> Cadence {
        let dt = self
            .last
            .replace(now)
            .map_or(1., |last| now.saturating_duration_since(last).as_secs_f32());
        // After suspend, do not replay stale readings or a missed animation.
        // Never animate the previous adapter's bytes through the new scale.
        let snap = dt >= 0.75 || self.selected != reading.selected;
        self.selected = reading.selected;
        self.ping
            .update(reading.ping_ms.map(u64::from), digits::write_latency);
        self.connections
            .update(reading.connections.map(u64::from), digits::write_compact);
        let sampled_at = reading.sampled_at.unwrap_or(now);
        let (down, up) = reading.scales;
        let display = reading.bar_scale;
        self.down.update(
            reading.rates.map(|r| r.0),
            (down, display),
            reading.activity.0,
            sampled_at,
            dt,
            snap,
        );
        self.up.update(
            reading.rates.map(|r| r.1),
            (up, display),
            reading.activity.1,
            sampled_at,
            dt,
            snap,
        );
        if self.down.moving() || self.up.moving() {
            Cadence::Animate
        } else {
            Cadence::Idle
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::SessionPeaks;
    use super::*;
    use std::time::Duration;

    fn calibrated(peak: u64) -> Scale {
        let mut scale = Scale::default();
        scale.observe(peak, 0.);
        scale
    }

    #[test]
    fn a_zero_millisecond_reply_is_visible_and_is_different_from_a_timeout() {
        let mut motion = Motion::default();
        let start = Instant::now();
        let mut reading = Reading {
            ping_ms: Some(0),
            connections: Some(0),
            rates: Some((0, 0)),
            ..Reading::default()
        };
        motion.advance(reading, start);
        assert_eq!(motion.ping.text, "0");
        assert!(motion.connections.text.is_empty() && motion.up.number.text.is_empty());
        reading.ping_ms = None;
        motion.advance(reading, start + RATE_INTERVAL);
        assert!(motion.ping.text.is_empty() && motion.ping.value.is_none());
    }

    #[test]
    fn changing_adapters_never_shows_the_old_rate_against_the_new_peak() {
        let peaks = SessionPeaks::default();
        let mut motion = Motion::default();
        let mut reading = Reading {
            selected: Some(1),
            rates: Some((10_000_000, 0)),
            bar_scale: peaks.observe(1, (10_000_000, 0)),
            activity: (10_000_000, 0),
            ..Reading::default()
        };
        let start = Instant::now();
        reading.scales.0.observe(10_000_000, 0.);
        motion.advance(reading, start);
        motion.advance(reading, start + Duration::from_millis(100));
        assert!(motion.down.light() > 0.);
        reading.selected = Some(2);
        reading.rates = Some((5000, 0));
        reading.activity = (0, 0);
        reading.scales = (calibrated(5_000), calibrated(20_000));
        reading.bar_scale = peaks.observe(2, (5_000, 20_000));
        motion.advance(reading, start + Duration::from_millis(120));
        assert_eq!(motion.down.number.value, Some(5000));
        assert_eq!(motion.down.bar_frame(), 6.25);
        assert_eq!(motion.down.light(), 0.);
    }

    #[test]
    fn switching_adapters_resets_a_nearly_due_label() {
        let start = Instant::now();
        let mut motion = Motion::default();
        let mut reading = Reading {
            selected: Some(1),
            scales: (calibrated(1_000_000), Scale::default()),
            ..Reading::default()
        };
        for step in 0..=11 {
            let at = start + RATE_INTERVAL * step;
            if step == 9 {
                reading.selected = Some(2);
                reading.scales.0 = calibrated(500_000);
            }
            reading.sampled_at = Some(at);
            reading.rates = Some((10_000 + u64::from(step) * 100, 0));
            motion.advance(reading, at);
            let expected = if step < 9 { 10_000 } else { 10_900 };
            assert_eq!(motion.down.number.value, Some(expected));
        }
    }

    #[test]
    fn digit_buffers_survive_unit_changes_zero_and_missing_samples() {
        let mut rate = Number::default();
        let mut count = Number::default();
        let buffers = (rate.text.as_ptr(), count.text.as_ptr());
        for sample in [
            Some(99_900),
            Some(7),
            Some(0),
            Some(1_000_000),
            None,
            Some(u64::MAX),
        ] {
            rate.update(sample, digits::write_rate);
            count.update(sample, digits::write_compact);
            assert_eq!(rate.text, sample.map(digits::rate).unwrap_or_default());
            assert_eq!(count.text, sample.map(digits::compact).unwrap_or_default());
            assert_eq!((rate.text.as_ptr(), count.text.as_ptr()), buffers);
        }
    }

    #[test]
    fn equal_traffic_does_not_lock_the_lights_together() {
        let start = Instant::now();
        let mut motion = Motion::default();
        let reading = Reading {
            activity: (5_000_000, 5_000_000),
            scales: (calibrated(5_000_000), calibrated(5_000_000)),
            ..Reading::default()
        };
        let mut difference = 0.;
        for frame in 0..240 {
            let time = start + Duration::from_secs_f64(frame as f64 / 120.);
            assert_eq!(motion.advance(reading, time), Cadence::Animate);
            difference += (motion.down.light() - motion.up.light()).abs();
        }
        assert!(difference / 240. > 0.5);
    }

    #[test]
    fn independent_peaks_control_the_lights_and_stopping_traffic_lets_them_settle() {
        let start = Instant::now();
        let mut motion = Motion::default();
        let mut reading = Reading::default();
        reading.activity = (512, 512);
        assert_eq!(motion.advance(reading, start), Cadence::Idle);
        let tick = |motion: &mut Motion, reading| {
            let now = motion.last.unwrap() + Duration::from_millis(10);
            motion.advance(reading, now)
        };
        reading.activity = (10_000, 10_000);
        for swap in [false, true] {
            reading.scales = if swap {
                (calibrated(1_000_000), calibrated(10_000))
            } else {
                (calibrated(10_000), calibrated(1_000_000))
            };
            let mut low = 7_f32;
            let mut high = 0_f32;
            for i in 0..250 {
                assert_eq!(tick(&mut motion, reading), Cadence::Animate);
                if i > 50 {
                    let (fast, slow) = if swap {
                        (&motion.up, &motion.down)
                    } else {
                        (&motion.down, &motion.up)
                    };
                    low = low.min(fast.light());
                    high = high.max(fast.light());
                    assert!((0.0..1.0).contains(&slow.light()));
                }
            }
            assert!(low > 0. && high < 7. && high - low > 5.5);
        }
        reading.activity = (0, 0);
        assert_eq!(tick(&mut motion, reading), Cadence::Animate);
        for _ in 0..100 {
            let cadence = tick(&mut motion, reading);
            if motion.down.light() != 0. || motion.up.light() != 0. {
                assert_eq!(cadence, Cadence::Animate);
            }
        }
        assert_eq!(tick(&mut motion, reading), Cadence::Idle);
        assert_eq!((motion.down.light(), motion.up.light()), (0., 0.));
    }

    #[test]
    fn same_motion_at_different_refresh_rates() {
        let run = |hz: u32| {
            let mut s = Spring::default();
            s.advance(1., 0.125, false);
            assert_eq!(s.position, 0.);
            for _ in 0..hz / 4 {
                s.advance(1., 1. / hz as f32, false);
            }
            s
        };
        let a = run(60);
        let b = run(144);
        assert!((a.position - b.position).abs() < 0.00001);
        assert!((a.velocity - b.velocity).abs() < 0.0001);
    }

    #[test]
    fn retarget_keeps_momentum_and_settles() {
        let mut s = Spring::default();
        s.advance(1., 0., false);
        s.advance(1., 0.05, false);
        let before = (s.position, s.velocity);
        assert!(before.1 > 0.);
        s.advance(0., 0., false);
        assert_eq!((s.position, s.velocity), before);
        for _ in 0..60 {
            s.advance(0., 1. / 60., false);
        }
        assert!(!s.moving());
        assert_eq!(s.position, 0.);
    }

    #[test]
    fn small_rates_stay_visible_then_return_to_idle() {
        let mut motion = Motion::default();
        let mut reading = Reading::default();
        reading.scales.0.observe(1 << 30, 1.);
        reading.bar_scale = SessionPeaks::default().observe(1, (1 << 30, 0));
        reading.rates = Some((1, 0));
        let start = Instant::now();
        assert_eq!(motion.advance(reading, start), Cadence::Idle);
        assert!(motion.down.bar_frame() >= 1.);
        reading.rates = Some((0, 0));
        let mut cadence = Cadence::Animate;
        for i in 1..=120 {
            cadence = motion.advance(reading, start + Duration::from_millis(16 * i));
        }
        assert_eq!(cadence, Cadence::Idle);
        assert_eq!(motion.down.bar_frame(), 0.);
        assert_eq!(motion.down.light(), 0.);
    }

    #[test]
    fn a_small_upload_at_its_peak_refreshes_faster_than_a_download_far_below_its_peak() {
        let start = Instant::now();
        let mut motion = Motion::default();
        let mut reading = Reading {
            scales: (calibrated(2_000_000_000), calibrated(10_000)),
            ..Reading::default()
        };
        for i in 0..=20 {
            let at = start + Duration::from_millis(200 * i);
            let down = 100_000_000 + i * 1_000_000;
            let up = 10_000 + i * 100;
            reading.sampled_at = Some(at);
            reading.rates = Some((down, up));
            reading.activity = (down, up);
            reading.scales.0.observe(down, 0.2);
            reading.scales.1.observe(up, 0.2);
            motion.advance(reading, at);
            assert_eq!(
                motion.down.number.text,
                digits::rate(100_000_000 + (i / 10) * 10_000_000)
            );
            assert_eq!(motion.up.number.text, digits::rate(up));
        }
    }

    #[test]
    fn full_speed_does_not_skip_samples_when_the_timer_jitters() {
        let start = Instant::now();
        let mut motion = Motion::default();
        for i in 0..=50 {
            let at = start + Duration::from_millis(i * 200 - i % 2);
            let up = 25_000 + i * 100;
            let reading = Reading {
                sampled_at: Some(at),
                rates: Some((100 + i, up)),
                activity: (100 + i, up),
                scales: (calibrated(100_000), calibrated(up)),
                ..Reading::default()
            };
            motion.advance(reading, at);
            assert_eq!(motion.up.number.text, digits::rate(up));
            assert_eq!(motion.down.number.value, Some(100 + (i / 10) * 10));
        }
    }

    #[test]
    fn identical_rates_show_equal_bars_but_refresh_labels_independently() {
        let start = Instant::now();
        let count = |down_peak, up_peak| {
            let mut motion = Motion::default();
            let mut reading = Reading {
                scales: (calibrated(down_peak), calibrated(up_peak)),
                bar_scale: SessionPeaks::default().observe(1, (down_peak, up_peak)),
                ..Reading::default()
            };
            let mut changes = (0, 0);
            for step in 0..=20 {
                let at = start + RATE_INTERVAL * step;
                let rate = 10_000 + 100 * u64::from(step);
                reading.sampled_at = Some(at);
                reading.rates = Some((rate, rate));
                reading.activity = (rate, rate);
                reading.scales.0.observe(rate, 0.2);
                reading.scales.1.observe(rate, 0.2);
                let before = (motion.down.number.value, motion.up.number.value);
                motion.advance(reading, at);
                assert_eq!(motion.down.bar_frame(), motion.up.bar_frame());
                if step > 0 {
                    changes.0 += usize::from(before.0 != motion.down.number.value);
                    changes.1 += usize::from(before.1 != motion.up.number.value);
                }
            }
            changes
        };
        let (slow, fast) = count(1_000_000, 14_000);
        let (down_fast, up_slow) = count(14_000, 1_000_000);
        assert_eq!((fast, slow), (down_fast, up_slow));
        let (medium, peak) = count(20_000, 10_000);
        assert!(slow > 0 && slow < medium && medium < fast && fast < peak);
        assert_eq!((slow, peak), (2, 20));
    }

    #[test]
    fn retiring_a_peak_speeds_up_the_label_without_a_change_in_lamp_activity() {
        let mut motion = Motion::default();
        let mut reading = Reading {
            scales: (calibrated(40_000), Scale::default()),
            activity: (10_000, 0),
            ..Reading::default()
        };
        let start = Instant::now();
        for step in 0..=180 {
            let at = start + RATE_INTERVAL * step;
            let rate = 10_000 + u64::from(step) * 100;
            reading.sampled_at = Some(at);
            reading.rates = Some((rate, 0));
            reading.scales.0.observe(rate, 0.2);
            motion.advance(reading, at);
            if step == 1 {
                assert_eq!(motion.down.number.value, Some(10_000));
            }
            if step >= 160 {
                assert_eq!(reading.scales.0.fraction(rate), 1.);
                assert_eq!(motion.down.number.value, Some(rate));
            }
        }
    }

    #[test]
    fn label_clock_uses_new_samples_only_and_keeps_fractional_ticks() {
        let start = Instant::now();
        let run = |hz: u32| {
            let mut motion = Motion::default();
            let mut reading = Reading {
                activity: (100_000, 0),
                ..Reading::default()
            };
            let mut changes = 0;
            let mut previous = String::new();
            for frame in 0..=hz * 12 {
                let sample = (frame * 1000 / hz) / RATE_INTERVAL.as_millis() as u32;
                let now = start + Duration::from_secs_f64(f64::from(frame) / f64::from(hz));
                reading.sampled_at = Some(start + RATE_INTERVAL * sample);
                let rate = 100_000 + u64::from(sample) * 1000;
                reading.rates = Some((rate, 0));
                reading.scales.0 = calibrated(rate * 2);
                reading.ping_ms = Some(frame);
                motion.advance(reading, now);
                if previous != motion.down.number.text {
                    assert_eq!(motion.down.number.value, reading.rates.map(|r| r.0));
                    previous.clone_from(&motion.down.number.text);
                    changes += 1;
                }
            }
            changes
        };
        let expected = run(60);
        // Half full advances 2.125 ticks per sample, plus the first label.
        assert_eq!(expected, 1 + 60 * 17 / 80);
        for hz in [60, 120, 144, 240] {
            assert_eq!(run(hz), expected);
        }
    }

    #[test]
    fn either_direction_can_set_the_scale_for_both_bars() {
        for (down, up, expected) in [
            (100_000_000, 10_000_000, (25., 2.5)),
            (10_000_000, 100_000_000, (2.5, 25.)),
        ] {
            let mut motion = Motion::default();
            let reading = Reading {
                rates: Some((down, up)),
                scales: (calibrated(down), calibrated(up)),
                bar_scale: SessionPeaks::default().observe(1, (down, up)),
                ..Reading::default()
            };
            motion.advance(reading, Instant::now());
            assert_eq!((motion.down.bar_frame(), motion.up.bar_frame()), expected);
        }
    }

    #[test]
    fn twenty_megabytes_stays_at_five_of_twenty_five_segments_after_a_hundred() {
        let peaks = SessionPeaks::default();
        let mut motion = Motion::default();
        let mut reading = Reading {
            selected: Some(1),
            ..Reading::default()
        };
        let start = Instant::now();
        for step in 0..=360 {
            let rates = match step {
                0 => (100_000_000, 0),
                301 => (20_000_000, 200_000_000),
                _ => (20_000_000, 20_000_000),
            };
            let now = start + RATE_INTERVAL * step;
            reading.sampled_at = Some(now);
            reading.rates = Some(rates);
            reading.bar_scale = peaks.observe(1, rates);
            reading.scales.0.observe(rates.0, 0.2);
            reading.scales.1.observe(rates.1, 0.2);
            motion.advance(reading, now);
            let bars = (motion.down.bar_frame(), motion.up.bar_frame());
            match step {
                0 => assert_eq!(bars, (25., 0.)),
                10..=300 => assert_eq!(bars, (5., 5.)),
                311.. => assert_eq!(bars, (2.5, 2.5)),
                _ => {}
            }
        }
    }

    #[test]
    fn labels_swap_immediately_while_bars_animate_on_the_shared_scale() {
        let start = Instant::now();
        let mut motion = Motion::default();
        let mut reading = Reading {
            rates: Some((100_000, 100_000_000)),
            bar_scale: SessionPeaks::default().observe(1, (100_000, 100_000_000)),
            ..Reading::default()
        };
        reading.scales.0.observe(100_000, 0.);
        reading.scales.1.observe(100_000_000, 0.);
        motion.advance(reading, start);
        assert_eq!(motion.down.number.text, "100K");
        assert_eq!(motion.up.number.text, "100M");
        assert_eq!((motion.down.bar_frame(), motion.up.bar_frame()), (1., 25.));
        reading.rates = Some((100_000_000, 100_000));
        reading.scales.0.observe(100_000_000, 0.2);
        reading.scales.1.observe(100_000, 0.2);
        let change = start + RATE_INTERVAL;
        assert_eq!(motion.advance(reading, change), Cadence::Animate);
        assert_eq!(motion.down.number.text, "100M");
        assert_eq!(motion.up.number.text, "100K");
        for frame in 1..=60 {
            motion.advance(reading, change + Duration::from_millis(frame * 16));
        }
        assert_eq!((motion.down.bar_frame(), motion.up.bar_frame()), (25., 1.));
    }

    #[test]
    fn animation_and_other_updates_never_invent_intermediate_rates() {
        for hz in [60, 120, 144, 240] {
            let start = Instant::now();
            let mut motion = Motion::default();
            let mut reading = Reading {
                selected: Some(1),
                rates: Some((0, 0)),
                activity: (40_000, 6_000),
                ..Reading::default()
            };
            reading.scales.0.observe(50_000, 0.);
            reading.scales.1.observe(10_000, 0.);
            reading.bar_scale = SessionPeaks::default().observe(1, (50_000, 10_000));
            motion.advance(reading, start);
            // The values shown in the official Liquid Crystal example.
            reading.rates = Some((35_100, 4_700));
            let sample = start + RATE_INTERVAL;
            for frame in 0..hz {
                let t = Duration::from_secs_f64(frame as f64 / hz as f64);
                if t >= RATE_INTERVAL {
                    break;
                }
                reading.ping_ms = Some(1 + frame);
                assert_eq!(motion.advance(reading, sample + t), Cadence::Animate);
                assert_eq!(motion.ping.value, Some(1 + u64::from(frame)));
                assert_eq!(motion.down.number.text, "35.1K");
                assert_eq!(motion.up.number.text, "4.7K");
            }
            assert!(motion.down.bar_frame() > 0.);
            reading.rates = Some((0, 0));
            let next = sample + RATE_INTERVAL;
            motion.advance(reading, next);
            // The bar still moves while the text clears immediately.
            assert!(motion.down.bar_frame() > 0.);
            assert_eq!(motion.down.number.value, Some(0));
            assert!(motion.down.number.text.is_empty() && motion.up.number.text.is_empty());
            reading.rates = None;
            motion.advance(reading, next + Duration::from_millis(5));
            assert_eq!(motion.down.number.value, None);
            assert!(motion.down.number.text.is_empty() && motion.up.number.text.is_empty());
        }
    }
}
