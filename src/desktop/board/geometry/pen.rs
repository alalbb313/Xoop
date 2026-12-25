use super::*;
use std::cell::RefCell;

// Fixed-size, geometry-only cache. The seed picks a slot, never identifies
// its contents: undo, transforms and pasted strokes can all reuse a seed.
thread_local! {
    static NIBS: [RefCell<Nib>; 32] = std::array::from_fn(|_| RefCell::default());
}

pub(super) fn release_nibs() {
    NIBS.with(|slots| {
        for slot in slots {
            slot.take();
        }
    });
}

#[derive(Default)]
struct Nib {
    points: Vec<Point>,
    ticks: Vec<u32>,
    width: f32,
    samples: Vec<Sample>,
    // State immediately before the forced final sample. On extension that
    // sample becomes an ordinary (smoothed, possibly skipped) interior one.
    last: Point,
    prev_dir: Point,
    prev_tick: u32,
}

#[derive(Default)]
struct Sample {
    xy: Point,
    pressure: f32,
    forward: f32,
    reverse: f32,
    radius: f32,
    offset: Point,
}

impl Mark {
    pub(in crate::desktop::board) fn update_ticks(&mut self, started: Option<Instant>) {
        if self.ticks.len() > self.points.len() {
            self.ticks = self.ticks.iter().copied().step_by(2).collect();
        }
        let now = started.map_or(0, |t| t.elapsed().as_millis().min(u32::MAX as u128) as u32);
        self.ticks.resize(self.points.len(), now);
    }

    pub(super) fn pen_outline(&self, emit: &mut impl FnMut(bool, Point)) {
        if self.points.len() < 2 {
            return;
        }
        NIBS.with(|slots| {
            let slot = &slots[self.seed as usize % slots.len()];
            let mut nib = slot.take();
            nib.update(self);
            nib.outline(self.style.rounded, emit);
            slot.replace(nib);
        });
    }
}

impl Nib {
    // The pressure depends on the original sample times. Repainting, undo
    // and strip export never read the live clock or re-filter a stable nib.
    fn update(&mut self, mark: &Mark) {
        let n = mark.points.len();
        let extends = self.width == mark.width
            && self.points.len() >= 2
            && mark.points.starts_with(&self.points)
            && mark.ticks.starts_with(&self.ticks)
            && (self.ticks.len() == self.points.len() || mark.ticks.len() == self.ticks.len());
        let start = if extends {
            if n == self.points.len() {
                return;
            }
            self.samples.pop();
            self.points.len() - 1
        } else {
            self.width = mark.width;
            self.last = mark.points[0];
            self.prev_dir = (0., 0.);
            self.prev_tick = 0;
            self.samples.clear();
            self.samples.push(Sample {
                xy: self.last,
                pressure: 0.88,
                forward: 0.88,
                ..Default::default()
            });
            1
        };
        let stable = self.samples.len();
        let size = self.width * std::f32::consts::FRAC_1_SQRT_2;
        for i in start..n {
            let tail = i + 1 == n;
            let xy = if tail {
                mark.points[i]
            } else {
                self.last = mix(self.last, mark.points[i], 0.58);
                self.last
            };
            let prev = self.samples.last().unwrap();
            let delta = sub(xy, prev.xy);
            let d = len(delta);
            if !tail && d < (size * 0.12).max(1.2) {
                continue;
            }
            let now = mark.ticks.get(i).copied().unwrap_or(i as u32 * 16);
            let dt = (now.saturating_sub(self.prev_tick) as f32).max(0.45);
            let dir = mul(delta, 1. / d.max(0.0001));
            let bend = if self.samples.len() < 2 {
                0.
            } else {
                (1. - dir.0 * self.prev_dir.0 - dir.1 * self.prev_dir.1) * 0.5
            };
            let target = (0.08 + 0.92 * (-d / dt / 0.35).exp() + bend * bend * 0.42).min(1.);
            let pressure = 0.45 * prev.pressure + 0.55 * target;
            let forward = prev.forward * 0.78 + pressure * 0.22;
            self.samples.push(Sample {
                xy,
                pressure,
                forward,
                ..Default::default()
            });
            if !tail {
                self.prev_dir = dir;
                self.prev_tick = now;
            }
        }
        if extends {
            self.points
                .extend_from_slice(&mark.points[self.points.len()..]);
            self.ticks
                .extend_from_slice(&mark.ticks[self.ticks.len()..]);
        } else {
            self.points.clone_from(&mark.points);
            self.ticks.clone_from(&mark.ticks);
        }

        // A new tip affects the backward pass. Compute each normal only once
        // for the two sides and both caps, using the same rounding as export.
        let n = self.samples.len();
        let mut next = 0.;
        for i in (0..n).rev() {
            let a = self.samples[i.saturating_sub(1)].xy;
            let b = self.samples[(i + 1).min(n - 1)].xy;
            let s = &mut self.samples[i];
            next = if n == 2 {
                s.pressure
            } else if i + 1 == n {
                s.forward
            } else {
                s.forward * 0.78 + next * 0.22
            };
            // Once the recurrence rejoins the old pressure exactly, all
            // earlier results and their neighboring positions are unchanged.
            if i + 1 < stable && s.reverse == next {
                break;
            }
            s.reverse = next;
            s.radius = size * ((0.5 - 0.72 * (0.5 - next)) * FRAC_PI_2).sin();
            s.offset = mul(normal(unit(sub(b, a))), s.radius);
        }
    }

    fn outline(&self, rounded: bool, emit: &mut impl FnMut(bool, Point)) {
        let cap = |s: &Sample, sign: f32, emit: &mut dyn FnMut(bool, Point)| {
            let t = mul(s.offset, sign);
            let angle = t.1.atan2(t.0);
            let steps = if rounded { 18 } else { 1 };
            for j in 1..=steps {
                emit(
                    false,
                    add(s.xy, radial(angle - PI * j as f32 / steps as f32, s.radius)),
                );
            }
        };
        for (i, s) in self.samples.iter().enumerate() {
            emit(i == 0, add(s.xy, s.offset));
        }
        cap(self.samples.last().unwrap(), 1., emit);
        for s in self.samples.iter().rev().skip(1) {
            emit(false, sub(s.xy, s.offset));
        }
        cap(&self.samples[0], -1., emit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(nib: &mut Nib, mark: &Mark) -> Vec<(bool, Point)> {
        let mut path = Vec::new();
        nib.update(mark);
        nib.outline(mark.style.rounded, &mut |start, p| path.push((start, p)));
        path
    }

    #[test]
    fn closing_drawing_session_releases_all_stroke_storage() {
        let session = crate::desktop::board::DrawingSession;
        NIBS.with(|slots| {
            for slot in slots {
                let mut nib = slot.borrow_mut();
                nib.points.push((1., 2.));
                nib.ticks.push(3);
                nib.samples.push(Sample::default());
            }
        });
        drop(session);
        NIBS.with(|slots| {
            for slot in slots {
                let nib = slot.borrow();
                assert_eq!(nib.points.capacity(), 0);
                assert_eq!(nib.ticks.capacity(), 0);
                assert_eq!(nib.samples.capacity(), 0);
            }
        });
    }

    #[test]
    fn extended_and_replaced_tips_match_clean_pressure_reconstruction() {
        let mut mark = Mark {
            tool: Tool::Pen,
            width: 14.,
            points: vec![(42., 15.)],
            ticks: vec![0],
            color: 0,
            opacity: None,
            seed: 1,
            angle: 0.,
            style: Default::default(),
            type_style: Default::default(),
            highlight: Default::default(),
            label: String::new(),
        };
        let mut live = Nib::default();
        for i in 1..220 {
            let k = i as f32 * 0.1;
            mark.points.push((42. + 0.75 * k * k, 15. + k * k.sin()));
            mark.ticks.push(i * 5 + i % 3);
            mark.style.rounded = i % 2 == 0;
            let clean = outline(&mut Nib::default(), &mark);
            assert_eq!(outline(&mut live, &mark), clean);
            assert_eq!(outline(&mut live, &mark), clean);
        }
        *mark.points.last_mut().unwrap() = (24., 54.);
        assert_eq!(
            outline(&mut live, &mark),
            outline(&mut Nib::default(), &mark)
        );
        mark.width = 3.;
        assert_eq!(
            outline(&mut live, &mark),
            outline(&mut Nib::default(), &mark)
        );
        mark.ticks[110] = 860;
        assert_eq!(
            outline(&mut live, &mark),
            outline(&mut Nib::default(), &mark)
        );
        mark.points.truncate(35);
        mark.ticks.clear();
        assert_eq!(
            outline(&mut live, &mark),
            outline(&mut Nib::default(), &mark)
        );
    }
}
