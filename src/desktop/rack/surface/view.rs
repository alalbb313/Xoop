use super::*;
use cpui::{IconName, Rect as BoxRect};
use frame::{Frame, Place};

pub(super) fn at(r: Rect) -> Style {
    Style::stack()
        .absolute()
        .left(r.x)
        .top(r.y)
        .size(r.w.max(1.), r.h.max(1.))
}
fn canvas(ui: &mut Ui<'_>, r: Rect, draw: impl FnOnce(&mut cpui::Painter<'_>)) {
    ui.container(at(r)).children(|ui| {
        ui.canvas(r.w, r.h).pointer_events_none().paint(draw);
    });
}
fn label(ui: &mut Ui<'_>, r: Rect, text: &str, px: f32, color: Color, n: u32) {
    ui.container(at(r).overflow_hidden()).children(|ui| {
        ui.text(text)
            .text_color(color)
            .text_size(px)
            .line_height(px * 1.35)
            .w_fill()
            .line_clamp(n);
    });
}
fn center(ui: &mut Ui<'_>, r: Rect, text: &str, px: f32, color: Color) {
    canvas(ui, r, |p| {
        let font = Font::ui(px).bold();
        let width = p.measure(font, text);
        p.text(
            font,
            ((r.w - width) * 0.5, (r.h - px) * 0.5 - 1.),
            text,
            color,
        );
    });
}
fn photo(ui: &mut Ui<'_>, r: Rect, bitmap: Option<&Bitmap>) {
    ui.container(at(r).center().overflow_hidden().bg(Color::hex(0xFFFFFF)))
        .children(|ui| {
            if let Some(bitmap) = bitmap {
                let (w, h) = bitmap.size();
                let ratio = (r.w / w as f32).min(r.h / h as f32);
                ui.image(bitmap)
                    .size((w as f32 * ratio).max(1.), (h as f32 * ratio).max(1.));
            } else {
                ui.text(tr("无法读取"))
                    .text_size(12.)
                    .text_color(Color::hex(0x686868));
            }
        });
}
fn badge(ui: &mut Ui<'_>, cx: f32, y: f32, count: usize, s: f32) {
    let text = if count > 999 {
        "999+".to_string()
    } else {
        count.to_string()
    };
    let font = Font::ui(10. * s);
    let mut width = 28. * s;
    canvas(ui, Rect::new(0., 0., 1., 1.), |p| {
        width = width.max(p.measure(font, &text) + 10. * s)
    });
    let r = Rect::new(cx - width / 2., y, width, Frame::BADGE_HEIGHT * s);
    ui.container(
        at(r)
            .rounded(9. * s)
            .bg(Color::hex(0x1A1F26).alpha(0.82))
            .border(1., Color::hex(0xFFFFFF).alpha(0.20)),
    )
    .children(|_| {});
    canvas(ui, r, |p| {
        let len = p.measure(font, &text);
        p.text(
            font,
            ((width - len) / 2., 3. * s),
            &text,
            Color::hex(0xF5F7FC),
        );
    });
}

fn control(ui: &mut Ui<'_>, r: Rect, lock: Option<bool>, hot: bool) {
    canvas(ui, r, |p| {
        let d = r.w;
        let ink = Color::hex(0xFFFFFF);
        let shade = if hot && lock.is_none() {
            0xED4945
        } else {
            0x333333
        };
        p.rounded(
            BoxRect::new(0., 0., d, d),
            d / 2.,
            Color::hex(shade).alpha(if hot { 0.95 } else { 0.75 }),
        );
        if let Some(locked) = lock {
            p.rounded(
                BoxRect::new(d * 0.28, d * 0.45, d * 0.44, d * 0.33),
                d * 0.06,
                ink,
            );
            p.circle(
                (d * if locked { 0.5 } else { 0.62 }, d * 0.4),
                d * 0.14,
                d * 0.07,
                ink,
            );
        } else {
            for (a, b) in [(0.34, 0.66), (0.66, 0.34)] {
                p.line((d * 0.34, d * a), (d * 0.66, d * b), d * 0.09, ink);
            }
        }
    })
}

fn flat(ui: &mut Ui<'_>, r: Rect, c: &Card, s: f32, offset: usize) {
    let accent = Color::hex(c.color());
    let ink = Color::hex(0x28282A);
    let muted = Color::hex(0x6B6B6E);
    let header = 33. * s;
    let frame = Rect::new(r.x - 4.5 * s, r.y - 4.5 * s, r.w + 9. * s, r.h + 9. * s);
    ui.container(at(frame).rounded(19. * s).bg(accent.alpha(0.20)))
        .children(|_| {});
    ui.container(at(r).rounded(15. * s).bg(Color::hex(0xFFFFFF)))
        .children(|_| {});
    let head = Rect::new(r.x, r.y, r.w, header);
    ui.container(at(head).rounded_t(15. * s).bg(accent))
        .children(|_| {});
    let title = if c.paths.len() > 1 {
        format!("{} {}", c.paths.len(), tr(c.title()))
    } else {
        tr(c.title()).to_string()
    };
    center(ui, head, &title, 14. * s, Color::hex(0xFFFFFF));
    let body = Rect::new(
        r.x + 10. * s,
        r.y + header + 6. * s,
        r.w - 20. * s,
        r.h - header - 12. * s,
    );
    if !c.palette.is_empty() {
        let rgb_first = c.note.trim_ascii_start().starts_with(['r', 'R']);
        for (i, color) in c.palette.iter().skip(offset).take(3).enumerate() {
            let y = body.y + 36. * s * i as f32;
            ui.container(
                at(Rect::new(body.x, y + 2. * s, 28. * s, 28. * s))
                    .rounded(5. * s)
                    .bg(Color::hex(color.0).alpha(color.1 as f32 / 255.))
                    .border(1., Color::hex(0).alpha(0.10)),
            )
            .children(|_| {});
            let (a, b) = if rgb_first {
                (color.rgb(), color.hex())
            } else {
                (color.hex(), color.rgb())
            };
            label(
                ui,
                Rect::new(body.x + 34. * s, y, body.w - 34. * s, 16. * s),
                &a,
                11. * s,
                ink,
                1,
            );
            label(
                ui,
                Rect::new(body.x + 34. * s, y + 15. * s, body.w - 34. * s, 16. * s),
                &b,
                10.5 * s,
                muted,
                1,
            );
        }
    } else if c.text_like() {
        let content = c.note.chars().take(320).collect::<String>();
        label(
            ui,
            body,
            &content,
            12.5 * s,
            if c.is_link() { accent } else { ink },
            6,
        );
    } else {
        canvas(ui, body, |p| {
            p.icon(
                IconName::Files,
                BoxRect::new(body.w / 2. - 20. * s, 5. * s, 40. * s, 40. * s),
                accent,
            )
        });
        let text = if c.label.is_empty() {
            c.path.as_str()
        } else {
            c.label.as_str()
        };
        label(
            ui,
            Rect::new(body.x, body.y + 51. * s, body.w, 50. * s),
            text,
            12. * s,
            ink,
            3,
        );
    }
}

pub(super) fn card(
    ui: &mut Ui<'_>,
    p: &Place,
    c: &Card,
    theme: i32,
    image: Option<&Bitmap>,
    offset: usize,
) {
    let s = p.layer;
    let r = p.rect;
    ui.container(
        at(Rect::new(r.x + 2., r.y + 4., r.w, r.h))
            .rounded(if c.card_type > 2 { 15. * s } else { 3. })
            .bg(Color::hex(0).alpha(0.16)),
    )
    .children(|_| {});
    if c.card_type < 3 {
        ui.container(at(r).bg(Color::hex(0xFFFFFF)))
            .children(|_| {});
        photo(ui, r.inset(4. * s), image);
        if c.card_type == 2 {
            let tag = Rect::new(r.x + 6., r.y + r.h - 25., 42., 18.);
            ui.container(at(tag).bg(Color::hex(0).alpha(0.65)).rounded(7.))
                .children(|_| {});
            center(ui, tag, tr("录屏"), 11., Color::hex(0xFFFFFF));
        }
    } else if c.card_type == 3 {
        art::note(ui, theme, r.x, r.y, r.w, r.h, c.note_color);
        let body = r.inset(12. * s);
        label(
            ui,
            body,
            &c.note.chars().take(320).collect::<String>(),
            13. * s,
            Color::hex(if theme == 3 { 0xFFF9E6 } else { 0x54401C }),
            7,
        );
    } else {
        flat(ui, r, c, s, offset)
    }
    if !c.text_like() && !c.note.is_empty() {
        let n = p.note();
        art::note(ui, theme, n.x, n.y, n.w, n.h, c.note_color);
        label(
            ui,
            n.inset(4.),
            &c.note.chars().take(90).collect::<String>(),
            11.,
            Color::hex(if theme == 3 { 0xFFF9E6 } else { 0x54401C }),
            1,
        );
    }
}

impl Shelf {
    pub(super) fn paint(&mut self, ui: &mut Ui<'_>, f: &Frame, now: Instant) {
        let theme = self.config.theme.clamp(0, 3);
        let s = f.line.s;
        let pos = self.display.pointer();
        let hot = |r: Rect| r.contains(pos.0, pos.1) && self.press.is_none() && self.menu.is_none();
        let envelope = f.envelope.is_some_and(hot);
        let basket = f.basket.is_some_and(hot);
        let paper = self
            .envelope
            .step(if envelope { 1. } else { 0. }, now, 0.38, 0.80);
        let swing = self
            .basket
            .step(if basket { 1. } else { 0. }, now, 0.50, 0.50);
        let (w, h) = ui.window_size();
        ui.container(Style::stack().size(w, h).overflow_hidden())
            .children(|ui| {
                art::rope(ui, theme, 24., f.line.width - 24., f.y, f.line.sag, 1.);
                let badge_top = f.badge_top();
                if let Some(cx) = f.line.basket {
                    art::basket(ui, theme, cx, f.rope(cx), s, -2. * swing);
                    badge(ui, cx, badge_top, self.counts.0, s);
                }
                if let Some(cx) = f.line.envelope {
                    art::envelope(ui, theme, cx, f.rope(cx), s, paper);
                    badge(ui, cx, badge_top, self.counts.1, s);
                }
                for p in &f.places {
                    let Some(c) = self.deck.get(p.id) else {
                        continue;
                    };
                    let offset = self.color_scroll.get(&p.id).copied().unwrap_or_default();
                    let bitmap = self.images.get(c);
                    ui.key(("rack-card", c.id), |ui| {
                        self.sprites.draw(ui, *p, c, theme, bitmap, offset);
                        if p.detached {
                            return;
                        }
                        let hover = self.hover.is_some_and(|(id, _)| id == p.id);
                        if hover || c.locked {
                            control(ui, p.lock(s), Some(c.locked), hot(p.lock(s)))
                        }
                        if hover {
                            control(ui, p.close(s), None, hot(p.close(s)))
                        }
                        if let Some((id, message, when)) = self.message
                            && id == p.id
                            && when > now
                        {
                            let (x, y) = p.rect.center();
                            let tag = Rect::new(x - 46., y - 13., 92., 26.);
                            ui.container(at(tag).rounded(8.).bg(Color::hex(0).alpha(0.80)))
                                .children(|_| {});
                            center(ui, tag, tr(message), 12., Color::hex(0xFFFFFF));
                        }
                    });
                }
                self.sprites.draw_exits(ui, now);
                for (side, count) in f.stacked.iter().copied().enumerate() {
                    if count == 0 {
                        continue;
                    }
                    let mut left = f.line.width;
                    let mut right = 0f32;
                    let mut bottom = f.y;
                    for p in f.places.iter().filter(|p| p.stack == Some(side)) {
                        left = left.min(p.rect.x);
                        right = right.max(p.rect.x + p.rect.w);
                        bottom = bottom.max(p.rect.y + p.rect.h);
                    }
                    badge(ui, (left + right) * 0.5, bottom + 6. * s, count, s);
                }
            });
    }

    pub(super) fn preview_ui(&mut self, ui: &mut Ui<'_>) {
        let Some((id, rect)) = self.flyout else {
            ui.close_window();
            return;
        };
        let Some(c) = self.deck.get(id) else {
            ui.close_window();
            return;
        };
        let x = self.display.rect.x / self.display.dpi + rect.x;
        let y = self.display.rect.y / self.display.dpi + rect.y;
        if ui
            .window_position()
            .is_none_or(|(a, b)| (a - x).abs() > 1. || (b - y).abs() > 1.)
        {
            ui.set_window_position(x, y)
        }
        let (ww, wh) = ui.window_size();
        if (ww - rect.w).abs() >= 1. || (wh - rect.h).abs() >= 1. {
            ui.set_window_size(rect.w, rect.h)
        }
        let theme = ui.theme();
        ui.container(
            Style::stack()
                .size(rect.w, rect.h)
                .rounded(14.)
                .bg(theme.surface)
                .border(1., theme.border)
                .overflow_hidden(),
        )
        .children(|ui| {
            let inner = Rect::new(0., 0., rect.w, rect.h).inset(10.);
            if c.image_path().is_some() {
                let bitmap = self.images.preview(ui, c);
                photo(ui, inner, bitmap.as_ref());
            } else {
                let text = if c.text_like() {
                    c.note.chars().take(4000).collect::<String>()
                } else {
                    c.paths.join("\n")
                };
                label(
                    ui,
                    inner,
                    &text,
                    14.,
                    theme.foreground,
                    (inner.h / 19.).max(1.) as u32,
                );
            }
        });
    }
}
