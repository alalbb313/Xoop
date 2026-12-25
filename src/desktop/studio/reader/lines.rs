//! The bitmap and OCR geometry never leave the capture session. Coordinates
//! are normalized, so a change of window or monitor scale only affects layout.
use super::*;
use crate::desktop::studio::translate::inline::flow::Flow;
mod colors;
mod export;
mod metrics;
mod placement;
mod reflow;
mod tilted;
mod vertical;

pub(super) type Point = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::desktop::studio) struct Caret(pub usize, pub usize);

#[derive(Clone)]
struct Line {
    raw: [f32; 4],
    quad: Option<capture::Quad>,
    angle: f32,
    // Synthetic fallback rectangles must not infer paragraph boundaries.
    physical: Option<Rect>,
    vertical: bool,
    separator: String,
    metrics: metrics::Metrics,
    runs: Vec<colors::Run>,
    paper: Color,
    ink: Color,
    text: String,
    rect: Rect,
    size: f32,
    stops: Vec<(usize, f32)>,
    selection: Option<(usize, usize)>,
}

impl Line {
    fn layout(&mut self, p: &Painter<'_>, (w, h): Point) {
        let [x, y, r, b] = self.raw;
        let rect = Rect::new(x * w, y * h, ((r - x) * w).max(1.), ((b - y) * h).max(1.));
        let (rect, angle) = self.quad.map_or((rect, 0.), |q| tilted::frame(q, (w, h)));
        self.angle = angle;
        let rect = self.metrics.text_box(rect);
        if rect.w == self.rect.w && rect.h == self.rect.h && !self.stops.is_empty() {
            self.rect = rect;
            return;
        }
        self.rect = rect;
        if self.vertical {
            self.layout_column();
            return;
        }
        self.size = self.font_size(rect.h);
        // A calibrated run is already fitted in source pixels. The only
        // width-only estimate is for providers with no spatial information.
        if self.metrics.em == 0. {
            let width = p.measure(self.font(self.size), self.text.trim_end());
            if width > rect.w && width > 0. {
                self.size = (self.size * rect.w / width).max(1.);
            }
        }
        let font = self.font(self.size);
        self.stops.clear();
        let mut offset = 0.;
        for (i, c) in self.text.char_indices() {
            self.stops.push((i, offset));
            offset += p.measure(font, c.encode_utf8(&mut [0; 4]));
        }
        let measured = p.measure(font, &self.text);
        if offset > 0. {
            for (_, stop) in &mut self.stops {
                *stop *= measured / offset;
            }
        }
        self.stops.push((self.text.len(), measured));
    }
    fn advance(&self, byte: usize) -> f32 {
        (if self.vertical {
            self.rect.y
        } else {
            self.rect.x
        }) + self
            .stops
            .binary_search_by_key(&byte, |(b, _)| *b)
            .ok()
            .map_or(0., |i| self.stops[i].1)
    }
    fn hit(&self, point: f32) -> usize {
        let distance = point
            - if self.vertical {
                self.rect.y
            } else {
                self.rect.x
            };
        for pair in self.stops.windows(2) {
            if distance < (pair[0].1 + pair[1].1) * 0.5 {
                return pair[0].0;
            }
        }
        self.text.len()
    }
    fn range(&mut self, a: usize, b: usize) {
        self.selection = (a < b).then_some((a, b));
    }
    fn cover(&self, p: &mut Painter<'_>, ms: f32, editing: bool) {
        let opacity = ((ms - 140.) / 120.).clamp(0., 1.);
        if opacity > 0. && (!self.metrics.keep_pixels || self.selection.is_some() || editing) {
            let rect = self.rect;
            let paper = self.metrics.paper(rect);
            let pad = if self.angle == 0. {
                (paper.w.min(paper.h) * 0.08).clamp(2., 4.)
            } else {
                0.
            };
            self.paint_rect(p, paper.inset(-pad, -pad), self.paper.alpha(opacity));
        }
    }

    fn draw(
        &self,
        p: &mut Painter<'_>,
        ms: f32,
        caret: Option<usize>,
        preedit: &str,
        density: f32,
    ) {
        let rect = self.rect;
        let opacity = ((ms - 140.) / 120.).clamp(0., 1.);
        if self.metrics.keep_pixels && self.selection.is_none() && caret.is_none() {
            return;
        }
        if opacity > 0. {
            if self.vertical {
                self.draw_column(p, opacity, caret, preedit);
            } else {
                self.draw_baseline(p, opacity, caret, preedit, density);
            }
        }
        if ms > 0. && ms < 270. {
            let alpha = (ms / 55.).min(1.).min((270. - ms) / 130.);
            tilted::pulse(p, rect, self.angle, alpha);
        }
    }

    fn draw_baseline(
        &self,
        p: &mut Painter<'_>,
        opacity: f32,
        caret: Option<usize>,
        preedit: &str,
        density: f32,
    ) {
        let rect = self.rect;
        let font = self.font(self.size);
        let y = self.top();
        let draw = |p: &mut Painter<'_>, text: &str, x: f32, ink: Color| {
            if self.angle == 0. {
                p.text(font, (x, y), text, ink.alpha(opacity));
                return;
            }
            let mid = self.screen((x + p.measure(font, text) * 0.5, y + self.size * 0.625));
            crate::desktop::board::draw_ocr_run(
                p,
                font,
                text,
                mid,
                (self.angle, density),
                ink,
                opacity,
            );
        };
        if let Some((a, b)) = self.selection {
            let (left, right) = (self.advance(a), self.advance(b));
            self.paint_rect(
                p,
                Rect::new(left, rect.y, (right - left).max(1.), rect.h),
                Color::hex(0x1890ff).alpha(opacity),
            );
        }
        self.paint_runs(|text, x, ink| draw(p, text, x, ink));
        if let Some(offset) = caret {
            let x = self.advance(offset);
            let a = self.screen((x, y));
            let b = self.screen((x, y + self.size));
            let top = if self.angle == 0. { y } else { b.1 - self.size };
            p.ime_caret(Rect::new(b.0, top, 1., self.size));
            if !preedit.is_empty() {
                let width = p.measure(font, preedit);
                self.paint_rect(p, Rect::new(x, y, width, self.size), self.paper);
                draw(p, preedit, x, self.ink);
                p.line(b, self.screen((x + width, y + self.size)), 1., ACCENT);
            }
            p.line(a, b, 1., ACCENT);
        }
    }
}

#[derive(Clone, Default)]
pub(in crate::desktop::studio) struct Document {
    rows: Vec<Line>,
    source_size: (u32, u32),
    block_left: f32,
    density: f32,
    pub caret: Option<Caret>,
    pub marquee: Option<Rect>,
    pub sparse: bool,
    pub(super) edited: bool,
    // Source-paper rectangles stay put while overflow in translated
    // paragraphs scrolls. Normalized offsets also apply at export DPI.
    backgrounds: Vec<([f32; 4], Color, Option<capture::Quad>)>,
    scroll: f32,
    max_scroll: f32,
}

// CPUI produces clusters in visual order. Choose breaks in logical order
// so even a mixed RTL/LTR selection round-trips its original UTF-8 bytes.
fn wrapped<'a>(
    fonts: &cpui::FontSystem,
    font: Font,
    text: &'a str,
    available: f32,
) -> Vec<&'a str> {
    let available = available.max(1.);
    if fonts.measure(font, text.trim_end()) <= available {
        return vec![text];
    }
    let mut clusters = Vec::new();
    fonts.clusters(font, text, cpui::TextDirection::of(text), |c| {
        clusters.push((c.range.start, c.width));
    });
    clusters.sort_unstable_by_key(|&(byte, _)| byte);
    let mut parts = Vec::new();
    let (mut width, mut start, mut boundary) = (0., 0, None);
    let mut previous = None::<char>;
    for (i, advance) in clusters {
        let Some(c) = text[i..].chars().next() else {
            continue;
        };
        if i > start
            && !c.is_whitespace()
            && previous.is_some_and(|p| {
                p.is_whitespace()
                    || ((metrics::wide_char(c) || metrics::wide_char(p))
                        && !"，、。！？：；”）》】,.;:!?)]}".contains(c)
                        && !"“（《【([{".contains(p))
            })
        {
            boundary = Some((i, width));
        }
        if width + advance > available && advance > 0. && i > start && !c.is_whitespace() {
            if let Some((end, used)) = boundary.take() {
                parts.push(&text[start..end]);
                start = end;
                width -= used;
            }
            // Unbroken URLs and long words can exceed a whole line.
            if width + advance > available && i > start {
                parts.push(&text[start..i]);
                start = i;
                width = 0.;
            }
        }
        width += advance;
        previous = Some(c);
    }
    parts.push(&text[start..]);
    parts
}

impl Document {
    // WinPin overlays a transparent text layer. Only the user's selection
    // is painted, so a recognition error never changes the pinned pixels.
    pub fn draw_pin_selection(&mut self, p: &mut Painter<'_>) {
        let size = p.size();
        for line in &mut self.rows {
            line.layout(p, size);
            // The pin's selection must cover the original glyph run even
            // if the fallback UI font has narrower advances.
            if !line.vertical
                && let Some(&(_, measured)) = line.stops.last()
                && measured > 0.
                && (measured - line.metrics.pin_width(line.rect)).abs() > 0.01
            {
                let target = line.metrics.pin_width(line.rect);
                for (_, x) in &mut line.stops {
                    *x *= target / measured;
                }
            }
            if let Some((a, b)) = line.selection {
                let mut area = line.rect;
                if let Some((top, height)) = line.metrics.pin_band {
                    area.y += top * area.h;
                    area.h *= height;
                }
                let start = line.advance(a);
                let length = (line.advance(b) - start).max(1.);
                line.paint_rect(
                    p,
                    if line.vertical {
                        Rect::new(area.x, start, area.w, length)
                    } else {
                        Rect::new(start, area.y, length, area.h)
                    },
                    Color::hex(0x1890ff).alpha(115. / 255.),
                );
            }
        }
        if let Some(r) = self.marquee {
            marquee(p, r);
        }
    }

    pub fn near_text(&self, (x, y): Point) -> bool {
        self.rows.iter().any(|r| {
            let (u, v) = r.local((x, y));
            r.rect.inset(-20., -20.).contains(u, v)
        })
    }

    #[cfg(test)]
    pub fn from_ocr(src: &RgbaImage, (text, bounds): (String, Vec<Option<[f32; 4]>>)) -> Self {
        let regions = bounds
            .into_iter()
            .map(|b| {
                b.map(|bounds| capture::OcrRegion {
                    bounds,
                    quad: None,
                    vertical: false,
                })
            })
            .collect();
        Self::from_regions(src, (text, regions))
    }

    pub fn from_regions(
        src: &RgbaImage,
        (text, bounds): (String, Vec<Option<capture::OcrRegion>>),
    ) -> Self {
        let n = text.lines().count().max(1);
        let mut rows: Vec<Line> = text
            .lines()
            .enumerate()
            .map(|(i, line)| {
                let region = bounds.get(i).copied().flatten();
                let quad = region.and_then(|r| r.quad);
                let located = region
                    .map(|r| r.bounds)
                    .filter(|&[l, t, r, b]| l < r && t < b);
                let area = located.unwrap_or([
                    0.025,
                    (i as f32 + 0.07) / n as f32,
                    0.975,
                    (i as f32 + 0.93) / n as f32,
                ]);
                let (paper, ink, runs) = colors::sample(src, area, quad);
                let physical = located.map(|[x, y, r, b]| {
                    let (w, h) = (src.width() as f32, src.height() as f32);
                    Rect::new(x * w, y * h, (r - x) * w, (b - y) * h)
                });
                Line {
                    raw: area,
                    quad,
                    angle: 0.,
                    physical,
                    vertical: quad.is_none()
                        && (physical.is_some_and(|rect| vertical::column(rect, line))
                            || region.is_some_and(|r| r.vertical)
                                && line.chars().filter(|c| !c.is_whitespace()).nth(1).is_some()),
                    separator: "\n".into(),
                    metrics: metrics::Metrics::default(),
                    runs,
                    paper,
                    ink,
                    text: line.into(),
                    rect: Rect::new(0., 0., 0., 0.),
                    size: 0.,
                    stops: Vec::new(),
                    selection: None,
                }
            })
            .collect();
        metrics::calibrate(src, &mut rows);
        Self {
            rows,
            source_size: src.dimensions(),
            ..Default::default()
        }
    }
    fn flow(&self) -> Flow {
        tilted::flow(
            &self.rows,
            (self.source_size.0 as f32, self.source_size.1 as f32),
        )
    }

    pub fn translation_input(&self) -> String {
        // The layout keeps the marker and reinstates it locally. Providers
        // otherwise tend to drop, duplicate or translate list punctuation.
        self.flow()
            .input()
            .split('\n')
            .map(|line| {
                let plain = line.trim_start_matches(metrics::MARKERS).trim_start();
                if plain.is_empty() { line } else { plain }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    // Recreate exactly the same groups from pristine OCR for both launch
    // and completion. Neither editing a result nor a DPI change affects them.
    #[cfg(test)]
    pub fn translated(&self, text: &str) -> Option<Self> {
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).ok()?;
        let mut source = self.clone();
        if source.density == 0. {
            source.fit_source_at(&fonts, 1.);
        }
        source.translated_with_fonts(text, &fonts, false)
    }

    pub fn scroll_translation(&mut self, delta: f32, height: f32) {
        if self.max_scroll > 0. && height > 0. {
            self.scroll = (self.scroll + delta / height).clamp(0., self.max_scroll);
        }
    }

    // During translation the OCR boxes pulse without painting the source
    // text over the image. Each 660 ms cycle starts with the first line.
    pub fn draw_wait(&self, p: &mut Painter<'_>, elapsed: Duration) {
        let (w, h) = p.size();
        let phase = (elapsed.as_secs_f32() * 1000.) % 660.;
        let step = (200. / self.rows.len().saturating_sub(1).max(1) as f32).min(20.);
        for (i, line) in self.rows.iter().enumerate() {
            let time = phase - i as f32 * step;
            if time <= 0. || time >= 270. {
                continue;
            }
            let [x, y, r, b] = line.raw;
            let rect = Rect::new(x * w, y * h, ((r - x) * w).max(1.), ((b - y) * h).max(1.));
            let (rect, angle) = line.quad.map_or((rect, 0.), |q| tilted::frame(q, (w, h)));
            tilted::pulse(
                p,
                rect,
                angle,
                (time / 55.).min(1.).min((270. - time) / 130.),
            );
        }
    }

    pub fn draw(&mut self, p: &mut Painter<'_>, ms: f32, preedit: &str, density: f32) {
        let size = p.size();
        self.draw_slice(p, ms, preedit, size, 0., density);
    }

    // Both the viewport and each export strip use one crop-sized coordinate
    // system. The background stays fixed while the text follows the wheel.
    fn draw_slice(
        &mut self,
        p: &mut Painter<'_>,
        ms: f32,
        preedit: &str,
        size: Point,
        top: f32,
        density: f32,
    ) {
        let visible_height = p.size().1;
        // Even if a translation only takes one line, every source rectangle
        // must be fully erased before the last scheduled animation frame.
        let layers = self.rows.len().max(self.backgrounds.len());
        let step = (200. / layers.saturating_sub(1).max(1) as f32).min(20.);
        for (i, ([x, y, r, b], color, quad)) in self.backgrounds.iter().copied().enumerate() {
            let opacity = ((ms - i as f32 * step - 140.) / 120.).clamp(0., 1.);
            if opacity > 0. {
                if let Some(q) = quad {
                    tilted::paper(p, q, size, top, color.alpha(opacity));
                    continue;
                }
                let area = Rect::new(
                    x * size.0,
                    y * size.1 - top,
                    (r - x) * size.0,
                    (b - y) * size.1,
                );
                p.rect(area.inset(-0.75, -0.75), color.alpha(opacity));
            }
        }
        for (i, line) in self.rows.iter_mut().enumerate() {
            line.layout(p, size);
            line.rect.y -= self.scroll * size.1 + top;
            let visual = line.visual();
            if visual.bottom() < -2. || visual.y > visible_height + 2. {
                continue;
            }
            line.cover(
                p,
                ms - i as f32 * step,
                self.caret.is_some_and(|p| p.0 == i),
            );
        }
        // Paint all paper before any glyphs. Closely spaced rows may have
        // overlapping padded backgrounds, especially in the reading view.
        for (i, line) in self.rows.iter().enumerate() {
            let visual = line.visual();
            if visual.bottom() < -2. || visual.y > visible_height + 2. {
                continue;
            }
            line.draw(
                p,
                ms - i as f32 * step,
                self.caret.filter(|p| p.0 == i).map(|p| p.1),
                preedit,
                density,
            );
        }
        if let Some(r) = self.marquee {
            marquee(p, r);
        }
    }
    pub fn hit(&self, (x, y): Point, nearest: bool) -> Option<Caret> {
        self.rows
            .iter()
            .enumerate()
            .map(|(i, r)| (i, r, r.local((x, y))))
            .filter(|(_, r, (x, y))| nearest || r.rect.inset(-4., -4.).contains(*x, *y))
            .min_by_key(|(_, r, (x, y))| {
                let (x, y) = (*x, *y);
                let rect = r.rect;
                let dy = (y - y.clamp(rect.y, rect.bottom())).abs();
                let dx = (x - x.clamp(rect.x, rect.right())).abs();
                (if r.vertical {
                    dx * 50. + dy
                } else {
                    dy * 50. + dx
                }) as u32
            })
            .map(|(i, r, (x, y))| Caret(i, r.hit(if r.vertical { y } else { x })))
    }
    pub fn selected(&self) -> bool {
        self.rows.iter().any(|r| r.selection.is_some())
    }
    fn collect_text(&self, selected: bool) -> String {
        let mut result = String::new();
        let mut previous = None;
        for (i, row) in self.rows.iter().enumerate() {
            let text = if selected {
                let Some((a, b)) = row.selection else {
                    continue;
                };
                &row.text[a..b]
            } else {
                row.text.as_str()
            };
            // An empty continuation contributes no logical line break.
            if text.is_empty() && row.separator != "\n" {
                continue;
            }
            if let Some(last) = previous {
                result.push_str(if last + 1 == i && !(selected && self.sparse) {
                    &row.separator
                } else {
                    "\n"
                });
            }
            result.push_str(text);
            previous = Some(i);
        }
        result
    }
    pub fn all_text(&self) -> String {
        self.collect_text(false)
    }

    pub fn output(&self) -> String {
        self.collect_text(self.selected() || self.sparse)
    }
    pub fn select(&mut self, from: Caret, to: Caret) {
        if from.0 != to.0 && self.column_selection(from, to) {
            return;
        }
        self.sparse = false;
        self.caret = (from == to).then_some(to);
        let (a, b) = (from.min(to), from.max(to));
        for (i, r) in self.rows.iter_mut().enumerate() {
            if i >= a.0 && i <= b.0 {
                r.range(
                    if i == a.0 { a.1 } else { 0 },
                    if i == b.0 { b.1 } else { r.text.len() },
                );
            } else {
                r.selection = None;
            }
        }
    }
    pub fn select_all(&mut self) {
        self.sparse = false;
        self.caret = None;
        for r in &mut self.rows {
            r.range(0, r.text.len());
        }
    }
    pub fn select_box(&mut self, from: Point, to: Point) {
        self.select_box_scaled(from, to, 1.);
    }
    pub fn select_box_scaled(&mut self, from: Point, to: Point, scale: f32) {
        let rect = Rect::new(
            from.0.min(to.0),
            from.1.min(to.1),
            (from.0 - to.0).abs(),
            (from.1 - to.1).abs(),
        );
        self.sparse = rect.w.hypot(rect.h) * scale >= 4.;
        self.marquee = self.sparse.then_some(rect);
        self.caret = None;
        for r in &mut self.rows {
            if self.sparse && r.intersects(rect) {
                // Box selection selects entire intersected rows or columns.
                // A drag beginning on a glyph uses the text-selection path.
                r.range(0, r.text.len());
            } else {
                r.selection = None;
            }
        }
    }

    pub fn edit(&mut self, key: Option<Key>, input: &str) {
        if key.is_none() && input.is_empty() {
            return;
        }
        let mut caret = self.caret;
        let selected = self.selected();
        let moving = matches!(
            key,
            Some(Key::Left | Key::Right | Key::Home | Key::End | Key::Up | Key::Down)
        );
        for (i, line) in self.rows.iter_mut().enumerate() {
            let Some((a, b)) = line.selection.take() else {
                continue;
            };
            if caret.is_none() || key == Some(Key::Right) {
                caret = Some(Caret(i, if key == Some(Key::Right) { b } else { a }));
            }
            if !moving {
                self.edited = true;
                line.text.replace_range(a..b, "");
                line.metrics.keep_pixels = false;
                line.stops.clear();
            }
        }
        let Some(Caret(mut i, mut byte)) = caret else {
            return;
        };
        self.sparse = false;
        let n = self.rows.len();
        let line = &mut self.rows[i];
        let before = line.text[..byte]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let after = byte + line.text[byte..].chars().next().map_or(0, char::len_utf8);
        match key {
            Some(Key::Left) if !selected => byte = before,
            Some(Key::Right) if !selected => byte = after,
            Some(Key::Up) if line.vertical => byte = before,
            Some(Key::Down) if line.vertical => byte = after,
            Some(Key::Home) => byte = 0,
            Some(Key::End) => byte = line.text.len(),
            Some(Key::Up | Key::Down) => {
                let x = line.advance(byte);
                i = if key == Some(Key::Up) {
                    i.saturating_sub(1)
                } else {
                    (i + 1).min(n - 1)
                };
                byte = self.rows[i].hit(x);
            }
            Some(Key::Backspace) if !selected => {
                self.edited |= before != byte;
                line.text.replace_range(before..byte, "");
                byte = before;
                line.metrics.keep_pixels = false;
                line.stops.clear();
            }
            Some(Key::Delete) if !selected => {
                self.edited |= byte != after;
                line.text.replace_range(byte..after, "");
                line.metrics.keep_pixels = false;
                line.stops.clear();
            }
            None if !input.is_empty() => {
                let add: String = input
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(4096usize.saturating_sub(line.text.chars().count()))
                    .collect();
                self.edited |= !add.is_empty();
                line.text.insert_str(byte, &add);
                byte += add.len();
                line.metrics.keep_pixels = false;
                line.stops.clear();
            }
            _ => {}
        }
        self.caret = Some(Caret(i, byte));
        if self.max_scroll > 0. {
            let [_, top, _, bottom] = self.rows[i].raw;
            if top < self.scroll {
                self.scroll = top.max(0.);
            } else if bottom > self.scroll + 1. {
                self.scroll = (bottom - 1.).min(self.max_scroll);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn calibrated_source_and_translation_keep_their_ink_height_on_screen_and_export() {
        struct Overlay(Document);
        impl cpui::App for Overlay {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let (w, h) = ui.window_size();
                let density = ui.scale_factor();
                ui.canvas(w, h)
                    .paint(|p| self.0.draw(p, 1000., "", density));
            }
        }
        fn check_height(rows: impl Iterator<Item = u32>) {
            let mut rows = rows;
            let top = rows.next().expect("visible text");
            let height = rows.last().unwrap_or(top) + 1 - top;
            assert!(height.abs_diff(24) <= 2, "visible height {height}");
        }

        // A 20 px core becomes 23.6 px after fine stroke and Latin
        // compensation. Use different glyph counts to expose width scaling.
        let src = RgbaImage::from_fn(120, 80, |x, y| {
            let dark = (30..88).contains(&x) && (28..48).contains(&y);
            Rgba(if dark { [12, 12, 12, 255] } else { [255; 4] })
        });
        let mut source =
            Document::from_ocr(&src, ("WW".into(), vec![Some([0.10, 0.30, 0.90, 0.70])]));
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        source.fit_source_at(&fonts, 1.);
        let translated = source.translated_with_fonts("W", &fonts, false).unwrap();
        // Blank paper makes it impossible to count the original pixels.
        let paper = bitmap(RgbaImage::from_pixel(120, 80, Rgba([255; 4])));
        for doc in [source, translated] {
            let image = doc.composite(&paper).unwrap();
            check_height(
                image
                    .enumerate_pixels()
                    .filter_map(|(_, y, p)| (p[0] < 210).then_some(y)),
            );
            let mut overlay = Overlay(doc);
            for dpi in [1., 1.25, 1.5, 2.] {
                let mut view =
                    cpui::Offscreen::new_transparent(120. / dpi, 80. / dpi, dpi).unwrap();
                let mut ctx = cpui::Context::new(cpui::Theme::light());
                ctx.frame(&mut view, &mut overlay);
                let line = &overlay.0.rows[0];
                assert!(line.advance(line.text.len()) <= line.rect.right() + 0.5);
                let snap = view.snapshot();
                check_height(snap.pixels.iter().enumerate().filter_map(|(i, &px)| {
                    (px >> 24 > 200 && px & 255 < 210).then_some(i as u32 / snap.width)
                }));
            }
        }
    }

    #[test]
    fn pin_ocr_only_paints_the_selection_and_tracks_image_scaling() {
        struct Overlay(Document);
        impl cpui::App for Overlay {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let (w, h) = ui.window_size();
                ui.canvas(w, h).paint(|p| self.0.draw_pin_selection(p));
            }
        }
        let src = RgbaImage::from_pixel(400, 200, Rgba([255; 4]));
        let mut overlay = Overlay(Document::from_ocr(
            &src,
            ("abcd".into(), vec![Some([0.25, 0.25, 0.75, 0.50])]),
        ));
        let mut context = cpui::Context::new(cpui::Theme::dark());
        for w in [200, 400] {
            let mut view = cpui::Offscreen::new_transparent(w as f32, w as f32 / 2., 1.).unwrap();
            overlay.0.select(Caret(0, 0), Caret(0, 0));
            context.frame(&mut view, &mut overlay);
            assert!(view.snapshot().pixels.iter().all(|pixel| *pixel == 0));
            assert!(overlay.0.near_text((w as f32 * 0.25 - 6., w as f32 * 0.2)));
            assert!(!overlay.0.near_text((1., 1.)));
            overlay.0.select(Caret(0, 1), Caret(0, 3));
            assert_eq!(overlay.0.output(), "bc");
            overlay.0.select_all();
            context.frame(&mut view, &mut overlay);
            let frame = view.snapshot();
            assert_ne!(frame.pixels[(w / 5) * w + w * 3 / 4 - 2], 0);
            assert_eq!(frame.pixels[(w / 5) * w + w * 3 / 4 + 2], 0);
        }
    }

    #[test]
    fn translated_overflow_scrolls_clamps_and_preserves_every_character() {
        let src = RgbaImage::from_pixel(120, 50, Rgba([255; 4]));
        let doc = Document::from_ocr(&src, ("open".into(), vec![Some([0.05, 0.2, 0.95, 0.7])]));
        let text = "an exceptionally long line of translated text, 保留汉字阅读顺序，足够换行。";
        let mut output = doc.translated(text).unwrap();
        assert!(output.rows.len() > 1 && output.max_scroll > 0.);
        assert_eq!(output.all_text(), text);
        output.scroll_translation(10000., 50.);
        assert_eq!(output.scroll, output.max_scroll);
        output.select_all();
        assert_eq!(output.output(), text);
        output.scroll_translation(-10000., 50.);
        assert_eq!(output.scroll, 0.);
        assert_eq!(doc.output(), "open");
    }

    #[test]
    fn image_export_is_the_current_viewport_and_preserves_selection_and_scroll() {
        let src = RgbaImage::from_pixel(120, 50, Rgba([255; 4]));
        let doc = Document::from_ocr(&src, ("open".into(), vec![Some([0.05, 0.2, 0.95, 0.7])]));
        let text = "line ".repeat(225) + "end";
        let mut result = doc.translated(&text).unwrap();
        let source = bitmap(src);
        let first = result.composite(&source).unwrap();
        assert_eq!(first.dimensions(), (120, 50));
        assert!(first.pixels().any(|pixel| pixel[0] < 128));
        result.scroll_translation(1_000_000., 50.);
        let last = result.composite(&source).unwrap();
        assert_eq!(last.dimensions(), (120, 50));
        assert!(last.pixels().any(|pixel| pixel[0] < 128));
        assert_ne!(first, last);
        result.select_all();
        assert_eq!(result.composite(&source).unwrap(), last);
        assert_eq!(result.scroll, result.max_scroll);
        assert_eq!(result.output(), text);
        assert!(result.selected());
        // Off-screen content remains available to text copy but must not
        // enter the visible image or change the output height.
        result.rows[0].text = "hidden".into();
        assert_eq!(result.composite(&source).unwrap(), last);
        result.scroll_translation(-1_000_000., 50.);
        assert_ne!(result.composite(&source).unwrap(), first);
    }

    #[test]
    fn tall_viewports_keep_the_original_pixels_across_strip_edges() {
        let src = RgbaImage::from_fn(64, 2179, |x, y| {
            Rgba([x as u8, y as u8, (y / 256) as u8, 255])
        });
        let source = bitmap(src.clone());
        let output = Document::default().composite(&source).unwrap();
        assert_eq!(output, src);
    }

    #[test]
    fn overflow_in_one_column_does_not_shift_a_neighbour() {
        let src = RgbaImage::from_pixel(400, 250, Rgba([255; 4]));
        let doc = Document::from_ocr(
            &src,
            (
                "first\nsecond".into(),
                vec![Some([0.05, 0.2, 0.35, 0.3]), Some([0.55, 0.2, 0.85, 0.3])],
            ),
        );
        let output = doc
            .translated(&("a long line ".repeat(20) + "\nsecond"))
            .unwrap();
        assert!(output.max_scroll > 0.);
        assert_eq!(output.rows.last().unwrap().raw, [0.55, 0.2, 0.85, 0.3]);
    }

    #[test]
    fn vertical_columns_hit_and_select_utf8_cells_without_inserting_line_breaks() {
        let src = RgbaImage::from_pixel(200, 200, Rgba([255; 4]));
        let mut doc = Document::from_ocr(
            &src,
            (
                "天地玄黄\n宇宙洪荒".into(),
                vec![Some([0.4, 0.1, 0.5, 0.9]), Some([0.2, 0.1, 0.3, 0.9])],
            ),
        );
        for column in &mut doc.rows {
            assert!(column.vertical);
            column.rect = column.physical.unwrap();
            column.layout_column();
        }
        let from = doc.hit((50., 60.), false).unwrap();
        let to = doc.hit((90., 140.), false).unwrap();
        doc.select(from, to);
        assert_eq!(doc.output(), "地玄\n宙洪");
        doc.select_box_scaled((35., 65.), (43., 80.), 1.);
        assert_eq!(doc.output(), "宇宙洪荒");
        let text = "first column\nsecond column";
        let translated = doc.translated(text).unwrap();
        assert_eq!(translated.all_text(), text);
        assert!(translated.rows.iter().all(|row| !row.vertical));
        assert!(
            translated
                .rows
                .windows(2)
                .all(|pair| pair[0].raw[3] <= pair[1].raw[1])
        );
    }

    #[test]
    fn inline_translation_uses_visual_lines_and_copies_whole_paragraphs() {
        let image = RgbaImage::from_pixel(800, 400, Rgba([255; 4]));
        let original = "A line with\nseparate fragments\nand a soft wrap.\nFinal line.";
        let doc = Document::from_ocr(
            &image,
            (
                original.into(),
                vec![
                    Some([0.05, 0.1, 0.2, 0.15]),
                    Some([0.205, 0.1, 0.48, 0.15]),
                    Some([0.05, 0.17, 0.31, 0.22]),
                    Some([0.05, 0.275, 0.24, 0.325]),
                ],
            ),
        );
        assert_eq!(
            doc.translation_input(),
            "A line with separate fragments and a soft wrap.\nFinal line."
        );
        for result in [
            "一段需要自动换行的完整译文。\n最后一行。",
            "Keep   every original word together.\nDone.",
            "好\n结束",
        ] {
            let mut placed = doc.translated(result).unwrap();
            if result == "好\n结束" {
                assert_eq!(placed.rows.len(), 2);
                // The second source line is erased without a phantom text row.
                assert_eq!(placed.backgrounds.len(), 4);
                assert!((placed.rows[0].raw[2] - 0.48).abs() < 1e-5);
                assert_eq!(placed.rows[1].raw[1], 0.275);
            }
            assert_eq!(placed.output(), result);
            placed.select_all();
            assert_eq!(placed.output(), result);
            assert_eq!(placed.all_text(), result);
            assert_eq!(doc.output(), original);
        }
    }
}
