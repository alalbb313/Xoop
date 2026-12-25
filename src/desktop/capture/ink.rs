//! Shared pixel analysis for PP-OCR's icon split and the text overlay.
//! Coordinates use half-open pixel spans in the image being sampled.
use image::RgbaImage;
use std::ops::Range;

pub(in crate::desktop) struct Span {
    pub left: u32,
    pub right: u32,
    pub top: u32,
    pub bottom: u32,
}
pub(in crate::desktop) struct Ink {
    pub height: Option<u32>,
    pub top: u32,
    pub groups: Vec<Span>,
}

// ToolOcr keeps the whole run for selection and the middle band for sizing.
// All positions here are relative to the sampled rectangle.
#[derive(Clone, Copy, Debug)]
pub(in crate::desktop) struct LineInk {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    pub core_top: f32,
    pub core_h: f32,
    pub icon_start: Option<f32>,
    pub stroke_ratio: f32,
}

fn gray([r, g, b]: [u8; 3]) -> u8 {
    ((299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)) / 1000) as u8
}

fn bounds(image: &RgbaImage, [l, t, r, b]: [f32; 4]) -> Option<[u32; 4]> {
    let (w, h) = image.dimensions();
    let x = l.floor() as u32;
    let y = t.floor() as u32;
    let end = (r.ceil() as u32).min(w);
    let base = (b.ceil() as u32).min(h);
    let width = end.checked_sub(x)?;
    let height = base.checked_sub(y)?;
    (width >= 4 && height >= 4 && u64::from(width) * u64::from(height) <= 4_000_000)
        .then_some([x, y, end, base])
}

// Bridge one weak row within a glyph. Two weak rows separate runs, so a
// border or divider cannot stretch the line height across a blank strip.
fn best_run(rows: &[u32]) -> Option<Range<usize>> {
    let peak = rows.iter().copied().max()?;
    if peak < 2 {
        return None;
    }
    let threshold = (peak / 10).max(1);
    let (mut start, mut end, mut total) = (0, 0, 0_u64);
    let (mut best, mut best_score) = (None, 0);
    for (i, &count) in rows.iter().enumerate() {
        if count < threshold {
            continue;
        }
        if end == 0 || i > end + 1 {
            start = i;
            total = 0;
        } else if i > end {
            total += u64::from(rows[end]);
        }
        total += u64::from(count);
        end = i + 1;
        let score = total * (end - start) as u64;
        if score > best_score {
            best_score = score;
            best = Some(start..end);
        }
    }
    best
}

// Search for the widest gap starting in the first 45% of the ink span.
// Keep ordinary word spaces unless the first cluster is icon-sized.
fn after_icon(cols: &[u32], height: usize) -> Option<usize> {
    if height < 8 {
        return None;
    }
    let limit = (cols.len() as f32 * 0.45).round() as usize;
    let mut widest = 0..0;
    let mut i = 0;
    while i <= limit && i < cols.len() {
        if cols[i] > 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < cols.len() && cols[i] == 0 {
            i += 1;
        }
        if i - start > widest.len() {
            widest = start..i;
        }
    }
    let fraction = |f: f32| (height as f32 * f).round() as usize;
    (widest.len() >= fraction(0.36)
        && (fraction(0.55)..=fraction(1.35)).contains(&widest.start)
        && cols.len() - widest.end >= fraction(1.2))
    .then_some(widest.end)
}

pub(in crate::desktop) fn line(
    image: &RgbaImage,
    [l, t, r, b]: [f32; 4],
    bg: [u8; 3],
) -> Option<LineInk> {
    let [x, y, end, base] = bounds(image, [l, t, r, b])?;
    let lum = gray(bg);
    let mut cols = vec![0_u32; (end - x) as usize];
    let mut strokes = Vec::new();
    for j in y..base {
        let mut run = 0_u32;
        for (i, count) in cols.iter_mut().enumerate() {
            let [red, green, blue, _] = image[(x + i as u32, j)].0;
            if gray([red, green, blue]).abs_diff(lum) > 40 {
                *count += 1;
            }
            // Stroke width uses channel contrast, including colored strokes
            // that are close in luminance to the background.
            if red
                .abs_diff(bg[0])
                .max(green.abs_diff(bg[1]))
                .max(blue.abs_diff(bg[2]))
                > 48
            {
                run += 1;
            } else if run > 0 {
                strokes.push(run);
                run = 0;
            }
        }
        if run > 0 {
            strokes.push(run);
        }
    }
    let peak = cols.iter().copied().max()?;
    if peak < 2 {
        return None;
    }
    let strong = |&n: &u32| n >= (peak / 10).max(1);
    let left = cols.iter().position(strong)?;
    let right = cols.iter().rposition(strong)? + 1;
    let span = right - left;
    if span < 2 {
        return None;
    }
    let core_start = left + span * 35 / 100;
    let core_end = (left + span * 85 / 100).max(core_start + 1);
    let mut rows = vec![0_u32; (base - y) as usize];
    let mut center = vec![0_u32; rows.len()];
    for (j, (row, mid)) in rows.iter_mut().zip(&mut center).enumerate() {
        for i in left..right {
            let [red, green, blue, _] = image[(x + i as u32, y + j as u32)].0;
            if gray([red, green, blue]).abs_diff(lum) > 40 {
                *row += 1;
                if (core_start..core_end).contains(&i) {
                    *mid += 1;
                }
            }
        }
    }
    let full = best_run(&rows)?;
    let core = best_run(&center)
        .filter(|r| r.len() >= 3)
        .unwrap_or_else(|| full.clone());
    let icon_start = after_icon(&cols[left..right], full.len()).map(|i| (left + i) as f32);
    let stroke_ratio = if strokes.len() >= 8 {
        let quarter = strokes.len() / 4;
        *strokes.select_nth_unstable(quarter).1 as f32 / (b - t).max(1.)
    } else {
        0.
    };
    Some(LineInk {
        left: left as f32,
        right: right as f32,
        top: full.start as f32,
        bottom: full.end as f32,
        core_top: core.start as f32,
        core_h: core.len() as f32,
        icon_start,
        stroke_ratio,
    })
}

pub(in crate::desktop) fn sample(
    image: &RgbaImage,
    area: [f32; 4],
    either_polarity: bool,
) -> Option<Ink> {
    let [x, y, end, base] = bounds(image, area)?;
    let (width, height) = (end - x, base - y);
    let at = |i, j| {
        let [red, green, blue, alpha] = image[(i, j)].0;
        let v = u32::from(gray([red, green, blue]));
        (255 - (255 - v) * u32::from(alpha) / 255) as u8
    };
    let mut ring = Vec::with_capacity(((width + height) * 2) as usize);
    for i in x..end {
        ring.extend([at(i, y), at(i, base - 1)]);
    }
    for j in y..base {
        ring.extend([at(x, j), at(end - 1, j)]);
    }
    let mid = ring.len() / 2;
    let bg = *ring.select_nth_unstable(mid).1;
    let mut rows = vec![0_u32; height as usize];
    let mut groups: Vec<Span> = Vec::new();
    for i in x..end {
        let (mut top, mut bottom) = (base, y);
        for j in y..base {
            let value = at(i, j);
            if value.abs_diff(bg) > 40 && (either_polarity || (value < bg) == (bg > 128)) {
                top = top.min(j);
                bottom = j + 1;
                rows[(j - y) as usize] += 1;
            }
        }
        if top >= bottom {
            continue;
        }
        if let Some(prev) = groups.last_mut().filter(|s| s.right == i) {
            prev.top = prev.top.min(top);
            prev.bottom = prev.bottom.max(bottom);
            prev.right = i + 1;
        } else {
            groups.push(Span {
                left: i,
                right: i + 1,
                top,
                bottom,
            });
        }
    }
    let peak = rows.iter().copied().max()?;
    let mut top = y;
    let height = if peak >= (width / 40).max(2) {
        let substantial = |&n: &u32| n >= (peak / 10).max(1);
        let first = rows.iter().position(substantial)?;
        let last = rows.iter().rposition(substantial)?;
        top += first as u32;
        Some((last + 1 - first) as u32)
    } else {
        None
    };
    Some(Ink {
        height,
        top,
        groups,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn body_excludes_sidebar_icon_and_positions_are_crop_relative() {
        for bg in [0u8, 255] {
            let image = RgbaImage::from_fn(128, 48, |x, y| {
                let icon = (13..33).contains(&x) && (9..29).contains(&y);
                let text = (41..103).contains(&x) && (13..25).contains(&y);
                let v = if icon || text { 255 - bg } else { bg };
                Rgba([v, v, v, 255])
            });
            let ink = line(&image, [11., 7., 111., 37.], [bg; 3]).unwrap();
            assert_eq!((ink.left, ink.right), (2., 92.));
            assert_eq!((ink.top, ink.bottom), (2., 22.));
            assert_eq!((ink.core_top, ink.core_h), (6., 12.));
            assert_eq!(ink.icon_start, Some(30.));
        }
    }

    #[test]
    fn single_empty_row_is_bridged_but_a_separate_rule_is_ignored() {
        assert_eq!(best_run(&[0, 12, 12, 0, 12, 12, 0, 0, 100, 0]), Some(1..6));
        assert_eq!(best_run(&[0, 0, 1, 0]), None);
        assert_eq!(best_run(&[4, 4, 0, 0, 4, 4]), Some(0..2));
    }

    #[test]
    fn stroke_quartile_counts_color_contrast_and_right_edge_runs() {
        let image = RgbaImage::from_fn(24, 16, |x, y| {
            let rgb = match (x, y) {
                (3..=8, 2..=13) => [0; 3],
                (22..=23, 2..=13) => [177, 128, 128],
                _ => [128; 3],
            };
            Rgba([rgb[0], rgb[1], rgb[2], 255])
        });
        let ink = line(&image, [0., 0., 24., 16.], [128; 3]).unwrap();
        assert_eq!((ink.left, ink.right), (3., 9.));
        assert_eq!(ink.stroke_ratio, 2. / 16.);
        assert_eq!(ink.icon_start, None);
        let few = line(&image, [0., 0., 24., 5.], [128; 3]).unwrap();
        assert_eq!(few.stroke_ratio, 0.);
    }

    #[test]
    fn fallback_ink_excludes_rows_below_a_tenth_of_the_peak() {
        for bg in [0u8, 255] {
            let image = RgbaImage::from_fn(180, 24, |x, y| {
                let ink = (10..50).contains(&x) && (7..17).contains(&y)
                    || (10..13).contains(&x) && (3..7).contains(&y)
                    || (48..50).contains(&x) && (17..21).contains(&y)
                    || (x, y) == (120, 1)
                    || (x, y) == (48, 23);
                let v = if ink { 255 - bg } else { bg };
                Rgba([v, v, v, 255])
            });
            let mask = sample(&image, [0., 0., 180., 24.], false).unwrap();
            assert_eq!((mask.top, mask.height), (7, Some(10)));
        }
    }

    #[test]
    fn dark_and_light_text_use_the_same_span() {
        for bg in [0u8, 255] {
            let image = RgbaImage::from_fn(30, 18, |x, y| {
                let v = if (6..14).contains(&x) && (5..15).contains(&y) {
                    255 - bg
                } else {
                    bg
                };
                Rgba([v, v, v, 255])
            });
            let mask = sample(&image, [0., 0., 30., 18.], false).unwrap();
            assert_eq!(mask.height, Some(10));
            assert_eq!(mask.groups.len(), 1);
            assert_eq!(mask.groups[0].left, 6);
        }
    }
}
