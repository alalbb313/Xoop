//! Text entry and the original three independent serial number sequences.
use super::*;
mod editor;
mod glyphs;
pub(in crate::desktop) use glyphs::draw_ocr_run;
pub(super) use glyphs::release_glyphs;

pub(super) const EMOJI: [&str; 28] = [
    "🙂", "🙄", "😅", "🤪", "😏", "😘", "😍", "😩", "😭", "😱", "🤬", "💩", "🌚", "🌝", "🔴", "🟢",
    "㊙️", "❤️", "💀", "⭕", "❌", "❄", "🔗", "📌", "💥", "✨", "❗", "❓",
];

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    #[default]
    Digit,
    Letter,
    Emoji,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Style {
    pub font: Option<usize>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub stroke: bool,
    pub stroke_rgb: u32,
    pub stroke_opacity: u8,
    pub stroke_width: u8,
    pub kind: Kind,
    pub emoji: usize,
    pub value: u32,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            font: None,
            bold: false,
            italic: false,
            underline: false,
            stroke: false,
            stroke_rgb: 0xffffff,
            stroke_opacity: 100,
            stroke_width: 2,
            kind: Kind::Digit,
            emoji: 3,
            value: 0,
        }
    }
}
impl Style {
    pub(super) fn font(self, size: f32) -> Font {
        let font = Font::ui(size);
        let font = if self.bold { font.bold() } else { font };
        if self.italic { font.italic() } else { font }
    }
    pub(super) fn display(self, mut n: u32) -> String {
        match self.kind {
            Kind::Digit => n.to_string(),
            Kind::Letter => {
                let mut s = String::new();
                n = n.max(1);
                while n > 0 {
                    n -= 1;
                    s.insert(0, (b'A' + (n % 26) as u8) as char);
                    n /= 26;
                }
                s
            }
            Kind::Emoji => EMOJI[self.emoji].to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Bold,
    Italic,
    Underline,
    Stroke,
    StrokeColor,
    StrokeWidth,
    Font,
    Search,
    Clear,
    Family(usize),
    Digit,
    Letter,
    Emoji,
    Choose,
    Face(usize),
    Serial,
}
impl Control {
    pub(super) fn label(self) -> &'static str {
        use Control::*;
        match self {
            Bold => "加粗",
            Italic => "斜体",
            Underline => "下划线",
            Stroke => "文字描边",
            StrokeColor => "描边颜色",
            StrokeWidth => "描边宽度",
            Font | Family(_) => "字体",
            Search => "搜索字体",
            Clear => "清空",
            Digit => "数字序号",
            Letter => "字母序号",
            Emoji => "表情序号",
            Choose | Face(_) => "选择表情",
            Serial => "当前序号",
        }
    }
    pub(super) fn glyph(self) -> Option<char> {
        use Control::*;
        Some(match self {
            Bold => '\u{e62e}',
            Italic => '\u{e625}',
            Underline => '\u{e69f}',
            Stroke => '\u{e687}',
            Digit => '\u{e618}',
            Letter => '\u{e607}',
            Emoji => '\u{e638}',
            _ => return None,
        })
    }
    pub(super) fn active(self, s: Style) -> bool {
        use Control::*;
        match self {
            Bold => s.bold,
            Italic => s.italic,
            Underline => s.underline,
            Stroke => s.stroke,
            Digit => s.kind == Kind::Digit,
            Letter => s.kind == Kind::Letter,
            Emoji => s.kind == Kind::Emoji,
            Face(i) => s.emoji == i,
            Family(i) => s.font.unwrap_or(usize::MAX) == i,
            _ => false,
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    pub popup: Option<Control>,
    pub query: String,
    pub serial: Option<String>,
    pub results: Vec<usize>,
    pub top: usize,
    pub current: usize,
    field_drag: Option<Control>,
    scroll_drag: Option<(f32, usize)>,
    hover_point: Option<Point>,
    pub cursor: editor::Cursor,
    pub input: editor::Cursor,
    pub selecting: bool,
    next: Option<u32>,
    custom: String,
    pub(super) badge_width: Option<f32>,
    pub(super) emoji_width: Option<f32>,
}
pub(super) fn family(i: usize) -> Option<&'static str> {
    if i == usize::MAX {
        return None;
    }
    cpui_render::installed_fonts()
        .get(i)
        .map(|family| family.name.as_str())
}
// TextInitials uses Windows' Chinese sort order, so this also
// works for aliases (wryh -> 微软雅黑) without a bundled pinyin dictionary.
#[cfg(windows)]
fn initials(text: &str) -> String {
    use windows_sys::Win32::Globalization::CompareStringEx;
    const LETTERS: &[u8] = b"abcdefghjklmnopqrstwxyz";
    const HEADS: [char; 23] = [
        '阿', '八', '擦', '搭', '蛾', '发', '噶', '哈', '击', '喀', '拉', '妈', '拿', '哦', '啪',
        '期', '然', '撒', '塌', '挖', '昔', '压', '匝',
    ];
    text.encode_utf16()
        .filter(|v| matches!(*v,0x3400..=0x4dbf|0x4e00..=0x9fff|0xf900..=0xfaff))
        .filter_map(|ch| {
            let mut valid = true;
            let i = HEADS.partition_point(|&c| {
                let boundary = c as u16;
                // Each argument is one live UTF-16 code unit, never a surrogate.
                let cmp = unsafe {
                    CompareStringEx(
                        windows_sys::w!("zh-CN"),
                        0,
                        &ch,
                        1,
                        &boundary,
                        1,
                        std::ptr::null(),
                        std::ptr::null(),
                        0,
                    )
                };
                valid &= cmp != 0;
                cmp >= 2
            });
            (valid && i > 0).then(|| LETTERS[i - 1] as char)
        })
        .collect()
}

fn font_keys() -> &'static [String] {
    static KEYS: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        cpui_render::installed_fonts()
            .iter()
            .map(|font| {
                let mut key = String::new();
                for name in std::iter::once(&font.name).chain(&font.aliases) {
                    key.push_str(&name.to_lowercase());
                    key.push('\n');
                    #[cfg(windows)]
                    {
                        key.push_str(&initials(name));
                        key.push('\n');
                    }
                }
                key
            })
            .collect()
    });
    &KEYS
}

pub(super) fn font_label(i: usize) -> &'static str {
    if i == usize::MAX {
        return tr("系统默认");
    }
    if matches!(crate::i18n::active_code(), "zh" | "zh_hant")
        && let Some(f) = cpui_render::installed_fonts().get(i)
        && let Some(alias) = f
            .aliases
            .iter()
            .find(|name| name.chars().any(|c| matches!(c, '\u{4e00}'..='\u{9fff}')))
    {
        return alias;
    }
    family(i).unwrap_or_else(|| tr("系统默认"))
}

// The font popup shows eight complete rows. Keep pointer mapping and the
// painted track together, including the minimum thumb size on large lists.
pub(super) fn font_rail(search: Rect, count: usize, top: usize) -> (Rect, Rect) {
    let s = search.h / 24.;
    let rail = Rect::new(
        search.right() - 4. * s,
        search.bottom() + 4. * s,
        4. * s,
        220. * s,
    );
    let extent = count.saturating_sub(8);
    let h = rail.h * (220. / (220. + extent as f32 * 28.)).max(0.1);
    let y = rail.y + (rail.h - h) * top.min(extent) as f32 / extent.max(1) as f32;
    (rail, Rect::new(rail.x, y, rail.w, h))
}

impl State {
    fn field_pointer(
        &mut self,
        field: Control,
        bar: &Toolbar,
        input: &cpui::Input,
        pointer: Option<Point>,
    ) -> bool {
        let Some(rect) = bar.rect(Tool::Type(field)) else {
            self.field_drag = None;
            return false;
        };
        let Some(text) = (if field == Control::Serial {
            self.serial.as_deref()
        } else {
            Some(self.query.as_str())
        }) else {
            self.field_drag = None;
            return false;
        };
        if let Some((x, _)) = pointer
            && !input.cancel
        {
            let serial = field == Control::Serial;
            let scale = if serial {
                bar.field_scale()
            } else {
                rect.h / 24.
            };
            let width = (rect.w - if serial { 20. * scale } else { 36. * scale }).max(0.);
            let font = Font::ui(if serial { 12. * scale } else { 12.5 * scale });
            let advance = |s: &str| glyphs::measure(None, font, s);
            let caret = self.input.caret;
            let mut start = 0;
            while start < caret && advance(&text[start..caret]) > width {
                start += text[start..].chars().next().unwrap().len_utf8();
            }
            let mut end = text.len();
            while end > caret && advance(&text[start..end]) > width {
                end -= text[..end].chars().next_back().unwrap().len_utf8();
            }
            let origin = if serial {
                rect.x + (rect.w - advance(&text[start..end])) * 0.5
            } else {
                rect.x + 8. * scale
            };
            let mut pos = start;
            let mut prev = 0.;
            for c in text[start..end].chars() {
                let next = pos + c.len_utf8();
                let w = advance(&text[start..next]);
                if x < origin + 0.5 * (prev + w) {
                    break;
                }
                pos = next;
                prev = w;
            }
            self.input.caret = pos;
            if input.pressed && !input.shift {
                self.input.anchor = pos;
            }
        }
        self.field_drag = (input.down && !input.released && !input.cancel).then_some(field);
        true
    }

    fn reveal_current(&mut self) {
        self.current = self.current.min(self.results.len().saturating_sub(1));
        self.top = self
            .top
            .min(self.current)
            .max(self.current.saturating_sub(7))
            .min(self.results.len().saturating_sub(8));
    }
    fn search(&mut self, focus: Option<usize>) {
        let q = self.query.trim().to_lowercase();
        self.results.clear();
        if q.is_empty() {
            self.results.push(usize::MAX);
        }
        if q.is_empty() {
            self.results.extend(0..cpui_render::installed_fonts().len());
        } else {
            self.results.extend(
                font_keys()
                    .iter()
                    .enumerate()
                    .filter_map(|(i, k)| k.contains(&q).then_some(i)),
            );
        }
        self.current = self
            .results
            .iter()
            .position(|&i| Some(i) == focus)
            .unwrap_or(0);
        self.top = 0;
        self.scroll_drag = None;
        self.hover_point = None;
        self.reveal_current();
    }
}

impl Board {
    pub(super) fn serial_label(&self) -> String {
        if let Some(t) = &self.typography.serial {
            return t.clone();
        }
        if let Some((_, m)) = self.focused_mark().filter(|(_, m)| m.tool == Tool::Number) {
            return m.label.clone();
        }
        if !self.typography.custom.is_empty() {
            return self.typography.custom.clone();
        }
        self.type_style
            .display(self.typography.next.unwrap_or_else(|| self.next_serial()))
    }
    pub(super) fn set_serial(&mut self, m: &mut Mark) {
        let auto = self.next_serial();
        let emoji = self.type_style.kind == Kind::Emoji;
        let n = if emoji {
            auto
        } else {
            self.typography.next.unwrap_or(auto)
        };
        m.type_style.value = n;
        m.label = if !emoji && !self.typography.custom.is_empty() {
            std::mem::take(&mut self.typography.custom)
        } else {
            self.type_style.display(n)
        };
        if !emoji && self.typography.next.is_some() {
            self.typography.next = Some(n.saturating_add(1))
        }
    }
    fn edit_serial(&mut self, t: &str) {
        let t = t.trim();
        if let Some((i, before)) = self.snapshot().filter(|(_, m)| m.tool == Tool::Number)
            && let Edit::Mark(m) = &mut self.edits[i]
        {
            m.label = if t.is_empty() {
                m.type_style.display(m.type_style.value)
            } else {
                t.to_owned()
            };
            self.change(i, before);
            return;
        }
        let mut n = t.parse::<u32>().ok();
        if self.type_style.kind == Kind::Letter
            && !t.is_empty()
            && t.bytes().all(|c| c.is_ascii_alphabetic())
        {
            n = Some(t.bytes().fold(0u32, |v, c| {
                (26 * v + u32::from(c.to_ascii_uppercase() - b'A' + 1)).min(9999)
            }));
        }
        self.typography.next = n.map(|v| v.clamp(1, 9999));
        self.typography.custom = if n.is_some() {
            String::new()
        } else {
            t.to_owned()
        };
    }
    pub(super) fn type_control(&mut self, c: Control) {
        use Control::*;
        if c == StrokeColor {
            self.toggle_stroke_picker();
            return;
        }
        let opened = self.typography.popup.take();
        let palette = self.palette;
        if palette {
            self.close_picker()
        }
        if c != Serial {
            self.typography.serial = None
        }
        let s = &mut self.type_style;
        match c {
            Bold => s.bold = !s.bold,
            Italic => s.italic = !s.italic,
            Underline => s.underline = !s.underline,
            Stroke => {
                s.stroke = !(s.stroke && opened == Some(Stroke) && !palette);
                self.typography.popup = s.stroke.then_some(Stroke);
            }
            Font | Search | Clear => {
                if c != Font || opened != Some(Font) {
                    self.typography.popup = Some(Font);
                    if c != Search {
                        self.typography.query.clear();
                        self.typography.input = Default::default();
                        self.typography.search(s.font);
                    }
                }
                return;
            }
            Family(i) => s.font = (i != usize::MAX).then_some(i),
            Digit | Letter | Emoji => {
                let old = s.kind;
                let kind = match c {
                    Digit => Kind::Digit,
                    Letter => Kind::Letter,
                    _ => Kind::Emoji,
                };
                s.kind = if old == kind {
                    [Kind::Digit, Kind::Letter, Kind::Emoji]
                        [self.appearance.initial.form(Prop::Number) as usize]
                } else {
                    kind
                };
                if old == Kind::Emoji {
                    self.typography.emoji_width = Some(self.width);
                    self.width = self.typography.badge_width.unwrap_or(4.);
                } else if s.kind == Kind::Emoji {
                    self.typography.badge_width = Some(self.width);
                    self.width = self.typography.emoji_width.unwrap_or(10.);
                }
                self.widths[Tool::Number.width_index()] = self.width;
                let active = match s.kind {
                    Kind::Digit => Digit,
                    Kind::Letter => Letter,
                    Kind::Emoji => Emoji,
                };
                self.remember_form(Prop::Number, Tool::Type(active));
            }
            Choose => {
                self.typography.popup = (opened != Some(Choose)).then_some(Choose);
                return;
            }
            Face(i) => s.emoji = i,
            Serial => {
                let label = self.serial_label();
                self.typography.input.select_all(&label);
                self.typography.serial = Some(label);
                return;
            }
            _ => return,
        }
        if let Some(text) = &mut self.text {
            text.type_style = self.type_style;
            return;
        }
        if let Some((i, before)) = self.snapshot()
            && let Edit::Mark(m) = &mut self.edits[i]
        {
            let value = m.type_style.value;
            m.type_style = self.type_style;
            m.type_style.value = value;
            if m.tool == Tool::Number {
                m.label = m.type_style.display(value);
                if (before.type_style.kind == Kind::Emoji) != (m.type_style.kind == Kind::Emoji) {
                    m.width = self.width;
                }
            }
            self.change(i, before)
        }
    }
    pub(super) fn type_input(
        &mut self,
        ui: &Ui<'_>,
        hit: Option<Tool>,
        bar: &Toolbar,
        pointer: Option<Point>,
    ) -> bool {
        use Control::*;
        let input = ui.input();
        let key = |k| input.keys.contains(&k);
        let hit = match hit {
            Some(Tool::Type(c)) => Some(c),
            _ => None,
        };
        let close = key(Key::Escape) || input.secondary;
        if close {
            self.typography.field_drag = None;
        }
        if let Some(field) = self.typography.field_drag {
            return self.typography.field_pointer(field, bar, input, pointer);
        }
        if input.pressed
            && (hit == Some(Serial) && self.typography.serial.is_some()
                || hit == Some(Search) && self.typography.popup == Some(Font))
        {
            return self
                .typography
                .field_pointer(hit.unwrap(), bar, input, pointer);
        }
        if input.pressed && hit != Some(Serial) {
            self.typography.serial = None
        }
        if self.typography.serial.is_some() {
            if close || key(Key::Enter) || key(Key::Tab) {
                self.typography.serial = None;
                return true;
            }
            let t = self.typography.serial.as_mut().unwrap();
            match self.typography.input.field_edit(ui, t) {
                Ok(true) => {
                    let changed = t.clone();
                    self.edit_serial(&changed);
                }
                Ok(false) => {}
                Err(e) => self.copy_error = Some(e.to_string()),
            }
            return !input.pressed && !input.down && !input.released;
        }
        if hit == Some(Serial) && input.scroll != 0. {
            let current = self.serial_label();
            if current.parse::<u32>().is_ok()
                || self.type_style.kind == Kind::Letter
                    && current.bytes().all(|b| b.is_ascii_alphabetic())
            {
                let n = current.parse::<u32>().unwrap_or_else(|_| {
                    current.bytes().fold(0u32, |v, c| {
                        (26 * v + u32::from(c.to_ascii_uppercase() - b'A' + 1)).min(9999)
                    })
                });
                let n = n
                    .saturating_add_signed(if input.scroll < 0. { 1 } else { -1 })
                    .clamp(1, 9999);
                self.edit_serial(&self.type_style.display(n));
            }
            return true;
        }
        if self.typography.popup.is_none() {
            return false;
        }
        if close && !self.palette {
            self.typography.scroll_drag = None;
            self.typography.popup = None;
            return true;
        }
        let state = &mut self.typography;
        if state.popup != Some(Font) {
            return false;
        }
        let search = bar.rect(Tool::Type(Search));
        let count = state.results.len();
        if let Some(search) = search {
            let (rail, thumb) = font_rail(search, count, state.top);
            let scale = search.h / 24.;
            let body = Rect::new(
                search.x - 6. * scale,
                search.y - 6. * scale,
                200. * scale,
                260. * scale,
            );
            if let Some((from, old)) = state.scroll_drag {
                if let Some((_, y)) = pointer
                    && !input.cancel
                {
                    let last = count.saturating_sub(8);
                    let shift = (y - from) * last as f32 / (rail.h - thumb.h).max(1.);
                    state.top = (old as f32 + shift).round().clamp(0., last as f32) as usize;
                }
                if input.cancel || input.released || !input.down {
                    state.scroll_drag = None;
                }
                return true;
            }
            let over = pointer.filter(|&pt| inside(body, pt));
            if let Some(pt) = over {
                if input.pressed && count > 8 && inside(rail, pt) {
                    if inside(thumb, pt) {
                        if !input.released {
                            state.scroll_drag = Some((pt.1, state.top));
                        }
                    } else {
                        state.top = state
                            .top
                            .saturating_add_signed(if pt.1 < thumb.y { -8 } else { 8 })
                            .min(count - 8);
                    }
                    return true;
                }
                if input.pressed && hit.is_none() {
                    return true;
                }
                if input.scroll != 0. {
                    state.top = state
                        .top
                        .saturating_add_signed(if input.scroll > 0. { 3 } else { -3 })
                        .min(count.saturating_sub(8));
                    return true;
                }
                if state.hover_point != over
                    && let Some(Family(i)) = hit
                    && let Some(row) = state.results.iter().position(|&id| id == i)
                {
                    state.current = row;
                }
            }
            state.hover_point = over;
            if input.pressed && over.is_none() && hit != Some(Font) {
                state.popup = None;
                return false;
            }
        }
        if input.pressed || input.down || input.released {
            return false;
        }
        match state.input.field_edit(ui, &mut state.query) {
            Ok(true) => state.search(None),
            Ok(false) => {}
            Err(e) => self.copy_error = Some(e.to_string()),
        }
        for &key in &input.keys {
            state.current = match key {
                Key::Home => 0,
                Key::End => state.results.len().saturating_sub(1),
                Key::Down => state.current.saturating_add(1),
                Key::Up => state.current.saturating_sub(1),
                Key::PageDown => state.current.saturating_add(8),
                Key::PageUp => state.current.saturating_sub(8),
                _ => continue,
            };
            state.reveal_current();
        }
        if key(Key::Enter)
            && input.preedit.is_empty()
            && let Some(&i) = state.results.get(state.current)
        {
            self.type_control(Family(i))
        }
        true
    }
}
impl Tool {
    pub(super) fn type_slider(self, s: Style) -> (f32, f32, f32) {
        if self == Tool::Number && s.kind == Kind::Emoji {
            (20., 240., 4.)
        } else {
            self.slider()
        }
    }
}
pub(super) fn watermark_width(t: &str) -> f32 {
    (glyphs::measure(None, Font::ui(12.), t) + 16.).clamp(96., 280.)
}

pub(super) fn serial_width(t: &str) -> f32 {
    (glyphs::measure(None, Font::ui(12.), t) + 16.).clamp(34., 160.)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn board() -> Board {
        let mut b = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(900, 600),
            },
            Action::Capture,
            false,
        )
        .unwrap();
        b.select(b.full());
        b
    }

    #[test]
    fn font_popup_keyboard_navigation_and_scroll_thumb_share_visible_rows() {
        struct Popup(Board);
        impl cpui::App for Popup {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let bar = Toolbar::new(&self.0, ui.window_size());
                let point = ui.input().pointer;
                self.0
                    .type_input(ui, point.and_then(|pt| bar.hit(pt)), &bar, point);
            }
        }
        let mut b = board();
        b.command(Tool::Text);
        b.type_control(Control::Font);
        b.typography.results = (0..128).collect();
        b.typography.current = 0;
        b.typography.top = 0;
        let size = (900., 600.);
        let search = Toolbar::new(&b, size)
            .rect(Tool::Type(Control::Search))
            .unwrap();
        let (rail, thumb) = font_rail(search, 128, 0);
        assert_eq!(thumb.h, 22.);
        let mut app = Popup(b);
        let mut screen = cpui::Offscreen::new_transparent(size.0, size.1, 1.).unwrap();
        let mut cx = cpui::Context::new(cpui::Theme::dark());
        for (key, current, top) in [
            (Key::PageDown, 8, 1),
            (Key::End, 127, 120),
            (Key::Home, 0, 0),
        ] {
            cx.input.push_key(key);
            cx.frame(&mut screen, &mut app);
            let state = &app.0.typography;
            assert_eq!((state.current, state.top), (current, top));
        }
        cx.input.pointer = Some((rail.x + 2., thumb.y + 1.));
        cx.input.down = true;
        cx.input.pressed = true;
        cx.frame(&mut screen, &mut app);
        assert!(app.0.typography.scroll_drag.is_some());
        cx.input.pointer = Some((rail.x + 2., rail.bottom()));
        cx.input.down = false;
        cx.input.released = true;
        cx.frame(&mut screen, &mut app);
        assert_eq!(app.0.typography.top, 120);
        assert_eq!(app.0.typography.popup, Some(Control::Font));
        assert!(app.0.typography.scroll_drag.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn chinese_family_names_are_searchable_by_pinyin_initials() {
        assert_eq!(initials("微软雅黑"), "wryh");
    }

    #[test]
    fn separate_sequences_custom_labels_and_emoji_picker() {
        let mut b = board();
        b.command(Tool::Number);
        let place = |b: &mut Board, x: f32| {
            let size = (900., 600.);
            let bar = Toolbar::new(b, size);
            let view = View::new(size, b.full(), false, bar.panel.h);
            b.begin(view, &bar, (x, 150.));
            b.finish(None);
            b.marks().last().unwrap().label.clone()
        };
        assert_eq!(place(&mut b, 100.), "1");
        b.type_control(Control::Letter);
        assert_eq!(place(&mut b, 200.), "A");
        b.edit_serial("Z");
        assert_eq!(place(&mut b, 300.), "Z");
        assert_eq!(place(&mut b, 400.), "AA");
        b.edit_serial("注");
        assert_eq!(place(&mut b, 500.), "注");
        assert_eq!(b.next_serial(), 29);
        b.type_control(Control::Emoji);
        b.type_control(Control::Choose);
        let toolbar = Toolbar::new(&b, (900., 600.));
        for n in 0..28 {
            assert!(toolbar.rect(Tool::Type(Control::Face(n))).is_some())
        }
        b.type_control(Control::Face(23));
        assert_eq!(place(&mut b, 600.), "📌");
        b.type_control(Control::Emoji);
        assert_eq!(place(&mut b, 700.), "2");
    }

    #[test]
    fn stroke_and_font_popup_track_selection_and_multiline_editor() {
        let mut b = board();
        b.command(Tool::Text);
        let size = (900., 600.);
        let bar = Toolbar::new(&b, size);
        let view = View::new(size, b.full(), false, bar.panel.h);
        b.begin(view, &bar, (200., 150.));
        b.text.as_mut().unwrap().label = "Xoop\n汉".into();
        for c in [
            Control::Bold,
            Control::Italic,
            Control::Underline,
            Control::Stroke,
        ] {
            b.command(Tool::Type(c));
        }
        let bar = Toolbar::new(&b, size);
        for c in [Control::StrokeColor, Control::StrokeWidth, Control::Font] {
            assert!(bar.rect(Tool::Type(c)).is_some());
        }
        let m = b.text.as_ref().unwrap();
        assert!(
            m.type_style.stroke
                && m.type_style.bold
                && m.type_style.italic
                && m.type_style.underline
        );
        assert!(m.text_hit((202., 151. + m.width * 7.5), 0.));
        b.command(Tool::Type(Control::Font));
        assert!(
            Toolbar::new(&b, size)
                .rect(Tool::Type(Control::Search))
                .is_some()
        );
        b.commit_text();
        assert_eq!(b.marks().count(), 1);
    }
}
