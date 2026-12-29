//! Fit one complete translated paragraph to the original physical line
//! rectangles. Only fall back to a wrapping block if a readable last row
//! cannot be made to fit. Never resize individual glyphs horizontally.
use super::*;
use metrics::{baseline, face, inset, wide_char};
use std::ops::Range;

fn comparable(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn envelope(group: &[Line], (w, h): Point) -> Rect {
    let [mut x, mut y, mut right, mut bottom] = group[0].raw;
    for line in &group[1..] {
        x = x.min(line.raw[0]);
        y = y.min(line.raw[1]);
        right = right.max(line.raw[2]);
        bottom = bottom.max(line.raw[3]);
    }
    Rect::new(
        x * w,
        y * h,
        ((right - x) * w).max(1.),
        ((bottom - y) * h).max(1.),
    )
}
fn normalized(area: Rect, (w, h): Point) -> [f32; 4] {
    [area.x / w, area.y / h, area.right() / w, area.bottom() / h]
}

#[derive(Clone, Copy)]
struct Slot<'a> {
    base: &'a Line,
    rect: Rect,
    pad: f32,
    right: f32,
}
impl Slot<'_> {
    fn width(&self) -> f32 {
        ((self.right - self.rect.x).max(self.rect.w) - self.pad * 2.).max(1.)
    }
}

// Resolve line breaks against the font's shaped clusters. The byte ranges
// stay in logical order even for bidirectional text.
fn take_prefix(fonts: &cpui::FontSystem, font: Font, text: &str, limit: f32) -> usize {
    if fonts.measure(font, text) <= limit {
        return text.len();
    }
    let mut ends = Vec::new();
    fonts.clusters(font, text, cpui::TextDirection::of(text), |c| {
        ends.push(c.range.end)
    });
    ends.sort_unstable();
    ends.dedup();
    ends.retain(|&end| end > 0 && end <= text.len() && text.is_char_boundary(end));
    if ends.is_empty() {
        return text.len();
    }
    let n = ends.partition_point(|&i| fonts.measure(font, &text[..i]) <= limit);
    let take = ends[n.saturating_sub(1)];
    let halfway = text[..take].encode_utf16().count() / 2;
    for &i in ends[..n].iter().rev().take(12) {
        if text[..i].encode_utf16().count() < halfway {
            break;
        }
        if text[i..].starts_with(' ')
            || text[..i].ends_with(|c: char| {
                c.is_whitespace() || "，。、；：！？,.;:!?)）】」』".contains(c)
            })
        {
            return i;
        }
    }
    take
}

struct ParagraphFit {
    wide: bool,
    bold: bool,
    em: f32,
    width: f32,
    min_read: f32,
    dpi: f32,
    source_em: f32,
}
impl ParagraphFit {
    fn measure(
        fonts: &cpui::FontSystem,
        group: &[Line],
        text: &str,
        dpi: f32,
        area: Rect,
        body_ink: f32,
    ) -> Self {
        let first = &group[0];
        let wide = text.chars().any(wide_char);
        let bold = first.metrics.bold
            && (group.len() == 1 || (body_ink > 3. && typical_ink(group) > body_ink * 1.2));
        let probe = 32. * dpi;
        let ink = fonts.ink_bounds(face(wide, bold, probe), text);
        let src = first.physical.unwrap_or(area);
        let target = if first.vertical {
            (src.w * 0.72).max(1.)
        } else if first.metrics.ink > 1. {
            first.metrics.ink
        } else {
            src.h
        };
        let src_wide = first.metrics.wide;
        let f = (target * if src_wide { 0.98 / 0.96 } else { 1. / 0.8 }).clamp(7., 300.);
        let w = fonts.measure(first.font(f), &first.text);
        let source_em =
            (f * (src.w / w.max(1.)).clamp(0.5, 1.) * if !wide && src_wide { 0.95 } else { 1. })
                .max(7.);
        let em = if first.physical.is_none() {
            let units = fonts.measure(first.font(probe), &first.text) / probe;
            area.h.min((area.w / units.max(1.)).clamp(11., 144.))
        } else if let Some(bounds) = ink {
            probe * target / bounds.h
        } else {
            source_em
        }
        .clamp(7., 300.);
        Self {
            wide,
            bold,
            em,
            source_em,
            dpi,
            width: ink.map_or(0., |r| r.w * em / probe),
            min_read: (if wide { 13. } else { 11. }) * dpi,
        }
    }

    fn split<'a>(
        &self,
        fonts: &cpui::FontSystem,
        slots: &[Slot<'_>],
        mut text: &'a str,
    ) -> Option<Vec<(&'a str, f32)>> {
        let capacity = slots.iter().map(Slot::width).sum::<f32>();
        let mut em = self.em;
        if self.width > capacity && capacity > 1. {
            em = (em * capacity / self.width)
                .max(self.min_read.max(7.))
                .min(em);
        }
        let mut result = Vec::new();
        for (i, slot) in slots.iter().enumerate() {
            if text.is_empty() {
                break;
            }
            let limit = slot.width().max(4.);
            if i + 1 == slots.len() {
                let width = |size| fonts.measure(face(self.wide, self.bold, size), text);
                // A single UI label has no second slot. Permit a modest
                // reduction before moving the remaining text to a new row.
                let floor = if slots.len() == 1 {
                    (8. * self.dpi).max(self.em * 0.45).min(self.min_read)
                } else {
                    self.min_read
                };
                while em > floor && width(em) > limit {
                    let next = (em * 0.92).max(floor);
                    if next >= em - 0.01 {
                        break;
                    }
                    em = next;
                }
                if width(em) > limit {
                    return None;
                }
                result.push((text, em));
                break;
            }
            let take = take_prefix(fonts, face(self.wide, self.bold, em), text, limit);
            result.push((&text[..take], em));
            text = &text[take..];
        }
        Some(result)
    }
}

impl Line {
    fn translate_y(&mut self, offset: f32) {
        self.raw[1] += offset;
        self.raw[3] += offset;
        if let Some(q) = &mut self.quad {
            for (_, y) in q {
                *y += offset;
            }
        }
    }

    fn fragment(&self, text: &str, first: bool) -> Self {
        let mut line = self.clone();
        line.metrics.icon_end = 0.;
        line.physical = None;
        line.quad = None;
        line.vertical = false;
        line.text = text.into();
        line.runs.clear();
        line.angle = 0.;
        line.metrics.wide = text.chars().any(wide_char);
        line.metrics.left = 0.;
        line.metrics.right = 0.;
        line.metrics.offset = 0.;
        line.stops.clear();
        line.selection = None;
        line.separator = if first { "\n".into() } else { String::new() };
        line
    }
}

impl Slot<'_> {
    fn place(
        &self,
        fonts: &cpui::FontSystem,
        text: &str,
        em: f32,
        first: bool,
        shift: f32,
        size: Point,
    ) -> Line {
        let mut line = self.base.fragment(text, first);
        let mut area = self.rect;
        let height = if self.base.metrics.ink > 1. {
            self.base.metrics.ink
        } else {
            (area.h - 2. * self.pad).max(1.)
        };
        let font = line.font(em);
        let width = fonts.measure(font, text);
        let ink_h = fonts
            .ink_bounds(font, text)
            .map_or(em * if line.metrics.wide { 0.96 } else { 0.8 }, |r| r.h);
        let scale = (self.width() / width.max(1.))
            .min(height / ink_h.max(1.))
            .min(1.);
        let f = em * scale;
        let font = line.font(f);
        // Extend the selection and hit area only as far as the new text.
        // Any remaining empty paper is still part of the underlying image.
        area.w = area
            .w
            .max(fonts.measure(font, text).min(self.width()) + self.pad * 2.);
        area.y += shift;
        line.raw = normalized(area, size);
        line.metrics.em = f / area.h;
        line.metrics.left = self.pad / area.w;
        let top = if self.base.metrics.raw_ink > 0. {
            self.base.metrics.raw_top
        } else {
            self.pad
        };
        line.metrics.offset = if let Some(bounds) = fonts.ink_bounds(font, text) {
            (top - baseline(fonts, font) - bounds.y).round() / area.h
        } else {
            let natural = fonts.metrics(font);
            (self.pad + (height - natural.ascent - natural.descent) * 0.5).round() / area.h
        };
        line
    }
}

fn typical_ink(rows: &[Line]) -> f32 {
    metrics::median(
        rows.iter()
            .map(|r| r.metrics.ink)
            .filter(|&v| v >= 3.)
            .collect(),
    )
    .unwrap_or_default()
}

impl Document {
    // Limit a longer Western translation to the blank space before the
    // next column. CJK text stays in the source paragraph's width.
    fn block(&self, range: Range<usize>, mut area: Rect, fit: &ParagraphFit) -> Rect {
        let first = &self.rows[range.start];
        let right = area.right();
        let width = self.source_size.0 as f32;
        if let Some(x) = first.metrics.bullet_x {
            area.x = x * width;
        } else if first.metrics.align == 0
            && area.x > self.block_left
            && area.x - self.block_left <= 3. * fit.source_em
        {
            area.x = self.block_left;
        }
        area.w = (right - area.x).max(1.);
        if !fit.wide {
            let mut limit = width.min(area.x + (area.w * 1.6).max(area.w + 8. * fit.source_em));
            for row in &self.rows[range.clone()] {
                if row.metrics.blank_right > 0. {
                    limit = limit.min(row.metrics.blank_right);
                }
            }
            for (i, line) in self.rows.iter().enumerate() {
                if range.contains(&i) {
                    continue;
                }
                let Some(r) = line.physical else { continue };
                if r.x > area.x + 0.5 && r.bottom() > area.y && r.y < area.bottom() {
                    limit = limit.min(r.x);
                }
            }
            area.w = area.w.max(limit - area.x);
        }
        area
    }

    pub(in crate::desktop::studio::reader) fn translated_with_fonts(
        &self,
        text: &str,
        fonts: &cpui::FontSystem,
        reflow: bool,
    ) -> Option<Self> {
        let size = (
            self.source_size.0.max(1) as f32,
            self.source_size.1.max(1) as f32,
        );
        let dpi = self.density.max(0.5);
        let mut out = Self {
            source_size: self.source_size,
            density: dpi,
            ..Default::default()
        };
        let mut shift = 0.;
        let mut previous = 0.;
        let body = typical_ink(&self.rows);
        let groups = self.flow().paragraphs(text)?;
        let scales = (!reflow && self.rows.iter().any(|r| r.quad.is_some()))
            .then(|| tilted::scales(&groups, size, fonts, dpi, &self.rows));
        let mut paragraphs = groups.into_iter().peekable();
        while let Some(mut para) = paragraphs.next() {
            let start = para.rows.first()?.start;
            let first = &self.rows[start];
            let mut text = para.text.to_owned();
            if first.vertical && !reflow {
                while let Some(next) =
                    paragraphs.next_if(|next| self.rows[next.rows[0].start].vertical)
                {
                    text.push('\n');
                    text.push_str(next.text);
                    para.rows.extend(next.rows);
                }
            }
            let range = start..para.rows.last()?.end;
            let group = &self.rows[range.clone()];
            if first.metrics.bullet_x.is_some() && !text.is_empty() {
                text = format!(
                    "•  {}",
                    text.trim_start_matches(metrics::MARKERS).trim_start()
                );
            }
            if reflow {
                // One logical line per paragraph. Do not feed fitted fragments
                // back into the reader's independent font-size calculation.
                let mut row = first.fragment(&text, true);
                row.metrics.paragraph = start;
                row.metrics.raw_ink = metrics::median(
                    group
                        .iter()
                        .map(|r| r.metrics.raw_ink)
                        .filter(|&v| v >= 3.)
                        .collect(),
                )
                .unwrap_or_default();
                row.metrics.bold =
                    group.iter().filter(|r| r.metrics.bold).count() * 2 >= group.len();
                out.rows.push(row);
                continue;
            }
            let area = envelope(group, size);
            if area.y + 1. < previous || area.y >= previous + shift + 2. {
                shift = 0.;
            }
            previous = area.bottom();
            let original = group.iter().map(|r| r.text.as_str()).collect::<String>();
            if comparable(&text) == comparable(&original)
                && group.iter().all(|r| r.physical.is_some())
            {
                // No translation (e.g. product names). Leave the source pixels
                // alone and keep a selectable layer over each original box.
                let mut rest = text.as_str();
                for (i, base) in group.iter().enumerate() {
                    let mut row = base.clone();
                    let n = base.text.chars().filter(|c| !c.is_whitespace()).count();
                    let cut = if i + 1 == group.len() {
                        rest.len()
                    } else {
                        rest.char_indices()
                            .filter(|(_, c)| !c.is_whitespace())
                            .nth(n)
                            .map_or(rest.len(), |(i, _)| i)
                    };
                    row.text = rest[..cut].into();
                    rest = &rest[cut..];
                    if i > 0 {
                        row.separator.clear();
                    }
                    row.stops.clear();
                    row.runs.clear();
                    row.metrics.keep_pixels = shift == 0.;
                    if shift > 0. {
                        out.backgrounds.push((base.raw, base.paper, base.quad));
                        row.translate_y(shift / size.1);
                        out.max_scroll = out.max_scroll.max(row.raw[3] - 1.);
                    }
                    out.rows.push(row);
                }
                continue;
            }
            let first_background = out.backgrounds.len();
            out.backgrounds
                .extend(group.iter().map(|r| (r.raw, r.paper, r.quad)));
            if let Some(x) = first.metrics.bullet_x {
                out.backgrounds[first_background].0[0] = x;
            }
            let mut bottom = area.bottom() + shift;
            let mut block = false;
            if first.quad.is_some() && group.iter().all(|r| r.quad.is_some()) {
                let scale = scales.as_ref()?[start];
                for mut row in tilted::translated(group, size, &text, fonts, &self.rows, scale)? {
                    row.translate_y(shift / size.1);
                    bottom = bottom.max(row.raw[3] * size.1);
                    out.rows.push(row);
                }
                block = true;
            } else {
                let fit = ParagraphFit::measure(fonts, group, &text, dpi, area, body);
                let slots: Vec<_> = para
                    .rows
                    .iter()
                    .map(|range| {
                        let base = &self.rows[range.start];
                        let mut rect = envelope(&self.rows[range.clone()], size);
                        if let Some(x) = base.metrics.bullet_x {
                            let right = rect.right();
                            rect.x = x * size.0;
                            rect.w = (right - rect.x).max(1.);
                        }
                        Slot {
                            base,
                            rect,
                            pad: inset(rect),
                            right: self.rows[range.end - 1].metrics.blank_right,
                        }
                    })
                    .collect();
                let parts = if first.vertical {
                    None
                } else {
                    fit.split(fonts, &slots, &text)
                };
                if let Some(parts) = parts {
                    for (i, (slot, (part, em))) in slots.iter().zip(parts).enumerate() {
                        out.rows
                            .push(slot.place(fonts, part, em, i == 0, shift, size));
                    }
                } else {
                    let available = self.block(range, area, &fit);
                    let lines = fit.wrap_block(fonts, &slots, &text, available, shift, size);
                    if let Some(last) = lines.last() {
                        bottom = bottom.max(last.raw[3] * size.1);
                    }
                    out.rows.extend(lines);
                    block = true;
                }
            }
            if block {
                shift = shift.max(bottom - area.bottom());
            }
            out.max_scroll = out.max_scroll.max(bottom / size.1 - 1.);
        }
        // The bitmap stays fixed when the translation scrolls. A selectable
        // row can reuse the pixels only while its hit box also stays fixed.
        if out.max_scroll > 0. {
            for row in &mut out.rows {
                if row.metrics.keep_pixels {
                    out.backgrounds.push((row.raw, row.paper, row.quad));
                    row.metrics.keep_pixels = false;
                }
            }
        }
        Some(out)
    }
}

impl ParagraphFit {
    fn wrap_block(
        &self,
        fonts: &cpui::FontSystem,
        slots: &[Slot<'_>],
        text: &str,
        area: Rect,
        shift: f32,
        size: Point,
    ) -> Vec<Line> {
        let first = slots[0].base;
        let mut em = self.em;
        // Use the very same typeface as the width probe for block wrapping.
        let compose = |em| {
            let font = face(self.wide, self.bold, em);
            let metrics = fonts.metrics(font);
            let natural = (metrics.ascent + metrics.descent).max(1.);
            let mut rows = Vec::new();
            for paragraph in text.split('\n') {
                for (i, part) in wrapped(fonts, font, paragraph, area.w)
                    .into_iter()
                    .enumerate()
                {
                    rows.push((i == 0, part));
                }
            }
            (rows, natural)
        };
        if first.vertical {
            let fit_height = |mut px: f32, floor: f32, steps| {
                for _ in 0..steps {
                    let (parts, advance) = compose(px);
                    let height = parts.len() as f32 * advance;
                    if height <= area.h || px <= floor {
                        break;
                    }
                    let next = (px * area.h / height * 0.97).max(floor);
                    if next >= px - 0.01 * self.dpi {
                        break;
                    }
                    px = next;
                }
                px
            };
            if self.wide {
                em = fit_height(em, 8., 3);
            }
            em = em.min((0.55 * area.w).max(12. * self.dpi));
            em = fit_height(em, self.min_read.min(em), 8);
        }
        let (parts, natural) = compose(em);
        let font = face(self.wide, self.bold, em);
        let stride = if parts.len() <= slots.len() && area.h > 1. {
            let room = area.h / parts.len() as f32;
            let pitch = metrics::median(
                slots
                    .windows(2)
                    .map(|p| p[1].rect.y - p[0].rect.y)
                    .filter(|v| *v > 0.)
                    .collect(),
            );
            room.min(pitch.unwrap_or(room)).clamp(1.15 * em, 1.6 * em)
        } else {
            natural
        };
        let mut y = area.y + shift;
        if first.metrics.raw_ink > 0. && !first.vertical {
            if let Some(ink) = fonts.ink_bounds(font, text) {
                let top = baseline(fonts, font) + ink.y;
                if top > 0. {
                    y += (first.metrics.raw_top - top - shift).clamp(-em, em);
                }
            }
        }
        let mut rows = Vec::with_capacity(parts.len());
        for (start, part) in parts {
            let mut row = first.fragment(part, start);
            row.metrics.wide = self.wide;
            row.metrics.bold = self.bold;
            row.metrics.em = em / stride;
            if first.metrics.align == 1 {
                row.metrics.left =
                    (area.w - fonts.measure(font, part.trim_end())).max(0.) * 0.5 / area.w;
            }
            let bottom = y + stride;
            row.raw = [
                area.x / size.0,
                y / size.1,
                area.right() / size.0,
                bottom / size.1,
            ];
            rows.push(row);
            y = bottom;
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translated_labels_can_use_blank_paper_without_covering_a_neighbour() {
        let src = RgbaImage::from_pixel(600, 120, image::Rgba([255; 4]));
        let doc = Document::from_ocr(
            &src,
            (
                "短\nXoop".into(),
                vec![Some([0.05, 0.1, 0.12, 0.35]), Some([0.74, 0.1, 0.92, 0.35])],
            ),
        );
        let fitted = doc.translated("Preferences\nXoop").unwrap();
        assert_eq!(fitted.rows.len(), 2);
        assert!(fitted.rows[0].raw[2] > 0.12);
        assert!(fitted.rows[0].raw[2] <= 0.74);
        assert!(fitted.rows[1].metrics.keep_pixels);
        assert_eq!(fitted.all_text(), "Preferences\nXoop");
    }

    #[test]
    fn a_visual_wrap_is_not_a_logical_break_in_either_mode() {
        let src = RgbaImage::from_pixel(384, 160, image::Rgba([255; 4]));
        let mut doc = Document::from_ocr(
            &src,
            (
                "a long first line of text\nand the rest.".into(),
                vec![
                    Some([0.05, 0.10, 0.95, 0.25]),
                    Some([0.05, 0.30, 0.90, 0.45]),
                ],
            ),
        );
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        doc.rows[0].metrics.raw_ink = 13.;
        doc.rows[1].metrics.raw_ink = 15.;
        doc.fit_source_at(&fonts, 1.25);
        // Some system fonts can fit the original sentence into two slots
        // after the new layout borrows the blank space to their right.
        // Force an overflow even at the minimum readable Latin size.
        let sentence = "an especially long translation that needs more room than the original pair of boxes and must remain selectable.";
        let font = face(false, false, 11. * 1.25);
        let advance = fonts.measure(font, sentence);
        assert!(advance.is_finite() && advance > 0.);
        let page = src.width() as f32;
        let copies = (3. * page / advance).ceil() as usize;
        let paragraph = vec![sentence; copies].join(" ");
        let text = paragraph.as_str();
        assert!(fonts.measure(font, text) > 2. * page);
        let inline = doc.translated_with_fonts(text, &fonts, false).unwrap();
        assert!(
            inline.rows.len() > 2,
            "Expected overflow beyond the two original rows"
        );
        assert!(inline.rows.iter().all(|l| !l.metrics.wide));
        assert_eq!(inline.all_text(), text);
        let mut reader = doc.translated_with_fonts(text, &fonts, true).unwrap();
        assert_eq!(reader.rows.len(), 1);
        assert_eq!(reader.rows[0].metrics.raw_ink, 15.);
        reader.reflow(1.25, &fonts, Some(&doc));
        assert!(reader.rows.len() > 1);
        assert_eq!(reader.all_text(), text);
    }

    #[test]
    fn unchanged_text_only_reuses_pixels_if_its_box_stays_put() {
        let src = RgbaImage::from_pixel(256, 128, image::Rgba([255; 4]));
        let doc = Document::from_ocr(
            &src,
            (
                "Translate.\nXoop".into(),
                vec![Some([0.05, 0.1, 0.75, 0.3]), Some([0.05, 0.5, 0.75, 0.7])],
            ),
        );
        let still = doc.translated("OK\nXoop").unwrap();
        assert!(still.rows.last().unwrap().metrics.keep_pixels);
        let text = "an extended translation ".repeat(20) + "\nXoop";
        let shifted = doc.translated(&text).unwrap();
        let label = shifted.rows.last().unwrap();
        assert!(!label.metrics.keep_pixels && label.raw[1] > 0.5);
        assert!(shifted.max_scroll > 0.);
        assert_eq!(shifted.all_text(), text);
    }

    #[test]
    fn width_probe_preserves_grapheme_clusters_and_utf8() {
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        for text in ["A\u{301}bc", "第一句。下一句。", "Xoop 😀 and more"] {
            let mut rest = text;
            let mut joined = String::new();
            while !rest.is_empty() {
                let n = take_prefix(&fonts, Font::ui(18.), rest, 1.);
                assert!(n > 0 && rest.is_char_boundary(n));
                joined.push_str(&rest[..n]);
                rest = &rest[n..];
                assert!(!rest.starts_with('\u{301}'));
            }
            assert_eq!(joined, text);
        }
    }
}
