//! ToolSub persists the active variant and the main slider separately
//! from the toolbar layout. Colors, text, inline switches and marks stay local
//! to the board. Unset entries continue to follow "Initial properties".
use super::*;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct ToolStyle {
    selection: SelectionStyle,
    forms: [Option<u8>; 7],   // indexed by Property, like Initial::order
    sizes: [Option<u16>; 11], // indexed by Tool::width_index
    emoji: Option<u16>,
    sides: Option<u8>,
    points: Option<u8>,
}

impl ToolStyle {
    pub(crate) fn reset_tools(&mut self) {
        *self = Self {
            selection: self.selection,
            ..Default::default()
        };
    }

    // An explicit change in Initial properties takes precedence over just
    // that remembered value. Keep other tools and selection effects intact.
    pub(crate) fn forget_form(&mut self, prop: Prop) {
        if let Some(form) = self.forms.get_mut(prop as usize) {
            *form = None;
        }
    }

    pub(crate) fn forget_value(&mut self, prop: Prop, key: usize) {
        if key == prop.key() {
            self.sizes[initial_icon(prop, 0, true).width_index()] = None;
            if prop == Prop::Number {
                self.emoji = None;
            }
        } else if prop == Prop::Rect {
            match key {
                10 => self.sides = None,
                11 => self.points = None,
                _ => {}
            }
        }
    }
}

impl Board {
    pub(super) fn sync_tool_memory(&mut self, cfg: &crate::desktop::ToolsConfig) {
        if !cfg.remember_tool_style {
            self.remembered = None;
            self.style_dirty = false;
        } else if !self.style_dirty {
            // Cached pages and open editors can miss a toggle or an edit in
            // settings. Refresh their baseline without restyling existing marks.
            self.remembered = Some(cfg.remembered_style(self.demo));
        }
    }

    pub(in crate::desktop) fn restore_tool_style(&mut self, style: ToolStyle) {
        self.restore_selection_style(style.selection);
        self.remembered = Some(style);
    }

    pub(in crate::desktop) fn take_tool_style(&mut self) -> Option<ToolStyle> {
        let selection = self.take_selection_style();
        let style = self.remembered.as_mut()?;
        if let Some(selected) = selection {
            style.selection = selected;
            self.style_dirty = true;
        }
        std::mem::take(&mut self.style_dirty).then_some(*style)
    }

    pub(super) fn current_form(&self, prop: Prop) -> u8 {
        if prop != Prop::Mosaic
            && let Some(s) = &self.remembered
            && let Some(&Some(id)) = s.forms.get(prop as usize)
            && (id as usize) < prop.choices().len()
        {
            return id;
        }
        self.appearance.initial.form(prop)
    }

    pub(super) fn remember_form(&mut self, prop: Prop, button: Tool) {
        // Mosaic/blur is a session toggle, not a persistent variant.
        if prop != Prop::Mosaic
            && let Some(state) = self.remembered.as_mut()
            && let Some(id) = (0..prop.choices().len() as u8).find(|&n| sub_form(prop, n) == button)
        {
            state.forms[prop as usize] = Some(id);
            self.style_dirty = true;
        }
    }

    pub(super) fn restore_sliders(&mut self) {
        let Some(s) = &self.remembered else { return };
        let g = &mut self.styles[Tool::Box.width_index()].geometry;
        g.sides = s.sides.unwrap_or(g.sides).clamp(3, 20);
        g.points = s.points.unwrap_or(g.points).clamp(3, 20);
        for p in Prop::ALL {
            if p == Prop::Cursor {
                continue;
            }
            let t = initial_icon(p, 0, true);
            let i = t.width_index();
            let (lo, hi, unit) = t.slider();
            if let Some(value) = s.sizes[i] {
                self.widths[i] = (value as f32).clamp(lo, hi) / unit;
            }
        }
        self.watermark.style.size = self.widths[Tool::Watermark.width_index()] as u16;
        let number = &mut self.widths[Tool::Number.width_index()];
        let emoji = s
            .emoji
            .map(f32::from)
            .unwrap_or_else(|| self.appearance.initial.value(Prop::Number));
        self.typography.badge_width = Some(*number);
        self.typography.emoji_width = Some(emoji.clamp(20., 240.) / 4.);
        if self.type_style.kind == typography::Kind::Emoji {
            *number = emoji.clamp(20., 240.) / 4.;
        }
    }

    pub(super) fn remember_width(&mut self) {
        let Some(s) = self.remembered.as_mut() else {
            return;
        };
        let (lo, hi, unit) = self.tool.type_slider(self.type_style);
        let value = (self.width * unit).round().clamp(lo, hi) as u16;
        if self.tool == Tool::Number && self.type_style.kind == typography::Kind::Emoji {
            s.emoji = Some(value);
        } else {
            s.sizes[self.tool.width_index()] = Some(value);
        }
        self.style_dirty = true;
    }

    pub(super) fn remember_sides(&mut self, control: geometry::Control) {
        let Some(s) = self.remembered.as_mut() else {
            return;
        };
        match control {
            geometry::Control::Sides => s.sides = Some(self.style.geometry.sides),
            geometry::Control::Points => s.points = Some(self.style.geometry.points),
            _ => return,
        }
        self.style_dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(memory: Option<ToolStyle>) -> Board {
        let shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::new(120, 80),
        };
        let mut b = Board::new(shot, Action::Capture, false).unwrap();
        b.appearance.initial.reorder(Prop::Rect, 1, 0);
        b.appearance.initial.set(Prop::Text.key(), 42);
        if let Some(style) = memory {
            b.restore_tool_style(style);
        }
        b.configure_initial();
        b
    }

    fn click(b: &mut Board, t: Tool) {
        b.form_press = true;
        b.drag = Some(Drag::Button(t));
        b.finish(Some(t));
        b.form_press = false;
    }

    fn width(b: &mut Board, value: f32) {
        b.drag = Some(Drag::Width(0., None));
        b.width = value;
        b.widths[b.tool.width_index()] = value;
        b.finish(None);
    }

    #[test]
    fn wheel_adjustments_and_explicit_initial_edits_share_the_correct_slot() {
        let mut b = board(None);
        let mut cfg = crate::desktop::ToolsConfig {
            remember_tool_style: true,
            ..Default::default()
        };
        b.sync_tool_memory(&cfg);
        b.command(Tool::Pen);
        let region = b.full();
        let view = View::new((120., 80.), region, false, 0.);
        b.wheel(view, region, (40., 40.), -1.);
        cfg.tool_style = b.take_tool_style().unwrap();
        assert_eq!(cfg.tool_style.sizes[Tool::Pen.width_index()], Some(5));
        cfg.tool_style.sides = Some(8);
        cfg.tool_style.forms[Prop::Rect as usize] = Some(3);
        cfg.tool_style.forget_value(Prop::Pen, Prop::Pen.key());
        cfg.tool_style.forget_form(Prop::Rect);
        assert_eq!(cfg.tool_style.sides, Some(8));
        assert_eq!(cfg.tool_style.sizes[Tool::Pen.width_index()], None);
        assert_eq!(cfg.tool_style.forms[Prop::Rect as usize], None);
        cfg.tool_style.selection.shadow = true;
        cfg.remembered_style_mut(false).reset_tools();
        assert_eq!(cfg.tool_style.sides, None);
        assert_eq!(cfg.remembered_style(true).sides, Some(8));
        assert!(cfg.tool_style.selection.shadow);
        cfg.remember_tool_style = false;
        b.sync_tool_memory(&cfg);
        b.wheel(view, region, (40., 40.), -1.);
        assert!(b.take_tool_style().is_none());
    }

    #[test]
    fn style_memory_restores_variants_not_toolbar_order_or_session_toggles() {
        let mut b = board(Some(serde_json::from_str("{}").unwrap()));
        assert!(b.take_tool_style().is_none());
        b.command(Tool::Box);
        assert_eq!(b.tool, Tool::Ellipse);
        click(&mut b, Tool::Star);
        b.command(Tool::Fill);
        width(&mut b, 13.);
        let control = geometry::Control::Points;
        b.drag = Some(Drag::Geometry(b.geometry_slider(control, 0.)));
        b.style.geometry.points = 12;
        b.finish(None);
        b.command(Tool::Pen);
        click(&mut b, Tool::Marker);
        b.command(Tool::Arrow);
        click(&mut b, Tool::Shape(geometry::Control::Big));
        b.command(Tool::Line);
        click(&mut b, Tool::Shape(geometry::Control::Bubble));
        b.command(Tool::Highlight);
        click(&mut b, Tool::HighlightEllipse);
        b.command(Tool::Mosaic);
        click(&mut b, Tool::Blur);
        b.selection_style.shadow = true;
        b.selection_dirty = true;
        let saved = b.take_tool_style().unwrap();
        assert!(b.take_tool_style().is_none());
        let serialized = serde_json::to_string(&saved).unwrap();
        let mut b = board(Some(serde_json::from_str(&serialized).unwrap()));
        assert!(b.selection_style.shadow);
        assert_eq!(b.appearance.initial.form(Prop::Rect), 1);
        b.command(Tool::Box);
        assert_eq!(
            (b.tool, b.width, b.style.geometry.points),
            (Tool::Star, 13., 12)
        );
        assert_eq!(b.style, b.styles[Tool::Box.width_index()]);
        assert!(!b.style.fill);
        click(&mut b, Tool::Star);
        assert_eq!(b.tool, Tool::Ellipse);
        assert_eq!(
            b.take_tool_style().unwrap().forms[Prop::Rect as usize],
            Some(1)
        );
        b.command(Tool::Pen);
        assert_eq!(b.tool, Tool::Marker);
        b.command(Tool::Arrow);
        assert_eq!(b.style.geometry.form, Some(geometry::Control::Big));
        b.command(Tool::Line);
        assert_eq!(b.style.geometry.form, Some(geometry::Control::Bubble));
        assert!(b.highlight_style.ellipse);
        assert!(!b.mosaic_blur);
        b.command(Tool::Text);
        assert_eq!(b.width, 7.);
    }

    #[test]
    fn numeric_and_emoji_sizes_are_independent_and_writes_wait_for_release() {
        let mut b = board(Some(ToolStyle::default()));
        b.command(Tool::Number);
        b.drag = Some(Drag::Width(0., None));
        assert!(b.take_tool_style().is_none());
        width(&mut b, 11.);
        click(&mut b, Tool::Type(typography::Control::Emoji));
        width(&mut b, 58.);
        let mut b = board(b.take_tool_style());
        b.command(Tool::Number);
        assert_eq!(b.type_style.kind, typography::Kind::Emoji);
        assert_eq!(b.width, 58.);
        click(&mut b, Tool::Type(typography::Control::Emoji));
        assert_eq!(b.width, 11.);
        click(&mut b, Tool::Type(typography::Control::Letter));
        let b = board(b.take_tool_style());
        assert_eq!(b.type_style.kind, typography::Kind::Letter);
    }

    #[test]
    fn disabled_style_memory_keeps_defaults_and_invalid_values_are_bounded() {
        let mut b = board(None);
        b.command(Tool::Box);
        click(&mut b, Tool::Polygon);
        width(&mut b, 15.);
        assert!(b.take_tool_style().is_none());
        let mut style = ToolStyle::default();
        style.forms[Prop::Rect as usize] = Some(255);
        style.sizes[Tool::Text.width_index()] = Some(5000);
        style.sides = Some(1);
        let mut b = board(Some(style));
        b.command(Tool::Box);
        assert_eq!(b.tool, Tool::Ellipse);
        assert_eq!(b.style.geometry.sides, 3);
        b.command(Tool::Text);
        assert_eq!(b.width, 333. / 6.);
    }
}
