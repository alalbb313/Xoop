//! Image editor pen shapes. ShapeCustom and ArrowPoly solve one
//! tangent per knot. A straight side changes drawing, not the tangent solve.
use super::*;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

fn wrap(angle: f32) -> f32 {
    let turns = angle / TAU;
    TAU * (turns - turns.round())
}

// Cubic controls in the frame of a unit horizontal chord.
fn controls(a: f32, b: f32) -> (Point, Point) {
    fn arm(a: f32, b: f32) -> f32 {
        let t = a - 0.3 * (2. * b - 0.4 * (2. * b).sin()).sin();
        (t.cos() - 0.2 * (3. * t).cos()) / 2.4
    }
    let start = radial(a, arm(a, b));
    let end = radial(b, arm(b, a));
    (start, (1. - end.0, end.1))
}

fn curvature(a: f32, b: f32) -> (f32, f32) {
    fn at(t: f32, d: Point, dd: Point) -> f32 {
        let (s, c) = t.sin_cos();
        let dot = d.0 * c + d.1 * s;
        (dd.1 * c - dd.0 * s).atan2(dot * dot.abs())
    }
    let (u, v) = controls(a, b);
    let end = (1., 0.);
    (
        at(a, mul(u, 3.), mul(sub(v, mul(u, 2.)), 6.)),
        at(
            -b,
            mul(sub(end, v), 3.),
            mul(sub(add(end, u), mul(v, 2.)), 6.),
        ),
    )
}

#[derive(Clone, Copy)]
struct Chord {
    dir: f32,
    length: f32,
}

impl Chord {
    fn relative(self, start: f32, end: f32) -> (f32, f32) {
        (wrap(start - self.dir), wrap(self.dir - end))
    }
}

fn solve(points: &[Point], seam: Option<f32>, out: &mut [(Point, Point)]) {
    let n = points.len() - 1;
    let chords: Vec<_> = points
        .windows(2)
        .map(|p| {
            let d = sub(p[1], p[0]);
            Chord {
                dir: d.1.atan2(d.0),
                length: len(d),
            }
        })
        .collect();
    let mut tangent = vec![0.; n + 1];
    tangent[0] = seam.unwrap_or(chords[0].dir);
    tangent[n] = seam.unwrap_or(chords[n - 1].dir);
    for i in 1..n {
        let (a, b) = (chords[i - 1], chords[i]);
        let sum = a.length + b.length;
        let t = if sum > 1e-9 { a.length / sum } else { 0. };
        tangent[i] = wrap(a.dir + wrap(b.dir - a.dir) * t);
    }
    let mut steps = vec![0.; n];
    const EPS: f32 = 1e-3;
    for pass in 1..=10 {
        if seam.is_none() {
            let (a, b) = chords[0].relative(tangent[0], tangent[1]);
            tangent[0] += 0.5 * (2. * b).sin() - a;
            let (a, b) = chords[n - 1].relative(tangent[n - 1], tangent[n]);
            tangent[n] -= 0.5 * (2. * a).sin() - b;
        }
        // Compute all changes against the same tangent vector. Updating a
        // neighbor in-place would make the result depend on traversal order.
        let (mut a, mut b) = chords[0].relative(tangent[0], tangent[1]);
        let mut end = curvature(a, b).1;
        for i in 1..n {
            let (c, d) = chords[i].relative(tangent[i], tangent[i + 1]);
            let (start, next) = curvature(c, d);
            let left = chords[i - 1].length.sqrt();
            let right = chords[i].length.sqrt();
            let mismatch = |u: f32, v: f32| {
                (u.sin() * right).atan2(u.cos() * left) - (v.sin() * left).atan2(v.cos() * right)
            };
            let gap = mismatch(end, start);
            let shifted = mismatch(curvature(a, b + EPS).1, curvature(c - EPS, d).0);
            let derivative = (shifted - gap) / EPS;
            steps[i] = if derivative.abs() > 1e-9 {
                (gap / derivative).clamp(-0.35, 0.35)
            } else {
                0.
            };
            (a, b, end) = (c, d, next);
        }
        let damping = (0.25 * pass as f32).tanh();
        for i in 1..n {
            if steps[i].is_finite() {
                tangent[i] += damping * steps[i];
            }
        }
    }
    for (i, dst) in out.iter_mut().enumerate() {
        let (a, b) = chords[i].relative(tangent[i], tangent[i + 1]);
        *dst = controls(a, b);
    }
}

fn seam_direction(first: Point, last: Point, next: Point) -> f32 {
    let mut tri = [((0., 0.), (0., 0.)); 2];
    solve(&[last, first, next], None, &mut tri);
    let out = sub(next, first);
    let incoming = sub(first, last);
    let start = tri[1].0;
    let mut dir = add(mul(out, start.0), mul(normal(out), start.1));
    if len(dir) <= 1e-6 {
        dir = out;
    }
    let backwards = |p: Point| dir.0 * p.0 + dir.1 * p.1 < 0.;
    if backwards(out) && backwards(incoming) {
        dir = mul(dir, -1.);
    }
    dir.1.atan2(dir.0)
}

// Flatten adaptively in source pixels. The preview, rasterizer, fill hit
// test and selection bounds all consume this exact same path.
fn flatten(a: Point, u: Point, v: Point, b: Point, depth: u8, path: &mut Vec<Point>) {
    let d = sub(b, a);
    let distance = |p: Point| (d.0 * (p.1 - a.1) - d.1 * (p.0 - a.0)).abs();
    if depth == 0 || distance(u).max(distance(v)) <= 0.125 * len(d) {
        path.push(b);
        return;
    }
    let left = mix(a, u, 0.5);
    let right = mix(v, b, 0.5);
    let middle = mix(u, v, 0.5);
    let l = mix(left, middle, 0.5);
    let r = mix(middle, right, 0.5);
    let mid = mix(l, r, 0.5);
    flatten(a, left, l, mid, depth - 1, path);
    flatten(mid, r, right, b, depth - 1, path);
}

fn interpolate(points: &[Point], ticks: &[u32]) -> Vec<Point> {
    let n = points.len();
    if n < 3 {
        return points.to_vec();
    }
    let closed = ticks.len() >= n;
    let count = if closed { n } else { n - 1 };
    let flags = |i: usize| ticks.get(i).copied().unwrap_or_default();
    if (0..count).all(|i| flags(i) & 1 != 0) {
        let mut path = points.to_vec();
        if closed {
            path.push(points[0]);
        }
        return path;
    }
    // At a break the two incident curves have independent tangents. For
    // a broken ring, start solving at a break so the original first knot
    // remains smooth. Restore the original order before emitting vertices.
    let cut = (0..n).find(|&i| flags(i) & 2 != 0);
    let start = if closed { cut.unwrap_or(0) } else { 0 };
    let mut net = vec![((0., 0.), (0., 0.)); count];
    let run: Vec<_> = (0..=count).map(|i| points[(start + i) % n]).collect();
    if closed && cut.is_none() {
        let seam = seam_direction(points[0], points[n - 1], points[1]);
        solve(&run, Some(seam), &mut net);
    } else {
        let mut begin = 0;
        for i in 1..=count {
            if i == count || flags((start + i) % n) & 2 != 0 {
                solve(&run[begin..=i], None, &mut net[begin..i]);
                begin = i;
            }
        }
    }
    let mut path = vec![points[0]];
    for i in 0..count {
        let (a, b) = (points[i], points[(i + 1) % n]);
        let d = sub(b, a);
        let (u, v) = net[(i + count - start) % count];
        if flags(i) & 1 != 0
            || len(d) < 1.5
            || ![u.0, u.1, v.0, v.1].into_iter().all(f32::is_finite)
        {
            path.push(b);
            continue;
        }
        // Keep lateral curvature while clipping overshoots along the chord.
        let world = |p: Point| add(a, add(mul(d, p.0.clamp(0., 1.)), mul(normal(d), p.1)));
        flatten(a, world(u), world(v), b, 10, &mut path);
    }
    path
}

struct Sample {
    points: Vec<Point>,
    ticks: Vec<u32>,
    path: Rc<[Point]>,
}

thread_local! {
    static PATHS: RefCell<VecDeque<Sample>> = const { RefCell::new(VecDeque::new()) };
}

pub(super) fn release_paths() {
    drop(PATHS.take());
}

impl Mark {
    pub(in crate::desktop::board) fn custom(&self) -> bool {
        self.tool == Tool::Box && self.style.geometry.form == Some(Control::Custom)
    }

    pub(in crate::desktop::board) fn toggle_custom_corner(&mut self, i: usize) {
        let n = self.points.len();
        if n < 3 || i >= n {
            return;
        }
        let closed = self.ticks.len() >= n;
        let count = if closed { n } else { n - 1 };
        self.ticks.resize(count, 0);
        let sides = [(i + n - 1) % n, i];
        let straight = sides.iter().any(|&k| k < count && self.ticks[k] & 1 == 0);
        for k in sides {
            if k < count {
                self.ticks[k] = (self.ticks[k] & !1) | u32::from(straight);
            }
        }
    }

    pub(super) fn samples(&self) -> Rc<[Point]> {
        PATHS.with_borrow_mut(|cache| {
            if let Some(i) = cache
                .iter()
                .position(|v| v.points == self.points && v.ticks == self.ticks)
                && let Some(entry) = cache.remove(i)
            {
                let path = entry.path.clone();
                cache.push_front(entry);
                return path;
            }
            let path: Rc<[Point]> = interpolate(&self.points, &self.ticks).into();
            if path.len() <= 65536 {
                cache.truncate(15);
                cache.push_front(Sample {
                    points: self.points.clone(),
                    ticks: self.ticks.clone(),
                    path: path.clone(),
                });
            }
            path
        })
    }

    pub(in crate::desktop::board) fn custom_path(&self, mut emit: impl FnMut(bool, Point)) {
        for (i, &point) in self.samples().iter().enumerate() {
            emit(i == 0, point);
        }
    }

    pub(in crate::desktop::board) fn custom_contains(&self, at: Point) -> bool {
        if self.points.len() < 3 {
            return false;
        }
        let (x, y) = editing::rotate(at, self.center(), -self.angle);
        let path = self.samples();
        let mut a = *path.last().unwrap();
        let mut winding = 0;
        for &b in path.iter() {
            let cross = (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
            if a.1 <= y && b.1 > y && cross > 0. {
                winding += 1;
            } else if a.1 > y && b.1 <= y && cross < 0. {
                winding -= 1;
            }
            a = b;
        }
        winding != 0
    }
}
