use super::*;
impl Mark {
    pub(super) fn box_size(&self) -> Point {
        let d = sub(*self.points.last().unwrap(), self.points[0]);
        (d.0.abs(), d.1.abs())
    }
    pub(super) fn radii(&self) -> [f32; 4] {
        let (w, h) = self.box_size();
        if self.is_bubble() {
            let radius = self.style.geometry.corners.map_or(14., |r| r[0]);
            return [radius.min(w.min(h) * 0.5); 4];
        }
        if !self.style.rounded {
            return [0.; 4];
        }
        let g = self.style.geometry;
        let Some(mut radii) = g.corners else {
            return [w.min(h) * g.radius as f32 / 200.; 4];
        };
        let mut scale = 1f32;
        for i in 0..4 {
            scale = scale
                .min(w / (radii[i] + radii[i ^ 1]).max(0.001))
                .min(h / (radii[i] + radii[i ^ 3]).max(0.001));
        }
        for r in &mut radii {
            *r *= scale;
        }
        radii
    }
    fn corner(&self, i: usize, d: f32) -> Point {
        let (w, h) = self.box_size();
        let (x, y) = inward(i);
        add(self.center(), ((d - w * 0.5) * x, (d - h * 0.5) * y))
    }
    pub(super) fn corner_handles(&self, view: View) -> Option<[Point; 4]> {
        let (w, h) = self.box_size();
        if matches!(self.style.geometry.form, Some(Custom | Diamond))
            || (self.tool != Tool::Box && !self.is_bubble())
            || w.min(h) * view.scale.0 < 44.
        {
            return None;
        }
        let radii = self.radii();
        Some(std::array::from_fn(|i| {
            let inset = (14. / view.scale.0 + radii[i] * 0.2928932).min(w.min(h) * 0.4);
            editing::rotate(self.corner(i, inset), self.center(), self.angle)
        }))
    }
    pub(super) fn rounded(&self, emit: &mut impl FnMut(bool, Point)) {
        let radii = self.radii();
        for (i, r) in radii.into_iter().enumerate() {
            let c = self.corner(i, r);
            let steps = (r.sqrt() * 2.).ceil().clamp(4., 48.) as usize;
            for j in 0..=steps {
                emit(
                    i == 0 && j == 0,
                    add(
                        c,
                        radial(PI + FRAC_PI_2 * (i as f32 + j as f32 / steps as f32), r),
                    ),
                );
            }
        }
        emit(false, add(self.corner(0, radii[0]), (-radii[0], 0.)));
    }
    pub(super) fn polygon(&self, emit: &mut impl FnMut(bool, Point)) {
        let (w, h) = self.box_size();
        let star = self.tool == Tool::Star;
        let g = self.style.geometry;
        let n = if g.form == Some(Diamond) {
            4
        } else if star {
            g.points * 2
        } else {
            g.sides
        } as usize;
        let point = |i: usize| {
            let t = TAU * (i % n) as f32 / n as f32;
            let f = if star && i % 2 == 1 { 0.225 } else { 0.5 };
            add(self.center(), (w * f * t.sin(), -h * f * t.cos()))
        };
        let mut first = point(0);
        for i in 0..n {
            let (a, b, c) = (point(i + n - 1), point(i), point(i + 1));
            let t = if self.style.rounded {
                0.0045 * g.radius as f32 * dist(a, b).min(dist(b, c))
            } else {
                0.
            };
            let u = add(b, mul(unit(sub(a, b)), t));
            let v = add(b, mul(unit(sub(c, b)), t));
            if i == 0 {
                first = u;
            }
            emit(i == 0, u);
            if t > 0.5 {
                let steps = (t.sqrt() * 2.).ceil().clamp(4., 48.) as usize;
                for j in 1..=steps {
                    let s = j as f32 / steps as f32;
                    emit(false, mix(mix(u, b, s), mix(b, v, s), s));
                }
            } else if t > 0. {
                emit(false, b);
            }
        }
        emit(false, first);
    }
}
