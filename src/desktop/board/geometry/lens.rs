use super::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Connector {
    Gradient,
    Tangents,
    Edge,
}

impl Connector {
    fn next(self) -> Self {
        match self {
            Self::Gradient => Self::Tangents,
            Self::Tangents => Self::Edge,
            Self::Edge => Self::Gradient,
        }
    }
}
impl Board {
    pub(in crate::desktop::board) fn wheel_lens(&mut self, at: Point, direction: f32) -> bool {
        let found = self
            .active_marks()
            .rev()
            .find(|(_, m)| m.lens_only(at))
            .map(|(i, m)| (i, m.clone()));
        let Some((i, before)) = found else {
            return false;
        };
        if let Edit::Mark(m) = &mut self.edits[i] {
            let g = &mut m.style.geometry;
            g.zoom = (g.zoom - direction * 0.1).clamp(1., 10.);
            if self.focused == [i] {
                self.style = m.style;
            }
        }
        self.change(i, before);
        true
    }
    // Clip first so zooming to 10x on a large desktop never allocates a
    // bitmap larger than the screen. The source includes all earlier edits.
    pub(in crate::desktop::board) fn lens_image(
        &self,
        m: &Mark,
        index: usize,
        cache: &mosaic::Cache,
    ) -> Option<(Region, Bitmap)> {
        let origin = m.lens_bounds(false);
        let lens = m.lens_bounds(true);
        let (c, r) = (lens.center, lens.half);
        if r.0.min(r.1) < 1. {
            return None;
        }
        let zoom = m.style.geometry.zoom;
        let bounds = self.full();
        let clipped = |a: Point, b: Point| {
            let (x, y) = bounds.clamp(a);
            let (xx, yy) = bounds.clamp(b);
            let (x, y) = (x.floor() as u32, y.floor() as u32);
            Region {
                x,
                y,
                w: (xx.ceil() as u32).saturating_sub(x),
                h: (yy.ceil() as u32).saturating_sub(y),
            }
        };
        let min = sub(c, r);
        let max = add(c, r);
        let lower = sub(origin.center, origin.half);
        let upper = add(origin.center, origin.half);
        let gradient = m.style.geometry.lens_link == Connector::Gradient;
        let tile = if gradient {
            clipped(
                (min.0.min(lower.0), min.1.min(lower.1)),
                (max.0.max(upper.0), max.1.max(upper.1)),
            )
        } else {
            clipped(min, max)
        };
        let o = m.center();
        let pad = add(mul(r, 1. / zoom), (1., 1.));
        let sample = clipped(sub(o, pad), add(o, pad));
        if tile.w.min(tile.h) == 0 || sample.w.min(sample.h) == 0 {
            return None;
        }
        let src = self.render_until(sample, index, cache);
        // Fill CPUI's backing storage directly. A temporary RgbaImage would
        // need copying into a second screen-sized allocation at every move.
        let size = tile.w as usize * tile.h as usize * 4;
        let mut dst: Arc<[u8]> = std::iter::repeat_n(0u8, size).collect();
        let v = sub(c, o);
        let length2 = v.0 * v.0 + v.1 * v.1;
        let spans = (gradient && length2 > 0.01).then(|| coverage(origin, lens, tile));
        let [_, red, green, blue] = m.color.to_be_bytes();
        // The inverse transform is separable. Calculate the source pixels
        // and weights once per column and row, even when the lens is 10x.
        let inv = 1. / zoom;
        let cols: Vec<_> = (0..tile.w)
            .map(|x| {
                let dx = (tile.x + x) as f32 + 0.5 - c.0;
                Sample::new(o.0 + dx * inv - sample.x as f32 - 0.5, sample.w)
            })
            .collect();
        let pixels = src.as_raw().as_chunks::<4>().0;
        let line = |y: usize| {
            let w = sample.w as usize;
            &pixels[y * w..(y + 1) * w]
        };
        let rows = Arc::get_mut(&mut dst)
            .expect("new lens buffer")
            .as_chunks_mut::<4>()
            .0
            .chunks_exact_mut(tile.w as usize);
        for (y, row) in rows.enumerate() {
            let py = (tile.y + y as u32) as f32 + 0.5;
            let dy = py - c.1;
            let sy = Sample::new(o.1 + dy * inv - sample.y as f32 - 0.5, sample.h);
            let (above, below) = (line(sy.lo), line(sy.hi));
            let (left, right) = spans
                .as_ref()
                .map_or((f32::INFINITY, f32::NEG_INFINITY), |s| s[y]);
            // A lens far from its source can have a screen-sized bounding
            // rectangle, most of it transparent. Touch only the connector
            // and the enlarged box, allowing a pixel for edge coverage.
            let (a, b) = if dy.abs() <= r.1 + 1. {
                (left.min(min.0), right.max(max.0))
            } else {
                (left, right)
            };
            if a >= b {
                continue;
            }
            let start = (a.floor() as u32).saturating_sub(1).saturating_sub(tile.x);
            let end = (b.ceil() as u32)
                .saturating_add(1)
                .saturating_sub(tile.x)
                .min(tile.w);
            for (x, p) in row
                .iter_mut()
                .enumerate()
                .take(end as usize)
                .skip(start as usize)
            {
                let at = ((tile.x + x as u32) as f32 + 0.5, py);
                let edge = lens.edge(at);
                if edge > 0. {
                    let mut px = interpolate(above, below, cols[x], sy);
                    if edge < 1. {
                        px[3] = (px[3] as f32 * edge).round() as u8;
                    }
                    *p = px;
                } else {
                    let coverage = (at.0 - left + 0.5).min(right - at.0 + 0.5).min(1.);
                    if coverage > 0. && origin.distance(at) > 0. {
                        let d = sub(at, o);
                        let t = ((v.0 * d.0 + v.1 * d.1) / length2).clamp(0., 1.);
                        let alpha = (m.alpha() as f32 * coverage * (0.08 + 0.19 * t)).round() as u8;
                        *p = [red, green, blue, alpha];
                    }
                }
            }
        }
        Some((tile, Bitmap::from_rgba(tile.w, tile.h, dst)?))
    }
}
#[derive(Clone, Copy)]
struct Sample {
    lo: usize,
    hi: usize,
    low: f32,
    high: f32,
}

impl Sample {
    fn new(pos: f32, size: u32) -> Self {
        let pos = pos.clamp(0., (size - 1) as f32);
        let lo = pos as usize;
        Self {
            lo,
            hi: (lo + 1).min(size as usize - 1),
            low: (lo + 1) as f32 - pos,
            high: pos - lo as f32,
        }
    }
}

// Keep image::imageops::interpolate_bilinear's weight order and rounding.
// The two rows and all sample indices are already clamped to the source.
fn interpolate(above: &[[u8; 4]], below: &[[u8; 4]], x: Sample, y: Sample) -> [u8; 4] {
    let (a, b, c, d) = (above[x.lo], below[x.lo], above[x.hi], below[x.hi]);
    let (aa, ab, ba, bb) = (
        x.low * y.low,
        x.low * y.high,
        x.high * y.low,
        x.high * y.high,
    );
    std::array::from_fn(|i| {
        (aa * a[i] as f32 + ab * b[i] as f32 + ba * c[i] as f32 + bb * d[i] as f32).round() as u8
    })
}

#[derive(Clone, Copy)]
struct LensBox {
    center: Point,
    half: Point,
    radius: f32,
}
const HANDLES: [Point; 8] = [
    (-1., -1.),
    (0., -1.),
    (1., -1.),
    (1., 0.),
    (1., 1.),
    (0., 1.),
    (-1., 1.),
    (-1., 0.),
];
impl LensBox {
    fn pulled_out(self, zoom: Self) -> bool {
        let overlap =
            |a: f32, r: f32, b: f32, s: f32| ((a + r).min(b + s) - (a - r).max(b - s)).max(0.);
        let x = overlap(self.center.0, self.half.0, zoom.center.0, zoom.half.0);
        let y = overlap(self.center.1, self.half.1, zoom.center.1, zoom.half.1);
        let half_area = self.half.0 * self.half.1 * 2.;
        half_area > 0. && x * y <= half_area
    }

    // Furthest point of the rounded rectangle along a unit normal.
    fn support(self, axis: Point) -> Point {
        let side = |v: f32| if v.abs() < 1e-6 { 0. } else { v.signum() };
        add(
            self.corner((side(axis.0), side(axis.1)), self.radius),
            mul(axis, self.radius),
        )
    }

    fn links(self, zoom: Self, style: Connector, emit: &mut impl FnMut(bool, Point)) {
        if style == Connector::Gradient || dist(zoom.center, self.center) < 1. {
            return;
        }
        let axis = unit(sub(zoom.center, self.center));
        let dot = |a: Point, b: Point| a.0 * b.0 + a.1 * b.1;
        if style == Connector::Tangents {
            // An outer tangent has equal support on both outlines. Solve
            // once per side, without sampling the contents of either lens.
            let mut drawn = false;
            for sign in [-1., 1.] {
                let mut lo = 0.;
                let mut hi = PI;
                let direction = |t: f32| add(mul(axis, t.cos()), mul(normal(axis), sign * t.sin()));
                for _ in 0..22 {
                    let t = (lo + hi) * 0.5;
                    let n = direction(t);
                    if dot(sub(zoom.support(n), self.support(n)), n) > 0. {
                        lo = t;
                    } else {
                        hi = t;
                    }
                }
                let n = direction((lo + hi) * 0.5);
                let (a, b) = (self.support(n), zoom.support(n));
                if dist(a, b) >= 2. && dot(sub(b, a), n).abs() <= 0.05 {
                    emit(true, a);
                    emit(false, b);
                    drawn = true;
                }
            }
            if drawn {
                return;
            }
        }
        let (a, b) = (self.support(axis), zoom.support(mul(axis, -1.)));
        if dot(sub(b, a), axis) >= 2. {
            emit(true, a);
            emit(false, b);
        }
    }

    fn edge(self, at: Point) -> f32 {
        // Only the narrow antialiased edge needs the actual distance.
        let (x, y) = sub(at, self.center);
        let (x, y) = (x.abs() - self.half.0, y.abs() - self.half.1);
        if x > 1. || y > 1. {
            return 0.;
        }
        let r = self.radius;
        let q = (x + r).max(0.).powi(2) + (y + r).max(0.).powi(2);
        if q > (r + 1.).powi(2) {
            return 0.;
        }
        if (x.max(y) < -1. && q == 0.) || (r >= 1. && q < (r - 1.).powi(2)) {
            return 1.;
        }
        (0.5 - self.distance(at)).clamp(0., 1.)
    }

    fn corner(self, side: Point, inset: f32) -> Point {
        add(
            self.center,
            (
                (self.half.0 - inset) * side.0,
                (self.half.1 - inset) * side.1,
            ),
        )
    }
    fn distance(self, pt: Point) -> f32 {
        let d = sub(pt, self.center);
        let x = d.0.abs() - self.half.0 + self.radius;
        let y = d.1.abs() - self.half.1 + self.radius;
        x.max(0.).hypot(y.max(0.)) + x.max(y).min(0.) - self.radius
    }
    fn outline(self) -> impl Iterator<Item = Point> {
        (0..=96).map(move |i| {
            let k = (i / 24) % 4;
            let c = self.corner(HANDLES[k * 2], self.radius);
            let theta = PI + FRAC_PI_2 * (k as f32 + (i % 24) as f32 / 23.);
            add(c, radial(theta, self.radius))
        })
    }
    fn dot(self, k: usize, view: View) -> Point {
        let d =
            (14. / view.scale.0 + self.radius * 0.2928932).min(self.half.0.min(self.half.1) * 0.8);
        self.corner(HANDLES[2 * k], d)
    }
    fn hit(self, at: Point, tol: f32) -> Option<Point> {
        let d = sub(at, self.center);
        if d.0.abs() > self.half.0 + tol || d.1.abs() > self.half.1 + tol {
            return None;
        }
        let side = |v: f32, r: f32| {
            if (v.abs() - r).abs() < tol {
                v.signum()
            } else {
                0.
            }
        };
        let grip = (side(d.0, self.half.0), side(d.1, self.half.1));
        (grip != (0., 0.)).then_some(grip)
    }
}
impl Mark {
    fn lens_bounds(&self, zoom: bool) -> LensBox {
        let g = self.style.geometry;
        let center = if zoom {
            add(self.center(), g.offset)
        } else {
            self.center()
        };
        let half = mul(self.box_size(), if zoom { g.zoom * 0.5 } else { 0.5 });
        LensBox {
            center,
            half,
            radius: g.lens_radius * half.0.min(half.1),
        }
    }
    fn lens_only(&self, p: Point) -> bool {
        self.is_lens()
            && self.lens_bounds(false).distance(p) > 0.
            && self.lens_bounds(true).distance(p) <= 0.
    }
    pub(in crate::desktop::board) fn lens_hit(&self, p: Point) -> bool {
        self.is_lens()
            && (self.lens_bounds(false).distance(p) <= 0.
                || self.lens_bounds(true).distance(p) <= 0.)
    }
    pub(super) fn lens_path(&self, emit: &mut impl FnMut(bool, Point)) {
        let zoom = self.lens_bounds(true);
        let source = self.lens_bounds(false);
        source.links(zoom, self.style.geometry.lens_link, emit);
        for (i, p) in zoom.outline().enumerate() {
            emit(i == 0, p);
        }
        let mut start = true;
        let mut previous = None;
        for p in source.outline() {
            let a = previous.unwrap_or(p);
            previous = Some(p);
            // A long straight side can cross a lens even when its two
            // endpoints lie outside. Split just these potentially hidden runs.
            let d = dist(a, p);
            let padding = self.width * 0.5;
            let steps = if zoom.distance(a) + zoom.distance(p) <= d + padding * 2. {
                (d / 2.).ceil().max(1.) as usize
            } else {
                1
            };
            for k in 1..=steps {
                let pt = mix(a, p, k as f32 / steps as f32);
                if zoom.distance(pt) <= padding {
                    start = true;
                    continue;
                }
                emit(start, pt);
                start = false;
            }
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum DragPart {
    Corner(usize),
    Resize(bool, Point),
    Move(bool),
}
impl DragPart {
    pub(super) fn adjust(self, m: &mut Mark, before: &Mark, start: Point, at: Point, shift: bool) {
        let delta = sub(at, start);
        let src = before.lens_bounds(false);
        let zoom = before.lens_bounds(true);
        match self {
            Self::Corner(i) => {
                let (x, y) = inward(i);
                let increase = (x * delta.0 + y * delta.1) * std::f32::consts::FRAC_1_SQRT_2;
                m.style.geometry.lens_radius =
                    ((src.radius + increase) / src.half.0.min(src.half.1).max(0.01)).clamp(0., 1.);
            }
            Self::Move(true) => m.style.geometry.offset = add(before.style.geometry.offset, delta),
            Self::Move(false) => {
                for (p, &prior) in m.points.iter_mut().zip(&before.points) {
                    *p = add(prior, delta);
                }
            }
            Self::Resize(enlarged, side) => {
                let rect = if enlarged { zoom } else { src };
                let old = rect.half;
                let anchor = rect.corner(mul(side, -1.), 0.);
                let mut half = (
                    (old.0 + side.0 * delta.0 * 0.5).max(2.),
                    (old.1 + side.1 * delta.1 * 0.5).max(2.),
                );
                if enlarged || shift {
                    let scale = if side.0 == 0. {
                        half.1 / old.1
                    } else if side.1 == 0. {
                        half.0 / old.0
                    } else {
                        (half.0 * old.0 + half.1 * old.1) / (old.0 * old.0 + old.1 * old.1)
                    };
                    let scale = if enlarged {
                        scale.clamp(
                            1. / before.style.geometry.zoom,
                            10. / before.style.geometry.zoom,
                        )
                    } else {
                        scale.max(2. / old.0.min(old.1))
                    };
                    half = mul(old, scale);
                }
                let center = add(anchor, (half.0 * side.0, half.1 * side.1));
                if enlarged {
                    m.style.geometry.zoom = (half.0 / src.half.0).clamp(1., 10.);
                    m.style.geometry.offset = sub(center, src.center);
                } else {
                    m.points[0] = sub(center, half);
                    m.points[1] = add(center, half);
                    m.style.geometry.offset = sub(zoom.center, center);
                }
            }
        }
    }
}
impl Board {
    pub(in crate::desktop::board) fn lens_press(&mut self, at: Point, view: View) -> bool {
        let last = self.geometry.lens_click.take();
        let Some((i, m)) = self.focused_mark() else {
            return false;
        };
        if !m.is_lens() {
            return false;
        }
        let zoom = m.lens_bounds(true);
        let now = Instant::now();
        let point = view.screen(at);
        let switchable = m.lens_bounds(false).pulled_out(zoom)
            && zoom.distance(at) <= (8. / view.scale.0).max(m.width * 0.5 + 4. / view.scale.0);
        if switchable
            && last.is_some_and(|(index, pos, time)| {
                index == i && double_press(now.duration_since(time), pos, point)
            })
        {
            let before = m.clone();
            if let Edit::Mark(m) = &mut self.edits[i] {
                m.style.geometry.lens_link = m.style.geometry.lens_link.next();
                self.style = m.style;
            }
            self.change(i, before);
            return true;
        }
        let enlarged = self.geometry.zoom_focus == Some(i);
        let active = m.lens_bounds(enlarged);
        let knob = (!enlarged && active.half.0.min(active.half.1) * view.scale.0 >= 22.)
            .then(|| (0..4).find(|&k| dist(active.dot(k, view), at) * view.scale.0 <= 6.))
            .flatten();
        let (part, zoom) = if let Some(k) = knob {
            (DragPart::Corner(k), false)
        } else if let Some(side) = active.hit(at, 8. / view.scale.0) {
            (DragPart::Resize(enlarged, side), enlarged)
        } else if m.lens_hit(at) {
            let zoom = m.lens_only(at);
            (DragPart::Move(zoom), zoom)
        } else {
            return false;
        };
        let d = Adjustment {
            origin: at,
            slider: None,
            before: Some((i, m.clone())),
            style: m.style,
            corner: None,
            clicked: false,
            lens: Some(part),
        };
        self.geometry.zoom_focus = zoom.then_some(i);
        self.geometry.lens_click = switchable.then_some((i, point, now));
        self.drag = Some(Drag::Geometry(d));
        true
    }
    pub(super) fn paint_lens_controls(&self, view: View, p: &mut Painter<'_>) {
        let Some((i, m)) = self.focused_mark() else {
            return;
        };
        if !m.is_lens() {
            return;
        }
        let zoom = self.geometry.zoom_focus == Some(i);
        let active = m.lens_bounds(zoom);
        let green = Color::hex(0x34c759);
        let mut path = Path::new();
        let (x, y) = view.screen(sub(active.center, active.half));
        path.rounded_rect(
            Rect::new(
                x,
                y,
                active.half.0 * 2. * view.scale.0,
                active.half.1 * 2. * view.scale.1,
            ),
            1.,
        );
        if !zoom {
            for (j, pt) in active.outline().enumerate() {
                let (x, y) = view.screen(pt);
                if j == 0 {
                    path.move_to(x, y);
                } else {
                    path.line_to(x, y);
                }
            }
        }
        p.stroke_path(&path, cpui::StrokeStyle::new(1.).dash(&[4., 3.], 0.), green);
        for k in 0..4 {
            let at = view.screen(active.corner(HANDLES[k * 2], 0.));
            dot(p, at, 5., green);
            dot(p, at, 3.5, WHITE);
            if !zoom && active.half.0.min(active.half.1) * view.scale.0 >= 22. {
                let at = view.screen(active.dot(k, view));
                dot(p, at, 4.5, green);
                dot(p, at, 3., WHITE);
            }
        }
    }
}
// The link is the convex hull minus both rounded boxes. Scan-line spans
// let us keep one clipped texture for preview and strip compositing.
fn coverage(a: LensBox, b: LensBox, tile: Region) -> Vec<(f32, f32)> {
    let mut pts: Vec<_> = a.outline().chain(b.outline()).collect();
    pts.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut hull = Vec::with_capacity(pts.len());
    let mut chain = |p: Point, base: usize| {
        while hull.len() >= base + 2 {
            let u = sub(hull[hull.len() - 1], hull[hull.len() - 2]);
            let v = sub(p, hull[hull.len() - 1]);
            if u.0 * v.1 - u.1 * v.0 > 0. {
                break;
            }
            hull.pop();
        }
        hull.push(p);
        hull.len()
    };
    let mut end = 0;
    for &p in &pts {
        end = chain(p, 0);
    }
    for &p in pts.iter().rev().skip(1) {
        chain(p, end - 1);
    }
    let mut spans = vec![(f32::INFINITY, f32::NEG_INFINITY); tile.h as usize];
    for pair in hull.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        if (b.1 - a.1).abs() < 0.00001 {
            continue;
        }
        let y = |v: f32| ((v - 0.5).ceil() - tile.y as f32).clamp(0., tile.h as f32) as usize;
        for row in y(a.1.min(b.1))..y(a.1.max(b.1)) {
            let t = (tile.y as f32 + row as f32 + 0.5 - a.1) / (b.1 - a.1);
            let x = a.0 + (b.0 - a.0) * t;
            spans[row].0 = spans[row].0.min(x);
            spans[row].1 = spans[row].1.max(x);
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_lens_connectors_stay_outside_both_shapes() {
        for radius in [0., 7., 26.] {
            let origin = LensBox {
                center: (80., 70.),
                half: (42., 26.),
                radius,
            };
            let zoom = LensBox {
                center: (360., 280.),
                half: (84., 52.),
                radius: radius * 2.,
            };
            assert!(origin.pulled_out(zoom));
            assert!(!origin.pulled_out(origin));
            for (mode, count) in [(Connector::Tangents, 2), (Connector::Edge, 1)] {
                let mut points = vec![];
                origin.links(zoom, mode, &mut |_, p| points.push(p));
                assert_eq!(points.len(), count * 2);
                for pair in points.chunks_exact(2) {
                    for step in 0..=100 {
                        let pt = mix(pair[0], pair[1], step as f32 / 100.);
                        assert!(origin.distance(pt) >= -0.01 && zoom.distance(pt) >= -0.01);
                    }
                }
            }
        }
    }

    #[test]
    fn lens_sampling_matches_rgba_bilinear_at_fractional_positions_and_last_pixels() {
        let src = RgbaImage::from_fn(11, 9, |x, y| {
            Rgba([
                (23 * x) as u8,
                (29 * y) as u8,
                (x * y * 7) as u8,
                (x + 3 * y) as u8,
            ])
        });
        let rows: Vec<_> = src.as_raw().as_chunks::<4>().0.chunks_exact(11).collect();
        for iy in 0..=48 {
            for ix in 0..=130 {
                let (x, y) = (ix as f32 / 13., iy as f32 / 6.);
                let (sx, sy) = (Sample::new(x, 11), Sample::new(y, 9));
                let pixel = interpolate(rows[sy.lo], rows[sy.hi], sx, sy);
                assert_eq!(
                    Rgba(pixel),
                    image::imageops::interpolate_bilinear(&src, x, y).unwrap()
                );
            }
        }
    }

    #[test]
    fn lens_edge_uses_the_same_coverage_as_the_full_distance_calculation() {
        for radius in [0., 0.4, 1., 4.7, 18.] {
            let lens = LensBox {
                center: (37.5, 23.8),
                half: (31., 18.),
                radius,
            };
            for y in 0..48 {
                for x in 0..76 {
                    let at = (x as f32 + 0.5, y as f32 + 0.5);
                    assert_eq!(lens.edge(at), (0.5 - lens.distance(at)).clamp(0., 1.));
                }
            }
        }
    }
}
