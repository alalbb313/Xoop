//! CPUI uses a per-window display link on macOS and the DWM clock on
//! Windows. For an output running at a different rate, submit a single
//! deadline to CPUI, keeping the ring, highlight and preview in phase.
use super::Rect;
use std::time::{Duration, Instant};

pub(super) struct Cadence(Duration);

impl Cadence {
    // Native key/button events wake the listener immediately. Poll pointer
    // positions twice per frame, keeping the fractional part at e.g. 144 Hz.
    pub fn pointer_interval(&self) -> Duration {
        (self.0 / 2).max(Duration::from_millis(1))
    }

    pub(super) fn lead(&self) -> Duration {
        (self.0 / 2).min(Duration::from_secs_f64(1. / 120.))
    }
}

// CPUI can lay out a popup twice before the first display tick. The time
// spent bringing up the surface shouldn't consume most of a 100 ms entrance.
// Rebase only the first tick. Once running, never slow down to replay frames.
pub(super) struct Entrance {
    pub start: Instant,
    waiting: bool,
}

impl Entrance {
    pub fn new(start: Instant) -> Self {
        Self {
            start,
            waiting: true,
        }
    }

    pub fn begin_frame(&mut self, now: Instant, cadence: &Cadence) {
        let period = cadence.0;
        let elapsed = now.duration_since(self.start);
        if self.waiting && elapsed >= period / 2 {
            self.waiting = false;
            if elapsed > period + period / 2 {
                self.start = now - period;
            }
        }
    }
}

pub(super) struct Refresh {
    pub cadence: Cadence,
    #[cfg(target_os = "windows")]
    _timer: Option<crate::platform::refresh::TimerResolution>,
    // Unknown rates must leave the native frame source unconstrained.
    drive: Drive,
    clock: Option<FrameClock>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Drive {
    Unknown,
    Native,
    Timer,
}

// A CPUI wake also draws the overlay, even if the wake only polled the
// pointer. Keep the last animation sample until the display is due again.
// A real change of direction is allowed through immediately.
struct FrameClock {
    sample: Instant,
    deadline: Instant,
}

impl FrameClock {
    fn advance(
        &mut self,
        now: Instant,
        changed: Instant,
        period: Duration,
        timed: bool,
    ) -> Instant {
        // A display link can arrive a little before its nominal time. CPUI
        // timers also count from the start of layout, before our sample.
        let tolerance = if timed { period / 20 } else { period / 5 };
        if now + tolerance >= self.deadline {
            self.deadline = next_frame(Some(self.deadline), period, now);
        } else if changed <= self.sample {
            return self.sample;
        }
        self.sample = now;
        now
    }
}

impl Refresh {
    pub fn new(screen: Rect) -> Self {
        #[cfg(target_os = "macos")]
        let (period, timed) = {
            let period = crate::platform::overlay_interval(screen);
            // CPUI 0.4's preferred CADisplayLink range tops out at 120 Hz.
            // Use target-rate deadlines on faster external monitors.
            let ceiling = Duration::from_secs_f64(1. / 120.);
            (
                period,
                period.is_some_and(|p| p < ceiling && needs_driver(p, ceiling)),
            )
        };
        #[cfg(target_os = "linux")]
        let (period, timed) = {
            let period = crate::platform::refresh::interval(screen);
            // X11 has no per-window display link. Ask for the precise RandR
            // period instead of rounding it through the desktop timer.
            (period, period.is_some())
        };
        #[cfg(target_os = "windows")]
        let (period, timed) = {
            use crate::platform::refresh;
            let target = refresh::display_interval(screen);
            let source = refresh::compositor_interval();
            let mixed = target.zip(source).is_some_and(|(t, s)| needs_driver(t, s));
            let period = if mixed { target } else { source.or(target) };
            (
                period,
                mixed || period.is_some_and(|p| p < Duration::from_millis(4)),
            )
        };
        Self {
            cadence: Cadence(period.unwrap_or(Duration::from_secs_f64(1. / 60.))),
            #[cfg(target_os = "windows")]
            _timer: crate::platform::refresh::TimerResolution::acquire(),
            drive: match (period, timed) {
                (None, _) => Drive::Unknown,
                (_, true) => Drive::Timer,
                (_, false) => Drive::Native,
            },
            clock: None,
        }
    }

    pub fn frame_time(&mut self, now: Instant, changed: Instant) -> Instant {
        if let Some(clock) = &mut self.clock {
            clock.advance(now, changed, self.cadence.0, self.drive == Drive::Timer)
        } else {
            now
        }
    }

    pub fn request(&mut self, moving: bool, now: Instant, ui: &mut cpui::Ui<'_>) {
        if !moving {
            self.clock = None;
            return;
        }
        if self.drive == Drive::Unknown {
            ui.request_repaint();
            return;
        }
        let clock = self.clock.get_or_insert_with(|| FrameClock {
            sample: now,
            deadline: next_frame(None, self.cadence.0, now),
        });
        if self.drive == Drive::Timer {
            ui.request_repaint_after(clock.deadline.saturating_duration_since(now));
        } else {
            ui.request_repaint();
        }
    }
}

#[cfg(any(not(target_os = "linux"), test))]
fn needs_driver(target: Duration, source: Duration) -> bool {
    // Windows reports whole Hz for some fractional modes; treat
    // small rounding differences as the same display clock.
    (Duration::from_millis(1)..=Duration::from_secs(1)).contains(&target)
        && !source.is_zero()
        && target.abs_diff(source) > target / 50
}

fn next_frame(previous: Option<Instant>, period: Duration, now: Instant) -> Instant {
    let Some(previous) = previous else {
        return now + period;
    };
    // The timer already fired, even if the OS delivered it a little early.
    let now = now.max(previous);
    // Keep phase across late callbacks, but never replay missed frames.
    let remainder = now.duration_since(previous).as_nanos() % period.as_nanos();
    now + period - Duration::from_nanos(remainder as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn interval(hz: f64) -> Duration {
        Duration::from_secs_f64(1. / hz)
    }

    #[test]
    fn slow_surface_creation_does_not_skip_the_entrance_or_stretch_later_frames() {
        for hz in [60., 120., 144., 240.] {
            let frame = interval(hz);
            let cadence = Cadence(frame);
            let first = Instant::now();
            let mut opening = Entrance::new(first);
            opening.begin_frame(first + frame / 10, &cadence);
            assert_eq!(opening.start, first);
            opening.begin_frame(first + frame * 4, &cadence);
            assert_eq!(opening.start, first + frame * 3);
            opening.begin_frame(first + frame * 12, &cadence);
            assert_eq!(opening.start, first + frame * 3);
            let mut smooth = Entrance::new(first);
            smooth.begin_frame(first + frame, &cadence);
            assert_eq!(smooth.start, first);
        }
    }

    #[test]
    fn input_follows_the_live_screen_including_fractional_and_high_rates() {
        for hz in [59.94, 60., 90., 120., 144., 165., 240., 360.] {
            let frame = interval(hz);
            let pointer = Cadence(frame);
            assert!((pointer.pointer_interval() * 2).abs_diff(frame) <= Duration::from_nanos(1));
            assert!(!needs_driver(frame, frame));
        }
        assert!(!needs_driver(interval(59.94), interval(60.)));
        assert!(needs_driver(interval(144.), interval(60.)));
        assert!(needs_driver(interval(60.), interval(240.)));
        assert!(!needs_driver(Duration::ZERO, interval(60.)));
    }

    #[test]
    fn mixed_refresh_does_not_drift_repeat_or_catch_up_after_a_stall() {
        let start = Instant::now();
        for hz in [59.94, 120., 144., 165., 240.] {
            let dt = interval(hz);
            let mut deadline = next_frame(None, dt, start);
            assert_eq!(
                next_frame(Some(deadline), dt, deadline - dt / 50),
                deadline + dt
            );
            for n in 2..=400 {
                deadline = next_frame(Some(deadline), dt, deadline + dt / 3);
                assert_eq!(deadline, start + dt * n);
            }
            assert_eq!(
                next_frame(Some(deadline), dt, deadline + dt * 6 + dt / 2),
                deadline + dt * 7
            );
        }
    }

    #[test]
    fn pointer_polls_do_not_resample_motion_or_delay_a_new_selection() {
        let start = Instant::now();
        for hz in [59.94, 60., 120., 144., 165., 240.] {
            let dt = interval(hz);
            for timed in [true, false] {
                let mut clock = FrameClock {
                    sample: start,
                    deadline: start + dt,
                };
                for n in 1..=20 {
                    let tick = start + dt * n;
                    let poll = tick - dt / 2;
                    let previous = if n == 1 { start } else { tick - dt - dt / 50 };
                    assert_eq!(clock.advance(poll, start, dt, timed), previous);
                    assert_eq!(clock.deadline, tick);
                    // A real key or sector edge must be visible right away.
                    assert_eq!(clock.advance(poll, poll, dt, timed), poll);
                    assert_eq!(clock.deadline, tick);
                    let early = tick - dt / 50;
                    assert_eq!(clock.advance(early, poll, dt, timed), early);
                    assert_eq!(clock.advance(tick, poll, dt, timed), early);
                    assert_eq!(clock.deadline, tick + dt);
                }
            }
        }
    }
}
