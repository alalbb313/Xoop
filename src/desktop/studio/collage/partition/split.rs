use super::*;
#[derive(Clone, Copy, PartialEq, Debug)]
pub(in super::super) struct Line(pub Point, pub Point);

pub(super) fn centroid(poly: &[Point]) -> Point {
    let (x, y) = poly.iter().fold((0., 0.), |(x, y), p| (x + p.0, y + p.1));
    (x / poly.len() as f32, y / poly.len() as f32)
}
fn area(poly: &[Point]) -> f32 {
    0.5 * poly
        .iter()
        .zip(poly.iter().cycle().skip(1))
        .map(|(p, q)| p.0 * q.1 - p.1 * q.0)
        .sum::<f32>()
        .abs()
}
impl Line {
    pub fn map(self, f: impl Fn(Point) -> Point) -> Self {
        Self(f(self.0), f(self.1))
    }
    pub fn scaled(self, (w, h): Point) -> Self {
        self.map(|(x, y)| (x * w, y * h))
    }
    pub fn snap(self) -> Self {
        let Self((x, y), (r, b)) = self;
        let (dx, dy) = (r - x, b - y);
        let unit = std::f32::consts::FRAC_PI_4;
        let (s, c) = ((dy.atan2(dx) / unit).round() * unit).sin_cos();
        let d = dx.hypot(dy);
        Self(self.0, (x + c * d, y + s * d))
    }
    pub fn distance(self, (x, y): Point) -> f32 {
        let Self((ax, ay), (bx, by)) = self;
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy).max(0.0001)).clamp(0., 1.);
        (x - ax - t * dx).hypot(y - ay - t * dy)
    }
    /// A finite stroke must start and finish outside the same container.
    /// Return its two boundary intersections in fractional coordinates.
    pub fn crossing(self, (w, h): Point) -> Option<Self> {
        let Self((x, y), (r, b)) = self;
        let (dx, dy) = (r - x, b - y);
        if dx.hypot(dy) < 1. {
            return None;
        }
        let (mut lo, mut hi) = (f32::NEG_INFINITY, f32::INFINITY);
        for (v, d, len) in [(x, dx, w), (y, dy, h)] {
            if d.abs() < 0.0001 {
                if v <= 0. || v >= len {
                    return None;
                }
            } else {
                let (t, u) = (-v / d, (len - v) / d);
                lo = lo.max(t.min(u));
                hi = hi.min(t.max(u));
            }
        }
        if lo <= 0.001 || hi >= 0.999 || lo >= hi {
            return None;
        }
        let at = |t: f32| {
            (
                ((x + t * dx) / w).clamp(0., 1.),
                ((y + t * dy) / h).clamp(0., 1.),
            )
        };
        Some(Self(at(lo), at(hi)))
    }
    pub fn slide(self, end: Option<usize>, start: Point, at: Point, size: Point) -> Self {
        let (w, h) = size;
        let edge = |(x, y): Point, i: usize| {
            if end.is_some_and(|e| e != i) {
                return (x, y);
            }
            let p = if end.is_some() {
                at
            } else {
                (x * w + at.0 - start.0, y * h + at.1 - start.1)
            };
            let (u, v) = ((p.0 / w).clamp(0., 1.), (p.1 / h).clamp(0., 1.));
            // An endpoint can slide on its original edge only.
            if y.min(1. - y) * h <= x.min(1. - x) * w {
                (u, y.round())
            } else {
                (x.round(), v)
            }
        };
        Self(edge(self.0, 0), edge(self.1, 1))
    }
    fn side(self, (x, y): Point) -> f32 {
        let Self((ax, ay), (bx, by)) = self;
        (bx - ax) * (y - ay) - (by - ay) * (x - ax)
    }
    fn half(self, poly: &[Point], sign: f32) -> Polygon {
        let mut out = Vec::with_capacity(poly.len() + 1);
        let mut a = *poly.last().unwrap();
        let mut prev = self.side(a) * sign;
        for &b in poly {
            let next = self.side(b) * sign;
            if (prev < 0. && next > 0.) || (prev > 0. && next < 0.) {
                let t = prev / (prev - next);
                out.push((a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1)));
            }
            if next >= 0. {
                out.push(b);
            }
            a = b;
            prev = next;
        }
        out
    }
}
pub(super) fn pieces(
    lines: &[Line],
    size: Point,
    gap: f32,
    mask: Option<&[Point]>,
) -> Vec<Polygon> {
    let outline = || match mask {
        Some(shape) => shape
            .iter()
            .map(|&(x, y)| (x * size.0, y * size.1))
            .collect(),
        None => rectangle(Rect::new(0., 0., size.0, size.1)),
    };
    let mut polys = vec![outline()];
    if lines.is_empty() {
        return polys;
    }
    for &line in lines {
        let line = line.scaled(size);
        if line.0 == line.1 {
            continue;
        }
        let mut next = Vec::new();
        for poly in &polys {
            for sign in [1., -1.] {
                let clipped = line.half(poly, sign);
                if clipped.len() >= 3 && area(&clipped) >= 25. {
                    next.push(clipped);
                }
            }
        }
        if !next.is_empty() {
            polys = next;
        }
    }
    if polys.len() < 2 {
        return vec![outline()];
    }
    if gap > 0. {
        for poly in &mut polys {
            let center = centroid(poly);
            for &line in lines {
                let line = line.scaled(size);
                let Line((ax, ay), (bx, by)) = line;
                let (nx, ny) = (ay - by, bx - ax);
                if nx.hypot(ny) < 1. {
                    continue;
                }
                let sign = line.side(center).signum();
                // The reference reserves half a gap on each side along the
                // dominant axis and leaves the group's outer edges fixed.
                let d = gap * 0.5 * sign;
                let shifted = if nx.abs() > ny.abs() {
                    line.map(|(x, y)| (x + d * nx.signum(), y))
                } else {
                    line.map(|(x, y)| (x, y + d * ny.signum()))
                };
                let clipped = shifted.half(poly, sign);
                if clipped.len() >= 3 && area(&clipped) >= 25. {
                    *poly = clipped;
                }
            }
        }
    }
    polys
}
