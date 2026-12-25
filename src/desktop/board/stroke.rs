//! Property strip state shared by the preview and the exported annotation.
use super::{Board, Edit, Mark, Point, Region, Tool, View, inside};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(super) struct Style {
    pub fill: bool,
    pub geometry: super::geometry::Style,
    pub dashed: bool,
    pub rounded: bool,
    pub hollow: bool,
    pub no_tail: bool,
}

pub(super) fn letter(input: &cpui::Input, c: char) -> bool {
    input.shortcuts.iter().any(|k| {
        !k.mods.cmd
            && !k.mods.ctrl
            && !k.mods.alt
            && matches!(k.key,cpui::KeyCode::Char(v) if v.to_ascii_lowercase()==c)
    }) || (input.shortcuts.is_empty()
        && !input.command
        && input.text.len() == 1
        && input.text.starts_with([c, c.to_ascii_uppercase()]))
}

impl Board {
    pub(super) fn change_style(&mut self, option: Tool) {
        use Tool::*;
        match option {
            Fill => {
                self.style.fill = !self.style.fill;
                self.style.dashed = false;
            }
            Dashed if self.tool != Marker && !self.style.geometry.soft() => {
                self.style.dashed = !self.style.dashed;
                self.style.fill = false;
            }
            Rounded if self.tool != Ellipse => self.style.rounded = !self.style.rounded,
            NoTail => self.style.no_tail = !self.style.no_tail,
            Hollow => self.style.hollow = !self.style.hollow,
            _ => return,
        }
        self.styles[self.tool.width_index()] = self.style;
        if let Some((i, before)) = self.snapshot()
            && let Edit::Mark(m) = &mut self.edits[i]
        {
            m.style = self.style;
            self.change(i, before);
        }
    }
}

impl Mark {
    pub(super) fn filled(&self) -> bool {
        self.solid_shape() || self.style.fill && self.tool.slot() == Tool::Box
    }
    pub(super) fn dashed(&self) -> bool {
        self.style.dashed
            && self.tool != Tool::Marker
            && !self.filled()
            && self.tool.slot() != Tool::Arrow
    }
    pub(super) fn sharp_join(&self) -> bool {
        !self.round_tip() && matches!(self.tool.slot(), Tool::Arrow | Tool::Box)
    }
    pub(super) fn dash_lengths(&self) -> [f32; 2] {
        match self.tool.slot() {
            Tool::Box => [10., 8.],
            Tool::Pen => [8., 6.],
            _ => [self.stroke_width() * 4., self.stroke_width() * 3.],
        }
    }
    pub(super) fn round_tip(&self) -> bool {
        self.custom() || self.style.rounded || self.tool == Tool::Marker || self.points.len() == 1
    }
    pub(super) fn contains_area(&self, (x, y): Point, tol: f32) -> bool {
        let mut last = (0., 0.);
        let mut inside = false;
        let mut edge = false;
        self.path(|start, b| {
            let (ax, ay) = last;
            if !start {
                let (dx, dy) = (b.0 - ax, b.1 - ay);
                if (ay > y) != (b.1 > y) && x < ax + (y - ay) * dx / dy {
                    inside = !inside;
                }
                let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy).max(0.0001))
                    .clamp(0., 1.);
                edge |= (x - ax - dx * t).hypot(y - ay - dy * t) <= tol;
            }
            last = b;
        });
        inside || edge
    }
}

pub(super) fn adjustment(input: &cpui::Input, include_wasd: bool) -> Point {
    use cpui::Key;
    let key = |key, c| (input.keys.contains(&key) || include_wasd && letter(input, c)) as i32;
    let step = if input.shift { 10. } else { 1. };
    (
        ((key(Key::Right, 'd') - key(Key::Left, 'a')) as f32) * step,
        ((key(Key::Down, 's') - key(Key::Up, 'w')) as f32) * step,
    )
}

impl Board {
    pub(super) fn wheel(&mut self, view: View, r: Region, (x, y): Point, direction: f32) {
        if self.wheel_lens(view.pixel((x, y)), direction) {
            return;
        }
        let bounds = view.rect(r);
        if !inside(bounds, (x, y)) {
            if self.demo || self.file {
                return;
            }
            let delta = if x >= bounds.x && x <= bounds.right() {
                (0., if y < bounds.y { -2. } else { 2. })
            } else if y >= bounds.y && y <= bounds.bottom() {
                (if x < bounds.x { -2. } else { 2. }, 0.)
            } else {
                return;
            };
            let moved = self.move_by(r, (delta.0 * direction, delta.1 * direction));
            if moved != r {
                let tool = self.tool;
                self.select(moved);
                self.tool = tool;
            }
            return;
        }
        let tool = self.tool;
        if !tool.annotation()
            || matches!(tool, Tool::Invert | Tool::Laser)
            || (tool == Tool::Highlight && !self.highlight_style.border)
        {
            return;
        }
        let (min, max, unit) = tool.type_slider(self.type_style);
        let value = (self.width * unit - direction).round().clamp(min, max);
        if self.width == value / unit {
            return;
        }
        self.width = value / unit;
        self.widths[tool.width_index()] = self.width;
        self.remember_width();
        if tool == Tool::Watermark {
            let prev = self.watermark.style.clone();
            self.watermark.style.size = value as u16;
            self.record_watermark(prev);
        }
        if let Some((i, before)) = self.snapshot()
            && let Edit::Mark(m) = &mut self.edits[i]
        {
            m.width = if tool.filter() {
                self.width
            } else {
                (self.width / view.scale.0).clamp(1., 64.)
            };
            self.change(i, before);
        }
    }
}
