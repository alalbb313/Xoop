//! Local OCR retries. Prefer the original orientation. When recognition fails,
//! estimate the text axis on a thumbnail and try only plausible alternatives.
use anyhow::{Result, ensure};
use image::{GrayImage, Luma, RgbaImage, imageops};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Capture,
    AutoPin,
    Clipboard,
}

pub(super) fn cjk(c: char) -> bool {
    matches!(c as u32, 0x2e80..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef | 0x20000..=0x323af)
}

// Windows OCR can put a space between each ideograph. Preserve Latin spaces,
// paragraph breaks, and the boundary between CJK and other scripts.
pub(super) fn tidy(text: &str) -> String {
    let mut chars = text.trim().chars().peekable();
    let mut prev = false;
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if matches!(c, ' ' | '　') && prev && chars.peek().is_some_and(|c| cjk(*c)) {
            continue;
        }
        prev = cjk(c);
        out.push(c);
    }
    out
}

#[derive(Default)]
struct Quality {
    letters: usize,
    noise: usize,
    ideographs: usize,
}

impl Quality {
    fn of(text: &str) -> Self {
        let mut q = Self::default();
        for c in text.chars() {
            if c.is_alphanumeric() {
                q.letters += 1;
                q.ideographs += usize::from(cjk(c));
            } else if !c.is_whitespace() && !matches!(c, '.' | ',' | ':' | '-' | '/' | '。' | '，')
            {
                q.noise += 1;
            }
        }
        q
    }

    fn convincing(&self) -> bool {
        (self.letters >= 4 || self.ideographs >= 2) && self.noise <= self.letters / 2
    }

    fn improves(&self, original: &Self) -> bool {
        self.noise <= self.letters / 2
            && self.letters >= 2
            && (original.letters == 0
                || self.letters >= original.letters + 3
                || (original.noise > original.letters && self.letters > original.letters))
    }
}

fn fit(gray: GrayImage, limit: u32) -> GrayImage {
    let (w, h) = gray.dimensions();
    let side = w.max(h);
    if side <= limit {
        return gray;
    }
    let [tw, th] =
        [w, h].map(|n| ((u64::from(n) * u64::from(limit) / u64::from(side)) as u32).max(1));
    imageops::thumbnail(&gray, tw, th)
}

#[derive(Clone, Copy)]
struct Ink {
    threshold: u8,
    dark: bool,
}
impl Ink {
    fn at(self, gray: u8) -> bool {
        (gray <= self.threshold) == self.dark
    }

    fn background(self) -> Luma<u8> {
        Luma([if self.dark { 255 } else { 0 }])
    }

    fn estimate(gray: &GrayImage) -> Option<Self> {
        let mut min = 255;
        let mut max = 0;
        for &p in gray.as_raw() {
            min = min.min(p);
            max = max.max(p);
        }
        if max - min < 16 {
            return None;
        }
        let threshold = min + (max - min) / 2;
        let dark_count = gray.as_raw().iter().filter(|&&p| p <= threshold).count();
        let light_count = gray.as_raw().len() - dark_count;
        (dark_count.min(light_count) >= 16).then_some(Self {
            threshold,
            dark: dark_count < light_count,
        })
    }
}

// Project ink onto the normal of candidate baselines. Text produces tighter
// bands along its real axis than across it. Bound this search independently
// of source resolution and ignore inconclusive photographs.
fn axis(gray: &GrayImage, ink: Ink) -> Option<f32> {
    let (w, h) = gray.dimensions();
    let step = w.max(h).div_ceil(320).max(1) as usize;
    let mut points = Vec::new();
    for y in (0..h).step_by(step) {
        for x in (0..w).step_by(step) {
            if ink.at(gray[(x, y)][0]) {
                points.push(((x as usize / step) as f32, (y as usize / step) as f32));
            }
        }
    }
    if points.len() < 24 {
        return None;
    }
    let stride = points.len().div_ceil(4096);
    let concentration = |deg: f32| {
        let (s, c) = deg.to_radians().sin_cos();
        // x,y < 320, so the projected distance is below 453.
        let mut bins = [0u32; 928];
        for &(x, y) in points.iter().step_by(stride) {
            bins[(460.0 + y * c - x * s).round() as usize] += 1;
        }
        bins.iter().map(|n| n * n).sum::<u32>()
    };
    let mut total = 0u32;
    let mut best = (0, 0.);
    for n in -18..18 {
        let angle = (n * 5) as f32;
        let score = concentration(angle);
        total += score;
        if score > best.0 {
            best = (score, angle);
        }
    }
    let coarse = best.1;
    for n in -9..=9 {
        let angle = coarse + n as f32 / 2.;
        let score = concentration(angle);
        if score > best.0 {
            best = (score, angle);
        }
    }
    if best.0 as f32 * 36. < total as f32 * 1.24 {
        return None;
    }
    Some(best.1)
}

// Upright glyphs arranged vertically cannot be fixed by turning the page.
// Accept only well separated columns of approximately square glyphs and lay
// them out from top to bottom, with the rightmost column first.
struct Reflow {
    cell: u32,
    columns: Vec<Column>,
}
struct Column {
    left: u32,
    right: u32,
    glyphs: Vec<(u32, u32)>,
}
fn vertical(gray: &GrayImage, ink: Ink, limit: u32) -> Option<(GrayImage, Reflow)> {
    fn bands(n: u32, occupied: impl Fn(u32) -> bool) -> Vec<(u32, u32)> {
        let mut result = Vec::new();
        let mut start = None;
        for i in 0..=n {
            if i < n && occupied(i) {
                start.get_or_insert(i);
            } else if let Some(first) = start.take() {
                if i - first > 1 {
                    result.push((first, i));
                }
            }
        }
        result
    }
    let (w, h) = gray.dimensions();
    let columns = bands(w, |x| (0..h).any(|y| ink.at(gray[(x, y)][0])));
    if columns.is_empty() || columns.len() > 8 {
        return None;
    }
    let mut lines = Vec::new();
    let mut cell = 0;
    let mut longest = 0;
    for &(left, right) in columns.iter().rev() {
        let width = right - left;
        if width < 5 || h < 2 * width {
            return None;
        }
        let glyphs = bands(h, |y| (left..right).any(|x| ink.at(gray[(x, y)][0])));
        if !(3..=64).contains(&glyphs.len())
            || glyphs
                .iter()
                .any(|&(t, b)| (b - t) * 2 < width || (b - t) * 2 > width * 3)
        {
            return None;
        }
        for &(t, b) in &glyphs {
            cell = cell.max(width.max(b - t));
        }
        longest = longest.max(glyphs.len() as u32);
        lines.push(Column {
            left,
            right,
            glyphs,
        });
    }
    cell += (cell / 5).max(3);
    let (out_w, out_h) = (cell * longest, cell * lines.len() as u32);
    if out_w.max(out_h) > limit || u64::from(out_w) * u64::from(out_h) > 4_000_000 {
        return None;
    }
    let mut out = GrayImage::from_pixel(out_w, out_h, ink.background());
    for (
        row,
        &Column {
            left,
            right,
            ref glyphs,
        },
    ) in lines.iter().enumerate()
    {
        for (i, &(top, bottom)) in glyphs.iter().enumerate() {
            let tx = i as u32 * cell + (cell - (right - left)) / 2;
            let ty = row as u32 * cell + (cell - (bottom - top)) / 2;
            for dy in 0..bottom - top {
                for dx in 0..right - left {
                    out[(tx + dx, ty + dy)] = gray[(left + dx, top + dy)];
                }
            }
        }
    }
    Some((
        out,
        Reflow {
            cell,
            columns: lines,
        },
    ))
}

// Positive angles turn clockwise in screen coordinates. Expand around both
// centers so the corners of a slanted text line survive the correction.
fn rotate(gray: &GrayImage, angle: f32, limit: u32, background: Luma<u8>) -> GrayImage {
    let angle = angle.rem_euclid(360.);
    if (angle - 90.).abs() < 1.5 {
        return fit(imageops::rotate90(gray), limit);
    }
    if (angle - 180.).abs() < 1.5 {
        return fit(imageops::rotate180(gray), limit);
    }
    if (angle - 270.).abs() < 1.5 {
        return fit(imageops::rotate270(gray), limit);
    }
    let (sin, cos) = angle.to_radians().sin_cos();
    let (w, h) = (gray.width() as f32, gray.height() as f32);
    let width = w * cos.abs() + h * sin.abs();
    let height = h * cos.abs() + w * sin.abs();
    let scale = (limit as f32 / width.max(height)).min(1.);
    let [ow, oh] = [width, height].map(|n| ((n * scale).ceil() as u32).min(limit));
    GrayImage::from_fn(ow, oh, |x, y| {
        let dx = (x as f32 - (ow - 1) as f32 * 0.5) / scale;
        let dy = (y as f32 - (oh - 1) as f32 * 0.5) / scale;
        let sx = dx * cos + dy * sin + (w - 1.) * 0.5;
        let sy = dy * cos - dx * sin + (h - 1.) * 0.5;
        if sx < 0. || sy < 0. || sx > w - 1. || sy > h - 1. {
            return background;
        }
        let (x0, y0) = (sx as u32, sy as u32);
        let x1 = (x0 + 1).min(gray.width() - 1);
        let y1 = (y0 + 1).min(gray.height() - 1);
        let row = |y| {
            let a = gray[(x0, y)][0] as f32;
            a + (gray[(x1, y)][0] as f32 - a) * (sx - x0 as f32)
        };
        let a = row(y0);
        Luma([(a + (row(y1) - a) * (sy - y0 as f32)).round() as u8])
    })
}

#[cfg(test)]
fn read(
    image: &RgbaImage,
    maximum: u32,
    mode: Mode,
    mut recognize: impl FnMut(&GrayImage) -> Result<(String, Option<f64>)>,
) -> Result<String> {
    read_mapped(image, maximum, mode, |gray, _| {
        recognize(gray).map(|(text, angle)| (text, angle, ()))
    })
    .and_then(|(text, _)| {
        ensure!(!text.trim().is_empty(), "未识别到文字");
        Ok(text)
    })
}

// Invert the transformation from the original capture into a recognition
// candidate. Reflowed lines keep their source glyph spans, including the
// empty spaces between them and the direction of their reading order.
pub(super) struct Projection {
    dimensions: (u32, u32),
    reflow: Option<Reflow>,
    turn: f32,
    limit: u32,
}

impl Projection {
    pub(super) fn map(
        &self,
        rect: [f32; 4],
        candidate: (u32, u32),
        hint: Option<f64>,
        original: (u32, u32),
    ) -> [(f32, f32); 4] {
        if let Some(reflow) = &self.reflow {
            let [l, t, r, b] = rect;
            let cell = reflow.cell as f32;
            let row = ((t + b) * 0.5 / cell).floor() as usize;
            let col = &reflow.columns[row.min(reflow.columns.len() - 1)];
            let first = ((l / cell).floor() as usize).min(col.glyphs.len() - 1);
            let end = ((r / cell).ceil() as usize).clamp(first + 1, col.glyphs.len());
            let (left, right) = (col.left, col.right);
            let (top, bottom) = (col.glyphs[first].0, col.glyphs[end - 1].1);
            return [(left, top), (right, top), (right, bottom), (left, bottom)].map(|(x, y)| {
                (
                    x as f32 / self.dimensions.0 as f32 * original.0 as f32,
                    y as f32 / self.dimensions.1 as f32 * original.1 as f32,
                )
            });
        }
        let turn = self.turn.rem_euclid(360.);
        let cardinal = (turn / 90.).round() * 90.;
        let actual = if (turn - cardinal).abs() < 1.5 {
            cardinal
        } else {
            turn
        };
        let (s, c) = actual.to_radians().sin_cos();
        let (w, h) = (self.dimensions.0 as f32, self.dimensions.1 as f32);
        let longest = (w * c.abs() + h * s.abs()).max(h * c.abs() + w * s.abs());
        let scale = (self.limit as f32 / longest).min(1.);
        let correction = hint
            .map(|d| d as f32)
            .filter(|d| d.is_finite())
            .unwrap_or_default();
        let (sin, cos) = (correction - actual).to_radians().sin_cos();
        let [l, t, r, b] = rect;
        [(l, t), (r, t), (r, b), (l, b)].map(|(x, y)| {
            let u = x - candidate.0 as f32 * 0.5;
            let v = y - candidate.1 as f32 * 0.5;
            (
                (0.5 + (u * cos - v * sin) / (scale * w)) * original.0 as f32,
                (0.5 + (u * sin + v * cos) / (scale * h)) * original.1 as f32,
            )
        })
    }
}

pub(super) fn read_mapped<T>(
    image: &RgbaImage,
    maximum: u32,
    mode: Mode,
    mut recognize: impl FnMut(&GrayImage, Projection) -> Result<(String, Option<f64>, T)>,
) -> Result<(String, T)> {
    ensure!(!image.is_empty() && maximum > 0, "请先选择文字区域");
    let start = Instant::now();
    let passive = mode == Mode::Clipboard;
    let limit = maximum.min(if passive { 2800 } else { 6144 });
    let mut gray = fit(imageops::grayscale(image), limit);
    let (w, h) = gray.dimensions();
    let upscale_below = if passive { 500 } else { 1000 };
    if w.max(h) < upscale_below && w.max(h) * 2 <= limit {
        gray = imageops::resize(&gray, w * 2, h * 2, imageops::FilterType::Triangle);
    }
    let (mut text, hint, mut mapped) = recognize(
        &gray,
        Projection {
            dimensions: gray.dimensions(),
            turn: 0.,
            limit,
            reflow: None,
        },
    )?;
    let mut best = Quality::of(&text);
    let budget = if passive {
        Duration::from_millis(200)
    } else {
        Duration::from_millis(1400)
    };
    // A clipboard search is sequential. It gets at most one smaller retry,
    // with no further work when the first call already consumed the budget.
    if !best.convincing() && (!passive || best.letters < 2) && start.elapsed() < budget {
        let limit = limit.min(if passive { 1400 } else { 2800 });
        let gray = fit(gray, limit);
        if let Some(ink) = Ink::estimate(&gray) {
            let hint = hint
                .map(|v| v as f32)
                .filter(|v| v.is_finite() && v.abs() >= 1.5 && v.abs() <= 358.5);
            let axis = hint.or_else(|| axis(&gray, ink));
            let (w, h) = gray.dimensions();
            let upright = h > w || axis.is_some_and(|a| a.to_radians().sin().abs() > 0.86);
            let mut attempts = if passive { 1 } else { 3 };
            let mut try_image = |candidate: GrayImage, turn: f32, reflow: Option<Reflow>| {
                let projection = Projection {
                    dimensions: (w, h),
                    turn,
                    limit,
                    reflow,
                };
                if start.elapsed() < budget
                    && let Ok((alternative, _, other)) = recognize(&candidate, projection)
                {
                    let quality = Quality::of(&alternative);
                    if quality.improves(&best) {
                        best = quality;
                        text = alternative;
                        mapped = other;
                    }
                }
                best.convincing()
            };
            let mut done = false;
            // A Windows direction hint is stronger than the outline of
            // neighboring glyphs. In particular a sideways Western word
            // can have the same silhouette as an upright CJK column.
            if hint.is_none()
                && upright
                && let Some((line, mapping)) = vertical(&gray, ink, limit)
            {
                attempts -= 1;
                done = try_image(line, 0., Some(mapping));
            }
            if let Some(angle) = axis.or_else(|| (h > 2 * w).then_some(90.)) {
                for turn in [-angle, 180. - angle] {
                    if done || attempts == 0 || start.elapsed() >= budget {
                        break;
                    }
                    if turn.rem_euclid(360.).min((-turn).rem_euclid(360.)) < 1.5 {
                        continue;
                    }
                    attempts -= 1;
                    done = try_image(rotate(&gray, turn, limit, ink.background()), turn, None);
                }
            }
            if !done
                && hint.is_some()
                && upright
                && attempts > 0
                && start.elapsed() < budget
                && let Some((line, mapping)) = vertical(&gray, ink, limit)
            {
                try_image(line, 0., Some(mapping));
            }
        }
    }
    Ok((tidy(&text), mapped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::DynamicImage;

    fn line() -> GrayImage {
        GrayImage::from_fn(160, 40, |x, y| {
            Luma([
                if (12..26).contains(&y) && (9..148).contains(&x) && x % 14 < 10 {
                    0
                } else {
                    255
                },
            ])
        })
    }

    fn rgba(gray: GrayImage) -> RgbaImage {
        DynamicImage::ImageLuma8(gray).to_rgba8()
    }

    #[test]
    fn projection_finds_slanted_and_sideways_lines_in_both_polarities() {
        for angle in [0., 25., -31.5, 68., 90.] {
            let mut sample = rotate(&line(), angle, 500, Luma([255]));
            for _ in 0..2 {
                let ink = Ink::estimate(&sample).unwrap();
                let estimate = axis(&sample, ink).unwrap();
                let error = ((estimate - angle + 90.).rem_euclid(180.) - 90.).abs();
                assert!(error < 2.5, "axis {estimate} for angle {angle}");
                let corrected = rotate(&sample, -estimate, 152, ink.background());
                assert!(corrected.width() <= 152 && corrected.height() <= 152);
                imageops::invert(&mut sample);
            }
        }
    }

    #[test]
    fn vertical_glyphs_remain_upright_and_read_right_column_first() {
        let mut sample = GrayImage::from_pixel(32, 56, Luma([255]));
        for col in 0..2 {
            for row in 0..3 {
                let left = 3 + col * 16;
                let top = 3 + row * 15;
                for x in left..left + 9 {
                    for y in top..top + 9 {
                        sample[(x, y)] = Luma([((col * 3 + row + 1) * 10) as u8]);
                    }
                }
                sample[(left, top)] = Luma([0]);
            }
        }
        let ink = Ink::estimate(&sample).unwrap();
        assert!(vertical(&sample, ink, 30).is_none());
        let (ordered, reflow) = vertical(&sample, ink, 80).unwrap();
        let projection = Projection {
            dimensions: sample.dimensions(),
            turn: 0.,
            limit: 80,
            reflow: Some(reflow),
        };
        let q = projection.map([1., 1., 34., 10.], ordered.dimensions(), None, (64, 112));
        assert_eq!(q, [(38., 6.), (56., 6.), (56., 84.), (38., 84.)]);
        let q = projection.map([13., 14., 21., 21.], ordered.dimensions(), None, (32, 56));
        assert_eq!(q, [(3., 18.), (12., 18.), (12., 27.), (3., 27.)]);
        assert_eq!(ordered.dimensions(), (36, 24));
        assert_eq!([6, 18, 30].map(|x| ordered[(x, 6)][0]), [40, 50, 60]);
        assert_eq!([6, 18, 30].map(|x| ordered[(x, 18)][0]), [10, 20, 30]);
        assert_eq!(ordered[(1, 1)][0], 0);
        assert!(vertical(&line(), ink, 200).is_none());
        let out = read(&rgba(sample), 80, Mode::Capture, |candidate| {
            let text = if candidate == &ordered {
                "竖 排\n文 字"
            } else {
                ""
            };
            Ok((text.into(), None))
        })
        .unwrap();
        assert_eq!(out, "竖排\n文字");
    }

    #[test]
    fn original_readable_text_beats_angle_hints_and_preserves_line_breaks() {
        for mode in [Mode::Capture, Mode::AutoPin, Mode::Clipboard] {
            let mut count = 0;
            let out = read(&rgba(line()), 1000, mode, |candidate| {
                count += 1;
                assert_eq!(candidate.dimensions(), (320, 80));
                Ok((" 中 文 Hello world\n世　界 ".into(), Some(90.0)))
            })
            .unwrap();
            assert_eq!(out, "中文 Hello world\n世界");
            assert_eq!(count, 1);
        }
    }

    #[test]
    fn system_spaces_are_removed_around_east_asian_punctuation_only() {
        assert_eq!(
            tidy("请 选 择 ， 再 复 制 English input"),
            "请选择，再复制 English input"
        );
        assert_eq!(tidy("한 글 Windows OCR"), "한글 Windows OCR");
    }

    #[test]
    fn ambiguous_short_labels_survive_inconclusive_retries() {
        let mut count = 0;
        let out = read(&rgba(line()), 160, Mode::Capture, |_| {
            count += 1;
            match count {
                1 => Ok(("OK".into(), Some(35.0))),
                2 => Ok(("LOT".into(), None)),
                _ => anyhow::bail!("unavailable"),
            }
        })
        .unwrap();
        assert_eq!(out, "OK");
        assert_eq!(count, 3);
    }

    #[test]
    fn empty_first_read_uses_inverse_of_windows_angle() {
        for angle in [90., 180., 270.] {
            let original = line();
            let input = rgba(rotate(&original, angle, 160, Luma([255])));
            let mut count = 0;
            let out = read(&input, 160, Mode::Capture, |candidate| {
                count += 1;
                if count == 1 {
                    Ok(("".into(), Some(angle as f64)))
                } else if candidate == &original {
                    Ok(("corrected text".into(), None))
                } else {
                    Ok(("".into(), None))
                }
            })
            .unwrap();
            assert_eq!(out, "corrected text");
            assert_eq!(count, 2);
        }
    }

    #[test]
    fn a_blank_rotated_read_can_be_corrected_without_a_windows_hint() {
        let image = rgba(rotate(&line(), -21., 200, Luma([255])));
        let mut count = 0;
        let out = read(&image, 200, Mode::Capture, |candidate| {
            count += 1;
            let ink = Ink::estimate(candidate).unwrap();
            let angle = axis(candidate, ink).unwrap();
            let text = if angle.abs() < 2.5 { "straight" } else { "" };
            Ok((text.into(), None))
        })
        .unwrap();
        assert_eq!(count, 2);
        assert_eq!(out, "straight");
    }

    #[test]
    fn blank_inputs_and_passive_search_bound_retries() {
        for (sample, max_calls) in [
            (GrayImage::from_pixel(20, 40, Luma([240])), 1),
            (rotate(&line(), 21., 200, Luma([255])), 2),
        ] {
            let mut count = 0;
            let err = read(&rgba(sample), 180, Mode::Clipboard, |_| {
                count += 1;
                Ok(("".into(), None))
            });
            assert!(err.is_err());
            assert!((1..=max_calls).contains(&count));
        }
        assert_eq!(fit(GrayImage::new(1, 10_000), 85).dimensions(), (1, 85));
        assert!(read(&rgba(line()), 0, Mode::Capture, |_| unreachable!()).is_err());
    }
}

#[cfg(test)]
#[test]
fn deskewed_word_boxes_are_returned_to_the_source_image() {
    let candidate = Projection {
        dimensions: (200, 100),
        turn: -90.,
        limit: 400,
        reflow: None,
    };
    let q = candidate.map([40., 40., 60., 160.], (100, 200), None, (400, 200));
    for ((x, y), (a, b)) in q
        .into_iter()
        .zip([(320., 80.), (320., 120.), (80., 120.), (80., 80.)])
    {
        assert!((x - a).abs() < 0.001 && (y - b).abs() < 0.001);
    }
}
