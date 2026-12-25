use super::*;

/// A move has no active edge. Signed components select each of the eight
/// resize handles in screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Grip(pub i8, pub i8);
impl Grip {
    pub fn hit(r: Rect, p: Point) -> Option<Self> {
        let vertical = p.0 >= r.x - 6. && p.0 <= r.right() + 6.;
        let horizontal = p.1 >= r.y - 6. && p.1 <= r.bottom() + 6.;
        if !horizontal || !vertical {
            return None;
        }
        let near = |p: f32, a: f32, b: f32| {
            if (p - a).abs() <= 6. {
                -1
            } else if (p - b).abs() <= 6. {
                1
            } else {
                0
            }
        };
        let grip = Self(near(p.0, r.x, r.right()), near(p.1, r.y, r.bottom()));
        (grip != Self(0, 0)).then_some(grip)
    }
    pub fn cursor(self) -> CursorIcon {
        match (self.0, self.1) {
            (0, 0) => CursorIcon::Move,
            (0, _) => CursorIcon::ResizeVertical,
            (_, 0) => CursorIcon::ResizeHorizontal,
            (x, y) if x == y => CursorIcon::ResizeNwse,
            _ => CursorIcon::ResizeNesw,
        }
    }
}

pub(super) fn alt_down() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_MENU};
        unsafe { GetKeyState(VK_MENU as i32) < 0 }
    }
    #[cfg(unix)]
    {
        crate::desktop::key_down(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_MENU)
    }
}

pub(super) struct Position {
    pub duplicate: bool,
    pub index: usize,
    pub grip: Grip,
    pub start: Point,
    pub bounds: Rect,
}
impl Position {
    fn snap(&self, r: Rect, plan: &Plan, image: Rect, gap: f32, companions: &[usize]) -> Point {
        let mut best = [f32::INFINITY; 2];
        for i in 0..plan.tiles.len() {
            if i == self.index || companions.contains(&i) {
                continue;
            }
            let other = Tile::new(image, plan, i).bounds;
            for (axis, side, a, b, lo, hi) in [
                (0, self.grip.0, r.x, r.right(), other.x, other.right()),
                (1, self.grip.1, r.y, r.bottom(), other.y, other.bottom()),
            ] {
                if side == 0 && self.grip != Grip(0, 0) {
                    continue;
                }
                let mut snap = |v: f32| {
                    if v.abs() <= 6. && v.abs() < best[axis].abs() {
                        best[axis] = v;
                    }
                };
                if side <= 0 {
                    snap(lo - a);
                    snap(hi + gap - a);
                }
                if side >= 0 {
                    snap(hi - b);
                    snap(lo - gap - b);
                }
                if side == 0 {
                    snap((lo + hi - a - b) * 0.5);
                }
            }
        }
        let [dx, dy] = best.map(|d| if d.is_finite() { d } else { 0. });
        (dx, dy)
    }
    pub fn target(
        &self,
        point: Point,
        plan: &Plan,
        image: Rect,
        gap: f32,
        locked: bool,
        companions: &[usize],
    ) -> Rect {
        let r = self.bounds;
        let (dx, dy) = (point.0 - self.start.0, point.1 - self.start.1);
        let scale = image.w / plan.size.0 as f32;
        let min = 8. * scale;
        let dim = |p: f32, size: f32, d: f32, side: i8| {
            if side < 0 {
                let length = (size - d).max(min);
                (p + size - length, length)
            } else if side > 0 {
                (p, (size + d).max(min))
            } else {
                (p, size)
            }
        };
        let apply = |dx: f32, dy: f32| {
            if self.grip == Grip(0, 0) {
                return Rect::new(r.x + dx, r.y + dy, r.w, r.h);
            }
            let (mut x, mut w) = dim(r.x, r.w, dx, self.grip.0);
            let (mut y, mut h) = dim(r.y, r.h, dy, self.grip.1);
            if locked {
                let k = if (w / r.w - 1.).abs() > (h / r.h - 1.).abs() {
                    w / r.w
                } else {
                    h / r.h
                };
                let k = k.max(min / r.w.min(r.h));
                w = r.w * k;
                h = r.h * k;
                x = r.x + (r.w - w) * (1. - self.grip.0 as f32) * 0.5;
                y = r.y + (r.h - h) * (1. - self.grip.1 as f32) * 0.5;
            }
            Rect::new(x, y, w, h)
        };
        let target = apply(dx, dy);
        let snap = self.snap(target, plan, image, gap * scale, companions);
        apply(dx + snap.0, dy + snap.1)
    }
}

impl Divider {
    pub(super) fn set_position(
        &mut self,
        parts: &mut Vec<Part>,
        design: Design,
        plan: Option<&Plan>,
        image: Rect,
        scale: f32,
        index: usize,
        target: Rect,
        new: Option<Part>,
    ) -> bool {
        let mut next = parts.clone();
        if let Some(plan) = plan {
            for (p, &(x, y, w, h)) in next.iter_mut().zip(&plan.tiles) {
                let r = Rect::new(x as f32, y as f32, w as f32, h as f32);
                p.placement = Some(partition::Placement::new(r, p, design));
            }
        }
        if let Some(p) = new {
            next.push(p);
        }
        if let Some(plan) = plan
            && !self.extra.is_empty()
            && index < plan.tiles.len()
        {
            let from = Tile::new(image, plan, index).bounds;
            if (from.w - target.w).abs() < 0.01 && (from.h - target.h).abs() < 0.01 {
                for &j in &self.extra {
                    if j == index || j >= plan.tiles.len() {
                        continue;
                    }
                    let (x, y, w, h) = plan.tiles[j];
                    let r = Rect::new(
                        x as f32 + ((target.x - from.x) / scale).round(),
                        y as f32 + ((target.y - from.y) / scale).round(),
                        w as f32,
                        h as f32,
                    );
                    next[j].placement = Some(partition::Placement::new(r, &next[j], design));
                }
            }
        }
        let Some(p) = next.get_mut(index) else {
            return false;
        };
        let r = Rect::new(
            ((target.x - image.x) / scale).round(),
            ((target.y - image.y) / scale).round(),
            (target.w / scale).round().max(1.),
            (target.h / scale).round().max(1.),
        );
        p.placement = Some(partition::Placement::new(r, p, design));
        if design.plan(&next).is_err() {
            return false;
        }
        self.remember(parts);
        *parts = next;
        self.sources = Self::source_ids(parts);
        self.anchor = Some((
            index,
            (target.x + target.w * 0.5, target.y + target.h * 0.5),
        ));
        true
    }
    pub(in super::super) fn take_anchor(
        &mut self,
        parts: &[Part],
        design: Design,
        scale: f32,
        canvas: Point,
    ) -> Option<Point> {
        let (i, center) = self.anchor.take()?;
        let plan = design.plan(parts).ok()?;
        let &(x, y, w, h) = plan.tiles.get(i)?;
        Some((
            center.0 - canvas.0 * 0.5 - (x as f32 + (w as f32 - plan.size.0 as f32) * 0.5) * scale,
            center.1 - canvas.1 * 0.5 - (y as f32 + (h as f32 - plan.size.1 as f32) * 0.5) * scale,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corner_and_edge_resize_preserve_the_fixed_edges() {
        let bounds = Rect::new(10., 20., 100., 50.);
        assert_eq!(Grip::hit(bounds, (8., 20.)), Some(Grip(-1, -1)));
        assert_eq!(Grip::hit(bounds, (110., 36.)), Some(Grip(1, 0)));
        assert_eq!(Grip::hit(bounds, (66., 72.)), Some(Grip(0, 1)));
        assert_eq!(Grip::hit(bounds, (46., 40.)), None);
        let pos = Position {
            duplicate: false,
            index: 0,
            grip: Grip(-1, -1),
            start: (10., 20.),
            bounds,
        };
        let plan = Plan {
            tiles: vec![(0, 0, 200, 100)],
            size: (200, 100),
            axes: Default::default(),
        };
        let moved = pos.target((-40., 20.), &plan, bounds, 0., true, &[]);
        assert_eq!(moved, Rect::new(-40., -5., 150., 75.));
    }
}

impl Divider {
    pub(super) fn ghost(ui: &mut Ui<'_>, bitmap: &Bitmap, image: Rect, source: Rect, target: Rect) {
        // Reuse a clipped preview texture rather than re-rendering each
        // selected container during an unlocked move or a locked insertion.
        let (sx, sy) = (target.w / source.w, target.h / source.h);
        let (w, h) = (image.w * sx, image.h * sy);
        if w > 32768. || h > 32768. {
            return;
        }
        ui.container(
            Style::row()
                .absolute()
                .left(target.x)
                .top(target.y)
                .size(target.w, target.h)
                .overflow_hidden()
                .opacity(0.45),
        )
        .children(|ui| {
            ui.container(
                Style::row()
                    .absolute()
                    .left((image.x - source.x) * sx)
                    .top((image.y - source.y) * sy)
                    .size(w, h),
            )
            .children(|ui| {
                ui.image(bitmap).size(w, h);
            });
        });
    }
}
