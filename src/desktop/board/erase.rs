//! Hit-test the path swept between samples. A fast pointer can jump over
//! a thin stroke even when the input device reports every movement.
use super::*;

fn nearby(p: Point, a: Point, b: Point, r: f32) -> bool {
    let v = (b.0 - a.0, b.1 - a.1);
    let s = (p.0 - a.0, p.1 - a.1);
    let t = ((s.0 * v.0 + s.1 * v.1) / (v.0 * v.0 + v.1 * v.1).max(1e-12)).clamp(0., 1.);
    let (x, y) = (s.0 - t * v.0, s.1 - t * v.1);
    x * x + y * y <= r * r
}

fn swept(a: Point, b: Point, c: Point, d: Point, r: f32) -> bool {
    if a.0.min(b.0) > c.0.max(d.0) + r
        || c.0.min(d.0) > a.0.max(b.0) + r
        || a.1.min(b.1) > c.1.max(d.1) + r
        || c.1.min(d.1) > a.1.max(b.1) + r
    {
        return false;
    }
    let side = |p: Point, q: Point, x: Point| (q.0 - p.0) * (x.1 - p.1) - (q.1 - p.1) * (x.0 - p.0);
    // Strict crossings, plus round ends, parallel and degenerate segments.
    (side(a, b, c) * side(a, b, d) < 0. && side(c, d, a) * side(c, d, b) < 0.)
        || nearby(a, c, d, r)
        || nearby(b, c, d, r)
        || nearby(c, a, b, r)
        || nearby(d, a, b, r)
}

// Clip to an axis-aligned rectangle in the local space of the mark.
fn intersects(mut a: Point, mut b: Point, r: Rect, angle: f32) -> bool {
    if angle != 0. {
        let origin = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        a = editing::rotate(a, origin, -angle);
        b = editing::rotate(b, origin, -angle);
    }
    let (mut lo, mut hi) = (0f32, 1f32);
    for (p, q, min, max) in [(a.0, b.0, r.x, r.right()), (a.1, b.1, r.y, r.bottom())] {
        let d = q - p;
        if d == 0. {
            if p < min || p > max {
                return false;
            }
        } else {
            let (start, end) = ((min - p) / d, (max - p) / d);
            lo = lo.max(start.min(end));
            hi = hi.min(start.max(end));
        }
    }
    lo <= hi
}

impl Mark {
    fn swept_by(&self, from: Point, to: Point, tolerance: f32) -> bool {
        if from == to {
            return self.touches(to, tolerance);
        }
        let r = tolerance + self.stroke_width() * 0.5;
        if self.tool.slot() == Tool::Pen && self.angle == 0. && !self.style.geometry.soft() {
            if self.points.len() == 1 {
                return nearby(self.points[0], from, to, r);
            }
            return self
                .points
                .windows(2)
                .any(|p| swept(from, to, p[0], p[1], r));
        }
        // Measure once, even when the pointer moved hundreds of pixels.
        if self.tool == Tool::Text {
            return intersects(
                from,
                to,
                self.text_rect().inset(-tolerance, -tolerance),
                self.angle,
            );
        }
        if self
            .label_bounds()
            .is_some_and(|r| intersects(from, to, r, 0.))
        {
            return true;
        }
        // Only badges and lenses need additional interior hit tests.
        if self.tool == Tool::Number || self.is_lens() {
            let count = (((to.0 - from.0).abs().max((to.1 - from.1).abs())) / tolerance.max(0.5))
                .ceil()
                .clamp(1., 4096.) as u32;
            for k in 0..=count {
                let t = k as f32 / count as f32;
                let p = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
                if self.tool == Tool::Number && self.number_hit(p, tolerance) || self.lens_hit(p) {
                    return true;
                }
            }
            if self.tool == Tool::Number {
                return false;
            }
        }
        let area = self.tool.filter() || self.is_frame() || self.filled();
        if area && self.touches(to, tolerance) {
            return true;
        }
        let mut last = from;
        let mut hit = false;
        self.path(|start, p| {
            if !start && !hit {
                hit = swept(from, to, last, p, if area { tolerance } else { r });
            }
            last = p;
        });
        hit
    }
}

impl Board {
    pub(super) fn sweep(&mut self, from: Point, to: Point, tolerance: f32) {
        // Keep history/redo ordering even for overlapping annotations.
        let hits: Vec<_> = self
            .active_marks()
            .filter_map(|(i, m)| m.swept_by(from, to, tolerance).then_some(i))
            .collect();
        if !hits.is_empty() {
            for i in hits {
                self.rub(i);
            }
            self.patina.invalidate();
            self.focused.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crossing_a_rotated_label_uses_its_local_bounds() {
        let r = Rect::new(0., 0., 100., 20.);
        let (a, b) = ((40., 50.), (60., 50.));
        assert!(!intersects(a, b, r, 0.));
        assert!(intersects(a, b, r, std::f32::consts::FRAC_PI_2));
        assert!(intersects((30., -20.), (30., 60.), r, 0.));
    }
    #[test]
    fn fast_diagonal_pass_crosses_a_thin_stroke_without_erasing_its_neighbour() {
        let a = (100., 100.);
        let b = (250., 250.);
        assert!(swept(a, b, (170., 192.), (170., 124.), 6.));
        assert!(!swept(a, b, (170., 192.), (170., 208.), 6.));
        assert!(swept(a, b, (180., 181.), (180., 181.), 6.));
        assert!(!swept(a, b, (180., 191.), (180., 191.), 6.));
        assert!(swept(a, b, (250., 250.), (260., 260.), 6.));
    }
}
