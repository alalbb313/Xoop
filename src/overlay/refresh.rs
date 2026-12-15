//! One animation deadline for the entire popup. GPUI drives the normal path
//! from the window's native frame source. Only mixed-rate desktops where that
//! source belongs to a different output need a separate deadline.
use super::{Overlay, Rect};
use gpui::{App, Context, Window};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(crate) struct Cadence(Rc<Cell<Duration>>);

impl Cadence {
    // Native key/button events wake the listener immediately. Poll pointer
    // positions twice per frame, keeping the fractional part at e.g. 144 Hz.
    pub fn pointer_interval(&self) -> Duration {
        (self.0.get() / 2).max(Duration::from_millis(1))
    }

    pub(super) fn lead(&self) -> Duration {
        (self.0.get() / 2).min(Duration::from_secs_f64(1. / 120.))
    }
}

// GPUI can lay out a popup twice before the first display tick. The time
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
        let period = cadence.0.get();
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
    #[cfg(not(target_os = "macos"))]
    driver: Option<Driver>,
}

impl Refresh {
    pub fn new(screen: Rect, window: &mut Window, cx: &mut Context<Overlay>) -> Self {
        let mut clock = Self {
            cadence: Cadence(Rc::new(Cell::new(Duration::ZERO))),
            #[cfg(target_os = "windows")]
            _timer: crate::platform::refresh::TimerResolution::acquire(),
            #[cfg(not(target_os = "macos"))]
            driver: None,
        };
        clock.configure(screen, window, cx);
        cx.observe_window_display(window, |overlay, window, cx| {
            overlay.refresh.configure(overlay.visual.screen, window, cx);
            cx.notify();
        })
        .detach();
        clock
    }

    fn configure(&mut self, _screen: Rect, window: &Window, cx: &App) {
        let interval = window.refresh_interval(cx);
        #[cfg(target_os = "linux")]
        let (interval, backend) = crate::platform::refresh::intervals(_screen)
            .map_or((interval, None), |(screen, timer)| {
                (Some(screen), Some(timer))
            });
        #[cfg(target_os = "windows")]
        let backend = crate::platform::refresh::compositor_interval();
        #[cfg(not(target_os = "macos"))]
        {
            self.driver = interval
                .zip(backend)
                .filter(|&(target, source)| needs_driver(target, source))
                .map(|(period, _)| Driver {
                    period,
                    next: None,
                    pending: None,
                });
        }
        // Unknown mode only affects input polling and the first visible frame.
        // Animation remains on the native frame source.
        self.cadence.0.set(
            interval
                .filter(|d| !d.is_zero())
                .unwrap_or(Duration::from_millis(16)),
        );
    }

    pub fn pending(&self) -> bool {
        #[cfg(not(target_os = "macos"))]
        if let Some(driver) = &self.driver {
            return driver.pending.as_ref().is_some_and(|task| !task.is_ready());
        }
        false
    }

    pub fn request(&mut self, moving: bool, _now: Instant, window: &Window, _cx: &App) {
        #[cfg(not(target_os = "macos"))]
        if let Some(driver) = &mut self.driver {
            driver.request(moving, _now, window, _cx);
            return;
        }
        if moving {
            window.request_animation_frame();
        }
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn needs_driver(target: Duration, source: Duration) -> bool {
    // Windows reports whole Hz for some fractional modes and X11's timer
    // rounds to microseconds. These are still the same physical clock.
    (Duration::from_millis(1)..=Duration::from_secs(1)).contains(&target)
        && !source.is_zero()
        && target.abs_diff(source) > target / 50
}

#[cfg(any(not(target_os = "macos"), test))]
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

#[cfg(not(target_os = "macos"))]
struct Driver {
    period: Duration,
    next: Option<Instant>,
    pending: Option<gpui::Task<()>>,
}

#[cfg(not(target_os = "macos"))]
impl Driver {
    fn request(&mut self, moving: bool, now: Instant, window: &Window, cx: &App) {
        use raw_window_handle::HasWindowHandle;

        if !moving {
            self.pending = None;
            self.next = None;
            return;
        }
        // An input notification can arrive before this frame's deadline.
        // Never stack two timers or mistake an early timer for a pending one.
        if self.pending.as_ref().is_some_and(|task| !task.is_ready()) {
            return;
        }
        let deadline = next_frame(self.next, self.period, now);
        self.next = Some(deadline);
        self.pending = Some(window.spawn(cx, async move |cx| {
            cx.background_executor()
                .timer(deadline.saturating_duration_since(Instant::now()))
                .await;
            let _ = cx.update(|window, _| {
                window.refresh();
                // Both backends coalesce invalidations. Use the live handle only
                // inside this update, never across an await or after popup close.
                if let Ok(handle) = HasWindowHandle::window_handle(&*window) {
                    let _ = crate::platform::refresh::invalidate(handle.as_raw());
                }
            });
        }));
    }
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
            let cadence = Cadence(Rc::new(Cell::new(frame)));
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
        let rate = Cadence(Rc::new(Cell::new(Duration::ZERO)));
        let pointer = rate.clone();
        for hz in [59.94, 60., 90., 120., 144., 165., 240., 360.] {
            let frame = interval(hz);
            rate.0.set(frame);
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
}
