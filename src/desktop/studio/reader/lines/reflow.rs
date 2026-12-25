//! The original reading view uses raw ink heights even when the overlay has
//! already fitted the text to a different size or width.
use super::*;

fn median_ink<'a>(rows: impl Iterator<Item = &'a Line>) -> Option<f32> {
    let heights = rows
        .map(|r| r.metrics.raw_ink)
        .filter(|&v| v >= 3.)
        .collect();
    metrics::median(heights)
}

// The readability adjustment and the limits are logical pixels. Everything
// else, including the input ink height, is in source pixels.
fn reading_size(ink: f32, wide: bool, dpi: f32, limit: f32) -> f32 {
    let (ratio, minimum) = if wide { (0.96, 13.) } else { (0.8, 12.) };
    (ink / (ratio * dpi) + 1.).clamp(minimum, limit) * dpi
}

fn paragraph_style(rows: &[Line], body: f32, dpi: f32) -> (f32, bool) {
    let content = rows.iter().filter(|line| !line.text.is_empty());
    let Some(first) = content.clone().next() else {
        return (body, false);
    };
    let size = median_ink(content.clone()).map_or(body, |ink| {
        reading_size(ink, first.text.chars().any(metrics::wide_char), dpi, 64.)
    });
    let bold = content.clone().filter(|line| line.metrics.bold).count();
    (size, 2 * bold >= content.count())
}

fn brightness(c: Color) -> f32 {
    0.299 * c.r + 0.587 * c.g + 0.114 * c.b
}

impl Document {
    pub(in crate::desktop::studio::reader) fn reflow(
        &mut self,
        dpi: f32,
        fonts: &cpui::FontSystem,
        original: Option<&Self>,
    ) {
        if self.rows.is_empty() {
            return;
        }
        let w = self.source_size.0.max(1) as f32;
        let h = self.source_size.1.max(1) as f32;
        let dpi = dpi.max(0.5);
        // On very narrow captures give the margins back to the text before
        // wrapping. The viewport only scrolls vertically.
        let margin = 14. * dpi;
        let width = (w - 2. * margin).max(80.).min(w);
        let left = (w - width) * 0.5;
        // The layout can already have collapsed several source regions
        // into one translation. Every source region still gets one vote.
        let source = &original.unwrap_or(self).rows;
        let body = reading_size(
            median_ink(source.iter()).unwrap_or_default(),
            self.rows
                .iter()
                .chain(source)
                .any(|r| r.text.chars().any(metrics::wide_char)),
            dpi,
            21.,
        );
        let mut votes = [0usize; 3];
        let mut light = 0;
        for line in source {
            light += usize::from(brightness(line.paper) > 128. / 255.);
            if !line.text.is_empty() {
                votes[line.metrics.align.min(2)] += 1;
            }
        }
        let [start, center, end] = votes;
        let alignment = if center > start && center >= end {
            0.5
        } else if end > start && end > center {
            1.
        } else {
            0.
        };
        let pale = light * 2 >= source.len();
        let paper = Color::hex(if pale { 0xffffff } else { 0x000000 });
        let neutral = Color::hex(if pale { 0x1f2328 } else { 0xe6edf3 });
        let mut rows = Vec::with_capacity(self.rows.len());
        let mut y = margin;
        let mut previous = None;
        let mut pending = String::new();
        for paragraph in self
            .rows
            .chunk_by(|a, b| a.metrics.paragraph == b.metrics.paragraph)
        {
            let (size, bold) = paragraph_style(paragraph, body, dpi);
            for line in paragraph {
                // Empty OCR lines have no glyphs to select. Carry their real
                // separators into the next selectable line instead.
                if line.text.is_empty() {
                    if line.separator == "\n" {
                        pending.push('\n');
                    }
                    continue;
                }
                if let Some(last) = previous {
                    y += if last == line.metrics.paragraph {
                        0.1 * body
                    } else {
                        body
                    };
                }
                previous = Some(line.metrics.paragraph);
                let mut row = line.clone();
                row.quad = None;
                row.angle = 0.;
                row.physical = None;
                row.vertical = false;
                row.stops.clear();
                row.selection = None;
                row.runs.clear();
                row.paper = paper;
                if (brightness(row.ink) - brightness(paper)).abs() < 0.45
                    || (row.ink.r - row.ink.g)
                        .abs()
                        .max((row.ink.g - row.ink.b).abs())
                        < 0.11
                {
                    row.ink = neutral;
                }
                row.metrics = metrics::Metrics::default();
                row.metrics.bold = bold;
                row.metrics.wide = true;
                row.metrics.em = 1.;
                let face = row.font(size);
                let m = fonts.metrics(face);
                let natural = m.ascent + m.descent;
                let parts = wrapped(fonts, face, &line.text, width);
                // A visual wrap has no logical separator. Keeping the original
                // slices also preserves whitespace and Unicode when copying.
                if !rows.is_empty() {
                    row.separator.insert_str(0, &pending);
                    pending.clear();
                }
                let mut top = y;
                let spacing = (body * 1.15).max(size);
                let height = if natural > 0. { natural } else { size * 1.6 };
                let measured = height * parts.len() as f32;
                for part in parts {
                    let free = (width - fonts.measure(face, part.trim_end())).max(0.);
                    let x = left + alignment * free;
                    row.raw = [x / w, top / h, (left + width) / w, (top + size) / h];
                    row.text.clear();
                    row.text.push_str(&pending);
                    pending.clear();
                    row.text.push_str(part);
                    rows.push(row.clone());
                    row.separator.clear();
                    top += spacing;
                }
                // The next OCR box starts after the measured text. Allow for
                // fixed internal line spacing when it runs beyond that box.
                y = (y + measured).max(top - spacing + size) + 2. * dpi;
            }
        }
        if let Some(last) = rows.last_mut() {
            last.text.push_str(&pending);
        } else {
            return;
        }
        self.rows = rows;
        self.backgrounds = vec![([0., 0., 1., 1.], paper, None)];
        self.scroll = 0.;
        self.max_scroll = ((y + margin) / h - 1.).max(0.);
        self.caret = None;
        self.marquee = None;
        self.sparse = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(width: u32, height: u32, text: &str) -> Document {
        let image = RgbaImage::from_pixel(width, height, image::Rgba([255; 4]));
        Document::from_ocr(&image, (text.into(), Vec::new()))
    }

    #[test]
    fn reflow_uses_raw_paragraph_medians_and_a_separate_body_limit() {
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        let mut doc = document(600, 500, "Title\n副标题\n正文\nbody");
        for (i, row) in doc.rows.iter_mut().enumerate() {
            row.metrics.raw_ink = [16., 40., 40., 2.9][i];
            row.metrics.ink = 100.;
            row.metrics.paragraph = [0, 0, 1, 2][i];
            row.metrics.bold = i == 0;
            row.metrics.align = [1, 1, 2, 2][i];
        }
        doc.reflow(1.5, &fonts, None);
        assert_eq!(doc.rows.len(), 4);
        for (i, row) in doc.rows.iter().enumerate() {
            let size = (row.raw[3] - row.raw[1]) * 500.;
            // Same paragraph uses the first row's script for both lines.
            let expected = [51.5, 51.5, 40. / 0.96 + 1.5, 21. * 1.5][i];
            assert!((size - expected).abs() < 0.001);
            assert_eq!(row.metrics.bold, i < 2);
            assert_eq!(row.metrics.em, 1.);
            assert!(row.metrics.wide);
            let width = fonts.measure(row.font(expected), &row.text);
            assert!((row.raw[0] * 600. + width / 2. - 300.).abs() < 0.01);
        }
        let top = |i: usize| doc.rows[i].raw[1] * 500.;
        assert!((top(0) - 21.).abs() < 0.001);
        assert!((top(2) - 2. * top(1) + top(0) - 0.9 * 31.5).abs() < 0.001);
    }

    #[test]
    fn reading_limits_are_in_logical_pixels() {
        assert_eq!(reading_size(3., false, 2., 64.), 24.);
        assert_eq!(reading_size(3., true, 2., 64.), 26.);
        assert_eq!(reading_size(300., true, 1.25, 64.), 80.);
        assert_eq!(reading_size(300., false, 1.25, 21.), 26.25);
    }

    #[test]
    fn scrolling_and_selecting_wrapped_text_preserve_logical_breaks() {
        let text = "•   A long line with a cafe\u{301} and spaces.  \n\n下一行文本。\nA_very_long_unbroken_word";
        let mut doc = document(100, 50, text);
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        doc.reflow(1., &fonts, None);
        assert!(doc.rows.len() > 4);
        assert!(doc.rows.windows(2).all(|p| p[0].raw[3] <= p[1].raw[1]));
        assert!(doc.max_scroll > 0.);
        assert_eq!(doc.backgrounds[0].0, [0., 0., 1., 1.]);
        assert_eq!(doc.all_text(), text);
        doc.scroll_translation(1_000_000., 50.);
        assert_eq!(doc.scroll, doc.max_scroll);
        doc.select_all();
        assert_eq!(doc.output(), text);
    }
}
