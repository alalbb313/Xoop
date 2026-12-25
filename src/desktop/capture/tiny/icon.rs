//! Text detection can merge the icon and the label of a single sidebar row.
//! Remove an OCR prefix only if the bitmap also contains an icon-sized group
//! and a gap distinctly wider than normal letter spacing.
use super::super::{ink, orientation::cjk};
use image::RgbaImage;

pub(super) fn label<'a>(src: &RgbaImage, text: &'a str, rect: [f32; 4]) -> Option<(&'a str, f32)> {
    let [l, t, r, b] = rect;
    let h = b - t;
    if h < 6. || r - l < 8. || text.chars().nth(2).is_none() {
        return None;
    }
    let lead = text.chars().next()?;
    if matches!(lead, '•' | '·' | '●' | '○') {
        return None;
    }
    let (k, _) = text.char_indices().skip(1).take(2).find(|&(_, c)| cjk(c))?;
    let mask = ink::sample(src, rect, true)?;
    let first = mask.groups.first()?.left;
    let pairs = mask
        .groups
        .windows(2)
        .take_while(|pair| (pair[0].right - first) as f32 <= ((r - l) * 0.45).round());
    let best = pairs.max_by_key(|pair| pair[1].left - pair[0].right)?;
    let gap = (best[1].left - best[0].right) as f32;
    let cluster = (best[0].right - first) as f32;
    let start = best[1].left as f32;
    if gap < (0.36 * h).max(4.)
        || !(0.55 * h..=1.2 * h).contains(&cluster)
        || r - start < (1.2 * h).round()
    {
        return None;
    }
    let false_lead = if cjk(lead) {
        matches!(lead, '口' | '必' | '①' | '丝' | '〇' | '囗')
    } else {
        !matches!(lead, '©' | '®' | '™')
    };
    Some((if false_lead { &text[k..] } else { text }, start))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn prefix_needs_visible_gap_and_known_false_lead() {
        let image = RgbaImage::from_fn(112, 20, |x, y| {
            let v = if (2..18).contains(&y) && ((2..18).contains(&x) || (32..105).contains(&x)) {
                0
            } else {
                255
            };
            Rgba([v, v, v, 255])
        });
        let rect = [0., 0., 112., 20.];
        assert_eq!(label(&image, "H系统按键", rect), Some(("系统按键", 32.)));
        assert_eq!(label(&image, "历史记录", rect), Some(("历史记录", 32.)));
        assert_eq!(label(&image, "●历史记录", rect), None);
        assert_eq!(label(&image, "历史记录", [30., 0., 112., 20.]), None);
    }
}
