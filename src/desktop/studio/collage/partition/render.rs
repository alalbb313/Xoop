//! Scan-convert each convex clipping path. Accumulate edge coverage before
//! compositing a row so adjoining pieces never put a halo over transparent PNGs.
use super::*;

fn rounded(poly: Polygon, radius: f32) -> Polygon {
    if radius <= 0. {
        return poly;
    }
    let n = poly.len();
    let mut out = Vec::new();
    for (i, &(x, y)) in poly.iter().enumerate() {
        let to = |p: Point| {
            let (dx, dy) = (p.0 - x, p.1 - y);
            let d = dx.hypot(dy).max(0.0001);
            (dx / d, dy / d, d)
        };
        let (ax, ay, a) = to(poly[(i + n - 1) % n]);
        let (bx, by, b) = to(poly[(i + 1) % n]);
        let d = radius.min(a.min(b) * 0.5);
        // Same entering/leaving tangents and quadratic corner as the
        // reference D2D geometry, flattened to subpixel accuracy.
        let steps = (d.sqrt() * 2.).ceil().max(2.) as usize;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let (u, v) = ((1. - t) * (1. - t) * d, t * t * d);
            out.push((x + u * ax + v * bx, y + u * ay + v * by));
        }
    }
    out
}

fn span(poly: &[Point], y: f32) -> (f32, f32) {
    let (mut l, mut r) = (f32::MAX, f32::MIN);
    let mut a = *poly.last().unwrap();
    for &b in poly {
        if (a.1 <= y) != (b.1 <= y) {
            let x = a.0 + (b.0 - a.0) * ((y - a.1) / (b.1 - a.1));
            l = l.min(x);
            r = r.max(x);
        }
        a = b;
    }
    (l, r)
}
fn sample(fill: &Fill, mut x: f32, mut y: f32, size: Point, rotation: Point) -> Rgba<u8> {
    let f = fill.frame;
    if fill.angle != 0. {
        let (s, c) = rotation;
        let (cx, cy) = (f.x + f.w * 0.5, f.y + f.h * 0.5);
        let (dx, dy) = ((x - cx) * size.0, (y - cy) * size.1);
        x = cx + (dx * c + dy * s) / size.0;
        y = cy + (dy * c - dx * s) / size.1;
    }
    let (x, y) = ((x - f.x) / f.w, (y - f.y) / f.h);
    if !(0. ..=1.).contains(&x) || !(0. ..=1.).contains(&y) {
        return Rgba([0; 4]);
    }
    let x = if fill.mirror { 1. - x } else { x };
    let (x, y) = match fill.turns {
        1 => (y, 1. - x),
        2 => (1. - x, 1. - y),
        3 => (1. - y, x),
        _ => (x, y),
    };
    let pitch = fill.image.width() as usize * 4;
    let tap = |f: f32, n: u32, stride: usize| {
        let p = (f * n as f32 - 0.5).clamp(0., (n - 1) as f32);
        let i = p as u32;
        (
            i as usize * stride,
            (i + 1).min(n - 1) as usize * stride,
            (p.fract() * 256.).round() as u32,
        )
    };
    filtered(
        fill.image.as_raw(),
        tap(x, fill.image.width(), 4),
        tap(y, fill.image.height(), pitch),
    )
}

impl Part {
    pub(in super::super) fn paint_group(
        &self,
        result: &mut RgbaImage,
        design: Design,
        size: Point,
        (left, top, w, h): (u32, u32, u32, u32),
    ) {
        let polygons = self.group.cells(size, design.gap.min(200) as f32);
        let paths = polygons
            .into_iter()
            .enumerate()
            .map(|(i, poly)| {
                let mut path = rounded(poly, design.radius.min(200) as f32);
                for (x, y) in &mut path {
                    *x *= w as f32 / size.0;
                    *y *= h as f32 / size.1;
                }
                let bounds = bounds(&path);
                let fill = self
                    .group
                    .fills
                    .iter()
                    .find(|f| f.index == i)
                    .or(self.group.base.as_ref());
                let angle = fill.map_or((0., 1.), |f| f.angle.sin_cos());
                (path, bounds, angle, fill)
            })
            .collect::<Vec<_>>();
        let (iw, ih) = self.size();
        let pitch = self.image.width() as usize * 4;
        let (sx, sy) = if self.turns % 2 == 0 {
            (4, pitch)
        } else {
            (pitch, 4)
        };
        let xs = taps(iw, w, sx, matches!(self.turns, 1 | 2) != self.mirror);
        let ys = taps(ih, h, sy, matches!(self.turns, 2 | 3));
        let mut row = vec![[0f32; 4]; w as usize];
        for y in 0..h {
            row.fill([0.; 4]);
            for (path, r, angle, fill) in &paths {
                if r.y >= y as f32 + 1. || r.bottom() <= y as f32 {
                    continue;
                }
                let spans = [0.125, 0.375, 0.625, 0.875].map(|dy| span(path, y as f32 + dy));
                let l = spans.iter().map(|v| v.0).fold(w as f32, f32::min).max(0.) as u32;
                let r = spans
                    .iter()
                    .map(|v| v.1)
                    .fold(0., f32::max)
                    .ceil()
                    .min(w as f32) as u32;
                for x in l..r {
                    let xf = x as f32;
                    let coverage = spans
                        .iter()
                        .map(|&(a, b)| (b.min(xf + 1.) - a.max(xf)).max(0.))
                        .sum::<f32>()
                        * 0.25;
                    if coverage <= 0. {
                        continue;
                    }
                    let pixel = if let Some(fill) = fill {
                        sample(
                            fill,
                            (xf + 0.5) / w as f32,
                            (y as f32 + 0.5) / h as f32,
                            size,
                            *angle,
                        )
                    } else if self.blank.is_some() {
                        self.image[(0, 0)]
                    } else if (iw, ih) == (w, h) {
                        self.sample(x, y, w, h)
                    } else {
                        filtered(self.image.as_raw(), xs[x as usize], ys[y as usize])
                    };
                    let sum = &mut row[x as usize];
                    let alpha = pixel[3] as f32 * coverage;
                    sum[3] += alpha;
                    for k in 0..3 {
                        sum[k] += pixel[k] as f32 * alpha;
                    }
                }
            }
            for (x, &[r, g, b, a]) in row.iter().enumerate() {
                if a < 0.5 {
                    continue;
                }
                let src = Rgba([
                    (r / a).round() as u8,
                    (g / a).round() as u8,
                    (b / a).round() as u8,
                    a.round() as u8,
                ]);
                let dst = &mut result[(left + x as u32, top + y)];
                *dst = over(src, *dst);
            }
        }
    }
}

impl Fill {
    pub(in super::super) fn preview_key(&self) -> (usize, u8, bool) {
        (Arc::as_ptr(&self.image) as usize, self.turns, self.mirror)
    }
    /// Display only. The unmasked part of the adjusted image is translucent
    /// on the canvas and is never baked into the export or the ink layer.
    pub(in super::super) fn preview(
        &self,
        uv: Rect,
        size: Point,
        cell: Polygon,
        design: Design,
        extent: Point,
        moving: bool,
    ) -> Option<Bitmap> {
        let k = (640. / extent.0).min(480. / extent.1).min(1.);
        let w = (extent.0 * k).round().max(1.) as u32;
        let h = (extent.1 * k).round().max(1.) as u32;
        let poly = rounded(cell, design.radius.min(200) as f32);
        let mut data = RgbaImage::new(w, h);
        let rotation = self.angle.sin_cos();
        let bg = design.fill();
        for y in 0..h {
            let v = uv.y + uv.h * (y as f32 + 0.5) / h as f32;
            let (left, right) = span(&poly, v * size.1);
            for x in 0..w {
                let u = uv.x + uv.w * (x as f32 + 0.5) / w as f32;
                let inside = u * size.0 >= left && u * size.0 <= right;
                if !moving && inside {
                    continue;
                }
                let mut src = sample(self, u, v, size, rotation);
                if inside {
                    src = over(src, bg);
                } else {
                    src[3] = (src[3] as f32 * 0.42).round() as u8;
                }
                data[(x, y)] = src;
            }
        }
        Bitmap::from_rgba(w, h, data.into_raw())
    }
}
