//! Screenshot color picker. Positions use ImageEditColorPopup
//! logical coordinates, independent of monitor scale or toolbar density.
use super::*;
mod embedded;
mod paint;
pub(in crate::desktop) use embedded::ColorPopup;
pub(super) use paint::swatch;

const MIN: u8 = 10;
const MAX: u8 = 100;
pub(super) const PRESETS: [u32; 6] = [0xff272c, 0x00ff40, 0x1677ff, 0xffcc00, 0x0f0f0f, 0xffffff];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Tone {
    pub(super) rgb: u32,
    pub(super) percent: u8,
}

impl Default for Tone {
    fn default() -> Self {
        Self {
            rgb: PRESETS[0],
            percent: MAX,
        }
    }
}

impl Tone {
    pub(super) fn initial(style: crate::desktop::ToolbarStyle) -> Self {
        Self {
            rgb: style.initial.color & 0xff_ffff,
            percent: style.initial.color_opacity.clamp(MIN, MAX),
        }
    }

    pub(super) fn alpha(self) -> u8 {
        ((self.percent as u16 * 255 + 50) / 100) as u8
    }

    pub(super) fn color(self) -> Color {
        Color::hex(self.rgb).alpha(self.percent as f32 / 100.)
    }
}

#[derive(Default, Debug)]
struct Hsv {
    hue: f32,
    saturation: f32,
    value: f32,
}
impl Hsv {
    // Preserve the last hue when moving the crosshair to the grey axis.
    fn read(&mut self, rgb: u32) {
        let [_, r, g, b] = rgb.to_be_bytes().map(f32::from);
        let max = r.max(g).max(b);
        let chroma = max - r.min(g).min(b);
        self.value = max / 255.;
        self.saturation = chroma / max.max(1.);
        if chroma > 0. {
            let segment = if max == r {
                (g - b) / chroma
            } else if max == g {
                2. + (b - r) / chroma
            } else {
                4. + (r - g) / chroma
            };
            self.hue = segment.rem_euclid(6.) / 6.;
        }
    }

    fn rgb(&self) -> u32 {
        let x = self.hue * 6.;
        let channel = |offset: f32| {
            let k = (x + offset).rem_euclid(6.);
            let v = self.value * (1. - self.saturation * k.min(4. - k).clamp(0., 1.));
            (255. * v).round() as u8
        };
        u32::from_be_bytes([0, channel(5.), channel(3.), channel(1.)])
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Board,
    Hue,
    Alpha,
    Dropper,
    Hex,
    Percent,
    Preset(usize),
}

impl Part {
    fn hit((x, y): Point) -> Option<Self> {
        match (x, y) {
            (14.0..=188., 14.0..=154.) => Some(Self::Board),
            (48.0..=196., 160.0..=184.) => Some(Self::Hue),
            (48.0..=196., 186.0..=210.) => Some(Self::Alpha),
            (14.0..=42., 171.0..=199.) => Some(Self::Dropper),
            (14.0..=136., 218.0..=246.) => Some(Self::Hex),
            (146.0..=188., 218.0..=246.) => Some(Self::Percent),
            (14.0..=188., 257.0..=281.) if (x - 14.) % 30. <= 24. => {
                Some(Self::Preset(((x - 14.) / 30.) as usize))
            }
            _ => None,
        }
    }
}

struct Field {
    part: Part,
    value: String,
    anchor: usize,
    caret: usize,
}

impl Field {
    fn new(part: Part, tone: Tone) -> Self {
        let value = if part == Part::Hex {
            format!("#{:06X}", tone.rgb)
        } else {
            tone.percent.to_string()
        };
        Self {
            part,
            anchor: 0,
            caret: value.len(),
            value,
        }
    }

    fn range(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    // Only ASCII color codes and decimal digits can enter either field.
    fn edit(&mut self, input: &cpui::Input) -> Option<u32> {
        self.edit_range(input, MIN)
    }
    fn edit_range(&mut self, input: &cpui::Input, min: u8) -> Option<u32> {
        let key = |k| input.keys.contains(&k);
        if key(Key::SelectAll) {
            self.anchor = 0;
            self.caret = self.value.len();
        }
        let prev = self.caret.saturating_sub(1);
        let next = (self.caret + 1).min(self.value.len());
        let target = if key(Key::Left) {
            Some(prev)
        } else if key(Key::Right) {
            Some(next)
        } else if key(Key::Home) {
            Some(0)
        } else if key(Key::End) {
            Some(self.value.len())
        } else {
            None
        };
        if let Some(target) = target {
            self.caret = target;
            if !input.shift {
                self.anchor = target;
            }
        }
        let hex = self.part == Part::Hex;
        let mut typed = input.text.trim().to_ascii_uppercase();
        if hex {
            typed.retain(|c| c != ' ' && c != '\t');
        }
        if !typed.chars().all(|c| {
            if hex {
                c.is_ascii_hexdigit() || c == '#'
            } else {
                c.is_ascii_digit()
            }
        }) {
            return None;
        }
        if typed.is_empty() && !key(Key::Backspace) && !key(Key::Delete) && !key(Key::Cut) {
            return None;
        }
        if self.anchor == self.caret {
            if key(Key::Backspace) {
                self.anchor = prev;
            }
            if key(Key::Delete) {
                self.anchor = next;
            }
        }
        let range = self.range();
        let limit = if hex { 7 } else { 3 };
        if self.value.len() - range.len() + typed.len() > limit {
            return None;
        }
        self.caret = range.start + typed.len();
        self.anchor = self.caret;
        self.value.replace_range(range, &typed);
        if hex {
            let s = self.value.trim_start_matches('#');
            if s.len() == 6 {
                u32::from_str_radix(s, 16).ok()
            } else {
                None
            }
        } else {
            self.value
                .parse::<u32>()
                .ok()
                .map(|n| n.clamp(min.into(), MAX.into()))
        }
    }
}

#[derive(Default)]
pub(super) struct Picker {
    tools: [Tone; 11],
    initial: Option<Tone>,
    linked: bool,
    pending_rgb: Option<u32>,
    marker_percent: Option<u8>,
    hsv: Hsv,
    pub(super) stroke: bool,
    drag: Option<Part>,
    field: Option<Field>,
    picking: bool,
    // Snapshot once for a continuous gesture, regardless of pointer frame rate.
    before: Vec<(usize, Mark)>,
    watermark_before: Option<watermark::Style>,
}

impl Picker {
    // Open editors can survive a change in settings, including a reset.
    // Don't overwrite the active tool on every live configuration refresh.
    pub(super) fn configure(&mut self, style: crate::desktop::ToolbarStyle) {
        let initial = Tone::initial(style);
        let linked = style.initial.color_link;
        if self.initial == Some(initial) && self.linked == linked {
            return;
        }
        if self.pending_rgb.is_some() && linked {
            return;
        }
        self.initial = Some(initial);
        self.linked = linked;
        self.pending_rgb = None;
        self.tools.fill(initial);
        // The marker has its own initial opacity, like the watermark.
        self.marker_percent = Some(style.initial.info(12).1 as u8);
    }

    fn link_rgb(&mut self, rgb: u32) {
        if !self.linked {
            return;
        }
        for tool in &mut self.tools {
            tool.rgb = rgb;
        }
        if let Some(initial) = &mut self.initial {
            initial.rgb = rgb;
        }
        self.pending_rgb = Some(rgb);
    }

    pub(super) fn activate(&mut self, tool: Tool) {
        // Re-selecting an older mark temporarily loads its own color. The
        // next newly activated tool should still start on the linked RGB.
        if self.linked
            && let Some(initial) = self.initial
        {
            self.tools[tool.width_index()].rgb = initial.rgb;
        }
    }

    pub(super) fn remember(&mut self, mark: &Mark) {
        self.store(
            mark.tool,
            Tone {
                rgb: mark.color,
                percent: ((mark.alpha() as u16 * 100 + 127) / 255) as u8,
            },
        );
    }

    fn store(&mut self, tool: Tool, tone: Tone) {
        let entry = &mut self.tools[tool.width_index()];
        entry.rgb = tone.rgb;
        if tool == Tool::Marker {
            self.marker_percent = Some(tone.percent);
        } else {
            entry.percent = tone.percent;
        }
    }

    pub(super) fn tool(&self, tool: Tool) -> Tone {
        let mut tone = self.tools[tool.width_index()];
        if tool == Tool::Marker {
            tone.percent = self.marker_percent.unwrap_or(30);
        }
        tone
    }
}

impl Board {
    pub(in crate::desktop) fn take_tool_color(&mut self) -> Option<u32> {
        // Scrubbing a color should not write the profile on every frame.
        if self.colors.drag.is_some() {
            return None;
        }
        self.colors.pending_rgb.take()
    }

    pub(super) fn current_tone(&self) -> Tone {
        if let Some(tone) = self.group_tone() {
            return tone;
        }
        if self.tool == Tool::Watermark {
            Tone {
                rgb: self.watermark.style.rgb,
                percent: self.watermark.style.opacity,
            }
        } else {
            self.colors.tool(self.tool)
        }
    }

    fn picker_tone(&self) -> Tone {
        if self.colors.stroke {
            Tone {
                rgb: self.type_style.stroke_rgb,
                percent: self.type_style.stroke_opacity,
            }
        } else {
            self.current_tone()
        }
    }

    pub(super) fn toggle_stroke_picker(&mut self) {
        self.toggle_picker(true);
    }

    pub(super) fn toggle_picker(&mut self, stroke: bool) {
        let open = !self.palette || self.colors.stroke != stroke;
        self.close_picker();
        self.palette = open;
        self.colors.stroke = open && stroke;
        let rgb = self.picker_tone().rgb;
        self.colors.hsv.read(rgb);
    }

    pub(super) fn close_picker(&mut self) {
        self.commit_color();
        self.palette = false;
        self.colors.stroke = false;
        self.colors.picking = false;
        self.colors.drag = None;
        self.colors.field = None;
    }

    fn commit_color(&mut self) {
        if let Some(style) = self.colors.watermark_before.take() {
            self.record_watermark(style);
        }
        if self.colors.before.len() == 1 {
            let (i, mark) = self.colors.before.pop().unwrap();
            self.change(i, mark);
        } else if !self.colors.before.is_empty() {
            let before = std::mem::take(&mut self.colors.before);
            if self.edits.len() >= MAX_EDITS {
                for (i, m) in before {
                    self.edits[i] = Edit::Mark(m);
                }
            } else if before
                .iter()
                .any(|(i, m)| matches!(&self.edits[*i], Edit::Mark(now) if now != m))
            {
                self.record(Edit::Transform(before));
            }
        }
    }

    fn apply_tone(&mut self, tone: Tone) {
        let previous = self.picker_tone();
        if previous == tone {
            return;
        }
        // Selecting an existing mark, editing its alpha or changing the
        // outline of text must never replace the initial fill color.
        if !self.colors.stroke && previous.rgb != tone.rgb {
            self.colors.link_rgb(tone.rgb);
        }
        if self.tool == Tool::Watermark {
            self.colors
                .watermark_before
                .get_or_insert_with(|| self.watermark.style.clone());
            self.watermark.style.rgb = tone.rgb;
            self.watermark.style.opacity = tone.percent;
            return;
        }
        let stroke = self.colors.stroke;
        if stroke {
            self.type_style.stroke_rgb = tone.rgb;
            self.type_style.stroke_opacity = tone.percent;
        } else {
            self.colors.store(self.tool, tone);
        }
        let apply = |mark: &mut Mark| {
            if stroke {
                mark.type_style.stroke_rgb = tone.rgb;
                mark.type_style.stroke_opacity = tone.percent;
            } else {
                mark.color = tone.rgb;
                mark.opacity = Some(tone.alpha());
            }
        };
        if let Some(mark) = &mut self.text {
            apply(mark);
            return;
        }
        let first = self.colors.before.is_empty();
        for &i in &self.focused {
            if let Some(Edit::Mark(mark)) = self.edits.get_mut(i)
                && !mark.tool.filter()
                && (!stroke || mark.tool == Tool::Text)
            {
                if first {
                    self.colors.before.push((i, mark.clone()));
                }
                apply(mark);
            }
        }
    }

    // Direct edits in ImageEdit's inspector use the same live selection
    // and undo path as the popover, including per-mark opacity.
    pub(super) fn set_embedded_tone(&mut self, mut tone: Tone) {
        tone.percent = tone.percent.clamp(MIN, MAX);
        if self.colors.stroke || self.palette {
            self.close_picker();
        }
        self.colors.hsv.read(tone.rgb);
        self.apply_tone(tone);
        self.commit_color();
    }

    fn set_rgb(&mut self, rgb: u32) {
        self.colors.hsv.read(rgb);
        self.apply_tone(Tone {
            rgb,
            ..self.picker_tone()
        });
    }

    pub(super) fn choose_preset(&mut self, index: usize) {
        if let Some(&rgb) = PRESETS.get(index) {
            self.set_rgb(rgb);
        }
        self.close_picker();
    }

    fn scrub(&mut self, part: Part, pos: Point) {
        let current = self.picker_tone();
        let tone = self.colors.scrub(part, pos, current, MIN);
        self.apply_tone(tone);
    }
    fn wheel_tone(&mut self, part: Part, dir: f32) {
        if matches!(part, Part::Alpha | Part::Percent | Part::Hue) {
            let current = self.picker_tone();
            let tone = self.colors.wheel_tone(part, dir, current, MIN);
            self.apply_tone(tone);
            self.commit_color();
        }
    }
}

impl Picker {
    fn scrub(&mut self, part: Part, (x, y): Point, mut tone: Tone, min: u8) -> Tone {
        let fraction = ((x - 56.) / 132.).clamp(0., 1.);
        let hsv = &mut self.hsv;
        match part {
            Part::Hue => hsv.hue = fraction,
            Part::Board => {
                hsv.saturation = ((x - 14.) / 174.).clamp(0., 1.);
                hsv.value = 1. - ((y - 14.) / 140.).clamp(0., 1.);
            }
            Part::Alpha => tone.percent = min + (fraction * f32::from(MAX - min)).round() as u8,
            _ => return tone,
        }
        if part != Part::Alpha {
            tone.rgb = hsv.rgb();
        }
        tone
    }

    fn wheel_tone(&mut self, part: Part, dir: f32, mut tone: Tone, min: u8) -> Tone {
        match part {
            Part::Alpha | Part::Percent => {
                tone.percent =
                    (tone.percent as i16 + dir.signum() as i16).clamp(min as i16, MAX as i16) as u8;
            }
            Part::Hue => {
                let hsv = &mut self.hsv;
                hsv.hue = (hsv.hue + dir.signum() * 0.01).rem_euclid(1.);
                tone.rgb = hsv.rgb();
            }
            _ => return tone,
        }
        tone
    }
}

impl Board {
    // All reads use source pixels. This excludes the selection veil and any
    // other live windows over the frozen image, including our own loupe.
    fn pick_pixel(&self, view: View, pt: Point, panel: Rect) -> u32 {
        let s = panel.w / 200.;
        let pos = ((pt.0 - panel.x) / s, (pt.1 - panel.y) / s);
        match Part::hit(pos) {
            Some(Part::Preset(i)) => return PRESETS[i],
            Some(Part::Board) => {
                return Hsv {
                    hue: self.colors.hsv.hue,
                    saturation: (pos.0 - 14.) / 174.,
                    value: 1. - (pos.1 - 14.) / 140.,
                }
                .rgb();
            }
            Some(Part::Hue) => return paint::hue_rgb(((pos.0 - 56.) / 132.).clamp(0., 1.)),
            Some(Part::Hex) if pos.0 <= 37. => return self.picker_tone().rgb,
            _ => {}
        }
        let (x, y) = view.pixel(pt);
        let (w, h) = self.source.size();
        let x = (x as u32).min(w - 1);
        let y = (y as u32).min(h - 1);
        let i = (y as usize * w as usize + x as usize) * 4;
        let rgb = &self.source.rgba()[i..i + 3];
        u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]])
    }

    pub(super) fn picker_input(
        &mut self,
        ui: &mut Ui<'_>,
        view: View,
        bar: &Toolbar,
        pointer: Option<Point>,
    ) -> bool {
        if !self.palette || self.drag.is_some() {
            return false;
        }
        let Some(panel) = bar.color_panel() else {
            self.close_picker();
            return false;
        };
        let input = ui.input();
        let key = |key| input.keys.contains(&key);
        if key(Key::Escape) || input.secondary || input.cancel {
            if self.colors.picking {
                self.colors.picking = false;
            } else {
                self.close_picker();
            }
            return true;
        }
        let inside_panel = pointer.is_some_and(|p| inside(panel, p));
        let s = panel.w / 200.;
        let pos = pointer.map(|(x, y)| ((x - panel.x) / s, (y - panel.y) / s));
        let part = pos.and_then(Part::hit);
        if self.colors.picking {
            if input.pressed
                && let Some(at) = pointer
            {
                if part != Some(Part::Dropper) {
                    self.set_rgb(self.pick_pixel(view, at, panel));
                    self.commit_color();
                }
                self.colors.picking = false;
            }
            ui.set_cursor(CursorIcon::Crosshair);
            return true;
        }
        if let Some(drag) = self.colors.drag {
            if let Some(pos) = pos {
                self.scrub(drag, pos);
            }
            if input.released || !input.down {
                self.colors.drag = None;
                self.commit_color();
            }
            ui.set_cursor(CursorIcon::Pointer);
            return true;
        }
        if input.pressed {
            self.colors.field = None;
            self.commit_color();
            if !inside_panel {
                if pointer.is_some_and(|pt| bar.contains(pt)) {
                    // Trigger buttons toggle on release. Other controls dismiss the panel.
                    if !matches!(
                        pointer.and_then(|pt| bar.hit(pt)),
                        Some(Tool::Color | Tool::Type(typography::Control::StrokeColor))
                    ) {
                        self.close_picker();
                    }
                    return false;
                }
                self.close_picker();
                return true;
            }
            if let (Some(part), Some(pos)) = (part, pos) {
                match part {
                    Part::Hex | Part::Percent => {
                        self.colors.field = Some(Field::new(part, self.picker_tone()))
                    }
                    Part::Dropper => self.colors.picking = true,
                    Part::Preset(i) => self.choose_preset(i),
                    _ => {
                        self.scrub(part, pos);
                        if input.released {
                            self.commit_color();
                        } else {
                            self.colors.drag = Some(part);
                        }
                    }
                }
            }
        } else if input.scroll != 0.
            && let Some(part) = part
        {
            self.colors.field = None;
            self.wheel_tone(part, input.scroll);
        } else if let Some(field) = &mut self.colors.field {
            let part = field.part;
            if (key(Key::Copy) || key(Key::Cut)) && !field.range().is_empty() {
                let value = &field.value[field.range()];
                if let Err(e) = super::super::history::copy_text(ui, value) {
                    self.copy_error = Some(format!("{} · {}", tr("操作失败"), tr(&e.to_string())));
                    return true;
                }
            }
            if let Some(value) = field.edit(input) {
                if part == Part::Hex {
                    self.set_rgb(value);
                } else {
                    self.apply_tone(Tone {
                        percent: value as u8,
                        ..self.picker_tone()
                    });
                }
            }
            if key(Key::Enter) || key(Key::Tab) {
                self.commit_color();
                self.colors.field = key(Key::Tab).then(|| {
                    Field::new(
                        if part == Part::Hex {
                            Part::Percent
                        } else {
                            Part::Hex
                        },
                        self.picker_tone(),
                    )
                });
            }
        }
        ui.set_cursor(match part {
            Some(Part::Hex | Part::Percent) => CursorIcon::Text,
            Some(_) => CursorIcon::Pointer,
            None => CursorIcon::Default,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Board {
        Board::new(
            Shot {
                x: -100,
                y: -200,
                rgba: RgbaImage::new(1280, 800),
            },
            Action::Fullscreen,
            false,
        )
        .unwrap()
    }

    #[test]
    fn linking_updates_only_rgb_and_waits_for_the_end_of_a_drag() {
        let mut cfg = crate::desktop::ToolsConfig::default();
        cfg.toolbar.initial.color = 0x184478;
        cfg.toolbar.initial.color_opacity = 46;
        cfg.toolbar.initial.color_link = true;
        cfg.toolbar.initial.set(12, 27);
        let mut b = board();
        b.configure_toolbar(&cfg);
        b.configure_initial();
        b.command(Tool::Pen);
        assert_eq!(
            b.current_tone(),
            Tone {
                rgb: 0x184478,
                percent: 46
            }
        );
        b.colors.drag = Some(Part::Hue);
        b.apply_tone(Tone {
            rgb: 0x445566,
            percent: 75,
        });
        assert_eq!(b.take_tool_color(), None);
        b.configure_toolbar(&cfg);
        b.apply_tone(Tone {
            rgb: 0x567890,
            percent: 75,
        });
        b.close_picker();
        cfg.toolbar.initial.color = b.take_tool_color().unwrap();
        assert_eq!(cfg.toolbar.initial.color, 0x567890);
        b.configure_toolbar(&cfg);
        b.command(Tool::Text);
        assert_eq!(
            b.current_tone(),
            Tone {
                rgb: 0x567890,
                percent: 46
            }
        );
        b.toggle_stroke_picker();
        b.choose_preset(2);
        assert_eq!(b.take_tool_color(), None);
        b.command(Tool::Marker);
        assert_eq!(
            b.current_tone(),
            Tone {
                rgb: 0x567890,
                percent: 27
            }
        );
        b.command(Tool::Watermark);
        assert_eq!(
            b.current_tone(),
            Tone {
                rgb: 0x567890,
                percent: 10
            }
        );
        let mut next = board();
        next.configure_toolbar(&cfg);
        next.configure_initial();
        next.command(Tool::Pen);
        assert_eq!(
            next.current_tone(),
            Tone {
                rgb: 0x567890,
                percent: 46
            }
        );
    }

    #[test]
    fn unlinked_tools_keep_local_colors_and_export_initial_alpha() {
        let mut b = board();
        b.appearance.initial.color = 0x184478;
        b.appearance.initial.color_opacity = 40;
        b.configure_initial();
        b.command(Tool::Pen);
        let view = View::new((1280., 800.), b.full(), false, 0.);
        let bar = Toolbar::new(&b, (1280., 800.));
        b.begin(view, &bar, (200., 300.));
        b.motion(view, (300., 300.));
        b.finish(None);
        assert_eq!(b.marks().next().unwrap().color, 0x184478);
        assert_eq!(
            b.render(Region {
                x: 248,
                y: 299,
                w: 3,
                h: 3
            })[(1, 1)]
                .0[3],
            102
        );
        b.choose_preset(4);
        assert_eq!(b.take_tool_color(), None);
        b.command(Tool::Arrow);
        assert_eq!(
            b.current_tone(),
            Tone {
                rgb: 0x184478,
                percent: 40
            }
        );
        b.command(Tool::Pen);
        assert_eq!(
            b.current_tone(),
            Tone {
                rgb: PRESETS[4],
                percent: 40
            }
        );
    }

    #[test]
    fn hue_roundtrip_and_grayscale_preserves_last_hue() {
        let mut hsv = Hsv::default();
        for rgb in PRESETS.into_iter().chain([
            0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0x00ffff, 0xff00ff, 0x6ab5cc,
        ]) {
            hsv.read(rgb);
            assert_eq!(hsv.rgb(), rgb);
        }
        let hue = hsv.hue;
        for rgb in [0, 0x898989, 0xffffff] {
            hsv.read(rgb);
            assert_eq!(hsv.hue, hue);
            assert_eq!(hsv.rgb(), rgb);
        }
    }

    #[test]
    fn picker_text_waits_for_six_hex_digits_and_clamps_percent() {
        let mut input = cpui::Input::default();
        let mut hex = Field::new(Part::Hex, Tone::default());
        input.text = " #1a ".into();
        assert_eq!(hex.edit(&input), None);
        input.text = "bc3f".into();
        assert_eq!(hex.edit(&input), Some(0x1abc3f));
        input.text = "g".into();
        assert_eq!(hex.edit(&input), None);
        let mut percent = Field::new(Part::Percent, Tone::default());
        input.text = "0".into();
        assert_eq!(percent.edit(&input), Some(10));
        input.push_key(Key::SelectAll);
        input.text = "555".into();
        assert_eq!(percent.edit(&input), Some(100));
    }

    #[test]
    fn dropdown_matches_presets_and_keeps_stroke_separate() {
        let mut b = board();
        b.command(Tool::Color);
        let bar = Toolbar::new(&b, (1280., 800.));
        let panel = bar.color_panel().unwrap();
        assert_eq!((panel.w, panel.h), (200., 292.));
        for (i, &rgb) in PRESETS.iter().enumerate() {
            let at = (panel.x + 26. + i as f32 * 30., panel.y + 269.);
            assert_eq!(bar.hit(at), Some(Tool::Ink(i)));
            assert_eq!(
                b.pick_pixel(View::new((1280., 800.), b.full(), false, 0.), at, panel),
                rgb
            );
        }
        b.scrub(Part::Alpha, (122., 195.));
        b.wheel_tone(Part::Alpha, -1.);
        b.choose_preset(4);
        assert!(!b.palette);
        assert_eq!(
            b.current_tone(),
            Tone {
                rgb: 0x0f0f0f,
                percent: 54
            }
        );
        b.command(Tool::Marker);
        assert_eq!(b.current_tone().percent, 30);
        b.command(Tool::Pen);
        assert_eq!(b.current_tone().percent, 54);
        b.command(Tool::Text);
        let fill = b.current_tone();
        b.toggle_stroke_picker();
        b.scrub(Part::Alpha, (-10., 197.));
        b.choose_preset(2);
        assert_eq!(b.type_style.stroke_rgb, PRESETS[2]);
        assert_eq!(b.type_style.stroke_opacity, 10);
        assert_eq!(b.current_tone(), fill);
    }

    #[test]
    fn custom_color_and_alpha_export_and_undo_as_one_drag() {
        let mut b = board();
        let tone = Tone {
            rgb: 0x2299dd,
            percent: 50,
        };
        b.apply_tone(tone);
        let view = View::new((1280., 800.), b.full(), false, 0.);
        let bar = Toolbar::new(&b, (1280., 800.));
        b.begin(view, &bar, (200., 300.));
        b.motion(view, (300., 300.));
        b.finish(None);
        let crop = Region {
            x: 248,
            y: 299,
            w: 3,
            h: 3,
        };
        let image = b.render(crop);
        let [r, g, blue, a] = image[(1, 1)].0;
        assert_eq!(a, tone.alpha());
        assert!(r.abs_diff(0x22) <= 1 && g.abs_diff(0x99) <= 1 && blue.abs_diff(0xdd) <= 1);
        let n = b.edits.len();
        b.focused = vec![n - 1];
        b.toggle_picker(false);
        for i in 0..50 {
            b.scrub(Part::Board, (50. + i as f32, 80.));
        }
        b.commit_color();
        assert_eq!(b.edits.len(), n + 1);
        assert_ne!(b.render(crop), image);
        b.undo(false);
        assert_eq!(b.render(crop), image);
    }
}
