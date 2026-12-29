//! The image editor owns a persistent annotation host. Changes to the
//! underlying collage replace its bitmap, never its shapes or undo history.
use super::*;
use crate::desktop::history;
use toolbar::Rail;
mod anchor;

#[derive(Default)]
pub(in crate::desktop) struct Layer {
    board: Option<Box<Board>>,
    native_size: bool,
    pending: Option<Tool>,
    pressed: Option<Tool>,
    over: bool,
    focus: bool,
    configured: bool,
    anchors: anchor::Anchors,
    anchor_mode: bool,
    editing_color: bool,
    trace: trace::Trace,
    layout_press: bool,
    layout_key: bool,
}

pub(in crate::desktop) enum Command {
    None,
    FullPreview,
    Mode(bool),
    Leave,
    LayoutUndo,
    LayoutRedo,
    Save,
}

pub(in crate::desktop) struct Placement {
    pub canvas: Rect,
    pub image: Rect,
    pub pixels: (u32, u32),
    pub inspector: Rect,
    pub mode: Option<bool>,
    pub can_split: bool,
    pub can_undo: bool,
    pub ready: bool,
}

impl Placement {
    fn rail(&self, b: &Board) -> Rail {
        Rail {
            view: View {
                bounds: self.image,
                scale: (
                    self.image.w / b.full().w as f32,
                    self.image.h / b.full().h as f32,
                ),
            },
            canvas: self.canvas,
            inspector: self.inspector,
            mode: self.mode,
            can_split: self.can_split,
            can_undo: self.can_undo,
            loaded: self.ready,
        }
    }
}

impl Layer {
    pub(in crate::desktop) fn take_tool_color(&mut self) -> Option<u32> {
        self.board.as_deref_mut()?.take_tool_color()
    }

    pub(in crate::desktop) fn take_tool_style(&mut self) -> Option<ToolStyle> {
        self.board.as_deref_mut()?.take_tool_style()
    }

    pub(in crate::desktop) fn configure(&mut self, cfg: &crate::desktop::ToolsConfig) {
        self.blank();
        if let Some(b) = self.board.as_deref_mut() {
            b.configure_toolbar(cfg);
            if !self.configured {
                if cfg.remember_tool_style {
                    b.restore_tool_style(cfg.tool_style);
                }
                b.configure_initial();
                self.focus = true;
                self.configured = true;
            }
        }
    }

    // Only the accepted, full-size source changes this transform. Panning,
    // zooming, stale previews and viewport filters stay out of edit history.
    pub(in crate::desktop) fn reframe(&mut self, scale: Point, shift: Point) {
        if !self.native_size || (scale == (1., 1.) && shift == (0., 0.)) {
            return;
        }
        let Some(b) = self.board.as_deref_mut() else {
            return;
        };
        b.cancel_drag();
        self.trace.finish(b, false);
        b.finish_arrow_path();
        let transform = |m: &mut Mark| {
            for xy in &mut m.points {
                *xy = (xy.0 * scale.0 + shift.0, xy.1 * scale.1 + shift.1);
            }
            if scale != (1., 1.) {
                m.width = (m.width * (scale.0 + scale.1) * 0.5).clamp(0.5, 256.);
            }
        };
        for edit in b.edits.iter_mut().chain(&mut b.redo) {
            match edit {
                Edit::Mark(m) | Edit::Rubbed(m) | Edit::Change(_, m) => transform(m),
                Edit::Transform(items) => {
                    for (_, m) in items {
                        transform(m);
                    }
                }
                Edit::Paste(_, items) => {
                    for m in items {
                        transform(m);
                    }
                }
                Edit::Shift(_, delta) => {
                    delta.0 *= scale.0;
                    delta.1 *= scale.1;
                }
                _ => {}
            }
        }
        for m in b.text.iter_mut().chain(&mut b.copied_marks) {
            transform(m);
        }
    }

    pub(in crate::desktop) fn set_anchor_mode(&mut self, enabled: bool) {
        self.anchor_mode = enabled;
        if let Some(b) = self.board.as_deref_mut() {
            b.anchor_mode = enabled;
        }
        self.anchors.set(enabled);
    }
    pub(in crate::desktop) fn editing_field(&self) -> bool {
        self.editing_color
            || self.board.as_deref().is_some_and(|b| {
                b.text.is_some()
                    || b.watermark.focused()
                    || b.typography.serial.is_some()
                    || b.typography.popup.is_some()
                    || b.palette
                    || b.number.is_some()
            })
    }
    pub(in crate::desktop) fn accepts_paste(&self) -> bool {
        self.focus
            && !self.editing_field()
            && !self.trace.active()
            && self.pressed.is_none()
            && self
                .board
                .as_ref()
                .is_none_or(|b| b.drag.is_none() && !b.geometry.arrow.active())
    }
    pub(in crate::desktop) fn paste_marks(&mut self) {
        if let Some(b) = self.board.as_deref_mut() {
            b.paste_selected();
        }
    }

    pub(in crate::desktop) fn blank(&mut self) {
        if self.board.is_none()
            && let Some(src) = Bitmap::from_rgba(1, 1, vec![0u8; 4])
        {
            self.set_source(src, (1, 1));
        }
    }
    // Decide the owner on mouse down, before the layout editor starts a
    // move. A previous frame's hover can refer to a different tool.
    pub(in crate::desktop) fn intercepts(&mut self, ui: &Ui<'_>, area: &Placement) -> bool {
        let Some(b) = self.board.as_deref() else {
            return false;
        };
        let rail = area.rail(b);
        self.over = ui
            .pointer()
            .is_some_and(|pt| Toolbar::for_collage(b, ui.window_size(), rail).contains(pt));
        let on_mark = area.mode.is_none()
            && ui.pointer().is_some_and(|pt| {
                inside(area.canvas, pt)
                    && (self.anchors.hit(b, rail.view, pt)
                        || b.group_cursor(rail.view, pt).is_some()
                        || inside(area.image, pt)
                            && b.marks()
                                .any(|m| m.touches(rail.view.pixel(pt), 6. / rail.view.scale.0)))
            });
        let owns = self.over
            || self.pressed.is_some()
            || self.pending.is_some()
            || b.palette
            || on_mark && ui.input().pressed
            || b.tool != Tool::Move
            || b.drag.is_some();
        if ui.input().pressed {
            self.layout_press = !owns;
        } else if ui.input().cancel || !ui.input().down && !ui.input().released {
            self.layout_press = false;
        }
        owns
    }

    pub(in crate::desktop) fn layout_selection(
        &mut self,
        area: &Placement,
        selection: Option<(Rect, bool)>,
        key_handled: bool,
        ui: &mut Ui<'_>,
    ) {
        self.layout_key = key_handled;
        let Some(b) = self.board.as_deref_mut() else {
            return;
        };
        if let Some((bounds, add)) = selection {
            let view = area.rail(b).view;
            let old = if add {
                std::mem::take(&mut b.focused)
            } else {
                Vec::new()
            };
            b.marquee(
                view.pixel((bounds.x, bounds.y)),
                view.pixel((bounds.right(), bounds.bottom())),
                view.scale,
            );
            for id in old {
                if !b.focused.contains(&id) {
                    b.focused.push(id);
                }
            }
            self.focus = true;
            ui.request_repaint();
        } else if self.layout_press
            && ui.input().pressed
            && !ui.input().shift
            && !ui.input().command
            && ui.pointer().is_some_and(|p| inside(area.canvas, p))
        {
            b.focused.clear();
            b.group_angle = 0.;
        }
    }

    pub(in crate::desktop) fn selecting_mark(&self) -> bool {
        !self.layout_press
            && !self.over
            && self.board.as_ref().is_some_and(|b| !b.focused.is_empty())
    }
    pub(in crate::desktop) fn over_tools(&self) -> bool {
        self.over
    }
    pub(in crate::desktop) fn inspector(&self) -> Option<&'static str> {
        let b = self.board.as_ref()?;
        if b.focused.len() > 1 && b.tool == Tool::Move {
            return Some(tr("图片编辑"));
        }
        if b.tool.slot() == Tool::Box {
            return Some(tr("形状"));
        }
        let tool = b.tool;
        tool.annotation().then(|| tool.label())
    }
    pub(in crate::desktop) fn full_preview(&self) -> bool {
        self.native_size
    }
    pub(in crate::desktop) fn set_source(&mut self, source: Bitmap, size: (u32, u32)) {
        self.native_size = source.size() == size && (self.native_size || self.pending.is_some());
        // Small images need no upscale, but their next replacement may be
        // larger. Only pin full resolution after the first drawing action.
        let b = self.board.get_or_insert_with(|| {
            // Recall opens on the pen. ImageEdit starts in layout selection
            // mode, including while its first file is still loading.
            let mut b = Board::from_recall(source.clone());
            b.tool = Tool::Move;
            Box::new(b)
        });
        b.file = true;
        b.embedded = true;
        b.anchor_mode = self.anchor_mode;
        b.source = source;
        b.selected = Some(b.full());
        b.filters = Default::default();
        b.patina.invalidate();
        if self.native_size
            && let Some(tool) = self.pending.take()
        {
            b.command(tool);
        }
    }

    pub(in crate::desktop) fn deactivate(&mut self) {
        if let Some(b) = self.board.as_mut() {
            b.cancel_drag();
            self.trace.finish(b, false);
            self.editing_color = false;
            b.command(Tool::Move);
        }
        self.focus = false;
        self.over = false;
        self.pressed = None;
        self.pending = None;
    }

    pub(in crate::desktop) fn export(&mut self) -> Option<RgbaImage> {
        let b = self.board.as_mut()?;
        self.trace.finish(b, false);
        b.finish_arrow_path();
        b.commit_text();
        b.finish_watermark();
        if b.tool != Tool::Patina && b.marks().next().is_none() && b.watermark.style.text.is_empty()
        {
            return None;
        }
        Some(b.render(b.full()))
    }

    pub(in crate::desktop) fn choose_pen(&mut self) {
        self.pending = Some(Tool::Pen);
        self.native_size = true;
        self.focus = true;
    }

    pub(in crate::desktop) fn ui(&mut self, ui: &mut Ui<'_>, area: Placement) -> Command {
        let Some(b) = self.board.as_deref_mut() else {
            return Command::None;
        };
        let (w, h) = ui.window_size();
        let size = (w, h);
        let mut rail = area.rail(b);
        rail.can_undo |= self.trace.active() || b.geometry.arrow.active();
        let view = rail.view;
        let bar = Toolbar::for_collage(b, size, rail);
        let pt = ui.pointer();
        let hit = pt.and_then(|p| bar.hit(p));
        self.over = pt.is_some_and(|p| bar.contains(p));
        let in_main = pt.is_some_and(|p| inside(bar.panel, p));
        let on_canvas = pt.is_some_and(|p| {
            inside(rail.canvas, p)
                && (p.1 > rail.canvas.y + 45.
                    || (p.0 > rail.canvas.x + 110.
                        && p.0
                            < rail.canvas.right() - if rail.canvas.w >= 286. { 171. } else { 86. }))
        });
        let on_image = on_canvas && pt.is_some_and(|p| inside(view.bounds, p));
        if ui.input().pressed {
            self.focus = on_image
                || self.over
                || self.layout_press && pt.is_some_and(|p| inside(area.canvas, p));
            self.pressed = if in_main { hit } else { None };
            if self.focus {
                ui.clear_focus();
                b.copy_error = None;
            } else if b.drag.is_none() {
                b.commit_text();
                b.finish_watermark();
                b.close_picker();
                b.typography.popup = None;
            }
        }
        let mut action = Command::None;
        if ui.input().cancel {
            self.pressed = None;
        }
        let button = self.pressed.is_some() || (in_main && b.drag.is_none());
        let released = if ui.input().released {
            self.pressed.take().filter(|t| in_main && hit == Some(*t))
        } else {
            None
        };
        let field = self.editing_color && !(ui.input().pressed && (!self.over || hit.is_some()));
        let keys = self.focus
            && !field
            && !self.layout_key
            && !self.layout_press
            && b.text.is_none()
            && !b.watermark.focused()
            && b.number.is_none()
            && b.typography.popup.is_none()
            && b.typography.serial.is_none()
            && !b.palette
            && b.drag.is_none();
        let canvas =
            !self.layout_key && !self.layout_press && area.ready && area.mode.is_none() && !field;
        let anchor_input = canvas
            && !self.trace.active()
            && !b.geometry.arrow.active()
            && self
                .anchors
                .input(b, view, ui, pt.filter(|_| !self.over && on_canvas));
        let save = keys && area.ready && ui.shortcut_pressed(cpui::Shortcut::command('s'));
        let clear = keys
            && (ui.input().keys.contains(&Key::Cut)
                || ui.shortcut_pressed(cpui::Shortcut::command('x')));
        let cycle = keys && ui.input().keys.contains(&Key::Tab);
        let trace_input = canvas
            && !clear
            && !cycle
            && !save
            && !anchor_input
            && !button
            && self
                .trace
                .input(b, view, ui, pt.filter(|_| !self.over && on_image), keys);
        let mut handled = false;
        let keyboard = if !keys || anchor_input || trace_input {
            None
        } else if ui.input().keys.contains(&Key::Undo) {
            Some(Tool::Undo)
        } else if ui.input().keys.contains(&Key::Redo) {
            if !b.redo.is_empty()
                || b.patina.redo
                || b.edits.iter().any(|e| matches!(e, Edit::Rubbed(_)))
            {
                b.undo(true);
            } else {
                action = Command::LayoutRedo;
            }
            ui.request_repaint();
            handled = true;
            None
        } else if clear {
            Some(Tool::ClearCanvas)
        } else if save {
            action = Command::Save;
            handled = true;
            None
        } else if cycle {
            bar.next_collage_tool(b, rail)
        } else if area.ready && !ui.input().command {
            Tool::shortcut(ui.input()).filter(|t| bar.available(*t))
        } else {
            None
        };
        if let Some(t) = released.or(keyboard) {
            if t == Tool::Undo && b.geometry.arrow.active() {
                b.geometry.arrow.undo();
            } else if t == Tool::Undo && self.trace.active() {
                self.trace.undo();
            } else if !rail.disabled(b, t) || t == Tool::ClearCanvas && self.trace.active() {
                if t == Tool::ClearCanvas {
                    self.trace = Default::default();
                } else {
                    self.trace.finish(b, false);
                }
                b.commit_text();
                b.finish_watermark();
                b.close_picker();
                b.typography.popup = None;
                b.main_press = false;
                b.form_press = false;
                match t {
                    Tool::Crop | Tool::Full => {
                        self.pending = None;
                        b.command(Tool::Move);
                        action = Command::Mode(t == Tool::Crop);
                    }
                    Tool::Undo
                        if area.can_undo
                            && (b.edits.is_empty() && b.tool != Tool::Patina
                                || b.tool == Tool::Move && b.focused.is_empty()) =>
                    {
                        action = Command::LayoutUndo
                    }
                    Tool::Undo => {
                        b.command(Tool::Undo);
                    }
                    Tool::ClearCanvas => {
                        b.command(Tool::Move);
                        b.clear_annotations();
                    }
                    _ => {
                        action = Command::Leave;
                        if rail.active(b, t) && !(t == Tool::Watermark && b.tool != Tool::Watermark)
                        {
                            b.command(Tool::Move);
                        } else {
                            self.native_size = true;
                            if b.source.size() != area.pixels {
                                self.pending = Some(t);
                                action = Command::FullPreview;
                            } else {
                                b.command(t);
                            }
                        }
                    }
                }
            }
            ui.request_repaint();
        } else if !button
            && !handled
            && !field
            && !trace_input
            && !anchor_input
            && !self.layout_press
            && !self.layout_key
            && area.ready
            && (self.focus || self.over || b.drag.is_some() || b.palette)
            && (area.mode.is_none() || self.over)
        {
            let at = pt.filter(|_| {
                self.over || on_image || b.drag.is_some() || !b.group_sizes.is_empty() || b.palette
            });
            let empty_move = b.tool == Tool::Move
                && b.focused.is_empty()
                && b.drag.is_none()
                && !self.over
                && at.is_some_and(|p| {
                    !b.marks()
                        .any(|m| m.touches(view.pixel(p), 6. / view.scale.0))
                });
            if !(empty_move && ui.input().pressed) {
                if b.drag.is_some() || hit.is_some() || on_image && b.tool != Tool::Move {
                    ui.set_cursor(b.canvas_cursor(view, at, hit));
                }
                if let Some(output) = b.handle(ui, view, &bar, at) {
                    match output {
                        Output::Cancel => {
                            b.command(Tool::Move);
                        }
                        Output::Copy(img) => {
                            if history::copy_image(ui, img.width(), img.height(), img.as_raw())
                                .is_err()
                            {
                                b.show_error(tr("操作失败").into());
                            }
                        }
                        Output::Save(_) => action = Command::Save,
                        _ => {}
                    }
                }
                if b.tool != Tool::Move && !self.native_size {
                    self.native_size = true;
                    if b.source.size() != area.pixels {
                        action = Command::FullPreview;
                    }
                }
            }
        }
        self.trace.sync(b, view.scale.0);
        let tools = Toolbar::for_collage(b, size, rail);
        // The layout editor supplies the image. Clip only the ink, so the
        // controls remain accessible even when the image extends off-screen.
        let clip = rail.canvas.intersect(view.bounds);
        if clip.w > 0. && clip.h > 0. {
            ui.container(
                Style::stack()
                    .absolute()
                    .left(clip.x)
                    .top(clip.y)
                    .size(clip.w, clip.h)
                    .overflow_hidden(),
            )
            .children(|ui| {
                ui.container(
                    Style::stack()
                        .absolute()
                        .left(-clip.x)
                        .top(-clip.y)
                        .size(w, h),
                )
                .children(|ui| {
                    if b.tool == Tool::Patina {
                        b.preview_patina(ui, view);
                    } else {
                        b.watermark
                            .preview(ui, b.full(), view.bounds, b.tool == Tool::Watermark);
                    }
                    let filtered = b.draw_filters(ui, view);
                    let canvas = ui.canvas(w, h).pointer_events_none();
                    let editing = self.focus
                        && (b.tool == Tool::Text
                            || b.typography.serial.is_some()
                            || b.watermark.focused());
                    let canvas = if editing { canvas.ime() } else { canvas };
                    let input = canvas.paint(|p| {
                        b.draw(p, view, filtered);
                        self.trace.draw(view, p);
                        self.anchors.draw(b, view, p);
                    });
                    b.draw_preview(ui, view);
                    if editing && !input.focused() {
                        ui.focus(&input);
                        ui.request_repaint();
                    }
                });
            });
        }
        if let Some(message) = &b.copy_error {
            overlay(
                ui,
                Rect::new(
                    rail.canvas.x + 12.,
                    rail.canvas.y + 48.,
                    rail.canvas.w - 24.,
                    32.,
                ),
                |p| {
                    p.text(Font::ui(14.), (4., 4.), message, Color::hex(0xff383c));
                },
            );
        }
        tools.paint(ui, b, pt, false);
        self.editing_color = Toolbar::for_collage(b, size, rail).edit_shape_color(ui, b);
        self.trace.sync(b, view.scale.0);
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reframe_preserves_undo_deltas_and_both_mark_snapshots() {
        let mut layer = Layer::default();
        layer.blank();
        assert_eq!(layer.board.as_ref().unwrap().tool, Tool::Move);
        assert!(layer.inspector().is_none());
        layer.native_size = true;
        let b = layer.board.as_mut().unwrap();
        let m = Mark {
            style: Default::default(),
            type_style: Default::default(),
            highlight: Default::default(),
            angle: 0.,
            tool: Tool::Pen,
            color: 0,
            opacity: None,
            width: 3.,
            ticks: vec![],
            seed: 1,
            points: vec![(2., 4.)],
            label: String::new(),
        };
        b.edits.push(Edit::Mark(m.clone()));
        b.edits.push(Edit::Shift(vec![0], (7., 8.)));
        b.redo.push(Edit::Transform(vec![(0, m)]));
        layer.reframe((2., 2.), (3., 1.));
        let b = layer.board.as_ref().unwrap();
        let Edit::Transform(saved) = &b.redo[0] else {
            panic!()
        };
        assert_eq!(saved[0].1.points, vec![(7., 9.)]);
        assert_eq!(b.marks().next().unwrap().points, saved[0].1.points);
        assert!(matches!(&b.edits[1], Edit::Shift(_, p) if *p == (14., 16.)));
    }
}
