//! Group controls affect the selected source marks in one undo transaction.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Common {
    color: Option<palette::Tone>,
    width: Option<f32>,
    slider: (f32, f32, f32),
}
impl Board {
    fn common(&self) -> Option<Common> {
        if self.focused.len() < 2 || self.tool != Tool::Move {
            return None;
        }
        let mut selected = self
            .focused
            .iter()
            .filter_map(|&i| match self.edits.get(i) {
                Some(Edit::Mark(m)) => Some(m),
                _ => None,
            });
        let first = selected.next()?;
        let slider = first.tool.type_slider(first.type_style);
        let mut width = (first.tool != Tool::Invert).then_some(first.width);
        let mut color = (!first.tool.filter()).then_some(palette::Tone {
            rgb: first.color,
            percent: ((u32::from(first.alpha()) * 100 + 127) / 255) as u8,
        });
        for mark in selected {
            if mark.tool.type_slider(mark.type_style) != slider
                || mark.tool == Tool::Invert
                || (mark.width - first.width).abs() > 0.01
            {
                width = None;
            }
            if mark.tool.filter() || mark.color != first.color || mark.alpha() != first.alpha() {
                color = None;
            }
        }
        Some(Common {
            color,
            width,
            slider,
        })
    }
    pub(in crate::desktop::board) fn group_tone(&self) -> Option<palette::Tone> {
        self.common()?.color
    }
    pub(in crate::desktop::board) fn group_input(
        &mut self,
        ui: &mut Ui<'_>,
        bar: &Toolbar,
        pos: Option<Point>,
    ) -> bool {
        let current = bar.common;
        let input = ui.input();
        let hit = pos.and_then(|p| bar.hit(p));
        if let Some(common) = current
            && !self.palette
            && self.group_sizes.is_empty()
        {
            if hit == Some(Tool::Color) && common.color.is_none() && input.pressed {
                return true;
            }
            let wheel = hit == Some(Tool::Width) && input.scroll != 0.;
            if hit != Some(Tool::Width) || !input.pressed && !wheel {
                return false;
            }
            if common.width.is_none() || self.edits.len() >= MAX_EDITS {
                return true;
            }
            self.group_sizes = self
                .focused
                .iter()
                .filter_map(|&i| match self.edits.get(i) {
                    Some(Edit::Mark(m)) => Some((i, m.clone())),
                    _ => None,
                })
                .collect();
        }
        if self.group_sizes.is_empty() {
            return false;
        }
        if input.cancel || current.is_none() || input.keys.contains(&Key::Escape) {
            for (i, m) in std::mem::take(&mut self.group_sizes) {
                if let Some(e) = self.edits.get_mut(i) {
                    *e = Edit::Mark(m);
                }
            }
            ui.request_repaint();
            return true;
        }
        let common = current.unwrap();
        let (lo, hi, unit) = common.slider;
        if let Some(p) = pos {
            let value = if input.scroll != 0. {
                common.width.unwrap_or(lo) * unit - input.scroll.signum()
            } else {
                lo + (hi - lo) * (p.0 - bar.width_start()) / bar.track_length().max(1.)
            };
            for &(i, _) in &self.group_sizes {
                if let Some(Edit::Mark(m)) = self.edits.get_mut(i) {
                    m.width = value.round().clamp(lo, hi) / unit;
                }
            }
        }
        if input.released || !input.down || input.scroll != 0. {
            let originals = std::mem::take(&mut self.group_sizes);
            if originals
                .iter()
                .any(|(i, m)| matches!(self.edits.get(*i),Some(Edit::Mark(n)) if n!=m))
            {
                self.record(Edit::Transform(originals));
            }
        }
        ui.request_repaint();
        true
    }
}
impl Toolbar {
    pub(super) fn group_controls(&mut self, board: &Board, size: Point) -> bool {
        let Some(common) = board.common() else {
            return false;
        };
        self.common = Some(common);
        let s = self.scale;
        let width = (204. * s).min(self.work.w);
        let anchor = center(self.panel).0;
        let panel = self.bubble(size, anchor, width, board.palette);
        self.buttons.push((
            Tool::Color,
            Rect::new(panel.x + 7. * s, panel.y, 36. * s, self.slot),
        ));
        self.track = panel.x + 53. * s;
        self.add_slider(Tool::Width, self.track, panel.y);
        true
    }
    pub(super) fn draw_common(
        &self,
        p: &mut Painter<'_>,
        theme: &Palette,
        t: Tool,
        r: Rect,
    ) -> bool {
        let Some(common) = self.common else {
            return false;
        };
        let s = self.scale;
        let (x, y) = center(r);
        match t {
            Tool::Color if common.color.is_none() => {
                p.rounded(
                    Rect::new(x - 10. * s, y - 10. * s, 20. * s, 20. * s),
                    5. * s,
                    theme.hover,
                );
                p.text(
                    Font::ui(12. * s),
                    (x - 6. * s, y - 7. * s),
                    "—",
                    theme.icon.alpha(0.5),
                );
            }
            Tool::Width => {
                let (lo, hi, unit) = common.slider;
                let start = r.x + 7. * s;
                let len = self.track_length();
                let disabled = common.width.is_none();
                let value = (common.width.unwrap_or(0.) * unit).clamp(lo, hi);
                let offset = (value - lo) * len / (hi - lo).max(1.);
                p.rounded(
                    Rect::new(start, y - 2. * s, len, 4. * s),
                    2. * s,
                    theme.hover,
                );
                if !disabled && offset > 0. {
                    p.rounded(Rect::new(start, y - 2. * s, offset, 4. * s), 2. * s, ACTIVE);
                }
                let color = if disabled {
                    theme.icon.alpha(0.4)
                } else {
                    theme.icon
                };
                dot(p, (start + offset, y), 7. * s, color);
                let label = if disabled {
                    "—".to_owned()
                } else {
                    format!("{value:.0}")
                };
                let font = Font::ui(12. * s);
                let left = start + len + 22. * s - p.measure(font, &label) * 0.5;
                p.text(font, (left, y - 7. * s), label, color);
            }
            _ => return false,
        }
        true
    }
}
