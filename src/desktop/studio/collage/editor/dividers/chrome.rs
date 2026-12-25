use super::*;
use crate::desktop::board::toolbar::symbol;
use cpui::Painter;
pub(super) const ACTIVE: Color = Color::hex(0x34c759);

pub(super) fn dot(p: &mut Painter<'_>, at: Point) {
    p.rounded(
        Rect::new(at.0 - 5., at.1 - 5., 10., 10.),
        5.,
        Color::hex(0).alpha(0.25),
    );
    p.rounded(
        Rect::new(at.0 - 4., at.1 - 4., 8., 8.),
        4.,
        Color::hex(0xffffff),
    );
    p.circle(at, 4., 1.5, ACTIVE);
}
pub(super) fn edge(p: &mut Painter<'_>, poly: &[Point], color: Color) {
    for (&a, &b) in poly.iter().zip(poly.iter().cycle().skip(1)) {
        p.line(a, b, 1., color);
    }
}

pub(super) fn frame(p: &mut Painter<'_>, r: Rect) {
    edge(p, &partition::rectangle(r), ACTIVE);
    for corner in partition::rectangle(r) {
        dot(p, corner);
    }
}

impl Divider {
    pub(in super::super) fn controls(
        &mut self,
        ui: &mut Ui<'_>,
        parts: &mut [Part],
        selected: usize,
        design: Design,
    ) -> bool {
        let active = (!self.no_selection).then(|| parts.get(selected)).flatten();
        let split = !self.extra.is_empty() || active.is_some_and(|p| !p.group.lines.is_empty());
        let group = active.and_then(|p| p.group.grid.as_ref());
        if let Some(grid) = group {
            self.kind = grid.kind;
            self.counts = Some(grid.count);
        }
        let mut count = self.counts.unwrap_or_else(|| self.kind.counts());
        let mut changed = false;
        ui.text(tr("添加布局")).text_sm().muted();
        ui.row().w_fill().gap(6).disabled(split).children(|ui| {
            for (kind, glyph, label) in [
                (Kind::Free, '\u{e68c}', "自由布局"),
                (Kind::TopBottom, '\u{e68e}', "上和下"),
                (Kind::LeftRight, '\u{e68d}', "左和右"),
            ] {
                let r = ui.canvas(60., 60.).paint(|p| {
                    let c = if p.response().hovered() && !split {
                        p.theme().muted_foreground
                    } else if kind == self.kind {
                        p.theme().foreground
                    } else if p.theme().is_dark() {
                        Color::hex(0x333333)
                    } else {
                        Color::hex(0xd4d4d8)
                    };
                    symbol(p, glyph, (30., 30.), 48., c);
                });
                ui.tooltip(&r, tr(label));
                if !split && r.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if !split && r.clicked() {
                    if !(kind == Kind::Free && group.is_some()) {
                        count = kind.counts();
                    }
                    self.kind = kind;
                    changed = true;
                }
            }
        });
        let labels = match self.kind {
            Kind::Free => ["行数", "列数"],
            Kind::TopBottom => ["顶部", "底部"],
            Kind::LeftRight => ["左", "右"],
        };
        ui.row()
            .w_fill()
            .gap(4)
            .items_center()
            .disabled(split)
            .children(|ui| {
                for (i, label) in labels.into_iter().enumerate() {
                    ui.text(tr(label))
                        .text_sm()
                        .w(38)
                        .truncate()
                        .tooltip(tr(label));
                    changed |= ui
                        .number_input(&mut count[i], 1..=6)
                        .no_steppers()
                        .small()
                        .w_fill()
                        .changed();
                }
            });
        if split || !changed {
            return false;
        }
        self.counts = Some(count);
        self.leave();
        if active.is_none() {
            self.mode = Some(false);
            ui.request_repaint();
            return false;
        }
        let Ok(plan) = design.plan(parts) else {
            return false;
        };
        let (_, _, w, h) = plan.tiles[selected];
        let mut next = parts[selected].group.clone();
        if !next.layout(
            Grid::new(self.kind, count),
            (w as f32, h as f32),
            design.gap as f32,
        ) {
            return false;
        }
        self.remember(parts);
        parts[selected].group = next;
        true
    }
    pub(super) fn paint(
        &mut self,
        p: &mut Painter<'_>,
        parts: &[Part],
        selected: usize,
        image: Rect,
        plan: &Plan,
        gap: f32,
        hot: Option<Handle>,
        pointer: Option<Point>,
    ) {
        self.pick_buttons.clear();
        let lock_drag = self.locked
            && matches!(&self.drag, Some(Drag::Place(pos)) if pos.grip == Grip(0,0)
                && (pos.duplicate || self.extra.len()+1 < parts.len()));
        for (i, part) in parts.iter().enumerate() {
            let tile = Tile::new(image, plan, i);
            if part.blank.is_some() {
                for (j, poly) in part.group.cells(tile.size, gap).iter().enumerate() {
                    if part.group.filled(j) {
                        continue;
                    }
                    let outline = poly.iter().map(|&v| tile.screen(v)).collect::<Vec<_>>();
                    let edge_color = p.theme().foreground.alpha(0.1);
                    edge(p, &outline, edge_color);
                    let r = partition::bounds(&outline);
                    if r.w < 90. || r.h < 60. {
                        continue;
                    }
                    let font = Font::ui(12.);
                    let label = tr("选择图片");
                    let bw = p.measure(font, label) + 24.;
                    let hint = tr("拖拽或");
                    let tw = if p.measure(font, hint) + 4. + bw <= r.w {
                        p.measure(font, hint) + 4.
                    } else {
                        0.
                    };
                    let x = r.x + (r.w - bw - tw) * 0.5;
                    let y = r.y + r.h * 0.5;
                    if bw > r.w || !partition::inside(&outline, (x + tw + bw * 0.5, y)) {
                        continue;
                    }
                    if tw > 0. {
                        p.text(font, (x, y - 7.), hint, p.theme().muted_foreground);
                    }
                    let button = Rect::new(x + tw, y - 14., bw, 28.);
                    self.pick_buttons.push((i, j, button));
                    let hot = pointer
                        .is_some_and(|v| partition::inside(&partition::rectangle(button), v));
                    p.rounded(
                        button,
                        8.,
                        if hot {
                            p.theme().muted
                        } else {
                            p.theme().surface
                        },
                    );
                    p.text(font, (x + tw + 12., y - 7.), label, p.theme().foreground);
                }
            }
            if lock_drag {
                continue;
            }
            if self.extra.contains(&i) && !self.no_selection {
                edge(p, &partition::rectangle(tile.bounds), ACTIVE);
            }
            if self.no_selection || i != selected {
                continue;
            }
            if let Some(cell) = self.photo {
                photo::Frame::new(tile, &part.photo(cell)).paint(p);
                continue;
            }
            let group = &part.group;
            frame(p, tile.bounds);
            if let Some(grid) = &group.grid {
                for seam in grid.layout(tile.size, gap).1 {
                    let is_hot = hot == Some(Handle::Seam(seam));
                    let l = tile.segment(seam.line);
                    p.line(
                        l.0,
                        l.1,
                        if is_hot { 2. } else { 1. },
                        if is_hot { ACTIVE } else { Color::hex(0x7a7a7a) },
                    );
                }
            }
            for &line in &group.lines {
                let line = tile.segment(line.scaled(tile.size));
                p.line(line.0, line.1, 1., ACTIVE);
                dot(p, line.0);
                dot(p, line.1);
            }
        }
    }
}

impl Divider {
    pub(super) fn quick(
        &mut self,
        ui: &mut Ui<'_>,
        parts: &mut Vec<Part>,
        selected: &mut usize,
        plan: &Plan,
        tile: Tile,
        design: Design,
        canvas: Rect,
    ) -> bool {
        let r = if let Some(cell) = self.photo {
            photo::Frame::new(tile, &parts[*selected].photo(cell)).bounds()
        } else {
            tile.bounds
        };
        let x = (r.x + r.w * 0.5 - 78.).clamp(4., (canvas.w - 160.).max(4.));
        let mut y = r.y - 44.;
        if y < 4. {
            y = if r.bottom() + 48. <= canvas.h {
                r.bottom() + 8.
            } else {
                4.
            };
        }
        let mut action = None;
        let dark = ui.theme().is_dark();
        let bg = Color::hex(if dark { 0x232323 } else { 0xe9e9e9 }).alpha(0.95);
        let fg = Color::hex(if dark { 0xfafafa } else { 0x18181b });
        let hover = Color::hex(if dark { 0x3a3a3a } else { 0xd4d4d8 });
        ui.container(
            Style::row()
                .absolute()
                .left(x)
                .top(y)
                .gap(2.)
                .p(4.)
                .bg(bg)
                .rounded(10.),
        )
        .children(|ui| {
            for (id, (glyph, label)) in [
                ('\u{e692}', "顺时针旋转 90°"),
                ('\u{e68f}', "逆时针旋转 90°"),
                ('\u{e691}', "水平翻转"),
                ('\u{e690}', "垂直翻转"),
                ('\u{e695}', "置顶"),
            ]
            .into_iter()
            .enumerate()
            {
                let button = ui.canvas(28., 28.).paint(|p| {
                    if p.response().hovered() {
                        p.rounded(Rect::new(0., 0., 28., 28.), 6., hover);
                    }
                    symbol(p, glyph, (14., 14.), 16., fg);
                });
                ui.tooltip(&button, tr(label));
                if button.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if button.clicked() {
                    action = Some(id);
                }
            }
        });
        let Some(id) = action else {
            return false;
        };
        let index = *selected;
        if let Some(cell) = self.photo
            && id < 4
        {
            self.remember(parts);
            let mut fill = parts[index].photo(cell);
            fill.quick(id);
            parts[index].set_photo(fill);
            return true;
        }
        if id == 4 && index + 1 == parts.len() && self.extra.is_empty() {
            return false;
        }
        // Freeze the actual tile frames, so changing z-order never triggers
        // a grid reflow or relocates an unrelated photo.
        let mut next = parts.clone();
        for (p, &(x, y, w, h)) in next.iter_mut().zip(&plan.tiles) {
            let frame = Rect::new(x as f32, y as f32, w as f32, h as f32);
            p.placement = Some(partition::Placement::new(frame, p, design));
        }
        let target = if id == 4 {
            self.front(&mut next, index)
        } else {
            next[index].transform(id, tile.size, design.gap as f32);
            index
        };
        if design.plan(&next).is_err() {
            return false;
        }
        self.remember(parts);
        *parts = next;
        *selected = target;
        self.sources = Self::source_ids(parts);
        self.anchor = Some((target, (r.x + r.w * 0.5, r.y + r.h * 0.5)));
        true
    }
}

impl Divider {
    pub(in super::super) fn board_buttons(&mut self, ui: &mut Ui<'_>, layers: &mut bool) {
        let lock_label = if self.locked {
            "解锁画板"
        } else {
            "锁定画板"
        };
        for (glyph, label, active) in [
            ('\u{e697}', "图层", *layers),
            ('\u{e696}', lock_label, self.locked),
            ('\u{e634}', "锚点模式", self.anchor_mode()),
        ] {
            let button = ui.canvas(28., 28.).paint(|p| {
                if p.response().hovered() {
                    p.rounded(Rect::new(0., 0., 28., 28.), 6., p.theme().muted);
                }
                let color = if active { ACTIVE } else { p.theme().foreground };
                symbol(p, glyph, (14., 14.), 16., color);
            });
            ui.tooltip(&button, tr(label));
            if button.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            if button.clicked() {
                match glyph {
                    '\u{e697}' => *layers = !*layers,
                    '\u{e696}' => self.locked = !self.locked,
                    _ => self.anchors.toggle(),
                }
                ui.request_repaint();
            }
        }
    }
}
