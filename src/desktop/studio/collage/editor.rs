//! Interactive preview and inspector for the image editor. View scale and
//! panning never change the exported pixels or the current document page.
mod dividers;
use super::*;
use crate::desktop::board::{
    ColorPopup,
    collage::{Command, Placement},
};
use cpui::{Color, Font, IconName as Icon, Key, Rect, Style};
use dividers::Divider;

#[derive(Default)]
pub(super) struct View {
    zoom: Option<f32>,
    offset: (f32, f32),
    drag: Option<(f32, f32)>,
    layers: bool,
    locked_ratio: Option<f64>,
    pub(super) divider: Divider,
    picker: Option<ColorPopup>,
    parameter_focus: bool,
}

fn icon(ui: &mut Ui<'_>, name: Icon, title: &str, enabled: bool) -> bool {
    ui.button(tr(title))
        .icon(name)
        .icon_only()
        .small()
        .ghost()
        .tooltip(tr(title))
        .disabled(!enabled)
        .clicked()
}

fn unit(ui: &mut Ui<'_>, label: &str, value: &mut u32, max: u32, suffix: &str) -> bool {
    let mut changed = false;
    ui.row().w_fill().gap(6).items_center().children(|ui| {
        ui.text(tr(label)).text_sm().truncate().w(84);
        changed = ui.slider(value, 0..=max).w_fill().changed();
        ui.text(format!("{value}{suffix}")).text_sm().w(46).muted();
    });
    changed
}

impl Collage {
    fn dimensions(&self) -> Option<(u32, u32)> {
        let part = self.parts.get(self.selected)?;
        if self.document {
            Some(self.settings.dimensions(part))
        } else {
            self.design.dimensions(&self.parts).ok()
        }
    }

    fn pages(&mut self, ui: &mut Ui<'_>) {
        let (mut swap, mut remove, mut turn, mut select) = (None, None, None, None);
        ui.scroll().fill().gap(4).children(|ui| {
            for (i, p) in self.parts.iter().enumerate() {
                ui.key(("part", i), |ui| {
                    ui.row().w_fill().gap(3).items_center().children(|ui| {
                        let active = if self.document {
                            i == self.selected
                        } else {
                            self.view.divider.selected(self.selected, i)
                        };
                        let label = (i + 1).to_string();
                        let b = ui.button(&label).small();
                        let clicked = if active {
                            b.primary().clicked()
                        } else {
                            b.ghost().clicked()
                        };
                        if clicked {
                            select = Some(i);
                        }
                        let (w, h) = p.size();
                        ui.text(&p.label)
                            .w_fill()
                            .truncate()
                            .text_sm()
                            .tooltip(format!("{} · {w} × {h}", p.label));
                        if icon(ui, Icon::RotateCcw, "旋转", true) {
                            turn = Some(i);
                        }
                        if icon(ui, Icon::ArrowUp, "上移", i > 0) && i > 0 {
                            swap = Some((i, i - 1));
                        }
                        if icon(ui, Icon::ArrowDown, "下移", i + 1 < self.parts.len())
                            && i + 1 < self.parts.len()
                        {
                            swap = Some((i, i + 1));
                        }
                        if icon(ui, Icon::Trash, "移除", true) {
                            remove = Some(i);
                        }
                    });
                });
            }
        });
        if let Some((a, b)) = swap {
            self.parts.swap(a, b);
            self.selected = b;
        } else if let Some(i) = remove {
            self.parts.remove(i);
            if self.selected > i {
                self.selected -= 1;
            }
        } else if let Some(i) = turn {
            self.parts[i].turns = (self.parts[i].turns + 3) % 4;
            self.selected = i;
        } else if let Some(i) = select {
            if self.document {
                self.selected = i;
            } else {
                self.view
                    .divider
                    .select(&mut self.selected, i, ui.input().shift);
                ui.request_repaint();
                return;
            }
        } else {
            return;
        }
        self.refresh();
        ui.request_repaint();
    }

    fn controls(&mut self, ui: &mut Ui<'_>) {
        let mut refresh = false;
        if self.document {
            ui.flow().w_fill().gap(4).children(|ui| {
                for format in [Format::Pdf, Format::Pptx] {
                    if choice(ui, format.label(), self.settings.format == format, false) {
                        self.settings.format = format;
                        self.status.clear();
                    }
                }
            });
            ui.flow().w_fill().gap(4).children(|ui| {
                for (paper, label) in [
                    (Paper::Original, "原始尺寸"),
                    (Paper::A4, "A4"),
                    (Paper::Wide, "16:9"),
                ] {
                    if choice(ui, tr(label), self.settings.paper == paper, false) {
                        self.settings.paper = paper;
                        refresh = true;
                    }
                }
            });
            refresh |= unit(ui, "页边距", &mut self.settings.margin, 400, " px");
            let mut quality = u32::from(self.settings.quality);
            if unit(ui, "质量", &mut quality, 100, "%") {
                self.settings.quality = quality.clamp(1, 100) as u8;
                self.status.clear();
            }
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                ui.text(tr("背景")).text_sm();
                ui.spacer();
                for (dark, label) in [(false, "白板"), (true, "黑板")] {
                    if choice(ui, tr(label), self.settings.dark == dark, false) {
                        self.settings.dark = dark;
                        refresh = true;
                    }
                }
            });
        } else {
            if let Some((mut w, mut h)) = self.dimensions().or(self.design.output) {
                ui.row().w_fill().items_center().gap(4).children(|ui| {
                    let x = ui
                        .number_input(&mut w, 1..=32768)
                        .no_steppers()
                        .small()
                        .w_fill()
                        .tooltip(tr("宽度"))
                        .changed();
                    if icon(ui, Icon::ArrowLeftRight, "调整大小", true) {
                        std::mem::swap(&mut w, &mut h);
                        self.design.fixed.swap(0, 1);
                        self.view.locked_ratio = self.view.locked_ratio.map(|r| 1. / r);
                        self.design.output = Some((w, h));
                        refresh = true;
                    }
                    let y = ui
                        .number_input(&mut h, 1..=32768)
                        .no_steppers()
                        .small()
                        .w_fill()
                        .tooltip(tr("高度"))
                        .changed();
                    let locked = self.view.locked_ratio.is_some();
                    if icon(
                        ui,
                        if locked { Icon::Lock } else { Icon::Unlock },
                        "缩放",
                        true,
                    ) {
                        self.view.locked_ratio = (!locked).then_some(w as f64 / h as f64);
                    }
                    if x || y {
                        self.design.fixed[0] |= x;
                        self.design.fixed[1] |= y;
                        if let Some(r) = self.view.locked_ratio {
                            if x {
                                h = ((w as f64 / r).round() as u32).clamp(1, 32768);
                            } else {
                                w = ((h as f64 * r).round() as u32).clamp(1, 32768);
                            }
                        }
                        self.design.output = Some((w, h));
                        refresh = true;
                    }
                });
            }
            refresh |= unit(ui, "外边框", &mut self.design.border, 400, " px");
            refresh |= unit(ui, "间距", &mut self.design.gap, 200, " px");
            refresh |= unit(ui, "圆角", &mut self.design.radius, 200, " px");
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                ui.text(tr("背景")).text_sm();
                ui.spacer();
                if let Some(anchor) =
                    ColorPopup::swatch(ui, self.design.background, self.design.opacity as u8)
                {
                    self.view.picker = Some(ColorPopup::new(
                        anchor,
                        self.design.background,
                        self.design.opacity as u8,
                        0,
                    ));
                    ui.request_repaint();
                }
            });
            refresh |= unit(ui, "背景不透明度", &mut self.design.opacity, 100, "%");
            refresh |= self
                .view
                .divider
                .controls(ui, &mut self.parts, self.selected, self.design);
            ui.text(tr("布局")).text_sm().muted();
            ui.flow().w_fill().gap(3).children(|ui| {
                for (layout, label) in [
                    (Layout::Horizontal, "横向拼接"),
                    (Layout::Vertical, "纵向拼接"),
                    (Layout::Grid, "网格拼图"),
                ] {
                    if choice(ui, tr(label), self.design.layout == layout, false) {
                        self.design.layout = layout;
                        self.design.cuts = Design::default().cuts;
                        refresh = true;
                    }
                }
            });
            if self.design.layout == Layout::Grid && self.parts.len() > 1 {
                let n = self.parts.len() as u32;
                let mut cols = if self.design.columns == 0 {
                    (n as f32).sqrt().ceil() as u32
                } else {
                    self.design.columns.min(n)
                };
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.text(tr("列数")).text_sm();
                    if ui.slider(&mut cols, 1..=n).w_fill().changed() {
                        self.design.columns = cols;
                        self.design.cuts = Design::default().cuts;
                        refresh = true;
                    }
                    ui.text(format!("{} × {}", cols, n.div_ceil(cols)))
                        .text_sm();
                });
            }
        }
        if refresh {
            self.refresh();
        }
    }

    fn canvas(&mut self, ui: &mut Ui<'_>, width: f32, height: f32, sidebar: f32) {
        let dark = ui.theme().is_dark();
        let base = Color::hex(if dark { 0x171717 } else { 0xf6f6f7 });
        let dots = Color::hex(if dark { 0xffffff } else { 0 }).alpha(0.05);
        let thumb = self.preview.as_ref();
        let (w, h) = self.dimensions().unwrap_or((1, 1));
        let fit = ((width - 32.) / w as f32)
            .min((height - 74.) / h as f32)
            .clamp(0.001, 1.);
        let scale = self.view.zoom.unwrap_or(fit);
        let (iw, ih) = (w as f32 * scale, h as f32 * scale);
        let bound = |delta: f32, full: f32, extent: f32| {
            let limit = if self.document {
                ((full - extent) * 0.5).max(0.)
            } else {
                ((full + extent) * 0.5 - 32.).max(0.)
            };
            delta.clamp(-limit, limit)
        };
        if !self.document
            && let Some(offset) =
                self.view
                    .divider
                    .take_anchor(&self.parts, self.design, scale, (width, height))
        {
            self.view.offset = offset;
        }
        let offset = &mut self.view.offset;
        offset.0 = bound(offset.0, iw, width);
        offset.1 = bound(offset.1, ih, height - 40.);
        self.view.divider.anchor_shortcut(
            ui,
            self.document
                || self.view.picker.is_some()
                || self.ink.editing_field()
                || self.view.parameter_focus,
        );
        self.ink.set_anchor_mode(self.view.divider.anchor_mode());
        let ink_input = if self.document || self.view.picker.is_some() {
            false
        } else {
            let area = self.ink_placement(ui, width, height, sidebar);
            self.ink.intercepts(ui, &area)
        };
        let offset = &mut self.view.offset;
        let left = (width - iw) * 0.5 + offset.0;
        let top = (height - ih) * 0.5 + offset.1;
        let img = Rect::new(left.round(), top.round(), iw, ih);
        let mut open = false;
        let mut resize = false;
        let surface = ui.theme().surface;
        ui.container(
            Style::stack()
                .size(width, height)
                .overflow_hidden()
                .rounded(16.),
        )
        .children(|ui| {
            ui.canvas(width, height).paint(|p| {
                p.rounded(Rect::new(0., 0., width, height), 16., base);
                let gx = left.rem_euclid(40.);
                let gy = top.rem_euclid(40.);
                for x in (gx as i32..width as i32).step_by(40) {
                    for y in (gy as i32..height as i32).step_by(40) {
                        let (x, y) = (x as f32, y as f32);
                        p.line((x - 2., y), (x + 2., y), 1., dots);
                        p.line((x, y - 2.), (x, y + 2.), 1., dots);
                    }
                }
                if self.parts.is_empty() && self.pending.is_none() {
                    let label = tr("选择布局或拖入图片开始创作");
                    let mut font = Font::ui(14.);
                    if p.measure(font, label) > width - 16. {
                        font = Font::ui(12.);
                    }
                    let label = if p.measure(font, label) > width - 16. {
                        tr("添加文件")
                    } else {
                        label
                    };
                    p.text(
                        font,
                        ((width - p.measure(font, label)) * 0.5, height * 0.5 - 8.),
                        label,
                        p.theme().muted_foreground,
                    );
                }
            });
            if let Some(image) = thumb {
                ui.container(Style::row().absolute().left(img.x).top(img.y).size(iw, ih))
                    .children(|ui| {
                        ui.image(image).size(iw, ih);
                    });
            }
            let response = ui.canvas(width, height).track_pointer().paint(|_| {});
            if self.view.picker.is_none()
                && (!ink_input || self.view.divider.dragging())
                && !self.document
                && (thumb.is_some() || self.parts.is_empty())
                && (self.view.drag.is_none() || ui.input().released)
            {
                resize = self.view.divider.interact(
                    &mut self.parts,
                    &mut self.selected,
                    &mut self.design,
                    img,
                    scale,
                    thumb,
                    self.view.locked_ratio.is_some(),
                    ui,
                    &response,
                );
            }
            if response.clicked()
                && self.parts.is_empty()
                && !ink_input
                && !self.view.divider.capturing()
            {
                open = true;
            }
            if ((!self.view.divider.capturing() && ui.input().down) || ui.input().middle_down)
                && let Some(point) = ui.pointer()
            {
                if ((response.pressed() && ui.input().pressed)
                    || (response.hovered() && ui.input().middle_pressed))
                    && !ink_input
                {
                    self.view.drag = Some(point);
                }
                if let Some(prev) = self.view.drag {
                    offset.0 += point.0 - prev.0;
                    offset.1 += point.1 - prev.1;
                    self.view.drag = Some(point);
                    if point != prev {
                        ui.request_repaint();
                    }
                }
            } else {
                self.view.drag = None;
            }
            let mut change = 1.;
            if !self.ink.over_tools()
                && (!self.view.divider.uses_wheel() || ui.input().command)
                && response.hovered()
                && ui.input().scroll != 0.
            {
                change = if ui.input().scroll > 0. { 1.1 } else { 0.9 };
            }
            ui.container(
                Style::row()
                    .absolute()
                    .top(9.)
                    .left(9.)
                    .gap(2.)
                    .p(4.)
                    .bg(surface)
                    .rounded(10.),
            )
            .children(|ui| {
                if self.document {
                    if icon(ui, Icon::Layers, "页码", !self.parts.is_empty()) {
                        self.view.layers = !self.view.layers;
                    }
                } else {
                    self.view.divider.board_buttons(ui, &mut self.view.layers);
                }
            });
            ui.container(
                Style::row()
                    .absolute()
                    .top(9.)
                    .right(9.)
                    .p(4.)
                    .gap(2.)
                    .bg(surface)
                    .rounded(10.),
            )
            .children(|ui| {
                if width >= 286. {
                    if icon(ui, Icon::Expand, "适应窗口", thumb.is_some()) {
                        self.view.zoom = None;
                        *offset = (0., 0.);
                    }
                    if icon(ui, Icon::ZoomOut, "缩小", thumb.is_some()) {
                        change = 0.8;
                    }
                    if icon(ui, Icon::ZoomIn, "放大", thumb.is_some()) {
                        change = 1.25;
                    }
                }
                if thumb.is_some()
                    && ui
                        .button(format!("{:.0}%", scale * 100.))
                        .small()
                        .tooltip(tr("实际尺寸"))
                        .clicked()
                {
                    self.view.zoom = Some(1.);
                    *offset = (0., 0.);
                }
            });
            if thumb.is_some() {
                if change != 1. {
                    let next =
                        (scale * change).clamp(fit * 0.4, (16000. / w.max(h) as f32).clamp(1., 5.));
                    if !self.document
                        && response.hovered()
                        && let Some((x, y)) = ui.pointer()
                    {
                        let canvas = response.rect();
                        let factor = next / scale;
                        let ax = x - canvas.x - width * 0.5;
                        let ay = y - canvas.y - height * 0.5;
                        *offset = (ax - (ax - offset.0) * factor, ay - (ay - offset.1) * factor);
                    }
                    self.view.zoom = Some(next);
                    ui.request_repaint();
                }
            }
        });
        if resize {
            self.refresh();
        }
        if open {
            pick_files(ui);
        }
    }

    fn save_as(&mut self, ui: &mut Ui<'_>, target: SaveAs) {
        self.saving = Some(target);
        let (id, label, ext) = target.dialog();
        ui.show_file_dialog(
            id,
            FileDialog::save_file()
                .file_name(file_name(ext))
                .filter(label, &[ext]),
        );
    }

    fn ink_placement(&self, ui: &Ui<'_>, width: f32, height: f32, sidebar: f32) -> Placement {
        let (w, h) = self.dimensions().unwrap_or((1, 1));
        let fit = ((width - 32.) / w as f32)
            .min((height - 74.) / h as f32)
            .clamp(0.001, 1.);
        let scale = self.view.zoom.unwrap_or(fit);
        let (iw, ih) = (w as f32 * scale, h as f32 * scale);
        let image = Rect::new(
            12. + ((width - iw) * 0.5 + self.view.offset.0).round(),
            12. + ((height - ih) * 0.5 + self.view.offset.1).round(),
            iw,
            ih,
        );
        Placement {
            canvas: Rect::new(12., 12., width, height),
            image,
            pixels: (w, h),
            inspector: Rect::new(width + 28., 88., sidebar, ui.window_size().1 - 186.),
            mode: self.view.divider.mode(),
            can_split: self.view.divider.can_split(&self.parts, self.selected),
            can_undo: self.view.divider.can_undo(),
            ready: self.preview.is_some()
                && !self.dirty
                && self.rendering.is_none()
                && self.pending.is_none(),
        }
    }

    fn ink_layer(&mut self, ui: &mut Ui<'_>, width: f32, height: f32, sidebar: f32) {
        if self.parts.is_empty() {
            self.ink.blank();
        }
        let area = self.ink_placement(ui, width, height, sidebar);
        self.ink.set_anchor_mode(self.view.divider.anchor_mode());
        let handled = self.view.divider.take_clipboard_handled();
        if !handled
            && !self.view.parameter_focus
            && (self.ink.accepts_paste() || self.parts.is_empty())
            && ui.shortcut_pressed(cpui::Shortcut::command('v'))
        {
            let at = ui
                .pointer()
                .filter(|&(x, y)| {
                    x >= area.canvas.x
                        && y >= area.canvas.y
                        && x < area.canvas.right()
                        && y < area.canvas.bottom()
                })
                .unwrap_or((area.canvas.x + width * 0.5, area.canvas.y + height * 0.5));
            self.paste_image(ui, at);
            return;
        }
        self.ink
            .layout_selection(&area, self.view.divider.take_marquee(), handled, ui);
        let action = self.ink.ui(ui, area);
        if ui.input().pressed
            && !ui.input().shift
            && !ui.input().command
            && self.ink.selecting_mark()
        {
            self.view.divider.clear_selection();
        }
        match action {
            Command::None => return,
            Command::Mode(split) => self.view.divider.select_mode(split),
            Command::Leave => self.view.divider.leave(),
            Command::FullPreview => {
                self.view.divider.leave();
                self.refresh();
            }
            Command::LayoutUndo => {
                if self.view.divider.undo(&mut self.parts) {
                    self.refresh();
                }
            }
            Command::LayoutRedo => {
                if self.view.divider.redo(&mut self.parts) {
                    self.refresh();
                }
            }
            Command::Save => self.save_as(ui, SaveAs::Image(self.still)),
        }
        ui.request_repaint();
    }

    fn sidebar(&mut self, ui: &mut Ui<'_>, width: f32) {
        ui.column()
            .w(width)
            .h(cpui::Sizing::FILL)
            .gap(10)
            .children(|ui| {
                ui.flow().w_fill().gap(4).children(|ui| {
                    for (document, label) in [(false, "创建拼图"), (true, "合并文档")] {
                        if choice(
                            ui,
                            tr(label),
                            self.document == document,
                            document && self.parts.len() > MAX_PAGES,
                        ) {
                            self.document = document;
                            self.ink.deactivate();
                            self.view.divider.leave();
                            self.view.zoom = None;
                            self.refresh();
                        }
                    }
                });
                if !self.document
                    && let Some(label) = self.ink.inspector()
                {
                    ui.text(label).text_sm().muted();
                    ui.spacer();
                } else {
                    ui.scroll().fill().gap(8).scrollbar_gutter().children(|ui| {
                        ui.row().w_fill().items_center().children(|ui| {
                            ui.text(tr("尺寸")).text_sm().muted();
                            ui.spacer();
                            if let Some((w, h)) = self.dimensions() {
                                ui.text(format!("{w} × {h} px")).text_sm();
                            }
                            if icon(ui, Icon::RotateCcw, "重置", true) {
                                self.view.zoom = None;
                                if self.document {
                                    self.settings = Settings::default();
                                } else {
                                    self.design = Design::default();
                                    self.view.divider.reset(&mut self.parts);
                                    self.view.locked_ratio = None;
                                }
                                self.refresh();
                            }
                        });
                        self.controls(ui);
                    });
                }
                if !self.status.is_empty() {
                    ui.text(&self.status)
                        .w_fill()
                        .text_sm()
                        .truncate()
                        .tooltip(&self.status);
                }
                ui.row().w_fill().items_center().gap(3).children(|ui| {
                    if ui
                        .button(tr("添加文件"))
                        .icon(Icon::Plus)
                        .small()
                        .outline()
                        .disabled(self.parts.len() >= MAX_PAGES)
                        .tooltip(tr(LIMIT))
                        .clicked()
                    {
                        pick_files(ui);
                    }
                    ui.spacer();
                    ui.text(format!(
                        "{} / {}",
                        self.parts.len(),
                        if self.parts.len() > MAX_PAGES {
                            MAX_CONTAINERS
                        } else {
                            MAX_PAGES
                        }
                    ))
                    .text_sm()
                    .muted();
                    if icon(ui, Icon::Trash, "清空", !self.parts.is_empty()) {
                        self.parts.clear();
                        self.view = View::default();
                        self.refresh();
                    }
                });
                ui.row().w_fill().items_center().gap(4).children(|ui| {
                    if ui.button(tr("取消")).small().ghost().clicked() {
                        ui.close_window();
                    }
                    ui.spacer();
                    let ready = self.preview.is_some() && self.rendering.is_none() && !self.dirty;
                    if !self.document && icon(ui, Icon::Edit, "图片编辑", ready) {
                        self.view.divider.leave();
                        self.ink.choose_pen();
                        self.refresh();
                    }
                    if ui
                        .button(tr(if self.document { "导出" } else { "保存" }))
                        .icon(Icon::Save)
                        .primary()
                        .small()
                        .disabled(!ready)
                        .clicked()
                    {
                        let target = if self.document {
                            SaveAs::Document(self.settings)
                        } else {
                            SaveAs::Image(self.still)
                        };
                        self.save_as(ui, target);
                    }
                });
            });
    }

    pub(crate) fn ui(&mut self, ui: &mut Ui<'_>) -> Option<Request> {
        if let Some(req) = self.poll(ui) {
            return Some(req);
        }
        if self.pending.is_some() || self.saving.is_some() {
            ui.row().fill().center().children(|ui| {
                ui.spinner();
            });
            return None;
        }
        self.pump_preview(ui);
        let (w, h) = ui.window_size();
        let sidebar = if w < 670. { 237. } else { 267. };
        let width = (w - 40. - sidebar).max(170.);
        let height = (h - 24.).max(200.);
        let layers = (self.view.layers != self.document) && !self.parts.is_empty();
        let canvas_h = if layers {
            height - (height * 0.28).clamp(96., 175.)
        } else {
            height
        };
        let picking = self.view.picker.is_some();
        if ui.input().pressed && !picking {
            self.view.parameter_focus = ui.pointer().is_some_and(|p| p.0 > 12. + width);
        }
        if let Some(picker) = &mut self.view.picker {
            picker.place(Rect::new(0., 0., w, h), 12. + width);
            if let Some((rgb, percent)) = picker.input(ui) {
                self.design.background = rgb;
                self.design.opacity = percent as u32;
                self.refresh();
            }
        }
        if !picking && ui.shortcut_pressed(cpui::Shortcut::command('o')) {
            pick_files(ui);
        }
        if !picking
            && self.document
            && !self.view.parameter_focus
            && ui.shortcut_pressed(cpui::Shortcut::command('v'))
        {
            self.paste_image(ui, (0., 0.));
        }
        if !picking && self.document && !self.parts.is_empty() {
            let index = self.selected;
            if ui.take_key(Key::PageDown) {
                self.selected = (index + 1).min(self.parts.len() - 1);
            } else if ui.take_key(Key::PageUp) {
                self.selected = index.saturating_sub(1);
            }
            if self.selected != index {
                self.refresh();
            }
        }
        ui.row()
            .fill()
            .gap(16)
            .p(12)
            .disabled(picking)
            .children(|ui| {
                ui.column().w(width).h(height).gap(6).children(|ui| {
                    self.canvas(ui, width, canvas_h, sidebar);
                    if layers {
                        self.pages(ui);
                    }
                });
                self.sidebar(ui, sidebar);
            });
        if !self.document && !picking && self.saving.is_none() {
            ui.container(Style::stack().absolute().left(0.).top(0.).size(w, h))
                .children(|ui| {
                    self.ink_layer(ui, width, canvas_h, sidebar);
                });
        }
        if let Some(picker) = &mut self.view.picker {
            if picker.open() {
                picker.place(Rect::new(0., 0., w, h), 12. + width);
                let dark = ui.theme().is_dark();
                picker.paint(ui, dark);
            } else {
                self.view.picker = None;
            }
        }
        if self.dirty && self.rendering.is_none() {
            ui.request_repaint();
        }
        None
    }
}

fn pick_files(ui: &mut Ui<'_>) {
    ui.show_file_dialog(
        PICK,
        FileDialog::open_files().filter(
            "PNG / JPEG / WebP / BMP / GIF / TIFF / PDF",
            &[
                "png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff", "pdf",
            ],
        ),
    );
}
