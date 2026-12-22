//! Loop's timing curves, evaluated at the display's frame times.
use super::Selection;
use crate::layout::Rect;
use std::{
    f32::consts::{PI, TAU},
    time::Instant,
};

fn lerp(from: f32, to: f32, t: f32) -> f32 {
    if t >= 1. { to } else { from + (to - from) * t }
}

// All of the curves used here have a second control point with y = 1.
fn timing(seconds: f32, duration: f32, x1: f32, y1: f32, x2: f32) -> f32 {
    if seconds >= duration {
        return 1.;
    }
    if seconds <= 0. {
        return 0.;
    }
    let cubic = |t: f32, a: f32, b: f32| {
        let u = 1. - t;
        3. * u * t * (a * u + b * t) + t * t * t
    };
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..15 {
        let t = (lo + hi) * 0.5;
        if cubic(t, x1, x2) < seconds / duration {
            lo = t
        } else {
            hi = t
        }
    }
    cubic((lo + hi) * 0.5, y1, 1.).clamp(0., 1.)
}

fn curve(animation: usize, seconds: f32) -> f32 {
    match animation {
        0 => timing(seconds, 0.325, 0., 0.26, 0.45),
        1 => timing(seconds, 0.3, 0.15, 0.8, 0.46),
        2 => timing(seconds, 0.25, 0.22, 1., 0.47),
        3 => timing(seconds, 0.15, 0.25, 1., 0.48),
        _ => 1.,
    }
}

pub(crate) struct Motion {
    start: Rect,
    target: Rect,
    since: Instant,
}
impl Motion {
    pub(crate) fn new(frame: Rect) -> Self {
        Self {
            start: frame,
            target: frame,
            since: Instant::now(),
        }
    }

    fn sample(&self, animation: usize, now: Instant) -> Rect {
        if self.start == self.target {
            return self.target;
        }
        let p = curve(
            animation,
            now.saturating_duration_since(self.since).as_secs_f32(),
        );
        let a = self.start;
        let b = self.target;
        Rect::new(
            lerp(a.x, b.x, p),
            lerp(a.y, b.y, p),
            lerp(a.w, b.w, p),
            lerp(a.h, b.h, p),
        )
    }

    pub(crate) fn frame(
        &mut self,
        frame: Rect,
        animation: usize,
        changed: Instant,
        now: Instant,
    ) -> (Rect, bool) {
        // Sample before retargeting: a new sector can arrive on every frame.
        if self.target != frame {
            self.start = self.sample(animation, changed);
            self.target = frame;
            self.since = changed;
        }
        let current = self.sample(animation, now);
        if current == frame {
            self.start = frame;
        }
        (current, current != frame)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Appearance {
    pub scale: f32,
    pub opacity: f32,
    pub shadow: f32,
}

impl Appearance {
    pub const SHOWN: Self = Self {
        scale: 1.,
        opacity: 1.,
        shadow: 1.,
    };

    // Approximate SwiftUI's non-bouncing spring. The shadow enters 50 ms
    // after the ring. Neither transition affects pointer hit testing.
    pub fn opening(seconds: f32) -> Self {
        let smooth = |t: f32| {
            if t >= 1. {
                return 1.;
            }
            let x = 8. * t.max(0.);
            1. - (1. + x) * (-x).exp()
        };
        let opacity = smooth(seconds / 0.1);
        Self {
            scale: lerp(1.25, 1., opacity),
            opacity,
            shadow: smooth((seconds - 0.05) / 0.05),
        }
    }
}

struct Transition {
    start: f32,
    target: f32,
    since: Instant,
}
impl Transition {
    fn fixed(value: f32, now: Instant) -> Self {
        Self {
            start: value,
            target: value,
            since: now,
        }
    }

    fn sample(&self, now: Instant, timing: impl FnOnce(f32) -> f32) -> f32 {
        if self.start == self.target {
            return self.target;
        }
        lerp(
            self.start,
            self.target,
            timing(now.saturating_duration_since(self.since).as_secs_f32()),
        )
    }
}

pub(crate) struct RingMotion {
    target: Selection,
    size: Transition,
    rotation: Transition,
}

impl RingMotion {
    pub(super) fn new(target: Selection, now: Instant) -> Self {
        Self {
            target,
            size: Transition::fixed(target.scale(), now),
            rotation: Transition::fixed(
                match target {
                    Selection::Direction(angle) => angle,
                    _ => 0.,
                },
                now,
            ),
        }
    }

    pub(super) fn frame(
        &mut self,
        target: Selection,
        animation: usize,
        changed: Instant,
        now: Instant,
    ) -> (f32, f32, bool) {
        // Instant mode (including Reduce Motion) must also settle a pending
        // center resize, even when the selection itself has not changed.
        if animation >= 4 {
            *self = Self::new(target, now);
            return (target.scale(), self.rotation.target, false);
        }
        let duration = if animation == 3 { 0.15 } else { 0.2 };
        let resize = |s| timing(s, duration, 0., 0., 0.58);
        if target.scale() != self.size.target {
            self.size = Transition {
                start: self.size.sample(changed, resize),
                target: target.scale(),
                since: changed,
            };
        }

        let rotate = |s| timing(s, 0.2, 0.22, 1., 0.36);
        if let Selection::Direction(next) = target
            && self.target != target
        {
            // Use consecutive destinations for the short arc decision. During
            // a fast turn the visible angle can lag by several sectors.
            let delta = (next - self.rotation.target + PI).rem_euclid(TAU) - PI;
            if matches!(self.target, Selection::Direction(_)) && delta.abs() < 179_f32.to_radians()
            {
                self.rotation = Transition {
                    start: self.rotation.sample(changed, rotate),
                    target: self.rotation.target + delta,
                    since: changed,
                };
            } else {
                self.rotation = Transition::fixed(next, now);
            }
        }
        self.target = target;
        let size = self.size.sample(now, resize);
        let angle = self.rotation.sample(now, rotate);
        let turning = matches!(target, Selection::Direction(_)) && angle != self.rotation.target;
        (size, angle, turning || size != self.size.target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Selection::{Direction, Filled, Idle};
    use std::time::Duration;

    #[test]
    fn first_frame_after_idle_already_reflects_pointer_motion() {
        let start = Instant::now();
        let input = start + Duration::from_secs(2);
        let paint = input + Duration::from_millis(12);
        let mut ring = RingMotion::new(Direction(0.), start);
        let (_, angle, moving) = ring.frame(Direction(PI / 4.), 1, input, paint);
        assert!(moving && angle > 0. && angle < PI / 4.);
        let mut panel = Motion::new(Rect::new(0., 0., 400., 400.));
        let (current, moving) = panel.frame(Rect::new(100., 0., 400., 400.), 1, input, paint);
        assert!(moving && current.x > 0. && current.x < 100.);
    }

    #[test]
    fn opening_settles_at_full_size_and_delays_only_the_shadow() {
        let start = Appearance::opening(0.);
        assert_eq!((start.scale, start.opacity, start.shadow), (1.25, 0., 0.));
        let mut previous = start;
        for i in 1..=100 {
            let frame = Appearance::opening(i as f32 / 1000.);
            assert!(frame.scale <= previous.scale && frame.opacity >= previous.opacity);
            assert!(frame.shadow >= previous.shadow && frame.shadow <= frame.opacity);
            assert_eq!(frame.shadow == 0., i <= 50);
            previous = frame;
        }
        assert_eq!(
            (previous.scale, previous.opacity, previous.shadow),
            (1., 1., 1.)
        );
    }

    #[test]
    fn crosses_zero_by_the_short_arc_and_skips_opposites_and_instant_motion() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mut motion = RingMotion::new(Direction(0.), now);
        let target = Direction(7. * PI / 4.);
        assert!(motion.frame(target, 1, now, now).2);
        let (_, angle, moving) = motion.frame(target, 1, at(50), at(50));
        assert!(moving && angle < 0. && angle > -PI / 4.);
        assert!(!motion.frame(target, 1, at(201), at(201)).2);
        let opposite = 3. * PI / 4.;
        assert_eq!(
            motion.frame(Direction(opposite), 1, at(1000), at(1000)),
            (1., opposite, false)
        );
        assert_eq!(
            motion.frame(Direction(0.), 4, at(2000), at(2000)),
            (1., 0., false)
        );
    }

    #[test]
    fn instant_motion_cancels_pending_center_resize() {
        let now = Instant::now();
        let mut ring = RingMotion::new(Direction(0.), now);
        assert!(ring.frame(Filled, 1, now, now).2);
        assert_eq!(ring.frame(Filled, 4, now, now), (0.85, 0., false));
        assert_eq!(ring.frame(Direction(PI), 4, now, now), (1., PI, false));
    }

    #[test]
    fn continuous_rotation_advances_even_when_every_frame_has_a_new_target() {
        for step in [4, 8, 16, 33] {
            for sign in [-1., 1.] {
                let now = Instant::now();
                let at = |ms| now + Duration::from_millis(ms);
                let mut motion = RingMotion::new(Direction(0.), now);
                let mut last = 0.;
                for i in 1..=24 {
                    let t = at(i * step);
                    let target = Direction(sign * TAU * (i % 8) as f32 / 8.);
                    let (_, angle, moving) = motion.frame(target, 1, t, t);
                    assert!(moving);
                    if i > 1 {
                        assert!(sign * (angle - last) > 0.);
                    }
                    last = angle;
                }
                let (_, angle, moving) = motion.frame(Direction(0.), 1, at(1000), at(1000));
                assert!(!moving && (angle - sign * TAU * 3.).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn size_and_rotation_progress_independently() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mut motion = RingMotion::new(Filled, now);
        assert_eq!(motion.frame(Direction(PI), 1, now, now), (0.85, PI, true));
        for i in 1..=10 {
            let (size, _, _) = motion.frame(Direction(i as f32), 1, at(i * 20), at(i * 20));
            assert_eq!(size == 1., i == 10);
        }
        assert!(!motion.frame(Idle, 1, at(201), at(201)).2);
    }

    #[test]
    fn preview_keeps_moving_on_retarget_and_uses_the_last_destination() {
        let frame = |x| Rect::new(x, 0., 400., 400.);
        let mut motion = Motion::new(frame(0.));
        let now = motion.since;
        let at = |ms| now + Duration::from_millis(ms);
        assert_eq!(motion.frame(frame(100.), 1, now, now), (frame(0.), true));
        let (second, moving) = motion.frame(frame(200.), 1, at(16), at(16));
        assert!(moving && second.x > 0. && second.x < 100.);
        assert_eq!(
            motion.frame(frame(200.), 1, at(1000), at(1000)),
            (frame(200.), false)
        );
        assert_eq!(
            motion.frame(frame(0.), 4, at(2000), at(2000)),
            (frame(0.), false)
        );
    }

    #[test]
    fn preview_timing_has_exact_endpoints() {
        for (index, duration) in [0.325, 0.3, 0.25, 0.15].into_iter().enumerate() {
            assert_eq!(curve(index, 0.), 0.);
            let mut last = 0.;
            for step in 1..=64 {
                let p = curve(index, duration * step as f32 / 64.);
                assert!(p >= last && p <= 1.);
                last = p;
            }
            assert_eq!(last, 1.);
        }
        assert_eq!(curve(4, 0.), 1.);
    }
}
