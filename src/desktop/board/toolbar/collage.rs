//! ImageEditAnnot keeps the tool strip in the canvas and the live property
//! controls in the inspector. Both hit testing and paint use window DIPs.
use super::*;

#[derive(Clone, Copy)]
pub(in crate::desktop::board) struct Rail {
    pub(in crate::desktop::board) view: View,
    pub(in crate::desktop::board) canvas: Rect,
    pub(in crate::desktop::board) inspector: Rect,
    pub(in crate::desktop::board) mode: Option<bool>,
    pub(in crate::desktop::board) can_split: bool,
    pub(in crate::desktop::board) can_undo: bool,
    pub(in crate::desktop::board) loaded: bool,
}

pub(super) fn slot(t: Tool) -> Tool {
    match t {
        Tool::Line | Tool::Patina | Tool::Watermark | Tool::Highlight => t,
        _ => t.slot(),
    }
}

pub(super) fn label(t: Tool) -> &'static str {
    match t {
        Tool::Crop => tr("分割"),
        Tool::Full => tr("布局"),
        Tool::ClearCanvas => tr("重置"),
        Tool::Box => tr("形状"),
        Tool::Line => tr("尺寸"),
        _ => t.label(),
    }
}

impl Rail {
    pub(in crate::desktop::board) fn disabled(self, b: &Board, t: Tool) -> bool {
        match t {
            Tool::Full => false,
            Tool::Crop => !self.can_split,
            Tool::Undo => b.edits.is_empty() && !self.can_undo && b.tool != Tool::Patina,
            Tool::ClearCanvas => {
                b.marks().next().is_none()
                    && b.watermark.style.text.is_empty()
                    && b.text.is_none()
                    && b.tool != Tool::Patina
            }
            _ => !self.loaded,
        }
    }
    pub(in crate::desktop::board) fn active(self, b: &Board, t: Tool) -> bool {
        match t {
            Tool::Full => self.mode == Some(false),
            Tool::Crop => self.mode == Some(true),
            Tool::Watermark if !b.watermark.style.text.is_empty() => true,
            _ => slot(b.tool) == t,
        }
    }
}

impl Toolbar {
    pub(in crate::desktop::board) fn next_collage_tool(
        &self,
        b: &Board,
        rail: Rail,
    ) -> Option<Tool> {
        let buttons = &self.buttons[..self.main_count];
        let current = match rail.mode {
            Some(true) => Tool::Crop,
            Some(false) => Tool::Full,
            None => slot(b.tool),
        };
        let start = buttons
            .iter()
            .position(|(t, _)| *t == current)
            .map_or(0, |i| i + 1);
        buttons
            .iter()
            .cycle()
            .skip(start)
            .take(buttons.len())
            .map(|&(t, _)| t)
            .find(|&t| !matches!(t, Tool::Undo | Tool::ClearCanvas) && !rail.disabled(b, t))
    }

    pub(in crate::desktop::board) fn for_collage(board: &Board, size: Point, rail: Rail) -> Self {
        use Tool::*;
        // The layout actions occupy the two image-only slots here. The layer
        // consumes them before they can invoke the screenshot crop commands.
        let tools = [
            Crop,
            Full,
            Box,
            Arrow,
            Line,
            Pen,
            Text,
            Number,
            Mosaic,
            Patina,
            Watermark,
            Highlight,
            Eraser,
            Undo,
            ClearCanvas,
        ];
        let room = rail.canvas.w.max(1.);
        let widths: &[f32] = if room >= 721. {
            &[721.]
        } else if room >= 410. {
            &[393., 368.]
        } else {
            &[267., 250., 284.]
        };
        let breaks: &[usize] = match widths.len() {
            1 => &[],
            2 => &[8],
            _ => &[5, 10],
        };
        let width = widths.iter().copied().fold(0., f32::max);
        let s = (room / width).min(1.);
        let h = widths.len() as f32 * 42. * s;
        let panel = Rect::new(
            rail.canvas.x + (room - width * s) * 0.5,
            (rail.canvas.bottom() - h - 19.).max(rail.canvas.y),
            width * s,
            h,
        );
        let mut bar = Self {
            panel,
            work: Rect::new(0., 0., size.0, size.1),
            editor: true,
            rail: Some(rail),
            slot: 42.,
            scale: 1.,
            prop: 37.,
            pad: 10.,
            main_count: tools.len(),
            ..Default::default()
        };
        let mut row = 0;
        let start = |i: usize| panel.x + ((width - widths[i]) * 0.5 + 20.) * s;
        let mut x = start(0);
        for (i, t) in tools.into_iter().enumerate() {
            if breaks.contains(&i) {
                row += 1;
                x = start(row);
            }
            let y = panel.y + row as f32 * 42. * s;
            if [2, 13, 14].contains(&i) && !breaks.contains(&i) {
                bar.separators
                    .push(Rect::new(x + 8. * s, y + 12. * s, s, 18. * s));
                x += 17. * s;
            }
            bar.buttons.push((t, Rect::new(x, y, 42. * s, 42. * s)));
            x += 42. * s;
        }
        let multi = bar.group_controls(board, size);
        // ToolSub::showEraserTools hides the property panel.
        if multi || board.tool.annotation() {
            if !multi && board.tool.slot() == Tool::Box {
                bar.embed_shape_inspector(board, rail.inspector);
            } else {
                if !multi {
                    bar.properties(board, size);
                }
                bar.embed_properties(rail.inspector);
            }
            if board.palette {
                bar.add_color_panel(board, size);
            }
        }
        bar
    }

    fn embed_properties(&mut self, host: Rect) {
        let Some(first) = self.bubbles.first() else {
            return;
        };
        let old = first.body;
        let right = host.right() - 9.;
        let left = host.x + 9.;
        let mut x = left;
        let mut y = host.y;
        let controls = &mut self.buttons[self.main_count..];
        // Determine ownership before reflow. A list can overlap the new
        // inspector position after the editor has been resized.
        let parents = controls
            .iter()
            .map(|(_, r)| self.bubbles.iter().position(|b| inside(b.body, center(*r))))
            .collect::<Vec<_>>();
        for ((t, r), owner) in controls.iter_mut().zip(&parents) {
            if *owner != Some(0) && (r.y - old.y).abs() > 0.5 {
                continue;
            }
            let whole = matches!(
                *t,
                Tool::Width | Tool::Type(TC::Font | TC::Serial) | Tool::WatermarkText
            );
            if x > left && (whole || x + r.w > right + 0.1) {
                y += 44.;
                x = left;
            }
            r.y = y;
            if *t == Tool::Width {
                r.x = x + 8.;
                self.track = r.x + 7.;
            } else {
                r.x = x;
                if whole {
                    r.w = (right - x).max(1.);
                }
            }
            x = if whole { right } else { x + r.w };
        }
        let first = &mut self.bubbles[0];
        first.body = Rect::new(host.x, host.y, host.w, y + 42. - host.y);
        first.below = true;
        first.anchor = left;
        for (index, bubble) in self.bubbles.iter_mut().enumerate().skip(1) {
            let before = bubble.body;
            let x = (host.x - before.w - 8.).max(0.);
            let top = host.y.min((self.work.bottom() - before.h - 6.).max(0.));
            let (dx, dy) = (x - before.x, top - before.y);
            for ((_, r), owner) in controls.iter_mut().zip(&parents) {
                if *owner == Some(index) {
                    r.x += dx;
                    r.y += dy;
                }
            }
            bubble.body.x = x;
            bubble.body.y = top;
            bubble.anchor += dx;
        }
    }
}

/// ToolSub's embedded shape cards have their own fixed ordering, independent
/// of the capture toolbar's configurable default form and button order.
#[derive(Clone, Copy)]
pub(super) struct ShapeInspector {
    pub scale: f32,
    pub end: usize,
    pub no_round: bool,
}

impl Toolbar {
    fn embed_shape_inspector(&mut self, b: &Board, host: Rect) {
        use Tool::*;
        use geometry::Control as G;
        let cards = [
            Ellipse,
            Polygon,
            Star,
            Shape(G::Custom),
            Shape(G::Diamond),
            Fill,
            Dashed,
            Rounded,
        ];
        let no_round = b.tool == Ellipse || b.style.geometry.form == Some(G::Custom);
        let count = match b.tool {
            Polygon => Some(G::Sides),
            Star => Some(G::Points),
            _ => None,
        };
        let radius = (!no_round && b.style.rounded).then_some(G::Radius);
        let rows = 2 + usize::from(count.is_some()) + usize::from(radius.is_some());
        // Two 42-DIP rows with 10-DIP spacing, then 28-DIP tracks.
        let height = 104. + rows as f32 * 38. - 10.;
        let s = (host.w / 202.).min(host.h / height).clamp(0.01, 1.);
        let left = host.x + (host.w - 202. * s) * 0.5;
        let y = host.y;
        for (i, t) in cards.into_iter().enumerate() {
            let x = left + (i % 4) as f32 * (160. / 3.) * s;
            self.buttons.push((
                t,
                Rect::new(x, y + (i / 4) as f32 * 52. * s, 42. * s, 42. * s),
            ));
        }
        let mut top = y + 104. * s;
        self.track = left;
        for tool in [Some(Width), count.map(Shape), radius.map(Shape)]
            .into_iter()
            .flatten()
        {
            self.buttons
                .push((tool, Rect::new(left, top, 150. * s, 28. * s)));
            top += 38. * s;
        }
        self.buttons.push((
            Color,
            Rect::new(left + 5. * s, top + 5. * s, 18. * s, 18. * s),
        ));
        self.shape_rail = Some(ShapeInspector {
            scale: s,
            no_round,
            end: self.buttons.len(),
        });
        self.bubbles.push(Bubble {
            body: Rect::new(left, y, 202. * s, height * s),
            anchor: left,
            below: true,
        });
    }

    pub(super) fn add_inspector_picker(&mut self, rail: Rail, trigger: Rect) {
        // ImageEditColorPopup is positioned in the canvas. Including the
        // bottom toolbar in the available-space test used to shrink it.
        let s = 1f32
            .min((self.work.w - 28.) / 200.)
            .min((self.work.h - 28.) / 292.)
            .max(0.01);
        let (w, h) = (200. * s, 292. * s);
        let fit = |v: f32, lo: f32, hi: f32| v.clamp(lo + 14., (hi - 14.).max(lo + 14.));
        let x = fit(
            rail.canvas.right() - 12. - w,
            self.work.x,
            self.work.right() - w,
        );
        let y = fit(
            center(trigger).1 - h * 0.5,
            self.work.y,
            self.work.bottom() - h,
        );
        let body = Rect::new(x, y, w, h);
        self.bubbles.push(Bubble {
            body,
            anchor: x + w * 0.5,
            below: true,
        });
        for i in 0..palette::PRESETS.len() {
            self.buttons.push((
                Tool::Ink(i),
                Rect::new(
                    x + (14. + 30. * i as f32) * s,
                    y + 257. * s,
                    24. * s,
                    24. * s,
                ),
            ));
        }
    }
}

impl ShapeInspector {
    pub(super) fn draw(
        self,
        p: &mut Painter<'_>,
        board: &Board,
        tool: Tool,
        r: Rect,
        pointer: Option<Point>,
    ) -> bool {
        use geometry::Control as G;
        let s = self.scale;
        let dark = p.theme().is_dark();
        let tint = |a, b| Color::hex(if dark { a } else { b });
        let fg = tint(0xfafafa, 0x18181b);
        let label = tint(0xd9d9d9, 0x3f3f46);
        let track = tint(0x232323, 0xfafafa);
        let dim = if dark {
            Color::hex(0xffffff).alpha(0.2)
        } else {
            Color::hex(0).alpha(1. / 3.)
        };
        let hot = pointer.is_some_and(|pt| inside(r, pt));
        if tool == Tool::Color {
            let y = r.y - 5. * s;
            let x = r.x - 5. * s;
            p.rounded(Rect::new(x, y, 150. * s, 28. * s), 6. * s, track);
            p.rounded(Rect::new(x + 160. * s, y, 42. * s, 28. * s), 6. * s, track);
            let unit = Font::ui(10. * s);
            let unit_x = x + 200. * s - p.measure(unit, "%");
            p.text(unit, (unit_x, y + 7. * s), "%", dim);
            let tone = board.current_tone();
            palette::swatch(p, r, tone, 4. * s, false);
            if board.palette {
                p.text(
                    Font::ui(12. * s),
                    (x + 29. * s, y + 6. * s),
                    format!("#{:06X}", tone.rgb),
                    fg,
                );
                p.text(
                    Font::ui(12. * s),
                    (x + 165. * s, y + 6. * s),
                    tone.percent.to_string(),
                    fg,
                );
            }
            return hot;
        }
        if tool == Tool::Width || matches!(tool,Tool::Shape(c) if c.slider()) {
            let (value, lo, hi, name, unit) = match tool {
                Tool::Shape(c) => {
                    let (lo, hi, _) = c.range();
                    (
                        c.value(board),
                        lo,
                        hi,
                        c.label(),
                        if c == G::Radius { "Px" } else { "n" },
                    )
                }
                _ => {
                    let (lo, hi, unit) = board.tool.type_slider(board.type_style);
                    (
                        (board.width * unit).round().clamp(lo, hi),
                        lo,
                        hi,
                        "线宽",
                        "Px",
                    )
                }
            };
            let n = Rect::new(r.x + 160. * s, r.y, 42. * s, r.h);
            p.rounded(r, 6. * s, track);
            p.rounded(n, 6. * s, track);
            let fill = r.w * ((value - lo) / (hi - lo)).clamp(0., 1.);
            if fill > 0. {
                let color = tint(0x434343, 0xe2e2e5);
                let radius = (fill * 0.5).min(6. * s);
                p.rounded(Rect::new(r.x, r.y, fill, r.h), radius, color);
                if fill < r.w - 6. * s {
                    p.rect(Rect::new(r.x + fill - radius, r.y, radius, r.h), color);
                }
            }
            let mut font = Font::ui(12. * s);
            let text = tr(name);
            if p.measure(font, text) > r.w - 16. * s {
                font.size *= ((r.w - 16. * s) / p.measure(font, text)).max(0.6);
            }
            p.text(font, (r.x + 10. * s, r.y + 6. * s), text, label);
            p.text(
                Font::ui(12. * s),
                (n.x + 5. * s, n.y + 6. * s),
                format!("{}", value.round() as i32),
                fg,
            );
            let unit_font = Font::ui(10. * s);
            let ux = n.right() - 5. * s - p.measure(unit_font, unit);
            p.text(unit_font, (ux, n.y + 7. * s), unit, dim);
            return false;
        }
        let disabled = tool == Tool::Rounded && self.no_round;
        let active = !disabled
            && match tool {
                Tool::Shape(c) => board.tool == Tool::Box && c.active(board),
                Tool::Rounded => board.style.rounded,
                Tool::Dashed => board.style.dashed,
                Tool::Fill => board.style.fill,
                _ => tool == board.tool,
            };
        let bg = if active || hot {
            tint(0x333333, 0xd9d9d9)
        } else {
            tint(0x232323, 0xe5e5e5)
        };
        let ink = if disabled {
            tint(0xe0e0e5, 0x515151).alpha(0.4)
        } else if active {
            ACTIVE
        } else if hot {
            fg
        } else {
            label
        };
        p.rounded(r, 10. * s, bg);
        match tool {
            Tool::Dashed => symbol(p, '\u{e615}', center(r), 22. * s, ink),
            Tool::Rounded => symbol(p, '\u{e61e}', center(r), 22. * s, ink),
            _ => icon(p, tool, center(r), 22. * s, ink),
        }
        hot && !disabled
    }
}

impl Toolbar {
    /// Mount actual CPUI fields over the painted colour row so tabbing,
    /// selecting, pasting and committing work like the other inspector inputs.
    pub(in crate::desktop::board) fn edit_shape_color(
        &self,
        ui: &mut Ui<'_>,
        board: &mut Board,
    ) -> bool {
        let (Some(shape), Some(swatch)) = (self.shape_rail, self.rect(Tool::Color)) else {
            return false;
        };
        if board.palette {
            return false;
        }
        let s = shape.scale;
        let mut editing = false;
        let mut theme = ui.theme().with_font_size(12. * s);
        theme.foreground = Color::hex(if theme.is_dark() { 0xfafafa } else { 0x18181b });
        theme.accent = ACTIVE;
        ui.with_theme(theme, |ui| {
            for (hex, x, width, limit) in [(true, 24., 100., 64), (false, 160., 22., 3)] {
                let key = ("collage-shape-color", hex);
                let mut focused = false;
                let mut tone = board.current_tone();
                let mut text = ui.local(key, || None::<String>).unwrap_or_else(|| {
                    if hex {
                        format!("#{:06X}", tone.rgb)
                    } else {
                        tone.percent.to_string()
                    }
                });
                ui.key(key, |ui| {
                    ui.container(
                        Style::row()
                            .absolute()
                            .left(swatch.x + x * s)
                            .top(swatch.y - 5. * s)
                            .size(width * s, 28. * s),
                    )
                    .items_center()
                    .children(|ui| {
                        let input = ui
                            .text_input(&mut text)
                            .unframed()
                            .w_fill()
                            .max_length(limit)
                            .response();
                        if input.double_clicked() {
                            ui.select_text(&input, 0..text.len());
                        }
                        if input.changed() {
                            if hex {
                                let raw = text.replace(['#', ' ', '\t'], "");
                                if raw.len() == 6
                                    && raw.bytes().all(|c| c.is_ascii_hexdigit())
                                    && let Ok(v) = u32::from_str_radix(&raw, 16)
                                {
                                    tone.rgb = v;
                                }
                            } else if let Ok(v) = text.trim().parse::<u16>() {
                                tone.percent = v.clamp(10, 100) as u8;
                            }
                            if tone != board.current_tone() {
                                board.set_embedded_tone(tone);
                                ui.request_repaint();
                            }
                        }
                        if input.submitted() || input.focused() && ui.key_pressed(Key::Escape) {
                            ui.clear_focus();
                            ui.request_repaint();
                        } else if input.focused() {
                            focused = true;
                        }
                    });
                });
                editing |= focused;
                ui.local_mut(
                    key,
                    || None::<String>,
                    |value| *value = focused.then_some(text),
                );
            }
        });
        editing
    }
}
