//! Drive the document independently of the compositor, capture and stitching.
//! Only observed viewport travel feeds the wheel speed controller. The size of
//! the stitched result does not change when moving over an existing section.
#[cfg(windows)]
use super::drive::Driver;
#[cfg(unix)]
use super::unix::Driver;
use super::{CHANGED, Target};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

// Keep individual UIA increments small even on 144 Hz displays. The
// scheduler is independent of CPUI repaint and of the stitching worker.
const TICK: Duration = Duration::from_millis(6);
const VIEWPORTS_PER_SEC: f64 = 2.;
const MAX_BLIND: Duration = Duration::from_millis(120);
const MAX_RATE: f64 = 4800.;
const MAX_WHEEL_STEP: f64 = 64.;
const NOTCH_RATE: f64 = 1800.;

pub(super) struct Motion {
    pub pixels: i32,
    pub wheel: i16,
}

// Most controls accept fractional wheel deltas. An older control that
// divides each message by WHEEL_DELTA can discard every one of them.
// Only try whole notches if the page has never moved during the trial.
enum Wheel {
    Testing(f64),
    Fine,
    Notches,
}

struct Pace {
    speed: f64,
    tick: Instant,
    frame: Instant,
    blocked: bool,
    pixels: f64,
    units: f64,
    carry: f64,
    wheel: Wheel,
    interval: f64,
    elapsed: f64,
    sample: Instant,
    quick: u8,
    moved: u32,
    misses: u32,
}

impl Pace {
    fn new(height: i32, now: Instant) -> Self {
        let speed = (height as f64 * VIEWPORTS_PER_SEC).max(60.);
        let interval = TICK.as_secs_f64();
        Self {
            speed,
            tick: now,
            frame: now,
            blocked: false,
            pixels: 0.,
            // Begin conservatively on an unknown control and use measured
            // displacement to unlock higher throughput.
            units: (speed / 0.65).min(MAX_RATE / 2.) * interval,
            carry: 0.,
            wheel: Wheel::Testing(0.),
            interval,
            elapsed: 0.,
            sample: now,
            quick: 2,
            moved: 0,
            misses: 0,
        }
    }

    fn observe(&mut self, now: Instant, displacement: Option<u32>) {
        if self.blocked || now.saturating_duration_since(self.frame) > MAX_BLIND {
            // Resuming must not spend any time that elapsed while stopped.
            self.tick = now;
            self.elapsed = 0.;
            self.pixels = 0.;
            self.carry = 0.;
            self.sample = now;
            self.moved = 0;
        }
        self.frame = now;
        self.blocked = displacement.is_none();
        if let Some(px) = displacement {
            self.moved = self.moved.saturating_add(px);
            if px > 0 && matches!(self.wheel, Wheel::Testing(_)) {
                self.wheel = Wheel::Fine;
            }
        } else {
            self.misses = self.misses.saturating_add(1);
        }
    }

    fn calibrate(&mut self) {
        // Match distance and elapsed time from the same two frame samples.
        // Measuring at timer wakeups would overestimate a slow renderer's
        // travel time and repeatedly speed up on a stale frame.
        let window = Duration::from_millis(if self.quick > 0 { 48 } else { 240 });
        let dt = self.frame.saturating_duration_since(self.sample);
        if dt < window {
            return;
        }
        self.sample = self.frame;
        self.quick = self.quick.saturating_sub(1);
        let moved = std::mem::take(&mut self.moved);
        let misses = std::mem::take(&mut self.misses);
        let min = TICK.as_secs_f64();
        if misses >= 2 {
            self.units *= 0.8;
            self.interval /= 0.8;
        } else if misses == 0 && moved > 8 {
            let ratio = (self.speed * dt.as_secs_f64() / moved as f64).clamp(1. / 1.5, 1.5);
            // Do not chase small frame-to-frame variations.
            if (0.94..=1.06).contains(&ratio) {
                return;
            }
            let want = self.units * ratio;
            self.units = want.clamp(1., MAX_WHEEL_STEP);
            self.interval *= self.units / want;
        }
        self.interval = self.interval.clamp(min, 0.080);
        self.units = self
            .units
            .clamp(1., MAX_WHEEL_STEP.min(self.interval * MAX_RATE));
    }

    fn wheel_step(&mut self, dt: f64) -> i16 {
        if let Wheel::Testing(elapsed) = &mut self.wheel {
            *elapsed += dt;
            if *elapsed >= 0.45 {
                self.wheel = Wheel::Notches;
                self.carry = 0.;
                return -120;
            }
        }
        // Integrate elapsed time just as the pixel path does. A 12 ms wake
        // used to emit the same delta as a 6 ms wake, halving throughput.
        let notches = matches!(self.wheel, Wheel::Notches);
        let rate = self.units / self.interval;
        self.carry += dt * if notches { rate.min(NOTCH_RATE) } else { rate };
        self.elapsed += dt;
        if self.elapsed < self.interval {
            return 0;
        }
        self.elapsed %= self.interval;
        let send = if notches {
            if self.carry < 120. {
                return 0;
            }
            120
        } else {
            // Drop excess after a stall. Never queue a catch-up burst.
            self.carry = self.carry.min(MAX_WHEEL_STEP);
            self.carry.floor() as i16
        };
        self.carry -= f64::from(send);
        -send
    }

    fn next(&mut self, now: Instant) -> Option<Motion> {
        let dt = now.saturating_duration_since(self.tick).as_secs_f64();
        self.tick = now;
        let age = now.saturating_duration_since(self.frame);
        if self.blocked || age >= MAX_BLIND || dt == 0. {
            return None;
        }
        self.calibrate();
        // Brake progressively if the renderer or matcher falls behind.
        // At the target speed less than a quarter viewport can pass unseen.
        let weight = ((MAX_BLIND - age).as_secs_f64() / 0.060).min(1.);
        let dt = dt.min(0.024) * weight;
        self.pixels += self.speed * dt;
        let pixels = self.pixels.floor() as i32;
        self.pixels -= f64::from(pixels);
        let wheel = self.wheel_step(dt);
        Some(Motion { pixels, wheel })
    }
}

pub(super) struct Pulse {
    #[cfg(windows)]
    _watch: crate::platform::ScrollWatch,
    cancel: Arc<AtomicBool>,
    feedback: mpsc::Sender<(Instant, Option<u32>)>,
    worker: thread::JoinHandle<anyhow::Result<()>>,
}

impl Drop for Pulse {
    fn drop(&mut self) {
        // Disconnecting wakes the sleeping worker. Never block the CPUI thread
        // on an unresponsive automation provider.
        self.cancel.store(true, Ordering::Release);
    }
}

impl Pulse {
    pub fn start(target: Target, region: [i32; 4]) -> Option<Self> {
        let (feedback, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        let watch = crate::platform::ScrollWatch::new(region, &cancel);
        let stop = cancel.clone();
        let start = Instant::now();
        let worker = thread::Builder::new()
            .name("Xoop page scroll".into())
            .spawn(move || {
                anyhow::ensure!(Target::at(region) == Some(target), CHANGED);
                let mut driver = Driver::new(target, region);
                #[cfg(windows)]
                let _timer = crate::platform::refresh::TimerResolution::acquire();
                let mut pace = Pace::new(region[3], Instant::now());
                pace.frame = start;
                let mut due = pace.tick + TICK;
                while !stop.load(Ordering::Acquire) {
                    match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                        Ok((time, distance)) => pace.observe(time, distance),
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let now = Instant::now();
                            // Anchor to the previous deadline, so repeated
                            // submillisecond oversleeps do not accumulate.
                            due += TICK;
                            if due < now + TICK / 2 {
                                due = now + TICK;
                            }
                            if let Some(step) = pace.next(now) {
                                driver.advance(target, region, step, &stop)?;
                            }
                        }
                    }
                }
                Ok(())
            })
            .ok()?;
        Some(Self {
            #[cfg(windows)]
            _watch: watch,
            cancel,
            feedback,
            worker,
        })
    }

    pub fn observe(&self, now: Instant, displacement: Option<u32>) {
        let _ = self.feedback.send((now, displacement));
    }

    pub fn taken_over(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub fn stopped(&self) -> bool {
        self.worker.is_finished()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_steps_cover_two_viewports_per_second_at_different_wake_rates() {
        let start = Instant::now();
        for height in [60, 267, 720, 1440] {
            for ms_per_tick in [6, 8, 16, 20] {
                let mut p = Pace::new(height, start);
                let mut total = 0;
                let mut last = 0;
                for ms in (ms_per_tick..=1000).step_by(ms_per_tick as usize) {
                    let now = start + Duration::from_millis(ms);
                    let step = p.next(now).unwrap();
                    assert!(step.pixels <= (2 * height * ms_per_tick as i32 + 999) / 1000 + 1);
                    assert!((-64..=0).contains(&step.wheel));
                    total += step.pixels;
                    if ms - last >= 42 {
                        p.observe(now, Some((2 * height as u64 * (ms - last) / 1000) as u32));
                        last = ms;
                    }
                    assert!(
                        (total as f64 - 2. * height as f64 * ms as f64 / 1000.).abs() <= 1.00001
                    );
                }
            }
        }
    }

    #[test]
    fn wheel_budget_tracks_time_under_timer_jitter_without_catch_up_bursts() {
        let start = Instant::now();
        for intervals in [[6, 6, 6, 6], [12, 12, 12, 12], [7, 11, 6, 16]] {
            let mut p = Pace::new(650, start);
            let mut time = 0;
            let mut total = 0;
            // Keep a fixed calibration so only timer jitter varies.
            p.wheel = Wheel::Fine;
            for step in (0..intervals.len()).cycle() {
                time += intervals[step];
                let now = start + Duration::from_millis(time);
                p.observe(now, Some(0));
                let delta = p.next(now).unwrap().wheel;
                assert!((-64..0).contains(&delta));
                total -= i32::from(delta);
                if time >= 1000 {
                    break;
                }
            }
            assert!((total - time as i32 * 2).abs() <= 1);
            let late = start + Duration::from_millis(time + 100);
            let limited = p.next(late).unwrap().wheel;
            assert!(limited.abs() <= 17);
            assert!(p.next(late + Duration::from_millis(25)).is_none());
        }
    }

    #[test]
    fn blocked_or_stale_capture_freezes_motion_and_never_catches_up() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut p = Pace::new(1000, start);
        assert_eq!(p.next(at(8)).unwrap().pixels, 16);
        p.observe(at(9), None);
        assert!(p.next(at(16)).is_none());
        assert!(p.next(at(720)).is_none());
        p.observe(at(721), Some(3));
        assert_eq!(p.next(at(729)).unwrap().pixels, 16);
        assert!(p.next(at(1000)).is_none());
        p.observe(at(1250), Some(0));
        assert_eq!(p.next(at(1258)).unwrap().pixels, 16);
        let delayed = p.next(at(1350)).unwrap();
        assert!((1..=24).contains(&delayed.pixels));
        assert!(p.next(at(1370)).is_none());
    }

    #[test]
    fn full_notches_are_reserved_for_controls_that_ignore_small_deltas() {
        let start = Instant::now();
        for responds in [false, true] {
            let mut p = Pace::new(900, start);
            let mut notches = 0;
            let mut units = 0;
            for step in 1..=166 {
                let t = start + TICK * step;
                p.observe(t, Some(if responds && step == 10 { 72 } else { 0 }));
                let delta = p.next(t).unwrap().wheel;
                units -= i32::from(delta);
                if delta == -120 {
                    assert!(step >= 75);
                    notches += 1;
                }
            }
            if responds {
                assert_eq!(notches, 0);
                assert!(units <= MAX_RATE as i32);
            } else {
                assert!((1..=9).contains(&notches));
            }
        }
    }

    #[test]
    fn wheel_uses_measured_speed_and_slows_after_missing_overlaps() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut p = Pace::new(300, start);
        let initial = p.units;
        p.observe(at(48), Some(160));
        p.next(at(48));
        assert!((p.units - initial / 1.5).abs() < 1e-6);
        p.observe(at(68), None);
        p.observe(at(78), None);
        p.observe(at(92), Some(9));
        p.observe(at(140), Some(18));
        p.next(at(140));
        assert!((p.units - initial / 1.5 * 0.8).abs() < 1e-6);
        assert!(p.interval > TICK.as_secs_f64());
        for i in 1..=10 {
            let time = at(96 + i * 320);
            p.observe(time, Some(10));
            p.next(time + TICK);
            assert!(p.units / p.interval <= MAX_RATE + 1e-6);
        }
    }
}
