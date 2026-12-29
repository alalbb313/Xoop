//! Capture toolbar. Painting and hit-testing use the same logical rectangles.
use super::*;
mod collage;
mod group;
mod translation;
pub(in crate::desktop) use translation::{LanguageWidths, TranslateAnchor};
#[cfg(windows)]
mod host;
#[cfg(windows)]
pub(super) use host::Host;
#[path = "media/toolbar.rs"]
mod recording;
#[path = "typography/panel.rs"]
mod type_panel;
use super::typography::Control as TC;
pub(super) use collage::Rail;
use std::sync::LazyLock;
use ttf_parser::{Face, OutlineBuilder};

#[cfg(test)]
const SLOT: f32 = 42.;
const SPLIT: f32 = 17.;
const TRACK: f32 = 100.;
pub(super) const POPUP_TIP: f32 = 6.;
pub(in crate::desktop) const POPUP_GAP: f32 = POPUP_TIP + 2.;
const ACTIVE: Color = Color::hex(0x34c759);
const CANCEL: Color = Color::hex(0xff383c);

// ToolCap shares its annotation slots with the pin editor. The first
// two glyphs have independent meanings on the main row and on submenus.
const PIN_TOOLS: [Tool; 13] = {
    use Tool::*;
    [
        HighlightBorder,
        Opacity,
        Box,
        Arrow,
        Pen,
        Text,
        Number,
        Mosaic,
        Eraser,
        Undo,
        Save,
        Cancel,
        Copy,
    ]
};

pub(crate) fn pin_tool_label(id: u8) -> &'static str {
    match PIN_TOOLS.get(id as usize) {
        Some(Tool::Copy) => tr("完成"),
        Some(tool) => tool.label(),
        None => tr("分隔符"),
    }
}

pub(crate) fn draw_pin_tool(
    p: &mut Painter<'_>,
    capture: crate::desktop::ToolbarStyle,
    id: u8,
    at: Point,
    size: f32,
    dark: bool,
) {
    if let Some(&tool) = PIN_TOOLS.get(id as usize) {
        if let Some(index) = CAPTURE_TOOLS.iter().position(|&t| t == tool) {
            draw_tool(p, capture, index as u8, false, at, size, dark);
        } else {
            icon(p, tool, at, size, Palette::new(dark).icon);
        }
    } else {
        p.rect(
            Rect::new(at.0 - 0.5, at.1 - 9., 1., 18.),
            Palette::new(dark).icon.alpha(0.35),
        );
    }
}

struct Palette {
    bg: Color,
    hover: Color,
    icon: Color,
}

impl Palette {
    fn new(dark: bool) -> Self {
        let (bg, hover, icon) = if dark {
            (0x1e1e1f, 0x333333, 0xe0e0e5)
        } else {
            (0xffffff, 0xe5e5e5, 0x515151)
        };
        Self {
            bg: Color::hex(bg),
            hover: Color::hex(hover),
            icon: Color::hex(icon),
        }
    }

    fn panel(&self, p: &mut Painter<'_>, r: Rect, scale: f32) {
        let mut path = Path::new();
        path.rounded_rect(r.inset(scale * 0.5, scale * 0.5), 10. * scale);
        p.rounded(r, 10. * scale, self.bg);
        p.stroke_path(&path, cpui::StrokeStyle::new(scale), self.icon.alpha(0.15));
    }
}

// Codepoints from Native/Src/Tool/IconCodes.h. The bundled font
// remains private to this painter, so no font installation or fallback occurs.
static FONT: LazyLock<Face<'static>> = LazyLock::new(|| {
    Face::parse(
        include_bytes!("../../../assets/windows/capture/CaptureIcons.ttf"),
        0,
    )
    .expect("bundled capture icons")
});

pub(super) fn glyph(tool: Tool) -> Option<char> {
    use Tool::*;
    Some(match tool {
        Through => '\u{e634}',
        Laser => '\u{e619}',
        Snapshot => '\u{e698}',
        ClearCanvas => '\u{e6a2}',
        Whiteboard => '\u{e671}',
        Grip => '\u{e640}',
        Cursor => '\u{e634}',
        Crop => '\u{e66e}',
        Full => '\u{e615}',
        Box | HighlightRect => '\u{e632}',
        Ellipse | HighlightEllipse => '\u{e605}',
        HighlightBorder => '\u{e615}',
        Watermark => '\u{e60e}',
        Angle => '\u{e683}',
        Opacity => '\u{e66b}',
        Polygon => '\u{e680}',
        Star => '\u{e681}',
        Arrow => '\u{e637}',
        Shape(c) => return c.glyph(),
        DoubleArrow => '\u{e61f}',
        Line => '\u{e60d}',
        Fill => '\u{e629}',
        Rounded => '\u{e609}',
        Dashed => '\u{e60c}',
        Hollow => '\u{e672}',
        NoTail => '\u{e699}',
        Pen => '\u{e61a}',
        Marker => '\u{e685}',
        Text | WatermarkSize => '\u{e622}',
        Number => '\u{e618}',
        Mosaic => '\u{e628}',
        Blur => '\u{e633}',
        Invert => '\u{e6a1}',
        Patina => '\u{e63c}',
        PatinaGreen => '\u{e613}',
        PatinaStamp => '\u{e62b}',
        PatinaPlan(2) => '\u{e60b}',
        PatinaPlan(1) => '\u{e60f}',
        PatinaPlan(_) => '\u{e620}',
        Type(c) => return c.glyph(),
        PatinaSize => return None,
        Highlight => '\u{e603}',
        Eraser => '\u{e606}',
        Undo => '\u{e63f}',
        Record => '\u{e630}',
        Pin => '\u{e612}',
        Ocr => '\u{e61d}',
        Qr => '\u{e604}',
        Translate => '\u{e631}',
        Long => '\u{e608}',
        Scroll => '\u{e678}',
        ScrollOffset => return None,
        ScrollEdit => '\u{e61a}',
        Video(_) => return None,
        Save => '\u{e635}',
        Cancel => '\u{e624}',
        Copy => '\u{e616}',
        Move | Width | Color | Ink(_) | WatermarkText | WatermarkSlider => return None,
    })
}

struct Outline {
    path: Path,
    x: f32,
    baseline: f32,
    scale: f32,
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path
            .move_to(self.x + x * self.scale, self.baseline - y * self.scale);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path
            .line_to(self.x + x * self.scale, self.baseline - y * self.scale);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        let s = self.scale;
        self.path.quad_to(
            self.x + a * s,
            self.baseline - b * s,
            self.x + x * s,
            self.baseline - y * s,
        );
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        let s = self.scale;
        self.path.cubic_to(
            self.x + a * s,
            self.baseline - b * s,
            self.x + c * s,
            self.baseline - d * s,
            self.x + x * s,
            self.baseline - y * s,
        );
    }
    fn close(&mut self) {
        self.path.close();
    }
}

pub(super) fn icon(p: &mut Painter<'_>, tool: Tool, at: Point, size: f32, color: Color) {
    if tool == Tool::ScrollOffset {
        // Vertical travel through the selected band. Keep the thin lines
        // in vector coordinates even on fractional display scales.
        let k = size / 24.;
        let pt = |x: f32, y: f32| (at.0 + x * k, at.1 + y * k);
        let mut line = |a, b| p.line(a, b, 1.65 * k, color);
        line(pt(0., -10.), pt(0., 10.));
        for sign in [-1., 1.] {
            line(pt(-4., 6. * sign), pt(0., 10. * sign));
            line(pt(4., 6. * sign), pt(0., 10. * sign));
            line(pt(10. * sign, -3.), pt(10. * sign, 3.));
            for y in [-3., 3.] {
                line(pt(10. * sign, y), pt(4. * sign, y));
            }
        }
    } else if let Some(code) = glyph(tool) {
        symbol(p, code, at, size, color);
        if tool == Tool::Blur {
            symbol(p, '\u{e627}', at, size, color.alpha(0.25));
        }
    }
}

pub(crate) fn symbol(p: &mut Painter<'_>, code: char, (x, y): Point, size: f32, color: Color) {
    let Some(id) = FONT.glyph_index(code) else {
        return;
    };
    let scale = size / f32::from(FONT.units_per_em());
    let mut outline = Outline {
        path: Path::new(),
        x: x - f32::from(FONT.glyph_hor_advance(id).unwrap_or(FONT.units_per_em())) * scale * 0.5,
        baseline: y + (f32::from(FONT.ascender()) + f32::from(FONT.descender())) * scale * 0.5,
        scale,
    };
    // The bundled icons are static TrueType glyphs. Use the same outlines
    // directly so this painter doesn't pull in a separate CFF interpreter.
    if FONT
        .tables()
        .glyf
        .and_then(|table| table.outline(id, &mut outline))
        .is_some()
    {
        p.fill_path(&outline.path, cpui::FillRule::NonZero, color);
    }
}

fn center(r: Rect) -> Point {
    (r.x + r.w * 0.5, r.y + r.h * 0.5)
}

fn place((w, h): Point, (x, y): Point, width: f32, height: f32) -> Rect {
    Rect::new(
        x.clamp(0., (w - width).max(0.)),
        y.clamp(0., (h - height).max(0.)),
        width,
        height,
    )
}

pub(in crate::desktop) fn qr_bubble(
    p: &mut Painter<'_>,
    body: Rect,
    anchor: f32,
    below: bool,
    scale: f32,
    dark: bool,
) -> Color {
    let mut theme = Palette::new(dark);
    theme.bg = theme.bg.alpha(240. / 255.);
    Bubble {
        body,
        anchor,
        below,
    }
    .draw(p, &theme, scale, 10.);
    theme.icon
}

pub(super) fn editor_color_panel(
    p: &mut Painter<'_>,
    body: Rect,
    scale: f32,
    dark: bool,
) -> (Color, Color) {
    // ImageEditColorPopup's embedded chrome has no border or arrow and
    // follows the editor's appearance independently of the capture toolbar.
    let (background, ink, input) = if dark {
        (0x262626, 0xfafafa, 0x232323)
    } else {
        (0xf3f3f3, 0x18181b, 0xfafafa)
    };
    p.rounded(body, 15. * scale, Color::hex(background));
    (Color::hex(ink), Color::hex(input))
}

#[derive(Clone, PartialEq)]
struct Bubble {
    body: Rect,
    anchor: f32,
    below: bool,
}

impl Bubble {
    fn draw(&self, p: &mut Painter<'_>, theme: &Palette, scale: f32, radius: f32) {
        // A single closed path avoids a visible border across the caret.
        let r = self.body.inset(scale * 0.5, scale * 0.5);
        let rad = (radius * scale).min(r.w * 0.25).min(r.h * 0.5);
        let half = (POPUP_TIP * scale).min(r.w * 0.25);
        let anchor = self.anchor.clamp(
            r.x + rad + half,
            (r.right() - rad - half).max(r.x + rad + half),
        );
        let (l, t, right, b) = (r.x, r.y, r.right(), r.bottom());
        let mut path = Path::new();
        path.move_to(l + rad, t);
        if self.below {
            path.line_to(anchor - half, t)
                .line_to(anchor, t - half)
                .line_to(anchor + half, t);
        }
        path.line_to(right - rad, t)
            .quad_to(right, t, right, t + rad)
            .line_to(right, b - rad)
            .quad_to(right, b, right - rad, b);
        if !self.below {
            path.line_to(anchor + half, b)
                .line_to(anchor, b + half)
                .line_to(anchor - half, b);
        }
        path.line_to(l + rad, b)
            .quad_to(l, b, l, b - rad)
            .line_to(l, t + rad)
            .quad_to(l, t, l + rad, t)
            .close();
        p.fill_path(&path, cpui::FillRule::NonZero, theme.bg);
        p.stroke_path(&path, cpui::StrokeStyle::new(scale), theme.icon.alpha(0.15));
    }
}

#[derive(Default, Clone)]
pub(super) struct Toolbar {
    pub(super) panel: Rect,
    pub(super) buttons: Vec<(Tool, Rect)>,
    separators: Vec<Rect>,
    bubbles: Vec<Bubble>,
    work: Rect,
    editor: bool,
    rail: Option<Rail>,
    shape_rail: Option<collage::ShapeInspector>,
    common: Option<group::Common>,
    picker: Option<Tool>,
    show_hint: bool,
    avoid: Option<Rect>,
    scale: f32,
    pad: f32,
    prop: f32,
    main_count: usize,
    // Folding the bar must not deactivate keyboard tools or leave invisible hit targets.
    folded_keys: Vec<Tool>,
    slot: f32,
    track: f32,
}

impl Toolbar {
    // The pinned image and palette live in separate native windows. The
    // image can receive tool shortcuts, but must never hit the palette.
    pub(super) fn pin_canvas(board: &Board) -> Self {
        let mut bar = Self::default();
        board
            .appearance
            .pin_slots(|i, _| bar.folded_keys.push(PIN_TOOLS[i]));
        bar
    }

    pub(super) fn new(board: &Board, size @ (w, h): Point) -> Self {
        use Tool::*;
        // A whiteboard always has a full-canvas anchor, even without a crop.
        // Capture and region recording still wait for a selection.
        if !board.demo && board.selected.is_none() {
            return Self::default();
        }
        let location = board.toolbar.map_or_else(
            || board.toolbar_anchor(size, 0.),
            |(x, y)| Rect::new(x, y, board.appearance.slot() * 16., board.appearance.slot()),
        );
        let screen = board
            .dock
            .screen(size, board.demo && board.toolbar.is_none(), location);
        let scale = screen.scale;
        // ToolLong keeps a fixed 42-DIP main row and computes its edge
        // from the drag glyph. ToolVideo uses the 22-DIP icon instead.
        // Leave the user-configured size in place on the property rows.
        let property_slot = board.appearance.slot() * scale;
        let slot = if board.primary == Long {
            42. * scale
        } else {
            property_slot
        };
        let inset = match board.primary {
            Long => 13. * scale,
            Record => (slot - 22. * scale) * 0.5,
            _ => slot * 0.25,
        };
        let grip = 48. * scale - inset;
        let end = match board.appearance.size {
            0 => 24.,
            2 => 20.,
            _ => 22.,
        } * scale
            - inset;
        let mut bar = Self {
            slot: property_slot,
            scale,
            pad: match board.appearance.size {
                0 => 12.,
                2 => 9.,
                _ => 10.,
            } * scale,
            prop: property_slot * 0.5
                + match board.appearance.size {
                    0 => 18.,
                    2 => 14.,
                    _ => 16.,
                } * scale,
            work: screen.work,
            editor: board.file,
            ..Self::default()
        };
        // A hidden toolbar has no hit targets and shouldn't repel the
        // dimensions label. The file editor still needs its row height.
        if !board.file
            && matches!(
                board.drag,
                Some(Drag::Move(..) | Drag::Crop(..) | Drag::Resize(..))
            )
        {
            return bar;
        }
        let mut custom = [Copy; CAPTURE_TOOLS.len()];
        let mut video_break = [false; VIDEO_TOOLS.len()];
        use media::Control as V;
        let pin = board.pin.is_some();
        let tools: &[Tool] = if pin {
            let mut count = 0;
            board.appearance.pin_slots(|id, split| {
                custom[count] = PIN_TOOLS[id];
                video_break[count] = split;
                count += 1;
            });
            &custom[..count]
        } else if board.scroll_editing() || (board.file && !board.demo) {
            // Edited images share the capture layout for the tools they
            // support. File cropping is an editor-only action.
            let long = board.scroll_editing();
            let mut count = 0;
            if !long {
                custom[count] = Crop;
                count += 1;
            }
            for id in board.appearance.order() {
                let tool = CAPTURE_TOOLS[id as usize];
                if matches!(tool, Cursor | Record | Long)
                    || long && matches!(tool, Pin | Ocr | Translate)
                    || !board.appearance.enabled(id)
                {
                    continue;
                }
                custom[count] = tool;
                count += 1;
            }
            &custom[..count]
        } else if board.primary == Long {
            &[Scroll, ScrollOffset, ScrollEdit, Pin, Save, Cancel, Copy]
        } else if board.primary == Record {
            let mut count = 0;
            board.appearance.video_slots(|id, split| {
                custom[count] = VIDEO_TOOLS[id];
                video_break[count] = split;
                count += 1;
            });
            &custom[..count]
        } else {
            let mut count = 0;
            for id in board.appearance.order() {
                if let Some(&tool) = toolset(board.demo).get(id as usize)
                    && (tool == Cancel || board.appearance.enabled(id))
                {
                    custom[count] = tool;
                    count += 1;
                }
            }
            &custom[..count]
        };
        if board.dock.hidden {
            bar.folded_keys.extend_from_slice(tools);
            return bar;
        }
        // Keep both separators with Undo when wrapping. No separator can be
        // stranded on its own row or steal a button's hit area.
        bar.buttons.reserve(tools.len() + 4);
        bar.separators.reserve(2);
        bar.buttons.push((Grip, Rect::new(0., 0., grip, slot)));
        let (mut x, mut y, mut width) = (grip, 0., 0_f32);
        for (i, &tool) in tools.iter().enumerate() {
            let sep = if !pin && board.primary != Record && tool == Undo {
                SPLIT * scale
            } else {
                0.
            };
            let gap = if (board.demo && tool == Box)
                || tool == ScrollEdit
                || ((pin || board.primary == Record) && video_break[i])
            {
                SPLIT * scale
            } else {
                0.
            };
            let span = if tool == Video(V::Clock) {
                56. * scale
            } else {
                slot
            };
            if x + span + gap + 2. * sep + end > screen.work.w.min(w) && x > end {
                y += slot;
                x = end;
            } else if gap > 0. {
                bar.separators.push(Rect::new(
                    x + 8. * scale,
                    y + (slot - 18. * scale) * 0.5,
                    scale,
                    18. * scale,
                ));
                x += gap;
            }
            if sep > 0. {
                for offset in [x, x + sep + slot] {
                    bar.separators.push(Rect::new(
                        offset + 8. * scale,
                        y + (slot - 18. * scale) * 0.5,
                        scale,
                        18. * scale,
                    ));
                }
            }
            bar.buttons.push((tool, Rect::new(x + sep, y, span, slot)));
            x += span + 2. * sep;
            width = width.max(x + end);
        }
        bar.main_count = bar.buttons.len();
        let height = y + slot;
        let selection = board.toolbar_anchor(size, height);
        bar.avoid = (!board.demo && !board.file).then_some(selection);
        if pin {
            bar.panel = Rect::new(0., 0., width, height);
        } else if let Some(pos) = board.toolbar {
            if board.dock.collapsed {
                bar.panel = board.dock.strip(size, pos, width, height);
                bar.folded_keys.extend_from_slice(tools);
                bar.buttons.clear();
                bar.main_count = 0;
                bar.separators.clear();
                return bar;
            }
            bar.panel = place(size, pos, width, height);
        } else if board.file {
            let left = board.appearance.left(selection.x, selection.w, width);
            bar.panel = place(size, (left, h - height - 8.), width, height);
        } else {
            let left = if board.primary == Long {
                selection.right() - width
            } else {
                board.appearance.left(selection.x, selection.w, width)
            };
            bar.panel = screen.placement(selection, width, height, left, board.demo);
            #[cfg(target_os = "linux")]
            if board.primary == Record && board.media.hide_toolbar() {
                // Prefer a free display to covering part of a fullscreen recording.
                // Keep a manually dragged toolbar wherever the user left it.
                let free = |r: Rect| {
                    let overlap = r.intersect(selection);
                    overlap.w <= 0. || overlap.h <= 0.
                };
                if !free(bar.panel)
                    && let Some(place) = board
                        .dock
                        .screens
                        .iter()
                        .filter(|s| s.work.w >= width && s.work.h >= height)
                        .map(|s| s.placement(selection, width, height, left, true))
                        .find(|r| free(*r))
                {
                    bar.panel = place;
                }
            }
        }
        for r in bar
            .buttons
            .iter_mut()
            .map(|(_, r)| r)
            .chain(&mut bar.separators)
        {
            r.x += bar.panel.x;
            r.y += bar.panel.y;
        }
        // Keep the main row as the anchor, without a second property popup.
        if board.media.confirm_capture {
            return bar;
        }
        let picker = if board.ocr_menu {
            Some(Ocr)
        } else if !board.screen_only() {
            board.tool_picker
        } else {
            None
        };
        if let Some(tool) = picker
            && let Some(r) = bar.rect(tool)
        {
            let entries: &[Tool] = match tool {
                Mosaic => &[Mosaic, Invert, Patina, Watermark, Highlight],
                Arrow => &[Arrow, Line],
                _ => &[Qr],
            };
            bar.picker = Some(tool);
            let step = bar
                .prop
                .min((bar.work.w - bar.pad * 2.).max(1.) / entries.len() as f32);
            let popup = bar.bubble(
                size,
                center(r).0,
                step * entries.len() as f32 + bar.pad * 2.,
                false,
            );
            for (i, &item) in entries.iter().enumerate() {
                bar.buttons.push((
                    item,
                    Rect::new(
                        popup.x + bar.pad + i as f32 * step,
                        popup.y,
                        step,
                        property_slot,
                    ),
                ));
            }
        } else if board.pin.is_some_and(|p| p.adjusting)
            && let Some(r) = bar.rect(Opacity)
        {
            let panel = bar.bubble(size, center(r).0, 170. * scale, false);
            bar.track = panel.x + 17. * scale;
            bar.add_slider(Width, bar.track, panel.y);
        } else if !board.screen_only() && bar.group_controls(board, size) {
            if board.palette {
                bar.add_color_panel(board, size);
            }
        } else if board.tool.annotation()
            && !board.screen_only()
            && !board.dock.initial_tool
            && !board.backdrop.open
            && !board.media.panel_open()
        {
            bar.properties(board, size);
            if board.palette {
                bar.add_color_panel(board, size);
            }
        }
        bar
    }

    /// Only actual controls belong to the canvas input region. The native
    /// toolbar may reserve additional transparent space for hover effects.
    #[cfg(any(windows, target_os = "linux", test))]
    pub(super) fn control_rects(&self) -> impl Iterator<Item = Rect> + '_ {
        std::iter::once(self.panel)
            .chain(self.bubbles.iter().map(|bubble| bubble.body))
            .filter(|r| r.w > 0. && r.h > 0.)
    }

    /// Keep the selection info and shadow palette clear of all toolbar rows.
    pub(super) fn bounds(&self) -> Rect {
        self.bubbles.iter().fold(self.panel, |r, bubble| {
            let b = bubble.body;
            let x = r.x.min(b.x);
            let y = r.y.min(b.y);
            Rect::new(
                x,
                y,
                (r.x + r.w).max(b.x + b.w) - x,
                (r.y + r.h).max(b.y + b.h) - y,
            )
        })
    }

    // The Windows strip is an independent layered window. Moving its origin
    // or resizing its bitmap for a hover would briefly move the previous
    // pixels before the new ones arrive. Reserve both possible popup sides
    // and the hint margin while the row stays put.
    #[cfg(any(windows, test))]
    fn host_frame(&self, size: Point, dpi: f32, previous: &mut Option<(Rect, Rect)>) -> Rect {
        let s = self.scale;
        let reserved = self
            .panel
            .inset(-160. * s, -self.slot - (POPUP_GAP + 34.) * s);
        let actual = self.bounds().inset(-2. * s, -32. * s);
        // A hover picker temporarily replaces any existing property rows.
        // Keep their room until the pointer leaves the picker again.
        if self.picker.is_none() {
            *previous = Some((self.panel, actual));
        }
        let retained = previous
            .as_ref()
            .filter(|(panel, _)| *panel == self.panel)
            .map_or(reserved, |(_, area)| *area);
        let left = reserved.x.min(actual.x).min(retained.x);
        let top = reserved.y.min(actual.y).min(retained.y);
        let right = reserved.right().max(actual.right()).max(retained.right());
        let bottom = reserved
            .bottom()
            .max(actual.bottom())
            .max(retained.bottom());
        // Snap once in parent pixels before translating buttons and pointer.
        // The child's own DPI may differ on the other side of a monitor seam.
        let x = (left.max(0.) * dpi).floor();
        let y = (top.max(0.) * dpi).floor();
        let w = (right.min(size.0) * dpi).ceil() - x;
        let h = (bottom.min(size.1) * dpi).ceil() - y;
        Rect::new(x / dpi, y / dpi, w.max(1.) / dpi, h.max(1.) / dpi)
    }

    #[cfg(any(windows, test))]
    fn hover_changed(&self, before: Option<Point>, after: Option<Point>) -> bool {
        if before == after {
            return false;
        }
        // A colour picker and collage inspector can track individual pixels.
        // Elsewhere compare rectangles, since a picker can repeat the main icon.
        self.rail.is_some()
            || self.color_panel().is_some_and(|panel| {
                before.is_some_and(|p| inside(panel, p)) || after.is_some_and(|p| inside(panel, p))
            })
            || self.buttons.iter().any(|(_, r)| {
                before.is_some_and(|p| inside(*r, p)) != after.is_some_and(|p| inside(*r, p))
            })
    }

    pub(super) fn whiteboard_anchor(&self) -> Option<Rect> {
        self.rect(Tool::Whiteboard)
    }

    pub(super) fn rect(&self, tool: Tool) -> Option<Rect> {
        self.buttons
            .iter()
            .find(|(t, _)| *t == tool)
            .map(|(_, r)| *r)
    }

    fn bubble(&mut self, size: Point, anchor: f32, width: f32, nested: bool) -> Rect {
        let parent = self.bubbles.last().map_or(self.panel, |b| b.body);
        let gap = POPUP_GAP * self.scale;
        let need = (gap + self.slot) * if nested { 2. } else { 1. };
        let work = self.work.intersect(Rect::new(0., 0., size.0, size.1));
        let mut below = self.bubbles.last().map_or_else(
            || {
                dock::below(
                    work,
                    self.panel,
                    need,
                    !self.editor && self.picker.is_none(),
                )
            },
            |b| b.below,
        );
        let x = anchor - width * 0.5;
        let x = if self.bubbles.is_empty() && self.picker.is_none() {
            x.clamp(parent.x, (parent.right() - width).max(parent.x))
        } else {
            x
        };
        let place = |below: bool| {
            let y = if below {
                parent.bottom() + gap
            } else {
                parent.y - gap - self.slot
            };
            dock::Screen {
                work,
                bounds: work,
                scale: self.scale,
            }
            .fit((x, y), width, self.slot)
        };
        let mut body = place(below);
        // Prefer the side outside the crop when both sides have room.
        if self.bubbles.is_empty()
            && let Some(crop) = self.avoid
            && (if below {
                parent.y - work.y
            } else {
                work.bottom() - parent.bottom()
            }) >= need
        {
            let overlap = |rect: Rect| {
                let b = rect.intersect(crop);
                b.w.max(0.) * b.h.max(0.)
            };
            let other = place(!below);
            if overlap(other) < overlap(body) {
                below = !below;
                body = other;
            }
        }
        self.bubbles.push(Bubble {
            body,
            anchor,
            below,
        });
        body
    }

    fn properties(&mut self, board: &Board, size: Point) {
        use Tool::*;
        let wm = board.tool == Watermark;
        let emoji = board.tool == Number && board.type_style.kind == typography::Kind::Emoji;
        if board.tool == Invert {
            return;
        }
        let max_width = self.work.w.min(size.0);
        let s = self.scale;
        let compact = wm && max_width < 420. * s;
        // The first configured form already owns the main button.
        // Keep the remaining forms in their chosen order, including when
        // the ordinary rectangle, pen or mosaic moves to the property row.
        let mut row = Vec::with_capacity(8);
        if let Some(prop) = board.form_group() {
            if prop == Prop::Arrow {
                row.push(Shape(geometry::Control::Straight));
            }
            for &id in &board.appearance.initial.forms(prop)[1..prop.choices().len()] {
                row.push(sub_form(prop, id));
            }
            row.extend_from_slice(match prop {
                Prop::Rect => &[Fill, Dashed, Rounded][..],
                Prop::Arrow | Prop::Line | Prop::Pen => &[Dashed, Rounded],
                Prop::Number if emoji => &[Type(TC::Choose), Hollow, NoTail],
                Prop::Number => &[Hollow, NoTail],
                Prop::Highlight => &[HighlightBorder],
                _ => &[],
            });
        }
        let forms: &[Tool] = match board.tool {
            Text => &[
                Type(TC::Bold),
                Type(TC::Italic),
                Type(TC::Underline),
                Type(TC::Stroke),
            ],
            Patina => &[PatinaGreen, PatinaStamp],
            Watermark if compact => &[Angle, Opacity, WatermarkSize],
            Watermark => &[Angle, Opacity],
            _ => &row,
        };
        let Some(anchor) = self.rect(if self.rail.is_some() {
            collage::slot(board.tool)
        } else {
            board.tool.slot()
        }) else {
            return;
        };
        // Match ToolSub::initSize and PropSlider. Colour comes before
        // the size slider. Compress icon slots first on a narrow monitor.
        let with_color = !emoji && !matches!(board.tool, Mosaic | Blur | Patina);
        let icons = forms.len() + usize::from(with_color);
        let margin = (self.prop - self.slot * 0.5) * 0.5;
        let slider = margin + self.track_length() + 36. * s;
        let base = self.pad * 2. + if compact { 0. } else { slider };
        let input_width = if board.tool == Text {
            (135. * s).min((max_width - base - icons as f32 * self.prop).max(56. * s))
        } else if board.tool == Number && !emoji {
            let width = typography::serial_width(&board.serial_label());
            ((width + 8.) * s).min((max_width - base - icons as f32 * self.prop).max(42. * s))
        } else if wm {
            let text = &board.watermark.style.text;
            let sample = if text.is_empty() {
                tr("请输入文字...")
            } else {
                text.as_str()
            };
            let measured = typography::watermark_width(sample);
            ((measured + (self.prop / s - self.slot / s + 8.)) * s)
                .min((max_width - base - icons as f32 * self.prop).max(60. * s))
        } else {
            0.
        };
        let form_width =
            ((max_width - base - input_width) / icons.max(1) as f32).clamp(1., self.prop);
        let width = base + input_width + icons as f32 * form_width;
        let panel = self.bubble(
            size,
            center(anchor).0,
            width,
            board.typography.popup.is_some()
                || board.palette
                || board.watermark.popup.is_some()
                || board.patina.popup
                || board.geometry.popup.is_some(),
        );
        let mut x = panel.x + self.pad;
        for &form in forms {
            if form == Hollow && !emoji {
                self.buttons.push((
                    Type(TC::Serial),
                    Rect::new(x, panel.y, input_width, self.slot),
                ));
                x += input_width;
            }
            self.buttons
                .push((form, Rect::new(x, panel.y, form_width, self.slot)));
            x += form_width;
        }
        if board.tool == Text {
            self.buttons.push((
                Type(TC::Font),
                Rect::new(x, panel.y, input_width, self.slot),
            ));
            x += input_width;
        }
        if board.typography.popup.is_some() {
            self.type_popup(board, size, slider, margin);
        }
        if wm {
            self.buttons
                .push((WatermarkText, Rect::new(x, panel.y, input_width, self.slot)));
            x += input_width;
            if let Some(option) = board.watermark.popup {
                let trigger = if option == Watermark {
                    WatermarkSize
                } else {
                    option
                };
                // A pin also has its own opacity button on the main row.
                let anchor = self.buttons[self.main_count..]
                    .iter()
                    .find_map(|&(item, r)| (item == trigger).then_some(r))
                    .unwrap_or(panel);
                let popup = self.bubble(size, center(anchor).0, slider + 2. * self.pad, false);
                self.add_slider(WatermarkSlider, popup.x + self.pad + margin, popup.y);
            }
        }
        let color = Rect::new(x, panel.y, form_width, self.slot);
        if with_color {
            self.buttons.push((Color, color));
            x += form_width;
        }
        if !compact {
            self.track = x + margin;
            self.add_slider(Width, self.track, panel.y);
        }
        if let Some((button, which)) = board.geometry.popup
            && !board.palette
            && let Some(anchor) = self.rect(button).or_else(|| self.rect(button.slot()))
        {
            let popup = self.bubble(size, center(anchor).0, slider + 2. * self.pad, false);
            self.add_slider(Shape(which), popup.x + self.pad + margin, popup.y);
        }
        if board.tool == Patina && board.patina.popup {
            let anchor = self.rect(PatinaStamp).unwrap_or(panel);
            let plan_width = ((max_width - slider - self.pad * 2.) / 3.).clamp(1., self.prop);
            let sub = self.bubble(
                size,
                center(anchor).0,
                slider + 2. * self.pad + plan_width * 3.,
                false,
            );
            let mut sx = sub.x + self.pad;
            for id in [2, 1, 0] {
                self.buttons
                    .push((PatinaPlan(id), Rect::new(sx, sub.y, plan_width, self.slot)));
                sx += plan_width;
            }
            self.add_slider(PatinaSize, sx + margin, sub.y);
        }
    }

    fn add_color_panel(&mut self, board: &Board, size: Point) {
        let trigger = if board.colors.stroke {
            Tool::Type(typography::Control::StrokeColor)
        } else {
            Tool::Color
        };
        let Some(button) = self.rect(trigger) else {
            return;
        };
        if let Some(rail) = self.rail {
            self.add_inspector_picker(rail, button);
            return;
        }
        let anchor = center(button).0;
        let work = self.work.intersect(Rect::new(0., 0., size.0, size.1));
        let gap = POPUP_GAP * self.scale;
        let occupied = self.bounds();
        let lower = work.bottom() - occupied.bottom() - gap;
        let upper = occupied.y - work.y - gap;
        let below = if lower.min(upper) >= 292. * self.scale {
            self.bubbles.last().is_none_or(|b| b.below)
        } else {
            lower >= upper
        };
        // Very small work areas may require a reduced panel. Keep all six
        // swatches on-screen with their visual and input bounds identical.
        let s = self
            .scale
            .min(work.w / 200.)
            .min((lower.max(upper) / 292.).max(0.01));
        let w = 200. * s;
        let h = 292. * s;
        let screen = dock::Screen {
            work,
            bounds: work,
            scale: s,
        };
        let y = if below {
            occupied.bottom() + gap
        } else {
            occupied.y - h - gap
        };
        let body = screen.fit((anchor - w * 0.5, y), w, h);
        self.bubbles.push(Bubble {
            body,
            anchor,
            below,
        });
        for i in 0..palette::PRESETS.len() {
            self.buttons.push((
                Tool::Ink(i),
                Rect::new(
                    body.x + (14. + 30. * i as f32) * s,
                    body.y + 257. * s,
                    24. * s,
                    24. * s,
                ),
            ));
        }
    }

    pub(super) fn color_panel(&self) -> Option<Rect> {
        self.rect(Tool::Ink(0))?;
        self.bubbles.last().map(|b| b.body)
    }

    fn add_slider(&mut self, tool: Tool, x: f32, y: f32) {
        let radius = 7. * self.scale;
        self.buttons.push((
            tool,
            Rect::new(x - radius, y, self.track_length() + 2. * radius, self.slot),
        ));
    }

    pub(super) fn shape_start(&self, t: Tool) -> f32 {
        self.rect(t).map_or(0., |r| {
            if self.shape_rail.is_some() {
                r.x
            } else {
                r.x + 7. * self.scale
            }
        })
    }
    pub(super) fn field_scale(&self) -> f32 {
        self.scale
    }

    pub(super) fn track_length(&self) -> f32 {
        self.shape_rail
            .map_or(TRACK * self.scale, |shape| 150. * shape.scale)
    }

    pub(super) fn width_start(&self) -> f32 {
        self.track
    }

    pub(super) fn patina_start(&self) -> f32 {
        self.rect(Tool::PatinaSize)
            .map_or(0., |r| r.x + 7. * self.scale)
    }

    pub(super) fn watermark_start(&self) -> f32 {
        self.rect(Tool::WatermarkSlider)
            .map_or(0., |r| r.x + 7. * self.scale)
    }

    fn shortcuts(&self) -> impl Iterator<Item = Tool> + Clone + '_ {
        self.buttons[..self.main_count]
            .iter()
            .map(|(t, _)| *t)
            .chain(self.folded_keys.iter().copied())
    }

    pub(super) fn available(&self, tool: Tool) -> bool {
        if self.rail.is_some() {
            return self
                .shortcuts()
                .any(|t| t == collage::slot(tool) && (t.annotation() || t == Tool::Eraser));
        }
        self.shortcuts()
            .any(|t| t == tool.slot() || tool == Tool::Qr && t == Tool::Ocr)
    }

    pub(super) fn cycle(&self, tool: Tool) -> Option<Tool> {
        let mut tools = self
            .shortcuts()
            .filter(|t| t.annotation() || *t == Tool::Eraser);
        let first = tools.clone().next();
        tools.find(|t| {
            *t == if self.rail.is_some() {
                collage::slot(tool)
            } else {
                tool.slot()
            }
        });
        tools.next().or(first)
    }

    pub(super) fn in_properties(&self, pos: Point) -> bool {
        self.picker.is_none()
            && !inside(self.panel, pos)
            && self.bubbles.first().is_some_and(|b| inside(b.body, pos))
    }
    pub(super) fn hit(&self, pos: Point) -> Option<Tool> {
        self.buttons
            .iter()
            .rev()
            .find(|(_, r)| inside(*r, pos))
            .map(|(tool, _)| *tool)
            .filter(|&t| t != Tool::Rounded || self.shape_rail.is_none_or(|shape| !shape.no_round))
    }

    pub(super) fn contains(&self, pos: Point) -> bool {
        inside(self.panel, pos)
            || self.bubbles.iter().any(|b| inside(b.body, pos))
            || self.over_ocr(pos)
            || self.picker_at(pos).is_some()
    }

    pub(super) fn picker_at(&self, pos: Point) -> Option<Tool> {
        if self.rail.is_some() {
            return None;
        }
        [Tool::Mosaic, Tool::Arrow]
            .into_iter()
            .find(|&slot| self.over_slot(slot, pos))
    }

    // The scan button itself starts OCR. Its popup contains a separate
    // QR action, unlike the arrow and mosaic pickers which repeat the tool.
    fn offers_hint(&self, tool: Tool, main: bool) -> bool {
        !main || self.picker != Some(tool) || tool == Tool::Ocr
    }

    fn hint_rect(&self, size: Point, tool: Tool, r: Rect, width: f32) -> Rect {
        let s = self.scale;
        let h = 23. * s;
        let left = center(r).0 - width * 0.5;
        if tool == Tool::Ocr
            && self.picker == Some(tool)
            && let Some(qr) = self.bubbles.first()
        {
            // Reserve the corridor between the button and its QR popup.
            let gap = 3. * s;
            let y = if qr.below {
                r.y - h - gap
            } else {
                r.bottom() + gap
            };
            if y >= 0. && y + h <= size.1 {
                return place(size, (left, y), width, h);
            }
            // At a screen edge there may be room only beside the popup.
            let right = qr.body.right() + gap;
            let left = qr.body.x - gap - width;
            let x = if right + width <= size.0 || left < 0. {
                right
            } else {
                left
            };
            return place(size, (x, center(qr.body).1 - h * 0.5), width, h);
        }
        let above = r.y + 8. * s - h;
        let y = if above >= 0. {
            above
        } else {
            r.bottom() - 2. * s
        };
        place(size, (left, y), width, h)
    }

    pub(super) fn over_ocr(&self, pos: Point) -> bool {
        self.over_slot(Tool::Ocr, pos)
    }

    fn over_slot(&self, slot: Tool, pos: Point) -> bool {
        let Some(anchor) = self.rect(slot) else {
            return false;
        };
        if inside(anchor, pos) {
            return true;
        }
        if self.picker != Some(slot) {
            return false;
        }
        let Some(popup) = self.bubbles.first() else {
            return false;
        };
        let body = popup.body;
        if inside(body, pos) {
            return true;
        }
        // A wrapped bar may have one or more extra rows between the anchor
        // and its bubble. Keep the path open across those rows too.
        if inside(self.panel, pos) && self.hit(pos).is_none() {
            return true;
        }
        let top = anchor.bottom().min(body.bottom());
        let bottom = anchor.y.max(body.y);
        let x = anchor.x.min(body.x);
        inside(
            Rect::new(x, top, anchor.right().max(body.right()) - x, bottom - top),
            pos,
        )
    }

    pub(super) fn paint(
        mut self,
        ui: &mut Ui<'_>,
        board: &Board,
        pointer: Option<Point>,
        reading: bool,
    ) {
        if self.buttons.is_empty() {
            if board.dock.collapsed && self.panel.w > 0. {
                let r = self.panel;
                overlay(ui, r, |p| {
                    let color = Palette::new(board.appearance.dark(p.theme().is_dark())).bg;
                    p.rect(Rect::new(0., 0., r.w, r.h), color)
                });
            }
            return;
        }
        let (w, h) = ui.window_size();
        let sample_view = if let Some(rail) = self.rail {
            rail.view
        } else if board.scroll.is_some() && board.palette {
            board.scroll_layout((w, h), &self).page
        } else {
            View::new((w, h), board.full(), board.file, self.panel.h)
        };
        // Tip waits one second on the same control and resets
        // immediately on a new owner or a press. Keep this per CPUI window.
        let pointer = pointer.filter(|_| !board.media.confirm_capture);
        let hovered = pointer
            .and_then(|pt| self.hit(pt).map(|t| (t, inside(self.panel, pt))))
            .filter(|&(t, main)| {
                board.drag.is_none()
                    && !ui.input().down
                    && !ui.input().pressed
                    && !matches!(
                        t,
                        Tool::Grip
                            | Tool::Ink(_)
                            | Tool::Type(TC::Search | TC::Clear | TC::Family(_) | TC::Face(_))
                    )
                    && !(reading && t == Tool::Translate && board.language_widths.is_some())
                    && self.offers_hint(t, main)
            });
        let delay = ui.local_mut(
            "xoop-toolbar-tip",
            || None::<((Tool, bool), Instant)>,
            |state| {
                let Some(owner) = hovered else {
                    *state = None;
                    return None;
                };
                let now = Instant::now();
                let start = (*state)
                    .filter(|(old, _)| *old == owner)
                    .map_or(now, |(_, start)| start);
                *state = Some((owner, start));
                Some(Duration::from_secs(1).saturating_sub(now.duration_since(start)))
            },
        );
        if let Some(wait) = delay {
            if wait.is_zero() {
                self.show_hint = true;
            } else {
                ui.request_repaint_after(wait);
            }
        }
        #[cfg(windows)]
        let host = (board.bar_host.can_mount(ui)
            && board.mounted != 0
            && !board.file
            && !board.media.confirm
            && !board.media.panel_open()
            && !board.backdrop.open)
            .then_some(&board.bar_host);
        #[cfg(windows)]
        let native = host
            .map(|host| host.frame_rect(&self, (w, h), ui.scale_factor()))
            .or_else(|| {
                if board.video_desktop_open() {
                    board.bar_host.inline_frame(&self, ui)
                } else {
                    None
                }
            });
        #[cfg(not(windows))]
        let native: Option<Rect> = None;
        let frame = native.unwrap_or_else(|| {
            let (pad_x, pad_y) = if self.show_hint {
                (160., 32.)
            } else {
                (2., 2.)
            };
            self.bounds()
                .inset(-pad_x * self.scale, -pad_y * self.scale)
                .intersect(Rect::new(0., 0., w, h))
        });
        // Hit testing uses window coordinates. Keep the panel, attached
        // palettes and their tips together in one local paint layer.
        let local = |r: &mut Rect| {
            r.x -= frame.x;
            r.y -= frame.y;
        };
        local(&mut self.panel);
        for r in self
            .buttons
            .iter_mut()
            .map(|(_, r)| r)
            .chain(&mut self.separators)
        {
            local(r);
        }
        for bubble in &mut self.bubbles {
            local(&mut bubble.body);
            bubble.anchor -= frame.x;
        }
        let local_pointer = pointer.map(|(x, y)| (x - frame.x, y - frame.y));
        let (panel, work, scale) = (self.color_panel(), self.work, self.scale);
        #[cfg(windows)]
        let inline = if let Some(host) = host {
            host.submit(ui, board, frame, self, local_pointer, reading)
        } else {
            Some(self)
        };
        #[cfg(not(windows))]
        let inline = Some(self);
        if let Some(bar) = inline {
            overlay(ui, frame, |p| bar.draw(p, board, local_pointer, reading));
        }
        if let (Some(mut panel), Some(at)) = (panel, pointer) {
            panel.x += frame.x;
            panel.y += frame.y;
            board.picker_loupe(ui, sample_view, at, panel, work, scale);
        }
    }

    fn draw(&self, p: &mut Painter<'_>, board: &Board, pointer: Option<Point>, reading: bool) {
        if self.buttons.is_empty() {
            return;
        }
        let theme = Palette::new(board.appearance.dark(p.theme().is_dark()));
        let s = self.scale;
        theme.panel(p, self.panel, s);
        for &r in &self.separators {
            p.rect(r, theme.icon.alpha(0.15));
        }
        let picker = self.color_panel();
        for (i, bubble) in self.bubbles.iter().enumerate() {
            if self.rail.is_some() && i == 0 {
                if self.shape_rail.is_none() {
                    p.rounded(bubble.body, 10., theme.bg);
                }
            } else if self.rail.is_some() && picker.is_some() && i + 1 == self.bubbles.len() {
                // The editor picker sits inside the canvas, above the strip.
                continue;
            } else if picker.is_some() && i + 1 == self.bubbles.len() {
                // ImageEditColorPicker has a 15-DIP outer shell. Match the
                // scale used by the picker itself on small work areas.
                bubble.draw(p, &theme, bubble.body.w / 200., 15.);
            } else {
                bubble.draw(p, &theme, s, 10.);
            }
        }
        let mut hint = None;
        for (i, &(tool, r)) in self.buttons.iter().enumerate() {
            let (mut x, y) = center(r);
            if tool == Tool::Grip {
                x = r.x + 24. * s;
            }
            if let Some(shape) = self.shape_rail
                && i >= self.main_count
                && i < shape.end
            {
                if shape.draw(p, board, tool, r, pointer) {
                    hint = Some((tool, r));
                }
                continue;
            }
            if self.draw_common(p, &theme, tool, r) {
                continue;
            }
            if tool == Tool::WatermarkText {
                board
                    .watermark
                    .text_box(p, r, theme.icon, theme.hover, ACTIVE, s);
                continue;
            }
            if matches!(
                tool,
                Tool::Width
                    | Tool::WatermarkSlider
                    | Tool::PatinaSize
                    | Tool::Type(TC::StrokeWidth)
            ) || matches!(tool,Tool::Shape(c) if c.slider())
            {
                let pin_slider = tool == Tool::Width && board.pin.is_some_and(|p| p.adjusting);
                let setting = if pin_slider {
                    Tool::Opacity
                } else if matches!(
                    tool,
                    Tool::PatinaSize | Tool::Type(TC::StrokeWidth) | Tool::Shape(_)
                ) {
                    tool
                } else if tool == Tool::WatermarkSlider {
                    board.watermark.popup.unwrap_or(Tool::Angle)
                } else {
                    board.tool
                };
                let track = r.x + 7. * s;
                let (min, max, unit) = if pin_slider {
                    (5., 100., 1.)
                } else {
                    setting.type_slider(board.type_style)
                };
                let value = match setting {
                    Tool::Shape(c) => c.value(board),
                    Tool::Type(TC::StrokeWidth) => board.type_style.stroke_width as f32,
                    Tool::PatinaSize => board.patina.size as f32,
                    Tool::Angle => board.watermark.style.angle as f32,
                    Tool::Opacity if pin_slider => board.pin.unwrap().opacity as f32,
                    Tool::Opacity => board.watermark.style.opacity as f32,
                    _ => (board.width * unit).round().clamp(min, max),
                };
                let length = self.track_length();
                let thumb = track + (value - min) * length / (max - min);
                p.rounded(
                    Rect::new(track, y - 2. * s, length, 4. * s),
                    2. * s,
                    theme.hover,
                );
                if thumb > track {
                    p.rounded(
                        Rect::new(track, y - 2. * s, thumb - track, 4. * s),
                        2. * s,
                        ACTIVE,
                    );
                }
                dot(p, (thumb, y), 7. * s, theme.icon);
                if pointer.is_some_and(|at| inside(r, at)) {
                    hint = Some((tool, r));
                }
                let font = Font::ui(12. * s);
                let label = match setting {
                    Tool::Angle => format!("{}°", value as i32),
                    Tool::Opacity | Tool::Shape(geometry::Control::Radius) => {
                        format!("{}%", value as i32)
                    }
                    _ => (value as i32).to_string(),
                };
                let tx = track + length + 22. * s - p.measure(font, &label) * 0.5;
                p.text(font, (tx, y - 7. * s), label, theme.icon);
                continue;
            }
            let unavailable = self
                .rail
                .is_some_and(|rail| i < self.main_count && rail.disabled(board, tool))
                || board.video_disabled(tool)
                || (matches!(tool, Tool::Hollow | Tool::NoTail)
                    && board.type_style.kind == typography::Kind::Emoji)
                || (tool == Tool::Through && board.media.snapshot_active())
                || self.rail.is_none()
                    && tool == Tool::Undo
                    && board.edits.is_empty()
                    && board.tool != Tool::Patina
                || tool == Tool::Cursor && board.cursor.is_none()
                || tool == Tool::Rounded && board.tool == Tool::Ellipse
                || tool == Tool::Dashed
                    && (board.tool == Tool::Marker || board.style.geometry.soft());
            let hot = pointer.is_some_and(|pos| inside(r, pos)) && !unavailable;
            if let Tool::Type(c) = tool
                && self.type_field(board, p, c, r, &theme, hot)
            {
                if hot && matches!(c, TC::Font | TC::Choose | TC::StrokeColor) {
                    hint = Some((tool, r))
                }
                continue;
            }
            if hot && !matches!(tool, Tool::Grip | Tool::Ink(_)) {
                let height = (r.h - 8. * s).max(0.);
                let width = (r.w - 2. * s).clamp(0., height);
                p.rounded(
                    Rect::new(x - width * 0.5, y - height * 0.5, width, height),
                    8. * s,
                    theme.hover,
                );
                if self.offers_hint(tool, i < self.main_count) {
                    hint = Some((tool, r));
                }
            }
            if matches!(tool, Tool::Ink(_)) {
                continue;
            }
            if tool == Tool::Color {
                let active = board.palette && !board.colors.stroke;
                let side = (18. * s).min(r.w);
                let swatch = Rect::new(x - side * 0.5, y - side * 0.5, side, side);
                let tone = board.current_tone();
                palette::swatch(p, swatch, tone, 2. * s, true);
                if hot || active {
                    let mut ring = Path::new();
                    ring.rounded_rect(swatch.inset(-2. * s, -2. * s), 3. * s);
                    p.stroke_path(
                        &ring,
                        cpui::StrokeStyle::new(s),
                        if active { ACTIVE } else { Color::hex(0xa8a8a8) },
                    );
                }
                continue;
            }
            let main = i < self.main_count;
            let picked = match tool {
                _ if self.rail.is_some() => tool,
                Tool::Mosaic if board.mosaic_pick == Tool::Mosaic && board.mosaic_blur => {
                    Tool::Blur
                }
                Tool::Mosaic => board.mosaic_pick,
                Tool::Arrow => board.arrow_pick,
                _ => tool,
            };
            let selected = match tool {
                _ if main && self.rail.is_some() => {
                    self.rail.is_some_and(|rail| rail.active(board, tool))
                }
                Tool::HighlightBorder if main && board.pin.is_some() => board.pin.unwrap().border,
                Tool::Opacity if main && board.pin.is_some() => board.pin.unwrap().adjusting,
                Tool::Type(c) => c.active(board.type_style),
                Tool::Fill => board.style.fill,
                Tool::Shape(c) => c.active(board),
                Tool::Arrow | Tool::Pen | Tool::Line if !main && self.picker.is_none() => {
                    board.tool == tool && board.style.geometry.form.is_none()
                }
                Tool::Dashed => board.style.dashed,
                Tool::Rounded => board.style.rounded,
                Tool::Hollow => board.style.hollow,
                Tool::NoTail => board.style.no_tail,
                _ if !main && self.picker == Some(Tool::Mosaic) => board.mosaic_pick == tool,
                _ if !main && self.picker == Some(Tool::Arrow) => board.arrow_pick == tool,
                Tool::Ocr => reading && board.language_widths.is_none(),
                Tool::Translate => reading && board.language_widths.is_some(),
                Tool::Scroll => board.scrolling(),
                Tool::ScrollOffset => board.offsetting(),
                Tool::Video(c) => board.media.video_icon(c).2,
                Tool::Through => board.dock.through,
                Tool::Whiteboard => board.whiteboard_active() || board.backdrop.open,
                Tool::Record | Tool::Snapshot if board.demo => board.media.selected(tool),
                Tool::Cursor => board.show_cursor,
                Tool::PatinaGreen => board.patina.green,
                Tool::PatinaStamp => board.patina.stamp,
                Tool::PatinaPlan(id) => board.patina.plan == id,
                Tool::HighlightRect => !board.highlight_style.ellipse,
                Tool::HighlightEllipse => board.highlight_style.ellipse,
                Tool::HighlightBorder => board.highlight_style.border,
                Tool::Angle | Tool::Opacity => board.watermark.popup == Some(tool),
                Tool::WatermarkSize => board.watermark.popup == Some(Tool::Watermark),
                Tool::Watermark => board.tool == tool || !board.watermark.style.text.is_empty(),
                Tool::Mosaic
                    if main
                        && picked == Tool::Watermark
                        && !board.watermark.style.text.is_empty() =>
                {
                    true
                }
                _ if i < self.main_count => board.tool.slot() == tool,
                _ => board.tool == tool,
            };
            let color = match tool {
                Tool::Grip => theme.icon.alpha(0.5),
                Tool::Cancel => CANCEL,
                _ if unavailable => theme.icon.alpha(0.4),
                Tool::Copy => ACTIVE,
                _ if selected || (board.screen_only() && tool == board.primary) => ACTIVE,
                _ => theme.icon,
            };
            let at = (x, y);
            let edge = if main
                && (self.rail.is_some() || matches!(board.primary, Tool::Long | Tool::Record))
            {
                22. * s
            } else {
                self.slot * 0.5
            }
            .min((r.w - 2. * s).max(0.));
            match tool {
                Tool::Box if main && self.rail.is_some() => icon(p, tool, at, edge, color),
                Tool::Crop if self.rail.is_some() => symbol(p, '\u{e68b}', at, edge, color),
                Tool::Full if self.rail.is_some() => symbol(p, '\u{e689}', at, edge, color),
                Tool::ClearCanvas if self.rail.is_some() => symbol(p, '\u{e6a2}', at, edge, color),
                Tool::Video(media::Control::Clock) => {
                    let time = board.media.clock_text();
                    let mut font = Font::ui(14. * s);
                    let width = p.measure(font, &time);
                    if width > r.w - 2. * s {
                        font.size *= ((r.w - 2. * s) / width).max(0.5);
                    }
                    p.text(
                        font,
                        (x - p.measure(font, &time) * 0.5, y - font.size * 0.625),
                        &time,
                        theme.icon,
                    );
                }
                Tool::Video(c) => symbol(p, board.media.video_icon(c).0, at, edge, color),
                Tool::Line if !main && self.picker.is_none() => {
                    symbol(p, '\u{e68a}', at, edge, color)
                }
                Tool::Scroll if board.scrolling() => symbol(p, '\u{e679}', at, edge, color),
                Tool::Dashed if board.tool.slot() == Tool::Box => {
                    symbol(p, '\u{e615}', at, edge, color)
                }
                Tool::Rounded if board.tool.slot() == Tool::Box => {
                    symbol(p, '\u{e61e}', at, edge, color)
                }
                _ if (main || self.picker.is_some())
                    && property(if main { picked } else { tool }).is_some() =>
                {
                    let prop = property(if main { picked } else { tool }).unwrap();
                    form_icon(
                        p,
                        prop,
                        board.appearance.initial.form(prop),
                        at,
                        edge,
                        color,
                        true,
                    );
                }
                _ => icon(p, if main { picked } else { tool }, at, edge, color),
            }
        }
        if let Some(panel) = self.color_panel() {
            let (ink, control) = if self.rail.is_some() {
                let dark = p.theme().is_dark();
                editor_color_panel(p, panel, panel.w / 200., dark)
            } else {
                (theme.icon, theme.hover)
            };
            board.draw_picker(p, panel, pointer, ink, control);
            if pointer.is_some_and(|pt| inside(panel, pt)) {
                return;
            }
        }
        if let Some((tool, r)) = hint
            && self.show_hint
            && board.drag.is_none()
        {
            let tool = if self.rail.is_none() && inside(self.panel, center(r)) {
                match tool {
                    Tool::Mosaic if board.mosaic_pick == Tool::Mosaic && board.mosaic_blur => {
                        Tool::Blur
                    }
                    Tool::Mosaic => board.mosaic_pick,
                    Tool::Arrow => board.arrow_pick,
                    _ => tool,
                }
            } else {
                tool
            };
            let mut label = if self.rail.is_some() && inside(self.panel, center(r)) {
                collage::label(tool)
            } else if board.pin.is_some() && tool == Tool::Copy {
                tr("完成")
            } else if board.pin.is_some_and(|p| p.adjusting) && tool == Tool::Width {
                tr("透明度")
            } else if tool == Tool::Scroll && board.scrolling() {
                tr("暂停滚动")
            } else if let Tool::Video(c) = tool {
                tr(board.media.video_icon(c).1)
            } else if board.primary == Tool::Record && tool == Tool::Copy {
                tr("完成录制")
            } else if board.primary == Tool::Record && tool == Tool::Save {
                tr("停止录制并保存到文件")
            } else if board.primary == Tool::Record && tool == Tool::Cancel {
                tr("取消录制")
            } else if tool == Tool::Ocr && reading && board.language_widths.is_none() {
                tr("清除识别结果")
            } else if tool == Tool::Width {
                match board.tool {
                    Tool::Patina | Tool::Mosaic | Tool::Blur => tr("强度"),
                    Tool::Text => tr("字号"),
                    Tool::Number if board.type_style.kind == typography::Kind::Emoji => {
                        tr("表情大小")
                    }
                    Tool::Number | Tool::Watermark => tr("大小"),
                    _ => tool.label(),
                }
            } else if tool == Tool::Line && self.picker.is_none() && !inside(self.panel, center(r))
            {
                tr("尺寸")
            } else if tool == Tool::WatermarkSlider {
                board.watermark.popup.unwrap_or(tool).label()
            } else if tool == Tool::Rounded && board.tool.slot() != Tool::Box {
                tr("圆头")
            } else if tool == Tool::Rounded && board.tool.slot() == Tool::Box {
                tr("圆角")
            } else {
                tool.label()
            }
            .to_owned();
            let hint = if tool == Tool::Blur && inside(self.panel, center(r)) {
                Tool::Mosaic
            } else {
                tool
            }
            .shortcut_hint()
            .map(str::to_owned);
            let hint = if board.demo || board.primary == Tool::Record {
                use crate::desktop::DemoKey;
                match tool {
                    Tool::Record | Tool::Video(media::Control::Play) => board.dock.shortcuts
                        [DemoKey::Record as usize]
                        .map(|key| key.platform_label()),
                    Tool::Through => board.dock.shortcuts[DemoKey::Through as usize]
                        .map(|key| key.platform_label()),
                    _ => hint,
                }
            } else {
                hint
            };
            let hint = if self.rail.is_some()
                && matches!(tool, Tool::Crop | Tool::Full | Tool::ClearCanvas)
            {
                None
            } else if board.pin.is_some() && tool == Tool::Copy {
                Some("Enter".into())
            } else if tool == Tool::ScrollOffset {
                board.dock.shortcuts[crate::desktop::DemoKey::ScrollOffset as usize]
                    .map(|key| key.platform_label())
            } else if tool == Tool::Scroll
                || (tool == Tool::Video(media::Control::Play) && hint.is_none())
            {
                Some("Space".into())
            } else {
                hint
            };
            if let Some(key) = hint {
                label.push_str("  ");
                label.push_str(&key);
            }
            let font = Font::ui(12. * s);
            let width = p.measure(font, &label) + 18. * s;
            let rect = self.hint_rect(p.size(), tool, r, width);
            p.rounded(rect, 7. * s, Color::hex(0x1e1e1e).alpha(0.94));
            p.text(font, (rect.x + 9. * s, rect.y + 4. * s), label, WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_icons_use_static_truetype_outlines() {
        let face = FONT.raw_face();
        assert!(FONT.tables().glyf.is_some());
        assert!(face.table(ttf_parser::Tag::from_bytes(b"fvar")).is_none());
    }

    fn board() -> Board {
        let shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::new(1200, 800),
        };
        let mut board = Board::new(shot, Action::Long, false).unwrap();
        board.primary = Tool::Copy;
        board
    }

    #[test]
    fn recalled_images_follow_capture_order_and_visibility_without_losing_crop() {
        let mut b = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(1200, 800),
            },
            Action::Capture,
            true,
        )
        .unwrap();
        b.appearance.move_to(3, 1);
        b.appearance.toggle(2);
        let bar = Toolbar::new(&b, (1200., 800.));
        assert_eq!(bar.buttons[1].0, Tool::Crop);
        assert_eq!(bar.buttons[2].0, Tool::Pen);
        assert!(bar.rect(Tool::Arrow).is_none());
        assert!(bar.rect(Tool::Copy).is_some());
        assert!(bar.rect(Tool::Cancel).is_some());
    }

    #[test]
    fn hosted_hover_and_hints_leave_the_native_frame_and_targets_in_place() {
        let mut b = board();
        b.select(b.full());
        let size = (1200., 800.);
        for dpi in [1., 1.25, 1.5, 1.75, 2.] {
            for pos in [(0., 0.), (170.25, 339.75), (1199., 799.)] {
                b.toolbar = Some(pos);
                b.ocr_menu = false;
                b.tool_picker = None;
                let base = Toolbar::new(&b, size);
                let mut previous = None;
                let frame = base.host_frame(size, dpi, &mut previous);
                for v in [frame.x, frame.y, frame.w, frame.h] {
                    assert!((v * dpi - (v * dpi).round()).abs() < 0.001);
                }
                for t in [
                    Tool::Arrow,
                    Tool::Mosaic,
                    Tool::Ocr,
                    Tool::Translate,
                    Tool::Pen,
                ] {
                    b.ocr_menu = t == Tool::Ocr;
                    b.tool_picker = matches!(t, Tool::Arrow | Tool::Mosaic).then_some(t);
                    let mut bar = Toolbar::new(&b, size);
                    let button = base.rect(t).unwrap();
                    assert_eq!(bar.rect(t), Some(button));
                    assert_eq!(bar.hit(center(button)), Some(t));
                    let actual = bar.bounds();
                    assert!(actual.x >= frame.x - 0.001 && actual.y >= frame.y - 0.001);
                    assert!(
                        actual.right() <= frame.right() + 0.001
                            && actual.bottom() <= frame.bottom() + 0.001
                    );
                    for hint in [false, true, false] {
                        bar.show_hint = hint;
                        assert_eq!(bar.host_frame(size, dpi, &mut previous), frame);
                    }
                }
            }
        }
    }

    #[test]
    fn recorder_keeps_hover_geometry_and_limits_hits_to_controls_and_the_ink_area() {
        let mut b = board();
        b.select(Region {
            x: 100,
            y: 80,
            w: 600,
            h: 350,
        });
        b.enter_capture_mode(Tool::Record);
        b.toolbar = Some((90.5, 550.25));
        let size = (1200., 800.);
        let view = View::new(size, b.full(), false, 0.);
        let base = Toolbar::new(&b, size);
        let mut previous = None;
        let frame = base.host_frame(size, 1.25, &mut previous);
        for picker in [None, Some(Tool::Arrow), Some(Tool::Mosaic), None] {
            b.tool_picker = picker;
            let bar = Toolbar::new(&b, size);
            assert_eq!(bar.panel, base.panel);
            assert_eq!(bar.host_frame(size, 1.25, &mut previous), frame);
            assert_eq!(bar.picker, picker);
            for through in [true, false] {
                b.dock.through = through;
                let accepts = |point| b.video_controls(view, &bar).any(|r| inside(r, point));
                assert_eq!(accepts((250., 240.)), !through);
                assert!(!accepts((960., 240.)));
                assert!(!accepts((bar.panel.x - 6., bar.panel.y + 10.)));
                for (_, button) in &bar.buttons {
                    assert!(accepts(center(*button)));
                }
            }
        }
    }

    #[test]
    fn temporary_picker_keeps_the_space_for_the_open_colour_panel() {
        let mut b = board();
        b.select(b.full());
        b.tool = Tool::Box;
        b.palette = true;
        b.toolbar = Some((145.5, 400.25));
        let size = (1200., 800.);
        let mut previous = None;
        let bar = Toolbar::new(&b, size);
        assert!(bar.color_panel().is_some());
        let frame = bar.host_frame(size, 1.25, &mut previous);
        for picker in [Some(Tool::Arrow), Some(Tool::Mosaic), None] {
            b.tool_picker = picker;
            let bar = Toolbar::new(&b, size);
            assert_eq!(bar.color_panel().is_some(), picker.is_none());
            assert_eq!(bar.host_frame(size, 1.25, &mut previous), frame);
        }
    }

    #[test]
    fn hover_tracks_button_rectangles_including_duplicate_picker_tools() {
        let mut b = board();
        b.select(b.full());
        b.tool_picker = Some(Tool::Arrow);
        let bar = Toolbar::new(&b, (1200., 800.));
        let main = center(bar.rect(Tool::Arrow).unwrap());
        let repeated = center(bar.buttons[bar.main_count].1);
        assert_eq!(bar.hit(repeated), Some(Tool::Arrow));
        assert!(bar.hover_changed(None, Some(main)));
        assert!(!bar.hover_changed(Some(main), Some((main.0 + 1., main.1))));
        assert!(bar.hover_changed(Some(main), Some(repeated)));
        assert!(bar.hover_changed(Some(repeated), None));
        assert!(!bar.hover_changed(None, Some((-10., -10.))));
    }

    #[test]
    fn ocr_and_qr_have_independent_hints_even_with_the_popup_open() {
        let mut b = board();
        b.select(b.full());
        b.ocr_menu = true;
        let size = (1200., 800.);
        for y in [0., 360., 758.] {
            b.toolbar = Some((130., y));
            let bar = Toolbar::new(&b, size);
            let button = bar.rect(Tool::Ocr).unwrap();
            let popup = bar.bubbles[0].body;
            assert_eq!(bar.hit(center(button)), Some(Tool::Ocr));
            assert!(bar.offers_hint(Tool::Ocr, true));
            assert!(bar.offers_hint(Tool::Qr, false));
            assert_eq!(Tool::Ocr.shortcut_hint(), Some("W"));
            assert_eq!(Tool::Qr.shortcut_hint(), Some("Q"));
            let tip = bar.hint_rect(size, Tool::Ocr, button, 130.);
            for other in [button, popup] {
                let overlap = tip.intersect(other);
                assert!(overlap.w <= 0. || overlap.h <= 0.);
            }
            assert!(tip.x >= 0. && tip.y >= 0. && tip.right() <= size.0 && tip.bottom() <= size.1);
        }
        b.ocr_menu = false;
        b.tool_picker = Some(Tool::Arrow);
        let bar = Toolbar::new(&b, size);
        assert!(!bar.offers_hint(Tool::Arrow, true));
        assert!(bar.offers_hint(Tool::Arrow, false));
    }

    #[test]
    fn collage_shape_cards_are_inline_and_custom_paths_disable_rounding() {
        use geometry::Control as G;
        let mut b = board();
        b.select(b.full());
        b.tool = Tool::Box;
        let size = (960., 600.);
        let rail = Rail {
            view: View::new(size, b.full(), true, 42.),
            canvas: Rect::new(12., 12., 680., 576.),
            inspector: Rect::new(720., 88., 202., 250.),
            mode: None,
            can_split: false,
            can_undo: false,
            loaded: true,
        };
        let shot = Toolbar::new(&b, size);
        for c in [G::Custom, G::Diamond] {
            assert!(FONT.glyph_index(c.glyph().unwrap()).is_some());
            assert!(shot.rect(Tool::Shape(c)).is_none());
        }
        b.embedded = true;
        b.command(Tool::Shape(G::Custom));
        let bar = Toolbar::for_collage(&b, size, rail);
        let cards = [
            Tool::Ellipse,
            Tool::Polygon,
            Tool::Star,
            Tool::Shape(G::Custom),
            Tool::Shape(G::Diamond),
            Tool::Fill,
            Tool::Dashed,
            Tool::Rounded,
        ];
        for (i, t) in cards.into_iter().enumerate() {
            let r = bar.rect(t).unwrap();
            assert_eq!(r.w, 42.);
            assert_eq!(r.y, rail.inspector.y + (i / 4) as f32 * 52.);
            assert_eq!(bar.hit(center(r)), (t != Tool::Rounded).then_some(t));
        }
        assert_eq!(bar.track_length(), 150.);
        assert!(bar.rect(Tool::Shape(G::Radius)).is_none());
        b.tool = Tool::Star;
        b.style.geometry.form = None;
        b.style.rounded = true;
        b.palette = true;
        let bar = Toolbar::for_collage(&b, size, rail);
        assert!(bar.bubbles[0].body.bottom() <= rail.inspector.bottom());
        for t in [Tool::Shape(G::Points), Tool::Shape(G::Radius)] {
            let r = bar.rect(t).unwrap();
            assert_eq!(bar.shape_start(t), r.x);
            assert_eq!(r.w, bar.track_length());
        }
        let picker = bar.color_panel().unwrap();
        assert_eq!((picker.w, picker.h), (200., 292.));
        assert_eq!(picker.right(), rail.canvas.right() - 12.);
    }

    #[test]
    fn reordered_property_buttons_exclude_the_main_icon_and_switch_back() {
        use Tool::*;
        for (group, entry) in [
            (Prop::Rect, Box),
            (Prop::Number, Number),
            (Prop::Pen, Pen),
            (Prop::Arrow, Arrow),
            (Prop::Line, Line),
            (Prop::Mosaic, Mosaic),
            (Prop::Highlight, Highlight),
        ] {
            let mut b = board();
            b.select(Region {
                x: 100,
                y: 100,
                w: 900,
                h: 440,
            });
            let n = group.choices().len();
            b.appearance.initial.reorder(group, n - 1, 0);
            b.configure_initial();
            b.command(entry);
            let default = sub_form(group, (n - 1) as u8);
            let active = |b: &Board| match group {
                Prop::Number => {
                    if b.type_style.kind == typography::Kind::Emoji {
                        Type(TC::Emoji)
                    } else {
                        Type(TC::Digit)
                    }
                }
                Prop::Highlight => {
                    if b.highlight_style.ellipse {
                        HighlightEllipse
                    } else {
                        HighlightRect
                    }
                }
                _ => b.style.geometry.form.map(Shape).unwrap_or(b.tool),
            };
            assert_eq!(active(&b), default);
            for expected in [sub_form(group, 0), default] {
                let bar = Toolbar::new(&b, (1200., 800.));
                let offset = bar.main_count + usize::from(group == Prop::Arrow);
                let row = &bar.buttons[offset..offset + n - 1];
                for (id, (button, _)) in row.iter().enumerate() {
                    assert_eq!(*button, sub_form(group, id as u8));
                }
                let at = center(row[0].1);
                let view = View::new((1200., 800.), b.full(), false, bar.panel.h);
                b.begin(view, &bar, at);
                b.finish(bar.hit(at));
                assert_eq!(active(&b), expected, "{group:?}");
            }
        }
    }

    #[test]
    fn recording_layout_follows_custom_order_and_keeps_essential_actions() {
        use crate::desktop::toolbar_style::ToolbarKind;
        use media::Control as V;
        let mut b = board();
        b.select(Region {
            x: 0,
            y: 100,
            w: 1200,
            h: 400,
        });
        let kind = ToolbarKind::Video;
        let mut style = crate::desktop::ToolbarStyle::default();
        for id in [0, 1, 2, 3, 4, 15, 16] {
            kind.toggle(&mut style, id);
        }
        kind.move_to(&mut style, 13, 0);
        style.align = 1;
        style.size = 2;
        b.video_appearance = style;
        b.enter_capture_mode(Tool::Record);
        let bar = Toolbar::new(&b, (1200., 800.));
        assert_eq!(bar.panel.h, 38.);
        assert!((bar.panel.right() - 1200.).abs() < 1.);
        assert_eq!(bar.buttons[1].0, Tool::Video(V::Gif));
        assert_eq!(bar.rect(Tool::Video(V::Clock)).unwrap().w, 56.);
        for tool in [Tool::Video(V::Play), Tool::Cancel, Tool::Copy] {
            assert!(bar.rect(tool).is_some());
        }
        for tool in [Tool::Through, Tool::Video(V::Audio), Tool::Video(V::Mic)] {
            assert!(bar.rect(tool).is_none());
        }
        b.media.gif = true;
        assert_eq!(b.media.clock_text(), "10.00");
        b.media.gif = false;
        assert_eq!(b.media.clock_text(), "00.00");
    }
    #[test]
    fn alternate_form_icons_and_hit_targets_are_present() {
        let mut b = board();
        b.select(b.full());
        for tool in [
            Tool::Polygon,
            Tool::Star,
            Tool::DoubleArrow,
            Tool::Marker,
            Tool::Blur,
            Tool::Fill,
            Tool::Rounded,
            Tool::Hollow,
            Tool::NoTail,
            Tool::Dashed,
        ] {
            assert!(FONT.glyph_index(glyph(tool).unwrap()).is_some());
            b.tool = match tool {
                Tool::Fill | Tool::Rounded | Tool::Dashed => Tool::Box,
                Tool::Hollow | Tool::NoTail => Tool::Number,
                _ => tool.slot(),
            };
            let bar = Toolbar::new(&b, (1100., 700.));
            let area = bar.rect(tool).expect("form in the sub-toolbar");
            assert_eq!(bar.hit(center(area)), Some(tool));
        }
        b.tool = Tool::Mosaic;
        assert!(Toolbar::new(&b, (1100., 700.)).rect(Tool::Color).is_none());
    }

    #[test]
    fn hover_picker_order_and_pointer_bridge_follow_the_anchor() {
        use Tool::*;
        let mut b = board();
        b.select(Region {
            x: 100,
            y: 160,
            w: 640,
            h: 250,
        });
        for (slot, entries) in [
            (Mosaic, &[Mosaic, Invert, Patina, Watermark, Highlight][..]),
            (Arrow, &[Arrow, Line][..]),
        ] {
            b.tool_picker = Some(slot);
            let bar = Toolbar::new(&b, (1200., 800.));
            let (ax, _) = center(bar.rect(slot).unwrap());
            assert_eq!(bar.bubbles.len(), 1);
            let popup = bar.bubbles[0].body;
            assert_eq!(popup.w, 20. + 37. * entries.len() as f32);
            assert!(popup.y >= bar.panel.bottom());
            assert_eq!(bar.picker_at((ax, bar.panel.bottom() + 2.)), Some(slot));
            assert_eq!(bar.picker_at(center(bar.rect(Eraser).unwrap())), None);
            let buttons = &bar.buttons[bar.main_count..];
            assert_eq!(buttons.len(), entries.len());
            for (&expected, &(button, r)) in entries.iter().zip(buttons) {
                assert_eq!(button, expected);
                assert!(FONT.glyph_index(glyph(button).unwrap()).is_some());
                assert_eq!(bar.hit(center(r)), Some(expected));
                assert_eq!(bar.picker_at(center(r)), Some(slot));
            }
        }
        b.tool_picker = None;
        b.tool = Invert;
        assert!(Toolbar::new(&b, (1200., 800.)).bubbles.is_empty());
    }

    #[test]
    fn properties_follow_scale_and_stay_above_the_selected_region() {
        use Tool::*;
        let mut b = board();
        let size = (2400., 1600.);
        b.select(Region {
            x: 150,
            y: 240,
            w: 700,
            h: 560,
        });
        b.tool = Box;
        for scale in [1., 1.5, 2.] {
            let screen = Rect::new(0., 0., size.0, size.1);
            b.dock.screens = vec![dock::Screen {
                work: screen,
                bounds: screen,
                scale,
            }];
            let bar = Toolbar::new(&b, size);
            let popup = bar.bubbles[0].body;
            assert_eq!(popup.w, 423. * scale);
            assert!(popup.bottom() <= bar.panel.y);
            assert_eq!(popup.x, bar.panel.x);
            assert!(bar.rect(Color).unwrap().right() <= bar.width_start());
            assert_eq!(bar.track_length(), TRACK * scale);
            let y = center(bar.rect(Width).unwrap()).1;
            for x in [bar.width_start(), bar.width_start() + bar.track_length()] {
                assert_eq!(bar.hit((x, y)), Some(Width));
            }
        }
    }

    #[test]
    fn patina_subpanel_positions_size_and_disable_match_the_capture_toolbar() {
        let mut b = board();
        b.select(b.full());
        b.command(Tool::Patina);
        assert_eq!(b.width, 15.);
        assert!(b.patina.green && b.patina.stamp);
        b.command(Tool::PatinaStamp);
        let size = (320., 600.);
        let bar = Toolbar::new(&b, size);
        let view = View::new(size, b.full(), false, bar.panel.h);
        for tool in [
            Tool::PatinaGreen,
            Tool::PatinaStamp,
            Tool::PatinaPlan(2),
            Tool::PatinaPlan(1),
            Tool::PatinaPlan(0),
        ] {
            assert!(FONT.glyph_index(glyph(tool).unwrap()).is_some());
            assert_eq!(bar.hit(center(bar.rect(tool).unwrap())), Some(tool));
        }
        b.command(Tool::PatinaPlan(2));
        assert_eq!(b.patina.plan, 2);
        let y = center(bar.rect(Tool::PatinaSize).unwrap()).1;
        let x = bar.patina_start();
        b.begin(view, &bar, (x, y));
        b.motion(view, (x + 100., y));
        b.finish(None);
        assert_eq!(b.patina.size, 80);
        assert_eq!(b.width, 15.);
        b.command(Tool::PatinaStamp);
        assert!(!b.patina.stamp && !b.patina.popup);
    }

    #[test]
    fn watermark_controls_fit_and_write_the_intended_values() {
        let mut b = board();
        b.select(b.full());
        b.command(Tool::Watermark);
        for size in [(320., 600.), (1200., 800.)] {
            let view = View::new(size, b.full(), false, 42.);
            for setting in [Tool::Angle, Tool::Opacity] {
                b.command(setting);
                let bar = Toolbar::new(&b, size);
                for t in [
                    Tool::WatermarkText,
                    Tool::Angle,
                    Tool::Opacity,
                    Tool::WatermarkSlider,
                    Tool::Color,
                ] {
                    let r = bar.rect(t).unwrap();
                    assert!(r.x >= 0. && r.x + r.w <= size.0 + 0.01);
                    assert_eq!(bar.hit(center(r)), Some(t));
                }
                let y = center(bar.rect(Tool::WatermarkSlider).unwrap()).1;
                let x = bar.watermark_start();
                b.begin(view, &bar, (x, y));
                b.motion(view, (x + 50., y));
                b.finish(None);
                b.command(setting);
            }
            assert_eq!(b.watermark.style.angle, 180);
            assert_eq!(b.watermark.style.opacity, 55);
            assert_eq!(b.watermark.style.size, 25);
        }
    }

    #[test]
    fn borderless_highlight_keeps_color_and_size_editable() {
        let mut b = board();
        b.select(b.full());
        b.command(Tool::Highlight);
        b.highlight_style.border = false;
        let bar = Toolbar::new(&b, (1200., 800.));
        for tool in [Tool::HighlightBorder, Tool::Width, Tool::Color] {
            assert_eq!(bar.hit(center(bar.rect(tool).unwrap())), Some(tool));
        }
    }

    #[test]
    fn long_toolbar_uses_a_fixed_row_and_native_end_insets() {
        let mut b = board();
        b.select(b.full());
        b.enter_capture_mode(Tool::Long);
        for (size, width) in [(0, 357.), (1, 355.), (2, 353.)] {
            b.appearance.size = size;
            let bar = Toolbar::new(&b, (1200., 800.));
            assert_eq!(bar.panel.w, width);
            assert_eq!(bar.panel.h, 42.);
            assert_eq!(bar.rect(Tool::Scroll).unwrap().x - bar.panel.x, 35.);
        }
    }

    #[test]
    fn overlapping_bordered_ellipses_have_one_outline_and_can_be_restyled() {
        let mut b = board();
        b.select(b.full());
        b.command(Tool::Highlight);
        b.command(Tool::HighlightBorder);
        b.command(Tool::HighlightEllipse);
        let size = (1200., 800.);
        let bar = Toolbar::new(&b, size);
        let view = View::new(size, b.full(), false, bar.panel.h);
        for tool in [
            Tool::HighlightEllipse,
            Tool::HighlightBorder,
            Tool::Width,
            Tool::Color,
        ] {
            assert_eq!(bar.hit(center(bar.rect(tool).unwrap())), Some(tool));
        }
        // The second drag starts clear of the first ellipse's editable rim.
        for x in [100., 260.] {
            b.begin(view, &bar, (x, 100.));
            b.motion(view, (x + 200., 300.));
            b.finish(None);
        }
        let crop = Region {
            x: 90,
            y: 90,
            w: 380,
            h: 220,
        };
        let output = b.render(crop);
        assert_eq!(output[(20, 20)][3], 115);
        assert_eq!(output[(10, 110)][3], 255);
        for x in [110, 170, 190, 210, 270] {
            assert_eq!(output[(x, 110)][3], 0);
        }
        b.begin(view, &bar, (100., 200.));
        b.finish(None);
        b.command(Tool::HighlightRect);
        assert_eq!(b.render(crop)[(20, 20)][3], 0);
        b.undo(false);
        assert_eq!(b.render(crop), output);
    }

    #[test]
    fn capture_layout_matches_native_spacing_and_positions() {
        let mut b = board();
        let size = (1200., 800.);
        assert!(Toolbar::new(&b, size).buttons.is_empty());
        b.select(Region {
            x: 150,
            y: 100,
            w: 600,
            h: 400,
        });
        let bar = Toolbar::new(&b, size);
        assert_eq!(bar.panel, Rect::new(150., 504., 797., 42.));
        assert_eq!(bar.buttons.len(), 18);
        assert_eq!(bar.rect(Tool::Cursor).unwrap().x, 187.5);
        assert_eq!(bar.rect(Tool::Undo).unwrap().x, 540.5);
        assert_eq!(bar.rect(Tool::Copy).unwrap().x + SLOT, 935.5);
        for (tool, r) in bar.buttons {
            assert!(FONT.glyph_index(glyph(tool).unwrap()).is_some());
            assert!(inside(bar.panel, center(r)));
        }
        b.select(Region {
            x: 100,
            y: 250,
            w: 640,
            h: 550,
        });
        assert_eq!(Toolbar::new(&b, size).panel.y, 204.);
        b.select(b.full());
        assert_eq!(Toolbar::new(&b, size).panel.y, 743.);
    }

    #[test]
    fn custom_capture_bar_uses_one_layout_for_paint_and_hit_testing() {
        let mut b = board();
        b.select(Region {
            x: 60,
            y: 120,
            w: 1080,
            h: 240,
        });
        b.appearance.toggle(0);
        b.appearance.move_to(3, 1);
        for (size, edge) in [(0, 48.), (1, 42.), (2, 38.)] {
            b.appearance.size = size;
            for align in 0..=2 {
                b.appearance.align = align;
                let bar = Toolbar::new(&b, (1200., 800.));
                assert_eq!(bar.panel.h, edge);
                assert_eq!(bar.panel.x, b.appearance.left(60., 1080., bar.panel.w));
                assert!(!bar.available(Tool::Cursor));
                assert_eq!(bar.buttons[1].0, Tool::Pen);
                assert_eq!(bar.hit(center(bar.buttons[1].1)), Some(Tool::Pen));
                assert!(bar.available(Tool::Cancel) && bar.available(Tool::Copy));
            }
        }
    }

    #[test]
    fn preselected_capture_maps_negative_virtual_screen_origins() {
        let mut b = board();
        b.origin = (-800, -150);
        b.preselect([-120, -30, 300, 120]);
        assert_eq!(b.screen_rect(), Some([-120, -30, 300, 120]));
        b.preselect([-830, -185, 60, 55]);
        assert_eq!(b.screen_rect(), Some([-800, -150, 30, 20]));
    }

    #[test]
    fn narrow_toolbar_wraps_and_popups_keep_separate_hit_areas() {
        let mut b = board();
        b.select(b.full());
        b.tool = Tool::Ellipse;
        b.palette = true;
        let size = (320., 460.);
        for y in [0., 145., 460.] {
            b.toolbar = Some((800., y));
            let bar = Toolbar::new(&b, size);
            assert!(bar.panel.h > SLOT);
            assert_eq!(bar.bubbles.len(), 2);
            for &(tool, r) in &bar.buttons {
                assert!(r.x >= 0. && r.y >= 0. && r.x + r.w <= size.0 && r.y + r.h <= size.1);
                assert_eq!(bar.hit(center(r)), Some(tool));
            }
            let track_y = center(bar.rect(Tool::Width).unwrap()).1;
            for x in [bar.width_start(), bar.width_start() + TRACK] {
                assert_eq!(bar.hit((x, track_y)), Some(Tool::Width));
            }
        }
        b.ocr_menu = true;
        let bar = Toolbar::new(&b, size);
        let (x, y) = center(bar.rect(Tool::Ocr).unwrap());
        let (qx, qy) = center(bar.rect(Tool::Qr).unwrap());
        assert!(bar.over_ocr((x, y)));
        assert!(bar.over_ocr((qx, qy)));
        let popup = bar.bubbles[0].body;
        assert_eq!(bar.hit((qx, qy)), Some(Tool::Qr));
        assert_eq!(center(popup), (qx, qy));
        assert_eq!(popup.w, bar.prop + bar.pad * 2.);
        assert_eq!(
            bar.buttons
                .iter()
                .filter(|(t, _)| *t == Tool::Translate)
                .count(),
            1
        );
        assert!(!bar.over_ocr(center(bar.rect(Tool::Translate).unwrap())));
        assert!(bar.over_ocr(((x + qx) * 0.5, (y + qy) * 0.5)));
        assert!(!bar.over_ocr((0., 0.)));
    }
}
