//! Property fields, alphabet/emoji controls, stroke panel and font list.
use super::super::typography::{self, Control as C, EMOJI};
use super::*;

impl Toolbar {
    pub(super) fn type_popup(&mut self, board: &Board, size: Point, slider: f32, margin: f32) {
        let Some(c) = board.typography.popup else {
            return;
        };
        let Some(anchor) = self.rect(Tool::Type(c)) else {
            return;
        };
        let s = self.scale;
        if c == C::Stroke {
            let panel = self.bubble(
                size,
                center(anchor).0,
                slider + self.prop + 2. * self.pad,
                false,
            );
            self.buttons.push((
                Tool::Type(C::StrokeColor),
                Rect::new(panel.x + self.pad, panel.y, self.prop, self.slot),
            ));
            self.add_slider(
                Tool::Type(C::StrokeWidth),
                panel.x + self.pad + self.prop + margin,
                panel.y,
            );
            return;
        }
        let (w, h) = match c {
            C::Choose => (344., 202.),
            C::Font => (200., 260.),
            _ => return,
        };
        let work = self.work.intersect(Rect::new(0., 0., size.0, size.1));
        let s = s.min(work.w / w).min(work.h / h);
        let (width, height) = (w * s, h * s);
        let parent = self.bubbles.last().map_or(self.panel, |b| b.body);
        let below = dock::below(
            work,
            parent,
            height + POPUP_GAP * s,
            self.bubbles.last().is_some_and(|b| b.below),
        );
        let x = center(anchor).0;
        let y = if below {
            parent.bottom() + POPUP_GAP * s
        } else {
            parent.y - POPUP_GAP * s - height
        };
        let body = dock::Screen {
            work,
            bounds: work,
            scale: s,
        }
        .fit((x - width * 0.5, y), width, height);
        self.bubbles.push(Bubble {
            body,
            anchor: x,
            below,
        });
        let mut add = |c, x, y, w, h| {
            self.buttons.push((
                Tool::Type(c),
                Rect::new(body.x + x * s, body.y + y * s, w * s, h * s),
            ))
        };
        if c == C::Choose {
            for i in 0..EMOJI.len() {
                add(
                    C::Face(i),
                    14. + 46. * (i % 7) as f32,
                    12. + 46. * (i / 7) as f32,
                    40.,
                    40.,
                )
            }
        } else {
            add(C::Search, 6., 6., 188., 24.);
            if !board.typography.query.is_empty() {
                add(C::Clear, 171., 9., 18., 18.)
            }
            for (row, &i) in board
                .typography
                .results
                .iter()
                .skip(board.typography.top)
                .take(8)
                .enumerate()
            {
                add(
                    C::Family(i),
                    6.,
                    34. + row as f32 * 28.,
                    if board.typography.results.len() > 8 {
                        180.
                    } else {
                        188.
                    },
                    24.,
                );
            }
        }
    }

    pub(in crate::desktop::board) fn stroke_start(&self) -> f32 {
        self.rect(Tool::Type(C::StrokeWidth))
            .map_or(0., |r| r.x + 7. * self.scale)
    }

    pub(super) fn type_field(
        &self,
        board: &Board,
        p: &mut Painter<'_>,
        c: C,
        r: Rect,
        theme: &Palette,
        hot: bool,
    ) -> bool {
        let state = &board.typography;
        let style = board.type_style;
        let (x, y) = center(r);
        let s = self.scale;
        let active = c.active(style);
        let mut txt = String::new();
        let mut edit = None;
        let name = typography::font_label;
        match c {
            C::Choose | C::Face(_) => {
                let (i, size) = if let C::Face(i) = c {
                    (i, 0.75 * r.w)
                } else {
                    (style.emoji, 22. * s)
                };
                let font = Font::ui(size);
                if hot || active {
                    p.rounded(r, 8. * s, theme.hover)
                }
                p.text(
                    font,
                    (x - p.measure(font, EMOJI[i]) / 2., y - size * 0.62),
                    EMOJI[i],
                    Color::hex(0),
                );
                return true;
            }
            C::StrokeColor => {
                let side = (18. * s).min(r.w);
                let rect = Rect::new(x - side / 2., y - side / 2., side, side);
                p.rounded(
                    rect,
                    2. * s,
                    Color::hex(style.stroke_rgb).alpha(style.stroke_opacity as f32 / 100.),
                );
                let gap = if hot || board.palette { 2. * s } else { 0. };
                let mut ring = Path::new();
                ring.rounded_rect(rect.inset(-gap, -gap), 3. * s);
                p.stroke_path(
                    &ring,
                    cpui::StrokeStyle::new(s),
                    if hot || board.palette {
                        ACTIVE
                    } else {
                        Color::hex(0xa8a8a8)
                    },
                );
                return true;
            }
            C::Font => txt.push_str(name(style.font.unwrap_or(usize::MAX))),
            C::Search => {
                txt.push_str(&state.query);
                edit = Some(&state.input)
            }
            C::Clear => {
                let s = r.h / 18.;
                if hot {
                    p.rounded(r, 9. * s, theme.icon.alpha(0.15));
                }
                icon(
                    p,
                    Tool::Cancel,
                    (x, y),
                    10. * s,
                    if hot {
                        theme.icon
                    } else {
                        theme.icon.alpha(0.4)
                    },
                );
                return true;
            }
            C::Serial => {
                txt = board.serial_label();
                if state.serial.is_some() {
                    edit = Some(&state.input)
                }
            }
            C::Family(i) => txt.push_str(name(i)),
            _ => return false,
        }
        let s = if matches!(c, C::Search | C::Family(_)) {
            r.h / 24.
        } else {
            s
        };
        let arrow = c == C::Font;
        let middle = c == C::Serial;
        let gap = if c == C::Serial {
            4.
        } else if arrow {
            1.5
        } else {
            0.
        };
        let rect = Rect::new(
            r.x + gap * s,
            y - 12. * s,
            (r.w - 2. * gap * s).max(0.),
            24. * s,
        );
        let selected = matches!(c,C::Family(i) if state.results.get(state.current)==Some(&i));
        if hot || selected || matches!(c, C::Font | C::Search | C::Serial) {
            p.rounded(rect, 6. * s, theme.hover)
        }
        if arrow {
            let v = rect.right() - 10. * s;
            p.line(
                (v - 3. * s, y - 1.5 * s),
                (v, y + 1.5 * s),
                1.4 * s,
                theme.icon,
            );
            p.line(
                (v, y + 1.5 * s),
                (v + 3. * s, y - 1.5 * s),
                1.4 * s,
                theme.icon,
            );
        }
        if c == C::Search {
            if state.results.len() > 8 {
                let (_, thumb) = typography::font_rail(r, state.results.len(), state.top);
                p.rounded(thumb, 2. * s, theme.icon.alpha(0.4));
            } else if state.results.is_empty() {
                let font = Font::ui(12. * s);
                let label = tr("无匹配结果");
                p.text(
                    font,
                    (x - 0.5 * p.measure(font, label), r.bottom() + 106. * s),
                    label,
                    theme.icon.alpha(0.4),
                );
            }
        }
        let font = Font::ui(if c == C::Search { 12.5 * s } else { 12. * s });
        let width = (rect.w
            - if c == C::Search {
                36. * s
            } else if arrow {
                32. * s
            } else if matches!(c, C::Family(_)) {
                18. * s
            } else {
                12. * s
            })
        .max(0.);
        let mut composition = 0;
        if let Some(cursor) = edit
            && let Some(ime) = p.ime()
        {
            let preedit = ime.preedit().chars().take(128).collect::<String>();
            composition = preedit.len();
            txt.insert_str(cursor.caret, &preedit);
        }
        let placeholder = c == C::Search && txt.is_empty();
        if placeholder {
            txt = tr("搜索字体").to_owned()
        }
        let caret = edit
            .filter(|_| !placeholder)
            .map_or(0, |c| (c.caret + composition).min(txt.len()));
        // Keep the insertion point visible when moving back through a long
        // search term. All byte offsets stay on UTF-8 boundaries.
        let mut skip = 0;
        while skip < caret && p.measure(font, &txt[skip..caret]) > width {
            skip += txt[skip..].chars().next().unwrap().len_utf8();
        }
        while txt.len() > caret && p.measure(font, &txt[skip..]) > width {
            txt.pop();
        }
        let x = if middle {
            x - p.measure(font, &txt[skip..]) * 0.5
        } else {
            rect.x
                + match c {
                    C::Family(_) => 9.,
                    C::Search => 8.,
                    _ => 6.,
                } * s
        };
        let mut color = if active { ACTIVE } else { theme.icon };
        if let Some(cursor) = edit {
            let at = |i: usize| x + p.measure(font, &txt[skip..i.max(skip).min(txt.len())]);
            let a = at(caret);
            let b = if composition > 0 {
                a
            } else {
                at(cursor.anchor)
            };
            if a != b {
                p.rect(
                    Rect::new(a.min(b), y - 8. * s, (a - b).abs(), 16. * s),
                    ACTIVE.alpha(0.35),
                )
            } else {
                p.line((a, y - 8. * s), (a, y + 8. * s), s, color)
            }
            p.ime_caret(Rect::new(a, y - 8. * s, s, 16. * s));
        }
        if placeholder {
            color = Color::hex(0x999999)
        }
        p.text(font, (x, y - font.size * 0.62), &txt[skip..], color);
        true
    }
}
