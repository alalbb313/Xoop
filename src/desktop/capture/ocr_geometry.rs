//! Normalize only after measuring the true axes in source pixel space.
pub(in crate::desktop) type Quad = [(f32, f32); 4];

#[derive(Clone, Copy, Debug)]
pub(in crate::desktop) struct OcrRegion {
    pub bounds: [f32; 4],
    pub quad: Option<Quad>,
    pub vertical: bool,
}

impl OcrRegion {
    pub(super) fn from_quad(mut q: Quad, (width, height): (u32, u32)) -> Option<Self> {
        let (w, h) = (width as f32, height as f32);
        if q.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) || w == 0. || h == 0. {
            return None;
        }
        // LwPpOcrEngine: normalize winding, use the longest opposing
        // edges for the baseline, and keep the baseline pointing right.
        let cross = (q[1].0 - q[0].0) * (q[3].1 - q[0].1) - (q[1].1 - q[0].1) * (q[3].0 - q[0].0);
        if cross < 0. {
            q.swap(1, 3);
        }
        let length = |i: usize, j: usize| (q[i].0 - q[j].0).hypot(q[i].1 - q[j].1);
        let mut len = (length(0, 1) + length(3, 2)) * 0.5;
        let mut thick = (length(0, 3) + length(1, 2)) * 0.5;
        if len < thick {
            q.rotate_left(1);
            std::mem::swap(&mut len, &mut thick);
        }
        let dx = q[1].0 - q[0].0 + q[2].0 - q[3].0;
        let dy = q[1].1 - q[0].1 + q[2].1 - q[3].1;
        let angle = if dx < 0. {
            (-dy).atan2(-dx)
        } else {
            dy.atan2(dx)
        };
        let vertical = angle.abs() > 1.02;
        let rotated = !vertical && angle.abs() > 0.026 && thick > 1. && len > 1.2 * thick;
        if rotated {
            let cx = q.iter().map(|p| p.0).sum::<f32>() * 0.25;
            let cy = q.iter().map(|p| p.1).sum::<f32>() * 0.25;
            let (s, c) = angle.sin_cos();
            let half = len * 0.5 + thick * 0.15;
            let depth = thick * 0.65;
            q = [
                (-half, -depth),
                (half, -depth),
                (half, depth),
                (-half, depth),
            ]
            .map(|(x, y)| (cx + c * x - s * y, cy + s * x + c * y));
        }
        let q = q.map(|(x, y)| (x / w, y / h));
        let [mut l, mut t, mut r, mut b] = [1_f32, 1., 0., 0.];
        for (x, y) in q {
            l = l.min(x);
            t = t.min(y);
            r = f32::max(r, x);
            b = f32::max(b, y);
        }
        if !rotated {
            let pad = ((r - l) * w).min((b - t) * h) * 0.15;
            l -= pad / w;
            r += pad / w;
            t -= pad / h;
            b += pad / h;
        }
        let bounds = [l, t, r, b].map(|v| v.clamp(0., 1.));
        (bounds[0] < bounds[2] && bounds[1] < bounds[3]).then_some(Self {
            bounds,
            quad: rotated.then_some(q),
            vertical,
        })
    }
}

// Prevent padded text boxes from picking up ink and background colors from
// adjacent lines. Keep their original centers fixed throughout the pass.
pub(super) fn clamp_lines(regions: &mut [Option<OcrRegion>], height: u32) {
    if height == 0 {
        return;
    }
    let h = height as f32;
    let mut rows: Vec<_> = regions
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let row = item.as_ref()?;
            let [l, t, r, b] = row.bounds;
            (!row.vertical && row.quad.is_none()).then_some((i, (t + b) * 0.5, l, r))
        })
        .collect();
    rows.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
    for (pos, &(i, center, left, right)) in rows.iter().enumerate() {
        let Some(row) = &mut regions[i] else {
            continue;
        };
        let [_, mut top, _, mut bottom] = row.bounds;
        let overlaps = |&(_, y, l, r): &(usize, f32, f32, f32)| {
            (y - center).abs() * h > 0.5
                && right.min(r) - left.max(l) >= (right - left).min(r - l) * 0.20
        };
        // Only the nearest overlapping row in each direction can constrain
        // this box. Stop once even the midpoint is outside the box.
        for item in rows[..pos].iter().rev() {
            let mid = (item.1 + center) * 0.5;
            if mid <= top {
                break;
            }
            if overlaps(item) {
                top = mid;
                break;
            }
        }
        for item in &rows[pos + 1..] {
            let mid = (item.1 + center) * 0.5;
            if mid >= bottom {
                break;
            }
            if overlaps(item) {
                bottom = mid;
                break;
            }
        }
        if (bottom - top) * h >= 2. {
            row.bounds[1] = top;
            row.bounds[3] = bottom;
        }
    }
}

// Prefer full columns of text over the detector's interleaved row order.
// A page title or footer may span all columns, so retry within separate
// horizontal bands. Keep a table's existing order when its rows are sparse.
fn reading_order<T>(lines: &mut [(OcrRegion, T)], w: f32, h: f32) {
    if lines.iter().filter(|(r, _)| r.vertical).count() * 2 > lines.len() {
        lines.sort_by(|(a, _), (b, _)| b.bounds[0].total_cmp(&a.bounds[0]));
        return;
    }
    if lines.len() < 3 || lines.iter().any(|(r, _)| r.vertical || r.quad.is_some()) {
        return;
    }
    fn median(mut values: Vec<f32>) -> f32 {
        let mid = values.len() / 2;
        *values.select_nth_unstable_by(mid, f32::total_cmp).1
    }
    fn arrange<T>(lines: &mut [(OcrRegion, T)], w: f32, h: f32, depth: u8) {
        if lines.len() < 2 || depth >= 12 {
            return;
        }
        let mut slots: Vec<_> = lines
            .iter()
            .map(|(r, _)| {
                let [x, y, right, bottom] = r.bounds;
                [x * w, y * h, right * w, bottom * h]
            })
            .collect();
        slots.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        let mut cuts = vec![0];
        let mut right = slots[0][2];
        for (i, &[x, y, r, b]) in slots.iter().enumerate().skip(1) {
            if x > right + (0.35 * (b - y)).max(3.) {
                cuts.push(i);
            }
            right = right.max(r);
        }
        cuts.push(slots.len());
        if cuts.len() > 2 {
            let mut overlap_top = 0_f32;
            let mut overlap_bottom = h;
            let mut tallest = 1_f32;
            let mut gutters = Vec::new();
            let dense = cuts.windows(2).all(|span| {
                let column = &mut slots[span[0]..span[1]];
                if column.len() < 2 {
                    return false;
                }
                if span[0] > 0 {
                    gutters.push(column[0][0]);
                }
                column.sort_unstable_by(|a, b| a[1].total_cmp(&b[1]));
                let heights = column
                    .iter()
                    .map(|r| {
                        tallest = tallest.max(r[3] - r[1]);
                        r[3] - r[1]
                    })
                    .collect();
                let gaps = column
                    .windows(2)
                    .map(|p| (p[1][1] - p[0][3]).max(0.))
                    .collect();
                overlap_top = overlap_top.max(column[0][1]);
                overlap_bottom = overlap_bottom.min(column[column.len() - 1][3]);
                median(gaps) <= 0.95 * median(heights)
            });
            if dense && overlap_bottom - overlap_top > tallest * 0.5 {
                let col = |r: &OcrRegion| gutters.partition_point(|&edge| edge <= r.bounds[0] * w);
                lines.sort_by(|(a, _), (b, _)| {
                    col(a)
                        .cmp(&col(b))
                        .then_with(|| a.bounds[1].total_cmp(&b.bounds[1]))
                });
                return;
            }
        }
        let space = (0.65 * median(slots.iter().map(|r| r[3] - r[1]).collect())).max(4.);
        slots.sort_unstable_by(|a, b| a[1].total_cmp(&b[1]));
        cuts.clear();
        let mut bottom = slots[0][3];
        for (i, &[_, y, _, b]) in slots.iter().enumerate().skip(1) {
            if y > bottom + space {
                cuts.push(i);
            }
            bottom = bottom.max(b);
        }
        if !cuts.is_empty() {
            lines.sort_by(|(a, _), (b, _)| {
                a.bounds[1]
                    .total_cmp(&b.bounds[1])
                    .then_with(|| a.bounds[0].total_cmp(&b.bounds[0]))
            });
            let mut start = 0;
            for end in cuts.into_iter().chain([lines.len()]) {
                arrange(&mut lines[start..end], w, h, depth + 1);
                start = end;
            }
        }
    }
    arrange(lines, w, h, 0);
}

// Group nearby fragments of the same visual line before the editor samples
// its paper and ink. A tilted row already has its own baseline. Its outer
// envelope must never cause a merge with a neighboring row.
pub(super) fn merge_fragments(
    text: String,
    regions: Vec<Option<OcrRegion>>,
    (width, height): (u32, u32),
) -> (String, Vec<Option<OcrRegion>>) {
    if regions.len() < 2
        || regions.len() != text.lines().count()
        || regions.iter().any(Option::is_none)
    {
        return (text, regions);
    }
    let (w, h) = (width as f32, height as f32);
    let touches = |a: &OcrRegion, b: &OcrRegion| {
        if a.quad.is_some() || a.vertical != b.vertical {
            return false;
        }
        let [l, t, r, d] = a.bounds;
        let [x, y, z, v] = b.bounds;
        if a.vertical {
            let narrow = (r - l).min(z - x);
            r.min(z) - l.max(x) >= 0.6 * narrow
                && (t.max(y) - d.min(v)) * h <= (0.5 * narrow * w).max(4.)
        } else {
            let short = (d - t).min(v - y);
            let aligned = d.min(v) - t.max(y) > 0.5 * short || (d + t - v - y).abs() <= short;
            aligned && (l.max(x) - r.min(z)) * w <= (0.4 * short * h).max(2.5)
        }
    };
    let mut groups: Vec<(OcrRegion, Vec<(f32, &str)>)> = Vec::new();
    for (region, part) in regions.into_iter().flatten().zip(text.lines()) {
        let [l, t, r, b] = region.bounds;
        let fragment = (if region.vertical { t } else { l }, part);
        if region.quad.is_none()
            && let Some((line, parts)) = groups.iter_mut().find(|(line, _)| touches(line, &region))
        {
            let [x, y, z, v] = line.bounds;
            line.bounds = [l.min(x), t.min(y), r.max(z), b.max(v)];
            parts.push(fragment);
        } else {
            groups.push((region, vec![fragment]));
        }
    }
    reading_order(&mut groups, w, h);
    let mut rows = Vec::new();
    let mut boxes = Vec::new();
    for (area, mut parts) in groups {
        parts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut row = String::new();
        for (_, part) in parts {
            if let (Some(a), Some(b)) = (row.chars().next_back(), part.chars().next()) {
                if a == '-'
                    && b.is_ascii_lowercase()
                    && row
                        .chars()
                        .rev()
                        .nth(1)
                        .is_some_and(|c| c.is_ascii_lowercase())
                {
                    row.pop();
                } else if !super::orientation::cjk(a) && !super::orientation::cjk(b) {
                    row.push(' ');
                }
            }
            row.push_str(part);
        }
        rows.push(row);
        boxes.push(Some(area));
    }
    clamp_lines(&mut boxes, height);
    (rows.join("\n"), boxes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_columns_read_top_to_bottom_under_a_spanning_title_without_reordering_a_sparse_table() {
        let row = |x: f32, y: f32, w: f32| {
            Some(OcrRegion {
                bounds: [x, y, x + w, y + 0.08],
                vertical: false,
                quad: None,
            })
        };
        let sample = |gap: f32| {
            merge_fragments(
                "Title\nLeft one\nRight one\nLeft two\nRight two".into(),
                vec![
                    row(0., 0., 0.97),
                    row(0., 0.25, 0.40),
                    row(0.52, 0.25, 0.45),
                    row(0., 0.33 + gap, 0.37),
                    row(0.52, 0.33 + gap, 0.36),
                ],
                (600, 250),
            )
        };
        let (text, boxes) = sample(0.02);
        assert_eq!(text, "Title\nLeft one\nLeft two\nRight one\nRight two");
        assert_eq!(boxes[2].unwrap().bounds[0], 0.);
        assert_eq!(boxes[3].unwrap().bounds[0], 0.52);
        assert_eq!(
            sample(0.2).0,
            "Title\nLeft one\nRight one\nLeft two\nRight two"
        );
    }
    #[test]
    fn clipping_keeps_columns_separate_and_preserves_input_order() {
        let line = |x: f32, y: f32| {
            OcrRegion::from_quad(
                [(x, y), (x + 40., y), (x + 40., y + 10.), (x, y + 10.)],
                (100, 100),
            )
        };
        let mut rows = [line(0., 20.), line(35., 15.), None, line(0., 10.)];
        let neighbor = rows[1].unwrap().bounds;
        clamp_lines(&mut rows, 100);
        assert!(rows[2].is_none());
        assert_eq!(rows[1].unwrap().bounds, neighbor);
        assert!((rows[0].unwrap().bounds[1] - 0.2).abs() < 0.0001);
        assert_eq!(rows[0].unwrap().bounds[1], rows[3].unwrap().bounds[3]);
    }

    #[test]
    fn fragments_follow_their_own_axis_and_never_join_other_columns() {
        let line = |bounds, vertical| {
            Some(OcrRegion {
                bounds,
                quad: None,
                vertical,
            })
        };
        let (text, areas) = merge_fragments(
            "source\nopen\nF1".into(),
            vec![
                line([0.24, 0.2, 0.5, 0.35], false),
                line([0.05, 0.2, 0.23, 0.35], false),
                line([0.7, 0.2, 0.8, 0.35], false),
            ],
            (200, 100),
        );
        assert_eq!(text, "open source\nF1");
        assert_eq!(areas.len(), 2);
        let (text, _) = merge_fragments(
            "左列\n下\n上".into(),
            vec![
                line([0.1, 0., 0.2, 0.9], true),
                line([0.6, 0.4, 0.7, 0.8], true),
                line([0.6, 0., 0.7, 0.39], true),
            ],
            (200, 100),
        );
        assert_eq!(text, "上下\n左列");
    }

    #[test]
    fn detector_point_order_does_not_change_physical_angle() {
        let mut points = [(40., 20.), (240., 70.), (235., 90.), (35., 40.)];
        for i in 0..8 {
            if i == 4 {
                points.reverse();
            }
            points.rotate_left(1);
            let region = OcrRegion::from_quad(points, (300, 120)).unwrap();
            let q = region.quad.unwrap();
            let slope = (q[1].1 - q[0].1) * 120. / ((q[1].0 - q[0].0) * 300.);
            assert!((slope - 0.25).abs() < 0.001 && q[1].0 > q[0].0);
        }
    }

    #[test]
    fn shallow_angles_are_horizontal_and_steep_ones_keep_columns() {
        let q = [(1., 1.), (101., 2.), (101., 22.), (1., 21.)];
        let flat = OcrRegion::from_quad(q, (120, 120)).unwrap();
        assert!(!flat.vertical && flat.quad.is_none());
        let upright = OcrRegion::from_quad(q.map(|(x, y)| (y, x)), (120, 120)).unwrap();
        assert!(upright.vertical && upright.quad.is_none());
    }
}
