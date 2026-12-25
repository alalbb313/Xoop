use super::*;

#[derive(Default)]
pub(in crate::desktop::board) struct Cursor {
    pub caret: usize,
    pub anchor: usize,
}

impl Cursor {
    pub(in crate::desktop::board) fn select_all(&mut self, text: &str) {
        self.anchor = 0;
        self.caret = text.len()
    }
    pub(super) fn field_edit(&mut self, ui: &Ui<'_>, text: &mut String) -> Result<bool> {
        let input = ui.input();
        let cut = input.keys.contains(&Key::Cut);
        if cut || input.keys.contains(&Key::Copy) {
            let start = self.anchor.min(self.caret);
            let end = self.anchor.max(self.caret);
            if start != end {
                crate::desktop::history::copy_text(ui, &text[start..end])?;
                if cut {
                    text.drain(start..end);
                    self.caret = start;
                    self.anchor = start;
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        Ok(self.edit(text, input, false))
    }

    pub(super) fn edit(&mut self, t: &mut String, input: &cpui::Input, multiline: bool) -> bool {
        let key = |k| input.keys.contains(&k);
        if key(Key::SelectAll) {
            self.select_all(t)
        }
        let i = self.caret.min(t.len());
        let left = t[..i].char_indices().next_back().map_or(0, |(i, _)| i);
        let right = t[i..].chars().next().map_or(i, |c| i + c.len_utf8());
        let home = t[..i].rfind('\n').map_or(0, |p| p + 1);
        let end = t[i..].find('\n').map_or(t.len(), |p| i + p);
        let vertical = |row: &str| {
            row.char_indices()
                .nth(t[home..i].chars().count())
                .map_or(row.len(), |(i, _)| i)
        };
        let to = if key(Key::Home) || key(Key::WordLeft) {
            Some(home)
        } else if key(Key::End) || key(Key::WordRight) {
            Some(end)
        } else if key(Key::Left) {
            Some(left)
        } else if key(Key::Right) {
            Some(right)
        } else if multiline && key(Key::Up) && home > 0 {
            let start = t[..home - 1].rfind('\n').map_or(0, |p| p + 1);
            Some(start + vertical(&t[start..home - 1]))
        } else if multiline && key(Key::Down) && end < t.len() {
            let row = t[end + 1..].split('\n').next().unwrap();
            Some(end + 1 + vertical(row))
        } else {
            None
        };
        if let Some(to) = to {
            self.caret = to;
            if !input.shift {
                self.anchor = to
            }
        }
        let mut insert = input.text.replace("\r\n", "\n").replace('\r', "\n");
        insert.retain(|c| !c.is_control() || (multiline && c == '\n'));
        if multiline && key(Key::Enter) && !insert.ends_with('\n') {
            insert.push('\n')
        }
        if !key(Key::Backspace) && !key(Key::Delete) && insert.is_empty() {
            return false;
        }
        if self.anchor == self.caret {
            if key(Key::Backspace) {
                self.anchor = left
            }
            if key(Key::Delete) {
                self.anchor = right
            }
        }
        let a = self.caret.min(self.anchor);
        let b = self.caret.max(self.anchor);
        let max: usize = if multiline { 16384 } else { 256 };
        let insert = insert
            .chars()
            .take(max.saturating_sub(t.len() - (b - a)))
            .collect::<String>();
        t.replace_range(a..b, &insert);
        self.caret = a + insert.len();
        self.anchor = self.caret;
        true
    }
}

impl Board {
    pub(in crate::desktop::board) fn edit_text(&mut self, ui: &Ui<'_>) {
        let Some(m) = &mut self.text else { return };
        // Measurement text is generated from geometry until the user
        // explicitly types a replacement. Empty edits restore auto mode.
        if self.typography.cursor.caret > m.label.len()
            || self.typography.cursor.anchor > m.label.len()
        {
            self.typography.cursor.select_all(&m.label);
        }
        let input = ui.input();
        let cursor = &mut self.typography.cursor;
        let cut = input.keys.contains(&Key::Cut);
        if cut || input.keys.contains(&Key::Copy) {
            let start = cursor.anchor.min(cursor.caret);
            let end = cursor.anchor.max(cursor.caret);
            if start != end {
                if let Err(e) = crate::desktop::history::copy_text(ui, &m.label[start..end]) {
                    self.copy_error = Some(e.to_string());
                } else if cut {
                    m.label.drain(start..end);
                    cursor.caret = start;
                    cursor.anchor = start;
                }
            }
        } else {
            cursor.edit(&mut m.label, input, true);
        }
    }
    pub(in crate::desktop::board) fn click_text(
        &mut self,
        view: View,
        pos: Point,
        dragging: bool,
    ) -> bool {
        let Some(m) = &self.text else { return false };
        let actual_len = m.label.len();
        let measure = m.measurement();
        let m = measure.as_ref().unwrap_or(m);
        let r = m.text_rect();
        let (x, y) = editing::rotate(view.pixel(pos), glyphs::center(r), -m.angle);
        if !dragging && !inside(r, (x, y)) {
            return false;
        }
        let mut start = 0;
        let row = ((y - r.y) / (m.width * 7.5)) as usize;
        let mut at = m.label.len();
        for (i, line) in m.label.split('\n').enumerate() {
            if i == row {
                at = start + glyphs::index_at(m, line, x - r.x);
                break;
            }
            start += line.len() + 1;
        }
        let at = at.min(actual_len);
        self.typography.cursor.caret = at;
        if !dragging && !self.shift {
            self.typography.cursor.anchor = at
        }
        self.typography.selecting = true;
        true
    }
    pub(in crate::desktop::board) fn draw_text_editor(&self, view: View, p: &mut Painter<'_>) {
        let Some(original) = &self.text else { return };
        let measure = original.measurement();
        let m = measure.as_ref().unwrap_or(original);
        let cursor = &self.typography.cursor;
        let scale = view.scale.0;
        let font = m.type_style.font(m.width * 6. * scale);
        let r = m.text_rect();
        let c = view.screen(glyphs::center(r));
        let rotate = |x, y| editing::rotate((x, y), c, m.angle);
        let (x, y) = view.screen(m.points[0]);
        let range = cursor.anchor.min(cursor.caret)..cursor.anchor.max(cursor.caret);
        let mut start = 0;
        let color = Color::hex(m.color);
        let h = font.size * 1.25;
        let mut caret = (x, y);
        let rect = |x, y, w, h| {
            let mut path = Path::new();
            for (i, (a, b)) in [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
                .into_iter()
                .enumerate()
            {
                let (u, v) = rotate(a, b);
                if i == 0 {
                    path.move_to(u, v);
                } else {
                    path.line_to(u, v);
                }
            }
            path.close();
            path
        };
        let border = rect(x - 3., y - 3., r.w * scale + 6., r.h * scale + 6.);
        p.stroke_path(
            &border,
            cpui::StrokeStyle::new(1.).dash(&[4., 3.], 0.),
            Color::hex(0x34c759),
        );
        for (row, line) in m.label.split('\n').enumerate() {
            let y = y + row as f32 * h;
            let col = |i: usize| {
                x + m.line_width(&line[..i.saturating_sub(start).min(line.len())]) * scale
            };
            if start <= cursor.caret && cursor.caret <= start + line.len() {
                caret = (col(cursor.caret), y)
            }
            if range.start < start + line.len() && range.end > start {
                let left = col(range.start);
                p.fill_path(
                    &rect(left, y, col(range.end) - left, h),
                    cpui::FillRule::NonZero,
                    Color::hex(0x0078d7),
                );
            }
            start += line.len() + 1;
        }
        if measure.is_none() && range == (0..m.label.len()) && !range.is_empty() {
            let mut selected = m.clone();
            selected.color = 0xffffff;
            selected.type_style.stroke = false;
            selected.draw(view, p);
        } else {
            original.draw(view, p)
        }
        let (mut x, y) = rotate(caret.0, caret.1);
        if let Some(ime) = p.ime()
            && !ime.preedit().is_empty()
        {
            let w = p.measure(font, ime.preedit());
            p.text(font, (x, y), ime.preedit(), color);
            p.line((x, y + h), (x + w, y + h), 1., color);
            x += w;
        }
        if range.is_empty() {
            p.line(
                (x, y),
                rotate(caret.0 + (x - rotate(caret.0, caret.1).0), caret.1 + h),
                1.5,
                color,
            )
        }
        p.ime_caret(Rect::new(x, y, 1.5, h));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_unicode_and_multiline() {
        let mut c = Cursor::default();
        let mut text = String::new();
        let mut i = cpui::Input::default();
        i.text = "汉🙂".into();
        c.edit(&mut text, &i, true);
        let mut i = cpui::Input::default();
        i.push_key(Key::Enter);
        c.edit(&mut text, &i, true);
        assert_eq!(text, "汉🙂\n");
        let mut i = cpui::Input::default();
        i.push_key(Key::Backspace);
        c.edit(&mut text, &i, true);
        c.edit(&mut text, &i, true);
        assert_eq!(text, "汉");
        c.select_all(&text);
        c.edit(&mut text, &i, true);
        assert_eq!(text, "");
    }
}
