//! Timing curves from Loop's AnimationConfiguration, evaluated on GPUI frames.
use crate::layout::Rect;
use std::time::Instant;

pub(crate) struct Motion {
    start: Rect,
    current: Rect,
    target: Rect,
    since: Instant,
}
impl Motion {
    pub(crate) fn new(frame: Rect) -> Self {
        Self {
            start: frame,
            current: frame,
            target: frame,
            since: Instant::now(),
        }
    }
    pub(crate) fn tick(&mut self, frame: Rect, animation: usize) -> (Rect, bool) {
        if self.target != frame {
            self.start = self.current;
            self.target = frame;
            self.since = Instant::now();
        }
        let progress = curve(animation, self.since.elapsed().as_secs_f32());
        if progress >= 1. || self.current == frame {
            self.current = frame;
            return (frame, false);
        }
        let mix = |a: f32, b: f32| a + (b - a) * progress;
        self.current = Rect::new(
            mix(self.start.x, frame.x),
            mix(self.start.y, frame.y),
            mix(self.start.w, frame.w),
            mix(self.start.h, frame.h),
        );
        (self.current, true)
    }
}

fn curve(animation: usize, seconds: f32) -> f32 {
    let (x1, y1, x2, duration) = match animation {
        0 => (0., 0.26, 0.45, 0.325),
        1 => (0.15, 0.8, 0.46, 0.3),
        2 => (0.22, 1., 0.47, 0.25),
        3 => (0.25, 1., 0.48, 0.15),
        _ => return 1.,
    };
    if seconds <= 0. {
        return 0.;
    }
    if seconds >= duration {
        return 1.;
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

#[cfg(test)]
mod tests {
    use super::*;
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
