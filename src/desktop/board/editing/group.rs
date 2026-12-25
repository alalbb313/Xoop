//! Transform in the selection's local axes. Always derive preview geometry
//! from the press snapshot, so reversals do not accumulate scale drift.
use super::*;

const ORIGIN: Point = (0., 0.);
const HANDLES: [(i8, i8); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Mode {
    Move,
    Turn,
    Scale(i8, i8, f32),
}

pub(in crate::desktop::board) struct Group {
    start: Point,
    bounds: Rect,
    world: Rect,
    angle: f32,
    mode: Mode,
    originals: Vec<(usize, Mark)>,
    delta: Point,
}

fn handle(r: Rect, (dx, dy): (i8, i8)) -> Point {
    (
        r.x + (dx + 1) as f32 * r.w * 0.5,
        r.y + (dy + 1) as f32 * r.h * 0.5,
    )
}

fn projected(mark: &Mark, angle: f32) -> Rect {
    if angle == 0. {
        return mark.extent();
    }
    let mut r = Rect::new(0., 0., 0., 0.);
    let mut first = true;
    let mut add = |p| {
        let (x, y) = rotate(p, ORIGIN, -angle);
        let b = Rect::new(x, y, 0., 0.);
        r = if first { b } else { union(r, b) };
        first = false;
    };
    if mark.has_box_controls() {
        for p in mark.handles() {
            add(p)
        }
    } else if matches!(mark.tool, Tool::Text | Tool::Number) {
        let bounds = if mark.tool == Tool::Text {
            mark.text_rect()
        } else {
            mark.extent()
        };
        for corner in HANDLES.into_iter().step_by(2) {
            add(rotate(
                handle(bounds, corner),
                handle(bounds, (0, 0)),
                mark.angle,
            ))
        }
        return r;
    } else {
        for &p in &mark.points {
            add(p)
        }
    }
    let d = if mark.tool.filter() {
        0.
    } else {
        mark.stroke_width() * 0.5
    };
    Rect::new(r.x - d, r.y - d, r.w + 2. * d, r.h + 2. * d)
}

impl Group {
    pub(in crate::desktop::board) fn update(
        &mut self,
        edits: &mut [Edit],
        at: Point,
        r: Region,
        shift: bool,
    ) -> f32 {
        let mut turn = 0.;
        let mut scale = (1., 1.);
        let center = handle(self.bounds, (0, 0));
        let mut pivot = rotate(center, ORIGIN, self.angle);
        match self.mode {
            Mode::Move => {
                let clamp = |d: f32, min: f32, length: f32, origin: u32, span: u32| {
                    d.round().clamp(
                        (origin as f32 - min).ceil().min(0.),
                        ((origin + span) as f32 - min - length).floor().max(0.),
                    )
                };
                self.delta = (
                    clamp(at.0 - self.start.0, self.world.x, self.world.w, r.x, r.w),
                    clamp(at.1 - self.start.1, self.world.y, self.world.h, r.y, r.h),
                );
            }
            Mode::Turn => {
                let angle = |p: Point| (p.1 - pivot.1).atan2(p.0 - pivot.0);
                turn = angle(at) - angle(self.start);
                if shift {
                    let step = std::f32::consts::FRAC_PI_4;
                    turn = (turn / step).round() * step;
                }
            }
            Mode::Scale(dx, dy, min) => {
                let local = rotate(at, ORIGIN, -self.angle);
                let from = rotate(self.start, ORIGIN, -self.angle);
                let factor = |d: i8, movement: f32, size: f32| {
                    if d == 0 || size <= 0.01 {
                        return 1.;
                    }
                    ((size + d as f32 * movement).max(min.min(size)) / size).clamp(0.01, 128.)
                };
                scale = (
                    factor(dx, local.0 - from.0, self.bounds.w),
                    factor(dy, local.1 - from.1, self.bounds.h),
                );
                if self.originals.len() == 1
                    && (shift || matches!(self.originals[0].1.tool, Tool::Text | Tool::Number))
                {
                    let s = if (scale.0 - 1.).abs() > (scale.1 - 1.).abs() {
                        scale.0
                    } else {
                        scale.1
                    };
                    scale = (s, s);
                }
                pivot = rotate(handle(self.bounds, (-dx, -dy)), ORIGIN, self.angle);
            }
        }
        let transform = |p: Point| {
            if turn != 0. {
                return rotate(p, pivot, turn);
            }
            if scale == (1., 1.) {
                return (p.0 + self.delta.0, p.1 + self.delta.1);
            }
            let local = rotate(p, pivot, -self.angle);
            rotate(
                (
                    pivot.0 + (local.0 - pivot.0) * scale.0,
                    pivot.1 + (local.1 - pivot.1) * scale.1,
                ),
                pivot,
                self.angle,
            )
        };
        for (i, before) in &self.originals {
            let Edit::Mark(m) = &mut edits[*i] else {
                continue;
            };
            if before.has_box_controls() {
                let old = before.center();
                let new = transform(old);
                let (s, c) = (before.angle - self.angle).sin_cos();
                let sx = (scale.0 * c).hypot(scale.1 * s);
                let sy = (scale.0 * s).hypot(scale.1 * c);
                m.angle = before.angle + turn;
                for (p, &(x, y)) in m.points.iter_mut().zip(&before.points) {
                    *p = if scale == (1., 1.) {
                        (x + (new.0 - old.0), y + (new.1 - old.1))
                    } else {
                        (new.0 + (x - old.0) * sx, new.1 + (y - old.1) * sy)
                    };
                }
            } else {
                for (p, &original) in m.points.iter_mut().zip(&before.points) {
                    *p = transform(original);
                }
                if matches!(m.tool, Tool::Text | Tool::Number) {
                    m.angle = before.angle + turn;
                    m.width = (before.width * (scale.0 + scale.1) * 0.5).clamp(1., 64.);
                    if m.tool == Tool::Text {
                        let c = transform(handle(before.text_rect(), (0, 0)));
                        let r = m.text_rect();
                        m.points[0] = (c.0 - r.w * 0.5, c.1 - r.h * 0.5);
                    }
                }
            }
        }
        self.angle + turn
    }

    pub(in crate::desktop::board) fn restore(self, edits: &mut [Edit]) -> f32 {
        for (i, before) in self.originals {
            edits[i] = Edit::Mark(before)
        }
        self.angle
    }
}

impl Board {
    fn group_box(&self) -> Option<Rect> {
        // A single area or freehand stroke has the same corner rotation
        // and edge-resize targets as a group. All samples transform together.
        if self.focused.len() < 2
            && !self
                .focused_mark()
                .is_some_and(|(_, m)| m.transform_handles())
        {
            return None;
        }
        self.selected_marks()
            .map(|(_, m)| {
                let b = projected(m, self.group_angle);
                // Resize one shape about its actual opposite edge. The ink
                // overhang remains part of the movement clamp and groups.
                if self.focused.len() == 1 && m.has_box_controls() && !m.tool.filter() {
                    let d = m.stroke_width() * 0.5;
                    b.inset(d, d)
                } else {
                    b
                }
            })
            .reduce(union)
    }

    pub(in crate::desktop::board) fn in_group(&self, p: Point) -> bool {
        self.group_box()
            .is_some_and(|r| inside(r, rotate(p, ORIGIN, -self.group_angle)))
    }

    pub(super) fn group_mode(&self, at: Point, view: View) -> Option<Mode> {
        let r = self.group_box()?;
        let local = rotate(at, ORIGIN, -self.group_angle);
        let x = local.0;
        let y = local.1;
        let unit = 1. / view.scale.0;
        let side = |n: f32, low: f32, size: f32| {
            if n < low - 8. * unit || n > low + size + 8. * unit {
                return None;
            }
            if size < 1. * unit {
                return Some(0);
            }
            let grip = (9.6 * unit).min(size * 0.33);
            Some(if n <= low + grip {
                -1
            } else if n >= low + size - grip {
                1
            } else {
                0
            })
        };
        if let (Some(dx), Some(dy)) = (side(x, r.x, r.w), side(y, r.y, r.h)) {
            return Some(if (dx, dy) == (0, 0) {
                // A hollow box or highlight can contain another annotation.
                if self
                    .focused_mark()
                    .is_some_and(|(_, m)| m.has_box_controls() && !m.touches(at, 5. * unit))
                {
                    return None;
                }
                Mode::Move
            } else {
                Mode::Scale(dx, dy, 10. * unit)
            });
        }
        for c in HANDLES.into_iter().step_by(2) {
            let pt = handle(r, c);
            if (x - pt.0).hypot(y - pt.1) <= 26. * unit {
                return Some(Mode::Turn);
            }
        }
        None
    }

    pub(in crate::desktop::board) fn group_cursor(
        &self,
        view: View,
        pos: Point,
    ) -> Option<CursorIcon> {
        Some(match self.group_mode(view.pixel(pos), view)? {
            Mode::Move => CursorIcon::Move,
            Mode::Turn => CursorIcon::Grab,
            Mode::Scale(dx, dy, _) => {
                let angle = (dy as f32).atan2(dx as f32) + self.group_angle;
                match ((angle / std::f32::consts::FRAC_PI_4).round() as i32).rem_euclid(4) {
                    0 => CursorIcon::ResizeHorizontal,
                    1 => CursorIcon::ResizeNwse,
                    2 => CursorIcon::ResizeVertical,
                    _ => CursorIcon::ResizeNesw,
                }
            }
        })
    }

    pub(super) fn group(&self, start: Point, mode: Mode) -> Option<Group> {
        Some(Group {
            start,
            mode,
            bounds: self.group_box()?,
            world: self
                .selected_marks()
                .map(|(_, m)| m.extent())
                .reduce(union)?,
            angle: self.group_angle,
            originals: self.selected_marks().map(|(i, m)| (i, m.clone())).collect(),
            delta: (0., 0.),
        })
    }

    pub(in crate::desktop::board) fn commit_group(&mut self, group: Group) {
        if self.edits.len() >= MAX_EDITS {
            self.group_angle = group.restore(&mut self.edits);
        } else if group.mode == Mode::Move {
            if group.delta != (0., 0.) {
                self.record(Edit::Shift(self.focused.clone(), group.delta))
            }
        } else if group
            .originals
            .iter()
            .any(|(i, before)| matches!(&self.edits[*i],Edit::Mark(m) if m!=before))
        {
            self.record(Edit::Transform(group.originals));
        }
    }

    pub(super) fn draw_group(&self, view: View, p: &mut Painter<'_>) {
        let Some(r) = self.group_box() else { return };
        let pts = HANDLES.map(|dir| view.screen(rotate(handle(r, dir), ORIGIN, self.group_angle)));
        let mut path = Path::new();
        path.move_to(pts[0].0, pts[0].1);
        for i in [2, 4, 6, 0] {
            path.line_to(pts[i].0, pts[i].1);
        }
        p.stroke_path(&path, cpui::StrokeStyle::new(1.).dash(&[4., 3.], 0.), GREEN);
        let step = if self.focused.len() == 1 { 2 } else { 1 };
        for center in pts.into_iter().step_by(step) {
            dot(p, center, 5., GREEN);
            dot(p, center, 3.5, WHITE);
        }
    }
}
