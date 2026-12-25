//! Area filters use a pixel-aligned copy of the underlying annotations.
//! Keep the sampling grid stable across frames, crops and export strips.
use super::*;

impl Tool {
    pub(super) fn filter(self) -> bool {
        matches!(self, Tool::Mosaic | Tool::Invert | Tool::Blur)
    }
}

impl Mark {
    pub(super) fn valid_filter(&self) -> bool {
        matches!(self.points.as_slice(),[a,b] if (a.0-b.0).abs()>=1. && (a.1-b.1).abs()>=1.)
    }

    fn filter_region(&self, (w, h): (u32, u32), pad: u32) -> Option<Region> {
        if !self.valid_filter() {
            return None;
        }
        let (mut x, mut y, mut right, mut bottom) = (w as f32, h as f32, 0f32, 0f32);
        self.path(|_, p| {
            x = x.min(p.0);
            y = y.min(p.1);
            right = right.max(p.0);
            bottom = bottom.max(p.1);
        });
        let (x, y) = (
            (x as u32).saturating_sub(pad),
            (y as u32).saturating_sub(pad),
        );
        let w = (right.ceil() as u32 + pad + 1).min(w).saturating_sub(x);
        let h = (bottom.ceil() as u32 + pad + 1).min(h).saturating_sub(y);
        (w > 0 && h > 0).then_some(Region { x, y, w, h })
    }
}

struct Layer {
    index: usize,
    region: Region,
    image: Bitmap,
}

#[derive(Default)]
pub(super) struct Cache {
    source: Option<Bitmap>,
    watermark: Option<watermark::Style>,
    cursor: bool,
    // Only the prefix through the last sampled layer contributes to its
    // pixels. Highlights are global, including ones above that layer.
    marks: Vec<(usize, Mark)>,
    highlights: Vec<(usize, Mark)>,
    layers: Vec<Layer>,
}

impl Cache {
    pub(super) fn composite(&self, index: usize, r: Region, top: u32, out: &mut sk::Pixmap) {
        let Ok(at) = self.layers.binary_search_by_key(&index, |f| f.index) else {
            return;
        };
        let tile = &self.layers[at];
        let b = tile.region;
        let (x, y) = (b.x.max(r.x), b.y.max(r.y + top));
        let right = (b.x + b.w).min(r.x + out.width());
        let bottom = (b.y + b.h).min(r.y + top + out.height());
        if right <= x || bottom <= y {
            return;
        }
        let width = (right - x) as usize;
        let stride = out.width() as usize;
        for row in y..bottom {
            let from = ((row - b.y) * b.w + x - b.x) as usize * 4;
            let to = (row - r.y - top) as usize * stride + (x - r.x) as usize;
            let bytes = &tile.image.rgba()[from..from + width * 4];
            for (p, src) in out.pixels_mut()[to..to + width]
                .iter_mut()
                .zip(bytes.as_chunks::<4>().0)
            {
                let [r, g, b, a] = *src;
                if a == 0 {
                    continue;
                }
                let mix = |v: u8, base: u8| {
                    ((v as u32 * a as u32 + base as u32 * (255 - a as u32) + 127) / 255) as u8
                };
                let alpha = a + mix(0, p.alpha());
                *p = sk::PremultipliedColorU8::from_rgba(
                    mix(r, p.red()),
                    mix(g, p.green()),
                    mix(b, p.blue()),
                    alpha,
                )
                .unwrap();
            }
        }
    }
}

impl Board {
    fn moving_filter(&self, index: usize) -> bool {
        match &self.drag {
            Some(Drag::Annotation(i, ..)) => *i == index,
            Some(Drag::Group(_)) => self.focused.contains(&index),
            _ => false,
        }
    }

    pub(super) fn prepare_filters(&self, preview: bool) {
        let mut cache = self.filters.borrow_mut();
        let Some((last, _)) = self.active_marks().rev().find(|(i, m)| {
            m.is_lens() || (m.tool.filter() && !(preview && self.moving_filter(*i)))
        }) else {
            if cache.source.is_some() {
                *cache = Cache::default();
            }
            return;
        };
        let same = cache
            .source
            .as_ref()
            .is_some_and(|s| s.rgba().as_ptr() == self.source.rgba().as_ptr())
            && cache.watermark.as_ref() == Some(&self.watermark.style)
            && cache.cursor == self.show_cursor
            // Highlight holes form one background veil, even when added
            // later in the history. All filters sample that same veil.
            && self.active_marks().filter(|(_,m)|m.tool==Tool::Highlight).eq(cache.highlights.iter().map(|(i, m)| (*i, m)));
        let mut unchanged = same;
        let mut used = 0;
        for (i, mark) in self.active_marks().take_while(|(i, _)| *i <= last) {
            if preview && mark.tool.filter() && self.moving_filter(i) {
                continue;
            }
            if unchanged
                && cache
                    .marks
                    .get(used)
                    .is_some_and(|(k, m)| *k == i && m == mark)
            {
                used += 1;
                continue;
            }
            if unchanged || used == 0 {
                unchanged = false;
                cache.marks.truncate(used);
                // Invalidate once at the first difference. All later layers
                // sample only the prefix and any freshly rebuilt layers.
                let keep = cache.marks.last().map(|(i, _)| *i);
                cache
                    .layers
                    .retain(|f| keep.is_some_and(|last| f.index <= last));
            }
            if mark.is_lens()
                && let Some((region, image)) = self.lens_image(mark, i, &cache)
            {
                cache.layers.push(Layer {
                    index: i,
                    region,
                    image,
                });
            }
            if mark.tool.filter()
                && let Some(filter) = self.build_filter(i, mark, &cache)
            {
                cache.layers.push(filter);
            }
            cache.marks.push((i, mark.clone()));
            used += 1;
        }
        if used < cache.marks.len() {
            // Undo or erasing the last filter can remove an entire suffix.
            cache.marks.truncate(used);
            cache.layers.retain(|f| f.index <= last);
        }
        if !same {
            cache.source = Some(self.source.clone());
            cache.watermark = Some(self.watermark.style.clone());
            cache.cursor = self.show_cursor;
            cache.highlights = self
                .active_marks()
                .filter(|(_, m)| m.tool == Tool::Highlight)
                .map(|(i, m)| (i, m.clone()))
                .collect();
        }
    }

    fn build_filter(&self, index: usize, mark: &Mark, cache: &Cache) -> Option<Layer> {
        let t = mark.width.clamp(1., 100.);
        let block = (t * 0.28).round().max(4.) as usize;
        let radius = (t * 0.40).round().max(1.) as usize;
        let pad = match mark.tool {
            Tool::Blur => 2 * radius,
            Tool::Mosaic => block,
            _ => 0,
        };
        let region = mark.filter_region(self.source.size(), pad as u32)?;
        let mut image = self.render_until(region, index, cache);
        let seed = mark.seed;
        let (w, h) = (region.w as usize, region.h as usize);
        let pixels = image.as_mut().as_chunks_mut::<4>().0;
        let mut opaque = true;
        for px in pixels.iter_mut() {
            let alpha = px[3] as u32;
            if alpha < 255 {
                opaque = false;
                for c in &mut px[..3] {
                    *c = ((*c as u32 * alpha + 127) / 255) as u8;
                }
            }
        }
        match mark.tool {
            Tool::Blur => blur(pixels, w, h, radius, seed),
            Tool::Mosaic => pixelate(pixels, w, h, block, seed),
            Tool::Invert => {
                for px in pixels.iter_mut() {
                    let a = px[3];
                    for c in &mut px[..3] {
                        *c = a - *c;
                    }
                }
            }
            _ => return None,
        }
        // Rotate only the clipping window. Even at an angle the filter follows the
        // source pixels and never resamples a previously rotated texture.
        let (cx, cy) = mark.center();
        let (s, c) = mark.angle.sin_cos();
        let rx = (mark.points[0].0 - mark.points[1].0).abs() * 0.5;
        let ry = (mark.points[0].1 - mark.points[1].1).abs() * 0.5;
        if opaque && mark.angle == 0. {
            clip_opaque(pixels, region, (cx, cy), (rx, ry));
        } else {
            for (y, row) in pixels.chunks_exact_mut(w).enumerate() {
                let dy = region.y as f32 + y as f32 + 0.5 - cy;
                for (x, px) in row.iter_mut().enumerate() {
                    let dx = region.x as f32 + x as f32 + 0.5 - cx;
                    let coverage =
                        ((rx - (dx * c + dy * s).abs()).min(ry - (dy * c - dx * s).abs()) + 0.5)
                            .clamp(0., 1.);
                    if coverage == 0. || px[3] == 0 {
                        *px = [0; 4];
                        continue;
                    }
                    let a = px[3] as u32;
                    if a != 255 {
                        for ch in &mut px[..3] {
                            *ch = ((*ch as u32 * 255 + a / 2) / a).min(255) as u8;
                        }
                    }
                    px[3] = (a as f32 * coverage).round() as u8;
                }
            }
        }
        let image = Bitmap::from_rgba(region.w, region.h, image.into_raw())?;
        Some(Layer {
            index,
            region,
            image,
        })
    }

    pub(super) fn draw_filters(&self, ui: &mut Ui<'_>, view: View) -> bool {
        if self.tool == Tool::Patina && !self.live {
            return false;
        }
        self.prepare_filters(true);
        let cache = self.filters.borrow();
        if cache.source.is_none() {
            return false;
        }
        let (w, h) = ui.window_size();
        let canvas = || Style::row().absolute().left(0.).top(0.).size(w, h);
        // Walk the active history once. Rebuilding the erasure mask and
        // visiting every mark for every image layer was quadratic.
        let mut marks = self
            .active_marks()
            .filter(|(_, m)| m.tool != Tool::Highlight)
            .peekable();
        for (n, layer) in cache
            .layers
            .iter()
            .map(Some)
            .chain(std::iter::once(None))
            .enumerate()
        {
            let stop = layer.map_or(usize::MAX, |l| l.index);
            if n == 0 || marks.peek().is_some_and(|(i, _)| *i < stop) {
                ui.container(canvas()).children(|ui| {
                    ui.canvas(w, h).pointer_events_none().paint(|p| {
                        if n == 0 {
                            if self.show_cursor
                                && let Some((x, y, pixels)) = &self.cursor
                            {
                                annotations::draw_cursor(
                                    p,
                                    view,
                                    (*x - self.origin.0, *y - self.origin.1),
                                    pixels,
                                );
                            }
                            self.draw_highlight(view, p);
                        }
                        while let Some((_, m)) = marks.next_if(|(i, _)| *i < stop) {
                            m.draw(view, p);
                        }
                    });
                });
            }
            if let Some(l) = layer {
                let r = view.rect(l.region);
                ui.container(Style::row().absolute().left(r.x).top(r.y).size(r.w, r.h))
                    .children(|ui| {
                        ui.image(&l.image).size(r.w, r.h);
                    });
                // Area filters replace their placeholder rectangle. A lens
                // also draws an outline over its image in the next canvas.
                marks.next_if(|(i, m)| *i == l.index && !m.is_lens());
            }
        }
        true
    }
}

// Most desktop filters are opaque, axis-aligned rectangles. Their interior
// already has its final RGBA value. Visit just the padding and soft edges.
fn clip_opaque(p: &mut [[u8; 4]], r: Region, (cx, cy): Point, (rx, ry): Point) {
    let columns: Vec<_> = (0..r.w)
        .map(|x| (rx - (r.x as f32 + x as f32 + 0.5 - cx).abs() + 0.5).clamp(0., 1.))
        .collect();
    let left = columns
        .iter()
        .position(|&a| a == 1.)
        .unwrap_or(columns.len());
    let right = columns
        .iter()
        .rposition(|&a| a == 1.)
        .map_or(left, |i| i + 1);
    for (y, row) in p.chunks_exact_mut(r.w as usize).enumerate() {
        let v = (ry - (r.y as f32 + y as f32 + 0.5 - cy).abs() + 0.5).clamp(0., 1.);
        if v == 0. {
            row.fill([0; 4]);
            continue;
        }
        let (a, b) = if v == 1. { (left, right) } else { (0, 0) };
        for i in (0..a).chain(b..row.len()) {
            let alpha = columns[i].min(v);
            if alpha == 0. {
                row[i] = [0; 4];
            } else {
                row[i][3] = (alpha * 255.).round() as u8;
            }
        }
    }
}

// Each new region has its own phase. Moving, cloning and undoing a mark
// preserve it, so repainting or exporting never reshuffles individual blocks.
pub(super) fn next_seed() -> u32 {
    use std::sync::{
        LazyLock,
        atomic::{AtomicU32, Ordering},
    };
    static NEXT: LazyLock<AtomicU32> = LazyLock::new(|| {
        let start = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        AtomicU32::new(start.subsec_nanos() ^ std::process::id())
    });
    NEXT.fetch_add(0x9e3779b9, Ordering::Relaxed)
}

fn hash(x: u32, y: u32, seed: u32) -> u32 {
    let h = x
        .wrapping_mul(374761393)
        .wrapping_add(y.wrapping_mul(668265263))
        .wrapping_add(seed.wrapping_mul(2246822519));
    let h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^ (h >> 16)
}

fn pixelate(p: &mut [[u8; 4]], w: usize, h: usize, block: usize, seed: u32) {
    let fraction = |n: u32| (n & 65535) as f32 / 65535.;
    for y in (0..h).step_by(block) {
        let row = (y / block) as u32;
        let end = (y + block).min(h);
        let mut left = -((hash(0xa5a5, row, seed ^ 0x1234567) % block as u32) as i32);
        let mut col = 0;
        while left < w as i32 {
            col += 1;
            let ratio = 0.75 + 0.5 * fraction(hash(col, row, seed ^ 0x6a09e667));
            let x = left.max(0) as usize;
            left += (block as f32 * ratio).round().max(2.) as i32;
            let right = (left.max(0) as usize).min(w);
            if right <= x {
                continue;
            }
            let mut sum = [0u32; 4];
            let mut low = [255u8; 4];
            let mut high = [0u8; 4];
            for v in y..end {
                for pixel in &p[v * w + x..v * w + right] {
                    for i in 0..4 {
                        low[i] = low[i].min(pixel[i]);
                        high[i] = high[i].max(pixel[i]);
                        sum[i] += pixel[i] as u32;
                    }
                }
            }
            let n = ((right - x) * (end - y)) as u32;
            let mut avg = sum.map(|s| (s / n) as u8);
            if (0..4).any(|i| high[i] - low[i] > 8) {
                let factor = 0.8 + 0.4 * fraction(hash(col + 1, row, seed));
                let alpha = avg[3];
                for c in &mut avg[..3] {
                    *c = ((*c as f32 * factor).round() as u8).min(alpha);
                }
            }
            for v in y..end {
                p[v * w + x..v * w + right].fill(avg);
            }
        }
    }
}

fn blur(p: &mut [[u8; 4]], w: usize, h: usize, radius: usize, seed: u32) {
    blur_pass::<1>(p, w, h, radius, seed);
    blur_pass::<16>(p, w, h, radius, seed);
}

// In the vertical pass process a cache line of adjacent columns at once
// instead of walking the entire image height for each individual pixel.
// The largest radius is 40 + 8 jitter. A ring of 128 prefix sums covers
// every possible window and needs at most 32 KiB, even on long captures.
fn blur_pass<const LANES: usize>(p: &mut [[u8; 4]], w: usize, h: usize, radius: usize, seed: u32) {
    // For n <= 97, rounding the reciprocal up adds < 1 / n to the
    // quotient for all possible sums (<= 255*n), preserving integer floor.
    const RECIPROCAL: [u32; 98] = {
        let mut table = [0; 98];
        let mut i = 1;
        while i < table.len() {
            table[i] = (1_u32 << 24).div_ceil(i as u32);
            i += 1;
        }
        table
    };
    debug_assert!((1..=40).contains(&radius));
    let delta = (radius / 5).max(1);
    let (lines, len, stride, step) = if LANES == 1 {
        (h, w, w, 1)
    } else {
        (w, h, 1, w)
    };
    let mut prefix = [[[0u32; 4]; LANES]; 128];
    for line in (0..lines).step_by(LANES) {
        let lanes = LANES.min(lines - line);
        let start = line * stride;
        prefix[0] = [[0; 4]; LANES];
        let mut end = 0;
        for k in 0..len {
            // Read all samples needed by this window before writing in place.
            while end < (k + radius + delta + 1).min(len) {
                for lane in 0..lanes {
                    let px = p[start + end * step + lane];
                    let prev = prefix[end & 127][lane];
                    prefix[(end + 1) & 127][lane] = std::array::from_fn(|i| prev[i] + px[i] as u32);
                }
                end += 1;
            }
            for lane in 0..lanes {
                let (x, y) = if LANES == 1 {
                    (k, line)
                } else {
                    (line + lane, k)
                };
                let jitter = hash(x as u32, y as u32, seed ^ 0x3c6ef372) as usize % (2 * delta + 1);
                let r = (radius + jitter - delta).max(1);
                let (a, b) = (k.saturating_sub(r), (k + r + 1).min(len));
                let inv = RECIPROCAL[b - a];
                let (lo, hi) = (prefix[a & 127][lane], prefix[b & 127][lane]);
                p[start + k * step + lane] =
                    std::array::from_fn(|i| ((hi[i] - lo[i]) * inv >> 24) as u8);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scene() -> Board {
        let rgba = RgbaImage::from_fn(1024, 640, |x, y| {
            Rgba([
                (x % 255) as u8,
                (y % 255) as u8,
                if (x + y) % 2 == 0 { 254 } else { 0 },
                255,
            ])
        });
        let mut b = Board::new(
            Shot {
                x: -100,
                y: 50,
                rgba,
            },
            Action::Capture,
            false,
        )
        .unwrap();
        b.select(Region {
            x: 100,
            y: 60,
            w: 800,
            h: 360,
        });
        b
    }
    fn place(b: &mut Board, t: Tool, start: Point, end: Point) {
        b.command(t);
        let size = (1024., 640.);
        let bar = Toolbar::new(b, size);
        let view = View::new(size, b.full(), false, bar.panel.h);
        b.begin(view, &bar, start);
        b.motion(view, end);
        assert!(b.finish(None).is_none());
    }
    #[test]
    fn rectangular_mosaic_covers_off_diagonal_pixels_and_undo_restores_the_original() {
        let mut b = scene();
        let base = b.render(b.full());
        place(&mut b, Tool::Mosaic, (806., 338.), (180., 128.));
        let m = b.marks().next().unwrap();
        assert_eq!(m.width, 30.);
        assert_eq!(m.points.len(), 2);
        assert!(m.touches((190., 300.), 0.));
        assert!(!m.touches((160., 300.), 0.));
        let rendered = b.render(b.full());
        for pos in [(190, 310), (780, 135), (500, 210)] {
            assert_ne!(base[pos], rendered[pos]);
        }
        for pos in [(179, 178), (806, 200), (500, 338), (180, 127)] {
            assert_eq!(base[pos], rendered[pos]);
        }
        let tile = Region {
            x: 184,
            y: 152,
            w: 200,
            h: 58,
        };
        assert_eq!(
            b.render(tile),
            image::imageops::crop_imm(&rendered, 184, 152, 200, 58).to_image()
        );
        b.undo(false);
        assert_eq!(b.render(b.full()), base);
        b.undo(true);
        assert_eq!(b.render(b.full()), rendered);
    }

    #[test]
    fn filters_sample_earlier_annotations_and_keep_later_shapes_sharp() {
        let mut b = scene();
        place(&mut b, Tool::Pen, (230., 210.), (600., 210.));
        let p = (345, 210);
        let red = b.render(b.full())[p];
        place(&mut b, Tool::Invert, (150., 110.), (680., 330.));
        assert_eq!(
            b.render(b.full())[p],
            Rgba([255 - red[0], 255 - red[1], 255 - red[2], 255])
        );
        let (i, _) = b.active_marks().next().unwrap();
        let Edit::Mark(m) = &mut b.edits[i] else {
            unreachable!()
        };
        m.color = 0xffffff;
        assert_eq!(b.render(b.full())[p], Rgba([0, 0, 0, 255]));
        let (i, _) = b.active_marks().last().unwrap();
        b.focused = vec![i];
        // A new tool from the picker starts a separate operation.
        b.command(Tool::Blur);
        assert!(b.focused.is_empty());
        place(&mut b, Tool::Blur, (124., 93.), (690., 360.));
        let blur = b.render(b.full());
        assert_ne!(blur[p], Rgba([0, 0, 0, 255]));
        assert!(blur[p][2] > 20 && blur[p][2] < 245);
        b.command(Tool::Pen);
        place(&mut b, Tool::Pen, (735., 210.), (172., 210.));
        assert_eq!(b.marks().count(), 4);
        assert_eq!(b.render(b.full())[p], red);
    }

    #[test]
    fn rotation_clips_the_filter_without_rotating_the_sampling_grid() {
        let mut b = scene();
        let base = b.render(b.full());
        place(&mut b, Tool::Invert, (250., 190.), (550., 250.));
        let (i, _) = b.active_marks().last().unwrap();
        let Edit::Mark(m) = &mut b.edits[i] else {
            unreachable!()
        };
        m.angle = std::f32::consts::FRAC_PI_2;
        let result = b.render(b.full());
        assert_eq!(result[(255, 215)], base[(255, 215)]);
        let p = (400, 98);
        assert_eq!(result[p][0], 255 - base[p][0]);
    }

    #[test]
    fn filters_are_stable_on_flat_areas_and_include_tiny_edges() {
        for (w, h) in [(1, 1), (3, 7), (131, 42)] {
            let base = vec![[53, 129, 74, 201]; w * h];
            let mut px = base.clone();
            for level in [1, 4, 30, 40] {
                blur(&mut px, w, h, level, 88);
                assert_eq!(px, base);
                pixelate(&mut px, w, h, level, 71);
                assert_eq!(px, base);
            }
        }
    }

    #[test]
    fn blur_tiles_match_the_seeded_box_average_across_ring_wraps_and_partial_columns() {
        let (w, h) = (149, 271);
        let seed = 0xffc1a8;
        let original: Vec<_> = (0..w * h)
            .map(|i| hash(i as u32, 0, seed).to_le_bytes())
            .collect();
        for radius in [1, 7, 40] {
            let mut observed = original.clone();
            blur(&mut observed, w, h, radius, seed);
            let delta = (radius / 5).max(1);
            let mut expected = original.clone();
            for horizontal in [true, false] {
                let src = expected.clone();
                for (i, dst) in expected.iter_mut().enumerate() {
                    let (x, y) = (i % w, i / w);
                    let jitter =
                        hash(x as u32, y as u32, seed ^ 0x3c6ef372) as usize % (2 * delta + 1);
                    let r = (radius + jitter - delta).max(1);
                    let (at, len) = if horizontal { (x, w) } else { (y, h) };
                    let (a, b) = (at.saturating_sub(r), (at + r + 1).min(len));
                    *dst = std::array::from_fn(|c| {
                        let sum: u32 = (a..b)
                            .map(|k| {
                                let j = if horizontal { y * w + k } else { k * w + x };
                                src[j][c] as u32
                            })
                            .sum();
                        (sum / (b - a) as u32) as u8
                    });
                }
            }
            assert_eq!(observed, expected);
        }
    }

    #[test]
    fn opaque_rectangles_preserve_fractional_edges_including_subpixel_interiors() {
        let r = Region {
            x: 43,
            y: 29,
            w: 60,
            h: 31,
        };
        for (cx, cy, rx, ry) in [
            (49.25, 30.75, 4.25, 1.25),
            (65.5, 39., 0.6, 0.8),
            (75., 51., 29., 11.),
        ] {
            let mut data = vec![[20, 54, 87, 255]; (r.w * r.h) as usize];
            clip_opaque(&mut data, r, (cx, cy), (rx, ry));
            for (i, px) in data.into_iter().enumerate() {
                let dx = (r.x + i as u32 % r.w) as f32 + 0.5 - cx;
                let dy = (r.y + i as u32 / r.w) as f32 + 0.5 - cy;
                let a = ((rx - dx.abs()).min(ry - dy.abs()) + 0.5).clamp(0., 1.);
                assert_eq!(
                    px,
                    if a == 0. {
                        [0; 4]
                    } else {
                        [20, 54, 87, (255. * a).round() as u8]
                    }
                );
            }
        }
    }

    #[test]
    fn trailing_pen_changes_reuse_layers_but_later_highlights_invalidate_them() {
        let mut b = scene();
        place(&mut b, Tool::Invert, (215., 143.), (318., 243.));
        b.prepare_filters(true);
        let old = b.filters.borrow().layers[0].image.clone();
        place(&mut b, Tool::Pen, (360., 272.), (437., 300.));
        b.prepare_filters(true);
        assert_eq!(b.filters.borrow().marks.len(), 1);
        assert_eq!(
            b.filters.borrow().layers[0].image.rgba().as_ptr(),
            old.rgba().as_ptr()
        );
        place(&mut b, Tool::Highlight, (500., 185.), (590., 313.));
        b.prepare_filters(true);
        assert_ne!(b.filters.borrow().layers[0].image.rgba(), old.rgba());
        b.undo(false);
        b.prepare_filters(false);
        assert_eq!(b.filters.borrow().layers[0].image.rgba(), old.rgba());
    }

    struct Preview(Board);
    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assert!(self.0.ui(ui).is_none());
        }
    }
    fn target(b: &Board, t: Tool) -> Point {
        let r = Toolbar::new(b, (1024., 640.)).rect(t).unwrap();
        (r.x + r.w * 0.5, r.y + r.h * 0.5)
    }
    fn mouse(
        ctx: &mut cpui::Context,
        view: &mut cpui::Offscreen,
        b: &mut Preview,
        point: Point,
        pressed: bool,
        down: bool,
        released: bool,
    ) {
        ctx.input.pointer = Some(point);
        ctx.input.pressed = pressed;
        ctx.input.down = down;
        ctx.input.released = released;
        ctx.frame(view, b);
    }

    #[test]
    fn click_opens_properties_hover_switches_filter_and_release_composites_the_pixels() {
        use Tool::*;
        let mut b = Preview(scene());
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut view = cpui::Offscreen::new_transparent(1024., 640., 1.).unwrap();
        let pt = target(&b.0, Mosaic);
        for (press, release) in [(false, false), (true, false), (false, true), (false, false)] {
            mouse(&mut ctx, &mut view, &mut b, pt, press, press, release);
        }
        assert_eq!(b.0.tool, Mosaic);
        let blur = target(&b.0, Blur);
        for pressed in [true, false] {
            mouse(
                &mut ctx, &mut view, &mut b, blur, pressed, pressed, !pressed,
            );
        }
        assert_eq!(b.0.tool, Blur);
        mouse(&mut ctx, &mut view, &mut b, pt, false, false, false);
        assert_eq!(b.0.tool_picker, Some(Mosaic));
        let alt = target(&b.0, Invert);
        for pressed in [true, false] {
            mouse(&mut ctx, &mut view, &mut b, alt, pressed, pressed, !pressed);
        }
        assert_eq!(b.0.tool, Invert);
        mouse(&mut ctx, &mut view, &mut b, (180., 130.), true, true, false);
        mouse(
            &mut ctx,
            &mut view,
            &mut b,
            (740., 360.),
            false,
            true,
            false,
        );
        assert!(b.0.marks().next().is_none());
        mouse(
            &mut ctx,
            &mut view,
            &mut b,
            (740., 360.),
            false,
            false,
            true,
        );
        let expected = b.0.render(b.0.full());
        let frame = view.snapshot();
        let p = (332, 183);
        let [a, r, g, blue] = frame.pixels[(p.1 * 1024 + p.0) as usize].to_be_bytes();
        assert_eq!(expected[p], Rgba([r, g, blue, a]));
        assert_eq!(expected[p][0], 255 - (p.0 % 255) as u8);
    }

    #[test]
    fn reselecting_a_filter_changes_the_same_rectangle_and_wheel_uses_one_unit() {
        let mut b = scene();
        place(&mut b, Tool::Mosaic, (232., 105.), (642., 326.));
        let size = (1024., 640.);
        let bar = Toolbar::new(&b, size);
        let view = View::new(size, b.full(), false, bar.panel.h);
        b.begin(view, &bar, (450., 230.));
        b.finish(None);
        assert!(b.focused_mark().is_some());
        b.command(Tool::Blur);
        assert_eq!(b.marks().count(), 1);
        assert_eq!(b.focused_mark().unwrap().1.tool, Tool::Blur);
        b.wheel(view, b.selected.unwrap(), (460., 250.), -1.);
        assert_eq!(b.focused_mark().unwrap().1.width, 31.);
        b.undo(false);
        assert_eq!(b.marks().next().unwrap().width, 30.);
        b.undo(false);
        assert_eq!(b.marks().next().unwrap().tool, Tool::Mosaic);
    }

    #[test]
    fn slot_keys_do_not_toggle_another_subtool_and_reuse_uses_physical_screen_coordinates() {
        let mut b = Preview(scene());
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut view = cpui::Offscreen::new_transparent(1024., 640., 1.).unwrap();
        b.0.command(Tool::Patina);
        ctx.input.text.push('7');
        ctx.frame(&mut view, &mut b);
        assert_eq!(b.0.tool, Tool::Mosaic);
        b.0.previous_rect = Some([25, 155, 316, 204]);
        ctx.input.text.clear();
        ctx.input.text.push('r');
        ctx.frame(&mut view, &mut b);
        assert_eq!(b.0.screen_rect(), b.0.previous_rect);
        let p = (230., 230.);
        mouse(&mut ctx, &mut view, &mut b, p, true, true, false);
        ctx.input.text.clear();
        ctx.input.text.push('w');
        ctx.input.shift = true;
        mouse(&mut ctx, &mut view, &mut b, p, false, true, false);
        ctx.input.text.clear();
        mouse(&mut ctx, &mut view, &mut b, p, false, false, true);
        assert_eq!(b.0.screen_rect(), Some([25, 145, 316, 204]));
    }

    #[test]
    fn shapes_apply_fill_dash_and_corner_changes_to_export_and_restore_via_undo() {
        let mut b = scene();
        let base = b.render(b.full());
        b.command(Tool::Box);
        b.command(Tool::Fill);
        b.command(Tool::Rounded);
        place(&mut b, Tool::Box, (200., 130.), (500., 350.));
        let filled = b.render(b.full());
        assert_eq!(filled[(200, 130)], base[(200, 130)]);
        assert_eq!(filled[(350, 250)], Rgba([255, 39, 44, 255]));
        let index = b.active_marks().next().unwrap().0;
        b.focused = vec![index];
        b.command(Tool::Dashed);
        let dashed = b.render(b.full());
        assert_eq!(dashed[(350, 250)], base[(350, 250)]);
        let count = (224..472)
            .filter(|&x| dashed[(x, 130)] != base[(x, 130)])
            .count();
        assert!(count > 50 && count < 224);
        b.undo(false);
        assert_eq!(b.render(b.full()), filled);
    }
}
