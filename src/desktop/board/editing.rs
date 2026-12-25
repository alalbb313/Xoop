//! Annotation selection and edits. The render list retains its original
//! paint order. A gesture contributes a single reversible change at release.
use super::*;
mod serial;

const GREEN: Color = Color::hex(0x34c759);

const KEYS: &[(char, Tool)] = &[
    ('`', Tool::Cursor),
    ('1', Tool::Box),
    ('2', Tool::Arrow),
    ('3', Tool::Line),
    ('4', Tool::Pen),
    ('5', Tool::Text),
    ('6', Tool::Number),
    ('7', Tool::Mosaic),
    ('8', Tool::Patina),
    ('9', Tool::Watermark),
    ('0', Tool::Highlight),
    ('-', Tool::Eraser),
    ('w', Tool::Ocr),
    ('q', Tool::Qr),
    ('f', Tool::Translate),
];

impl Tool {
    pub(super) fn shortcut_hint(self) -> Option<&'static str> {
        match self {
            Self::Cursor | Self::Through => Some("`"),
            Self::Box => Some("1"),
            Self::Arrow => Some("2"),
            Self::Line => Some("3"),
            Self::Pen => Some("4"),
            Self::Text => Some("5"),
            Self::Number => Some("6"),
            Self::Mosaic => Some("7"),
            Self::Patina => Some("8"),
            Self::Watermark => Some("9"),
            Self::Highlight => Some("0"),
            Self::Eraser => Some("-"),
            Self::Ocr => Some("W"),
            Self::Qr => Some("Q"),
            Self::Translate => Some("F"),
            Self::Undo => Some("Ctrl+Z"),
            Self::Save => Some("Ctrl+S"),
            Self::Cancel => Some("Esc"),
            Self::Copy => Some("Ctrl+C"),
            _ => None,
        }
    }

    pub(super) fn shortcut(input: &cpui::Input) -> Option<Self> {
        let key = input
            .shortcuts
            .iter()
            .find_map(|s| match s.key {
                cpui::KeyCode::Char(ch) if s.mods == cpui::Mods::default() => Some(ch),
                _ => None,
            })
            .or_else(|| {
                if input.shortcuts.is_empty()
                    && !input.shift
                    && !input.command
                    && input.text.len() == 1
                {
                    input.text.chars().next()
                } else {
                    None
                }
            })?;
        KEYS.iter()
            .find(|(k, _)| *k == key.to_ascii_lowercase())
            .map(|(_, t)| *t)
    }
}

#[cfg(windows)]
fn alt_held() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_MENU};
    // Read only the modifier state of this pointer press.
    unsafe { GetKeyState(VK_MENU as i32) < 0 }
}

#[cfg(not(windows))]
fn alt_held() -> bool {
    crate::desktop::key_down(0x12)
}

pub(super) fn snapped(tool: Tool, origin: Point, end: Point, region: Region) -> Point {
    let (x, y) = origin;
    let (dx, dy) = (end.0 - x, end.1 - y);
    let extent = |d: f32, low: u32, length: u32, center: f32| {
        if d < 0. {
            center - low as f32
        } else {
            (low + length) as f32 - center
        }
    };
    if tool.slot() == Tool::Arrow {
        if dy.abs() <= dx.abs() * 0.41421356 {
            return (end.0, y);
        }
        if dx.abs() <= dy.abs() * 0.41421356 {
            return (x, end.1);
        }
    }
    let side = dx
        .abs()
        .max(dy.abs())
        .min(extent(dx, region.x, region.w, x))
        .min(extent(dy, region.y, region.h, y))
        .max(0.);
    (x + dx.signum() * side, y + dy.signum() * side)
}

pub(super) fn rotate(p: Point, origin: Point, angle: f32) -> Point {
    if angle == 0. {
        return p;
    }
    let (sin, cos) = angle.sin_cos();
    let (x, y) = (p.0 - origin.0, p.1 - origin.1);
    (origin.0 + x * cos - y * sin, origin.1 + x * sin + y * cos)
}

impl Mark {
    // The image editor treats dimensions as two-ended annotation arrows.
    // A straight line and a decorative arrow have no editable anchors.
    pub(super) fn collage_anchors(&self) -> bool {
        let form = self.style.geometry.form;
        (self.has_bends() && form != Some(geometry::Control::Straight))
            || (self.tool == Tool::Line && form.is_none() && self.points.len() == 2)
            || (self.custom() && self.points.len() >= 2)
    }

    fn has_box_controls(&self) -> bool {
        self.is_frame()
            || self.tool.slot() == Tool::Box
            || self.tool == Tool::Highlight
            || self.tool.filter()
    }

    fn transform_handles(&self) -> bool {
        self.has_box_controls()
            || self.tool.slot() == Tool::Pen
            || self.tool == Tool::Text
            || self.boxed_badge()
    }

    /// Shift constrains only the current leg. A second press anchors a
    /// new leg at the last freehand sample, preserving all earlier marks.
    pub(super) fn draw_to(
        &mut self,
        end: Point,
        budget: usize,
        shift: bool,
        straight: &mut bool,
        region: Region,
    ) {
        if self.tool == Tool::Number {
            self.points[0] = end;
        } else if self.tool.slot() == Tool::Pen && shift {
            if *straight && self.points.len() > 1 {
                self.points.pop();
            }
            if self.points.len() >= budget.min(4096) {
                let anchor = *self.points.last().unwrap();
                self.points = self.points.iter().step_by(2).copied().collect();
                *self.points.last_mut().unwrap() = anchor;
            }
            self.points.push(snapped(
                Tool::Line,
                *self.points.last().unwrap(),
                end,
                region,
            ));
            *straight = true;
        } else {
            *straight = false;
            self.extend(end, budget);
        }
    }

    pub(super) fn center(&self) -> Point {
        if self.tool == Tool::Number {
            return self.points[0];
        }
        if self.custom() {
            // The pivot belongs to the actual anchors, not the extrema of
            // the interpolated curve or the first and last endpoints.
            let (mut lo, mut hi) = (self.points[0], self.points[0]);
            for &(x, y) in &self.points[1..] {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
            }
            return ((lo.0 + hi.0) * 0.5, (lo.1 + hi.1) * 0.5);
        }
        let a = self.points[0];
        let b = *self.points.last().unwrap();
        ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5)
    }

    pub(super) fn bounds(&self) -> (Point, Point) {
        let p = self.points[0];
        let handles;
        let points = if self.angle == 0. && !self.custom() {
            &self.points
        } else {
            handles = self.handles();
            &handles
        };
        let p = points.first().copied().unwrap_or(p);
        points.iter().fold((p, p), |((x, y), (a, b)), &(u, v)| {
            ((x.min(u), y.min(v)), (a.max(u), b.max(v)))
        })
    }

    fn handles(&self) -> Vec<Point> {
        if self.custom() {
            let (mut lo, mut hi) = (self.points[0], self.points[0]);
            self.custom_path(|_, (x, y)| {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
            });
            let pivot = self.center();
            return [lo, hi, (lo.0, hi.1), (hi.0, lo.1)]
                .map(|p| rotate(p, pivot, self.angle))
                .to_vec();
        }
        if self.is_angle() || self.has_bends() {
            return self.points.clone();
        }
        if self.points.len() != 2 {
            return vec![];
        }
        let (a, b) = (self.points[0], self.points[1]);
        if self.has_box_controls() {
            [a, b, (a.0, b.1), (b.0, a.1)]
                .map(|p| rotate(p, self.center(), self.angle))
                .to_vec()
        } else if self.tool.slot() == Tool::Arrow {
            vec![a, b]
        } else {
            vec![]
        }
    }

    pub(super) fn reposition(
        &mut self,
        before: &Self,
        at: Point,
        from: Point,
        handle: Option<usize>,
        region: Region,
        shift: bool,
    ) {
        if self.tool == Tool::Number {
            self.place_badge(before, at, from, handle, region, shift);
            return;
        }
        if let Some(i) = handle {
            let at = region.clamp(at);
            if self.has_bends() {
                self.place_bend(before, i, at, region, shift);
                return;
            }
            if self.is_angle() {
                self.points[i] = if shift && i != 1 {
                    snapped(self.tool, self.points[1], at, region)
                } else {
                    at
                };
                return;
            }
            let opposite = before.handles()[i ^ 1];
            let at = if shift {
                snapped(self.tool, opposite, at, region)
            } else {
                at
            };
            if self.angle != 0. {
                let center = ((at.0 + opposite.0) * 0.5, (at.1 + opposite.1) * 0.5);
                self.points[0] = rotate(at, center, -self.angle);
                self.points[1] = rotate(opposite, center, -self.angle);
                return;
            }
            match i {
                0 | 1 => self.points[i] = at,
                2 => {
                    self.points[0].0 = at.0;
                    self.points[1].1 = at.1;
                }
                3 => {
                    self.points[1].0 = at.0;
                    self.points[0].1 = at.1;
                }
                _ => (),
            }
            return;
        }
        let ((x, y), (xx, yy)) = before.bounds();
        let delta = |d: f32, min: f32, max: f32, origin: u32, span: u32| {
            d.clamp(
                (origin as f32 - min).min(0.),
                ((origin + span) as f32 - max).max(0.),
            )
        };
        let dx = delta((at.0 - from.0).round(), x, xx, region.x, region.w);
        let dy = delta((at.1 - from.1).round(), y, yy, region.y, region.h);
        for (pt, &(a, b)) in self.points.iter_mut().zip(&before.points) {
            *pt = (a + dx, b + dy);
        }
    }

    fn controls(&self, view: View, p: &mut Painter<'_>, single: bool) {
        let ((x, y), (a, b)) = self.bounds();
        let (x, y) = view.screen((x, y));
        let (mut a, mut b) = view.screen((a, b));
        let width = self.width * view.scale.0;
        if self.tool == Tool::Number {
            self.badge_controls(view, p, single);
            return;
        } else if self.tool == Tool::Text {
            a += p.measure(Font::ui(width * 6.), &self.label);
            b += width * 8.;
        }
        let margin = if self.tool.filter() {
            0.
        } else if self.tool == Tool::Text {
            3.
        } else {
            self.stroke_width() * view.scale.0 * 0.5 + 3.
        };
        let mut path = Path::new();
        path.rounded_rect(
            Rect::new(
                x - margin,
                y - margin,
                (a - x) + 2. * margin,
                (b - y) + 2. * margin,
            ),
            2.,
        );
        p.stroke_path(&path, cpui::StrokeStyle::new(1.).dash(&[4., 3.], 0.), GREEN);
        if !single {
            return;
        }
        for handle in self.handles() {
            dot(p, view.screen(handle), 5., GREEN);
            dot(p, view.screen(handle), 3.5, WHITE);
        }
    }
}

impl Board {
    pub(super) fn focused_mark(&self) -> Option<(usize, &Mark)> {
        let &[i] = self.focused.as_slice() else {
            return None;
        };
        let Edit::Mark(m) = self.edits.get(i)? else {
            return None;
        };
        Some((i, m))
    }

    pub(super) fn snapshot(&self) -> Option<(usize, Mark)> {
        self.focused_mark().map(|(i, m)| (i, m.clone()))
    }

    pub(super) fn change(&mut self, index: usize, before: Mark) {
        if let Some(Edit::Mark(mark)) = self.edits.get_mut(index)
            && *mark != before
        {
            if self.edits.len() < MAX_EDITS {
                self.record(Edit::Change(index, before));
            } else {
                self.edits[index] = Edit::Mark(before);
            }
        }
    }

    pub(super) fn nudge(&mut self, delta: Point, region: Region) {
        if let Some(mut group) = self.group((0., 0.), Mode::Move) {
            group.update(&mut self.edits, delta, region, false);
            self.commit_group(group);
        } else if let Some((i, before)) = self.snapshot() {
            if let Edit::Mark(mark) = &mut self.edits[i] {
                mark.reposition(&before, delta, (0., 0.), None, region, false);
            }
            self.change(i, before);
        } else {
            self.select(self.move_by(region, delta));
        }
    }

    pub(super) fn clear_annotations(&mut self) {
        self.focused.clear();
        self.group_angle = 0.;
        if self.edits.len() < MAX_EDITS
            && (self.marks().next().is_some() || !self.watermark.style.text.is_empty())
        {
            let before = self.watermark.style.clone();
            self.watermark.style.text.clear();
            self.record(Edit::Clear(before));
        }
    }

    pub(super) fn begin_annotation(&mut self, at: Point, view: View) -> bool {
        if self.tool.annotation() && alt_held() {
            self.focused.clear();
            self.group_angle = 0.;
            return false;
        }
        let tolerance = 5. / view.scale.0;
        if self.control || (self.shift && (self.tool == Tool::Move || !self.focused.is_empty())) {
            let hit = self
                .active_marks()
                .rev()
                .find(|(_, m)| m.touches(at, tolerance))
                .map(|(i, _)| i);
            if let Some(i) = hit {
                if let Some(n) = self.focused.iter().position(|&id| id == i) {
                    self.focused.remove(n);
                } else {
                    self.focused.push(i);
                }
                self.last_click = None;
                self.group_angle = 0.;
                self.last_text_click = None;
                self.tool = Tool::Move;
                return true;
            }
        }
        if self.geometry_press(at, view) {
            return true;
        }
        if self.drawing_link(at, view)
            && !self.focused_mark().is_some_and(|(_, m)| {
                m.has_bends()
                    && m.points
                        .iter()
                        .any(|pt| (pt.0 - at.0).hypot(pt.1 - at.1) <= tolerance * 1.5)
            })
        {
            self.focused.clear();
            self.group_angle = 0.;
            return false;
        }
        if let Some(mode) = self.group_mode(at, view)
            && !(mode == Mode::Move
                && self
                    .focused_mark()
                    .is_some_and(|(_, m)| m.tool == Tool::Text))
            && let Some(group) = self.group(at, mode)
        {
            self.last_click = None;
            self.drag = Some(Drag::Group(group));
            return true;
        }
        if let Some((i, mark)) = self.focused_mark()
            && !mark.custom()
            && let Some(handle) = if mark.tool == Tool::Number {
                mark.badge_handle(at, tolerance)
            } else {
                mark.handles()
                    .iter()
                    .position(|(x, y)| (x - at.0).hypot(y - at.1) <= tolerance * 1.5)
            }
        {
            self.drag = Some(Drag::Annotation(i, mark.clone(), at, Some(handle)));
            return true;
        }
        let found = self
            .active_marks()
            .rev()
            .find(|(_, m)| {
                !(self.tool == Tool::Text && m.tool.filter()) && m.touches(at, tolerance)
            })
            .map(|(i, m)| (i, m.clone()));
        let Some((i, mark)) = found else {
            self.focused.clear();
            self.group_angle = 0.;
            self.last_text_click = None;
            return false;
        };
        self.focused.clear();
        self.group_angle = 0.;
        self.focused.push(i);
        self.colors.remember(&mark);
        self.tool = mark.tool;
        if matches!(mark.tool, Tool::Text | Tool::Number) {
            self.type_style = mark.type_style;
        }
        if mark.has_box_controls() || mark.tool == Tool::Text || mark.boxed_badge() {
            self.group_angle = mark.angle;
        }
        self.style = mark.style;
        if self.tool.slot() == Tool::Arrow {
            self.arrow_pick = if self.tool == Tool::Line {
                Tool::Line
            } else {
                Tool::Arrow
            };
        }
        if self.tool == Tool::Highlight {
            self.mosaic_pick = Tool::Highlight;
            self.highlight_style = mark.highlight;
        }
        if mark.tool.filter() {
            self.width = mark.width;
            self.mosaic_pick = if self.tool == Tool::Blur {
                Tool::Mosaic
            } else {
                self.tool
            };
            if self.tool != Tool::Invert {
                self.mosaic_blur = self.tool == Tool::Blur;
            }
        } else {
            self.width = (mark.width * view.scale.0).clamp(1., 64.);
        }
        if mark.tool == Tool::Text || mark.is_frame() || mark.measurement().is_some() {
            let now = Instant::now();
            if self.last_text_click.take().is_some_and(|(prev, time)| {
                i == prev && now.duration_since(time) < Duration::from_millis(450)
            }) {
                self.text_index = Some(i);
                self.typography.cursor.select_all(&mark.label);
                self.text = Some(mark);
                return true;
            }
            self.last_text_click = Some((i, now));
        } else {
            self.last_text_click = None;
        }
        if mark.is_lens() && self.lens_press(at, view) {
            return true;
        }
        self.drag = Some(Drag::Annotation(i, mark, at, None));
        true
    }

    pub(super) fn back(&mut self, from_toolbar: bool) -> Option<Output> {
        if self.text.is_some() {
            self.commit_text();
        } else if self.drag.is_some() {
            self.cancel_drag();
        } else if !self.focused.is_empty() {
            self.focused.clear();
            self.group_angle = 0.;
            self.last_text_click = None;
        } else if self.tool.annotation() || self.tool == Tool::Eraser {
            self.tool = Tool::Move;
        } else if !from_toolbar && !self.demo && !self.file {
            if self.selected.take().is_none() {
                return Some(Output::Cancel);
            }
            self.toolbar = None;
            self.hover = None;
            self.hover_point = None;
            self.last_click = None;
            self.info.set(None);
            self.ratio = None;
            self.tool = Tool::Crop;
            self.edits.clear();
            self.redo.clear();
            self.watermark = Default::default();
        }
        None
    }
}

// Selection geometry is always in the original image, including while
// editing a fitted image or dragging across a monitor with a negative origin.
impl Mark {
    fn extent(&self) -> Rect {
        let ((x, y), (a, b)) = self.bounds();
        match self.tool {
            Tool::Text => self.text_extent(),
            Tool::Number => self.badge_extent(),
            _ => {
                let pad = if self.tool.filter() {
                    0.
                } else {
                    self.stroke_width() * 0.5
                };
                Rect::new(x - pad, y - pad, a - x + 2. * pad, b - y + 2. * pad)
            }
        }
    }
}

fn rect_between(a: Point, b: Point) -> Rect {
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(
        x,
        y,
        (a.x + a.w).max(b.x + b.w) - x,
        (a.y + a.h).max(b.y + b.h) - y,
    )
}

pub(super) fn translate(edits: &mut [Edit], indices: &[usize], delta: Point) {
    for &i in indices {
        if let Edit::Mark(m) = &mut edits[i] {
            for (x, y) in &mut m.points {
                *x += delta.0;
                *y += delta.1;
            }
        }
    }
}

mod group;
pub(super) use group::Group;
use group::Mode;

impl Board {
    fn selected_marks(&self) -> impl Iterator<Item = (usize, &Mark)> {
        self.focused.iter().filter_map(|&i| {
            if let Some(Edit::Mark(m)) = self.edits.get(i) {
                Some((i, m))
            } else {
                None
            }
        })
    }

    pub(super) fn copy_selected(&mut self) -> bool {
        if self.focused.is_empty() {
            return false;
        }
        self.copied_marks = self
            .active_marks()
            .filter(|(i, _)| self.focused.contains(i))
            .map(|(_, m)| m.clone())
            .collect();
        !self.copied_marks.is_empty()
    }

    pub(super) fn paste_selected(&mut self) {
        let Some(r) = self.selected else { return };
        let count = self.copied_marks.len();
        if count == 0 || self.edits.len() + count + 1 > MAX_EDITS {
            return;
        }
        let existing: usize = self
            .edits
            .iter()
            .map(|e| {
                if let Edit::Mark(m) = e {
                    m.points.len()
                } else {
                    0
                }
            })
            .sum();
        let added: usize = self.copied_marks.iter().map(|m| m.points.len()).sum();
        if existing + added > MAX_VERTICES {
            return;
        }
        let bounds = self
            .copied_marks
            .iter()
            .map(Mark::extent)
            .reduce(union)
            .unwrap();
        let offset = |x: f32, w: f32, start: u32, limit: u32| {
            let right = (start + limit) as f32 - (x + w);
            if right >= 12. {
                12.
            } else if x - start as f32 >= 12. {
                -12.
            } else {
                0.
            }
        };
        let delta = (
            offset(bounds.x, bounds.w, r.x, r.w),
            offset(bounds.y, bounds.h, r.y, r.h),
        );
        let first = self.edits.len();
        self.edits
            .extend(self.copied_marks.iter().cloned().map(Edit::Mark));
        self.rebind_pasted(first);
        self.focused = (first..first + count).collect();
        translate(&mut self.edits, &self.focused, delta);
        self.group_angle = 0.;
        self.tool = Tool::Move;
        self.record(Edit::Paste(count, Vec::new()));
    }

    pub(super) fn marquee(&mut self, a: Point, b: Point, scale: Point) {
        self.focused.clear();
        self.group_angle = 0.;
        let r = rect_between(a, b);
        if r.w * scale.0 < 3. || r.h * scale.1 < 3. {
            return;
        }
        self.last_click = None;
        self.last_text_click = None;
        self.focused = self
            .active_marks()
            .filter_map(|(i, m)| {
                let b = m.extent();
                (r.x <= b.x + b.w && b.x <= r.x + r.w && r.y <= b.y + b.h && b.y <= r.y + r.h)
                    .then_some(i)
            })
            .collect();
    }

    pub(super) fn delete_focused(&mut self) {
        if let Some((i, before)) = self.snapshot()
            && before.tool == Tool::Number
            && before.points.len() > 1
            && !before.style.no_tail
            && let Edit::Mark(mark) = &mut self.edits[i]
        {
            // The first Delete retracts a customized pointer, the second removes the badge.
            mark.points.truncate(1);
            self.change(i, before);
            return;
        }
        if !self.focused.is_empty() && self.edits.len() < MAX_EDITS {
            self.group_angle = 0.;
            let ids = std::mem::take(&mut self.focused);
            self.record(Edit::Erase(ids));
            self.last_text_click = None;
            self.last_click = None;
        }
    }

    pub(super) fn draw_selection(&self, view: View, p: &mut Painter<'_>) {
        if self.text_index.is_some() {
            return;
        }
        let single = self.focused.len() == 1;
        for (_, mark) in self.selected_marks() {
            if single && mark.is_lens() {
                continue;
            }
            if single
                && self.embedded
                && mark.collage_anchors()
                && (!mark.custom() || self.anchor_mode)
            {
                // ShapeArrow uses the same solid anchors in both modes. Only
                // the selected rings and marquee depend on anchor mode.
                let center = mark.center();
                for &pt in &mark.points {
                    let at = view.screen(rotate(pt, center, mark.angle));
                    dot(p, at, 5., Color::hex(0).alpha(64. / 255.));
                    dot(p, at, 4.75, WHITE);
                    dot(p, at, 3.25, GREEN);
                }
                if mark.custom() {
                    return;
                }
                continue;
            }
            if !single || !mark.transform_handles() {
                mark.controls(view, p, single);
            }
        }
        let rect = if let Some(Drag::Marquee(a, b, _)) = &self.drag {
            let r = rect_between(view.screen(*a), view.screen(*b));
            (r.w >= 3. && r.h >= 3.).then_some(r)
        } else {
            self.draw_group(view, p);
            None
        };
        if let Some(r) = rect {
            let mut path = Path::new();
            path.rounded_rect(r, 1.);
            p.stroke_path(&path, cpui::StrokeStyle::new(1.).dash(&[4., 3.], 0.), GREEN);
        }
    }
}
