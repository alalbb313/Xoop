//! Source measurements are physical pixels. Only fitted sizes and origins
//! become fractions of the row so the overlay and export can share them.
use super::*;

pub(super) const MARKERS: [char; 11] = ['•', '·', '○', '●', '▪', '◦', '※', '◆', '◇', '■', '□'];

#[derive(Clone, Copy, Default)]
pub(super) struct Metrics {
    pub raw_ink: f32,
    pub raw_top: f32,
    pub ink: f32,
    // Retain the calibration before heading/body normalization, so changing
    // monitor scale cannot compound an earlier font or alignment correction.
    intrinsic: Option<(f32, f32)>,
    pub blank_right: f32,
    anchor: Option<f32>,
    pub icon_end: f32,
    pub pin_band: Option<(f32, f32)>,
    stroke: f32,
    pub bold: bool,
    pub wide: bool,
    pub align: usize,
    pub paragraph: usize,
    pub bullet_x: Option<f32>,
    pub keep_pixels: bool,
    pub em: f32,
    pub offset: f32,
    pub left: f32,
    pub right: f32,
}

pub(super) fn wide_char(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x30ff | 0x4e00..=0x9fff | 0xac00..=0xd7af | 0xff00..=0xffef)
}

pub(super) fn inset(r: Rect) -> f32 {
    r.w.min(r.h) * 0.115
}

pub(super) fn median(mut values: Vec<f32>) -> Option<f32> {
    let n = values.len();
    (n > 0).then(|| *values.select_nth_unstable_by(n / 2, f32::total_cmp).1)
}

// With two lines, using the larger sample directly could classify both
// the title and the footnote as body text.
fn ink_median(mut values: Vec<f32>) -> Option<f32> {
    let n = values.len();
    if n == 0 {
        return None;
    }
    let (lower, mid, _) = values.select_nth_unstable_by(n / 2, f32::total_cmp);
    let below = if n % 2 == 0 {
        *lower.iter().max_by(|a, b| a.total_cmp(b))?
    } else {
        *mid
    };
    Some((below + *mid) * 0.5)
}

fn avg_advance(line: &Line) -> Option<f32> {
    let units: f32 = line
        .text
        .chars()
        .map(|c| {
            if wide_char(c) {
                1.
            } else if c.is_whitespace() {
                0.3
            } else {
                0.55
            }
        })
        .sum();
    let width = line.physical?.w;
    (units > 0.).then(|| width / units)
}

pub(super) fn face(wide: bool, bold: bool, size: f32) -> Font {
    let font = if wide {
        Font::new(cpui::FontKind::Custom(0), size)
    } else {
        Font::ui(size)
    };
    if bold { font.bold() } else { font }
}

// Painter::text receives the line top. Its baseline is centered on the
// capital height in the font's natural line, not at the top of the ink.
pub(super) fn baseline(fonts: &cpui::FontSystem, font: Font) -> f32 {
    let m = fonts.metrics(font);
    if m.cap_height > 0. {
        (m.ascent + m.descent + m.cap_height) * 0.5
    } else {
        m.ascent
    }
}

pub(super) fn compensated(height: f32, wide: bool) -> f32 {
    height + 1.5_f32.max(height * 0.08) + if wide { 0. } else { 2. }
}

impl Metrics {
    pub(super) fn text_box(&self, mut rect: Rect) -> Rect {
        let inset = rect.w * self.left;
        rect.w -= inset;
        rect.x += inset;
        rect
    }
    pub(super) fn paper(&self, mut rect: Rect) -> Rect {
        rect.w /= 1. - self.left;
        rect.x -= rect.w * self.left;
        let skip = rect.w * self.icon_end;
        rect.x += skip;
        rect.w -= skip;
        rect
    }
    pub(super) fn pin_width(&self, rect: Rect) -> f32 {
        if self.right <= self.left {
            return rect.w;
        }
        rect.w * (self.right - self.left) / (1. - self.left)
    }
}

impl Line {
    pub(super) fn font(&self, size: f32) -> Font {
        face(self.metrics.wide, self.metrics.bold, size)
    }

    pub(super) fn font_size(&self, height: f32) -> f32 {
        if self.metrics.em > 0. {
            height * self.metrics.em
        } else {
            (height * 0.98).clamp(4., 300.)
        }
    }

    pub(super) fn top(&self) -> f32 {
        self.rect.y + self.metrics.offset * self.rect.h
    }

    fn fit_original(&mut self, fonts: &cpui::FontSystem, size: Point, dpi: f32) {
        let Some(mut r) = self.physical else { return };
        self.stops.clear();
        let rotated = self.quad.is_some();
        if let Some(q) = self.quad {
            r = tilted::frame(q, size).0;
        }
        let pad = inset(r);
        let width = (r.w - 2. * pad).max(1.);
        let height = (r.h - 2. * pad).max(1.);
        let m = &mut self.metrics;
        let probe = 32. * dpi;
        let font = |s| face(m.wide, m.bold, s);
        if self.vertical {
            let count = self.text.chars().count().max(1) as f32;
            let step = r.h / count;
            let cell = (r.w * 0.70).min(step);
            let f = (cell / 0.96).clamp(7., 300.);
            let natural = fonts.metrics(font(f));
            let h = natural.ascent + natural.descent;
            let s = (height * 0.98 / (h * count).max(1.)).min(width / f).min(1.);
            m.em = f * s / step;
            return;
        }
        let Some(ink) = fonts.ink_bounds(font(probe), &self.text) else {
            let w = fonts.measure(font(probe), &self.text);
            let f = if w > 0. {
                probe * width / w
            } else {
                m.ink * 0.98 / 0.89
            };
            m.em = f.clamp(5., 300.) / r.h;
            m.offset = (1. - m.em) * 0.5;
            return;
        };
        let mut f = if rotated {
            (probe * (width / ink.w).min(height / ink.h)).clamp(7., 300.)
        } else {
            let mut f = probe * m.ink / ink.h * 1.02;
            let natural = fonts.measure(font(f), &self.text);
            if width > 2. && natural > width * 1.02 {
                f *= width * 1.02 / natural;
            }
            f.clamp(5., 300.)
        };
        // Optical-size axes (notably the macOS UI font) can change glyph
        // proportions between the small probe and the final heading size.
        // Refine from actual outlines and reapply the line width constraint.
        let mut ink = fonts.ink_bounds(font(f), &self.text).unwrap_or_else(|| {
            let k = f / probe;
            Rect::new(ink.x * k, ink.y * k, ink.w * k, ink.h * k)
        });
        if !rotated {
            for _ in 0..2 {
                let target = m.ink * 1.02;
                if ink.h <= 0. || (ink.h - target).abs() <= 0.1 {
                    break;
                }
                let mut next = f * target / ink.h;
                let natural = fonts.measure(font(next), &self.text);
                if width > 2. && natural > width * 1.02 {
                    next *= width * 1.02 / natural;
                }
                next = next.clamp(5., 300.);
                if (f - next).abs() < 0.01 {
                    break;
                }
                let Some(bounds) = fonts.ink_bounds(font(next), &self.text) else {
                    break;
                };
                f = next;
                ink = bounds;
            }
        }
        let natural = fonts.measure(font(f), &self.text);
        let target = if rotated { pad } else { m.left * r.w };
        let slack = (width - natural).max(1.);
        let dx = match m.align {
            1 => slack * 0.5,
            2 => slack,
            _ => 0.,
        };
        // For rotated text the quad itself is the pivot. Keep the full
        // width here and center the ink in its local frame.
        m.left = if rotated {
            0.
        } else {
            ((target + dx - ink.x).round() / r.w).min(0.99)
        };
        let top = if rotated {
            (r.h - ink.h) * 0.5
        } else {
            m.anchor.unwrap_or((r.h - m.ink) * 0.5)
        };
        m.em = f / r.h;
        m.offset = (top - ink.y - baseline(fonts, font(f))).round() / r.h;
    }
}

fn bullet(src: &RgbaImage, r: Rect) -> Option<f32> {
    let h = r.h;
    if h < 6. {
        return None;
    }
    let right = (r.x + 0.8 * h).ceil().min(src.width() as f32);
    let mask = capture::ink::sample(src, [r.x - h * 2., r.y, right, r.bottom()], false)?;
    for (i, g) in mask.groups.iter().enumerate() {
        if (g.right - 1) as f32 >= r.x + 0.35 * h {
            break;
        }
        let cy = (g.top + g.bottom - 1) as f32 * 0.5 - r.y.floor();
        let gap = mask
            .groups
            .get(i + 1)
            .map_or(right, |next| next.left as f32)
            - g.right as f32;
        if (g.right - g.left) as f32 <= h * 0.50
            && g.bottom > g.top + 1
            && (g.bottom - g.top) as f32 <= h * 0.55
            && (h * 0.18..=h * 0.85).contains(&cy)
            && gap >= (h * 0.18).max(2.)
        {
            return Some(g.left as f32 / src.width() as f32);
        }
    }
    None
}

// A neighbouring graphic may be invisible to the detector. Measure the
// available paper once, while the original pixels are still in scope.
fn blank_right(src: &RgbaImage, r: Rect, bg: [u8; 3], limit: f32) -> f32 {
    let start = r.right().ceil() as u32;
    let end = (limit.ceil() as u32).min(src.width());
    let top = r.y.floor() as u32;
    let bottom = (r.bottom().ceil() as u32).min(src.height());
    for x in start..end {
        if (top..bottom).any(|y| {
            let [red, green, blue, alpha] = src[(x, y)].0;
            alpha > 0
                && [red, green, blue]
                    .into_iter()
                    .zip(bg)
                    .any(|(a, b)| a.abs_diff(b) > 40)
        }) {
            return (x as f32 - 2.).max(r.right());
        }
    }
    limit.max(r.right())
}

pub(super) fn calibrate(src: &RgbaImage, rows: &mut [Line]) {
    let size = (src.width() as f32, src.height() as f32);
    let mut boxes = rows
        .iter()
        .filter_map(|row| row.physical)
        .collect::<Vec<_>>();
    boxes.sort_unstable_by(|a, b| a.x.total_cmp(&b.x));
    for line in rows {
        let m = &mut line.metrics;
        m.wide = line.text.chars().any(wide_char);
        let Some(r) = line.physical else { continue };
        let area = [r.x, r.y, r.right(), r.bottom()];
        if let Some(mask) = capture::ink::sample(src, area, false) {
            m.raw_ink = mask.height.unwrap_or(0) as f32;
            m.raw_top = mask.top as f32 - r.y.floor();
        }
        if let Some(q) = line.quad {
            m.ink = tilted::frame(q, size).0.h * 0.72;
            continue;
        }
        if line.vertical {
            m.ink = if m.raw_ink < 3. {
                r.h * 0.72
            } else {
                m.raw_ink
            };
            m.wide = true;
            continue;
        }
        m.bullet_x = if line.text.starts_with(MARKERS) {
            Some(line.raw[0])
        } else if crate::desktop::studio::translate::inline::flow::item(&line.text) {
            None
        } else {
            bullet(src, r)
        };
        let bg = [line.paper.r, line.paper.g, line.paper.b].map(|v| (v * 255.).round() as u8);
        let start = boxes.partition_point(|b| b.x <= r.x + 0.5);
        let limit = boxes[start..]
            .iter()
            .find(|b| b.bottom() > r.y && b.y < r.bottom())
            .map_or(size.0, |b| b.x);
        m.blank_right = blank_right(src, r, bg, limit);
        let sample = capture::ink::line(src, area, bg);
        if let Some(s) = sample.filter(|s| s.core_h >= 3.) {
            m.stroke = s.stroke_ratio;
            m.pin_band = Some((s.top / r.h, (s.bottom - s.top) / r.h));
            m.icon_end = (s.icon_start.unwrap_or(0.) / r.w).min(0.99);
            m.left = (s.icon_start.unwrap_or(s.left) / r.w).min(0.99);
            m.right = ((s.right + 1.) / r.w).min(1.);
            m.ink = compensated(s.core_h, m.wide);
            if (r.h * 0.30..=r.h * 1.08).contains(&m.ink) {
                m.anchor = Some(s.core_top);
            } else {
                m.ink = r.h * 0.90;
            }
        } else {
            // Missing pixels do not imply a three-pixel Western label.
            m.ink = if m.raw_ink > 0. {
                compensated(m.raw_ink, m.wide)
            } else {
                r.h * 0.72
            };
            m.right = 1.;
        }
        if m.ink < 3. {
            m.ink = r.h * 0.72;
        }
    }
}

fn clusters(values: &[f32], tolerance: f32) -> Vec<usize> {
    let mut ids = vec![usize::MAX; values.len()];
    let mut sizes = Vec::new();
    for (i, &v) in values.iter().enumerate() {
        if ids[i] != usize::MAX {
            continue;
        }
        let mut count = 0;
        for j in i..values.len() {
            if ids[j] == usize::MAX && (v - values[j]).abs() <= tolerance {
                ids[j] = sizes.len();
                count += 1;
            }
        }
        sizes.push(count);
    }
    ids.into_iter().map(|id| sizes[id]).collect()
}

fn alignment(rows: &mut [Line]) -> f32 {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut center = Vec::new();
    for r in rows.iter().filter_map(|line| line.physical) {
        left.push(r.x);
        right.push(r.right());
        center.push(r.x + 0.5 * r.w);
    }
    if left.is_empty() {
        return 0.;
    }
    let l = left.iter().copied().fold(f32::INFINITY, f32::min);
    let r = right.iter().copied().fold(0., f32::max);
    let width = (r - l).max(1.);
    let tol = (0.03 * width).max(2.);
    let a = clusters(&left, tol);
    let b = clusters(&right, tol);
    let c = clusters(&center, tol);
    let best = |counts: &[usize]| counts.iter().copied().max().unwrap_or(0);
    left.sort_unstable_by(f32::total_cmp);
    right.sort_unstable_by(f32::total_cmp);
    let mid = left.len() / 2;
    let lin = left[mid] - l;
    let rin = r - right[right.len() - 1 - mid];
    let centered = best(&c) >= 2
        && best(&c) > best(&a).max(best(&b))
        && lin.min(rin) > (0.06 * width).max(3.)
        && (lin - rin).abs() <= (0.10 * width).max(6.);
    for (i, line) in rows.iter_mut().filter(|l| l.physical.is_some()).enumerate() {
        let rect = line.physical.unwrap();
        line.metrics.align = if centered {
            1
        } else if a[i] < 2
            && (b[i] >= 2 || (r - rect.right() <= (0.05 * width).max(3.) && rect.w < 0.85 * width))
        {
            2
        } else {
            0
        };
    }
    left[left.len() / 4]
}

impl Document {
    pub(in crate::desktop::studio::reader) fn needs_scale(&self, dpi: f32) -> bool {
        self.density > 0. && (self.density - dpi.max(0.5)).abs() > 0.001
    }

    pub(in crate::desktop::studio::reader) fn fit_source_at(
        &mut self,
        fonts: &cpui::FontSystem,
        dpi: f32,
    ) {
        let dpi = dpi.max(0.5);
        self.density = dpi;
        for row in &mut self.rows {
            let m = &mut row.metrics;
            let (ink, left) = *m.intrinsic.get_or_insert((m.ink, m.left));
            m.ink = ink;
            m.left = left;
        }
        let size = (self.source_size.0 as f32, self.source_size.1 as f32);
        self.block_left = alignment(&mut self.rows);
        // Logical paragraphs also matter for OCR providers without boxes.
        let flow = self.flow();
        for (paragraph, range) in flow.source_ranges().enumerate() {
            for line in &mut self.rows[range] {
                line.metrics.paragraph = paragraph;
            }
        }
        let large = 24. * dpi;
        let strokes = median(
            self.rows
                .iter()
                .filter_map(|row| {
                    (row.physical?.h < large && row.metrics.stroke > 0.)
                        .then_some(row.metrics.stroke)
                })
                .collect(),
        );
        let Some(reference) = ink_median(
            self.rows
                .iter()
                .filter(|r| r.physical.is_some())
                .map(|r| r.metrics.ink)
                .collect(),
        ) else {
            return;
        };
        let normal = self
            .rows
            .iter()
            .filter(|row| row.metrics.ink < reference * 1.45);
        let column = median(
            normal
                .clone()
                .filter_map(|row| row.physical.map(|r| r.w))
                .collect(),
        )
        .unwrap_or(0.);
        let typical = median(normal.filter_map(avg_advance).collect()).unwrap_or(0.);
        let mut body = Vec::new();
        let mut measured_body = 0;
        let mut headings = Vec::new();
        for row in &mut self.rows {
            let short = row.text.encode_utf16().count() <= 40;
            let heading = row.physical.is_some_and(|r| {
                row.metrics.ink >= reference * 1.18
                    && (row.metrics.ink >= reference * 1.45
                        || (short
                            && r.w <= (size.0 * 0.45).max(column * 0.80)
                            && avg_advance(row).is_some_and(|w| w >= typical * 1.15)))
            });
            headings.push(heading);
            row.metrics.bold = row.physical.is_some_and(|r| r.h >= large)
                && strokes.is_some_and(|s| row.metrics.stroke >= (s * 1.25).max(0.12));
            if !heading && row.physical.is_some() {
                body.push(row.metrics.ink);
                measured_body += usize::from(row.metrics.raw_ink >= 3.);
            }
        }
        let cjk = self
            .rows
            .iter()
            .any(|r| r.text.chars().any(|c| matches!(c as u32, 0x3400..=0x9fff)));
        let floor = (if cjk { 13. } else { 12. }) * 0.96 * dpi;
        // The visibility floor is a fallback for providers reporting mostly
        // boxes with no measurable ink. Measured physical text must not grow
        // when this same screenshot moves to a higher-density monitor.
        let raise = measured_body * 2 < body.len()
            && body.iter().filter(|&&v| v < floor).count() * 100 < body.len() * 80;
        let mut common = ink_median(body).unwrap_or(reference);
        if raise {
            common = common.max(floor);
        }
        // Keep standalone captions, version numbers and controls small,
        // even if a longer translation can use extra blank space.
        let paragraph_ink: Vec<_> = flow
            .source_ranges()
            .map(|range| {
                ink_median(
                    range
                        .filter_map(|i| {
                            let line = &self.rows[i];
                            (!headings[i]
                                && line.metrics.raw_ink >= 3.
                                && !(line.metrics.bold && line.text.encode_utf16().count() <= 40))
                                .then_some(line.metrics.ink)
                        })
                        .collect(),
                )
                .filter(|h| *h < common * 0.85)
                .unwrap_or(common)
            })
            .collect();
        for (i, &heading) in headings.iter().enumerate() {
            let Some(r) = self.rows[i].physical else {
                continue;
            };
            let table = heading
                && r.h <= common * 2.2
                && self.rows.iter().enumerate().any(|(j, o)| {
                    j != i
                        && o.physical
                            .is_some_and(|s| (s.y - r.y).abs() <= 0.5 * r.h.min(s.h).max(1.))
                });
            let row = &mut self.rows[i];
            let title = heading || (row.metrics.bold && row.text.encode_utf16().count() <= 40);
            if table {
                row.metrics.ink = common;
            } else if !title {
                row.metrics.ink = paragraph_ink[row.metrics.paragraph];
            } else if !row.metrics.wide {
                row.metrics.ink = (row.metrics.ink - 2.).max(1.);
            }
            if title {
                row.runs.clear();
            }
            row.fit_original(fonts, size, dpi);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn borrowed_width_stops_before_an_unrecognized_graphic_or_an_adjacent_label() {
        let image = RgbaImage::from_fn(400, 90, |x, y| {
            image::Rgba(if (174..190).contains(&x) && (22..32).contains(&y) {
                [255, 0, 0, 255]
            } else {
                [255; 4]
            })
        });
        let label = Rect::new(15., 16., 84., 24.);
        assert_eq!(blank_right(&image, label, [255; 3], 320.), 172.);
        assert_eq!(blank_right(&image, label, [255; 3], 123.), 123.);
        assert_eq!(
            blank_right(&image, Rect::new(15., 50., 84., 24.), [255; 3], 400.),
            400.
        );
    }

    #[test]
    fn body_uses_the_median_but_a_latin_heading_does_not_get_the_extra_two_pixels() {
        let heights = [12_u32, 13, 14, 13, 30];
        let image = RgbaImage::from_fn(512, 256, |x, y| {
            let ink = (36..184).contains(&x)
                && heights.iter().enumerate().any(|(i, &h)| {
                    let top = 12 + 40 * i as u32;
                    (top..top + h).contains(&y)
                });
            image::Rgba(if ink { [10, 10, 10, 255] } else { [255; 4] })
        });
        let boxes = (0..5)
            .map(|i| {
                let y = 4. + 40. * i as f32;
                let h = if i == 4 { 52. } else { 32. };
                Some([0.05, y / 256., 0.8, (y + h) / 256.])
            })
            .collect();
        let source = Document::from_ocr(&image, ("Ab\nAb\nAb\nAb\nAb".into(), boxes));
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        let mut doc = source.clone();
        for dpi in [1., 1.25, 1.5, 2., 1.] {
            doc.fit_source_at(&fonts, dpi);
            for (i, line) in doc.rows.iter().enumerate() {
                let h = if i == 4 { 32.4 } else { 16.5 };
                assert!(
                    (line.metrics.ink - h).abs() < 0.01,
                    "dpi {dpi}, row {i}, ink {}",
                    line.metrics.ink
                );
                let px = line.font_size(line.physical.unwrap().h);
                let ink = fonts.ink_bounds(line.font(px), &line.text).unwrap();
                assert!((ink.h - h * 1.02).abs() < 0.6, "{dpi} {i} {}", ink.h);
                let top = line.metrics.offset * line.physical.unwrap().h
                    + baseline(&fonts, line.font(px))
                    + ink.y;
                assert!((top - 8.).abs() <= 1.);
            }
        }
    }

    #[test]
    fn isolated_small_caption_keeps_its_own_ink_height() {
        assert_eq!(ink_median(vec![12., 24.]), Some(18.));
        let image = RgbaImage::from_pixel(400, 300, image::Rgba([255; 4]));
        let bounds = [0.05, 0.16, 0.27, 0.78].map(|top| Some([0.05, top, 0.8, top + 0.09]));
        let mut doc = Document::from_ocr(
            &image,
            ("Line A\nLine B\nLine C\nv1".into(), bounds.to_vec()),
        );
        for (row, raw) in doc.rows.iter_mut().zip([13., 12., 14., 7.]) {
            row.metrics.raw_ink = raw;
            row.metrics.ink = compensated(raw, false);
        }
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        doc.fit_source_at(&fonts, 1.5);
        assert_eq!(doc.rows[3].metrics.ink, compensated(7., false));
        assert!(doc.rows[0].metrics.ink > doc.rows[3].metrics.ink);
    }

    #[test]
    fn narrow_source_fits_by_em_size_without_stretching_the_glyphs() {
        let src = RgbaImage::from_pixel(128, 64, image::Rgba([255; 4]));
        let mut doc = Document::from_ocr(&src, ("WWW".into(), vec![Some([0.25, 0.25, 0.5, 0.75])]));
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        doc.fit_source_at(&fonts, 1.);
        let line = &doc.rows[0];
        let r = line.physical.unwrap();
        let f = line.font(line.font_size(r.h));
        let cap = (r.w - 2. * inset(r)) * 1.02;
        assert!((fonts.measure(f, &line.text) - cap).abs() < 1.);
        assert!(fonts.ink_bounds(f, &line.text).unwrap().h < line.metrics.ink);
    }

    #[test]
    fn narrow_runs_wrap_without_changing_style_or_losing_spaces() {
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        let font = Font::ui(20.).bold();
        let word = "WWW";
        let width = fonts.measure(font, word) + 0.5;
        let text = "WWW   WWW WWW";
        let parts = wrapped(&fonts, font, text, width);
        assert_eq!(parts, vec!["WWW   ", "WWW ", "WWW"]);
        assert_eq!(parts.concat(), text);
        for sample in ["中文abc  Γειά", "مثال عربي", "Cafe\u{301} / Cafe\u{301}"] {
            let parts = wrapped(&fonts, font, sample, width);
            assert_eq!(parts.concat(), sample);
            assert!(parts.iter().all(|s| !s.starts_with('\u{301}')));
        }
    }

    #[test]
    fn reflow_keeps_text_while_creating_scrollable_rows() {
        let image = RgbaImage::from_pixel(100, 50, image::Rgba([255; 4]));
        let original = "A long line of words which will not fit the crop.\n下一行";
        let mut doc = Document::from_ocr(&image, (original.into(), Vec::new()));
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        doc.reflow(1., &fonts, None);
        assert_eq!(doc.all_text(), original);
        assert!(doc.max_scroll > 0. && doc.rows.len() > 2);
        assert_eq!(doc.backgrounds[0].0, [0., 0., 1., 1.]);
    }

    #[test]
    fn pixel_bullets_are_restored_only_for_translation() {
        let image = RgbaImage::from_fn(160, 32, |x, y| {
            let ink = ((10..15).contains(&x) && (14..19).contains(&y))
                || ((30..120).contains(&x) && (11..21).contains(&y));
            image::Rgba(if ink { [0, 0, 0, 255] } else { [255; 4] })
        });
        let document = Document::from_ocr(
            &image,
            ("Settings".into(), vec![Some([0.175, 0.1875, 0.8, 0.8125])]),
        );
        assert_eq!(document.all_text(), "Settings");
        assert_eq!(document.translation_input(), "Settings");
        let translated = document.translated("设置").unwrap();
        assert_eq!(translated.all_text(), "•  设置");
        assert_eq!(translated.rows[0].raw[0], 10. / 160.);
        assert_eq!(document.rows[0].metrics.ink, 13.5);
    }
}
