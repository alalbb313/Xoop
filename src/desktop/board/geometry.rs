//! Geometry shared between capture, presentation and native pixel export.
use super::*;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
mod curves;
mod custom;
mod lens;
mod lines;
mod links;
mod pen;

pub(super) fn release_paths() {
    custom::release_paths();
    pen::release_nibs();
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Control {
    Custom,
    Diamond,
    Straight,
    Big,
    Fun,
    Bars,
    Soft,
    Bubble,
    Burst,
    Angle,
    Magnifier,
    Wave,
    Sides,
    Points,
    Radius,
}
use Control::*;
impl Control {
    pub(super) fn label(self) -> &'static str {
        match self {
            Custom => "自定义形状",
            Diamond => "菱形",
            Straight => "线段",
            Big => "大箭头",
            Fun => "趣味箭头",
            Bars => "双向标注",
            Soft => "软笔",
            Bubble => "气泡",
            Burst => "爆裂",
            Angle => "角度",
            Magnifier => "放大镜",
            Wave => "波浪线",
            Sides => "边数",
            Points => "角数",
            Radius => "圆角",
        }
    }
    pub(super) fn glyph(self) -> Option<char> {
        Some(match self {
            Custom => '\u{e69d}',
            Diamond => '\u{e6a0}',
            Straight => '\u{e60d}',
            Big => '\u{e63d}',
            Fun => '\u{e676}',
            Bars => '\u{e621}',
            Soft => '\u{e64f}',
            Bubble => '\u{e682}',
            Burst => '\u{e67d}',
            Angle => '\u{e683}',
            Magnifier => '\u{e6a7}',
            Wave => '\u{e684}',
            _ => return None,
        })
    }
    pub(super) fn slider(self) -> bool {
        matches!(self, Sides | Points | Radius)
    }
    pub(super) fn range(self) -> (f32, f32, f32) {
        if self == Radius {
            (0., 100., 1.)
        } else {
            (3., 20., 1.)
        }
    }
    pub(super) fn value(self, b: &Board) -> f32 {
        let g = b.style.geometry;
        match self {
            Sides => g.sides as f32,
            Points => g.points as f32,
            _ => {
                if b.style.rounded {
                    g.radius as f32
                } else {
                    0.
                }
            }
        }
    }
    pub(super) fn active(self, b: &Board) -> bool {
        b.style.geometry.form == Some(self)
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Style {
    pub(super) form: Option<Control>,
    pub(super) sides: u8,
    pub(super) points: u8,
    radius: u8,
    corners: Option<[f32; 4]>,
    ccw: Option<bool>,
    zoom: f32,
    offset: Point,
    link: Option<links::Link>,
    lens_radius: f32,
    lens_link: lens::Connector,
    free: [bool; 2],
    tail: Option<Point>,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            form: None,
            sides: 3,
            points: 5,
            radius: 10,
            corners: None,
            ccw: None,
            zoom: 1.5,
            offset: (0., 0.),
            link: None,
            lens_radius: 1.,
            lens_link: lens::Connector::Gradient,
            free: [false; 2],
            tail: None,
        }
    }
}
#[derive(Default)]
pub(super) struct State {
    pub(super) popup: Option<(Tool, Control)>,
    pub(super) arrow: trace::Trace,
    pub(super) press_scale: f32,
    pending: Option<Mark>,
    pointer: Option<Point>,
    zoom_focus: Option<usize>,
    lens_click: Option<(usize, Point, Instant)>,
    handle_click: Option<(usize, usize, Instant)>,
    corner: Option<(usize, usize)>,
    pub(super) started: Option<Instant>,
}
pub(super) struct Adjustment {
    origin: Point,
    slider: Option<Control>,
    before: Option<(usize, Mark)>,
    style: stroke::Style,
    corner: Option<usize>,
    clicked: bool,
    lens: Option<lens::DragPart>,
}
impl Board {
    pub(super) fn starts_arrow_path(&self, m: &Mark) -> bool {
        let eligible = matches!(m.tool, Tool::Arrow | Tool::DoubleArrow)
            || m.tool == Tool::Line && m.style.geometry.form.is_none();
        eligible
            && m.style.geometry.link.is_none()
            && m.points.first().zip(m.points.last()).is_some_and(|(a, b)| {
                (a.0 - b.0).abs().max((a.1 - b.1).abs()) * self.geometry.press_scale <= 3.
            })
    }

    pub(super) fn finish_arrow_path(&mut self) {
        if self.geometry.arrow.active() {
            std::mem::take(&mut self.geometry.arrow).finish(self, false);
        }
    }

    pub(super) fn arrow_path_input(
        &mut self,
        ui: &mut Ui<'_>,
        view: View,
        bar: &Toolbar,
        pointer: Option<Point>,
    ) -> bool {
        if !self.geometry.arrow.active() || self.drag.is_some() || self.palette {
            return false;
        }
        let input = ui.input();
        if input.keys.contains(&Key::Tab)
            || input.keys.contains(&Key::Copy)
            || ['c', 's', 'v', 'x']
                .into_iter()
                .any(|ch| input.shortcuts.contains(&cpui::Shortcut::command(ch)))
            || Tool::shortcut(input).is_some()
        {
            self.finish_arrow_path();
            return false;
        }
        let pointer = pointer.filter(|&pt| {
            !bar.contains(pt) && self.selected.is_some_and(|r| inside(view.rect(r), pt))
        });
        let mut trace = std::mem::take(&mut self.geometry.arrow);
        let consumed = trace.input(self, view, ui, pointer, true);
        self.geometry.arrow = trace;
        consumed
    }

    pub(super) fn geometry_command(&mut self, tool: Tool) -> bool {
        if tool == Tool::Undo && self.geometry.arrow.active() {
            self.geometry.arrow.undo();
            return true;
        }
        self.finish_arrow_path();
        self.geometry.lens_click = None;
        self.geometry.pending = None;
        self.geometry.corner = None;
        let old = self.geometry.popup.take();
        // ImageEdit keeps its shape controls inline. Free paths have their own
        // vertex list and cannot be reinterpreted as a pair of box corners.
        if self.embedded {
            let slot = Tool::Box.width_index();
            match tool {
                Tool::Shape(c @ (Custom | Diamond)) => {
                    let enable = self.tool != Tool::Box || self.style.geometry.form != Some(c);
                    if self.tool.slot() != Tool::Box {
                        self.style = self.styles[slot];
                        self.width = self.widths[slot];
                    }
                    self.focused.clear();
                    self.group_angle = 0.;
                    self.tool = Tool::Box;
                    self.style.geometry.form = enable.then_some(c);
                    self.style.geometry.corners = None;
                    if c == Custom {
                        self.style.rounded = false;
                    }
                    self.styles[slot] = self.style;
                    return true;
                }
                Tool::Box | Tool::Ellipse | Tool::Polygon | Tool::Star => {
                    if matches!(self.styles[slot].geometry.form, Some(Custom | Diamond))
                        || self.tool == Tool::Box
                            && matches!(self.style.geometry.form, Some(Custom | Diamond))
                    {
                        self.styles[slot].geometry.reset_form();
                        self.focused.clear();
                    }
                    return false;
                }
                Tool::Rounded if self.tool.slot() == Tool::Box => {
                    return self.style.geometry.form == Some(Custom);
                }
                _ => {}
            }
        }
        match tool {
            Tool::Polygon | Tool::Star => {
                self.geometry.popup = Some((tool, if tool == Tool::Star { Points } else { Sides }));
            }
            Tool::Rounded if self.tool.slot() == Tool::Box && self.tool != Tool::Ellipse => {
                if old.is_none_or(|(_, which)| which != Radius) {
                    self.geometry.popup = Some((tool, Radius));
                    if self.style.rounded {
                        return true;
                    }
                }
            }
            Tool::Shape(c) if !c.slider() => {
                if self.tool == Tool::Marker {
                    self.tool = Tool::Pen;
                }
                if self.tool == Tool::DoubleArrow {
                    self.tool = Tool::Arrow;
                }
                let g = &mut self.style.geometry;
                g.zoom = 1.5;
                g.lens_radius = 1.;
                g.lens_link = lens::Connector::Gradient;
                g.offset = (0., 0.);
                g.form = if g.form == Some(c) { None } else { Some(c) };
                g.ccw = None;
                if c == Soft {
                    self.style.dashed = false;
                }
                self.styles[self.tool.width_index()] = self.style;
                if let Some((i, before)) = self.snapshot()
                    && let Edit::Mark(m) = &mut self.edits[i]
                {
                    if m.tool == Tool::Marker && self.tool == Tool::Pen {
                        m.opacity = Some(self.colors.tool(Tool::Pen).alpha());
                    }
                    m.style = self.style;
                    m.tool = self.tool;
                    if m.tool == Tool::Line && m.points.len() > 2 {
                        m.points.remove(1);
                    }
                    self.change(i, before);
                }
                return true;
            }
            _ => {}
        }
        false
    }
    pub(super) fn geometry_slider(&self, which: Control, origin: f32) -> Adjustment {
        Adjustment {
            origin: (origin, 0.),
            slider: Some(which),
            before: self.snapshot(),
            style: self.style,
            corner: None,
            clicked: false,
            lens: None,
        }
    }
    pub(super) fn adjust_geometry(&mut self, view: View, pos: Point) {
        let Some(Drag::Geometry(d)) = &mut self.drag else {
            return;
        };
        if let Some(part) = d.lens
            && let Some((i, before)) = &d.before
            && let Edit::Mark(m) = &mut self.edits[*i]
        {
            part.adjust(m, before, d.origin, view.pixel(pos), self.shift);
            self.style = m.style;
            return;
        }
        if let Some(c) = d.slider {
            let (lo, hi, _) = c.range();
            let value = (lo + (pos.0 - d.origin.0) * (hi - lo) / self.track_length)
                .clamp(lo, hi)
                .round() as u8;
            let g = &mut self.style.geometry;
            match c {
                Sides => g.sides = value,
                Points => g.points = value,
                Radius => {
                    self.style.rounded = value > 0;
                    g.corners = None;
                    if value > 0 {
                        g.radius = value;
                    }
                }
                _ => return,
            }
            self.styles[self.tool.width_index()] = self.style;
        } else if let Some((i, before)) = &d.before {
            let p = view.pixel(pos);
            let delta = sub(p, d.origin);
            d.clicked = dist(p, d.origin) * view.scale.0 < 3.;
            if let Some(k) = d.corner {
                if d.clicked {
                    self.style = d.style;
                } else {
                    let delta = editing::rotate(delta, (0., 0.), -before.angle);
                    let v = inward(k);
                    let change = (delta.0 * v.0 + delta.1 * v.1) * std::f32::consts::FRAC_1_SQRT_2;
                    let mut radii = before.radii();
                    let (w, h) = before.box_size();
                    if !before.is_bubble() && self.geometry.corner == Some((*i, k)) {
                        let max = (w - radii[k ^ 1]).min(h - radii[k ^ 3]).max(0.);
                        radii[k] = (radii[k] + change).clamp(0., max);
                    } else {
                        let max = w.min(h) * 0.5;
                        let base = radii.into_iter().fold(0., f32::max);
                        radii.fill((base + change).clamp(0., max));
                    }
                    if !before.is_bubble() {
                        self.style.rounded = radii.iter().any(|r| *r > 0.);
                    }
                    self.style.geometry.corners = Some(radii);
                }
            } else {
                self.style.geometry.tail = Some(sub(
                    editing::rotate(p, before.center(), -before.angle),
                    before.center(),
                ));
            }
        }
        if let Some((i, _)) = &d.before
            && let Edit::Mark(m) = &mut self.edits[*i]
        {
            m.style = self.style;
        }
    }
    pub(super) fn finish_geometry(&mut self, d: Adjustment, cancel: bool) {
        if cancel {
            self.style = d.style;
            self.styles[self.tool.width_index()] = d.style;
        } else if let Some(slider) = d.slider {
            self.remember_sides(slider);
        }
        if let Some((i, m)) = d.before {
            if cancel {
                self.edits[i] = Edit::Mark(m);
            } else {
                if d.clicked
                    && let Some(k) = d.corner
                {
                    self.geometry.corner = (self.geometry.corner != Some((i, k))).then_some((i, k));
                }
                self.change(i, m);
            }
        }
    }
    pub(super) fn geometry_press(&mut self, at: Point, view: View) -> bool {
        if let Some(mut pending) = self.geometry.pending.take() {
            pending.next_leg(at, self.shift, self.full());
            self.drag = Some(Drag::Draw(pending, 3));
            return true;
        }
        if self.link_press(at, view) || self.lens_press(at, view) {
            return true;
        }
        let Some((i, m)) = self.focused_mark() else {
            return false;
        };
        let corner = m.corner_handles(view).and_then(|handles| {
            handles
                .iter()
                .position(|&p| dist(p, at) * view.scale.0 <= 6.)
        });
        if corner.is_none()
            && !(m.is_bubble()
                && dist(at, editing::rotate(m.bubble_tip(), m.center(), m.angle)) * view.scale.0
                    <= 8.)
        {
            return false;
        }
        self.drag = Some(Drag::Geometry(Adjustment {
            origin: at,
            slider: None,
            before: Some((i, m.clone())),
            style: m.style,
            corner,
            clicked: true,
            lens: None,
        }));
        true
    }
    pub(super) fn paint_geometry(&self, view: View, p: &mut Painter<'_>) {
        self.geometry.arrow.draw(view, p);
        self.paint_links(view, p);
        self.paint_lens_controls(view, p);
        if let Some(m) = &self.geometry.pending {
            m.draw(view, p);
        }
        if let Some((_, m)) = self.focused_mark()
            && m.is_bubble()
        {
            let at = view.screen(editing::rotate(m.bubble_tip(), m.center(), m.angle));
            dot(p, at, 5., Color::hex(0x34c759));
            dot(p, at, 3.5, WHITE);
        }
        if let Some((i, m)) = self.focused_mark()
            && let Some(handles) = m.corner_handles(view)
        {
            for (k, at) in handles.into_iter().enumerate() {
                let at = view.screen(at);
                let ink = Color::hex(0x34c759);
                dot(p, at, 4.5, ink);
                if self.geometry.corner != Some((i, k)) {
                    dot(p, at, 3., WHITE);
                }
            }
        }
    }
    pub(super) fn dismiss_geometry(&mut self) -> bool {
        self.geometry.pending.take().is_some() || self.geometry.popup.take().is_some()
    }
    pub(super) fn pending_motion(&mut self, pos: Point, view: View) {
        let r = self.selected.unwrap_or_else(|| self.full());
        self.geometry.pointer = Some(view.pixel(pos));
        if let Some(m) = &mut self.geometry.pending {
            m.next_leg(r.clamp(view.pixel(pos)), self.shift, r);
        }
    }
    pub(super) fn finish_shape(&mut self, mut m: Mark) {
        if m.style.geometry.link.is_some()
            && (m.points.len() < 2 || dist(m.points[0], m.points[1]) < 3.)
        {
            self.select_link_source(&m);
            return;
        }
        if m.is_angle() {
            if m.points.len() < 3 {
                if m.points.len() == 2 && dist(m.points[0], m.points[1]) > 3. {
                    self.geometry.pending = Some(m);
                }
                return;
            }
            m.style.geometry.ccw = Some(m.sweep().0);
        }
        if m.is_frame() {
            let (w, h) = m.box_size();
            if w.min(h) < 8. {
                let center = m.points[0];
                let region = self.selected.unwrap_or_else(|| self.full());
                m.points = vec![
                    region.clamp(sub(center, (70., 36.))),
                    region.clamp(add(center, (70., 36.))),
                ];
            }
            self.typography.cursor = Default::default();
            self.text = Some(m);
            return;
        }
        if m.is_lens() {
            let (w, h) = m.box_size();
            if w.min(h) < 4. {
                return;
            }
        }
        self.record(Edit::Mark(m));
    }
}
impl Style {
    pub(super) fn reset_form(&mut self) {
        self.form = None;
    }
    pub(super) fn soft(&self) -> bool {
        self.form == Some(Soft)
    }
}
impl Mark {
    pub(super) fn next_leg(&mut self, end: Point, shift: bool, region: Region) {
        self.points.truncate(2);
        self.points.push(if shift {
            editing::snapped(self.tool, self.points[1], end, region)
        } else {
            end
        });
    }
    pub(super) fn is_angle(&self) -> bool {
        self.tool == Tool::Line && self.style.geometry.form == Some(Angle)
    }
    pub(super) fn is_lens(&self) -> bool {
        self.tool == Tool::Line && self.style.geometry.form == Some(Magnifier)
    }
    fn is_bubble(&self) -> bool {
        self.tool == Tool::Line && self.style.geometry.form == Some(Bubble)
    }
    pub(super) fn is_frame(&self) -> bool {
        self.tool == Tool::Line && matches!(self.style.geometry.form, Some(Bubble | Burst))
    }
    pub(super) fn solid_shape(&self) -> bool {
        (self.tool == Tool::Arrow && self.style.geometry.form == Some(Big))
            || (self.tool == Tool::Pen
                && self.style.geometry.form == Some(Soft)
                && self.points.len() > 1)
    }
    pub(super) fn shape_path(&self, mut emit: impl FnMut(bool, Point)) -> bool {
        if self.points.len() < 2 {
            return false;
        }
        match self.tool {
            Tool::Polygon | Tool::Star => self.polygon(&mut emit),
            Tool::Box if self.custom() => self.custom_path(&mut emit),
            Tool::Box if self.style.geometry.form == Some(Diamond) => self.polygon(&mut emit),
            Tool::Box if self.style.rounded => self.rounded(&mut emit),
            Tool::Line | Tool::Arrow | Tool::DoubleArrow => self.line_path(&mut emit),
            Tool::Pen if self.style.geometry.form == Some(Soft) => self.pen_outline(&mut emit),
            _ => return false,
        }
        true
    }
}
fn add((x, y): Point, (a, b): Point) -> Point {
    (x + a, y + b)
}
fn sub((x, y): Point, (a, b): Point) -> Point {
    (x - a, y - b)
}
fn mul((x, y): Point, k: f32) -> Point {
    (x * k, y * k)
}
fn len(p: Point) -> f32 {
    p.0.hypot(p.1)
}
fn dist(a: Point, b: Point) -> f32 {
    len(sub(a, b))
}
fn normal((x, y): Point) -> Point {
    (-y, x)
}
fn unit(p: Point) -> Point {
    mul(p, 1. / len(p).max(0.0001))
}
fn mix(a: Point, b: Point, t: f32) -> Point {
    add(mul(a, 1. - t), mul(b, t))
}
fn radial(t: f32, r: f32) -> Point {
    (r * t.cos(), r * t.sin())
}
fn inward(k: usize) -> Point {
    [(1., 1.), (-1., 1.), (-1., -1.), (1., -1.)][k]
}
#[cfg(test)]
mod tests {
    use super::*;
    fn board(tool: Tool) -> Board {
        let mut b = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::from_fn(800, 600, |x, y| {
                    Rgba([(x % 256) as u8, (y % 256) as u8, 0, 255])
                }),
            },
            Action::Long,
            false,
        )
        .unwrap();
        b.primary = Tool::Copy;
        b.select(b.full());
        b.command(tool);
        b
    }
    fn drag(b: &mut Board, a: Point, z: Point) {
        let size = (800., 600.);
        let bar = Toolbar::new(b, size);
        let view = View::new(size, b.full(), false, bar.panel.h);
        b.begin(view, &bar, a);
        b.motion(view, z);
        assert!(b.finish(None).is_none());
    }

    struct Canvas(Board);
    impl cpui::App for Canvas {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let view = View::new(ui.window_size(), self.0.full(), false, 0.);
            let pointer = ui.input().pointer;
            assert!(
                self.0
                    .handle(ui, view, &Toolbar::default(), pointer)
                    .is_none()
            );
        }
    }

    #[test]
    fn clicked_arrows_curve_until_right_click_but_dimensions_and_loops_finish_at_b() {
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut frame = cpui::Offscreen::new_transparent(800., 600., 1.).unwrap();
        for (tool, form) in [
            (Tool::Arrow, None),
            (Tool::DoubleArrow, None),
            (Tool::Arrow, Some(Straight)),
            (Tool::Arrow, Some(Big)),
            (Tool::Arrow, Some(Bars)),
            (Tool::Arrow, Some(Fun)),
            (Tool::Line, None),
        ] {
            let mut canvas = Canvas(board(tool));
            if let Some(form) = form {
                canvas.0.command(Tool::Shape(form));
            }
            drag(&mut canvas.0, (100., 150.), (101., 149.));
            assert!(canvas.0.geometry.arrow.active());
            ctx.input.pointer = Some((200., 270.));
            ctx.input.pressed = true;
            ctx.input.released = true;
            ctx.frame(&mut frame, &mut canvas);
            let two = form == Some(Fun) || tool == Tool::Line;
            if !two {
                assert_eq!(canvas.0.marks().count(), 0);
                ctx.input.pointer = Some((345., 100.));
                ctx.input.pressed = true;
                ctx.input.released = true;
                ctx.frame(&mut frame, &mut canvas);
                ctx.input.pointer = Some((560., 300.));
                ctx.input.secondary = true;
                ctx.frame(&mut frame, &mut canvas);
            }
            assert!(!canvas.0.geometry.arrow.active());
            let m = canvas.0.marks().next().unwrap();
            assert_eq!(m.tool, tool);
            assert_eq!(m.points.len(), if two { 2 } else { 3 });
            assert_eq!(m.points[0], (100., 150.));
            if !two {
                assert_eq!(m.points[2], (345., 100.));
                assert!(m.samples().len() > m.points.len());
            }
            assert_eq!(m.measurement().is_some(), tool == Tool::Line);
            canvas.0.undo(false);
            assert_eq!(canvas.0.marks().count(), 0);
        }
    }

    #[test]
    fn text_tool_pastes_selected_annotations_until_a_text_field_is_active() {
        let mut canvas = Canvas(board(Tool::Text));
        drag(&mut canvas.0, (180., 160.), (180., 160.));
        canvas.0.text.as_mut().unwrap().label = "Selected".into();
        canvas.0.commit_text();
        let i = canvas.0.active_marks().next().unwrap().0;
        canvas.0.focused = vec![i];
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut frame = cpui::Offscreen::new_transparent(800., 600., 1.).unwrap();
        ctx.input.push_key(Key::Copy);
        ctx.frame(&mut frame, &mut canvas);
        ctx.input.push_shortcut(cpui::Shortcut::command('v'));
        ctx.frame(&mut frame, &mut canvas);
        assert_eq!(canvas.0.marks().count(), 2);
        canvas.0.command(Tool::Text);
        drag(&mut canvas.0, (400., 310.), (400., 310.));
        ctx.input.push_shortcut(cpui::Shortcut::command('v'));
        ctx.input.text.push_str("Paste");
        ctx.frame(&mut frame, &mut canvas);
        assert_eq!(canvas.0.text.as_ref().unwrap().label, "Paste");
        assert_eq!(canvas.0.marks().count(), 2);
    }
    #[test]
    fn sides_popup_updates_path_independently_of_star_points() {
        let mut b = board(Tool::Polygon);
        let bar = Toolbar::new(&b, (800., 600.));
        let r = bar.rect(Tool::Shape(Sides)).unwrap();
        drag(
            &mut b,
            (r.right() - 3., r.y + r.h * 0.5),
            (r.right() + 5., r.y + r.h * 0.5),
        );
        assert_eq!(b.style.geometry.sides, 20);
        drag(&mut b, (100., 120.), (300., 300.));
        let mut count = 0;
        b.marks().next().unwrap().path(|_, _| count += 1);
        assert_eq!(count, 21);
        b.command(Tool::Star);
        assert_eq!(b.style.geometry.points, 5);
    }
    #[test]
    fn corner_dots_switch_between_uniform_and_individual_radii_and_undo() {
        let mut b = board(Tool::Box);
        drag(&mut b, (100., 120.), (300., 300.));
        let index = b.active_marks().next().unwrap().0;
        b.focused = vec![index];
        let size = (800., 600.);
        let view = View::new(size, b.full(), false, Toolbar::new(&b, size).panel.h);
        let at = b.marks().next().unwrap().corner_handles(view).unwrap()[0];
        assert!(b.geometry_press(at, view));
        b.finish(None);
        assert!(b.geometry_press(at, view));
        b.motion(view, view.screen(add(at, (16., 16.))));
        b.finish(None);
        let r = b.marks().next().unwrap().radii();
        assert!(r[0] > 20.);
        assert_eq!(&r[1..], &[0.; 3]);
        b.undo(false);
        assert_eq!(b.marks().next().unwrap().radii(), [0.; 4]);
    }
    #[test]
    fn angle_two_legs_commit_once_and_keep_reflex_direction() {
        let mut b = board(Tool::Line);
        b.command(Tool::Shape(Angle));
        drag(&mut b, (100., 100.), (250., 100.));
        assert_eq!(b.marks().count(), 0);
        drag(&mut b, (250., 250.), (250., 250.));
        let mut m = b.marks().next().unwrap().clone();
        assert_eq!(m.measurement().unwrap().label, "90°");
        m.points[2] = (250., 50.);
        assert_eq!(m.measurement().unwrap().label, "270°");
        b.undo(false);
        assert_eq!(b.marks().count(), 0);
    }
    #[test]
    fn dimensions_and_arrows_keep_separate_forms() {
        let mut b = board(Tool::Arrow);
        b.command(Tool::Shape(Big));
        drag(&mut b, (100., 100.), (310., 100.));
        let m = b.marks().next().unwrap();
        assert!(m.filled() && m.touches((280., 101.), 0.));
        b.command(Tool::Line);
        drag(&mut b, (120., 200.), (320., 200.));
        let measure = b.marks().last().unwrap().measurement().unwrap();
        assert!(measure.label.ends_with(" cm"));
        b.command(Tool::Arrow);
        assert_eq!(b.style.geometry.form, Some(Big));
    }
    #[test]
    fn lens_samples_source_and_undo_removes_the_entire_layer() {
        let mut b = board(Tool::Line);
        b.command(Tool::Shape(Magnifier));
        drag(&mut b, (100., 100.), (200., 200.));
        let out = b.render(b.full());
        assert!((out[(210, 150)][0] as i32 - 190).abs() <= 1);
        assert_eq!(out[(235, 150)][0], 235);
        assert!(b.wheel_lens((211., 150.), -1.));
        b.undo(false);
        assert_eq!(b.render(b.full()), out);
        b.undo(false);
        assert_eq!(b.render(b.full())[(210, 150)][0], 210);
    }
    #[test]
    fn frames_keep_text_and_outline_in_one_edit() {
        for c in [Bubble, Burst] {
            let mut b = board(Tool::Line);
            b.command(Tool::Shape(c));
            drag(&mut b, (100., 100.), (350., 245.));
            b.text.as_mut().unwrap().label = String::from("12");
            b.commit_text();
            let m = b.marks().next().unwrap();
            assert!(m.is_frame() && m.touches(m.center(), 1.));
            assert_eq!(m.measurement().unwrap().label, "12");
            b.undo(false);
            assert_eq!(b.marks().count(), 0);
        }
    }
    #[test]
    fn drag_virtual_grips_into_a_bend_then_undo() {
        for c in [Straight, Big, Bars] {
            let mut b = board(Tool::Arrow);
            b.command(Tool::Shape(c));
            drag(&mut b, (100., 120.), (300., 120.));
            let (i, m) = b.active_marks().next().unwrap();
            let original = m.clone();
            b.focused = vec![i];
            drag(&mut b, (200., 120.), (200., 190.));
            let m = b.marks().next().unwrap();
            assert_eq!(m.points, vec![(100., 120.), (200., 190.), (300., 120.)]);
            assert!(m.touches((200., 190.), 2.));
            b.undo(false);
            assert_eq!(b.marks().next().unwrap(), &original);
        }
    }

    #[test]
    fn linked_arrow_tracks_box_then_delete_and_redo_the_connector() {
        let mut b = board(Tool::Box);
        drag(&mut b, (110., 100.), (210., 180.));
        b.command(Tool::Arrow);
        drag(&mut b, (210., 140.), (410., 140.));
        let index = b.active_marks().next().unwrap().0;
        assert!(b.marks().last().unwrap().style.geometry.link.is_some());
        b.focused = vec![index];
        b.nudge((30., 0.), b.full());
        assert_eq!(b.marks().last().unwrap().points[0], (240., 140.));
        b.undo(false);
        assert_eq!(b.marks().last().unwrap().points[0], (210., 140.));
        drag(&mut b, (310., 140.), (310., 140.));
        assert_eq!(b.marks().count(), 1);
        b.undo(false);
        assert_eq!(b.marks().count(), 2);
        b.undo(true);
        assert_eq!(b.marks().count(), 1);
    }

    #[test]
    fn lens_drag_exposes_the_source_and_the_connector_gradient() {
        let mut b = board(Tool::Line);
        b.command(Tool::Shape(Magnifier));
        drag(&mut b, (100., 100.), (200., 200.));
        let i = b.active_marks().next().unwrap().0;
        b.focused = vec![i];
        drag(&mut b, (215., 150.), (465., 150.));
        let (region, image) = b
            .lens_image(b.marks().next().unwrap(), i, &mosaic::Cache::default())
            .unwrap();
        let opacity = |x: u32, y: u32| {
            image.rgba()[(((y - region.y) * region.w + x - region.x) * 4 + 3) as usize]
        };
        assert_eq!(opacity(150, 150), 0);
        assert!(opacity(215, 150) > 0 && opacity(300, 150) > opacity(215, 150));
        assert_eq!(opacity(400, 150), 255);
        drag(&mut b, (475., 225.), (500., 250.));
        assert!(b.marks().next().unwrap().style.geometry.zoom > 1.5);
        b.undo(false);
        assert_eq!(b.marks().next().unwrap().style.geometry.zoom, 1.5);
    }

    #[test]
    fn double_click_only_cycles_a_detached_lens_and_undo_restores_the_connector() {
        use lens::Connector::*;
        let mut b = board(Tool::Line);
        b.command(Tool::Shape(Magnifier));
        drag(&mut b, (100., 100.), (200., 200.));
        let i = b.active_marks().next().unwrap().0;
        b.focused = vec![i];
        let mode = |b: &Board| b.marks().next().unwrap().style.geometry.lens_link;
        let double = |b: &mut Board, p| {
            drag(b, p, p);
            drag(b, p, p);
        };
        double(&mut b, (215., 150.));
        assert_eq!(mode(&b), Gradient);
        drag(&mut b, (215., 150.), (465., 150.));
        let original = b.render(b.full())[(400, 150)];
        for style in [Tangents, Edge, Gradient] {
            double(&mut b, (400., 150.));
            assert_eq!(mode(&b), style);
            assert_eq!(b.render(b.full())[(400, 150)], original);
        }
        b.undo(false);
        assert_eq!(mode(&b), Edge);
    }

    #[test]
    fn loop_arrow_jitter_is_stable_and_only_changes_the_loop() {
        let mut b = board(Tool::Arrow);
        b.command(Tool::Shape(Fun));
        drag(&mut b, (100., 120.), (365., 200.));
        let mut m = b.marks().next().unwrap().clone();
        let path = |m: &Mark| {
            let mut p = Vec::new();
            m.path(|_, pt| p.push(pt));
            p
        };
        let first = path(&m);
        assert_eq!(first, path(&m));
        m.seed = m.seed.wrapping_add(1);
        let second = path(&m);
        assert_eq!(first[0], second[0]);
        assert_ne!(first[79], second[79]);
        assert_eq!(first.last(), second.last());
    }

    #[test]
    fn soft_pen_uses_sample_speed_and_suppresses_dashes() {
        let mut b = board(Tool::Pen);
        b.command(Tool::Shape(Soft));
        b.command(Tool::Dashed);
        drag(&mut b, (100., 140.), (285., 140.));
        let mut m = b.marks().next().unwrap().clone();
        assert!(m.filled() && !m.dashed());
        let points = |m: &Mark| {
            let mut p = Vec::new();
            m.path(|_, pt| p.push(pt));
            p
        };
        m.ticks = vec![0, 10];
        let fast = points(&m);
        m.ticks = vec![0, 3000];
        let slow = points(&m);
        assert!(dist(slow[1], m.points[1]) > dist(fast[1], m.points[1]));
    }
}
