//! Capture selection, whiteboard and image editor. Drawing commands live in
//! source pixel coordinates. Only display and pointer input use logical units.
use super::{
    Action, CaptureLookup,
    capture::{self, Shot},
};
use std::time::{Duration, Instant};
mod annotations;
pub(super) mod background;
pub(super) mod collage;
mod dock;
mod editing;
mod effects;
mod erase;
mod motion;
mod preview;
use effects::SelectionStyle;
mod geometry;
mod highlight;
#[cfg_attr(unix, path = "board/initial_unix.rs")]
mod initial;
pub(super) mod ink;
mod laser;
mod media;
mod memory;
pub(crate) use memory::ToolStyle;
mod mosaic;
mod palette;
pub(super) use palette::ColorPopup;
mod patina;
mod scan;
pub(super) use scan::qr_window;
mod scroll;
pub(super) use scroll::Wheel;
mod selection;
pub(super) use selection::shadow as paint_drop_shadow;
mod stroke;
pub(crate) mod toolbar;
mod trace;
mod typography;
pub(in crate::desktop) use typography::draw_ocr_run;
mod watermark;
use super::Property as Prop;
use crate::i18n::tr;
use anyhow::{Context, Result, ensure};
use cpui::{Bitmap, Color, CursorIcon, Font, Key, Painter, Path, Rect, Style, Ui};
use image::{Pixel, Rgba, RgbaImage};
use resvg::tiny_skia as sk;
use toolbar::Toolbar;

pub(super) enum Output {
    Cancel,
    Copy(RgbaImage),
    Save(RgbaImage),
    Pin(RgbaImage),
    Ocr(RgbaImage),
    Translate(RgbaImage),
    InlineTranslate(RgbaImage),
    Qr(RgbaImage),
    QrComplete(Option<url::Url>),
    Record([i32; 4]),
}

type Point = (f32, f32);

enum InputOwner {
    Editor,
    Reader,
    ReaderToolbar,
}

pub(super) use toolbar::{LanguageWidths, TranslateAnchor};

// Capture, collage and recording ink share the UI thread's drawing caches.
// Keep them through edits and redraws, then drop them with the last editor.
#[derive(Default)]
pub(super) struct DrawingSession;

impl Drop for DrawingSession {
    fn drop(&mut self) {
        annotations::release_target();
        typography::release_glyphs();
        geometry::release_paths();
    }
}

// ToolSub's default color strip.
const COLORS: [u32; 6] = [0xff272c, 0x00ff40, 0x1677ff, 0xffcc00, 0, 0xffffff];
const WHITE: Color = Color::hex(0xffffff);
const MAX_EDITS: usize = 512;
const MAX_VERTICES: usize = 32_768;
pub(super) const MAX_CAPTURE_HEIGHT: u32 = 36_000;
const MIN_CAPTURE: u32 = 5;

pub(super) fn double_press(elapsed: Duration, previous: Point, point: Point) -> bool {
    #[cfg(windows)]
    let (timeout, dx, dy) = {
        use windows_sys::Win32::UI::{
            Input::KeyboardAndMouse::GetDoubleClickTime,
            WindowsAndMessaging::{GetSystemMetrics, SM_CXDOUBLECLK, SM_CYDOUBLECLK},
        };
        unsafe {
            (
                u64::from(GetDoubleClickTime()),
                GetSystemMetrics(SM_CXDOUBLECLK) as f32,
                GetSystemMetrics(SM_CYDOUBLECLK) as f32,
            )
        }
    };
    #[cfg(not(windows))]
    let (timeout, dx, dy) = (500, 4., 4.);
    elapsed <= Duration::from_millis(timeout)
        && (previous.0 - point.0).abs() <= dx
        && (previous.1 - point.1).abs() <= dy
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Region {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl Region {
    fn between(a: Point, b: Point) -> Option<Self> {
        let [x, y, x1, y1] = [a.0, a.1, b.0, b.1].map(|n| n.round() as u32);
        (x != x1 && y != y1).then_some(Self {
            x: x.min(x1),
            y: y.min(y1),
            w: x.abs_diff(x1),
            h: y.abs_diff(y1),
        })
    }

    fn clamp(self, (x, y): Point) -> Point {
        (
            x.clamp(self.x as f32, (self.x + self.w) as f32),
            y.clamp(self.y as f32, (self.y + self.h) as f32),
        )
    }
}

#[derive(Clone, Copy)]
struct View {
    bounds: Rect,
    scale: Point,
}

impl View {
    fn new((w, h): Point, full: Region, file: bool, toolbar: f32) -> Self {
        let (iw, ih) = (full.w as f32, full.h as f32);
        let bounds = if file {
            let available = (h - toolbar - 24.).max(1.);
            let s = ((w - 24.).max(1.) / iw).min(available / ih);
            Rect::new(
                (w - iw * s) * 0.5,
                (available - ih * s) * 0.5 + 8.,
                iw * s,
                ih * s,
            )
        } else {
            Rect::new(0., 0., w, h)
        };
        Self {
            bounds,
            scale: (bounds.w / iw, bounds.h / ih),
        }
    }
    fn pixel(self, (x, y): Point) -> Point {
        (
            (x - self.bounds.x) / self.scale.0,
            (y - self.bounds.y) / self.scale.1,
        )
    }
    fn screen(self, (x, y): Point) -> Point {
        (
            self.bounds.x + x * self.scale.0,
            self.bounds.y + y * self.scale.1,
        )
    }
    fn rect(self, r: Region) -> Rect {
        let (x, y) = self.screen((r.x as f32, r.y as f32));
        Rect::new(x, y, r.w as f32 * self.scale.0, r.h as f32 * self.scale.1)
    }
}

// Converting a logical cursor back to image pixels at fractional DPI can
// put an exact edge just below its integer coordinate. Only correct floating
// point noise, so adjacent controls still share a half-open boundary.
fn hit_pixel(value: f32) -> i32 {
    let nearest = value.round();
    if (value - nearest).abs() <= 2. * f32::EPSILON * value.abs().max(1.) {
        nearest as i32
    } else {
        value.floor() as i32
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Type(typography::Control),
    Through,
    Whiteboard,
    Snapshot,
    Laser,
    ClearCanvas,
    Move,
    Grip,
    Cursor,
    Ellipse,
    Polygon,
    Star,
    DoubleArrow,
    Shape(geometry::Control),
    Marker,
    Line,
    Text,
    Number,
    Mosaic,
    Blur,
    Invert,
    Fill,
    Dashed,
    Rounded,
    NoTail,
    Hollow,
    Patina,
    PatinaGreen,
    PatinaStamp,
    PatinaPlan(u8),
    PatinaSize,
    Highlight,
    HighlightRect,
    HighlightEllipse,
    HighlightBorder,
    Watermark,
    WatermarkText,
    WatermarkSize,
    Angle,
    Opacity,
    WatermarkSlider,
    Eraser,
    Translate,
    Width,
    Crop,
    Full,
    Pen,
    Box,
    Arrow,
    Color,
    Ink(usize),
    Undo,
    Copy,
    Save,
    Pin,
    Ocr,
    Qr,
    Record,
    Long,
    Scroll,
    ScrollOffset,
    ScrollEdit,
    Video(media::Control),
    Cancel,
}

// Keep settings chips and the capture toolbar on the same glyph/slot table.
const CAPTURE_TOOLS: [Tool; super::toolbar_style::ITEMS] = [
    Tool::Cursor,
    Tool::Box,
    Tool::Arrow,
    Tool::Pen,
    Tool::Text,
    Tool::Number,
    Tool::Mosaic,
    Tool::Eraser,
    Tool::Undo,
    Tool::Record,
    Tool::Pin,
    Tool::Ocr,
    Tool::Translate,
    Tool::Long,
    Tool::Save,
    Tool::Cancel,
    Tool::Copy,
];
// ToolVideo and the settings preview must resolve each id identically.
const VIDEO_TOOLS: [Tool; super::toolbar_style::ITEMS] = {
    use Tool::*;
    use media::Control as V;
    [
        Through,
        Video(V::Play),
        Video(V::Clock),
        Video(V::Audio),
        Video(V::Mic),
        Box,
        Arrow,
        Pen,
        Text,
        Number,
        Mosaic,
        Eraser,
        Undo,
        Video(V::Gif),
        Save,
        Cancel,
        Copy,
    ]
};

pub(crate) fn video_tool_label(id: u8) -> &'static str {
    VIDEO_TOOLS
        .get(id as usize)
        .map_or_else(|| tr("分隔符"), |t| t.label())
}
pub(crate) fn draw_video_tool(
    p: &mut Painter<'_>,
    id: u8,
    at: Point,
    size: f32,
    dark: bool,
    format: super::AnimationFormat,
) {
    let tool = VIDEO_TOOLS.get(id as usize).copied();
    let ink = Color::hex(match tool {
        Some(Tool::Cancel) => 0xff383c,
        Some(Tool::Copy) => 0x34c759,
        _ if dark => 0xe0e0e5,
        _ => 0x515151,
    });
    let (x, y) = at;
    match tool {
        Some(Tool::Video(media::Control::Clock)) => {
            let mut font = Font::ui(11.);
            let width = p.measure(font, "00:00");
            if width > 2. * x {
                font.size *= 2. * x / width;
            }
            p.text(
                font,
                (x - p.measure(font, "00:00") / 2., y - font.size * 0.625),
                "00:00",
                ink,
            );
        }
        Some(Tool::Video(control)) => {
            let state = media::State::for_preview(format);
            toolbar::symbol(p, state.video_icon(control).0, at, size, ink);
        }
        Some(button) => toolbar::icon(p, button, at, size, ink),
        None => p.line((x, y - size / 2.), (x, y + size / 2.), 1., ink.alpha(0.55)),
    }
}

const DEMO_TOOLS: [Tool; 15] = {
    use Tool::*;
    [
        Through,
        Whiteboard,
        Box,
        Arrow,
        Pen,
        Text,
        Number,
        Mosaic,
        Eraser,
        Laser,
        Undo,
        Snapshot,
        Record,
        ClearCanvas,
        Cancel,
    ]
};
fn toolset(demo: bool) -> &'static [Tool] {
    if demo { &DEMO_TOOLS } else { &CAPTURE_TOOLS }
}
pub(crate) fn tool_label(id: u8, demo: bool) -> &'static str {
    toolset(demo)[id as usize].label()
}
pub(crate) fn draw_tool(
    p: &mut Painter<'_>,
    config: super::ToolbarStyle,
    id: u8,
    demo: bool,
    at: (f32, f32),
    size: f32,
    dark: bool,
) {
    let tool = toolset(demo)[id as usize];
    let color = match tool {
        Tool::Cancel => 0xff383c,
        Tool::Copy => 0x34c759,
        _ if dark => 0xe0e0e5,
        _ => 0x515151,
    };
    if let Some(prop) = property(tool) {
        draw_property(
            p,
            prop,
            config.initial.form(prop),
            at,
            size,
            dark,
            false,
            true,
        );
        return;
    }
    if let Some(code) = toolbar::glyph(tool) {
        toolbar::symbol(p, code, at, size, Color::hex(color));
    }
}

fn property(tool: Tool) -> Option<Prop> {
    Some(match tool {
        Tool::Box => Prop::Rect,
        Tool::Arrow => Prop::Arrow,
        Tool::Pen => Prop::Pen,
        Tool::Line => Prop::Line,
        Tool::Number => Prop::Number,
        Tool::Mosaic => Prop::Mosaic,
        _ => return None,
    })
}

fn initial_icon(prop: Prop, form: u8, slot: bool) -> Tool {
    use geometry::Control as G;
    use typography::Control as T;
    match prop {
        Prop::Arrow => [
            Tool::Arrow,
            Tool::Shape(G::Big),
            Tool::Shape(G::Fun),
            Tool::DoubleArrow,
            Tool::Shape(G::Bars),
        ][form as usize],
        Prop::Line => [
            Tool::Line,
            Tool::Shape(G::Bubble),
            Tool::Shape(G::Burst),
            Tool::Shape(G::Angle),
            Tool::Shape(G::Magnifier),
            Tool::Shape(G::Wave),
        ][form as usize],
        Prop::Rect => [Tool::Box, Tool::Ellipse, Tool::Polygon, Tool::Star][form as usize],
        Prop::Pen => [Tool::Pen, Tool::Marker, Tool::Shape(G::Soft)][form as usize],
        Prop::Number => [Tool::Number, Tool::Type(T::Letter), Tool::Type(T::Emoji)][form as usize],
        Prop::Mosaic => {
            if form == 1 {
                Tool::Blur
            } else {
                Tool::Mosaic
            }
        }
        Prop::Highlight if slot => Tool::Highlight,
        Prop::Highlight => {
            if form == 1 {
                Tool::Ellipse
            } else {
                Tool::Box
            }
        }
        Prop::Cursor => Tool::Cursor,
        Prop::Laser => Tool::Laser,
        Prop::Text => Tool::Text,
        Prop::Watermark => Tool::Watermark,
        Prop::Patina => Tool::Patina,
    }
}
fn sub_form(prop: Prop, id: u8) -> Tool {
    match (prop, id) {
        (Prop::Number, 0) => Tool::Type(typography::Control::Digit),
        (Prop::Highlight, 0) => Tool::HighlightRect,
        (Prop::Highlight, _) => Tool::HighlightEllipse,
        _ => initial_icon(prop, id, false),
    }
}
fn form_icon(
    p: &mut Painter<'_>,
    prop: Prop,
    form: u8,
    at: Point,
    size: f32,
    color: Color,
    slot: bool,
) {
    let t = initial_icon(prop, form, slot);
    if t == Tool::Line {
        toolbar::symbol(p, '\u{e68a}', at, size, color);
    } else {
        toolbar::icon(p, t, at, size, color);
    }
}
pub(crate) fn draw_property(
    p: &mut Painter<'_>,
    prop: Prop,
    form: u8,
    at: Point,
    size: f32,
    dark: bool,
    selected: bool,
    slot: bool,
) {
    let color = Color::hex(if selected {
        0x34c759
    } else if dark {
        0xe0e0e5
    } else {
        0x515151
    });
    form_icon(p, prop, form, at, size, color, slot);
}

impl Board {
    fn form_group(&self) -> Option<Prop> {
        Some(match self.tool {
            Tool::Line => Prop::Line,
            Tool::Highlight => Prop::Highlight,
            Tool::Mosaic | Tool::Blur => Prop::Mosaic,
            Tool::Arrow | Tool::DoubleArrow => Prop::Arrow,
            Tool::Marker | Tool::Pen => Prop::Pen,
            Tool::Number => Prop::Number,
            t if t.slot() == Tool::Box => Prop::Rect,
            _ => return None,
        })
    }

    fn select_form(&mut self, button: Tool) -> Option<Tool> {
        if self.embedded
            && matches!(
                button,
                Tool::Box | Tool::Ellipse | Tool::Polygon | Tool::Star
            )
        {
            return Some(if button == self.tool {
                Tool::Box
            } else {
                button
            });
        }
        let prop = self.form_group()?;
        let initial = self.appearance.initial;
        let order = initial.forms(prop);
        if !order[1..prop.choices().len()]
            .iter()
            .any(|&id| sub_form(prop, id) == button)
        {
            return None;
        }
        if matches!(button, Tool::Type(_)) {
            return Some(button);
        }
        let current = match self.tool {
            Tool::Highlight if self.highlight_style.ellipse => Tool::HighlightEllipse,
            Tool::Highlight => Tool::HighlightRect,
            Tool::Arrow | Tool::Line | Tool::Pen => self
                .style
                .geometry
                .form
                .map(Tool::Shape)
                .unwrap_or(self.tool),
            t => t,
        };
        let next = if current == button {
            sub_form(prop, order[0])
        } else {
            button
        };
        if matches!(next, Tool::Arrow | Tool::Line | Tool::Pen) {
            self.styles[next.width_index()].geometry.reset_form();
        }
        self.remember_form(prop, next);
        Some(next)
    }
    pub(super) fn configure_initial(&mut self) {
        let d = self.appearance.initial;
        self.show_cursor = d.cursor;
        self.mosaic_blur = d.form(Prop::Mosaic) == 1;
        self.highlight_style.ellipse = self.current_form(Prop::Highlight) == 1;
        self.type_style.kind = [
            typography::Kind::Digit,
            typography::Kind::Letter,
            typography::Kind::Emoji,
        ][self.current_form(Prop::Number) as usize];
        self.colors.configure(self.appearance);
        self.watermark.style.size = d.value(Prop::Watermark) as u16;
        for t in Prop::ALL {
            if t == Prop::Cursor {
                continue;
            }
            let tool = initial_icon(t, 0, true);
            let (_, _, unit) = tool.type_slider(self.type_style);
            let i = tool.width_index();
            self.widths[i] = d.value(t) / unit;
            if let Tool::Shape(g) = initial_icon(t, self.current_form(t), true) {
                self.styles[i].geometry.form = Some(g);
            }
        }
        let g = &mut self.styles[Tool::Box.width_index()].geometry;
        g.sides = d.info(10).1 as u8;
        g.points = d.info(11).1 as u8;
        self.restore_sliders();
        if self.tool.annotation() {
            self.tool = self.initial_tool(self.tool);
            self.style = self.styles[self.tool.width_index()];
            self.width = self.widths[self.tool.width_index()];
        }
    }

    fn initial_tool(&self, tool: Tool) -> Tool {
        if let Some(prop) = property(tool) {
            let initial = initial_icon(prop, self.current_form(prop), true);
            match initial {
                Tool::Ellipse
                | Tool::Star
                | Tool::Polygon
                | Tool::Marker
                | Tool::DoubleArrow
                | Tool::Blur => {
                    return initial;
                }
                _ => {}
            }
        }
        tool
    }
}

impl Tool {
    // ToolSub's slider values are radius, font size and strength for the
    // corresponding tools. The mark stores its base stroke in source pixels.
    fn slider(self) -> (f32, f32, f32) {
        match self {
            Self::Shape(c) => c.range(),
            Self::Number => (6., 200., 4.),
            Self::Type(typography::Control::StrokeWidth) => (1., 12., 1.),
            Self::Text => (8., 333., 6.),
            Self::Mosaic | Self::Blur => (0., 100., 1.),
            Self::Patina => (0., 100., 1.),
            Self::PatinaSize => (8., 80., 1.),
            Self::Watermark => (12., 200., 1.),
            Self::Angle => (0., 360., 1.),
            Self::Opacity => (10., 100., 1.),
            _ => (1., 64., 1.),
        }
    }

    fn width_index(self) -> usize {
        match self {
            Self::Line => 10,
            Self::Highlight => 6,
            Self::Watermark => 7,
            Self::Patina => 8,
            Self::Laser => 9,
            _ => match self.slot() {
                Self::Box => 0,
                Self::Arrow => 1,
                Self::Pen => 2,
                Self::Number => 3,
                Self::Text => 4,
                Self::Mosaic => 5,
                _ => 0,
            },
        }
    }

    fn slot(self) -> Self {
        match self {
            Self::Polygon | Self::Star | Self::Ellipse => Self::Box,
            Self::Line | Self::DoubleArrow => Self::Arrow,
            Self::Marker => Self::Pen,
            Self::Blur | Self::Invert | Self::Highlight | Self::Watermark | Self::Patina => {
                Self::Mosaic
            }
            _ => self,
        }
    }

    fn annotation(self) -> bool {
        matches!(
            self.slot(),
            Self::Laser
                | Self::Pen
                | Self::Box
                | Self::Arrow
                | Self::Number
                | Self::Text
                | Self::Mosaic
        )
    }

    fn label(self) -> &'static str {
        tr(match self {
            Self::Through => "穿透模式",
            Self::Whiteboard => "白板",
            Self::Laser => "渐隐画笔",
            Self::Snapshot => "快照",
            Self::ClearCanvas => "清空",
            Self::Move | Self::Grip => "移动",
            Self::Cursor => "光标",
            Self::Ellipse => "椭圆",
            Self::Polygon => "多边形",
            Self::Star => "星形",
            Self::DoubleArrow => "双箭头",
            Self::Marker => "荧光笔",
            Self::Line => "标注",
            Self::Shape(c) => c.label(),
            Self::Text => "文字",
            Self::Number => "序号",
            Self::Type(c) => c.label(),
            Self::Mosaic => "马赛克",
            Self::Blur => "模糊",
            Self::Invert => "反色",
            Self::Fill => "填充",
            Self::Dashed => "虚线",
            Self::Rounded => "圆角",
            Self::Hollow => "空心",
            Self::NoTail => "隐藏尾巴",
            Self::Patina => "包浆",
            Self::PatinaGreen => "绿幕包浆",
            Self::PatinaStamp => "包浆水印",
            Self::PatinaPlan(2) => "中下右",
            Self::PatinaPlan(1) => "下右",
            Self::PatinaPlan(_) => "右下",
            Self::PatinaSize => "大小",
            Self::Highlight => "高亮",
            Self::HighlightRect => "矩形",
            Self::HighlightEllipse => "椭圆",
            Self::HighlightBorder => "显示边框",
            Self::Watermark | Self::WatermarkText => "水印",
            Self::WatermarkSlider | Self::WatermarkSize => "字号",
            Self::Angle => "角度",
            Self::Opacity => "透明度",
            Self::Eraser => "橡皮擦",
            Self::Translate => "翻译",
            Self::Width => "粗细",
            Self::Crop => "裁剪",
            Self::Full => "全屏",
            Self::Pen => "画笔",
            Self::Box => "矩形",
            Self::Arrow => "箭头",
            Self::Color | Self::Ink(_) => "颜色",
            Self::Undo => "撤销",
            Self::Copy => "复制",
            Self::Save => "保存",
            Self::Pin => "贴图",
            Self::Ocr => "文字识别",
            Self::Qr => "二维码识别",
            Self::Record => "开始录屏",
            Self::Long => "长截图",
            Self::Scroll => "开始滚动",
            Self::ScrollOffset => "偏移",
            Self::ScrollEdit => "编辑",
            Self::Video(control) => control.label(),
            Self::Cancel => "取消",
        })
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Mark {
    type_style: typography::Style,
    style: stroke::Style,
    highlight: highlight::Style,
    angle: f32,
    tool: Tool,
    color: u32,
    opacity: Option<u8>,
    width: f32,
    pub(super) ticks: Vec<u32>,
    seed: u32,
    points: Vec<Point>,
    label: String,
}

impl Mark {
    fn stroke_width(&self) -> f32 {
        if self.tool == Tool::Marker {
            self.width * 4.
        } else {
            self.width
        }
    }

    fn alpha(&self) -> u8 {
        self.opacity
            .unwrap_or(if self.tool == Tool::Marker { 77 } else { 255 })
    }

    fn touches(&self, (x, y): Point, tolerance: f32) -> bool {
        let (sx, sy) = self.points[0];
        let r = tolerance + self.stroke_width() * 0.5;
        if self.tool == Tool::Number {
            return self.number_hit((x, y), tolerance);
        }
        if self.lens_hit((x, y)) || self.label_hit((x, y)) {
            return true;
        }
        if self.custom() {
            if self.filled() && self.custom_contains((x, y)) {
                return true;
            }
        } else if self.tool.filter() || self.filled() || self.is_frame() {
            return self.contains_area((x, y), tolerance);
        }
        if self.tool == Tool::Text {
            return self.text_hit((x, y), tolerance);
        }
        let mut last = (sx, sy);
        let mut hit = false;
        self.path(|start, (a, b)| {
            let (dx, dy) = (a - last.0, b - last.1);
            let d = dx * dx + dy * dy;
            if !start && d > 0. {
                let t = (((x - last.0) * dx + (y - last.1) * dy) / d).clamp(0., 1.);
                hit |= (x - last.0 - t * dx).hypot(y - last.1 - t * dy) <= r;
            }
            last = (a, b);
        });
        hit
    }

    fn extend(&mut self, pos: Point, budget: usize) {
        if self.tool.slot() == Tool::Pen {
            let (x, y) = *self.points.last().unwrap();
            if pos == (x, y) {
                return;
            }
            if self.points.len() >= budget.min(4096) {
                self.points = self.points.iter().step_by(2).copied().collect();
            }
            self.points.push(pos);
        } else {
            self.points.truncate(1);
            self.points.push(pos);
        }
    }

    // One geometry generator for CPUI preview and native-resolution export.
    fn path(&self, mut vertex: impl FnMut(bool, Point)) {
        let center = self.center();
        self.raw_path(|start, point| vertex(start, editing::rotate(point, center, self.angle)));
    }

    fn raw_path(&self, mut vertex: impl FnMut(bool, Point)) {
        let a = self.points[0];
        let b = *self.points.last().unwrap();
        if self.shape_path(&mut vertex) {
            return;
        }
        if self.tool == Tool::Ellipse || (self.tool == Tool::Highlight && self.highlight.ellipse) {
            let (rx, ry) = ((b.0 - a.0) * 0.5, (b.1 - a.1) * 0.5);
            let steps = ((rx.abs() + ry.abs()).sqrt() * 6.).clamp(24., 256.) as u32;
            for i in 0..=steps {
                let t = i as f32 * std::f32::consts::TAU / steps as f32;
                vertex(i == 0, (a.0 + rx + rx * t.cos(), a.1 + ry + ry * t.sin()));
            }
            return;
        }
        vertex(true, a);
        if self.points.len() == 1
            || (a == b && !matches!(self.tool.slot(), Tool::Pen | Tool::Mosaic))
        {
            vertex(false, (a.0 + 0.01, a.1));
            return;
        }
        match self.tool {
            Tool::Box | Tool::Highlight | Tool::Mosaic | Tool::Blur | Tool::Invert => {
                for pt in [(b.0, a.1), b, (a.0, b.1), a] {
                    vertex(false, pt);
                }
            }
            _ => {
                for &point in &self.points[1..] {
                    vertex(false, point);
                }
            }
        }
    }

    fn draw(&self, view: View, p: &mut Painter<'_>) {
        if self.draw_annotation(view, p) {
            return;
        }
        self.draw_path(view, p);
        if let Some(label) = self.measurement() {
            label.draw_annotation(view, p);
        }
    }

    fn draw_path(&self, view: View, p: &mut Painter<'_>) {
        // While choosing a filter rectangle there is no need to rasterize
        // a full-size vector mask for four axis-aligned edges.
        if self.tool.filter()
            && self.angle == 0.
            && let [a, b] = self.points.as_slice()
        {
            let (x, y) = view.screen(*a);
            let (u, v) = view.screen(*b);
            p.rect(
                Rect::new(x.min(u), y.min(v), (x - u).abs(), (y - v).abs()),
                Color::hex(0x34c759).alpha(0.35),
            );
            return;
        }
        let mut path = Path::new();
        self.path(|start, pt| {
            let (x, y) = view.screen(pt);
            if start {
                path.move_to(x, y);
            } else {
                path.line_to(x, y);
            }
        });
        let color = Color::hex(self.color).alpha(self.alpha() as f32 / 255.);
        if self.filled() || self.tool.filter() {
            if !self.custom() {
                path.close();
            }
            let fill = if self.tool.filter() {
                Color::hex(0x34c759).alpha(0.35)
            } else {
                color
            };
            p.fill_path(&path, cpui::FillRule::NonZero, fill);
            if !self.custom() {
                return;
            }
        }
        self.paint_stroke(&path, view, p, color);
    }

    fn paint_stroke(&self, path: &Path, view: View, p: &mut Painter<'_>, color: Color) {
        let w = self.stroke_width() * view.scale.0;
        let mut style = cpui::StrokeStyle::new(w).join(if self.sharp_join() {
            cpui::LineJoin::Miter
        } else {
            cpui::LineJoin::Round
        });
        if self.round_tip() {
            style = style.cap(cpui::LineCap::Round);
        }
        let dashes = self.dash_lengths().map(|n| n * view.scale.0);
        if self.dashed() {
            style = style.dash(&dashes, 0.);
        }
        p.stroke_path(path, style, color);
    }

    fn raster(&self, r: Region, top: u32, layer: &mut sk::Pixmap) {
        if self.raster_annotation(r, top, layer) {
            return;
        }
        if let Some(label) = self.measurement() {
            label.raster_annotation(r, top, layer);
        }
        let mut builder = sk::PathBuilder::new();
        self.path(|start, (x, y)| {
            let (x, y) = (x - r.x as f32, y - (r.y + top) as f32);
            if start {
                builder.move_to(x, y);
            } else {
                builder.line_to(x, y);
            }
        });
        let Some(path) = builder.finish() else { return };
        let mut paint = sk::Paint::default();
        let [_, red, green, blue] = self.color.to_be_bytes();
        paint.set_color_rgba8(red, green, blue, self.alpha());
        paint.anti_alias = true;
        if self.filled() {
            layer.fill_path(
                &path,
                &paint,
                sk::FillRule::Winding,
                sk::Transform::identity(),
                None,
            );
            if !self.custom() {
                return;
            }
        }
        let w = self.stroke_width();
        let style = sk::Stroke {
            width: w,
            dash: if self.dashed() {
                sk::StrokeDash::new(self.dash_lengths().to_vec(), 0.)
            } else {
                None
            },
            line_cap: if self.round_tip() {
                sk::LineCap::Round
            } else {
                sk::LineCap::Butt
            },
            line_join: if self.sharp_join() {
                sk::LineJoin::Miter
            } else {
                sk::LineJoin::Round
            },
            ..Default::default()
        };
        layer.stroke_path(&path, &paint, &style, sk::Transform::identity(), None);
    }
}

#[derive(Clone)]
enum Edit {
    Backdrop(background::Layout),
    Mark(Mark),
    Rubbed(Mark),
    Gone,
    Change(usize, Mark),
    Clear(watermark::Style),
    Watermark(watermark::Style),
    Crop(Option<Region>),
    Erase(Vec<usize>),
    Shift(Vec<usize>, Point),
    Transform(Vec<(usize, Mark)>),
    Paste(usize, Vec<Mark>),
}

enum Drag {
    TextStroke(f32, u8, Option<(usize, Mark)>),
    Crop(Point, Point, bool),
    Resize(Region, i8, i8, Point),
    Move(Region, Point),
    Toolbar(Point),
    Geometry(geometry::Adjustment),
    Width(f32, Option<(usize, Mark)>),
    Watermark(Tool, f32, watermark::Style),
    PatinaSize(f32, u8),
    Annotation(usize, Mark, Point, Option<usize>),
    Marquee(Point, Point, Point),
    Group(editing::Group),
    Radius(Rect, u32),
    Draw(Mark, usize),
    Erase(Option<Point>),
    Button(Tool),
}

pub(super) struct Board {
    pin: Option<ink::PinOptions>,
    pub(super) language_widths: Option<LanguageWidths>,
    type_style: typography::Style,
    typography: typography::State,
    source: Bitmap,
    origin: (i32, i32),
    file: bool,
    embedded: bool,
    anchor_mode: bool,
    #[cfg(windows)]
    bar_host: toolbar::Host,
    primary: Tool,
    pub(super) demo: bool,
    confirm_cancel: bool,
    dock: dock::Dock,
    laser: laser::Laser,
    media: media::State,
    backdrop: background::Slides,
    pub(super) live: bool,
    pub(super) auto_qr: bool,
    lookup: CaptureLookup,
    scan: scan::Scan,
    scroll: Option<std::boxed::Box<scroll::Session>>,
    scroll_wheel: scroll::Wheel,
    #[cfg(windows)]
    aperture: scroll::Aperture,
    picker_until: Option<Instant>,
    ocr_menu: bool,
    tool_picker: Option<Tool>,
    dismiss_picker: Option<Tool>,
    main_press: bool,
    form_press: bool,
    mosaic_pick: Tool,
    mosaic_blur: bool,
    arrow_pick: Tool,
    filters: std::cell::RefCell<mosaic::Cache>,
    style: stroke::Style,
    styles: [stroke::Style; 11],
    geometry: geometry::State,
    pen_straight: bool,
    track: motion::Track,
    last_motion: Option<Point>,
    track_length: f32,
    pub(super) previous_rect: Option<[i32; 4]>,
    selected: Option<Region>,
    tool: Tool,
    colors: palette::Picker,
    palette: bool,
    width: f32,
    widths: [f32; 11],
    patina: patina::State,
    highlight_style: highlight::Style,
    watermark: watermark::State,
    initial_watermark: bool,
    rgb: bool,
    copied_until: Option<Instant>,
    exit_after_copy: bool,
    copy_error: Option<String>,
    info: std::cell::Cell<Option<selection::InfoBar>>,
    pub(super) picker_lens: Option<Rect>,
    number: Option<selection::NumberEdit>,
    focused: Vec<usize>,
    group_sizes: Vec<(usize, Mark)>,
    group_angle: f32,
    copied_marks: Vec<Mark>,
    control: bool,
    shift: bool,
    ratio: Option<f32>,
    remembered: Option<ToolStyle>,
    style_dirty: bool,
    selection_style: SelectionStyle,
    capture_border: Color,
    selection_dirty: bool,
    hover: Option<Region>,
    hover_display: Option<(Rect, Instant)>,
    hover_point: Option<Point>,
    picker: capture::Picker,
    pub(super) appearance: super::ToolbarStyle,
    video_appearance: super::ToolbarStyle,
    toolbar: Option<Point>,
    last_click: Option<(Instant, Point, usize)>,
    cursor: Option<(i32, i32, RgbaImage)>,
    show_cursor: bool,
    text: Option<Mark>,
    text_index: Option<usize>,
    last_text_click: Option<(usize, Instant)>,
    redo: Vec<Edit>,
    drag: Option<Drag>,
    edits: Vec<Edit>,
    mounted: usize,
    initial: Option<initial::Initial>,
}

impl Board {
    pub(super) fn new(shot: Shot, action: Action, file: bool) -> Result<Self> {
        let (w, h) = shot.rgba.dimensions();
        ensure!(
            w > 0
                && h > 0
                && w <= 32_768
                && h <= MAX_CAPTURE_HEIGHT
                && u64::from(w) * u64::from(h) <= 64_000_000
                && shot.x.checked_add(w as i32).is_some()
                && shot.y.checked_add(h as i32).is_some(),
            "图片尺寸无效"
        );
        let source = Bitmap::from_rgba(w, h, shot.rgba.into_raw()).context("图片尺寸无效")?;
        Ok(Self::from_source(source, (shot.x, shot.y), action, file))
    }

    fn from_source(source: Bitmap, origin: (i32, i32), action: Action, file: bool) -> Self {
        let (w, h) = source.size();
        let primary = match action {
            Action::Video => Tool::Record,
            Action::Long => Tool::Long,
            Action::Pin => Tool::Pin,
            Action::Ocr => Tool::Ocr,
            Action::Edit => Tool::Save,
            _ => Tool::Copy,
        };
        let ready = file || matches!(action, Action::Demo | Action::Fullscreen);
        Self {
            pin: None,
            embedded: false,
            anchor_mode: false,
            #[cfg(windows)]
            bar_host: Default::default(),
            source,
            origin,
            file,
            primary,
            demo: action == Action::Demo,
            confirm_cancel: false,
            dock: dock::Dock {
                initial_tool: action == Action::Demo,
                ..Default::default()
            },
            laser: Default::default(),
            media: Default::default(),
            backdrop: Default::default(),
            live: false,
            auto_qr: false,
            lookup: CaptureLookup::Elements,
            scan: Default::default(),
            scroll: None,
            scroll_wheel: Default::default(),
            #[cfg(windows)]
            aperture: Default::default(),
            picker_until: None,
            ocr_menu: false,
            tool_picker: None,
            dismiss_picker: None,
            main_press: false,
            form_press: false,
            mosaic_pick: Tool::Mosaic,
            mosaic_blur: false,
            arrow_pick: Tool::Arrow,
            filters: Default::default(),
            style: Default::default(),
            styles: Default::default(),
            geometry: Default::default(),
            pen_straight: false,
            track: Default::default(),
            last_motion: None,
            track_length: 100.,
            previous_rect: None,
            selected: ready.then_some(Region { x: 0, y: 0, w, h }),
            tool: if action == Action::Demo {
                Tool::Laser
            } else if ready {
                Tool::Pen
            } else {
                Tool::Crop
            },
            colors: palette::Picker::default(),
            palette: false,
            width: 4.,
            widths: [4., 4., 4., 6., 4., 30., 4., 25., 15., 4., 4.],
            patina: Default::default(),
            highlight_style: Default::default(),
            watermark: Default::default(),
            initial_watermark: false,
            rgb: false,
            copied_until: None,
            exit_after_copy: false,
            copy_error: None,
            info: std::cell::Cell::new(None),
            picker_lens: None,
            number: None,
            focused: vec![],
            group_sizes: vec![],
            group_angle: 0.,
            copied_marks: vec![],
            control: false,
            shift: false,
            ratio: None,
            remembered: None,
            style_dirty: false,
            selection_style: SelectionStyle::default(),
            capture_border: Color::hex(super::DEFAULT_CAPTURE_BORDER),
            selection_dirty: false,
            hover: None,
            hover_display: None,
            hover_point: None,
            picker: Default::default(),
            appearance: Default::default(),
            video_appearance: Default::default(),
            toolbar: None,
            last_click: None,
            // A capture session supplies the original pointer before the overlay appears.
            cursor: None,
            show_cursor: false,
            text: None,
            text_index: None,
            language_widths: None,
            type_style: Default::default(),
            typography: Default::default(),
            last_text_click: None,
            redo: vec![],
            drag: None,
            edits: vec![],
            mounted: 0,
            initial: None,
        }
    }

    pub(super) fn await_first_frame(&mut self) {
        if !self.file && !self.demo && self.selected.is_none() {
            self.initial = initial::Initial::arm(self.origin, self.source.size());
        }
    }

    pub(super) fn captured_cursor(&mut self, cursor: Option<(i32, i32, RgbaImage)>) {
        self.cursor = cursor;
    }

    fn full(&self) -> Region {
        let (w, h) = self.source.size();
        Region { x: 0, y: 0, w, h }
    }

    pub(super) fn preselect(&mut self, [x, y, w, h]: [i32; 4]) {
        let bounds = self.full();
        let left = x.saturating_sub(self.origin.0);
        let top = y.saturating_sub(self.origin.1);
        let right = left.saturating_add(w).min(bounds.w as i32);
        let bottom = top.saturating_add(h).min(bounds.h as i32);
        let left = left.max(0);
        let top = top.max(0);
        if left < right && top < bottom {
            self.select(Region {
                x: left as u32,
                y: top as u32,
                w: (right - left) as u32,
                h: (bottom - top) as u32,
            });
        }
    }

    pub(super) fn scan_selection(&mut self, ui: &mut Ui<'_>, pixels: RgbaImage) {
        if let Some(r) = self.selected {
            self.scan.manual(ui, r, pixels);
        }
    }

    pub(super) fn long_capture(&self) -> bool {
        self.primary == Tool::Long
    }

    pub(super) fn show_error(&mut self, message: String) {
        self.copy_error = Some(message);
    }

    pub(super) fn screen_rect(&self) -> Option<[i32; 4]> {
        let r = self.scroll.as_ref().map(|s| s.area).or(self.selected)?;
        (!self.file && !self.demo).then_some([
            self.origin.0 + r.x as i32,
            self.origin.1 + r.y as i32,
            r.w as i32,
            r.h as i32,
        ])
    }

    // F3 samples the live desktop for a new filter or explicit export.
    // The F1 frozen bitmap never changes.
    fn demo_snapshot(&mut self) -> Option<()> {
        if self.live {
            let (w, h) = self.source.size();
            let rect = [self.origin.0, self.origin.1, w as i32, h as i32];
            match capture::region(rect) {
                Ok(pixels) => self.source = Bitmap::from_rgba(w, h, pixels.into_raw())?,
                Err(e) => {
                    self.copy_error = Some(tr(&e.to_string()).to_owned());
                    return None;
                }
            }
        }
        if self.demo {
            self.compose_background();
        }
        Some(())
    }

    fn ordinary_selection(&self) -> bool {
        !self.demo
            && !self.file
            && self.pin.is_none()
            && !self.exit_after_copy
            && !matches!(self.primary, Tool::Long | Tool::Record)
            && self.selected.is_some()
    }

    // History navigation never captures new desktop pixels. A recalled crop
    // uses the fitted image editor in the existing capture window.
    pub(super) fn from_recall(source: Bitmap) -> Self {
        Self::from_source(source, (0, 0), Action::Capture, true)
    }

    pub(super) fn recall_direction(&self, input: &cpui::Input) -> Option<bool> {
        if self.primary != Tool::Copy
            || self.demo
            || self.pin.is_some()
            || self.drag.is_some()
            || self.text.is_some()
            || self.number.is_some()
            || self.typography.popup.is_some()
            || self.typography.serial.is_some()
            || self.watermark.focused()
            || self.palette
            || self.media.panel_open()
            || self.scan.busy()
            || self.exit_after_copy
            || !input.preedit.is_empty()
            || input.shift
            || input.command
        {
            return None;
        }
        if stroke::letter(input, ',') {
            Some(true)
        } else if stroke::letter(input, '.') {
            Some(false)
        } else {
            None
        }
    }

    pub(super) fn resume_lookup(&mut self) {
        if !self.file && self.selected.is_none() {
            // The pointer and the native control under it can both have changed.
            self.picker.cancel();
            self.hover_point = None;
            self.hover = None;
            self.hover_display = None;
        }
    }

    pub(super) fn closing_image(&mut self) -> Option<RgbaImage> {
        if self.ordinary_selection() {
            self.pin_selection()
        } else {
            None
        }
    }

    pub(super) fn pin_selection(&mut self) -> Option<RgbaImage> {
        self.finish_arrow_path();
        if self.scroll.is_some() {
            self.hold_scroll();
            self.commit_text();
            return Some(self.scroll_image());
        }
        let selection = self.selected?;
        self.demo_snapshot()?;
        self.commit_text();
        Some(self.styled(selection))
    }

    fn current(&self) -> Option<Region> {
        if let Some(Drag::Crop(a, b, true)) = self.drag.as_ref() {
            Region::between(*a, *b)
        } else {
            self.selected
        }
    }

    pub(in crate::desktop) fn pointer_scene(&self) -> (bool, bool) {
        let recording = self.media.recording();
        let prepared = self.primary == Tool::Record && self.selected.is_some() && !self.file;
        (self.demo || prepared || recording, recording)
    }

    // Apply to both new and open selections without resetting the active tool,
    // edits, or the encoder settings frozen at the start of recording.
    pub(super) fn configure_capture(&mut self, cfg: &super::ToolsConfig) {
        self.auto_qr = cfg.auto_qr;
        let lookup = cfg.capture_lookup();
        if self.lookup != lookup {
            self.lookup = lookup;
            self.picker.cancel();
            self.hover_point = None;
            self.hover = None;
            self.hover_display = None;
        }
        self.configure_recording(cfg);
        self.laser.mouse_state = cfg.mouse_state < 2;
        self.set_demo_effects(
            cfg.demo_trail.min(3),
            cfg.demo_click.min(3),
            cfg.demo_color & 0xFF_FFFF,
        );
        self.configure_toolbar(cfg);
    }

    pub(super) fn configure_toolbar(&mut self, cfg: &super::ToolsConfig) {
        use super::ToolbarKind::*;
        self.sync_tool_memory(cfg);
        self.confirm_cancel = cfg.confirm_cancel;
        // The selection outline is independent of remembered shadow and pen colors.
        self.capture_border = Color::hex(cfg.capture_border_color & 0xFF_FFFF);
        let capture = cfg.bar_style(if self.demo { Demo } else { Capture });
        self.video_appearance = cfg.bar_style(Video);
        // Recording annotations inherit the same initial forms as capture.
        self.video_appearance.initial = capture.initial;
        self.appearance = if self.primary == Tool::Record {
            self.video_appearance
        } else {
            capture
        };
        self.colors.configure(self.appearance);
    }
    fn screen_only(&self) -> bool {
        self.primary == Tool::Long && !self.scroll_editing()
    }

    fn select(&mut self, r: Region) {
        self.picker.cancel();
        self.focused.clear();
        self.group_angle = 0.;
        self.number = None;
        if self.selected != Some(r) {
            if self.edits.len() >= MAX_EDITS {
                return;
            }
            self.record(Edit::Crop(self.selected));
            if self.selected.is_none() {
                self.toolbar = None;
            }
            if self.selected.is_none_or(|s| s.w != r.w || s.h != r.h) {
                self.ratio = None;
            }
            self.selected = Some(r);
        }
        self.tool = Tool::Move;
        self.hover = None;
        self.hover_point = None;
    }

    fn marks(&self) -> impl Iterator<Item = &Mark> {
        self.active_marks().map(|(_, m)| m)
    }

    fn active_marks(&self) -> impl DoubleEndedIterator<Item = (usize, &Mark)> {
        let mut hidden = [false; MAX_EDITS];
        let mut start = 0;
        for (i, edit) in self.edits.iter().enumerate() {
            match edit {
                Edit::Erase(indices) => {
                    for &i in indices {
                        hidden[i] = true;
                    }
                }
                Edit::Clear(_) => start = i + 1,
                _ => (),
            }
        }
        if let Some(i) = self.text_index {
            hidden[i] = true;
        }
        self.edits
            .iter()
            .enumerate()
            .skip(start)
            .filter_map(move |(i, e)| match e {
                Edit::Mark(m) if !hidden[i] => Some((i, m)),
                _ => None,
            })
    }

    fn render(&self, r: Region) -> RgbaImage {
        if self.tool == Tool::Patina {
            return self.export_patina(r);
        }
        self.render_content(r)
    }

    fn render_content(&self, r: Region) -> RgbaImage {
        self.prepare_filters(false);
        self.render_until(r, usize::MAX, &self.filters.borrow())
    }

    fn original_crop(&self, r: Region) -> RgbaImage {
        let mut result = RgbaImage::new(r.w, r.h);
        let stride = r.w as usize * 4;
        let pitch = self.source.size().0 as usize * 4;
        for (row, dst) in result.as_mut().chunks_exact_mut(stride).enumerate() {
            let offset = (r.y as usize + row) * pitch + r.x as usize * 4;
            dst.copy_from_slice(&self.source.rgba()[offset..offset + stride]);
        }
        result
    }

    fn frame_crop(&self, r: Region) -> RgbaImage {
        // A live recording normally covers this entire render. Avoid reading
        // the frozen desktop just to overwrite it again with the current frame.
        if let Some((area, bitmap)) = &self.media.frame
            && *area == r
            && bitmap.size() == (r.w, r.h)
        {
            return RgbaImage::from_raw(r.w, r.h, bitmap.rgba().to_vec())
                .expect("recording bitmap matches its dimensions");
        }
        let mut result = self.original_crop(r);
        if let Some((area, bitmap)) = &self.media.frame {
            let left = area.x.max(r.x);
            let right = (area.x + area.w).min(r.x + r.w);
            if right > left {
                let bytes = ((right - left) * 4) as usize;
                for y in area.y.max(r.y)..(area.y + area.h).min(r.y + r.h) {
                    let pos = ((y - area.y) * area.w + left - area.x) as usize * 4;
                    let dest = ((y - r.y) * r.w + left - r.x) as usize * 4;
                    result.as_mut()[dest..dest + bytes]
                        .copy_from_slice(&bitmap.rgba()[pos..pos + bytes]);
                }
            }
        }
        result
    }

    fn base_crop(&self, r: Region) -> RgbaImage {
        let mut result = self.frame_crop(r);
        if self.show_cursor
            && let Some((x, y, pixels)) = &self.cursor
        {
            image::imageops::overlay(
                &mut result,
                pixels,
                i64::from(*x) - i64::from(self.origin.0) - i64::from(r.x),
                i64::from(*y) - i64::from(self.origin.1) - i64::from(r.y),
            );
        }
        result
    }

    fn render_until(&self, r: Region, limit: usize, filters: &mosaic::Cache) -> RgbaImage {
        let mut result = self.base_crop(r);
        let stride = r.w as usize * 4;
        let watermark = self.watermark.pattern(self.full(), false);
        if watermark.is_none()
            && !self
                .active_marks()
                .any(|(i, m)| i < limit || m.tool == Tool::Highlight)
        {
            return result;
        }
        // Fixed-size strips avoid holding a third full-size image. Blend
        // only painted pixels so unmarked alpha and RGB remain bit exact.
        let rows = (1_048_576 / r.w).min(r.h);
        for top in (0..r.h).step_by(rows as usize) {
            let mut layer = sk::Pixmap::new(r.w, rows.min(r.h - top)).unwrap();
            if let Some(texture) = &watermark {
                texture.paint(&mut layer, r.x, r.y + top, (1., 1.));
            }
            self.raster_highlight(r, top, &mut layer);
            for (i, mark) in self.active_marks().take_while(|(i, _)| *i < limit) {
                if mark.is_lens() {
                    filters.composite(i, r, top, &mut layer);
                }
                if mark.tool.filter() {
                    filters.composite(i, r, top, &mut layer);
                } else if mark.tool != Tool::Highlight {
                    mark.raster(r, top, &mut layer);
                }
            }
            for (dst, src) in result.as_mut()[top as usize * stride..]
                .chunks_exact_mut(4)
                .zip(layer.take_demultiplied().as_chunks::<4>().0)
            {
                if src[3] > 0 {
                    Rgba::from_slice_mut(dst).blend(&Rgba(*src));
                }
            }
        }
        result
    }

    fn record(&mut self, edit: Edit) {
        if self.edits.len() < MAX_EDITS {
            self.patina.invalidate();
            self.redo.clear();
            // Starting another action discards the erased redo branch.
            for old in &mut self.edits {
                if matches!(old, Edit::Rubbed(_)) {
                    *old = Edit::Gone;
                }
            }
            self.edits.push(edit);
            self.sync_links();
        }
    }

    fn rub(&mut self, index: usize) {
        if let Some(item @ Edit::Mark(_)) = self.edits.get_mut(index)
            && let Edit::Mark(m) = std::mem::replace(item, Edit::Gone)
        {
            *item = Edit::Rubbed(m);
        }
    }
    fn undo(&mut self, redo: bool) {
        if self.undo_patina(redo) {
            return;
        }
        // History::eraseAt marks each hit as undone. Redo restores these
        // in drawing order, even when one pass touched overlapping marks.
        if redo
            && let Some(item @ Edit::Rubbed(_)) =
                self.edits.iter_mut().find(|e| matches!(e, Edit::Rubbed(_)))
        {
            if let Edit::Rubbed(m) = std::mem::replace(item, Edit::Gone) {
                *item = Edit::Mark(m);
            }
            return;
        }
        if !redo && matches!(self.edits.last(), Some(Edit::Rubbed(_) | Edit::Gone)) {
            let last = self.active_marks().next_back().map(|(i, _)| i);
            if let Some(i) = last {
                self.rub(i);
            }
            return;
        }
        let entry = if redo {
            self.redo.pop()
        } else {
            self.edits.pop()
        };
        let Some(mut edit) = entry else { return };
        if let Edit::Backdrop(before) = &mut edit {
            self.swap_backdrop(before);
        }
        if let Edit::Watermark(before) | Edit::Clear(before) = &mut edit {
            std::mem::swap(before, &mut self.watermark.style);
            self.restore_watermark();
        }
        self.focused.clear();
        self.group_angle = 0.;
        self.last_text_click = None;
        if let Edit::Change(index, before) = &mut edit
            && let Some(Edit::Mark(mark)) = self.edits.get_mut(*index)
        {
            std::mem::swap(before, mark);
        }
        if let Edit::Shift(indices, delta) = &mut edit {
            *delta = (-delta.0, -delta.1);
            editing::translate(&mut self.edits, indices, *delta);
        }
        if let Edit::Transform(changes) = &mut edit {
            for (index, before) in changes {
                if let Some(Edit::Mark(mark)) = self.edits.get_mut(*index) {
                    std::mem::swap(before, mark);
                }
            }
        }
        if let Edit::Paste(count, marks) = &mut edit {
            if redo {
                self.edits.extend(marks.drain(..).map(Edit::Mark));
            } else {
                let first = self.edits.len() - *count;
                for pasted in self.edits.drain(first..) {
                    if let Edit::Mark(m) = pasted {
                        marks.push(m);
                    }
                }
            }
        }
        if let Edit::Crop(before) = &mut edit {
            std::mem::swap(before, &mut self.selected);
            self.tool = if self.selected.is_none() {
                Tool::Crop
            } else {
                Tool::Move
            };
            if self.selected.is_none() || before.is_none() {
                self.toolbar = None;
            }
            self.ratio = None;
            self.info.set(None);
            self.hover_point = None;
        }
        if redo {
            self.edits.push(edit);
        } else {
            self.redo.push(edit);
        }
        self.sync_links();
    }

    fn commit_text(&mut self) {
        let Some(text) = self.text.take() else { return };
        if let Some(i) = self.text_index.take() {
            if text.label.is_empty() && !text.is_frame() && text.tool != Tool::Line {
                self.focused.clear();
                self.group_angle = 0.;
                self.record(Edit::Erase(vec![i]));
            } else if let Some(Edit::Mark(mark)) = self.edits.get_mut(i) {
                let before = std::mem::replace(mark, text);
                self.change(i, before);
            }
        } else if !text.label.is_empty() || text.is_frame() {
            self.record(Edit::Mark(text));
        }
    }

    fn command(&mut self, tool: Tool) -> Option<Output> {
        let tool =
            if self.tool.slot() != tool.slot() && !(self.embedded && tool.slot() == Tool::Box) {
                self.initial_tool(tool)
            } else {
                tool
            };
        if tool == Tool::Watermark && !self.initial_watermark {
            self.initial_watermark = true;
            let before = self.watermark.style.clone();
            self.watermark.style.rgb = self.colors.tool(Tool::Watermark).rgb;
            self.watermark.style.text = self.appearance.initial.text();
            self.record_watermark(before);
        }
        if let Tool::Type(c) = tool {
            self.type_control(c);
            return None;
        }
        self.typography.popup = None;
        self.typography.serial = None;
        if self.tool == Tool::Number
            && self.type_style.kind == typography::Kind::Emoji
            && matches!(tool, Tool::Hollow | Tool::NoTail)
        {
            return None;
        }
        use Tool::*;
        if !matches!(tool, Tool::Color | Tool::Ink(_)) {
            self.commit_text();
        }
        self.finish_watermark();
        if !matches!(tool, PatinaStamp | PatinaPlan(_)) {
            self.patina.popup = false;
        }
        self.watermark.popup = match tool {
            Angle | Opacity if self.watermark.popup != Some(tool) => Some(tool),
            WatermarkSize if self.watermark.popup != Some(Watermark) => Some(Watermark),
            _ => None,
        };
        self.ocr_menu = false;
        self.tool_picker = None;
        match tool {
            Color => self.toggle_picker(false),
            Ink(_) | Type(typography::Control::StrokeColor) => (),
            _ => self.close_picker(),
        }
        if self.geometry_command(tool) {
            return None;
        }
        if self.demo {
            if matches!(
                tool,
                Through | ClearCanvas | Snapshot | Record | Undo | Cancel | Eraser | Move
            ) || tool.annotation()
            {
                self.close_whiteboard_panel();
            }
            if self.media_command(tool) {
                return None;
            }
            match tool {
                Through => {
                    self.demo_through();
                    return None;
                }
                Whiteboard => {
                    self.media_live();
                    self.toggle_whiteboard();
                    return None;
                }
                ClearCanvas => {
                    self.media_live();
                    self.clear_annotations();
                    self.laser.clear();
                    return None;
                }
                _ => {}
            }
            if tool.annotation() || matches!(tool, Eraser | Move) {
                self.dock.initial_tool = false;
            }
        }
        if self.primary == Record && self.video_command(tool) {
            return None;
        }
        if self.scroll.is_some() && matches!(tool, Pin | Copy | Save | Long) {
            self.hold_scroll();
            let image = self.scroll_image();
            return Some(match tool {
                Pin => Output::Pin(image),
                Save => Output::Save(image),
                _ => Output::Copy(image),
            });
        }
        match tool {
            Long if self.primary != Long => {
                self.enter_capture_mode(Long);
            }
            Record if self.primary != Record => {
                self.enter_capture_mode(Record);
            }
            Long | Scroll => self.toggle_scroll(),
            ScrollOffset => self.toggle_scroll_offset(),
            ScrollEdit => self.edit_scroll(),
            Video(_) => (),
            Cancel
                if self.confirm_cancel
                    && self.ordinary_selection()
                    && self.marks().next().is_some() =>
            {
                self.media.confirm = true;
                self.media.confirm_capture = true;
            }
            Cancel => return Some(Output::Cancel),
            Undo if self.primary == Record
                && self
                    .edits
                    .last()
                    .is_some_and(|e| matches!(e, Edit::Crop(_))) =>
            {
                ()
            }
            Undo => self.undo(false),
            Full => self.select(self.full()),
            Crop | Laser | Pen | Marker | Box | Polygon | Star | Arrow | DoubleArrow | Ellipse
            | Line | Eraser | Number | Text | Mosaic | Blur | Invert | Highlight | Watermark
            | Patina | Move => {
                if tool.slot() == Mosaic {
                    self.mosaic_pick = if tool == Blur { Mosaic } else { tool };
                    if matches!(tool, Mosaic | Blur) {
                        self.mosaic_blur = tool == Blur;
                    }
                } else if tool.slot() == Arrow {
                    self.arrow_pick = if tool == Line { Line } else { Arrow };
                }
                if tool.annotation() {
                    if self.tool.slot() != tool.slot()
                        || self.tool.width_index() != tool.width_index()
                    {
                        self.colors.activate(tool);
                    }
                    self.style = self.styles[tool.width_index()];
                    if matches!(tool, Marker | DoubleArrow)
                        || matches!(self.tool, Marker | DoubleArrow) && tool == self.tool.slot()
                    {
                        self.style.geometry.reset_form();
                        self.style.dashed &= tool != Marker;
                        self.styles[tool.width_index()] = self.style;
                    }
                }
                if tool == Patina && self.tool != Patina {
                    self.patina.start();
                }
                if tool.annotation()
                    && self.tool.slot() == tool.slot()
                    && (self.tool == Line) == (tool == Line)
                    && (self.tool.slot() != Tool::Mosaic
                        || matches!(self.tool, Mosaic | Blur) && matches!(tool, Mosaic | Blur))
                    && let Some((index, before)) = self.snapshot()
                    && let Edit::Mark(mark) = &mut self.edits[index]
                {
                    if matches!(tool, Marker | DoubleArrow | Arrow | Line | Pen) {
                        mark.style.geometry.form = self.style.geometry.form;
                        mark.style.dashed &= tool != Marker;
                    }
                    if (mark.tool == Tool::Marker) != (tool == Tool::Marker) {
                        mark.opacity = Some(self.colors.tool(tool).alpha());
                    }
                    mark.tool = tool;
                    self.style = mark.style;
                    self.change(index, before);
                } else {
                    self.focused.clear();
                    self.group_angle = 0.;
                    if tool.annotation() {
                        self.width = self.widths[tool.width_index()];
                    }
                }
                self.last_text_click = None;
                self.tool = tool
            }
            Fill | Dashed | Rounded | NoTail | Hollow => self.change_style(tool),
            HighlightRect | HighlightEllipse | HighlightBorder => self.highlight_option(tool),
            PatinaGreen | PatinaStamp | PatinaPlan(_) | PatinaSize => self.patina.option(tool),
            WatermarkText => self.watermark.focus(),
            WatermarkSlider | WatermarkSize | Angle | Opacity => (),
            Ink(i) => self.choose_preset(i),
            Cursor => self.show_cursor = self.cursor.is_some() && !self.show_cursor,
            Width | Grip | Color => (),
            _ => {
                let r = self.selected?;
                let rect = [
                    self.origin.0 + r.x as i32,
                    self.origin.1 + r.y as i32,
                    r.w as i32,
                    r.h as i32,
                ];
                self.demo_snapshot()?;
                return Some(match tool {
                    Record => Output::Record(rect),
                    Pin => Output::Pin(self.styled(r)),
                    Translate if self.control => Output::Translate(self.render(r)),
                    Ocr | Translate => {
                        let image = self.render(r);
                        self.tool = Tool::Move;
                        self.focused.clear();
                        self.group_angle = 0.;
                        if tool == Translate {
                            Output::InlineTranslate(image)
                        } else {
                            Output::Ocr(image)
                        }
                    }
                    Qr => Output::Qr(self.original_crop(r)),
                    Save => Output::Save(self.styled(r)),
                    _ => Output::Copy(self.styled(r)),
                });
            }
        }
        None
    }

    fn edge(&self, view: View, pos: Point) -> Option<(i8, i8)> {
        if self.embedded
            || self.pin.is_some()
            || self.demo
            || self.scroll.is_some()
            || self.video_locked()
        {
            return None;
        }
        let rect = view.rect(self.selected?);
        let scale = self
            .dock
            .screen((view.bounds.w, view.bounds.h), false, rect)
            .scale;
        let hit = |v: f32, low: f32, span: f32| {
            let d = (span * 0.25).clamp(2. * scale, 14. * scale);
            if v < low - d || v > low + span + d {
                None
            } else if (v - low).abs() <= d {
                Some(-1)
            } else if (v - low - span).abs() <= d {
                Some(1)
            } else {
                Some(0)
            }
        };
        let edge = (hit(pos.0, rect.x, rect.w)?, hit(pos.1, rect.y, rect.h)?);
        (edge != (0, 0)).then_some(edge)
    }

    fn move_by(&self, r: Region, (x, y): Point) -> Region {
        let full = self.full();
        Region {
            x: (r.x as f32 + x).round().clamp(0., (full.w - r.w) as f32) as u32,
            y: (r.y as f32 + y).round().clamp(0., (full.h - r.h) as f32) as u32,
            ..r
        }
    }

    fn begin(&mut self, view: View, bar: &Toolbar, pos: Point) {
        if !bar.contains(pos) && self.click_text(view, pos, false) {
            return;
        }
        if !matches!(
            bar.hit(pos),
            Some(Tool::Type(_) | Tool::Width | Tool::Color | Tool::Ink(_))
        ) {
            self.commit_text();
        }
        if !bar.contains(pos) && !self.palette {
            self.typography.popup = None;
        }
        self.finish_watermark();
        if let Some(tool) = bar.hit(pos) {
            self.main_press = inside(bar.panel, pos);
            self.form_press = bar.in_properties(pos);
            if self.main_press && matches!(tool, Tool::Arrow | Tool::Mosaic) {
                self.dismiss_picker = Some(tool);
                self.tool_picker = None;
            }
            self.track_length = bar.track_length().max(1.);
            if inside(bar.panel, pos)
                && self.tool.slot() == tool
                && (tool.annotation() || tool == Tool::Eraser)
            {
                if self.demo && self.dock.initial_tool {
                    self.dock.initial_tool = false;
                    self.close_whiteboard_panel();
                } else {
                    self.command(Tool::Move);
                }
                return;
            }
            self.drag = Some(match tool {
                Tool::Grip => {
                    self.dock.detach();
                    Drag::Toolbar((pos.0 - bar.panel.x, pos.1 - bar.panel.y))
                }
                Tool::PatinaSize => Drag::PatinaSize(bar.patina_start(), self.patina.size),
                Tool::Width if self.tool == Tool::Watermark => Drag::Watermark(
                    Tool::Watermark,
                    bar.width_start(),
                    self.watermark.style.clone(),
                ),
                Tool::WatermarkSlider => Drag::Watermark(
                    self.watermark.popup.unwrap_or(Tool::Angle),
                    bar.watermark_start(),
                    self.watermark.style.clone(),
                ),
                Tool::Shape(c) if c.slider() => {
                    Drag::Geometry(self.geometry_slider(c, bar.shape_start(tool)))
                }
                Tool::Type(typography::Control::StrokeWidth) => Drag::TextStroke(
                    bar.stroke_start(),
                    self.type_style.stroke_width,
                    self.snapshot(),
                ),
                Tool::Width => Drag::Width(
                    bar.width_start(),
                    if self.text.is_none() {
                        self.snapshot()
                    } else {
                        None
                    },
                ),
                _ => Drag::Button(tool),
            });
            return;
        }
        if self.video_locked() && !self.selected.is_some_and(|r| inside(view.rect(r), pos)) {
            return;
        }
        if self.info_press(pos) {
            return;
        }
        if self.palette {
            self.close_picker();
            return;
        }
        if bar.contains(pos) {
            return;
        }
        if self.demo && self.tool == Tool::Laser {
            let tone = self.current_tone();
            self.laser
                .begin(pos, self.width, tone.rgb, tone.percent as f32 / 100.);
            return;
        }
        if self.watermark.popup.take().is_some() || std::mem::take(&mut self.patina.popup) {
            return;
        }
        self.geometry.popup = None;
        let at = self.full().clamp(view.pixel(pos));
        if let Some(r) = self.selected {
            if self.tool != Tool::Crop
                && self.tool != Tool::Patina
                && self.tool != Tool::Eraser
                && !self.screen_only()
                && inside(view.rect(r), pos)
                && self.begin_annotation(at, view)
            {
                return;
            }
            if let Some((dx, dy)) = self.edge(view, pos)
                && self.tool != Tool::Crop
            {
                self.drag = Some(Drag::Resize(r, dx, dy, at));
                return;
            }
            if self.tool != Tool::Crop && inside(view.rect(r), pos) {
                if self.tool == Tool::Patina {
                    return;
                }
                if self.tool == Tool::Watermark {
                    self.tool = Tool::Move;
                    return;
                }
                if self.tool == Tool::Move {
                    let has_marks = self.marks().next().is_some();
                    if (self.demo || self.scroll.is_some() || self.video_locked()) && !has_marks {
                        return;
                    }
                    self.drag = Some(if has_marks {
                        Drag::Marquee(at, at, view.scale)
                    } else {
                        Drag::Move(r, at)
                    });
                    return;
                }
                if self.tool == Tool::Eraser {
                    self.sweep(at, at, 6. / view.scale.0);
                    self.drag = Some(Drag::Erase(Some(at)));
                    return;
                }
                let count: usize = self
                    .edits
                    .iter()
                    .map(|edit| match edit {
                        Edit::Mark(m) => m.points.len(),
                        _ => 0,
                    })
                    .sum();
                if self.edits.len() >= MAX_EDITS || count + 2 > MAX_VERTICES {
                    return;
                }
                if self.demo && self.tool.filter() {
                    if self.demo_snapshot().is_none() {
                        return;
                    }
                }
                self.geometry.started = Some(Instant::now());
                self.geometry.press_scale = view.scale.0;
                self.pen_straight = false;
                let mut mark = Mark {
                    style: self.style,
                    type_style: self.type_style,
                    highlight: self.highlight_style,
                    angle: 0.,
                    tool: self.tool,
                    color: self.current_tone().rgb,
                    opacity: Some(self.current_tone().alpha()),
                    width: if self.tool.filter() {
                        self.width
                    } else {
                        (self.width / view.scale.0).clamp(1., 64.)
                    },
                    ticks: Vec::new(),
                    seed: mosaic::next_seed(),
                    points: vec![at],
                    label: String::new(),
                };
                self.init_link(&mut mark, at, view);
                if self.tool.slot() == Tool::Pen {
                    mark.ticks.push(0);
                }
                match self.tool {
                    Tool::Text => {
                        self.typography.cursor = Default::default();
                        self.text = Some(mark)
                    }
                    Tool::Number => {
                        self.set_serial(&mut mark);
                        self.drag = Some(Drag::Draw(mark, MAX_VERTICES - count));
                    }
                    _ => self.drag = Some(Drag::Draw(mark, MAX_VERTICES - count)),
                }
                return;
            }
        }
        if inside(view.bounds, pos) {
            self.drag = Some(Drag::Crop(at, at, self.file || self.demo));
        }
    }

    // Retain the actual tip. Stabilize subpixel noise without integrating a
    // fixed fraction of the last frame's error (which lags on fast turns).
    fn pointer_motion(&mut self, view: View, pos: Point, released: bool) {
        if let Some(Drag::Draw(m, _)) = &self.drag
            && m.tool.slot() == Tool::Pen
            && !self.shift
            && !self.pen_straight
        {
            let at = self
                .selected
                .unwrap_or_else(|| self.full())
                .clamp(view.pixel(pos));
            let prev = *m.points.last().unwrap();
            let d = ((at.0 - prev.0) * view.scale.0).hypot((at.1 - prev.1) * view.scale.1);
            if at == prev || (!released && d < 0.65) {
                return;
            }
        }
        self.motion(view, pos);
    }

    fn motion(&mut self, view: View, pos: Point) {
        let local = view.pixel(pos);
        let full = self.full();
        match self.drag.as_mut() {
            Some(Drag::Crop(start, to, moved)) => {
                *to = full.clamp(local);
                // Keep the hovered window on slight hand jitter. Once a drag
                // starts, moving back must never select the whole window.
                if !*moved && (to.0 - start.0).abs() + (to.1 - start.1).abs() > 3. {
                    self.picker.cancel();
                    *moved = true;
                }
                if *moved {
                    self.last_click = None;
                }
                if self.shift {
                    *to = editing::snapped(Tool::Box, *start, *to, full);
                }
            }
            Some(Drag::Draw(mark, budget)) => {
                let region = self.selected.unwrap_or(full);
                let mut end = region.clamp(local);
                let start = mark.points[0];
                if (start.0 - end.0).abs() + (start.1 - end.1).abs() > 3. {
                    self.last_click = None;
                }
                if mark.is_angle() && mark.points.len() == 3 {
                    mark.next_leg(end, self.shift, region);
                    return;
                }
                if mark.is_lens() && !self.shift {
                    end = editing::snapped(Tool::Box, start, end, region);
                }
                if self.shift
                    && !mark.is_lens()
                    && matches!(mark.tool.slot(), Tool::Box | Tool::Arrow | Tool::Mosaic)
                {
                    end = editing::snapped(mark.tool, mark.points[0], end, region);
                }
                mark.draw_to(end, *budget, self.shift, &mut self.pen_straight, region);
                mark.refresh_anchor(&self.edits);
                if mark.tool.slot() == Tool::Pen {
                    mark.update_ticks(self.geometry.started);
                }
            }
            Some(Drag::Marquee(_, end, _)) => *end = self.selected.unwrap_or(full).clamp(local),
            Some(Drag::Group(group)) => {
                self.group_angle = group.update(
                    &mut self.edits,
                    local,
                    self.selected.unwrap_or(full),
                    self.shift,
                );
            }
            Some(Drag::Annotation(index, before, at, handle)) => {
                if let Edit::Mark(mark) = &mut self.edits[*index] {
                    mark.reposition(
                        before,
                        local,
                        *at,
                        *handle,
                        self.selected.unwrap_or(full),
                        self.shift,
                    );
                }
            }
            Some(Drag::Toolbar(offset)) => {
                self.toolbar = Some((pos.0 - offset.0, pos.1 - offset.1))
            }
            Some(Drag::Radius(track, max)) => {
                self.selection_style.set_radius(*track, pos.0, *max);
            }
            Some(Drag::PatinaSize(x, _)) => {
                self.patina.size =
                    (8. + 72. * ((pos.0 - *x) / self.track_length).clamp(0., 1.)).round() as u8;
            }
            Some(Drag::Watermark(option, x, _)) => {
                let (min, max, _) = option.slider();
                let value = (min + (pos.0 - *x) * (max - min) / self.track_length)
                    .round()
                    .clamp(min, max);
                match *option {
                    Tool::Angle => self.watermark.style.angle = value as u16,
                    Tool::Opacity => self.watermark.style.opacity = value as u8,
                    _ => {
                        self.watermark.style.size = value as u16;
                        self.width = value;
                        self.widths[Tool::Watermark.width_index()] = value;
                    }
                }
            }
            Some(Drag::Geometry(_)) => self.adjust_geometry(view, pos),
            Some(Drag::TextStroke(x, _, selected)) => {
                let value = (1. + 11. * (pos.0 - *x) / self.track_length)
                    .round()
                    .clamp(1., 12.) as u8;
                self.type_style.stroke_width = value;
                if let Some(text) = &mut self.text {
                    text.type_style.stroke_width = value
                } else if let Some((i, _)) = selected
                    && let Edit::Mark(m) = &mut self.edits[*i]
                {
                    m.type_style.stroke_width = value
                }
            }
            Some(Drag::Width(x, selected)) => {
                let (min, max, unit) = self.tool.type_slider(self.type_style);
                self.width = (min + (pos.0 - *x) * (max - min) / self.track_length)
                    .round()
                    .clamp(min, max)
                    / unit;
                self.widths[self.tool.width_index()] = self.width;
                if let Some(text) = &mut self.text {
                    text.width = (self.width / view.scale.0).clamp(1., 64.)
                }
                if let Some((i, _)) = selected
                    && let Edit::Mark(mark) = &mut self.edits[*i]
                {
                    mark.width = if mark.tool.filter() {
                        self.width
                    } else {
                        (self.width / view.scale.0).clamp(1., 64.)
                    };
                }
            }
            Some(Drag::Move(r, at)) => {
                let (r, at) = (*r, *at);
                self.selected = Some(self.move_by(r, (local.0 - at.0, local.1 - at.1)));
            }
            Some(Drag::Resize(r, dx, dy, at)) => {
                let axis = |low: u32, length: u32, max: u32, d: i8, delta: f32| {
                    let high = low + length;
                    let a = if d < 0 {
                        (low as f32 + delta).round().clamp(0., (high - 1) as f32) as u32
                    } else {
                        low
                    };
                    let b = if d > 0 {
                        (high as f32 + delta)
                            .round()
                            .clamp((low + 1) as f32, max as f32) as u32
                    } else {
                        high
                    };
                    (a, b - a)
                };
                let (x, w) = axis(r.x, r.w, full.w, *dx, local.0 - at.0);
                let (y, h) = axis(r.y, r.h, full.h, *dy, local.1 - at.1);
                let resized = Region { x, y, w, h };
                let ratio = self
                    .ratio
                    .or_else(|| self.shift.then_some(r.w as f32 / r.h as f32));
                self.selected = Some(if let Some(ratio) = ratio {
                    resized.constrained(*r, full, ratio, *dx, *dy)
                } else {
                    resized
                });
            }
            Some(Drag::Erase(last)) => {
                let at = self
                    .selected
                    .filter(|r| inside(view.rect(*r), pos))
                    .map(|_| local);
                let from = std::mem::replace(last, at);
                if let Some(point) = at
                    && from != at
                {
                    self.sweep(from.unwrap_or(point), point, 6. / view.scale.0);
                }
            }
            _ => (),
        }
        if let Some(Drag::Annotation(index, _, from, Some(0))) = &self.drag {
            self.pin_link(*index, local, *from, view);
        }
        if matches!(
            self.drag,
            Some(Drag::Annotation(..) | Drag::Group(_) | Drag::Geometry(_))
        ) {
            self.sync_links();
        }
    }

    fn cancel_drag(&mut self) {
        let transformed = matches!(
            self.drag,
            Some(Drag::Annotation(..) | Drag::Group(_) | Drag::Geometry(_))
        );
        match self.drag.take() {
            Some(Drag::Geometry(d)) => self.finish_geometry(d, true),
            Some(Drag::Move(r, _) | Drag::Resize(r, ..)) => self.selected = Some(r),
            Some(Drag::Group(group)) => self.group_angle = group.restore(&mut self.edits),
            Some(Drag::TextStroke(_, before, selected)) => {
                self.type_style.stroke_width = before;
                if let Some(text) = &mut self.text {
                    text.type_style.stroke_width = before
                } else if let Some((i, m)) = selected {
                    self.edits[i] = Edit::Mark(m)
                }
            }
            Some(Drag::PatinaSize(_, before)) => self.patina.size = before,
            Some(Drag::Watermark(_, _, before)) => {
                self.watermark.style = before;
                self.restore_watermark();
            }
            Some(Drag::Annotation(i, before, ..) | Drag::Width(_, Some((i, before)))) => {
                self.edits[i] = Edit::Mark(before)
            }
            _ => (),
        }
        if transformed {
            self.sync_links();
        }
    }

    fn finish(&mut self, button: Option<Tool>) -> Option<Output> {
        let drag = self.drag.take()?;
        if matches!(
            &drag,
            Drag::Width(..) | Drag::Watermark(Tool::Watermark, ..)
        ) {
            self.remember_width();
        }
        match drag {
            Drag::Crop(a, b, moved) => {
                let target = if moved {
                    Region::between(a, b)
                } else {
                    let (x, y) = (hit_pixel(b.0), hit_pixel(b.1));
                    self.hover.filter(|r| {
                        (r.x..r.x + r.w).contains(&(x as u32))
                            && (r.y..r.y + r.h).contains(&(y as u32))
                    })
                };
                if let Some(r) = target.filter(|r| {
                    self.file || self.demo || (r.w >= MIN_CAPTURE && r.h >= MIN_CAPTURE)
                }) {
                    let pin = self.control && self.selected.is_none() && self.primary == Tool::Copy;
                    self.select(r);
                    if pin {
                        return self.command(Tool::Pin);
                    }
                } else {
                    self.last_click = None;
                    self.hover = None;
                    self.hover_point = None;
                }
            }
            Drag::Resize(r, ..) | Drag::Move(r, _) => {
                if self.selected != Some(r) {
                    if self.edits.len() < MAX_EDITS {
                        self.record(Edit::Crop(Some(r)));
                    } else {
                        self.selected = Some(r);
                    }
                }
            }
            Drag::Draw(mark, _) if mark.tool.filter() && !mark.valid_filter() => (),
            Drag::Draw(mark, budget) if self.starts_arrow_path(&mark) => {
                self.last_click = None;
                self.geometry.arrow = trace::Trace::arrow(mark, budget);
            }
            Drag::Draw(mark, _) => self.finish_shape(mark),
            Drag::Geometry(d) => self.finish_geometry(d, false),
            Drag::Radius(..) => self.selection_dirty = true,
            Drag::Marquee(a, b, scale) => self.marquee(a, b, scale),
            Drag::Group(group) => self.commit_group(group),
            Drag::Watermark(_, _, before) => self.record_watermark(before),
            Drag::Annotation(i, before, at, Some(k)) if before.has_bends() => {
                self.finish_bend(i, before, at, k)
            }
            Drag::TextStroke(_, _, Some((i, before)))
            | Drag::Annotation(i, before, ..)
            | Drag::Width(_, Some((i, before))) => self.change(i, before),
            Drag::Button(t) if button == Some(t) => {
                use Tool::*;
                if self.form_press
                    && let Some(next) = self.select_form(t)
                {
                    return self.command(next);
                }
                let next = match t {
                    Blur if self.tool == Blur => Mosaic,
                    Mosaic if self.main_press && self.mosaic_pick != Mosaic => self.mosaic_pick,
                    Mosaic if self.mosaic_blur => Blur,
                    Arrow if self.main_press => self.arrow_pick,
                    Ellipse | Polygon | Star | Marker | DoubleArrow if t == self.tool => t.slot(),
                    _ => t,
                };
                return self.command(next);
            }
            _ => (),
        }
        None
    }

    fn highlight(&mut self, ui: &mut Ui<'_>, view: View, pos: Point) {
        if self.lookup == CaptureLookup::Manual || self.file || self.selected.is_some() {
            return;
        }
        // A click can start before the worker has found the button. Drain
        // refinements at the press point until it becomes a manual drag.
        let (pos, scroll) = match &self.drag {
            None => (pos, ui.input().scroll),
            Some(Drag::Crop(_, _, false)) if self.picker.active() => {
                (self.hover_point.unwrap_or(pos), 0.)
            }
            _ => return,
        };
        if self.hover_point == Some(pos) && scroll == 0. && !self.picker.active() {
            return;
        }
        self.hover_point = Some(pos);
        let at = view.pixel(pos);
        let (ox, oy) = self.origin;
        let full = self.full();
        let local =
            |x: i32, y: i32| full.clamp((x.saturating_sub(ox) as f32, y.saturating_sub(oy) as f32));
        let point = (
            ox.saturating_add(hit_pixel(at.0)),
            oy.saturating_add(hit_pixel(at.1)),
        );
        let target = match self.lookup {
            // Use the entire frozen window, even if it straddles displays.
            // Empty desktop has no window to select. Never start the worker.
            CaptureLookup::Window => capture::window_hit(point.0, point.1).map(|w| w.frame),
            CaptureLookup::Elements => self.picker.pick(ui, point, scroll),
            CaptureLookup::Manual => None,
        };
        self.hover = target.and_then(|(l, t, r, b)| Region::between(local(l, t), local(r, b)));
    }
    // Like WinCap's drag path, sample the current physical cursor, not a
    // possibly stale queued WM_MOUSEMOVE. Preserve the actual button events.
    fn pointer(&self, ui: &Ui<'_>, view: View) -> Option<Point> {
        let input = ui.input();
        if !self.file && self.mounted != 0 {
            let tracking = input.down
                && !input.pressed
                && !input.released
                && !input.touch
                && !input.cancel
                && self.tracking_drag();
            // Inside the live aperture Windows sends mouse moves directly to
            // the target. CPUI can still report the last point on the toolbar.
            let live_desktop = (self.scroll.as_ref().is_some_and(|s| s.active())
                || self.video_desktop_open())
                && !input.pressed
                && !input.released;
            if !tracking && !live_desktop && !self.dock.through && input.pointer.is_some() {
                return input.pointer;
            }
            // F1 can also open the window before the first mouse message.
            #[cfg(windows)]
            let cursor = {
                use windows_sys::Win32::{
                    Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos,
                };
                let mut cursor = POINT::default();
                (unsafe { GetCursorPos(&mut cursor) } != 0).then_some((cursor.x, cursor.y))
            };
            #[cfg(unix)]
            let cursor = crate::desktop::pointer();
            if let Some((x, y)) = cursor {
                let local = view.screen(((x - self.origin.0) as f32, (y - self.origin.1) as f32));
                return (tracking || inside(view.bounds, local)).then_some(local);
            }
        }
        input.pointer
    }

    fn tracking_drag(&self) -> bool {
        !matches!(self.drag, None | Some(Drag::Button(_)))
    }

    fn handle(
        &mut self,
        ui: &mut Ui<'_>,
        view: View,
        bar: &Toolbar,
        pointer: Option<Point>,
    ) -> Option<Output> {
        let now = Instant::now();
        if let Some(deadline) = self.copied_until {
            if deadline <= now {
                self.copied_until = None;
                if self.exit_after_copy {
                    return Some(Output::Cancel);
                }
            } else {
                ui.request_repaint_after(deadline - now);
                if self.exit_after_copy {
                    return None;
                }
            }
        }
        if self.group_input(ui, bar, pointer) || self.picker_input(ui, view, bar, pointer) {
            return None;
        }
        // The fullscreen capture already samples the desktop cursor. An
        // embedded editor needs the origin and scale of its own client.
        let pointer = if self.tracking_drag() && (self.file || self.embedded || self.pin.is_some())
        {
            motion::live(ui).or(pointer)
        } else {
            pointer
        };
        if self.arrow_path_input(ui, view, bar, pointer) {
            return None;
        }
        let input = ui.input();
        let hit = pointer.and_then(|pt| bar.hit(pt));
        let key = |key| input.keys.contains(&key);
        self.shift = input.shift;
        self.control = input.command;
        if self.watermark.focused() && (key(Key::Copy) || key(Key::Cut)) {
            self.copy_error = self
                .watermark
                .copy_selection(ui, key(Key::Cut))
                .err()
                .map(|e| format!("{} · {}", tr("操作失败"), tr(&e.to_string())));
            return None;
        }
        if self.type_input(ui, hit, bar, pointer) {
            return None;
        }
        if self.typography.selecting {
            if let Some(pos) = pointer
                && input.down
            {
                self.click_text(view, pos, true);
            }
            self.typography.selecting = input.down && !input.cancel && !input.released;
            if !input.pressed {
                return None;
            }
        }
        if self.watermark_input(input) {
            ui.set_cursor(CursorIcon::Text);
            return None;
        }
        if self.number_input(input) {
            if self.number.is_some() {
                ui.set_cursor(CursorIcon::Text);
            }
            return None;
        }
        if let Some(pos) = pointer {
            self.pending_motion(pos, view);
        }
        if key(Key::Escape) || input.secondary {
            if self.dismiss_geometry() {
                return None;
            }
            if self.watermark.popup.take().is_some() || std::mem::take(&mut self.patina.popup) {
                return None;
            }
            if self.text.is_some() {
                self.commit_text();
                return None;
            }
            if self.palette {
                self.close_picker();
                return None;
            }
            if input.secondary && self.video_locked() && self.tool == Tool::Move {
                return None;
            }
            if input.secondary {
                return self.back(pointer.is_some_and(|p| bar.contains(p)));
            }
            if self.demo {
                if self.dock.through {
                    self.demo_through();
                    return None;
                }
                return self.command(Tool::Cancel);
            }
            return Some(Output::Cancel);
        }
        if input.cancel || (!input.down && !input.pressed && !input.released) {
            self.cancel_drag();
        }
        let next_picker = if !self.demo && matches!(self.drag, None | Some(Drag::Button(_))) {
            let slot = pointer.and_then(|p| bar.picker_at(p));
            if slot != self.dismiss_picker {
                self.dismiss_picker = None;
            }
            slot.filter(|s| Some(*s) != self.dismiss_picker)
        } else {
            None
        };
        let next_picker = if matches!(self.drag, None | Some(Drag::Button(_)))
            && pointer.is_some_and(|p| bar.over_ocr(p))
        {
            Some(Tool::Ocr)
        } else {
            next_picker
        };
        let previous = if self.ocr_menu {
            Some(Tool::Ocr)
        } else {
            self.tool_picker
        };
        let wait = previous.is_some()
            && next_picker.is_none()
            && !input.pressed
            && self.drag.is_none()
            && hit.is_none()
            && !pointer.is_some_and(|p| inside(bar.panel, p));
        let picked = if wait {
            let at = *self
                .picker_until
                .get_or_insert(now + Duration::from_millis(120));
            if at > now {
                ui.request_repaint_after(at - now);
                previous
            } else {
                None
            }
        } else {
            self.picker_until = None;
            next_picker
        };
        let input = ui.input();
        let key = |key| input.keys.contains(&key);
        self.ocr_menu = picked == Some(Tool::Ocr);
        self.tool_picker = picked.filter(|t| *t != Tool::Ocr);
        if self.primary == Tool::Long
            && self.scroll.is_none()
            && self.selected.is_some()
            && self.drag.is_none()
        {
            if key(Key::Space) {
                return self.command(Tool::Scroll);
            }
            if let Some(delta) = self.scroll_wheel.delta
                && pointer.is_some_and(|pt| {
                    !bar.contains(pt) && inside(view.rect(self.selected.unwrap()), pt)
                })
            {
                self.begin_scroll(false, Some(delta));
                ui.request_repaint();
                return None;
            }
        }
        // Long capture owns the wheel. The normal selector nudges the
        // crop when scrolling just outside its edges.
        if self.primary != Tool::Long
            && !self.embedded
            && self.text.is_none()
            && self.number.is_none()
            && self.drag.is_none()
            && !input.down
            && !input.command
            && input.scroll != 0.
            && !self.lens_wheel_active()
            && let (Some(pos), Some(area)) = (pointer, self.selected)
            && !bar.contains(pos)
            && self.info.get().is_none_or(|b| b.hit(pos).is_none())
        {
            self.wheel(view, area, pos, input.scroll.signum());
            ui.request_repaint();
            return None;
        }
        if !self.demo && input.down && matches!(self.drag, Some(Drag::Move(..) | Drag::Resize(..)))
        {
            let mut delta = stroke::adjustment(input, true);
            if self.primary != Tool::Long && input.scroll != 0. {
                let d = input.scroll.signum();
                match self.drag {
                    Some(Drag::Resize(_, dx, dy, _)) => {
                        if dx != 0 {
                            delta.0 += d
                        }
                        if dy != 0 {
                            delta.1 += d
                        }
                    }
                    _ => delta.1 += d,
                }
            }
            if let Some(Drag::Move(_, p) | Drag::Resize(_, _, _, p)) = &mut self.drag {
                p.0 -= delta.0;
                p.1 -= delta.1;
            }
        }
        if self.text.is_some() {
            self.edit_text(ui);
        } else {
            let copying = key(Key::Copy) || input.shortcuts.contains(&cpui::Shortcut::command('c'));
            if !self.file
                && (self.selected.is_none()
                    || matches!(self.drag, Some(Drag::Crop(..) | Drag::Resize(..))))
            {
                if key(Key::Tab) {
                    self.rgb = !self.rgb;
                }
                if copying && let Some(at) = pointer {
                    let text = selection::color_text(self, view, at);
                    match super::history::copy_text(ui, &text) {
                        Ok(()) => {
                            self.exit_after_copy = self.drag.is_none();
                            let delay = Duration::from_millis(if self.exit_after_copy {
                                100
                            } else {
                                1500
                            });
                            self.copied_until = Some(now + delay);
                            ui.request_repaint_after(delay);
                        }
                        Err(e) => {
                            self.copy_error =
                                Some(format!("{} · {}", tr("操作失败"), tr(&e.to_string())))
                        }
                    }
                    return None;
                }
            }
            if self.drag.is_none() {
                if !self.demo
                    && !self.file
                    && self.focused.is_empty()
                    && self.scroll.is_none()
                    && !self.video_locked()
                    && stroke::letter(input, 'r')
                    && let Some(r) = self.previous_rect
                {
                    self.preselect(r);
                    return None;
                }
                if key(Key::Enter) {
                    // Hovering a window is only a preview. Neither Enter nor
                    // a stray release should export an unconfirmed desktop.
                    return if self.selected.is_some() && !self.demo {
                        self.command(self.primary)
                    } else {
                        None
                    };
                }
                if key(Key::Undo) {
                    self.command(Tool::Undo);
                } else if key(Key::Redo) {
                    self.undo(true);
                } else if key(Key::Delete) || key(Key::Backspace) {
                    self.delete_focused();
                } else if key(Key::Cut) || input.shortcuts.contains(&cpui::Shortcut::command('x')) {
                    self.clear_annotations();
                } else if key(Key::SelectAll)
                    && !self.demo
                    && !self.video_locked()
                    && self.scroll.is_none()
                {
                    self.command(Tool::Full);
                } else if copying {
                    if !self.copy_selected() {
                        return self.command(Tool::Copy);
                    }
                } else if input.shortcuts.contains(&cpui::Shortcut::command('v')) {
                    self.paste_selected();
                } else if input.shortcuts.contains(&cpui::Shortcut::command('s')) {
                    return self.command(Tool::Save);
                } else if self.selected.is_some()
                    && key(Key::Tab)
                    && let Some(tool) = bar.cycle(self.tool)
                {
                    self.command(tool);
                } else if self.selected.is_some()
                    && let Some(tool) = Tool::shortcut(input)
                    && bar.available(tool)
                {
                    // Number-row shortcuts name a specific bubble entry. For
                    // example, 7 while using a watermark must select Mosaic.
                    let same = match tool {
                        Tool::Mosaic => matches!(self.tool, Tool::Mosaic | Tool::Blur),
                        Tool::Arrow => matches!(self.tool, Tool::Arrow | Tool::DoubleArrow),
                        _ => self.tool == tool || self.tool.slot() == tool,
                    };
                    let toggle = same && (tool.annotation() || tool == Tool::Eraser);
                    return self.command(if toggle {
                        Tool::Move
                    } else if tool == Tool::Mosaic && self.mosaic_blur {
                        Tool::Blur
                    } else {
                        tool
                    });
                }
                let delta = stroke::adjustment(input, false);
                if delta != (0., 0.) {
                    if let Some(r) = self.selected {
                        if !self.focused.is_empty()
                            || (!self.demo
                                && !self.video_locked()
                                && self.scroll.is_none()
                                && self.marks().next().is_none())
                        {
                            self.nudge(delta, r);
                        }
                    } else if !input.down && !self.file && !self.demo && !self.palette {
                        self.nudge_pointer(delta);
                    }
                }
            }
        }
        if let Some(pos) = pointer {
            if input.pressed {
                self.copy_error = None;
                let initial = self.selected.is_none() && self.hover.is_some() && !self.file;
                let point = view.pixel(pos);
                if (initial
                    || self.tool == Tool::Move
                    || (self.tool.annotation() && self.tool != Tool::Text))
                    && !self.demo
                    && !self.file
                    && !self.control
                    && !self.shift
                    && self.focused.is_empty()
                    && self.info.get().and_then(|b| b.hit(pos)).is_none()
                    && !bar.contains(pos)
                    && (initial || self.selected.is_some_and(|r| inside(view.rect(r), pos)))
                    && self.edge(view, pos).is_none()
                {
                    let previous = self.last_click.take().filter(|(then, prev, _)| {
                        !initial && double_press(now.duration_since(*then), *prev, point)
                    });
                    // A first click with Pen or Number active already created
                    // a point. Remove only that provisional mark on a blank
                    // double-click, leaving prior annotations untouched.
                    if let Some((_, prev, count)) = previous
                        && self.edits.len() == count + 1
                        && let Some(Edit::Mark(m)) = self.edits.last()
                        && m.tool == self.tool
                        && m.points.first() == Some(&prev)
                    {
                        self.edits.pop();
                    }
                    let blank = !self.marks().any(|m| m.touches(point, 5. / view.scale.0));
                    if previous.is_some() && blank {
                        return self.command(self.primary);
                    }
                    self.last_click = blank.then_some((now, point, self.edits.len()));
                } else {
                    self.last_click = None;
                }
                self.begin(view, bar, pos);
            }
            if input.down || input.released {
                self.stroke_motion(ui, view, pos);
            }
        }
        if input.released {
            ui.request_repaint();
            let moving = matches!(self.drag, Some(Drag::Toolbar(_)));
            let result = self.finish(hit);
            if moving {
                self.settle_toolbar(ui.window_size());
            }
            return result;
        }
        // Schedule the next display frame while motion continues. A resting
        // pointer lets CPUI sleep until the next movement or modifier event.
        if input.down && self.tracking_drag() && (input.pressed || pointer != self.last_motion) {
            self.last_motion = pointer;
            ui.request_repaint();
        }
        ui.set_cursor(self.canvas_cursor(view, pointer, hit));
        None
    }

    fn canvas_cursor(&self, view: View, pointer: Option<Point>, hit: Option<Tool>) -> CursorIcon {
        let cursor = match (&self.drag, hit) {
            (Some(Drag::Toolbar(_)), _) => CursorIcon::Grabbing,
            (Some(Drag::Erase(_)), _) => CursorIcon::Pointer,
            (None, Some(Tool::Grip)) => CursorIcon::Grab,
            (Some(Drag::Crop(..)), _) if !self.file => CursorIcon::Default,
            (Some(Drag::Crop(..)), _) => CursorIcon::Crosshair,
            (Some(Drag::Resize(_, 0, _, _)), _) => CursorIcon::ResizeVertical,
            (Some(Drag::Resize(_, _, 0, _)), _) => CursorIcon::ResizeHorizontal,
            (Some(Drag::Resize(_, a, b, _)), _) if a == b => CursorIcon::ResizeNwse,
            (Some(Drag::Resize(..)), _) => CursorIcon::ResizeNesw,
            (Some(Drag::Move(..) | Drag::Annotation(..) | Drag::Group(_)), _) => CursorIcon::Move,
            (Some(Drag::Marquee(..)), _) => CursorIcon::Default,
            (None, Some(Tool::WatermarkText)) => CursorIcon::Text,
            (None, Some(_)) => CursorIcon::Pointer,
            (None, None)
                if matches!(
                    pointer.and_then(|at| self.info.get()?.hit(at)),
                    Some(selection::InfoAction::Number(_))
                ) =>
            {
                CursorIcon::Text
            }
            (None, None) if pointer.and_then(|at| self.info.get()?.hit(at)).is_some() => {
                CursorIcon::Pointer
            }

            _ => match pointer.and_then(|pt| self.edge(view, pt)) {
                Some((0, _)) => CursorIcon::ResizeVertical,
                Some((_, 0)) => CursorIcon::ResizeHorizontal,
                Some((a, b)) if a == b => CursorIcon::ResizeNwse,
                Some(_) => CursorIcon::ResizeNesw,
                None if self.tool == Tool::Eraser => CursorIcon::Pointer,
                None if self.demo && self.tool == Tool::Move && self.focused.is_empty() => {
                    CursorIcon::Default
                }
                // The lens has its own pixel target. Only switch the normal
                // arrow to a move cursor once a selection drag has begun.
                None if self.tool == Tool::Crop && !self.file => CursorIcon::Default,
                None if self.tool == Tool::Move => {
                    let at = pointer
                        .filter(|&p| self.selected.is_some_and(|r| inside(view.rect(r), p)))
                        .map(|p| view.pixel(p));
                    if at.is_some_and(|p| self.in_group(p)) {
                        CursorIcon::Move
                    } else if at
                        .is_some_and(|p| self.marks().any(|m| m.touches(p, 5. / view.scale.0)))
                    {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    }
                }
                None if self.tool == Tool::Text => CursorIcon::Text,
                None => CursorIcon::Crosshair,
            },
        };
        if self.drag.is_none() && hit.is_none() {
            pointer
                .and_then(|p| self.group_cursor(view, p))
                .unwrap_or(cursor)
        } else {
            cursor
        }
    }

    #[cfg(windows)]
    fn position(&mut self, ui: &mut Ui<'_>) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_TOPMOST, SWP_NOACTIVATE, SetWindowPos,
        };
        if self.file {
            return;
        }
        let Some(hwnd) = super::window_hwnd(ui) else {
            return;
        };
        if self.mounted == hwnd as usize {
            return;
        }
        if self.live {
            self.live = capture::exclude_overlay(hwnd);
        }
        // CPUI creates this window hidden and reveals it after presenting. Showing it
        // inside ui() would flash an empty or incorrectly scaled first frame.
        use windows_sys::Win32::Graphics::Dwm::{
            DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute,
        };
        let off = 1i32;
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED as _,
                (&raw const off).cast(),
                size_of::<i32>() as _,
            )
        };
        let (w, h) = self.source.size();
        // Xoop enters per-monitor DPI awareness at startup. The physical
        // origin can be negative even though all client coordinates are positive.
        if unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                self.origin.0,
                self.origin.1,
                w as i32,
                h as i32,
                SWP_NOACTIVATE,
            )
        } != 0
        {
            self.mounted = hwnd as usize;
            self.scroll_wheel.attach(hwnd as usize);
            ui.request_repaint();
        }
    }

    pub(super) fn selected_bounds(&self, size: (f32, f32)) -> Option<Rect> {
        let region = self.selected?;
        let height = if self.file {
            Toolbar::new(self, size).panel.h
        } else {
            0.
        };
        Some(View::new(size, self.full(), self.file, height).rect(region))
    }

    // Only the inline translation result owns a target-language field.
    pub(super) fn translate_control(&self, size: Point) -> Option<TranslateAnchor> {
        self.language_widths?;
        Toolbar::new(self, size).translate_control(self, size)
    }

    #[cfg(test)]
    pub(super) fn translate_anchor(&self, size: Point) -> Option<Rect> {
        Toolbar::new(self, size).rect(Tool::Translate)
    }
    pub(super) fn active_toolbar(&self, size: (f32, f32)) -> Rect {
        Toolbar::new(self, size).bounds()
    }

    pub(super) fn editing_tool(&self) -> bool {
        self.tool != Tool::Move || matches!(self.primary, Tool::Long | Tool::Record)
    }

    pub(super) fn over_toolbar(&self, size: Point, point: Point) -> bool {
        Toolbar::new(self, size).contains(point)
    }

    pub(super) fn redraw_toolbar(&self, ui: &mut Ui<'_>, pointer: Option<Point>) {
        Toolbar::new(self, ui.window_size()).paint(ui, self, pointer, true);
    }

    pub(super) fn is_selecting(&self) -> bool {
        self.drag.is_some()
    }

    pub(super) fn ui(&mut self, ui: &mut Ui<'_>) -> Option<Output> {
        #[cfg(unix)]
        if ui.input().scroll != 0. {
            crate::desktop::presenter::overlay_wheel(if ui.input().scroll < 0. {
                120
            } else {
                -120
            });
        }
        self.language_widths = None;
        self.ui_with_input(ui, InputOwner::Editor)
    }

    pub(super) fn ui_in_reader(&mut self, ui: &mut Ui<'_>, toolbar: bool) -> Option<Output> {
        self.ui_with_input(
            ui,
            if toolbar {
                InputOwner::ReaderToolbar
            } else {
                InputOwner::Reader
            },
        )
    }

    fn ui_with_input(&mut self, ui: &mut Ui<'_>, owner: InputOwner) -> Option<Output> {
        self.picker_lens = None;
        #[cfg(windows)]
        let _pass = self.bar_host.pass();
        let interactive = matches!(owner, InputOwner::Editor | InputOwner::ReaderToolbar);
        let reading = matches!(owner, InputOwner::Reader | InputOwner::ReaderToolbar);
        self.position(ui);
        self.scroll_wheel.frame(ui.input().scroll);
        if !interactive {
            self.ocr_menu = false;
            self.tool_picker = None;
        }
        if self.mounted != 0 && !self.file {
            let size = ui.window_size();
            if size.0 >= 1. && size.1 >= 1. && self.dock.last_size != Some(size) {
                let view = View::new(size, self.full(), false, 0.);
                self.dock.screens = dock::native::screens(self.origin, view.scale);
                self.dock.last_size = Some(size);
            }
            if self.has_session() {
                #[cfg(windows)]
                self.dock
                    .keys
                    .attach(self.mounted, ui.waker(), &self.dock.shortcuts);
                let keys = std::mem::take(&mut self.dock.queued);
                #[cfg(windows)]
                let keys = keys | self.dock.keys.take();
                if keys != 0 {
                    self.dispatch_demo_keys(ui, keys);
                }
            } else {
                #[cfg(windows)]
                self.dock.keys.detach();
                self.dock.queued = 0;
            }
        }
        if self.scroll.is_some() {
            return self.scroll_ui(ui);
        }
        let selecting_background = interactive && self.demo && self.background_ui(ui);
        let size = ui.window_size();
        self.apply_demo_edge(size);
        if size.0 < 1. || size.1 < 1. {
            return None;
        }
        // A drag owns the pointer until release. Skip building hidden hit targets.
        let bar = if interactive
            && self.primary != Tool::Record
            && !self.file
            && !ui.input().pressed
            && matches!(
                self.drag,
                Some(
                    Drag::Toolbar(_)
                        | Drag::Draw(..)
                        | Drag::Erase(..)
                        | Drag::Marquee(..)
                        | Drag::Annotation(..)
                        | Drag::Group(..)
                )
            ) {
            Toolbar::default()
        } else {
            Toolbar::new(self, size)
        };
        let view = View::new(size, self.full(), self.file, bar.panel.h);
        let pointer = interactive.then(|| self.pointer(ui, view)).flatten();
        if let Some(pos) = pointer {
            self.highlight(ui, view, pos);
        }
        let passing = self.demo && self.update_dock(ui, &bar, pointer);
        let media_blocked = if self.primary == Tool::Record && self.selected.is_some() {
            self.video_input(ui, &bar, pointer)
        } else {
            (self.demo || self.media.confirm) && self.media_input(ui, &bar, pointer)
        };
        if self.media.exit {
            return Some(Output::Cancel);
        }
        if self.primary == Tool::Record && self.media.finalizing() {
            self.dismiss_video_controls(ui, view);
            return None;
        }
        let inspect = !self.media.confirm
            && self.auto_qr
            && !self.demo
            && !matches!(self.primary, Tool::Long | Tool::Record)
            && matches!(self.drag, None | Some(Drag::Toolbar(_)))
            && self.tool == Tool::Move
            && self.text.is_none()
            && self.number.is_none()
            && self.focused.is_empty()
            && !self.watermark.focused();
        let inspect =
            inspect && self.marks().next().is_none() && self.watermark.style.text.is_empty();
        self.scan.poll(ui, &self.source, self.selected, inspect);
        let qr = if interactive && !media_blocked && self.drag.is_none() && !self.palette {
            self.qr_input(ui, view, &bar, pointer)
        } else {
            None
        };
        if let Some(Some(output)) = qr {
            return Some(output);
        }
        let qr_handled = qr.is_some();
        let initial = interactive.then(|| self.initial_stroke(ui, view)).flatten();
        if interactive
            && !qr_handled
            && !selecting_background
            && !media_blocked
            && !passing
            && let Some(output) = initial.unwrap_or_else(|| self.handle(ui, view, &bar, pointer))
        {
            match output {
                Output::Qr(pixels) if !reading => self.scan_selection(ui, pixels),
                other => return Some(other),
            }
        }
        if self.scroll.is_some() {
            ui.request_repaint();
            return self.paint_scroll_frame(ui);
        }
        if self.backdrop.pick {
            ui.request_repaint();
        }
        let bar = if interactive
            && !matches!(
                self.drag,
                Some(
                    Drag::Draw(..)
                        | Drag::Erase(..)
                        | Drag::Marquee(..)
                        | Drag::Annotation(..)
                        | Drag::Group(..)
                )
            ) {
            Toolbar::new(self, size)
        } else {
            bar
        };
        if self.primary == Tool::Record && !self.file {
            self.sync_video_input(ui, view, &bar, pointer);
        }
        #[cfg(target_os = "linux")]
        if self.primary != Tool::Record {
            self.reset_recording_input();
        }
        let (w, h) = size;
        ui.container(Style::stack().fill()).children(|ui| {
            if self.file {
                ui.canvas(w, h)
                    .paint(|p| p.rect(Rect::new(0., 0., w, h), Color::hex(0x0d0f14)));
            }
            let r = view.bounds;
            if self.demo && self.paint_background(ui, view) {
                // A whiteboard or slide supplies its own backing layer.
            } else if self.live
                || self.live_video()
                || (self.primary == Tool::Long && self.selected.is_some() && !self.file)
            {
                // Never replay captured pixels onto the live desktop. Give
                // Win32 just enough alpha for the controls that accept input.
                if cfg!(windows) || self.primary == Tool::Long {
                    ui.canvas(w, h).paint(|p| {
                        let hit = Color::hex(0).alpha(1. / 255.);
                        #[cfg(windows)]
                        if self.video_desktop_open() {
                            for control in self.video_controls(view, &bar) {
                                p.rect(control, hit);
                            }
                            return;
                        }
                        p.rect(r, hit);
                    });
                }
            } else {
                ui.container(Style::row().absolute().left(r.x).top(r.y).size(r.w, r.h))
                    .children(|ui| {
                        ui.image(&self.source).size(r.w, r.h);
                    });
            }
            #[cfg(windows)]
            let separate = self.video_surface_active();
            #[cfg(not(windows))]
            let separate = false;
            if separate {
                // Keep CPUI's input canvas for toolbar grabs and hover. Only
                // the passive window paints the marks and samples effects.
                ui.canvas(w, h).track_pointer().paint(|_| {});
                self.info.set(None);
            } else {
                self.paint_annotations(ui, view, interactive);
                if self.demo || self.primary == Tool::Record && self.selected.is_some() {
                    self.demo_fx(ui, view, pointer);
                }
            }
            let recording_video =
                cfg!(target_os = "linux") && self.primary == Tool::Record && self.media.recording();
            #[cfg(target_os = "linux")]
            {
                if recording_video && let Some(area) = self.selected {
                    // X11 captures the composited root. Keep the complete
                    // stroke outside the movie, including at fractional DPI.
                    let r = view.rect(area);
                    let scale = self.dock.screen(size, false, r).scale;
                    let extra = 2. * scale + view.scale.0.max(view.scale.1);
                    selection::border(
                        ui,
                        r.inset(-extra, -extra),
                        false,
                        0.,
                        false,
                        scale,
                        self.capture_border,
                    );
                    self.info.set(None);
                }
                self.paint_recording_keys(ui, view);
            }
            if !separate && !recording_video && (!self.demo || self.current() != Some(self.full()))
            {
                selection::draw(ui, self, view, pointer, bar.bounds());
                if self.primary == Tool::Long
                    && self.drag.is_none()
                    && let Some(area) = self.selected
                {
                    scroll::hint(ui, view.rect(area), "滚动鼠标滚轮或点击开始滚动");
                }
            }
            #[cfg(unix)]
            if let Some(label) = self.recording_preparation() {
                let area = self.selected.unwrap_or_else(|| self.full());
                scroll::hint(ui, view.rect(area), &label);
            }
            if self.copy_error.is_some() || (self.drag.is_none() && self.scan.visible()) {
                overlay(ui, Rect::new(0., 0., w, h), |p| {
                    if let Some(e) = &self.copy_error {
                        p.rounded(
                            Rect::new(8., 8., p.measure(Font::ui(14.), e) + 20., 32.),
                            8.,
                            Color::hex(0x921e20),
                        );
                        p.text(Font::ui(14.), (18., 15.), e, WHITE);
                    }
                    if self.drag.is_none() {
                        self.scan.draw(p, &self.dock, view, pointer);
                    }
                });
            }
            if matches!(
                self.drag,
                None | Some(
                    Drag::Button(_)
                        | Drag::Toolbar(_)
                        | Drag::Geometry(..)
                        | Drag::Width(..)
                        | Drag::TextStroke(..)
                        | Drag::Watermark(..)
                        | Drag::PatinaSize(..)
                        | Drag::Radius(..)
                )
            ) {
                if self.demo || self.media.confirm {
                    self.layout_media(ui, &bar);
                }
                #[cfg(target_os = "linux")]
                // X11 samples the composited root. Keep the controls usable
                // on hover but hide the whole strip, including its panel,
                // while recording the unobstructed desktop.
                let paint_bar = !((recording_video || self.demo && self.live)
                    && self.media.hide_toolbar()
                    && self.drag.is_none()
                    && (self.demo
                        || self.selected.is_some_and(|region| {
                            let overlap = bar.bounds().intersect(view.rect(region));
                            overlap.w > 0. && overlap.h > 0.
                        }))
                    && !pointer.is_some_and(|p| self.on_panel(p, size, &bar)));
                #[cfg(not(target_os = "linux"))]
                let paint_bar = true;
                if paint_bar {
                    bar.paint(ui, self, pointer, reading);
                    if self.demo && !self.dock.hidden && !self.dock.collapsed {
                        self.paint_board_panel(ui);
                    }
                    // The reader paints its confirmation after the OCR text layer.
                    if self.demo || self.media.confirm && !reading {
                        self.media_paint(ui, pointer);
                    }
                }
            }
            if interactive && !self.media.confirm && self.drag.is_none() {
                self.scan
                    .paint_card(ui, &self.dock, view, pointer, &self.appearance);
            }
        });
        None
    }

    fn paint_annotations(&mut self, ui: &mut Ui<'_>, view: View, interactive: bool) {
        let (w, h) = ui.window_size();
        let r = view.bounds;
        if self.tool == Tool::Patina && !self.live {
            self.preview_patina(ui, view);
        } else {
            self.watermark
                .preview(ui, self.full(), r, self.tool == Tool::Watermark);
        }
        let filtered = self.draw_filters(ui, view);
        ui.container(Style::row().absolute().left(0.).top(0.).size(w, h))
            .children(|ui| {
                let canvas = ui.canvas(w, h);
                let canvas = if interactive {
                    canvas.track_pointer()
                } else {
                    canvas.pointer_events_none()
                };
                let canvas = if interactive
                    && (self.tool == Tool::Text
                        || self.typography.serial.is_some()
                        || self.watermark.focused())
                {
                    canvas.ime()
                } else {
                    canvas
                };
                canvas.paint(|p| {
                    self.draw(p, view, filtered);
                });
            });
        self.draw_preview(ui, view);
    }

    fn draw(&self, p: &mut Painter<'_>, view: View, filtered: bool) {
        if !filtered {
            if self.tool != Tool::Patina || self.live {
                if self.show_cursor
                    && let Some((x, y, bmp)) = &self.cursor
                {
                    annotations::draw_cursor(
                        p,
                        view,
                        (*x - self.origin.0, *y - self.origin.1),
                        bmp,
                    );
                }
                self.draw_highlight(view, p);
                for mark in self.marks().filter(|m| m.tool != Tool::Highlight) {
                    mark.draw(view, p);
                }
            }
        }
        self.draw_selection(view, p);
        self.paint_geometry(view, p);
        self.draw_text_editor(view, p);
    }
}

// CPUI compares a canvas as a unit. Independent, passive canvases let the
// renderer restore only the parts of the frozen image that actually changed.
fn overlay(ui: &mut Ui<'_>, bounds: Rect, draw: impl FnOnce(&mut Painter<'_>)) {
    let Rect { x, y, w, h } = bounds;
    ui.container(Style::row().absolute().left(x).top(y).size(w, h))
        .children(|ui| {
            ui.canvas(w, h).pointer_events_none().paint(draw);
        });
}

fn inside(r: Rect, (x, y): Point) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

fn dot(p: &mut Painter<'_>, (x, y): Point, r: f32, c: Color) {
    p.rounded(Rect::new(x - r, y - r, 2. * r, 2. * r), r, c);
}

fn outline(p: &mut Painter<'_>, r: Rect, width: f32, c: Color) {
    let (a, b) = (r.x + r.w, r.y + r.h);
    for (from, to) in [
        ((r.x, r.y), (a, r.y)),
        ((a, r.y), (a, b)),
        ((a, b), (r.x, b)),
        ((r.x, b), (r.x, r.y)),
    ] {
        p.line(from, to, width, c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const BASE: Rgba<u8> = Rgba([40, 90, 150, 255]);
    fn board(action: Action) -> Board {
        Board::new(
            Shot {
                x: -2560,
                y: -240,
                rgba: RgbaImage::from_pixel(800, 600, BASE),
            },
            action,
            action == Action::Edit,
        )
        .unwrap()
    }

    fn drag(board: &mut Board, size: Point, from: Point, to: Point) {
        let bar = Toolbar::new(board, size);
        let view = View::new(size, board.full(), board.file, bar.panel.h);
        board.begin(view, &bar, from);
        board.motion(view, to);
        assert!(board.finish(None).is_none());
    }

    #[test]
    fn screenshot_uses_arrow_until_a_resize_move_or_annotation_needs_its_own_cursor() {
        let size = (800., 600.);
        for action in [
            Action::Capture,
            Action::Ocr,
            Action::Pin,
            Action::Long,
            Action::Video,
        ] {
            let mut b = board(action);
            let view = View::new(size, b.full(), false, 0.);
            let cursor = |b: &Board, p| b.canvas_cursor(view, Some(p), None);
            let from = (140., 130.);
            let to = (580., 340.);
            let mid = (320., 210.);
            assert_eq!(cursor(&b, from), CursorIcon::Default);
            b.begin(view, &Toolbar::new(&b, size), from);
            b.motion(view, to);
            assert_eq!(cursor(&b, to), CursorIcon::Default);
            b.finish(None);
            assert_eq!(cursor(&b, mid), CursorIcon::Default);
            assert_eq!(cursor(&b, (20., 60.)), CursorIcon::Default);
            assert_eq!(cursor(&b, from), CursorIcon::ResizeNwse);
            assert_eq!(cursor(&b, (140., 210.)), CursorIcon::ResizeHorizontal);
            b.begin(view, &Toolbar::new(&b, size), mid);
            assert_eq!(cursor(&b, mid), CursorIcon::Move);
            b.finish(None);
            if action == Action::Capture {
                b.command(Tool::Pen);
                assert_eq!(cursor(&b, mid), CursorIcon::Crosshair);
                drag(&mut b, size, (280., 210.), (390., 210.));
                b.command(Tool::Move);
                assert_eq!(cursor(&b, (420., 230.)), CursorIcon::Default);
                assert_eq!(cursor(&b, mid), CursorIcon::Pointer);
            }
        }
    }

    #[test]
    fn arrow_adjustment_uses_physical_pixels_and_wasd_requires_a_drag() {
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        ctx.input.push_key(Key::Left);
        assert_eq!(stroke::adjustment(&ctx.input, false), (-1., 0.));
        ctx.input.shift = true;
        assert_eq!(stroke::adjustment(&ctx.input, false), (-10., 0.));
        ctx.input.text.push('W');
        assert_eq!(stroke::adjustment(&ctx.input, false), (-10., 0.));
        assert_eq!(stroke::adjustment(&ctx.input, true), (-10., -10.));
    }

    #[test]
    fn reversed_selection_retains_negative_screen_origin_and_physical_dimensions() {
        for action in [Action::Video, Action::Long, Action::Ocr, Action::Pin] {
            let mut board = board(action);
            drag(&mut board, (400., 300.), (310., 180.), (40., 30.));
            let bounds = [-2480, -180, 540, 300];
            if matches!(action, Action::Long | Action::Video) {
                assert_eq!(board.screen_rect(), Some(bounds));
                if action == Action::Long {
                    assert!(board.command(Tool::ScrollEdit).is_none());
                    assert!(board.scroll_editing());
                    assert_eq!(board.screen_rect(), Some(bounds));
                    let pixels = board.scroll_image();
                    assert_eq!(pixels.dimensions(), (540, 300));
                    assert_eq!(*pixels.get_pixel(539, 299), BASE);
                }
                continue;
            }
            match (action, board.command(board.primary).unwrap()) {
                (Action::Ocr, Output::Ocr(pixels)) | (Action::Pin, Output::Pin(pixels)) => {
                    assert_eq!(pixels.dimensions(), (540, 300))
                }
                _ => panic!("unexpected action"),
            }
        }
    }

    #[test]
    fn cropped_whiteboard_exports_annotations_in_source_pixels_and_undo_restores_both() {
        let mut b = board(Action::Demo);
        b.tool = Tool::Pen;
        let size = (800., 600.);
        drag(&mut b, size, (100., 100.), (400., 100.));
        // The reference restores each tool's own color on activation.
        b.command(Tool::Box);
        b.command(Tool::Ink(2));
        drag(&mut b, size, (150., 140.), (290., 200.));
        b.command(Tool::Arrow);
        b.command(Tool::Ink(4));
        drag(&mut b, size, (100., 230.), (390., 230.));
        b.command(Tool::Crop);
        drag(&mut b, size, (76., 80.), (460., 260.));
        let Some(Output::Copy(pixels)) = b.command(b.primary) else {
            panic!()
        };
        assert_eq!(pixels.dimensions(), (384, 180));
        assert_eq!(pixels[(124, 20)], Rgba([255, 39, 44, 255]));
        assert_eq!(pixels[(124, 60)], Rgba([22, 119, 255, 255]));
        assert_eq!(pixels[(124, 90)], BASE);
        assert_eq!(pixels[(124, 150)], Rgba([15, 15, 15, 255]));
        b.command(Tool::Undo);
        assert_eq!(b.selected, Some(b.full()));
        b.command(Tool::Undo);
        let pixels = b.render(b.full());
        assert_eq!(pixels[(200, 230)], BASE);
        assert_eq!(pixels[(200, 100)], Rgba([255, 39, 44, 255]));
    }

    #[test]
    fn letterbox_ignores_outside_presses_and_original_alpha_survives_crop() {
        let original = RgbaImage::from_fn(160, 120, |x, y| Rgba([x as u8, y as u8, 17, 110]));
        let mut b = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: original,
            },
            Action::Edit,
            true,
        )
        .unwrap();
        let size = (950., 550.);
        drag(&mut b, size, (20., 200.), (320., 300.));
        assert!(b.edits.is_empty());
        let view = View::new(size, b.full(), true, Toolbar::new(&b, size).panel.h);
        b.command(Tool::Crop);
        drag(
            &mut b,
            size,
            view.screen((15., 10.)),
            view.screen((50., 50.)),
        );
        let Some(Output::Save(pixels)) = b.command(b.primary) else {
            panic!()
        };
        assert_eq!(pixels.dimensions(), (35, 40));
        assert_eq!(pixels[(34, 39)], Rgba([49, 49, 17, 110]));
    }

    #[test]
    fn language_field_only_appears_during_inline_translation() {
        let mut b = board(Action::Capture);
        let size = (800., 600.);
        assert!(b.translate_control(size).is_none());
        b.select(Region {
            x: 80,
            y: 60,
            w: 404,
            h: 192,
        });
        assert!(b.translate_control(size).is_none());
        b.language_widths = Some(LanguageWidths {
            field: 84.,
            menu: 136.,
        });
        let field = b.translate_control(size).unwrap();
        assert_eq!(Some(field.button), b.translate_anchor(size));
        b.dock.hidden = true;
        assert!(b.translate_control(size).is_none());
    }

    #[test]
    fn qr_button_submits_only_selected_pixels_in_capture_and_file_editor() {
        let size = (420., 460.);
        let has_qr = |b: &Board| {
            Toolbar::new(b, size)
                .buttons
                .iter()
                .any(|(t, _)| *t == Tool::Qr)
        };
        assert!(!has_qr(&board(Action::Capture)));
        for action in [Action::Capture, Action::Edit, Action::Video, Action::Long] {
            let mut b = board(action);
            b.select(Region {
                x: 80,
                y: 60,
                w: 404,
                h: 192,
            });
            if matches!(action, Action::Long | Action::Video) {
                assert!(!has_qr(&b));
                continue;
            }
            b.command(Tool::Pen);
            let bar = Toolbar::new(&b, size);
            let view = View::new(size, b.full(), b.file, bar.panel.h);
            drag(
                &mut b,
                size,
                view.screen((130., 120.)),
                view.screen((250., 120.)),
            );
            b.ocr_menu = true;
            let bar = Toolbar::new(&b, size);
            let (_, r) = bar.buttons.iter().find(|(t, _)| *t == Tool::Qr).unwrap();
            let pos = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            b.begin(view, &bar, pos);
            let Some(Output::Qr(pixels)) = b.finish(bar.hit(pos)) else {
                panic!()
            };
            assert_eq!(pixels.dimensions(), (404, 192));
            assert_eq!(pixels[(110, 60)], BASE);
            assert_eq!(pixels[(10, 10)], BASE);
            b.ocr_menu = true;
            let bar = Toolbar::new(&b, size);
            let r = bar.rect(Tool::Translate).unwrap();
            let pos = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            b.begin(view, &bar, pos);
            assert!(
                matches!(b.finish(bar.hit(pos)),Some(Output::InlineTranslate(p)) if p[(110,60)]==Rgba([255,39,44,255]))
            );
            assert_eq!(b.tool, Tool::Move);
            assert!(matches!(
                b.command(Tool::Translate),
                Some(Output::InlineTranslate(_))
            ));
            b.control = true;
            assert!(matches!(
                b.command(Tool::Translate),
                Some(Output::Translate(_))
            ));
        }
    }

    #[test]
    fn invalid_source_sizes_and_unbounded_pen_input_are_rejected_or_decimated() {
        for (x, w) in [(0, 0), (0, 32769), (i32::MAX, 1)] {
            let shot = Shot {
                x,
                y: 0,
                rgba: RgbaImage::new(w, 1),
            };
            assert!(Board::new(shot, Action::Edit, true).is_err());
        }
        let mut mark = Mark {
            style: Default::default(),
            type_style: Default::default(),
            highlight: Default::default(),
            angle: 0.,
            tool: Tool::Pen,
            color: COLORS[0],
            opacity: None,
            width: 3.,
            ticks: Vec::new(),
            seed: 0,
            points: vec![(0., 0.)],
            label: String::new(),
        };
        for x in 1..16000 {
            mark.extend((x as f32, 0.), MAX_VERTICES);
        }
        assert!(mark.points.len() <= 4096);
        assert_eq!(mark.points.first(), Some(&(0., 0.)));
        assert_eq!(mark.points.last(), Some(&(15999., 0.)));
    }

    #[test]
    fn palette_changes_pen_and_export_has_no_seam_between_raster_strips() {
        let size = (1600., 800.);
        let shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::from_pixel(1600, 800, BASE),
        };
        let mut b = Board::new(shot, Action::Fullscreen, false).unwrap();
        for tool in [Tool::Color, Tool::Ink(5)] {
            let bar = Toolbar::new(&b, size);
            let view = View::new(size, b.full(), false, bar.panel.h);
            let (_, r) = bar.buttons.iter().find(|(t, _)| *t == tool).unwrap();
            let pos = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            b.begin(view, &bar, pos);
            b.finish(bar.hit(pos));
        }
        assert!(!b.palette);
        drag(&mut b, size, (200., 80.), (200., 710.));
        drag(&mut b, size, (500., 210.), (500., 210.));
        let image = b.render(b.full());
        for at in [(200, 654), (200, 655), (200, 656), (500, 210)] {
            assert_eq!(image[at], Rgba([255; 4]));
        }
    }

    struct Harness(Board, Option<Output>);
    impl cpui::App for Harness {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if let Some(action) = self.0.ui(ui) {
                self.1 = Some(action);
            }
        }
    }

    #[test]
    fn closing_a_capture_only_exports_confirmed_still_selections() {
        let mut b = board(Action::Capture);
        b.hover = Some(b.full());
        assert!(b.closing_image().is_none());
        let selection = Region {
            x: 21,
            y: 29,
            w: 440,
            h: 330,
        };
        b.select(selection);
        assert_eq!(b.closing_image().unwrap().dimensions(), (440, 330));
        b.exit_after_copy = true;
        assert!(b.closing_image().is_none());
        for a in [Action::Long, Action::Video, Action::Demo, Action::Edit] {
            let mut other = board(a);
            other.select(selection);
            assert!(other.closing_image().is_none());
        }
    }

    #[test]
    fn annotation_confirmation_stays_on_the_board_until_explicitly_accepted() {
        let mut b = board(Action::Capture);
        b.select(b.full());
        b.confirm_cancel = true;
        assert!(matches!(b.command(Tool::Cancel), Some(Output::Cancel)));
        b.command(Tool::Box);
        drag(&mut b, (800., 600.), (130., 140.), (332., 290.));
        assert_eq!(b.marks().count(), 1);
        assert!(b.command(Tool::Cancel).is_none());
        let mut app = Harness(b, None);
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut view = cpui::Offscreen::new_transparent(800., 600., 1.).unwrap();
        ctx.frame(&mut view, &mut app);
        assert!(app.0.media.confirm && app.1.is_none());
        let bar = Toolbar::new(&app.0, (800., 600.));
        let close = bar.rect(Tool::Cancel).unwrap();
        let prompt = app.0.capture_prompt().unwrap();
        let x = close.x + close.w * 0.5;
        assert!(prompt.x <= x && x <= prompt.right());
        assert!(prompt.bottom() <= bar.panel.y || prompt.y >= bar.panel.bottom());
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut view, &mut app);
        assert!(!app.0.media.confirm && app.1.is_none());
        assert!(app.0.capture_prompt().is_none());
        assert_eq!(app.0.marks().count(), 1);
        app.0.toolbar = Some((0., 55.));
        assert!(app.0.command(Tool::Cancel).is_none());
        ctx.frame(&mut view, &mut app);
        assert!(
            app.0.capture_prompt().unwrap().y > Toolbar::new(&app.0, (800., 600.)).panel.bottom()
        );
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut view, &mut app);
        assert!(matches!(app.1, Some(Output::Cancel)));
    }

    #[test]
    fn demo_export_shortcuts_keep_the_canvas_available() {
        let mut app = Harness(board(Action::Demo), None);
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut view = cpui::Offscreen::new_transparent(800., 600., 1.).unwrap();
        ctx.frame(&mut view, &mut app);
        ctx.input.push_shortcut(cpui::Shortcut::command('s'));
        ctx.frame(&mut view, &mut app);
        assert!(matches!(app.1.take(),Some(Output::Save(ref img)) if img.dimensions()==(800,600)));
        ctx.input.push_key(Key::Copy);
        ctx.frame(&mut view, &mut app);
        assert!(matches!(app.1.take(),Some(Output::Copy(ref img)) if img.dimensions()==(800,600)));
        assert!(app.0.demo && !app.0.media.exit);
    }

    #[test]
    fn fractional_scale_hits_the_correct_side_of_a_shared_edge() {
        for dpi in [1.25, 1.5, 1.75, 2.25] {
            let view = View::new(
                (800. / dpi, 600. / dpi),
                Region {
                    x: 0,
                    y: 0,
                    w: 800,
                    h: 600,
                },
                false,
                0.,
            );
            for x in 1..800 {
                assert_eq!(hit_pixel(view.pixel((x as f32 / dpi, 0.)).0), x);
                assert_eq!(hit_pixel(view.pixel(((x as f32 - 0.1) / dpi, 0.)).0), x - 1);
            }
        }
    }

    #[test]
    fn window_only_selects_a_frozen_window_without_element_or_desktop_fallback() {
        let frame = capture::WindowHit {
            frame: (-2500, -180, -1840, 100),
            hwnd: 2,
            pid: 3,
        };
        capture::with_window_frames(vec![frame], || {
            let mut app = Harness(board(Action::Capture), None);
            let mut cfg = crate::desktop::ToolsConfig::default();
            cfg.toggle_element_lookup();
            app.0.configure_capture(&cfg);
            let mut ctx = cpui::Context::new(cpui::Theme::dark());
            let mut target = cpui::Offscreen::new(800., 600., 1.).unwrap();
            ctx.input.pointer = Some((50., 50.));
            ctx.frame(&mut target, &mut app);
            assert!(app.0.hover.is_none());
            ctx.input.pointer = Some((150., 120.));
            for scroll in [0., -60., 60.] {
                ctx.input.scroll = scroll;
                ctx.frame(&mut target, &mut app);
                assert_eq!(
                    app.0.hover,
                    Some(Region {
                        x: 60,
                        y: 60,
                        w: 660,
                        h: 280
                    })
                );
                assert!(!app.0.picker.active());
            }
            for down in [true, false] {
                ctx.input.pressed = down;
                ctx.input.down = down;
                ctx.input.released = !down;
                ctx.frame(&mut target, &mut app);
            }
            assert_eq!(app.0.screen_rect(), Some([-2500, -180, 660, 280]));
        });
    }

    #[test]
    fn disabling_element_lookup_clears_an_old_hit_but_keeps_manual_selection() {
        let mut app = Harness(board(Action::Capture), None);
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut target = cpui::Offscreen::new(800., 600., 1.).unwrap();
        app.0.hover = Some(app.0.full());
        app.0.hover_point = Some((150., 120.));
        ctx.input.pointer = app.0.hover_point;
        app.0.configure_capture(&crate::desktop::ToolsConfig {
            find_window: false,
            find_elements: false,
            ..Default::default()
        });
        for down in [true, false] {
            ctx.input.pressed = down;
            ctx.input.down = down;
            ctx.input.released = !down;
            ctx.frame(&mut target, &mut app);
        }
        assert!(app.0.hover.is_none() && app.0.selected.is_none());
        drag(&mut app.0, (800., 600.), (150., 120.), (300., 200.));
        assert_eq!(app.0.screen_rect(), Some([-2410, -120, 150, 80]));
    }

    #[test]
    fn magnified_source_has_no_seams_above_the_pointer_at_fractional_dpi() {
        let mut app = Harness(board(Action::Capture), None);
        app.0.lookup = CaptureLookup::Manual;
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut target = cpui::Offscreen::new(640., 480., 1.25).unwrap();
        ctx.input.pointer = Some((360., 320.));
        ctx.frame(&mut target, &mut app);
        // The lens sits above the pointer at y = 147.5 physical pixels.
        // Look along one column of samples, excluding the crosshair.
        let pixels = &target.snapshot().pixels;
        for y in (160..225).chain(231..296) {
            assert_eq!(pixels[y * 800 + 500], 0xff285a96, "lens seam on row {y}");
        }
    }

    #[test]
    fn moving_demo_panels_repaints_only_their_bounds_without_stale_pixels() {
        let size = (1280., 720.);
        for panel in [
            Tool::Whiteboard,
            Tool::Record,
            Tool::Snapshot,
            Tool::Laser,
            Tool::Pen,
        ] {
            let mut board = Board::new(
                Shot {
                    x: 0,
                    y: 0,
                    rgba: RgbaImage::new(1920, 1080),
                },
                Action::Demo,
                false,
            )
            .unwrap();
            board.live = true;
            board.configure_demo(&Default::default());
            board.command(panel);
            let grip = Toolbar::new(&board, size).rect(Tool::Grip).unwrap();
            let start = (grip.x + 12., grip.y + 13.);
            let mut app = Harness(board, None);
            let mut ctx = cpui::Context::new(cpui::Theme::light());
            let mut target = cpui::Offscreen::new_transparent(size.0, size.1, 1.5).unwrap();
            ctx.input.pointer = Some(start);
            ctx.frame(&mut target, &mut app);
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut target, &mut app);
            ctx.input.pressed = false;
            assert!(matches!(app.0.drag, Some(Drag::Toolbar(_))));
            for offset in [2., 7., 13., 20.] {
                ctx.input.pointer = Some((start.0 + offset, start.1 + offset * 1.5));
                let out = ctx.frame(&mut target, &mut app);
                let fraction = out.damaged / (size.0 * size.1);
                assert!(
                    fraction > 0. && fraction < 0.35,
                    "{panel:?} area {fraction:.3}"
                );
                let incremental = target.snapshot().pixels.to_vec();
                target.invalidate();
                ctx.frame(&mut target, &mut app);
                assert!(
                    incremental == target.snapshot().pixels,
                    "stale {panel:?} pixels after {offset}"
                );
            }
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(&mut target, &mut app);
            assert!(app.0.drag.is_none());
            assert_eq!(Toolbar::new(&app.0, size).panel.y, 12.);
        }
    }

    #[test]
    fn drag_updates_use_local_damage_and_match_a_fresh_frame() {
        let size = (1280., 720.);
        let scale = 1.25;
        for (gesture, radius) in [
            ("toolbar", 0),
            ("edge", 0),
            ("corner", 0),
            ("corner", 32),
            ("move", 0),
        ] {
            let mut board = Board::new(
                Shot {
                    x: -1600,
                    y: 0,
                    rgba: RgbaImage::from_pixel(1600, 900, BASE),
                },
                Action::Capture,
                false,
            )
            .unwrap();
            board.selection_style.radius = radius;
            board.preselect([-1375, 200, 720, 400]);
            let panel = Toolbar::new(&board, size).panel;
            let at = match gesture {
                "toolbar" => (panel.x + 18., panel.y + 20.),
                "edge" => (756., 320.),
                "corner" => (756., 480.),
                _ => (450., 310.),
            };
            let mut app = Harness(board, None);
            let mut ctx = cpui::Context::new(cpui::Theme::light());
            let mut target = cpui::Offscreen::new(size.0, size.1, scale).unwrap();
            ctx.input.pointer = Some(at);
            ctx.frame(&mut target, &mut app);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut target, &mut app);
            ctx.input.pressed = false;
            for step in [2., 9., 14., 31.] {
                ctx.input.pointer = Some((at.0 + step / scale, at.1 + 2. * step / scale));
                let out = ctx.frame(&mut target, &mut app);
                let fraction = out.damaged / (size.0 * size.1);
                assert!(
                    fraction > 0. && fraction < 0.60,
                    "drag {gesture}: {fraction:.3}"
                );
            }
            let r = app.0.selected.unwrap();
            match gesture {
                "toolbar" => {
                    let placed = Toolbar::new(&app.0, size).panel;
                    assert!((placed.x - panel.x - 31. / scale).abs() < 0.01);
                    assert!((placed.y - panel.y - 62. / scale).abs() < 0.01);
                }
                "edge" => assert_eq!((r.w, r.h), (751, 400)),
                "corner" => assert_eq!((r.w, r.h), (751, 462)),
                _ => assert_eq!((r.x, r.y), (256, 262)),
            }
            let incremental = target.snapshot().pixels.to_vec();
            target.invalidate();
            ctx.frame(&mut target, &mut app);
            let fresh = &target.snapshot().pixels;
            let mismatch = incremental
                .iter()
                .zip(fresh.iter())
                .position(|(a, b)| a != b);
            assert_eq!(
                mismatch, None,
                "stale pixels after drag {gesture}, radius {radius}"
            );
        }
    }

    #[test]
    fn move_resize_undo_and_redo_preserve_physical_pixels() {
        let mut b = board(Action::Capture);
        let size = (800., 600.);
        drag(&mut b, size, (100., 120.), (300., 220.));
        assert_eq!(b.tool, Tool::Move);
        drag(&mut b, size, (200., 170.), (360., 270.));
        let moved = Region {
            x: 260,
            y: 220,
            w: 200,
            h: 100,
        };
        assert_eq!(b.selected, Some(moved));
        b.ratio = Some(2.);
        drag(&mut b, size, (460., 270.), (540., 270.));
        let resized = Region {
            x: 260,
            y: 200,
            w: 280,
            h: 140,
        };
        assert_eq!(b.selected, Some(resized));
        b.undo(false);
        assert_eq!(b.selected, Some(moved));
        b.undo(true);
        assert_eq!(b.selected, Some(resized));
        let Some(Output::Pin(pixels)) = b.command(Tool::Pin) else {
            panic!()
        };
        assert_eq!(pixels.dimensions(), (280, 140));
        assert!(pixels.pixels().all(|pixel| *pixel == BASE));
    }

    #[test]
    fn erasing_a_shape_can_be_undone_and_replaced() {
        let size = (800., 600.);
        let mut b = board(Action::Capture);
        b.select(Region {
            x: 48,
            y: 70,
            w: 550,
            h: 260,
        });
        b.command(Tool::Ellipse);
        drag(&mut b, size, (200., 120.), (300., 220.));
        assert_ne!(b.render(b.full())[(250, 120)], BASE);
        b.command(Tool::Eraser);
        drag(&mut b, size, (250., 120.), (250., 120.));
        assert_eq!(b.render(b.full())[(250, 120)], BASE);
        b.undo(true);
        assert_ne!(b.render(b.full())[(250, 120)], BASE);
        b.command(Tool::Pen);
        drag(&mut b, size, (110., 150.), (360., 150.));
        assert!(b.redo.is_empty());
    }

    #[test]
    fn eraser_pass_between_frames_only_removes_crossed_marks() {
        let size = (800., 600.);
        let mut b = board(Action::Capture);
        b.select(b.full());
        b.command(Tool::Pen);
        for x in [220., 300., 430.] {
            drag(&mut b, size, (x, 130.), (x, 275.));
        }
        b.command(Tool::Eraser);
        drag(&mut b, size, (110., 200.), (360., 200.));
        assert_eq!(b.marks().count(), 1);
        assert_eq!(b.marks().next().unwrap().points[0], (430., 130.));
        // A separate stroke cannot erase over the gap between button presses.
        drag(&mut b, size, (510., 200.), (525., 200.));
        assert_eq!(b.marks().count(), 1);
        b.undo(true);
        assert_eq!(b.marks().count(), 2);
    }

    #[test]
    fn eraser_removes_crossing_strokes_and_redo_restores_in_order() {
        let size = (800., 600.);
        let mut b = board(Action::Capture);
        b.select(b.full());
        b.command(Tool::Pen);
        drag(&mut b, size, (150., 220.), (500., 220.));
        drag(&mut b, size, (240., 150.), (240., 310.));
        assert_eq!(b.marks().count(), 2);
        b.command(Tool::Eraser);
        drag(&mut b, size, (240., 220.), (240., 220.));
        assert_eq!(b.marks().count(), 0);
        b.undo(false);
        assert_eq!(b.marks().count(), 0);
        b.undo(true);
        assert_eq!(b.marks().count(), 1);
        assert_eq!(b.marks().next().unwrap().points[0], (150., 220.));
        b.undo(true);
        assert_eq!(b.marks().count(), 2);
    }

    #[test]
    fn annotation_reselection_moves_resizes_and_restores_without_changing_crop() {
        let size = (800., 600.);
        let mut b = board(Action::Long);
        b.primary = Tool::Copy;
        b.select(b.full());
        b.command(Tool::Box);
        drag(&mut b, size, (100., 120.), (260., 240.));
        let original = b.render(b.full());
        b.command(Tool::Move);
        drag(&mut b, size, (180., 120.), (200., 160.));
        assert_eq!(b.selected, Some(b.full()));
        assert_eq!(
            b.focused_mark().unwrap().1.points,
            [(120., 160.), (280., 280.)]
        );
        drag(&mut b, size, (280., 280.), (320., 310.));
        assert_eq!(
            b.focused_mark().unwrap().1.points,
            [(120., 160.), (320., 310.)]
        );
        b.command(Tool::Ink(2));
        assert_eq!(b.render(b.full())[(180, 160)], Rgba([22, 119, 255, 255]));
        b.clear_annotations();
        assert!(b.marks().next().is_none());
        for _ in 0..4 {
            b.undo(false);
        }
        assert_eq!(b.render(b.full()), original);
        for _ in 0..3 {
            b.undo(true);
        }
        assert_eq!(b.render(b.full())[(180, 160)], Rgba([22, 119, 255, 255]));
        b.undo(true);
        assert!(b.marks().next().is_none());
    }

    #[test]
    fn marquee_moves_and_deletes_as_one_edit_while_preserving_other_annotations() {
        let size = (800., 600.);
        let mut b = board(Action::Long);
        b.primary = Tool::Copy;
        b.select(b.full());
        b.command(Tool::Box);
        for x in [80., 260., 560.] {
            drag(&mut b, size, (x, 100.), (x + 100., 200.));
        }
        b.command(Tool::Move);
        let original = b.render(b.full());
        let count = b.edits.len();
        // A reversed marquee intersects the first two (without enclosing them).
        drag(&mut b, size, (320., 160.), (120., 140.));
        assert_eq!(b.focused.len(), 2);
        assert_eq!(b.edits.len(), count);
        // Press the empty space between members, then drag the entire selection.
        drag(&mut b, size, (210., 150.), (240., 205.));
        let moved = b.render(b.full());
        assert_eq!(b.selected, Some(b.full()));
        assert_eq!(b.edits.len(), count + 1);
        assert_eq!(moved[(120, 100)], BASE);
        assert_ne!(moved[(150, 155)], BASE);
        assert_ne!(moved[(325, 155)], BASE);
        assert_ne!(moved[(620, 100)], BASE);
        b.delete_focused();
        assert_eq!(b.marks().count(), 1);
        assert_eq!(b.edits.len(), count + 2);
        b.undo(false);
        assert_eq!(b.render(b.full()), moved);
        b.undo(false);
        assert_eq!(b.render(b.full()), original);
        b.undo(true);
        assert_eq!(b.render(b.full()), moved);
        b.undo(true);
        assert_eq!(b.marks().count(), 1);
        b.marquee((0., 0.), (800., 400.), (1., 1.));
        assert_eq!(b.focused.len(), 1);
    }

    #[test]
    fn modifiers_toggle_members_and_group_motion_clamps_as_a_unit() {
        let size = (800., 600.);
        let mut b = board(Action::Long);
        b.primary = Tool::Copy;
        b.select(b.full());
        b.command(Tool::Line);
        drag(&mut b, size, (100., 120.), (180., 120.));
        drag(&mut b, size, (300., 230.), (380., 230.));
        b.command(Tool::Move);
        b.control = true;
        drag(&mut b, size, (130., 120.), (130., 120.));
        b.control = false;
        b.shift = true;
        drag(&mut b, size, (315., 230.), (315., 230.));
        assert_eq!(b.focused.len(), 2);
        drag(&mut b, size, (130., 120.), (130., 120.));
        assert_eq!(b.focused.len(), 1);
        drag(&mut b, size, (130., 120.), (130., 120.));
        b.shift = false;
        let snapshot = b.render(b.full());
        let bar = Toolbar::new(&b, size);
        let view = View::new(size, b.full(), false, bar.panel.h);
        b.begin(view, &bar, (220., 150.));
        b.motion(view, (-800., -800.));
        let points: Vec<_> = b.marks().map(|m| m.points[0]).collect();
        assert_eq!(points, [(2., 2.), (202., 112.)]);
        b.cancel_drag();
        assert_eq!(b.render(b.full()), snapshot);
        b.nudge((2., 1.), b.full());
        assert_eq!(b.marks().next().unwrap().points[0], (102., 121.));
        b.undo(false);
        assert_eq!(b.render(b.full()), snapshot);
        b.marquee((0., 0.), (4., 300.), (0.5, 0.5));
        assert!(b.focused.is_empty());
    }

    #[test]
    fn cpui_delete_and_backspace_undo_whole_selection() {
        let size = (800., 600.);
        let mut b = board(Action::Long);
        b.primary = Tool::Copy;
        b.select(b.full());
        b.command(Tool::Box);
        drag(&mut b, size, (100., 120.), (180., 220.));
        drag(&mut b, size, (300., 230.), (380., 330.));
        b.command(Tool::Move);
        let mut app = Harness(b, None);
        let mut frame = cpui::Offscreen::new_transparent(size.0, size.1, 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::dark());
        for key in [Key::Delete, Key::Backspace] {
            app.0.marquee((50., 50.), (420., 400.), (1., 1.));
            for (key, n) in [(key, 0), (Key::Undo, 2), (Key::Redo, 0), (Key::Undo, 2)] {
                context.input.push_key(key);
                context.frame(&mut frame, &mut app);
                assert_eq!(app.0.marks().count(), n);
                assert!(app.1.is_none());
            }
        }
    }

    #[test]
    fn alternate_tools_use_the_same_geometry_for_selection_and_export() {
        let size = (800., 600.);
        for tool in [Tool::Star, Tool::Polygon, Tool::DoubleArrow, Tool::Marker] {
            let mut b = board(Action::Long);
            b.primary = Tool::Copy;
            b.select(b.full());
            b.command(tool);
            let end = if matches!(tool, Tool::Marker | Tool::DoubleArrow) {
                (300., 100.)
            } else {
                (300., 300.)
            };
            drag(&mut b, size, (100., 100.), end);
            let mark = b.marks().next().unwrap();
            assert!(mark.touches((200., 100.), 1.));
            let pixels = b.render(b.full());
            let at = pixels[(200, 100)];
            assert_ne!(at, BASE);
            if tool == Tool::Marker {
                assert!(at[0] > BASE[0] && at[0] < 255);
                assert_ne!(pixels[(200, 106)], BASE);
            } else if tool == Tool::DoubleArrow {
                assert_ne!(pixels[(114, 107)], BASE);
                assert_ne!(pixels[(286, 107)], BASE);
            }
        }
    }

    #[test]
    fn right_click_unwinds_one_layer_and_tab_cycles_only_visible_tools() {
        let mut b = board(Action::Long);
        b.primary = Tool::Copy;
        b.select(b.full());
        let bar = Toolbar::new(&b, (800., 600.));
        assert_eq!(bar.cycle(Tool::Star), Some(Tool::Arrow));
        assert_eq!(bar.cycle(Tool::Eraser), Some(Tool::Box));
        b.command(Tool::Arrow);
        assert!(b.back(false).is_none());
        assert_eq!(b.tool, Tool::Move);
        assert!(b.back(true).is_none());
        assert!(b.selected.is_some());
        assert!(b.back(false).is_none());
        assert!(b.selected.is_none());
        assert!(matches!(b.back(false), Some(Output::Cancel)));
    }

    #[test]
    fn number_entry_swallows_tool_keys_and_commits_in_physical_pixels() {
        use selection::Field;
        let mut b = board(Action::Long);
        b.primary = Tool::Copy;
        b.select(Region {
            x: 40,
            y: 20,
            w: 200,
            h: 100,
        });
        b.ratio = Some(2.);
        b.edit_number(Field::Width);
        let mut input = cpui::Input::default();
        input.text = "400".into();
        input.push_key(Key::Tab);
        assert!(b.number_input(&input));
        assert_eq!(b.screen_rect(), Some([-2520, -220, 400, 200]));
        let mut input = cpui::Input::default();
        input.text = "999999".into();
        input.push_key(Key::Enter);
        assert!(b.number_input(&input));
        assert_eq!(b.screen_rect(), Some([-2520, -220, 760, 380]));
        assert_eq!(b.ratio, Some(2.));
        assert_eq!(b.tool, Tool::Move);
        b.undo(false);
        assert_eq!(b.screen_rect(), Some([-2520, -220, 400, 200]));
        b.edit_number(Field::X);
        let mut input = cpui::Input::default();
        input.text = "5".into();
        input.push_key(Key::Escape);
        assert!(b.number_input(&input));
        assert_eq!(b.screen_rect(), Some([-2520, -220, 400, 200]));
    }

    #[test]
    fn f1_first_drag_beats_the_window_preview_and_never_uses_an_implicit_desktop() {
        let mut b = board(Action::Capture);
        assert!(b.selected.is_none());
        assert!(b.current().is_none());
        assert!(b.finish(None).is_none());
        let size = (400., 300.);
        drag(&mut b, size, (100., 80.), (100., 80.));
        assert!(b.selected.is_none());
        b.hover = Some(b.full());
        drag(&mut b, size, (100., 80.), (102., 140.));
        assert!(b.selected.is_none());
        b.hover = Some(Region {
            x: 40,
            y: 20,
            w: 650,
            h: 540,
        });
        drag(&mut b, size, (280., 200.), (100., 80.));
        assert_eq!(b.screen_rect(), Some([-2360, -80, 360, 240]));
        let Some(Output::Copy(image)) = b.command(Tool::Copy) else {
            panic!()
        };
        assert_eq!(image.dimensions(), (360, 240));
        assert!(image.pixels().all(|p| *p == BASE));
    }

    #[test]
    fn f1_window_press_tolerates_jitter_and_second_press_completes_copy() {
        let mut app = Harness(board(Action::Capture), None);
        let mut screen = cpui::Offscreen::new_transparent(800., 600., 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let target = Region {
            x: 60,
            y: 92,
            w: 410,
            h: 228,
        };
        app.0.hover = Some(target);
        app.0.hover_point = Some((102., 165.));
        // A press halfway through an element transition uses the real hit.
        app.0.hover_display = Some((Rect::new(0., 0., 700., 550.), Instant::now()));
        ctx.input.pointer = app.0.hover_point;
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut screen, &mut app);
        assert!(app.0.selected.is_none() && app.1.is_none());
        for (pt, down) in [((102., 165.), true), ((103., 166.), false)] {
            ctx.input.pointer = Some(pt);
            ctx.input.down = down;
            ctx.input.pressed = down;
            ctx.input.released = !down;
            ctx.frame(&mut screen, &mut app);
        }
        assert_eq!(app.0.selected, Some(target));
        assert!(app.1.is_none());
        // Avoid depending on the speed of the software renderer on CI.
        app.0.last_click.as_mut().unwrap().0 = Instant::now();
        ctx.input.pointer = Some((102., 165.));
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut screen, &mut app);
        let Some(Output::Copy(image)) = app.1 else {
            panic!()
        };
        assert_eq!(image.dimensions(), (410, 228));
    }

    #[test]
    fn blank_double_click_with_pen_leaves_no_dot_and_matches_enter() {
        let b = board(Action::Capture);
        let mut app = Harness(b, None);
        let mut screen = cpui::Offscreen::new_transparent(800., 600., 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        app.0.select(Region {
            x: 60,
            y: 92,
            w: 410,
            h: 228,
        });
        app.0.command(Tool::Pen);
        for down in [true, false] {
            ctx.input.pointer = Some((275., 206.));
            ctx.input.down = down;
            ctx.input.pressed = down;
            ctx.input.released = !down;
            ctx.frame(&mut screen, &mut app);
        }
        assert_eq!(app.0.marks().count(), 1);
        app.0.last_click.as_mut().unwrap().0 = Instant::now();
        ctx.input.pointer = Some((275., 206.));
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut screen, &mut app);
        let Some(Output::Copy(copied)) = app.1.take() else {
            panic!()
        };
        assert!(copied.pixels().all(|p| *p == BASE));
        for key in [Key::Enter, Key::Copy] {
            ctx.input.down = false;
            ctx.input.push_key(key);
            ctx.frame(&mut screen, &mut app);
            let Some(Output::Copy(second)) = app.1.take() else {
                panic!()
            };
            assert_eq!(copied, second);
        }
    }

    #[test]
    fn ctrl_release_pins_the_initial_drag_and_stray_release_has_no_action() {
        let mut b = board(Action::Capture);
        let size = (800., 600.);
        let bar = Toolbar::new(&b, size);
        let view = View::new(size, b.full(), false, 0.);
        b.control = true;
        b.hover = Some(b.full());
        assert!(b.finish(None).is_none());
        b.begin(view, &bar, (130., 110.));
        b.motion(view, (230., 260.));
        let Some(Output::Pin(image)) = b.finish(None) else {
            panic!()
        };
        assert_eq!(image.dimensions(), (100, 150));
    }

    #[test]
    fn eight_handles_and_outer_corners_transform_the_group_in_one_undo_step() {
        let mut b = board(Action::Long);
        b.primary = Tool::Copy;
        let size = (800., 600.);
        b.select(b.full());
        b.command(Tool::Box);
        drag(&mut b, size, (100., 120.), (180., 220.));
        drag(&mut b, size, (300., 230.), (380., 330.));
        b.command(Tool::Move);
        let before = b.render(b.full());
        b.marquee((50., 50.), (420., 400.), (1., 1.));
        let view = View::new(size, b.full(), false, 42.);
        for pt in [
            (98., 118.),
            (240., 118.),
            (382., 118.),
            (382., 225.),
            (382., 332.),
            (240., 332.),
            (98., 332.),
            (98., 225.),
        ] {
            assert!(matches!(
                b.group_cursor(view, pt),
                Some(
                    CursorIcon::ResizeNwse
                        | CursorIcon::ResizeNesw
                        | CursorIcon::ResizeVertical
                        | CursorIcon::ResizeHorizontal
                )
            ));
        }
        drag(&mut b, size, (382., 332.), (442., 372.));
        assert!(b.marks().all(|m| m.points[1].0 - m.points[0].0 > 80.));
        b.undo(false);
        assert_eq!(b.render(b.full()), before);
        b.marquee((50., 50.), (420., 400.), (1., 1.));
        b.shift = true;
        drag(&mut b, size, (396., 104.), (361., 381.));
        let rotated = b.render(b.full());
        let first = b.marks().next().unwrap();
        assert!((first.angle - std::f32::consts::FRAC_PI_2).abs() < 0.0001);
        assert!(first.touches((345., 125.), 1.));
        assert_ne!(rotated[(345, 125)], BASE);
        b.undo(false);
        assert_eq!(b.render(b.full()), before);
        b.undo(true);
        assert_eq!(b.render(b.full()), rotated);
    }

    #[test]
    fn merged_highlights_and_private_annotation_paste_export_without_double_dimming() {
        let mut b = board(Action::Long);
        b.primary = Tool::Copy;
        let size = (800., 600.);
        b.select(b.full());
        b.command(Tool::Highlight);
        drag(&mut b, size, (100., 120.), (310., 260.));
        drag(&mut b, size, (180., 210.), (430., 330.));
        let image = b.render(b.full());
        for pos in [(130, 130), (220, 220), (400, 300)] {
            assert_eq!(image[pos], BASE);
        }
        assert!((80..=84).contains(&image[(520, 310)][2]));
        b.command(Tool::Move);
        b.marquee((50., 50.), (480., 400.), (1., 1.));
        assert!(b.copy_selected());
        b.paste_selected();
        assert_eq!(b.marks().count(), 4);
        assert_eq!(b.focused.len(), 2);
        b.undo(false);
        assert_eq!(b.marks().count(), 2);
        assert_eq!(b.render(b.full()), image);
        b.undo(true);
        assert_eq!(b.marks().count(), 4);
    }

    #[test]
    fn window_click_then_double_click_exports_without_overlay() {
        let mut app = Harness(board(Action::Capture), None);
        let mut screen = cpui::Offscreen::new_transparent(800., 600., 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::dark());
        let target = Region {
            x: 60,
            y: 92,
            w: 410,
            h: 228,
        };
        app.0.hover = Some(target);
        app.0.hover_point = Some((102., 165.));
        for pt in [(102., 165.), (221., 172.), (221., 172.)] {
            for down in [true, false] {
                context.input.pointer = Some(pt);
                context.input.down = down;
                context.input.pressed = down;
                context.input.released = !down;
                context.frame(&mut screen, &mut app);
            }
            assert_eq!(app.0.selected, Some(target));
        }
        let Some(Output::Copy(image)) = app.1 else {
            panic!()
        };
        assert_eq!(image.dimensions(), (410, 228));
        assert!(image.pixels().all(|p| *p == BASE));
    }

    #[test]
    fn long_capture_fits_editor_and_exports_full_height_at_limit() {
        let mut shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::new(1, 36_001),
        };
        assert!(Board::new(shot, Action::Edit, true).is_err());
        shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::from_pixel(120, 36_000, BASE),
        };
        shot.rgba[(119, 35_999)] = Rgba([1, 2, 3, 255]);
        let mut app = Harness(Board::new(shot, Action::Edit, true).unwrap(), None);
        let mut target = cpui::Offscreen::new_transparent(980., 680., 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::dark());
        context.frame(&mut target, &mut app);
        context.input.push_key(Key::Enter);
        context.frame(&mut target, &mut app);
        let Some(Output::Save(image)) = app.1 else {
            panic!()
        };
        assert_eq!(image.dimensions(), (120, 36_000));
        assert_eq!(image[(119, 35_999)], Rgba([1, 2, 3, 255]));
    }

    #[test]
    fn selecting_video_clears_the_frozen_desktop_and_never_replays_sampled_pixels() {
        let mut app = Harness(board(Action::Video), None);
        let mut target = cpui::Offscreen::new_transparent(800., 600., 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        ctx.frame(&mut target, &mut app);
        assert_eq!(target.snapshot().pixels[200 * 800 + 200] >> 24, 255);
        let crop = Region {
            x: 100,
            y: 120,
            w: 360,
            h: 220,
        };
        app.0.select(crop);
        let sample = RgbaImage::from_pixel(crop.w, crop.h, Rgba([200, 30, 70, 255]));
        app.0.media.frame = Some((
            crop,
            Bitmap::from_rgba(crop.w, crop.h, sample.clone().into_raw()).unwrap(),
        ));
        for through in [false, true, false] {
            app.0.dock.through = through;
            ctx.frame(&mut target, &mut app);
            let image = target.snapshot();
            // The encoder sees the frame. The composited board must not
            // duplicate it inside the selection or freeze the area outside.
            assert_eq!(app.0.frame_crop(crop), sample);
            for x in [50, 200, 600] {
                assert!(image.pixels[200 * 800 + x] >> 24 <= 1);
            }
        }
    }

    #[test]
    fn offscreen_cpui_composites_mask_and_accepts_mouse_and_keyboard() {
        let mut app = Harness(board(Action::Capture), None);
        app.0.select(Region {
            x: 100,
            y: 75,
            w: 400,
            h: 300,
        });
        let mut target = cpui::Offscreen::new_transparent(640., 480., 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::dark());
        context.frame(&mut target, &mut app);
        let frame = target.snapshot();
        assert_eq!(
            frame.pixels[220 * 640 + 220].to_be_bytes(),
            [255, 40, 90, 150]
        );
        assert!(frame.pixels[440 * 640 + 20].to_be_bytes()[3] < 100);
        app.0.command(Tool::Pen);
        for (x, pressed, released) in [
            (120., true, false),
            (260., false, false),
            (260., false, true),
        ] {
            context.input.pointer = Some((x, 120.));
            context.input.down = !released;
            context.input.pressed = pressed;
            context.input.released = released;
            context.frame(&mut target, &mut app);
        }
        context.input.push_key(Key::Enter);
        context.frame(&mut target, &mut app);
        let Some(Output::Copy(pixels)) = app.1.take() else {
            panic!()
        };
        assert_eq!(pixels.dimensions(), (400, 300));
        assert_eq!(pixels[(100, 75)], Rgba([255, 39, 44, 255]));
        context.input.push_key(Key::Escape);
        context.frame(&mut target, &mut app);
        assert!(matches!(app.1, Some(Output::Cancel)));
    }
}
