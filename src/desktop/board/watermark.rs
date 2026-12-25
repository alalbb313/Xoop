//! The original watermark is a single, full-image effect. Only the two staggered
//! rows are rasterized as text. Rotate and tile those rows about the original
//! image center, so moving a crop never realigns the lettering.
use super::{Style as Layout, *};

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Style {
    pub(super) text: String,
    pub(super) size: u16,
    pub(super) angle: u16,
    pub(super) opacity: u8,
    pub(super) rgb: u32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            text: String::new(),
            size: 25,
            angle: 45,
            opacity: 10,
            rgb: COLORS[0],
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    pub(super) style: Style,
    pub(super) popup: Option<Tool>,
    before: Option<Style>,
    caret: usize,
    anchor: usize,
    preview: Option<(Style, Bitmap)>,
}

struct Stamp {
    text: String,
    size: f32,
    color: Color,
    measured: f32,
}

impl cpui::App for Stamp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let (w, h) = ui.window_size();
        ui.canvas(w, h).paint(|p| {
            let font = Font::ui(self.size).bold();
            self.measured = p.measure(font, &self.text);
            if w <= 1. {
                return;
            }
            // The second row wraps across the horizontal tile boundary.
            for at in [(0., 0.), (w * 0.5, h * 0.5), (-w * 0.5, h * 0.5)] {
                p.text(font, at, &self.text, self.color);
            }
        });
    }
}

pub(super) struct Pattern {
    pixels: sk::Pixmap,
    transform: sk::Transform,
    opacity: f32,
}

impl Pattern {
    pub(super) fn paint(&self, layer: &mut sk::Pixmap, left: u32, top: u32, scale: Point) {
        let transform = self
            .transform
            .post_translate(-(left as f32), -(top as f32))
            .post_scale(scale.0, scale.1);
        let paint = sk::Paint {
            shader: sk::Pattern::new(
                self.pixels.as_ref(),
                sk::SpreadMode::Repeat,
                sk::FilterQuality::Bilinear,
                self.opacity,
                transform,
            ),
            anti_alias: false,
            ..Default::default()
        };
        let rect =
            sk::Rect::from_xywh(0., 0., layer.width() as f32, layer.height() as f32).unwrap();
        layer.fill_rect(rect, &paint, sk::Transform::identity(), None);
    }
}

impl State {
    pub(super) fn pattern(&self, full: Region, placeholder: bool) -> Option<Pattern> {
        let style = &self.style;
        let text = if !style.text.is_empty() {
            style.text.clone()
        } else if placeholder {
            tr("请输入文字...").to_owned()
        } else {
            return None;
        };
        let size = style.size as f32;
        let mut stamp = Stamp {
            text,
            size,
            color: Color::hex(style.rgb),
            measured: 0.,
        };
        let mut context = cpui::Context::new(cpui::Theme::dark());
        let mut measure = cpui::Offscreen::new_transparent(1., 1., 1.).ok()?;
        context.frame(&mut measure, &mut stamp);
        let step_x = stamp.measured.clamp(1., 4096.) + size * 1.6;
        let step_y = size * 2.1;
        let (w, h) = (step_x.ceil() as u32, (step_y * 2.).ceil() as u32);
        let mut target = cpui::Offscreen::new_transparent(w as f32, h as f32, 1.).ok()?;
        context.frame(&mut target, &mut stamp);
        let mut pixels = sk::Pixmap::new(w, h)?;
        for (out, &pixel) in pixels
            .data_mut()
            .chunks_exact_mut(4)
            .zip(&target.snapshot().pixels)
        {
            let [a, r, g, b] = pixel.to_be_bytes();
            out.copy_from_slice(&[r, g, b, a]);
        }
        let (cx, cy) = (full.w as f32 * 0.5, full.h as f32 * 0.5);
        let half = cx.hypot(cy) + step_x.max(step_y);
        let transform = sk::Transform::from_scale(step_x / w as f32, step_y * 2. / h as f32)
            .post_translate(cx - half, cy - half - size * 0.35)
            .post_rotate_at(-(style.angle as f32), cx, cy);
        Some(Pattern {
            pixels,
            transform,
            opacity: style.opacity as f32 / 100.,
        })
    }

    pub(super) fn preview(&mut self, ui: &mut Ui<'_>, full: Region, r: Rect, active: bool) {
        if self.style.text.is_empty() && !active {
            self.preview = None;
            return;
        }
        // Bound the preview independently of the unscaled export. Keep the
        // bitmap stable on hover, pointer motion and toolbar repositioning.
        let scale = (2_097_152. / (full.w as f32 * full.h as f32))
            .sqrt()
            .min(1.)
            .min(r.w / full.w as f32)
            .min(r.h / full.h as f32);
        let w = (full.w as f32 * scale).round().max(1.) as u32;
        let h = (full.h as f32 * scale).round().max(1.) as u32;
        if self
            .preview
            .as_ref()
            .is_none_or(|(style, b)| *style != self.style || b.size() != (w, h))
        {
            self.preview = None;
            let Some(pattern) = self.pattern(full, active) else {
                return;
            };
            let Some(mut layer) = sk::Pixmap::new(w, h) else {
                return;
            };
            pattern.paint(
                &mut layer,
                0,
                0,
                (w as f32 / full.w as f32, h as f32 / full.h as f32),
            );
            self.preview =
                Bitmap::from_rgba(w, h, layer.take_demultiplied()).map(|b| (self.style.clone(), b));
        }
        if let Some((_, image)) = &self.preview {
            ui.container(Layout::row().absolute().left(r.x).top(r.y).size(r.w, r.h))
                .children(|ui| {
                    ui.image(image).size(r.w, r.h);
                });
        }
    }

    pub(super) fn focus(&mut self) {
        self.before = Some(self.style.clone());
        self.caret = self.style.text.len();
        self.anchor = self.caret;
    }
    pub(super) fn focused(&self) -> bool {
        self.before.is_some()
    }

    pub(super) fn copy_selection(&mut self, ui: &Ui<'_>, cut: bool) -> Result<()> {
        let start = self.anchor.min(self.caret);
        let end = self.anchor.max(self.caret);
        if start != end {
            super::super::history::copy_text(ui, &self.style.text[start..end])?;
            if cut {
                self.style.text.drain(start..end);
                self.anchor = start;
                self.caret = start;
            }
        }
        Ok(())
    }

    fn edit(&mut self, input: &cpui::Input) {
        let t = &mut self.style.text;
        let key = |key| input.keys.contains(&key);
        let prev = t[..self.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = t[self.caret..]
            .chars()
            .next()
            .map_or(t.len(), |c| self.caret + c.len_utf8());
        if key(Key::SelectAll) {
            self.anchor = 0;
            self.caret = t.len();
        }
        if let Some(at) = if key(Key::Home) || key(Key::WordLeft) {
            Some(0)
        } else if key(Key::End) || key(Key::WordRight) {
            Some(t.len())
        } else if key(Key::Left) {
            Some(prev)
        } else if key(Key::Right) {
            Some(next)
        } else {
            None
        } {
            self.caret = at;
            if !input.shift {
                self.anchor = at;
            }
        }
        if key(Key::Backspace) || key(Key::Delete) || !input.text.is_empty() {
            if self.anchor == self.caret {
                if key(Key::Backspace) {
                    self.anchor = prev;
                }
                if key(Key::Delete) {
                    self.anchor = next;
                }
            }
            let start = self.anchor.min(self.caret);
            t.drain(start..self.anchor.max(self.caret));
            let mut available = 20usize.saturating_sub(t.encode_utf16().count());
            let mut insertion = String::new();
            for c in input.text.chars().filter(|c| !c.is_control()) {
                if c.len_utf16() > available {
                    break;
                }
                available -= c.len_utf16();
                insertion.push(c);
            }
            t.insert_str(start, &insertion);
            self.caret = start + insertion.len();
            self.anchor = self.caret;
        }
    }

    pub(super) fn text_box(
        &self,
        p: &mut Painter<'_>,
        r: Rect,
        ink: Color,
        bg: Color,
        accent: Color,
        scale: f32,
    ) {
        let font = Font::ui(12. * scale);
        let y = r.y + r.h * 0.5;
        let field = Rect::new(
            r.x + 1.5 * scale,
            y - 12. * scale,
            (r.w - 3. * scale).max(0.),
            24. * scale,
        );
        p.rounded(field, 6. * scale, bg);
        let editing = self.focused();
        let text = &self.style.text;
        let caret = if editing { self.caret } else { text.len() };
        let mut value = text.clone();
        let mut end = caret;
        if editing && let Some(ime) = p.ime() {
            let preedit = ime.preedit().chars().take(20).collect::<String>();
            value.insert_str(caret, &preedit);
            end += preedit.len();
        }
        let empty = value.is_empty();
        if empty {
            value.push_str(tr("请输入文字..."));
        }
        let (mut a, mut b) = (0, value.len());
        while p.measure(font, &value[a..b]) > field.w - 12. * scale && b > a {
            if a < end {
                a += value[a..b].chars().next().unwrap().len_utf8();
            } else {
                b -= value[a..b].chars().next_back().unwrap().len_utf8();
            }
        }
        let x = field.x + 6. * scale;
        let xpos = |p: &Painter<'_>, i: usize| x + p.measure(font, &value[a..i.clamp(a, b)]);
        if editing {
            let anchor = if self.anchor > caret {
                self.anchor + end - caret
            } else {
                self.anchor
            };
            let (c, s) = (xpos(p, end), xpos(p, anchor));
            if self.anchor != self.caret {
                p.rect(
                    Rect::new(c.min(s), y - 8. * scale, (c - s).abs(), 16. * scale),
                    accent.alpha(0.35),
                );
            }
            let cursor = Rect::new(c, y - 8. * scale, scale, 16. * scale);
            p.rect(cursor, accent);
            p.ime_caret(cursor);
        }
        p.text(
            font,
            (x, y - 8. * scale),
            &value[a..b],
            if empty { ink.alpha(0.6) } else { ink },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watermark_input_is_single_line_and_does_not_split_surrogate_pairs() {
        let mut wm = State::default();
        wm.focus();
        let mut input = cpui::Input::default();
        input.text = "A\r\n测试🌙".repeat(6);
        wm.edit(&input);
        assert_eq!(wm.style.text, "A测试🌙".repeat(4));
        input.text.clear();
        input.push_key(Key::Backspace);
        wm.edit(&input);
        assert_eq!(wm.style.text.encode_utf16().count(), 18);
        let mut input = cpui::Input::default();
        input.push_key(Key::SelectAll);
        input.text = "Xoop".into();
        wm.edit(&input);
        assert_eq!(wm.style.text, "Xoop");
    }

    #[test]
    fn blank_watermark_is_preview_only_and_edits_are_reversible() {
        let shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::new(420, 240),
        };
        let mut board = Board::new(shot, Action::Long, false).unwrap();
        board.primary = Tool::Copy;
        board.select(board.full());
        board.command(Tool::Watermark);
        assert!(board.render(board.full()).pixels().all(|p| p[3] == 0));
        board.command(Tool::WatermarkText);
        let mut input = cpui::Input::default();
        input.text = "Xoop".into();
        assert!(board.watermark_input(&input));
        board.command(Tool::Pen);
        let painted = board.render(board.full());
        assert!(painted.pixels().any(|p| p[3] > 0));
        assert!(painted.pixels().all(|p| p[3] <= 26));
        board.undo(false);
        assert!(board.watermark.style.text.is_empty());
        board.undo(true);
        assert_eq!(board.render(board.full()), painted);
        board.clear_annotations();
        assert!(board.watermark.style.text.is_empty());
        board.undo(false);
        assert_eq!(board.watermark.style.text, "Xoop");
    }
}

impl Board {
    pub(super) fn record_watermark(&mut self, before: Style) {
        if before == self.watermark.style
            || (before.text.is_empty() && self.watermark.style.text.is_empty())
        {
            return;
        }
        if self.edits.len() >= MAX_EDITS {
            self.watermark.style = before;
            self.restore_watermark();
        } else {
            self.record(Edit::Watermark(before));
        }
    }
    pub(super) fn restore_watermark(&mut self) {
        self.watermark.before = None;
        self.watermark.popup = None;
        self.widths[Tool::Watermark.width_index()] = self.watermark.style.size as f32;
        if self.tool == Tool::Watermark {
            self.width = self.watermark.style.size as f32;
            if self.watermark.style.text.is_empty() {
                self.tool = Tool::Move;
            }
        }
    }
    pub(super) fn finish_watermark(&mut self) {
        if let Some(before) = self.watermark.before.take() {
            self.record_watermark(before);
        }
    }
    pub(super) fn watermark_input(&mut self, input: &cpui::Input) -> bool {
        if !self.watermark.focused() {
            return false;
        }
        if input.pressed
            || input.secondary
            || input
                .keys
                .iter()
                .any(|k| matches!(k, Key::Escape | Key::Enter | Key::Tab))
        {
            if input.keys.contains(&Key::Enter) && !input.text.is_empty() {
                self.watermark.edit(input);
            }
            self.finish_watermark();
            return !input.pressed;
        }
        self.watermark.edit(input);
        true
    }
}
