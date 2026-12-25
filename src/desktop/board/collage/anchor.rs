//! Point selection belongs to a single annotation, never to the layout cells.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    index: usize,
    seed: u32,
    count: usize,
}

impl Owner {
    fn new(index: usize, mark: &Mark) -> Self {
        Self {
            index,
            seed: mark.seed,
            count: mark.points.len(),
        }
    }
}

#[derive(Clone, Copy)]
enum Gesture {
    Move,
    Marquee(Point),
}

#[derive(Default)]
pub(super) struct Anchors {
    enabled: bool,
    owner: Option<Owner>,
    selected: Vec<usize>,
    gesture: Option<Gesture>,
    click: Option<(Owner, usize, Point, Instant)>,
}

fn target(b: &Board) -> Option<(Owner, &Mark)> {
    let (index, mark) = b.focused_mark()?;
    mark.collage_anchors()
        .then(|| (Owner::new(index, mark), mark))
}

fn nearest(mark: &Mark, view: View, pt: Point, mut distance: f32) -> Option<usize> {
    let mut found = None;
    let pivot = mark.center();
    for (i, &point) in mark.points.iter().enumerate() {
        let (x, y) = view.screen(editing::rotate(point, pivot, mark.angle));
        let d = (x - pt.0).hypot(y - pt.1);
        if d <= distance {
            distance = d;
            found = Some(i);
        }
    }
    found
}

fn between(a: Point, b: Point) -> Rect {
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

impl Anchors {
    fn sync_owner(&mut self, owner: Option<Owner>) {
        if self.owner != owner {
            self.owner = owner;
            self.selected.clear();
            // The first press may have selected this shape through
            // Board::begin_annotation after the anchor pass returned.
            self.click = self.click.filter(|(id, ..)| Some(*id) == owner);
        }
    }

    fn corner_press(&mut self, b: &mut Board, view: View, pt: Point, now: Instant) -> bool {
        let previous = self.click.take();
        if b.palette
            || b.text.is_some()
            || matches!(b.tool, Tool::Eraser | Tool::Patina | Tool::Crop)
            || !b
                .edits
                .iter()
                .any(|e| matches!(e, Edit::Mark(m) if m.custom()))
        {
            return false;
        }
        let corner = |(index, mark): (usize, &Mark)| {
            if !mark.custom() || mark.points.len() < 3 {
                return None;
            }
            nearest(mark, view, pt, 8.).map(|i| (Owner::new(index, mark), i))
        };
        // AnnotHost::annotDown tries the selected shape first, then the
        // topmost actual hit. A different shape covering a knot blocks it.
        let hit = b.focused_mark().and_then(corner).or_else(|| {
            let at = view.pixel(pt);
            b.active_marks()
                .rev()
                .find(|(_, m)| m.touches(at, 5. / view.scale.0))
                .and_then(corner)
        });
        let Some((owner, i)) = hit else {
            return false;
        };
        if previous.is_some_and(|(previous, index, at, time)| {
            previous == owner && index == i && double_press(now.duration_since(time), at, pt)
        }) && let Some(Edit::Mark(mark)) = b.edits.get_mut(owner.index)
        {
            let before = mark.clone();
            mark.toggle_custom_corner(i);
            b.change(owner.index, before);
            return true;
        }
        self.click = Some((owner, i, pt, now));
        false
    }

    pub(super) fn set(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        self.selected.clear();
        self.click = None;
    }

    pub(super) fn hit(&self, b: &Board, view: View, pt: Point) -> bool {
        if !self.enabled || b.text.is_some() || b.palette || !b.group_sizes.is_empty() {
            return false;
        }
        let Some((_, mark)) = target(b) else {
            return false;
        };
        // ShapeArrow::bounds includes the shaft width. ImageEditAnnotHost
        // adds a further 24 logical pixels for starting a marquee in space.
        let (a, z) = mark.bounds();
        let (lo, hi) = (view.screen(a), view.screen(z));
        let pad = 24.
            + if mark.custom() {
                0.5 * mark.stroke_width() * view.scale.0
            } else {
                (2.5 * mark.stroke_width() * view.scale.0).max(8.)
            };
        pt.0 >= lo.0 - pad && pt.0 <= hi.0 + pad && pt.1 >= lo.1 - pad && pt.1 <= hi.1 + pad
    }

    fn begin(&mut self, b: &mut Board, view: View, pt: Point, handle: Option<usize>) {
        let Some((index, before)) = b.snapshot() else {
            return;
        };
        let press = editing::rotate(view.pixel(pt), before.center(), -before.angle);
        self.owner = Some(Owner::new(index, &before));
        self.gesture = Some(if let Some(i) = handle {
            if !self.selected.contains(&i) {
                self.selected.clear();
                self.selected.push(i);
            }
            Gesture::Move
        } else {
            self.selected.clear();
            Gesture::Marquee(press)
        });
        // Keep capture and the rollback snapshot in the ordinary board drag.
        // Deactivation, Escape and layout changes can then cancel it normally.
        b.drag = Some(Drag::Annotation(index, before, press, None));
        b.last_click = None;
        b.last_text_click = None;
    }

    fn update(&mut self, b: &mut Board, view: View, pt: Point) {
        let Some(Drag::Annotation(index, before, press, None)) = b.drag.as_ref() else {
            return;
        };
        let pivot = before.center();
        let at = editing::rotate(view.pixel(pt), pivot, -before.angle);
        if let Some(Gesture::Marquee(end)) = &mut self.gesture {
            *end = at;
            return;
        }
        let index = *index;
        let Some(Edit::Mark(mark)) = b.edits.get_mut(index) else {
            return;
        };
        // All selected points follow the same delta from mouse-down. Do
        // not rotate the other bends or collapse collinear points on release.
        let delta = (at.0 - press.0, at.1 - press.1);
        if delta.0.hypot(delta.1) * view.scale.0 > 5. {
            self.click = None;
        }
        mark.style = before.style;
        if before.angle != 0. {
            mark.points.clone_from(&before.points);
        }
        for &i in &self.selected {
            let (x, y) = before.points[i];
            mark.points[i] = (x + delta.0, y + delta.1);
        }
        if before.angle != 0. {
            // Moving an extreme point can change the local bounding box.
            // Compensate for the new pivot so untouched knots stay in place.
            let next = mark.center();
            let (x, y) = editing::rotate(next, pivot, before.angle);
            for point in &mut mark.points {
                point.0 += x - next.0;
                point.1 += y - next.1;
            }
        }
        if !before.custom() && self.selected.contains(&0) {
            let (origin, destination) = (before.points[0], mark.points[0]);
            b.pin_link(index, destination, origin, view);
        }
        b.sync_links();
    }

    fn finish(&mut self, b: &mut Board, view: View) {
        let gesture = self.gesture.take();
        let Some(Drag::Annotation(index, before, press, None)) = b.drag.take() else {
            return;
        };
        match gesture {
            Some(Gesture::Move) => b.change(index, before),
            Some(Gesture::Marquee(end)) => {
                let area = between(view.screen(press), view.screen(end));
                if area.w > 2. || area.h > 2. {
                    for (i, &point) in before.points.iter().enumerate() {
                        let (x, y) = view.screen(point);
                        if x >= area.x && x <= area.right() && y >= area.y && y <= area.bottom() {
                            self.selected.push(i);
                        }
                    }
                }
            }
            None => (),
        }
    }

    pub(super) fn input(
        &mut self,
        b: &mut Board,
        view: View,
        ui: &mut Ui<'_>,
        pointer: Option<Point>,
    ) -> bool {
        let owner = target(b).map(|(owner, _)| owner);
        let input = ui.input();
        let cancel = input.cancel || input.secondary || input.keys.contains(&Key::Escape);
        let released = input.released || !input.down;
        if self.gesture.is_some() {
            if !matches!(&b.drag, Some(Drag::Annotation(i, m, _, None))
                if self.owner == Some(Owner::new(*i, m)))
            {
                self.gesture = None;
                self.selected.clear();
            } else if cancel || !self.enabled || self.owner != owner {
                if self.owner.is_some_and(
                    |id| matches!(b.edits.get(id.index), Some(Edit::Mark(m)) if m.seed == id.seed),
                ) {
                    b.cancel_drag();
                } else {
                    b.drag = None;
                }
                self.gesture = None;
                self.selected.clear();
                ui.request_repaint();
                return true;
            }
        }
        self.sync_owner(owner);
        if self.gesture.is_none() {
            if b.drag.is_some() || cancel || input.command || input.shift {
                if input.pressed || input.cancel {
                    self.click = None;
                }
                return false;
            }
            let Some(pt) = pointer else {
                if input.pressed {
                    self.click = None;
                }
                return false;
            };
            if input.pressed && self.corner_press(b, view, pt, Instant::now()) {
                ui.request_repaint();
                return true;
            }
            let Some((owner, mark)) = target(b) else {
                return false;
            };
            if !self.hit(b, view, pt) {
                return false;
            }
            let handle = nearest(mark, view, pt, 7.);
            // An adjacent annotation can overlap the selected arrow's padded
            // bounds. A real hit still selects it instead of boxing empty space.
            if input.pressed
                && handle.is_none()
                && b.active_marks()
                    .rev()
                    .find(|(_, m)| m.touches(view.pixel(pt), 5. / view.scale.0))
                    .is_some_and(|(i, _)| i != owner.index)
            {
                return false;
            }
            if !input.pressed {
                if input.down
                    || input.released
                    || input.scroll != 0.
                    || !input.keys.is_empty()
                    || !input.shortcuts.is_empty()
                    || !input.text.is_empty()
                {
                    return false;
                }
                ui.set_cursor(if handle.is_some() {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Crosshair
                });
                return true;
            }
            self.begin(b, view, pt, handle);
        }
        ui.set_cursor(match self.gesture {
            Some(Gesture::Move) => CursorIcon::Pointer,
            _ => CursorIcon::Crosshair,
        });
        if let Some(pt) = pointer {
            self.update(b, view, pt);
        }
        if released {
            self.finish(b, view);
        }
        ui.request_repaint();
        true
    }

    pub(super) fn draw(&self, b: &Board, view: View, p: &mut cpui::Painter<'_>) {
        let Some((owner, mark)) = target(b) else {
            return;
        };
        if !self.enabled || self.owner != Some(owner) || b.text.is_some() {
            return;
        }
        let pivot = mark.center();
        let screen = |point| view.screen(editing::rotate(point, pivot, mark.angle));
        for &i in &self.selected {
            let (x, y) = screen(mark.points[i]);
            let mut ring = Path::new();
            ring.rounded_rect(Rect::new(x - 7., y - 7., 14., 14.), 7.);
            p.stroke_path(&ring, cpui::StrokeStyle::new(2.), Color::hex(0x2e9eff));
        }
        if let (Some(Gesture::Marquee(end)), Some(Drag::Annotation(_, _, start, None))) =
            (self.gesture, &b.drag)
        {
            let mut path = Path::new();
            let corners = [*start, (end.0, start.1), end, (start.0, end.1)].map(screen);
            path.move_to(corners[0].0, corners[0].1);
            for &(x, y) in &corners[1..] {
                path.line_to(x, y);
            }
            path.close();
            p.stroke_path(
                &path,
                cpui::StrokeStyle::new(1.).dash(&[4., 3.], 0.),
                Color::hex(0x34c759),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> (Board, View) {
        let source = Bitmap::from_rgba(128, 128, vec![0u8; 128 * 128 * 4]).unwrap();
        let mut b = Board::from_recall(source);
        b.embedded = true;
        b.edits.push(Edit::Mark(Mark {
            tool: Tool::Arrow,
            points: vec![(20., 20.), (40., 20.), (85., 55.)],
            seed: 1,
            width: 1.,
            color: 0,
            opacity: None,
            angle: 0.,
            ticks: vec![],
            type_style: Default::default(),
            style: Default::default(),
            highlight: Default::default(),
            label: String::new(),
        }));
        b.focused.push(0);
        let view = View {
            bounds: Rect::new(4., 8., 256., 256.),
            scale: (2., 2.),
        };
        (b, view)
    }

    #[test]
    fn first_click_selecting_a_custom_shape_counts_toward_the_double_click() {
        let (mut b, view) = example();
        b.focused.clear();
        b.tool = Tool::Move;
        let Edit::Mark(m) = &mut b.edits[0] else {
            panic!()
        };
        m.tool = Tool::Box;
        m.style.geometry.form = Some(geometry::Control::Custom);
        m.ticks = vec![1, 1];
        let pt = view.screen(m.points[1]);
        let now = Instant::now();
        let mut anchors = Anchors::default();
        assert!(!anchors.corner_press(&mut b, view, pt, now));
        assert!(b.begin_annotation(view.pixel(pt), view));
        b.finish(None);
        anchors.sync_owner(target(&b).map(|(owner, _)| owner));
        assert!(anchors.corner_press(&mut b, view, pt, now));
        assert_eq!(b.focused_mark().unwrap().1.ticks, [0, 0]);
        assert_eq!(b.edits.len(), 2);
        b.undo(false);
        assert_eq!(b.marks().next().unwrap().ticks, [1, 1]);
    }

    #[test]
    fn unselected_custom_corners_are_not_hit_through_a_covering_mark() {
        let (mut b, view) = example();
        b.focused.clear();
        b.tool = Tool::Move;
        let Edit::Mark(m) = &mut b.edits[0] else {
            panic!()
        };
        let mut cover = m.clone();
        cover.tool = Tool::Box;
        cover.style.fill = true;
        cover.points = vec![(30., 10.), (50., 30.)];
        m.tool = Tool::Box;
        m.style.geometry.form = Some(geometry::Control::Custom);
        let pt = view.screen(m.points[1]);
        b.edits.push(Edit::Mark(cover));
        let mut anchors = Anchors::default();
        assert!(!anchors.corner_press(&mut b, view, pt, Instant::now()));
        assert!(anchors.click.is_none());
    }

    #[test]
    fn anchor_mode_leaves_distant_cells_and_other_shapes_alone() {
        let (mut b, view) = example();
        let mut anchors = Anchors::default();
        let pt = view.screen((20., 20.));
        assert!(!anchors.hit(&b, view, pt));
        anchors.set(true);
        assert!(anchors.hit(&b, view, (pt.0 - 32., pt.1)));
        assert!(!anchors.hit(&b, view, (pt.0 - 33., pt.1)));
        let Edit::Mark(m) = &mut b.edits[0] else {
            panic!()
        };
        m.style.geometry.form = Some(geometry::Control::Fun);
        assert!(!m.collage_anchors());
        m.style.geometry.form = Some(geometry::Control::Straight);
        assert!(!m.collage_anchors());
        m.tool = Tool::Line;
        m.points.truncate(2);
        m.style.geometry.form = None;
        assert!(m.collage_anchors());
        b.focused.push(1);
        assert!(!anchors.hit(&b, view, pt));
    }

    #[test]
    fn marquee_then_drag_preserves_unselected_points_in_one_undo_step() {
        let (mut b, view) = example();
        let mut anchors = Anchors::default();
        anchors.set(true);
        let before = b.focused_mark().unwrap().1.points.clone();
        anchors.begin(&mut b, view, view.screen((45., 25.)), None);
        anchors.update(&mut b, view, view.screen((15., 15.)));
        anchors.finish(&mut b, view);
        assert_eq!(anchors.selected, [0, 1]);
        assert_eq!(b.edits.len(), 1);
        anchors.begin(&mut b, view, view.screen((40., 20.)), Some(1));
        anchors.update(&mut b, view, view.screen((46., 26.)));
        anchors.update(&mut b, view, view.screen((47., 29.)));
        anchors.finish(&mut b, view);
        let after = [(27., 29.), (47., 29.), (85., 55.)];
        assert_eq!(b.focused_mark().unwrap().1.points, after);
        assert_eq!(b.edits.len(), 2);
        b.undo(false);
        assert_eq!(b.marks().next().unwrap().points, before);
        b.undo(true);
        assert_eq!(b.marks().next().unwrap().points, after);
        anchors.set(false);
        assert!(anchors.selected.is_empty());
    }
}
