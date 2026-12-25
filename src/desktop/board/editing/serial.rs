//! Number badges are stored as a center and, after customization, a pointer tip.
//! The default short pointer follows its badge. Extended tips stay pinned.
use super::*;

const HOME: f32 = 4. / 3.;
const RING: f32 = 1.7;
const MAX_TAIL: f32 = 64.;

fn distance((x, y): Point, (u, v): Point) -> f32 {
    (x - u).hypot(y - v)
}

fn project((x, y): Point, (u, v): Point, length: f32) -> Point {
    let dir = (v - y).atan2(u - x);
    (x + dir.cos() * length, y + dir.sin() * length)
}

impl Board {
    pub(in crate::desktop::board) fn next_serial(&self) -> u32 {
        self.marks()
            .filter(|m| m.tool == Tool::Number && m.type_style.kind == self.type_style.kind)
            .map(|m| m.type_style.value)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }
}

impl Mark {
    pub(in crate::desktop::board) fn emoji(&self) -> bool {
        self.tool == Tool::Number && self.type_style.kind == typography::Kind::Emoji
    }
    pub(in crate::desktop::board) fn boxed_badge(&self) -> bool {
        self.tool == Tool::Number && (self.style.no_tail || self.emoji())
    }

    fn rotate_handle(&self) -> Point {
        let c = self.center();
        rotate((c.0, c.1 - self.width * 4. * RING), c, self.angle)
    }

    pub(in crate::desktop::board) fn badge_tip(&self) -> Point {
        let c = self.center();
        if self.boxed_badge() {
            c
        } else if let Some(&tip) = self.points.get(1) {
            project(c, tip, distance(c, tip).max(HOME * self.width * 4.))
        } else {
            rotate((c.0, c.1 + HOME * self.width * 4.), c, self.angle)
        }
    }

    pub(in crate::desktop::board) fn badge_extent(&self) -> Rect {
        let (x, y) = self.center();
        let r = self.width * if self.emoji() { 4.8 } else { 4. };
        let (u, v) = self.badge_tip();
        union(
            Rect::new(x - r, y - r, 2. * r, 2. * r),
            Rect::new(u, v, 0., 0.),
        )
    }

    pub(in crate::desktop::board) fn number_hit(&self, pos: Point, tolerance: f32) -> bool {
        let c = self.center();
        let radius = self.width * 4.;
        if self.emoji() {
            let at = rotate(pos, c, -self.angle);
            return (at.0 - c.0).abs().max((at.1 - c.1).abs()) <= radius * 1.2 + tolerance;
        }
        if distance(c, pos) <= radius + tolerance {
            return true;
        }
        let tip = self.badge_tip();
        let length = distance(c, tip);
        if length == 0. {
            return false;
        }
        // The pointer tapers from the +/-10 degree gap to the tip.
        let dx = (tip.0 - c.0) / length;
        let dy = (tip.1 - c.1) / length;
        let x = pos.0 - c.0;
        let y = pos.1 - c.1;
        let along = x * dx + y * dy;
        let lateral = (y * dx - x * dy).abs();
        let (sin, cos) = 10f32.to_radians().sin_cos();
        let t = ((length - along) / (length - radius * cos)).clamp(0., 1.);
        along >= radius * cos - tolerance
            && along <= length + tolerance
            && lateral <= radius * sin * t + tolerance
    }

    fn tail_handle(&self) -> Point {
        let c = self.center();
        let tip = self.badge_tip();
        project(c, tip, distance(c, tip).max(self.width * 4. * RING))
    }

    pub(super) fn badge_handle(&self, at: Point, tolerance: f32) -> Option<usize> {
        if self.boxed_badge() {
            return None;
        }
        if distance(self.rotate_handle(), at) <= tolerance * 1.5 {
            return Some(2);
        }
        if distance(self.tail_handle(), at) <= tolerance * 1.5 {
            Some(0)
        } else if (distance(self.center(), at) - self.width * 4. * RING).abs() <= tolerance {
            Some(1)
        } else {
            None
        }
    }

    pub(super) fn place_badge(
        &mut self,
        before: &Mark,
        at: Point,
        from: Point,
        handle: Option<usize>,
        region: Region,
        shift: bool,
    ) {
        let c = before.center();
        let tip = before.badge_tip();
        let r = before.width * 4.;
        let length = distance(c, tip);
        let mut next = None;
        let mouse = region.clamp(at);
        match handle {
            Some(0) => {
                let d =
                    (length + distance(c, mouse) - distance(c, from)).clamp(HOME * r, MAX_TAIL * r);
                let pt = project(c, mouse, d);
                if distance(pt, rotate((c.0, c.1 + HOME * r), c, before.angle)) > 0.01 {
                    next = Some(pt);
                }
            }
            Some(1) => {
                self.width = (distance(c, mouse) / (RING * 4.)).clamp(1.5, 50.);
                if before.points.len() > 1 {
                    next = Some(project(c, tip, length * self.width / before.width));
                }
            }
            Some(_) => {
                let angle = |p: Point| (p.1 - c.1).atan2(p.0 - c.0);
                let mut a = before.angle + angle(mouse) - angle(from);
                if shift {
                    let step = std::f32::consts::FRAC_PI_4;
                    a = (a / step).round() * step
                }
                self.angle = a;
                if before.points.len() > 1 {
                    next = Some(if length > RING * r {
                        tip
                    } else {
                        rotate(tip, c, a - before.angle)
                    });
                }
            }
            None => {
                let pos =
                    region.clamp((c.0 + (at.0 - from.0).round(), c.1 + (at.1 - from.1).round()));
                self.points[0] = pos;
                if before.points.len() > 1 {
                    next = Some(
                        if !before.style.no_tail
                            && length > RING * r
                            && distance(pos, tip) > RING * r
                        {
                            tip
                        } else {
                            (tip.0 + pos.0 - c.0, tip.1 + pos.1 - c.1)
                        },
                    );
                }
            }
        }
        self.points.truncate(1);
        self.points.extend(next);
    }

    pub(super) fn badge_controls(&self, view: View, p: &mut Painter<'_>, single: bool) {
        let (x, y) = view.screen(self.center());
        let r = self.width * 4. * view.scale.0 * if self.boxed_badge() { 1. } else { RING };
        let mut path = Path::new();
        path.rounded_rect(
            Rect::new(x - r, y - r, r * 2., r * 2.),
            if self.boxed_badge() { 0. } else { r },
        );
        p.stroke_path(&path, cpui::StrokeStyle::new(1.).dash(&[4., 3.], 0.), GREEN);
        if single {
            let mut handle = |pt| {
                dot(p, view.screen(pt), 5., GREEN);
                dot(p, view.screen(pt), 3.5, WHITE);
            };
            if !self.boxed_badge() {
                handle(self.tail_handle());
                handle(self.rotate_handle());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn drawing_board() -> Board {
        let mut b = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(800, 600),
            },
            Action::Capture,
            false,
        )
        .unwrap();
        b.select(b.full());
        b
    }

    fn stroke(b: &mut Board, from: Point, to: Point) {
        let size = (800., 600.);
        let bar = Toolbar::new(b, size);
        let view = View::new(size, b.full(), false, bar.panel.h);
        b.begin(view, &bar, from);
        b.motion(view, to);
        assert!(b.finish(None).is_none());
    }

    #[test]
    fn serial_uses_max_visible_value_not_count_and_retracts_before_deleting() {
        let mut b = drawing_board();
        b.command(Tool::Number);
        for x in [100., 220., 340.] {
            stroke(&mut b, (x, 100.), (x, 120.));
        }
        let indices = b.active_marks().map(|(i, _)| i).collect::<Vec<_>>();
        assert_eq!(indices.len(), 3);
        b.record(Edit::Erase(vec![indices[1]]));
        assert_eq!(b.next_serial(), 4);
        b.focused = vec![indices[2]];
        let pos = b.focused_mark().unwrap().1.tail_handle();
        stroke(&mut b, pos, (340., 300.));
        let tip = b.focused_mark().unwrap().1.badge_tip();
        assert!(tip.1 > 200.);
        stroke(&mut b, (340., 120.), (360., 140.));
        assert!(distance(tip, b.focused_mark().unwrap().1.badge_tip()) < 0.001);
        b.delete_focused();
        assert_eq!(b.focused_mark().unwrap().1.points.len(), 1);
        b.delete_focused();
        assert_eq!(b.next_serial(), 2);
        b.undo(false);
        assert_eq!(b.next_serial(), 4);
    }

    #[test]
    fn single_filter_and_pen_accept_the_same_corner_rotation_as_a_group() {
        for tool in [Tool::Mosaic, Tool::Blur, Tool::Invert, Tool::Box, Tool::Pen] {
            let mut board = drawing_board();
            let mut mark = Mark {
                type_style: Default::default(),
                opacity: None,
                style: Default::default(),
                highlight: Default::default(),
                angle: 0.,
                tool,
                color: 0,
                width: 4.,
                ticks: Vec::new(),
                seed: 0,
                points: vec![(100., 100.), (240., 200.)],
                label: String::new(),
            };
            if tool == Tool::Pen {
                mark.points.insert(1, (170., 110.));
            }
            let index = board.edits.len();
            board.record(Edit::Mark(mark.clone()));
            board.focused = vec![index];
            let view = View::new((800., 600.), board.full(), false, 42.);
            assert!(matches!(
                board.group_cursor(view, (254., 86.)),
                Some(CursorIcon::Grab)
            ));
            let mut group = board.group((254., 86.), Mode::Turn).unwrap();
            let region = board.full();
            board.group_angle = group.update(&mut board.edits, (234., 234.), region, true);
            assert!((board.group_angle - std::f32::consts::FRAC_PI_2).abs() < 0.001);
            board.commit_group(group);
            assert_ne!(board.marks().next(), Some(&mark));
            board.undo(false);
            assert_eq!(board.marks().next(), Some(&mark));
        }
    }

    #[test]
    fn shift_replaces_only_the_latest_straight_segment() {
        let mut b = drawing_board();
        b.command(Tool::Pen);
        stroke(&mut b, (100., 120.), (150., 160.));
        let mut pen = b.marks().next().unwrap().clone();
        let mut shift = false;
        for (pt, state) in [
            ((200., 162.), true),
            ((240., 158.), true),
            ((250., 177.), false),
            ((248., 280.), true),
        ] {
            pen.draw_to(pt, 4096, state, &mut shift, b.full());
        }
        assert_eq!(
            pen.points,
            [
                (100., 120.),
                (150., 160.),
                (240., 160.),
                (250., 177.),
                (250., 280.)
            ]
        );
    }
}
