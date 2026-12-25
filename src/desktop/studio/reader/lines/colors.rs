//! Recover paper, glyph color and inline links from the frozen source.
//! Measure colored runs along the baseline, including in rotated lines.
use super::*;

type Rgb = [u8; 3];
pub(super) type Run = (f32, f32, Color);

fn rgb([r, g, b]: Rgb) -> Color {
    Color::hex(u32::from_be_bytes([0, r, g, b]))
}
fn median(samples: &[Rgb]) -> Rgb {
    std::array::from_fn(|i| {
        let mut values: Vec<_> = samples.iter().map(|p| p[i]).collect();
        *values.select_nth_unstable(samples.len() / 2).1
    })
}
fn distance(a: Rgb, b: Rgb) -> u32 {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| u32::from(x.abs_diff(y)))
        .sum()
}
fn saturation([r, g, b]: Rgb) -> (u8, f32) {
    let high = r.max(g).max(b);
    let delta = high - r.min(g).min(b);
    (delta, f32::from(delta) / f32::from(high.max(1)))
}

pub(super) fn sample(
    src: &RgbaImage,
    area: [f32; 4],
    quad: Option<capture::Quad>,
) -> (Color, Color, Vec<Run>) {
    let (w, h) = src.dimensions();
    let [l, t, r, b] = area;
    let x = (w as f32 * l) as u32;
    let y = (h as f32 * t) as u32;
    let right = ((w as f32 * r).ceil() as u32).min(w);
    let bottom = ((h as f32 * b).ceil() as u32).min(h);
    let fallback = (Color::hex(0xffffff), Color::hex(0x14181c), Vec::new());
    if x >= right || y >= bottom {
        return fallback;
    }
    let at = |i, j| {
        let [r, g, b, a] = src[(i, j)].0;
        (a >= 32).then_some([r, g, b])
    };
    let mut edge = Vec::new();
    let band = ((bottom - y) / 4).clamp(1, 2).min(right - x);
    for d in 0..band {
        for i in (x..right).step_by(((right - x) / 4096).max(1) as usize) {
            edge.extend(at(i, y + d));
            edge.extend(at(i, bottom - 1 - d));
        }
        for j in (y..bottom).step_by(((bottom - y) / 4096).max(1) as usize) {
            edge.extend(at(x + d, j));
            edge.extend(at(right - 1 - d, j));
        }
    }
    let mut bg = if edge.is_empty() {
        [255; 3]
    } else {
        median(&edge)
    };
    let mut samples = Vec::new();
    let stride = ((right - x) as f32 * (bottom - y) as f32 / 65536.)
        .sqrt()
        .ceil()
        .max(1.) as usize;
    let (origin, axis) = if let Some(q) = quad {
        let a = (q[0].0 * w as f32, q[0].1 * h as f32);
        (a, (q[1].0 * w as f32 - a.0, q[1].1 * h as f32 - a.1))
    } else {
        ((x as f32, y as f32), ((right - x) as f32, 0.))
    };
    let length2 = (axis.0 * axis.0 + axis.1 * axis.1).max(1.);
    for j in (y..bottom).step_by(stride) {
        for i in (x..right).step_by(stride) {
            let (u, v) = (i as f32 + 0.5, j as f32 + 0.5);
            if quad
                .as_ref()
                .is_some_and(|q| !tilted::contains(q, (u / w as f32, v / h as f32)))
            {
                continue;
            }
            if let Some(pixel) = at(i, j) {
                let fraction = ((u - origin.0) * axis.0 + (v - origin.1) * axis.1) / length2;
                samples.push((pixel, ((fraction * 64.) as usize).min(63)));
            }
        }
    }
    if samples.is_empty() {
        return fallback;
    }
    if edge.is_empty() || edge.iter().filter(|&&p| distance(p, bg) <= 60).count() * 2 < edge.len() {
        bg = median(&samples.iter().map(|&(p, _)| p).collect::<Vec<_>>());
    }
    let [r, g, b] = bg.map(u32::from);
    let neutral = if r * 299 + g * 587 + b * 114 > 150000 {
        [20, 24, 28]
    } else {
        [248, 251, 251]
    };
    let peak = samples
        .iter()
        .map(|&(p, _)| distance(p, bg))
        .max()
        .unwrap_or(0);
    let threshold = (peak * 4 / 10).max(60);
    let mut saturated = Vec::new();
    let mut core = 0;
    let mut bins = [[0u32; 4]; 64];
    for (p, bin) in samples {
        let (delta, sat) = saturation(p);
        if distance(p, bg) >= threshold {
            core += 1;
            if delta >= 40 && sat >= 0.3 {
                saturated.push(p);
            }
        }
        if sat >= 0.35 && distance(p, neutral) >= 45 && (0..3).any(|i| p[i].abs_diff(bg[i]) >= 50) {
            let bin = &mut bins[bin];
            bin[0] += 1;
            for k in 0..3 {
                bin[k + 1] += u32::from(p[k]);
            }
        }
    }
    if saturated.len() >= 8 && saturated.len() * 5 >= core * 4 {
        let color = median(&saturated);
        if saturation(color).1 >= 0.5 {
            return (rgb(bg), rgb(color), vec![]);
        }
    }
    let mut runs = Vec::new();
    let mut i = 0;
    while i < 64 {
        if bins[i][0] == 0 {
            i += 1;
            continue;
        }
        let start = i;
        let mut sum = [0u32; 4];
        while i < 64 && bins[i][0] > 0 {
            for k in 0..4 {
                sum[k] += bins[i][k];
            }
            i += 1;
        }
        let [n, r, g, b] = sum;
        if i - start >= 4 && n >= 12 && n as usize >= (i - start) * 2 {
            let color = [r, g, b].map(|v| (v / n) as u8);
            if saturation(color).1 >= 0.55 {
                runs.push((start as f32 / 64., i as f32 / 64., rgb(color)));
            }
        }
    }
    (rgb(bg), rgb(neutral), runs)
}

impl Line {
    pub(super) fn paint_runs(&self, mut draw: impl FnMut(&str, f32, Color)) {
        let width = self.stops.last().map_or(0., |p| p.1);
        let mut start = 0;
        let mut color = self.ink;
        for pair in self.stops.windows(2) {
            let [(a, left), (b, right)] = [pair[0], pair[1]];
            let fraction = ((left + right) * 0.5) / width.max(1.);
            let next = if self.selection.is_some_and(|(lo, hi)| a >= lo && b <= hi) {
                Color::hex(0xffffff)
            } else {
                self.runs
                    .iter()
                    .find(|&&(l, r, _)| l <= fraction && fraction <= r)
                    .map_or(self.ink, |run| run.2)
            };
            if color != next {
                if start < a {
                    draw(&self.text[start..a], self.advance(start), color);
                }
                color = next;
                start = a;
            }
        }
        if start < self.text.len() {
            draw(&self.text[start..], self.advance(start), color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_link_does_not_recolor_plain_text_or_the_background() {
        let src = RgbaImage::from_fn(128, 18, |x, y| {
            image::Rgba(if !(3..15).contains(&y) {
                [245, 246, 247, 255]
            } else if (74..118).contains(&x) {
                [0, 100, 210, 255]
            } else if (4..69).contains(&x) {
                [30, 30, 30, 255]
            } else {
                [245, 246, 247, 255]
            })
        });
        let (paper, text, runs) = sample(&src, [0., 0., 1., 1.], None);
        assert_eq!(paper, Color::hex(0xf5f6f7));
        assert_eq!(text, Color::hex(0x14181c));
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].2, Color::hex(0x0064d2));
    }
}
