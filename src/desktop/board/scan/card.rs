use super::*;
use std::ops::Range;

const LINES: usize = 3;
const LINE_HEIGHT: f32 = 18.;

#[derive(Clone, Copy)]
pub(super) struct Geometry {
    pub body: Rect,
    x: f32,
    below: bool,
    scale: f32,
}

impl Geometry {
    pub(super) fn new(screen: dock::Screen, anchor: Rect) -> Self {
        let s = screen
            .scale
            .min(screen.bounds.w / 288.)
            .min(screen.bounds.h / 100.)
            .max(0.1);
        let work = screen.bounds.inset(4. * s, 4. * s);
        let center = anchor.x + anchor.w * 0.5;
        let above = anchor.y - 91. * s;
        let below = above < work.y;
        let y = if below {
            anchor.bottom() + 11. * s
        } else {
            above
        };
        let body = dock::Screen { work, ..screen }.fit((center - 140. * s, y), 280. * s, 80. * s);
        Self {
            body,
            x: center,
            below,
            scale: s,
        }
    }
    // The popup is exactly the body plus the six-DIP caret. The virtual
    // desktop's scale and the popup monitor's scale need not be the same.
    pub(super) fn window(self) -> Rect {
        let tip = 6. * self.scale;
        Rect::new(
            self.body.x,
            self.body.y - if self.below { tip } else { 0. },
            self.body.w,
            self.body.h + tip,
        )
    }

    pub(super) fn local(self, size: Point) -> Self {
        let s = (size.0 / 280.).min(size.1 / 86.).max(0.1);
        let x = (self.x - self.body.x) / self.scale;
        Self {
            body: Rect::new(0., if self.below { 6. * s } else { 0. }, 280. * s, 80. * s),
            x: x * s,
            below: self.below,
            scale: s,
        }
    }

    fn copy(self) -> Rect {
        let s = self.scale;
        Rect::new(
            self.body.right() - 38. * s,
            self.body.y + 8. * s,
            30. * s,
            30. * s,
        )
    }
    fn text(self) -> Rect {
        let s = self.scale;
        Rect::new(
            self.body.x + 12. * s,
            self.body.y + 12. * s,
            210. * s,
            56. * s,
        )
    }
}

#[derive(PartialEq, Debug)]
pub(super) enum Action {
    None,
    Dismiss,
    Copy,
    Open,
    Selection,
}

#[derive(Default)]
struct Line {
    start: usize,
    // UTF-8 byte boundary and cumulative display advance.
    stops: Vec<(usize, f32)>,
}
impl Line {
    fn end(&self) -> usize {
        self.stops.last().map_or(self.start, |p| p.0)
    }
    fn width(&self) -> f32 {
        self.stops.last().map_or(0., |p| p.1)
    }
    fn hit(&self, x: f32) -> usize {
        let (mut last, mut prev) = (self.start, 0.);
        for &(byte, right) in &self.stops {
            if x < (prev + right) * 0.5 {
                break;
            }
            last = byte;
            prev = right;
        }
        last
    }
    fn at(&self, index: usize) -> f32 {
        self.stops.iter().find(|p| p.0 == index).map_or(0., |p| p.1)
    }
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word(text: &str, at: usize) -> Range<usize> {
    let start = if at == text.len() {
        text.char_indices().next_back().map_or(0, |(i, _)| i)
    } else {
        at
    };
    let Some(c) = text[start..].chars().next() else {
        return 0..0;
    };
    if !word_char(c) {
        return start..start + c.len_utf8();
    }
    let from = text[..start].trim_end_matches(word_char).len();
    let to = text[start..]
        .find(|c: char| !word_char(c))
        .map_or(text.len(), |i| start + i);
    from..to
}

fn lines(text: &str, width: f32, mut measure: impl FnMut(&str) -> f32) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut row = Line::default();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let end = i + c.len_utf8();
        if matches!(c, '\n' | '\r') {
            let crlf = c == '\r' && chars.next_if(|&(_, c)| c == '\n').is_some();
            lines.push(row);
            row = Line {
                start: end + usize::from(crlf),
                ..Default::default()
            };
            continue;
        }
        // Keep short words together, but allow CJK text and unbroken URLs
        // to use the whole row. Prefix measurements include kerning.
        let next_word = if !row.stops.is_empty()
            && c.is_ascii_alphanumeric()
            && text[..i].ends_with(|c: char| c.is_whitespace() || c == '/')
        {
            let n = text[i..]
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric())
                .count();
            let word = measure(&text[i..i + n]);
            word <= width && row.width() + word > width
        } else {
            false
        };
        let mut advance = measure(&text[row.start..end]);
        if !row.stops.is_empty() && (next_word || advance > width || row.stops.len() >= 128) {
            lines.push(row);
            row = Line {
                start: i,
                ..Default::default()
            };
            advance = measure(&text[i..end]);
        }
        row.stops.push((end, advance));
    }
    lines.push(row);
    lines
}

fn url(text: &str) -> Option<url::Url> {
    let (scheme, _) = text.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || text.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = url::Url::parse(text).ok()?;
    (url.host().is_some() && url.username().is_empty() && url.password().is_none()).then_some(url)
}

pub(super) struct Card {
    pub region: Region,
    pub anchor: Rect,
    pub text: String,
    pub index: Option<usize>,
    link: Option<url::Url>,
    rows: Vec<Line>,
    scale: f32,
    first: usize,
    press: Option<Point>,
    moved: bool,
    selection: Option<(usize, usize)>,
    click: Option<(Instant, Point)>,
    scrolled: Option<Instant>,
}

impl Card {
    pub(super) fn new(region: Region, anchor: Rect, text: String, index: Option<usize>) -> Self {
        Self {
            region,
            anchor,
            link: url(&text),
            text,
            index,
            rows: Vec::new(),
            scale: 0.,
            first: 0,
            press: None,
            moved: false,
            selection: None,
            click: None,
            scrolled: None,
        }
    }

    fn range(&self) -> Range<usize> {
        let (a, b) = self.selection.unwrap_or_default();
        a.min(b)..a.max(b)
    }

    pub(super) fn selection(&self) -> &str {
        &self.text[self.range()]
    }

    pub(super) fn is_link(&self) -> bool {
        self.link.is_some()
    }

    fn row_at(&self, byte: usize) -> usize {
        self.rows
            .partition_point(|r| r.start <= byte)
            .saturating_sub(1)
    }

    fn navigate(&mut self, key: Key, extend: bool, ctrl: bool) {
        let (anchor, pos) = self.selection.unwrap_or_default();
        let row = self.row_at(pos);
        let Some(line) = self.rows.get(row) else {
            return;
        };
        let previous = || {
            if self.text[..pos].ends_with("\r\n") {
                pos - 2
            } else {
                self.text[..pos]
                    .char_indices()
                    .next_back()
                    .map_or(0, |(i, _)| i)
            }
        };
        let next = || {
            if self.text[pos..].starts_with("\r\n") {
                pos + 2
            } else {
                self.text[pos..]
                    .chars()
                    .next()
                    .map_or(pos, |c| pos + c.len_utf8())
            }
        };
        let to = match key {
            Key::Left | Key::WordLeft if !extend && anchor != pos => anchor.min(pos),
            Key::Right | Key::WordRight if !extend && anchor != pos => anchor.max(pos),
            Key::Left => previous(),
            Key::Right => next(),
            Key::WordLeft => self.text[..pos]
                .trim_end_matches(|c: char| !word_char(c))
                .trim_end_matches(word_char)
                .len(),
            Key::WordRight => {
                self.text.len()
                    - self.text[pos..]
                        .trim_start_matches(word_char)
                        .trim_start_matches(|c: char| !word_char(c))
                        .len()
            }
            Key::Home => {
                if ctrl {
                    0
                } else {
                    line.start
                }
            }
            Key::End => {
                if ctrl {
                    self.text.len()
                } else {
                    line.end()
                }
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                let count = if matches!(key, Key::Up | Key::Down) {
                    1
                } else {
                    LINES
                };
                let target = if matches!(key, Key::Up | Key::PageUp) {
                    row.saturating_sub(count)
                } else {
                    (row + count).min(self.rows.len() - 1)
                };
                self.rows[target].hit(line.at(pos))
            }
            _ => return,
        };
        self.selection = Some((if extend { anchor } else { to }, to));
        let row = self.row_at(to);
        self.first = self.first.clamp(row.saturating_sub(LINES - 1), row);
    }

    fn scroll(&mut self, delta: isize) {
        self.first = self
            .first
            .saturating_add_signed(delta)
            .min(self.rows.len().saturating_sub(LINES));
    }

    fn hit(&self, g: Geometry, pt: Point, clamp: bool) -> Option<usize> {
        let text = g.text();
        if self.text.is_empty() || self.rows.is_empty() || !clamp && !inside(text, pt) {
            return None;
        }
        let x = pt.0 - text.x;
        let dy = ((pt.1 - text.y) / (LINE_HEIGHT * g.scale)) as usize;
        if dy >= LINES && !clamp {
            return None;
        }
        let i = self.first + dy.min(LINES - 1);
        let row = if clamp {
            self.rows.get(i.min(self.rows.len() - 1))?
        } else {
            self.rows.get(i)?
        };
        (clamp || x <= row.width()).then(|| row.hit(x))
    }

    pub(super) fn input(
        &mut self,
        ui: &mut Ui<'_>,
        g: Geometry,
        pointer: Option<Point>,
        tool: Option<Tool>,
    ) -> Action {
        let input = ui.input();
        let key = |key| input.keys.contains(&key);
        if !self.is_link() {
            if key(Key::SelectAll) || input.shortcuts.contains(&cpui::Shortcut::command('a')) {
                self.selection = Some((0, self.text.len()));
            }
            if self.selection.is_some() {
                for &k in &input.keys {
                    self.navigate(k, input.shift, input.command);
                }
            }
        }
        if key(Key::Enter) {
            return Action::Copy;
        }
        if key(Key::Copy) || input.shortcuts.contains(&cpui::Shortcut::command('c')) {
            return if self.selection().is_empty() {
                Action::Copy
            } else {
                Action::Selection
            };
        }
        let Some(pt) = pointer else {
            if input.released || input.cancel {
                self.press = None;
            }
            return Action::None;
        };
        if input.scroll != 0. && inside(g.body, pt) {
            self.scroll(if input.scroll > 0. { 1 } else { -1 });
        }
        let over_copy = !self.text.is_empty() && inside(g.copy(), pt);
        let over_text = self.hit(g, pt, false);
        if input.pressed {
            if !inside(g.body, pt) {
                return if tool == Some(Tool::Copy) {
                    Action::Copy
                } else {
                    Action::Dismiss
                };
            }
            self.press = Some(pt);
            self.moved = false;
            self.scrolled = None;
            if !self.is_link()
                && inside(g.text(), pt)
                && let Some(at) = self.hit(g, pt, true)
            {
                let now = Instant::now();
                if over_text.is_some()
                    && self
                        .click
                        .take()
                        .is_some_and(|(t, p)| double_press(now - t, p, pt))
                {
                    let span = word(&self.text, at);
                    self.selection = Some((span.start, span.end));
                    self.press = None;
                } else {
                    self.click = Some((now, pt));
                    let start = if input.shift {
                        self.selection.map_or(at, |(a, _)| a)
                    } else {
                        at
                    };
                    self.selection = Some((start, at));
                }
            } else {
                self.click = None;
                self.selection = None;
            }
        }
        if input.cancel {
            self.press = None;
        }
        let mut repeat = false;
        if let Some(start) = self.press {
            self.moved |= (pt.0 - start.0).abs() > 4. || (pt.1 - start.1).abs() > 4.;
            if self.moved {
                self.click = None;
            }
            if self.selection.is_some() && input.down {
                let area = g.text();
                let now = Instant::now();
                let step = if pt.1 < area.y && self.first > 0 {
                    -1
                } else if pt.1 > area.bottom() && self.first + LINES < self.rows.len() {
                    1
                } else {
                    0
                };
                repeat = step != 0;
                if repeat
                    && self
                        .scrolled
                        .is_none_or(|t| now - t >= Duration::from_millis(55))
                {
                    self.scroll(step);
                    self.scrolled = Some(now);
                }
            }
            if let Some(at) = self.hit(g, pt, true)
                && let Some((_, end)) = &mut self.selection
            {
                *end = at;
            }
            if input.released {
                self.press = None;
                if !self.moved {
                    if over_copy && inside(g.copy(), start) {
                        return Action::Copy;
                    }
                    if self.link.is_some()
                        && over_text.is_some()
                        && self.hit(g, start, false).is_some()
                    {
                        return Action::Open;
                    }
                }
            }
        }
        if repeat {
            ui.request_repaint_after(Duration::from_millis(55));
        }
        ui.set_cursor(if over_copy || over_text.is_some() && self.link.is_some() {
            CursorIcon::Pointer
        } else if !self.is_link() && !self.text.is_empty() && inside(g.text(), pt) {
            CursorIcon::Text
        } else {
            CursorIcon::Default
        });
        Action::None
    }

    pub(super) fn link(&self) -> Option<&url::Url> {
        self.link.as_ref()
    }

    pub(super) fn paint(
        &mut self,
        ui: &mut Ui<'_>,
        g: Geometry,
        pointer: Option<Point>,
        appearance: &crate::desktop::ToolbarStyle,
    ) {
        let s = g.scale;
        let frame = g.window();
        let font = Font::ui(13. * s);
        overlay(ui, frame, |p| {
            let dark = appearance.dark(p.theme().is_dark());
            let body = Rect::new(0., g.body.y - frame.y, g.body.w, g.body.h);
            let ink = toolbar::qr_bubble(p, body, g.x - frame.x, g.below, s, dark);
            let text = g.text();
            let x = text.x - frame.x;
            let y = text.y - frame.y;
            if self.text.is_empty() {
                let message = tr("未识别到二维码");
                let wrapped = lines(message, body.w - 24. * s, |part| p.measure(font, part));
                for (i, row) in wrapped.iter().take(LINES).enumerate() {
                    p.text(
                        font,
                        (x, y + i as f32 * LINE_HEIGHT * s),
                        &message[row.start..row.end()],
                        ink.alpha(0.4),
                    );
                }
                return;
            }
            if self.scale != s {
                self.rows = lines(&self.text, text.w, |part| p.measure(font, part));
                self.first = self.first.min(self.rows.len().saturating_sub(LINES));
                self.scale = s;
            }
            let over_link =
                self.link.is_some() && pointer.and_then(|pt| self.hit(g, pt, false)).is_some();
            let color = if over_link { Color::hex(0x597ef7) } else { ink };
            let sel = self.range();
            for (i, row) in self.rows.iter().skip(self.first).take(LINES).enumerate() {
                let y = y + i as f32 * LINE_HEIGHT * s;
                let start = row.start.max(sel.start);
                let end = row.end().min(sel.end);
                if end > start {
                    let a = row.at(start);
                    let b = row.at(end);
                    p.rect(
                        Rect::new(x + a, y, b - a, LINE_HEIGHT * s),
                        Color::hex(0x1890ff),
                    );
                    p.text(font, (x, y), &self.text[row.start..start], color);
                    p.text(font, (x + a, y), &self.text[start..end], WHITE);
                    p.text(font, (x + b, y), &self.text[end..row.end()], color);
                } else {
                    p.text(font, (x, y), &self.text[row.start..row.end()], color);
                }
                if self.selection.is_some()
                    && sel.is_empty()
                    && self.row_at(sel.start) == self.first + i
                {
                    p.rect(Rect::new(x + row.at(sel.start), y, s, LINE_HEIGHT * s), ink);
                }
            }
            let mut copy = g.copy();
            let hot = pointer.is_some_and(|pt| inside(copy, pt));
            copy.x -= frame.x;
            copy.y -= frame.y;
            if hot {
                p.rounded(
                    copy,
                    8. * s,
                    Color::hex(if dark { 0x333333 } else { 0xe5e5e5 }),
                );
            }
            toolbar::symbol(
                p,
                '\u{e647}',
                (copy.x + 15. * s, copy.y + 15. * s),
                20. * s,
                ink,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_single_web_link_can_be_opened() {
        assert!(url("https://example.org/中文").is_some());
        assert!(url("HTTP://example.org/").is_some());
        for text in [
            "file:///tmp/test",
            "javascript:0",
            "https://u@host.org/",
            "https://example.org/ more",
            "https://example.org/\nhttps://second.org/",
        ] {
            assert!(url(text).is_none());
        }
    }

    #[test]
    fn wraps_at_valid_utf8_boundaries_and_selects_whole_characters() {
        let text = "a汉字\n🙂!";
        let rows = lines(text, 20., |s| s.chars().count() as f32 * 10.);
        assert_eq!(rows.len(), 3);
        assert_eq!(&text[rows[0].start..rows[0].end()], "a汉");
        assert_eq!(&text[rows[2].start..rows[2].hit(11.)], "🙂");
    }

    #[test]
    fn wraps_words_and_crlf_without_losing_link_or_emoji_bytes() {
        let text = "one word\r\n中文🙂\nhttps://example.test";
        let rows = lines(text, 60., |s| s.chars().count() as f32 * 10.);
        let parts: Vec<_> = rows.iter().map(|r| &text[r.start..r.end()]).collect();
        assert_eq!(&parts[..3], &["one ", "word", "中文🙂"]);
        assert_eq!(parts[3..].concat(), "https://example.test");
        assert!(rows.iter().all(|r| r.width() <= 60.));
        assert_eq!(&text[word(text, 6)], "word");
        assert_eq!(&text[word(text, 10)], "中文");
        let url = "https://example.org/Xoop";
        let rows = lines(url, 23., |s| s.len() as f32);
        assert_eq!(&url[rows[1].start..], "Xoop");
    }

    fn sample(text: &str) -> Card {
        let mut card = Card::new(
            Region {
                x: 0,
                y: 0,
                w: 300,
                h: 90,
            },
            Rect::new(80., 120., 36., 36.),
            text.into(),
            None,
        );
        card.rows = lines(text, 210., |s| s.chars().count() as f32 * 10.);
        card.scale = 1.;
        card
    }

    #[test]
    fn moving_and_extending_the_selection_across_lines_keeps_the_caret_in_view() {
        let mut card = sample("a🙂\r\n测试\nword\nlast");
        card.selection = Some((1, 1));
        card.navigate(Key::Right, true, false);
        assert_eq!(card.selection(), "🙂");
        card.navigate(Key::Right, true, false);
        assert_eq!(card.selection(), "🙂\r\n");
        card.navigate(Key::End, true, true);
        assert_eq!(card.selection(), "🙂\r\n测试\nword\nlast");
        assert_eq!(card.first, 1);
        card.navigate(Key::Left, false, false);
        assert_eq!(card.selection, Some((1, 1)));
        assert_eq!(card.first, 0);
    }

    struct Popup(Card, Vec<Action>);
    impl cpui::App for Popup {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let g = Geometry {
                body: Rect::new(0., 0., 280., 80.),
                scale: 1.,
                below: false,
                x: 140.,
            };
            let pointer = ui.pointer();
            // CPUI can build the same frame again after clearing the input.
            // Record every dispatched action, including accidental duplicates.
            let action = self.0.input(ui, g, pointer, None);
            if action != Action::None {
                self.1.push(action);
            }
        }
    }

    #[test]
    fn link_requires_a_click_on_text_and_never_opens_on_drag_or_whitespace() {
        let mut app = Popup(sample("https://example.org"), vec![]);
        let mut cx = cpui::Context::new(cpui::Theme::dark());
        let mut view = cpui::Offscreen::new_transparent(280., 86., 1.).unwrap();
        for (start, end, expected) in [
            (15., 33., vec![]),
            (212., 212., vec![]),
            (19., 21., vec![Action::Open]),
        ] {
            cx.input.pointer = Some((start, 20.));
            cx.input.down = true;
            cx.input.pressed = true;
            cx.frame(&mut view, &mut app);
            assert!(app.1.is_empty());
            cx.input.pointer = Some((end, 20.));
            cx.input.down = false;
            cx.input.released = true;
            cx.frame(&mut view, &mut app);
            assert_eq!(std::mem::take(&mut app.1), expected);
        }
    }

    #[test]
    fn plain_text_scrolls_down_and_double_click_selects_only_a_word() {
        let mut app = Popup(sample("first\nhello world\nthird\nlast"), vec![]);
        let mut cx = cpui::Context::new(cpui::Theme::light());
        let mut view = cpui::Offscreen::new_transparent(280., 86., 1.).unwrap();
        cx.input.pointer = Some((22., 20.));
        cx.input.scroll = 42.;
        cx.frame(&mut view, &mut app);
        assert_eq!(app.0.first, 1);
        for _ in 0..2 {
            cx.input.pressed = true;
            cx.input.released = true;
            cx.frame(&mut view, &mut app);
        }
        assert_eq!(app.0.selection(), "hello");
        assert!(app.1.is_empty());
        cx.input.push_key(Key::Copy);
        cx.frame(&mut view, &mut app);
        assert_eq!(app.1, [Action::Selection]);
        cx.input.push_shortcut(cpui::Shortcut::command('a'));
        cx.frame(&mut view, &mut app);
        assert_eq!(app.0.selection(), app.0.text);
        assert_eq!(app.1, [Action::Selection]);
    }

    #[test]
    fn card_tracks_dpi_and_flips_below_near_screen_edge() {
        let rect = Rect::new(-200., 0., 1280., 720.);
        let screen = dock::Screen {
            bounds: rect,
            work: rect,
            scale: 1.5,
        };
        let g = Geometry::new(screen, Rect::new(-180., 13., 50., 50.));
        assert!(g.below);
        assert_eq!(g.body.x, -194.);
        assert_eq!((g.body.w, g.body.h), (420., 120.));
        assert_eq!((g.copy().w, g.copy().h), (45., 45.));
        let g = Geometry::new(screen, Rect::new(700., 500., 80., 80.));
        assert!(!g.below);
        assert_eq!(g.body.bottom(), 483.5);
    }
}
