//! Point-by-point construction shared by arrows, dimensions and custom shapes.
//! The hover segment never enters export, rubber-band selection or history.
use super::*;

#[derive(Clone)]
struct Draft {
    mark: Mark,
    // Outgoing segment flags are stored with their start. The last point
    // has no outgoing segment until the next click or explicit closure.
    tail_break: bool,
}

impl Draft {
    fn append(&mut self, pt: Point, straight: bool, close: bool) {
        self.mark
            .ticks
            .push(u32::from(straight) | (u32::from(self.tail_break) << 1));
        self.tail_break = false;
        if !close {
            self.mark.points.push(pt);
        }
    }

    fn remove(&mut self, index: usize) {
        self.mark.points.remove(index);
        if index == self.mark.ticks.len() {
            self.tail_break = self.mark.ticks.pop().is_some_and(|v| v & 2 != 0);
        } else {
            self.mark.ticks.remove(index);
        }
    }

    fn nearby(&self, view: View, pt: Point, radius: f32) -> Option<usize> {
        self.mark
            .points
            .iter()
            .enumerate()
            .map(|(i, &p)| (i, distance(view.screen(p), pt)))
            .filter(|&(_, d)| d <= radius)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}

fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

struct Handle {
    index: usize,
    origin: Point,
    press: Point,
    dragged: bool,
}

#[derive(Default)]
pub(super) struct Trace {
    draft: Option<Draft>,
    steps: std::collections::VecDeque<Draft>,
    preview: Option<(Point, bool, bool)>,
    handle: Option<Handle>,
    last: Option<(Instant, Point)>,
    limit: usize,
    width: f32,
    scale: f32,
}

impl Trace {
    pub(super) fn arrow(mut mark: Mark, budget: usize) -> Self {
        mark.points.truncate(1);
        mark.ticks.clear();
        let two =
            mark.tool == Tool::Line || mark.style.geometry.form == Some(geometry::Control::Fun);
        Self {
            draft: Some(Draft {
                mark,
                tail_break: false,
            }),
            limit: if two { 2 } else { budget.min(4096) },
            ..Self::default()
        }
    }

    pub(super) fn active(&self) -> bool {
        self.draft.is_some()
    }

    fn remember(&mut self) {
        if let Some(d) = &self.draft {
            if self.steps.len() >= 64 {
                self.steps.pop_front();
            }
            self.steps.push_back(d.clone());
        }
    }

    pub(super) fn undo(&mut self) {
        self.draft = self.steps.pop_back();
        self.preview = None;
        self.handle = None;
        self.last = None;
    }

    // Keep native line width stable while zooming. A deliberate slider
    // change, even during a drag, uses the current zoom for the new value.
    pub(super) fn sync(&mut self, b: &Board, scale: f32) {
        let Some(d) = self.draft.as_mut() else {
            return;
        };
        if !d.mark.custom()
            || b.tool != Tool::Box
            || b.style.geometry.form != Some(geometry::Control::Custom)
        {
            return;
        }
        if self.width != b.width {
            self.width = b.width;
            self.scale = scale;
        }
        let tone = b.current_tone();
        d.mark.style = b.style;
        d.mark.color = tone.rgb;
        d.mark.opacity = Some(tone.alpha());
        d.mark.width = (self.width / self.scale).clamp(1., 64.);
    }

    pub(super) fn finish(&mut self, b: &mut Board, close: bool) {
        self.sync(b, self.scale);
        if let Some(mut d) = self.draft.take()
            && d.mark.points.len() >= if d.mark.custom() { 3 } else { 2 }
        {
            if close && d.mark.custom() {
                d.append(d.mark.points[0], false, true);
            }
            b.record(Edit::Mark(d.mark));
        }
        *self = Self::default();
    }

    fn start(&mut self, b: &mut Board, view: View, pos: Point) {
        let used = b.marks().map(|m| m.points.len()).sum::<usize>();
        self.limit = MAX_VERTICES.saturating_sub(used).min(4096);
        if b.edits.len() >= MAX_EDITS || self.limit < 3 {
            return;
        }
        b.focused.clear();
        b.group_angle = 0.;
        self.width = b.width;
        self.scale = view.scale.0;
        let tone = b.current_tone();
        self.draft = Some(Draft {
            mark: Mark {
                style: b.style,
                type_style: b.type_style,
                highlight: b.highlight_style,
                angle: 0.,
                tool: Tool::Box,
                color: tone.rgb,
                opacity: Some(tone.alpha()),
                width: (b.width / view.scale.0).clamp(1., 64.),
                ticks: Vec::new(),
                seed: mosaic::next_seed(),
                points: vec![view.pixel(pos)],
                label: String::new(),
            },
            tail_break: false,
        });
        self.last = Some((Instant::now(), pos));
    }

    fn move_handle(&mut self, b: &mut Board, view: View, point: Option<Point>, released: bool) {
        let Some(mut h) = self.handle.take() else {
            return;
        };
        if let Some(pt) = point {
            if !h.dragged && distance(pt, h.press) >= 3. {
                self.remember();
                h.dragged = true;
                self.last = None;
            }
            if h.dragged {
                let p = view.pixel(pt);
                let from = view.pixel(h.press);
                let points = &mut self.draft.as_mut().unwrap().mark.points;
                let next = b
                    .selected
                    .unwrap_or_else(|| b.full())
                    .clamp((h.origin.0 + p.0 - from.0, h.origin.1 + p.1 - from.1));
                if !points.iter().enumerate().any(|(i, &other)| {
                    i != h.index && distance(view.screen(next), view.screen(other)) < 1.5
                }) {
                    points[h.index] = next;
                }
            }
        }
        if !released {
            self.handle = Some(h);
        } else if !h.dragged
            && h.index == 0
            && point.is_some()
            && self
                .draft
                .as_ref()
                .is_some_and(|d| d.mark.custom() && d.mark.points.len() >= 3)
        {
            self.finish(b, true);
        }
    }

    fn point(
        &mut self,
        b: &mut Board,
        view: View,
        pt: Point,
        pressed: bool,
        released: bool,
        straight: bool,
    ) -> CursorIcon {
        let d = self.draft.as_ref().unwrap();
        let len = d.mark.points.len();
        let start = d.mark.points[0];
        let custom = d.mark.custom();
        let closing = custom && len >= 2 && distance(view.screen(start), pt) <= 12.;
        let hit = d
            .nearby(view, pt, if self.limit == 2 { 3. } else { 9. })
            .or_else(|| closing.then_some(0));
        self.preview = None;
        if pressed {
            let now = Instant::now();
            let double = self
                .last
                .take()
                .is_some_and(|(t, p)| double_press(now.duration_since(t), p, pt));
            self.last = Some((now, pt));
            if let Some(i) = hit {
                if double && i > 0 {
                    self.last = None;
                    self.remember();
                    let draft = self.draft.as_mut().unwrap();
                    if let Some(flags) = draft.mark.ticks.get_mut(i) {
                        *flags ^= 2;
                    } else {
                        draft.tail_break = !draft.tail_break;
                    }
                } else {
                    self.handle = Some(Handle {
                        index: i,
                        origin: d.mark.points[i],
                        press: pt,
                        dragged: false,
                    });
                    if released {
                        self.move_handle(b, view, Some(pt), true);
                    }
                }
            } else if len < self.limit {
                self.remember();
                self.draft
                    .as_mut()
                    .unwrap()
                    .append(view.pixel(pt), straight, false);
                if !custom && len + 1 == self.limit {
                    self.finish(b, false);
                }
            }
        } else if custom && hit == Some(0) && len >= 3 {
            self.preview = Some((start, false, true));
        } else if hit.is_none() && len < self.limit {
            self.preview = Some((view.pixel(pt), straight, false));
        }
        if hit.is_some() {
            CursorIcon::Move
        } else {
            CursorIcon::Crosshair
        }
    }

    pub(super) fn input(
        &mut self,
        b: &mut Board,
        view: View,
        ui: &mut Ui<'_>,
        pointer: Option<Point>,
        keys: bool,
    ) -> bool {
        let drawing_arrow = self.draft.as_ref().is_some_and(|d| !d.mark.custom());
        if !drawing_arrow
            && (b.tool != Tool::Box || b.style.geometry.form != Some(geometry::Control::Custom))
        {
            if self.active() {
                self.finish(b, false);
            }
            return false;
        }
        if b.drag.is_some() || b.palette {
            return false;
        }
        let input = ui.input();
        let pressed = input.pressed;
        let released = input.released || !input.down;
        let straight = input.shift;
        self.sync(b, view.scale.0);
        if let Some(d) = &mut self.draft {
            if keys && input.keys.contains(&Key::Escape) {
                *self = Self::default();
            } else if input.secondary || keys && input.keys.contains(&Key::Enter) {
                self.finish(b, false);
            } else if keys && input.keys.contains(&Key::Undo) {
                self.undo();
            } else if keys
                && (input.keys.contains(&Key::Delete) || input.keys.contains(&Key::Backspace))
            {
                if d.mark.points.len() > 1 {
                    let i = pointer
                        .and_then(|pt| d.nearby(view, pt, 9.))
                        .unwrap_or(d.mark.points.len() - 1);
                    self.remember();
                    self.draft.as_mut().unwrap().remove(i);
                    self.handle = None;
                    self.last = None;
                    self.preview = None;
                }
            } else if input.cancel {
                if self.handle.as_ref().is_some_and(|h| h.dragged) {
                    self.undo();
                }
                self.handle = None;
                self.preview = None;
            } else if self.handle.is_some() {
                self.move_handle(b, view, pointer, released);
                ui.set_cursor(CursorIcon::Move);
            } else if let Some(pt) = pointer {
                let cursor = self.point(b, view, pt, pressed, released, straight);
                ui.set_cursor(cursor);
                return true;
            } else {
                self.preview = None;
                return false;
            }
        } else {
            let Some(pt) = pointer else {
                return false;
            };
            if !pressed
                || b.group_cursor(view, pt).is_some()
                || b.marks()
                    .any(|m| m.touches(view.pixel(pt), 5. / view.scale.0))
            {
                return false;
            }
            self.start(b, view, pt);
        }
        ui.request_repaint();
        true
    }

    pub(super) fn draw(&self, view: View, p: &mut Painter<'_>) {
        let Some(d) = &self.draft else {
            return;
        };
        let mut sample = d.clone();
        if let Some((pos, straight, closed)) = self.preview {
            sample.append(pos, straight, closed);
        }
        if sample.mark.points.len() > 1 {
            sample.mark.style.fill = false;
            sample.mark.draw(view, p);
        }
        for &point in &d.mark.points {
            let at = view.screen(point);
            dot(p, at, 5., Color::hex(0).alpha(64. / 255.));
            dot(p, at, 4.75, Color::hex(0xffffff));
            dot(p, at, 3.25, Color::hex(0x34c759));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scene() -> (Board, View) {
        let mut b =
            Board::from_recall(Bitmap::from_rgba(128, 128, vec![0; 128 * 128 * 4]).unwrap());
        b.embedded = true;
        b.command(Tool::Box);
        b.command(Tool::Shape(geometry::Control::Custom));
        assert_eq!(b.style.geometry.form, Some(geometry::Control::Custom));
        let v = View {
            bounds: Rect::new(0., 0., 128., 128.),
            scale: (1., 1.),
        };
        (b, v)
    }
    #[test]
    fn closing_snaps_without_duplicating_start_and_open_paths_keep_the_gap() {
        for closed in [true, false] {
            let (mut b, v) = scene();
            let mut t = Trace::default();
            t.start(&mut b, v, (10., 10.));
            t.point(&mut b, v, (110., 10.), true, true, true);
            t.point(&mut b, v, (110., 110.), true, true, true);
            t.point(&mut b, v, (14., 12.), false, false, false);
            assert!(b.marks().next().is_none());
            if closed {
                t.point(&mut b, v, (14., 12.), true, true, false);
            } else {
                t.finish(&mut b, false);
            }
            assert!(!t.active());
            let m = b.marks().next().unwrap();
            assert!(m.custom());
            assert_eq!(m.points.len(), 3);
            assert_eq!(m.ticks.len(), if closed { 3 } else { 2 });
            let mut last = None;
            m.path(|_, p| last = Some(p));
            let expected = if closed { m.points[0] } else { m.points[2] };
            assert!(distance(last.unwrap(), expected) < 0.001);
        }
    }

    #[test]
    fn width_follows_slider_during_construction_but_not_zoom() {
        let (mut b, v) = scene();
        let mut t = Trace::default();
        t.start(&mut b, v, (10., 10.));
        b.width = if b.width == 8. { 12. } else { 8. };
        t.sync(&b, 2.);
        t.sync(&b, 1.);
        assert_eq!(t.draft.unwrap().mark.width, b.width * 0.5);
    }

    #[test]
    fn undo_restores_removed_knot_and_discard_does_not_commit_two_points() {
        let (mut b, v) = scene();
        let mut t = Trace::default();
        t.start(&mut b, v, (10., 10.));
        t.point(&mut b, v, (80., 10.), true, true, true);
        t.point(&mut b, v, (110., 110.), true, true, false);
        t.remember();
        t.draft.as_mut().unwrap().remove(1);
        t.undo();
        assert_eq!(t.draft.as_ref().unwrap().mark.ticks, [1, 0]);
        t.undo();
        t.finish(&mut b, false);
        assert!(b.marks().next().is_none());
        b.command(Tool::Shape(geometry::Control::Diamond));
        assert_eq!(b.style.geometry.form, Some(geometry::Control::Diamond));
        b.command(Tool::Star);
        assert!(b.geometry.popup.is_none());
        assert_eq!(b.style.geometry.form, None);
    }
}
