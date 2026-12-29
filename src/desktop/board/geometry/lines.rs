use super::*;
// The reference converts image pixels to centimetres via the physical, not the
// desktop scaling, DPI. A virtual display may report no millimetre size.
fn dpi() -> f32 {
    #[cfg(windows)]
    {
        static DPI: std::sync::LazyLock<f32> = std::sync::LazyLock::new(|| unsafe {
            use windows_sys::Win32::Graphics::Gdi::{
                GetDC, GetDeviceCaps, HORZRES, HORZSIZE, ReleaseDC,
            };
            let dc = GetDC(std::ptr::null_mut());
            if !dc.is_null() {
                let d = GetDeviceCaps(dc, HORZRES as i32) as f32 * 25.4
                    / GetDeviceCaps(dc, HORZSIZE as i32) as f32;
                ReleaseDC(std::ptr::null_mut(), dc);
                if (40.0..=1000.0).contains(&d) {
                    return d;
                }
            }
            96.
        });
        *DPI
    }
    #[cfg(not(windows))]
    {
        96.
    }
}

impl Mark {
    pub(super) fn sweep(&self) -> (bool, f32, f32, f32) {
        let [a, v, c] = self.points[..] else {
            return (false, 0., 0., 0.);
        };
        let aa = (a.1 - v.1).atan2(a.0 - v.0);
        let ac = (c.1 - v.1).atan2(c.0 - v.0);
        let sweep = (aa - ac).rem_euclid(TAU);
        let ccw = self.style.geometry.ccw.unwrap_or(sweep <= PI);
        let r = (0.45 * dist(a, v).min(dist(c, v)))
            .min((1.6 * self.label_size() + 1.5 * self.width).max(30.));
        if ccw {
            (true, aa, sweep, r)
        } else {
            (false, ac, (ac - aa).rem_euclid(TAU), r)
        }
    }
    fn label_size(&self) -> f32 {
        (self.width * 4.).clamp(14., 42.)
    }
    fn label_width(&self, label: &str) -> f32 {
        label
            .split('\n')
            .map(|s| self.line_width(s) * self.label_size() / (6. * self.width.max(0.01)))
            .fold(0., f32::max)
    }
    fn text_info(&self) -> Option<(Point, String, f32)> {
        if self.points.len() < 2 || self.tool != Tool::Line {
            return None;
        }
        let size = self.label_size();
        let (at, label) = match self.style.geometry.form {
            None => {
                let d = dist(self.points[0], self.points[1]);
                if d < 1. {
                    return None;
                }
                (self.center(), format!("{:.1} cm", d * 2.54 / dpi()))
            }
            Some(Angle) if self.points.len() == 3 => {
                let (_, start, sweep, r) = self.sweep();
                let anchor = add(self.points[1], radial(start - sweep * 0.5, r + size * 1.35));
                (anchor, format!("{}°", sweep.to_degrees().round() as u32))
            }
            Some(Bubble | Burst) => (self.center(), String::new()),
            _ => return None,
        };
        let label = if self.label.is_empty() {
            label
        } else {
            self.label.clone()
        };
        let width = self.label_width(&label);
        let h = label.split('\n').count() as f32 * size * 1.25;
        Some((sub(at, (width * 0.5, h * 0.5)), label, width))
    }
    pub(in crate::desktop::board) fn measurement(&self) -> Option<Mark> {
        let (p, label, _) = self.text_info()?;
        let mut m = self.clone();
        m.tool = Tool::Text;
        m.points = vec![p];
        m.label = label;
        m.angle = if self.is_frame() { self.angle } else { 0. };
        m.width = self.label_size() / 6.;
        m.style = Default::default();
        Some(m)
    }
    pub(in crate::desktop::board) fn label_bounds(&self) -> Option<Rect> {
        let ((x, y), _, width) = self.text_info()?;
        Some(Rect::new(x, y, width, self.label_size() * 1.3))
    }
    pub(in crate::desktop::board) fn label_hit(&self, p: Point) -> bool {
        self.label_bounds()
            .is_some_and(|r| p.0 >= r.x && p.1 >= r.y && p.0 <= r.right() && p.1 <= r.bottom())
    }
    pub(super) fn line_path(&self, target: &mut impl FnMut(bool, Point)) {
        // The shaft may be dashed, but its arrowheads and dimension bars
        // are always continuous. Keep the dash phase across curve segments.
        let mut last = (0., 0.);
        let mut phase = 0f32;
        let ink = if self.is_frame() || self.is_lens() {
            10.
        } else {
            8.
        };
        let cycle = 2. * ink - 2. + if self.round_tip() { self.width } else { 0. };
        let emit = &mut |first: bool, pt: Point| {
            if !self.style.dashed || self.solid_shape() {
                target(first, pt);
                return;
            }
            if first {
                last = pt;
                phase = 0.;
                return;
            }
            let delta = sub(pt, last);
            let d = len(delta);
            let mut s = 0.;
            while s < d {
                let on = phase < ink;
                let bound = if on { ink } else { cycle };
                let run = (bound - phase).min(d - s);
                if on {
                    if phase == 0. {
                        target(true, mix(last, pt, s / d));
                    }
                    target(false, mix(last, pt, (s + run) / d));
                }
                if s + run <= s {
                    break;
                }
                s += run;
                phase = if phase + run >= cycle {
                    0.
                } else {
                    phase + run
                };
            }
            last = pt;
        };
        let a = self.points[0];
        let b = *self.points.last().unwrap();
        let d = sub(b, a);
        let l = len(d);
        let u = mul(d, 1. / l.max(0.0001));
        let n = normal(u);
        let at = |s: f32, h: f32| add(a, add(mul(u, s), mul(n, h)));
        let w = self.width.max(1.);
        let form = self.style.geometry.form;
        if self.is_angle() {
            for (i, p) in self.points.iter().enumerate() {
                emit(i == 0, *p);
            }
            if self.points.len() == 3 {
                let (_, start, sweep, r) = self.sweep();
                let steps = (sweep * 36. / PI).max(8.) as usize;
                if r >= 2. {
                    for i in 0..=steps {
                        emit(
                            i == 0,
                            add(
                                self.points[1],
                                radial(start - sweep * i as f32 / steps as f32, r),
                            ),
                        );
                    }
                }
            }
            return;
        }
        if self.is_lens() {
            return self.lens_path(emit);
        }
        if self.is_frame() {
            return self.frame_path(emit);
        }
        if l < 0.01 {
            return;
        }
        if self.tool == Tool::Line && form == Some(Wave) {
            let half = (w * 4.5).max(24.);
            let amp = (w * 1.2).min(l * 0.13);
            let ramp = (l * 0.18).min(half * 0.5);
            let steps = (l / (half / 12.).max(1.)).max(24.) as usize;
            for i in 0..=steps {
                let s = l * i as f32 / steps as f32;
                let t = (s.min(l - s) / ramp).clamp(0., 1.);
                let off = amp * (PI * s / half).sin() * t * t * (3. - 2. * t);
                emit(i == 0, at(s, off));
            }
            return;
        }
        // Click paths retain only their knots and per-leg Shift flags.
        // Share the flattened spline across hit testing, preview and export.
        let curve = (self.has_bends() && !self.ticks.is_empty()).then(|| self.samples());
        let points = curve.as_deref().unwrap_or(&self.points);
        if form == Some(Big) {
            return big_arrow(points, w, emit);
        }
        let base = 10. + w * 2.;
        let mut from = points[points.len() - 2];
        let mut scale = 1.1;
        if form == Some(Fun) && l >= 12. {
            let head = (base * 1.3).min((l * 0.16).max(14. + w));
            scale = head / base;
            from = fun(a, b, head, self.seed, emit);
        } else if self.tool == Tool::Line
            && let Some((_, _, width)) = self.text_info()
        {
            let size = self.label_size();
            let gap = (width * 0.5 * u.0.abs() + size * 0.64 * u.1.abs() + 4.).min(l * 0.43);
            emit(true, a);
            emit(false, at(l * 0.5 - gap, 0.));
            emit(true, at(l * 0.5 + gap, 0.));
            emit(false, b);
        } else {
            for (i, p) in points.iter().enumerate() {
                emit(i == 0, *p);
            }
        }
        let emit = target;
        if self.tool == Tool::Line || form == Some(Bars) {
            let half = (w * 2.2).max(6.);
            for (p, q) in [(a, points[1]), (b, points[points.len() - 2])] {
                let side = mul(normal(unit(sub(q, p))), half);
                emit(true, sub(p, side));
                emit(false, add(p, side));
            }
        } else if form != Some(Straight) {
            let mut head = |p: Point, q: Point| {
                let t = (q.1 - p.1).atan2(q.0 - p.0);
                let angle = PI / 6. * scale;
                emit(true, sub(q, radial(t - angle, base * scale)));
                emit(false, q);
                emit(false, sub(q, radial(t + angle, base * scale)));
            };
            head(from, b);
            if self.tool == Tool::DoubleArrow {
                head(points[1], a);
            }
        }
    }
    pub(super) fn bubble_tip(&self) -> Point {
        let (w, h) = self.box_size();
        let r = self.radii()[0];
        let offset = self
            .style
            .geometry
            .tail
            .unwrap_or(((w * 0.5 - r).max(0.) * 0.55 + 4., h * 0.5 + 50.));
        add(self.center(), offset)
    }
    fn frame_path(&self, emit: &mut impl FnMut(bool, Point)) {
        let (w, h) = self.box_size();
        let center = self.center();
        if self.style.geometry.form == Some(Burst) {
            return burst(center, w, h, self.seed, emit);
        }
        if w < 1. || h < 1. {
            return;
        }
        let tip = self.bubble_tip();
        let (dx, dy) = sub(tip, center);
        if dx.abs() < w * 0.5 && dy.abs() < h * 0.5 {
            return self.rounded(emit);
        }
        let r = self.radii()[0];
        let inner = (w * 0.5 - r, h * 0.5 - r);
        let edge = |angle: f32| {
            let p = radial(angle, 1.);
            let d = (p.0.abs(), p.1.abs());
            let mut t = (w * 0.5 / d.0.max(0.00001)).min(h * 0.5 / d.1.max(0.00001));
            if d.0 * t > inner.0 && d.1 * t > inner.1 {
                let m = d.0 * inner.0 + d.1 * inner.1;
                t = m
                    + (m * m + r * r - inner.0 * inner.0 - inner.1 * inner.1)
                        .max(0.)
                        .sqrt();
            }
            add(center, mul(p, t))
        };
        let direction = dy.atan2(dx);
        let mouth = (w.min(h) * 0.09).max(8.).min(w.min(h) * 0.3);
        let delta = mouth.atan2(dist(center, edge(direction)).max(1.));
        let start = direction + delta;
        for i in 0..=480 {
            emit(i == 0, edge(start + (TAU - 2. * delta) * i as f32 / 480.));
        }
        emit(false, tip);
        emit(false, edge(start));
    }
}
// Shape/ShapeText.cpp, Vector 74 cubic control net.
const BURST: [[f32; 6]; 16] = [
    [182.424, 1.334, 181.681, 71.072, 152.281, 123.086],
    [122.880, 175.100, 1.567, 163.536, 1.567, 163.536],
    [1.567, 163.536, 66.912, 196.215, 70.179, 251.479],
    [73.445, 306.744, 15.953, 346.667, 15.953, 346.667],
    [15.953, 346.667, 109.368, 322.828, 142.035, 371.591],
    [174.702, 420.354, 152.281, 504.534, 152.281, 504.534],
    [152.281, 504.534, 223.332, 424.424, 318.067, 437.428],
    [412.801, 450.431, 438.638, 519.334, 438.638, 519.334],
    [438.638, 519.334, 425.335, 429.836, 477.423, 399.796],
    [529.512, 369.755, 605.794, 389.834, 605.794, 389.834],
    [605.794, 389.834, 549.408, 321.063, 552.675, 262.548],
    [555.942, 204.032, 634.567, 163.536, 634.567, 163.536],
    [634.567, 163.536, 556.908, 179.790, 501.374, 134.278],
    [445.840, 88.766, 468.781, 1.334, 468.781, 1.334],
    [468.781, 1.334, 441.361, 68.162, 333.560, 87.667],
    [225.758, 107.172, 182.424, 1.334, 182.424, 1.334],
];
// Shape/ArrowPoly.cpp, SVG02 cubic control net.
const FUN: [[f32; 6]; 10] = [
    [11.5302, 2.17897, 28.3902, -1.21103, 47.9202, 2.87897],
    [54.5544, 4.26699, 70.1543, 7.53169, 81.3054, 16.9368],
    [85.0972, 20.1350, 88.3747, 24.0431, 90.6102, 28.8290],
    [92.0104, 31.8308, 95.6153, 39.5592, 92.1202, 46.7790],
    [88.9802, 53.2690, 81.2502, 56.9790, 74.1702, 56.2790],
    [63.4802, 55.2290, 55.9302, 44.2890, 56.9702, 35.6190],
    [58.2402, 25.0590, 72.0102, 20.0290, 76.4302, 18.4190],
    [78.0464, 17.8291, 79.6729, 17.3376, 81.3054, 16.9368],
    [112.5520, 9.26524, 146.0140, 34.8083, 152.0100, 39.3890],
    [165.1000, 49.3790, 174.1200, 60.5490, 180.2200, 69.8590],
];
fn fun(a: Point, b: Point, head: f32, seed: u32, emit: &mut impl FnMut(bool, Point)) -> Point {
    let origin = (1.00024, 5.43897);
    let delta = sub((180.22, 69.859), origin);
    let d = sub(b, a);
    let flip = if d.0 < 0. { -1. } else { 1. };
    let angle = d.1.atan2(d.0) - (delta.1 * flip).atan2(delta.0);
    let scale = len(d) / len(delta);
    let map = |x, y| {
        add(
            a,
            editing::rotate(
                mul((x - origin.0, (y - origin.1) * flip), scale),
                (0., 0.),
                angle,
            ),
        )
    };
    let mut prev = a;
    let mut anchor = a;
    emit(true, a);
    // Stable per-stroke variation of the loop about its attachment point.
    let j = seed.wrapping_mul(0x9e3779b9).rotate_left(11);
    let loop_scale = 1. + ((j & 65535) as f32 / 32767.5 - 1.) * 0.15;
    let loop_angle = ((j >> 16) as f32 / 32767.5 - 1.) * 7f32.to_radians();
    let joint = (81.3054, 16.9368);
    for (index, [x, y, u, v, s, t]) in FUN.into_iter().enumerate() {
        let map = |x, y| {
            let (x, y) = if (2..8).contains(&index) {
                editing::rotate(
                    add(joint, mul(sub((x, y), joint), loop_scale)),
                    joint,
                    loop_angle,
                )
            } else {
                (x, y)
            };
            map(x, y)
        };
        let (p, q, end) = (map(x, y), map(u, v), map(s, t));
        for i in 1..=24 {
            let k = i as f32 / 24.;
            let m = mix(p, q, k);
            let point = mix(mix(mix(prev, p, k), m, k), mix(m, mix(q, end, k), k), k);
            if dist(point, b) >= head {
                anchor = point;
            }
            emit(false, point);
        }
        prev = end;
    }
    anchor
}
// Width grows along arc length. At a bend the averaged tangent is a
// stable offset axis and avoids long spikes on nearly reversing turns.
fn big_arrow(points: &[Point], width: f32, emit: &mut impl FnMut(bool, Point)) {
    let length = points.windows(2).map(|p| dist(p[0], p[1])).sum::<f32>();
    if length < 6. {
        return;
    }
    let body = width * 1.25;
    let head = (body * 2.45).max(body + 4.);
    let neck = length - (length * 0.42).min((width * 8.).max(head * 1.6).max(14.));
    let mut samples = vec![(points[0], 0.5)];
    let mut walked = 0.;
    for segment in points.windows(2) {
        let size = dist(segment[0], segment[1]);
        if size < 0.001 {
            continue;
        }
        if walked + size >= neck {
            samples.push((mix(segment[0], segment[1], (neck - walked) / size), body));
            break;
        }
        walked += size;
        samples.push((segment[1], 0.5 + (body - 0.5) * walked / neck));
    }
    let mut right = Vec::with_capacity(samples.len());
    let mut first = points[0];
    for (i, &(p, r)) in samples.iter().enumerate() {
        let a = samples[i.saturating_sub(1)].0;
        let b = samples[(i + 1).min(samples.len() - 1)].0;
        let tangent = unit(add(unit(sub(p, a)), unit(sub(b, p))));
        let side = mul(normal(tangent), r);
        if i == 0 {
            first = add(p, side);
        }
        emit(i == 0, add(p, side));
        right.push(sub(p, side));
    }
    let tip = *points.last().unwrap();
    let base = samples.last().unwrap().0;
    let side = mul(normal(unit(sub(tip, base))), head);
    emit(false, add(base, side));
    emit(false, tip);
    emit(false, sub(base, side));
    for p in right.into_iter().rev() {
        emit(false, p);
    }
    emit(false, first);
}
fn burst(center: Point, w: f32, h: f32, seed: u32, emit: &mut impl FnMut(bool, Point)) {
    let map = |(x, y): Point| add(center, ((x / 637. - 0.5) * w, (y / 521. - 0.5) * h));
    let end = |k: usize| (BURST[k % 16][4], BURST[k % 16][5]);
    let mut random = seed;
    let mut sample = || {
        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
        random as f32 / (u32::MAX as f32) * 2. - 1.
    };
    emit(true, map(end(15)));
    for (i, [x, y, u, v, _, _]) in BURST.into_iter().enumerate() {
        let a = end(i + 15);
        let b = end(i);
        let mid = mix(a, b, 0.5);
        let scale = 1. + sample() * 0.12;
        let offset = mul(normal(unit(sub(b, a))), sample() * 3.);
        let adjust = |p| add(mix(mid, p, scale), offset);
        let (mut c1, mut c2) = (adjust((x, y)), adjust((u, v)));
        let k = if i % 2 == 0 { i + 15 } else { i };
        let tip = end(k);
        let prev = sub(end(k - 1), tip);
        let next = sub(end(k + 1), tip);
        let axis = unit(add(prev, next));
        let reach = 0.26 * len(prev).min(len(next));
        let sign = (axis.0 * prev.1 - axis.1 * prev.0).signum();
        let control = |d| {
            add(
                tip,
                mul(editing::rotate(axis, (0., 0.), d * sign * PI / 8.), reach),
            )
        };
        if i % 2 == 0 {
            c1 = control(-1.);
        } else {
            c2 = control(1.);
        }
        for j in 1..=24 {
            let t = j as f32 / 24.;
            let m = mix(c1, c2, t);
            emit(
                false,
                map(mix(mix(mix(a, c1, t), m, t), mix(m, mix(c2, b, t), t), t)),
            );
        }
    }
}
