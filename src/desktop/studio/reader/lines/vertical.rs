//! Preserve the logical UTF-8 string and use advances on the Y axis for
//! upright text. No synthetic newlines should reach the clipboard or editor.
use super::*;

pub(super) fn column(area: Rect, text: &str) -> bool {
    // Fallback for regions without an angle. Only treat a narrow,
    // multi-character run as a column, never a single tall "I" or an
    // unlocated fallback rectangle. Flow uses the same aspect threshold.
    area.h > area.w * 1.8 && text.chars().filter(|c| !c.is_whitespace()).nth(1).is_some()
}

impl Line {
    pub(super) fn column_cell(&self, area: Rect) -> f32 {
        area.h / self.text.chars().count().max(1) as f32
    }

    pub(super) fn column_font_size(&self, area: Rect, step: f32) -> f32 {
        if self.metrics.em > 0. {
            self.font_size(step).min(area.w)
        } else {
            ((area.w * 0.70).min(step) / 0.96).clamp(7., 300.)
        }
    }

    pub(super) fn layout_column(&mut self) {
        let step = self.column_cell(self.rect);
        self.size = self.column_font_size(self.rect, step);
        self.stops.clear();
        for (i, (byte, _)) in self.text.char_indices().enumerate() {
            self.stops.push((byte, i as f32 * step));
        }
        self.stops.push((self.text.len(), self.rect.h));
    }

    pub(super) fn draw_column(
        &self,
        p: &mut Painter<'_>,
        opacity: f32,
        caret: Option<usize>,
        preedit: &str,
    ) {
        let r = self.rect;
        let font = self.font(self.size);
        if let Some((a, b)) = self.selection {
            let top = self.advance(a);
            p.rect(
                Rect::new(r.x, top, r.w, (self.advance(b) - top).max(1.)),
                Color::hex(0x1890ff).alpha(opacity),
            );
        }
        for pair in self.stops.windows(2) {
            let [(a, y), (b, end)] = [pair[0], pair[1]];
            let symbol = &self.text[a..b];
            let x = r.x + (r.w - p.measure(font, symbol)) * 0.5;
            let y = r.y + (y + end - self.size) * 0.5;
            let ink = if self.selection.is_some_and(|(lo, hi)| a >= lo && b <= hi) {
                Color::hex(0xffffff)
            } else {
                self.ink
            };
            p.text(font, (x, y), symbol, ink.alpha(opacity));
        }
        if let Some(byte) = caret {
            let y = self.advance(byte);
            p.ime_caret(Rect::new(r.x, y, r.w, 1.));
            if !preedit.is_empty() {
                let width = p.measure(font, preedit);
                p.rect(Rect::new(r.x, y, width, self.size), self.paper);
                p.text(font, (r.x, y), preedit, self.ink);
            }
            p.line((r.x, y), (r.right(), y), 1., ACCENT);
        }
    }
}

impl Document {
    pub(super) fn column_selection(&mut self, from: Caret, to: Caret) -> bool {
        let (Some(a), Some(b)) = (self.rows.get(from.0), self.rows.get(to.0)) else {
            return false;
        };
        if !a.vertical || !b.vertical || a.stops.is_empty() || b.stops.is_empty() {
            return false;
        }
        let (start, end) = (a.advance(from.1), b.advance(to.1));
        let (top, bottom) = (start.min(end), start.max(end));
        let left = a.rect.x.min(b.rect.x);
        let right = a.rect.right().max(b.rect.right());
        self.caret = None;
        self.sparse = true;
        for row in &mut self.rows {
            let r = row.rect;
            if row.vertical && r.right() >= left && r.x <= right {
                row.range(row.hit(top), row.hit(bottom));
            } else {
                row.selection = None;
            }
        }
        true
    }
}
