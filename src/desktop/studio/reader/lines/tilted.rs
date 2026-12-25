//! Keep layout, byte advances and editing in the row's local coordinates.
//! The view, pin and export only transform geometry at their boundaries.
use super::*;

fn rotate((x, y): Point, (cx, cy): Point, angle: f32) -> Point {
    if angle == 0. {
        return (x, y);
    }
    let (s, c) = angle.sin_cos();
    (
        cx + (x - cx) * c - (y - cy) * s,
        cy + (x - cx) * s + (y - cy) * c,
    )
}
fn center(rect: Rect) -> Point {
    (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5)
}
fn corners(r: Rect) -> capture::Quad {
    [
        (r.x, r.y),
        (r.right(), r.y),
        (r.right(), r.bottom()),
        (r.x, r.bottom()),
    ]
}

fn bounds(points: impl IntoIterator<Item = Point>) -> Rect {
    let (mut l, mut t, mut r, mut b) = (
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    );
    for (x, y) in points {
        l = l.min(x);
        t = t.min(y);
        r = r.max(x);
        b = b.max(y);
    }
    Rect::new(l, t, r - l, b - t)
}

pub(super) fn contains(q: &capture::Quad, (x, y): Point) -> bool {
    (0..4).all(|i| {
        let (a, b) = q[i];
        let (u, v) = q[(i + 1) % 4];
        (u - a) * (y - b) >= (v - b) * (x - a)
    })
}

pub(super) fn frame(q: capture::Quad, (w, h): Point) -> (Rect, f32) {
    let q = q.map(|(x, y)| (x * w, y * h));
    let ux = (q[1].0 - q[0].0 + q[2].0 - q[3].0) * 0.5;
    let uy = (q[1].1 - q[0].1 + q[2].1 - q[3].1) * 0.5;
    let width = ux.hypot(uy).max(1.);
    let height = (q[3].0 - q[0].0).hypot(q[3].1 - q[0].1).max(1.);
    let x = (q[0].0 + q[2].0 - width) * 0.5;
    let y = (q[0].1 + q[2].1 - height) * 0.5;
    (Rect::new(x, y, width, height), uy.atan2(ux))
}

fn path(rect: Rect, pivot: Point, angle: f32, radius: f32) -> cpui::Path {
    let mut path = cpui::Path::new();
    let r = radius.min(rect.w * 0.5).min(rect.h * 0.5);
    let at = |x, y| rotate((x, y), pivot, angle);
    let (x, y) = at(rect.x + r, rect.y);
    path.move_to(x, y);
    for (x, y, dx, dy) in [
        (rect.right(), rect.y, 1., 0.),
        (rect.right(), rect.bottom(), 0., 1.),
        (rect.x, rect.bottom(), -1., 0.),
        (rect.x, rect.y, 0., -1.),
    ] {
        let (u, v) = at(x - dx * r, y - dy * r);
        path.line_to(u, v);
        if r > 0. {
            let (a, b) = at(x, y);
            let (u, v) = at(x - dy * r, y + dx * r);
            path.quad_to(a, b, u, v);
        }
    }
    path.close();
    path
}

pub(super) fn pulse(p: &mut Painter<'_>, rect: Rect, angle: f32, alpha: f32) {
    if angle == 0. {
        return outline(p, rect, alpha);
    }
    let path = path(rect, center(rect), angle, 3.);
    p.fill_path(
        &path,
        cpui::FillRule::NonZero,
        ACCENT.alpha(26. / 255. * alpha),
    );
    p.stroke_path(&path, cpui::StrokeStyle::new(1.), ACCENT.alpha(0.8 * alpha));
}

pub(super) fn paper(p: &mut Painter<'_>, q: capture::Quad, size: Point, top: f32, color: Color) {
    let (mut rect, angle) = frame(q, size);
    rect.y -= top;
    p.fill_path(
        &path(rect.inset(-0.75, -0.75), center(rect), angle, 0.),
        cpui::FillRule::NonZero,
        color,
    );
}

impl Line {
    pub(super) fn local(&self, point: Point) -> Point {
        rotate(point, center(self.rect), -self.angle)
    }
    pub(super) fn screen(&self, point: Point) -> Point {
        rotate(point, center(self.rect), self.angle)
    }
    pub(super) fn visual(&self) -> Rect {
        if self.angle == 0. {
            return self.rect;
        }
        bounds(corners(self.rect).map(|p| self.screen(p)))
    }
    pub(super) fn intersects(&self, rect: Rect) -> bool {
        // Test both rectangles' axes. A corner of the axis-aligned envelope
        // alone must never select a slanted line.
        let overlap = rect.intersect(self.visual());
        if overlap.w <= 0. || overlap.h <= 0. {
            return false;
        }
        if self.angle == 0. {
            return true;
        }
        let local = bounds(corners(rect).map(|p| self.local(p))).intersect(self.rect);
        local.w > 0. && local.h > 0.
    }
    pub(super) fn paint_rect(&self, p: &mut Painter<'_>, area: Rect, color: Color) {
        if self.angle == 0. {
            p.rect(area, color);
        } else {
            p.fill_path(
                &path(area, center(self.rect), self.angle, 0.),
                cpui::FillRule::NonZero,
                color,
            );
        }
    }
}

fn project(q: capture::Quad, size: Point, angle: f32) -> capture::Quad {
    q.map(|(x, y)| rotate((x * size.0, y * size.1), (0., 0.), -angle))
}

// Keep original indices across paragraphs. A rotated or vertical line
// cannot establish the left edge or width of a horizontal text block.
pub(super) fn flow(rows: &[Line], size: Point) -> Flow {
    let marked: Vec<_> = rows
        .iter()
        .map(|line| {
            (line.metrics.bullet_x.is_some() && !line.text.starts_with(metrics::MARKERS))
                .then(|| format!("•  {}", line.text))
        })
        .collect();
    Flow::with_ink(rows.iter().zip(&marked).map(|(line, marked)| {
        let mut area = line
            .physical
            .filter(|_| !line.vertical && line.quad.is_none());
        if let (Some(x), Some(r)) = (line.metrics.bullet_x, area.as_mut()) {
            let right = r.right();
            r.x = x * size.0;
            r.w = (right - r.x).max(1.);
        }
        (
            marked.as_deref().unwrap_or(&line.text),
            area,
            line.metrics.raw_ink,
        )
    }))
}

use crate::desktop::studio::translate::inline::flow::Placement;

struct Block {
    angle: f32,
    area: Rect,
    pad: f32,
    width: f32,
    limit: f32,
    source_px: f32,
}

// Project neighbors into the paragraph's own axes. All distances, including
// the font size, are physical pixels until the final normalized row layout.
fn block(group: &[Line], size: Point, text: &str, all: &[Line]) -> Option<Block> {
    let first = group.first()?;
    let angle = frame(first.quad?, size).1;
    let (s, c) = angle.sin_cos();
    let mut thick = 0.;
    let mut points = Vec::with_capacity(group.len() * 4);
    for line in group {
        let q = line.quad?;
        let projected = project(q, size, angle);
        let edge = |(x, y): Point, (u, v): Point| (x - u).hypot(y - v);
        thick += (edge(projected[0], projected[3]) + edge(projected[1], projected[2])) * 0.5;
        points.extend(projected);
    }
    let area = bounds(points);
    thick /= group.len() as f32;
    let pad = (thick * 0.12).clamp(1.5, 6.);
    let mut right = f32::INFINITY;
    let mut gap = f32::INFINITY;
    let last = group.last()?;
    let mut next = false;
    for line in all {
        let below = next;
        next = std::ptr::eq(line, last);
        let Some(q) = line.quad else { continue };
        if line.vertical || group.as_ptr_range().contains(&(line as *const Line)) {
            continue;
        }
        let neighbor = bounds(project(q, size, angle));
        if below && neighbor.y > area.y {
            gap = neighbor.y - area.y;
        }
        if neighbor.bottom() >= area.y && neighbor.y <= area.bottom() && neighbor.x > area.x + 1. {
            right = right.min(neighbor.x);
        }
    }
    if c > 0.2 {
        let v = if s < 0. { area.bottom() } else { area.y };
        right = right.min((size.0 - 14. + v * s) / c);
    }
    if s > 0.2 {
        let v = if c > 0. { area.bottom() } else { area.y };
        right = right.min((size.1 - 14. - v * c) / s);
    }
    let width = (area.w - 2. * pad)
        .max(4.)
        .max((right - area.x - 2. * pad - 4.).min(4000.));
    let limit = (area.h - 2. * pad).max(4.).max(gap - 2. * pad - 3.);
    let wide = first.text.chars().any(metrics::wide_char);
    let ratio = if wide { 0.96 } else { 0.8 };
    let adjust = if wide && !text.chars().any(metrics::wide_char) {
        0.95
    } else {
        1.
    };
    let source_px = ((thick * 0.72).max(3.) / ratio * adjust).clamp(6., 300.);
    Some(Block {
        angle,
        area,
        pad,
        width,
        limit,
        source_px,
    })
}

fn line_height(fonts: &cpui::FontSystem, font: Font) -> f32 {
    let m = fonts.metrics(font);
    (m.ascent + m.descent).max(1.)
}

// The reference fits each translation into the distance to the next tilted row,
// then shares the smallest scale between rows of similar source size.
pub(super) fn scales(
    paragraphs: &[Placement<'_>],
    size: Point,
    fonts: &cpui::FontSystem,
    dpi: f32,
    all: &[Line],
) -> Vec<f32> {
    let mut result = vec![1.; all.len()];
    let mut fits = Vec::new();
    for p in paragraphs {
        let (Some(first), Some(last)) = (p.rows.first(), p.rows.last()) else {
            continue;
        };
        let range = first.start..last.end;
        let Some(group) = all.get(range.clone()) else {
            continue;
        };
        if p.text.is_empty()
            || group
                .first()
                .is_none_or(|line| line.vertical || line.quad.is_none())
        {
            continue;
        }
        let marked;
        let text = if group[0].metrics.bullet_x.is_some() {
            marked = format!(
                "•  {}",
                p.text.trim_start_matches(metrics::MARKERS).trim_start()
            );
            marked.as_str()
        } else {
            p.text
        };
        let Some(b) = block(group, size, text, all) else {
            continue;
        };
        let height = |scale: f32| {
            let font = metrics::face(true, group[0].metrics.bold, b.source_px * scale);
            let rows = wrapped(fonts, font, text, (b.width - 8.).max(4.));
            rows.len() as f32 * line_height(fonts, font)
        };
        let mut scale = 1.;
        if b.limit.is_finite() && height(1.) > b.limit {
            let mut low = (8. * dpi / b.source_px).clamp(0.4, 1.);
            let mut high = 1.;
            for _ in 0..18 {
                let mid = (low + high) * 0.5;
                if height(mid) <= b.limit {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            scale = low;
        }
        fits.push((range, b.source_px, scale));
    }
    for (range, px, _) in &fits {
        let threshold = (px * 0.18).max(1.2 * dpi);
        let common = fits
            .iter()
            .filter(|(_, other, _)| (other - px).abs() <= threshold)
            .map(|&(_, _, scale)| scale)
            .fold(1., f32::min);
        result[range.clone()].fill(common);
    }
    result
}

pub(super) fn translated(
    group: &[Line],
    size: Point,
    paragraph: &str,
    fonts: &cpui::FontSystem,
    all: &[Line],
    scale: f32,
) -> Option<Vec<Line>> {
    let b = block(group, size, paragraph, all)?;
    let mut row = group[0].clone();
    row.metrics.wide = true;
    row.metrics.left = 0.;
    row.metrics.right = 1.;
    row.metrics.offset = 0.;
    row.metrics.keep_pixels = false;
    let font = row.font(b.source_px * scale);
    let step = line_height(fonts, font);
    row.metrics.em = font.size / step;
    let fragments = wrapped(fonts, font, paragraph, b.width);
    let rect = Rect::new(b.area.x + b.pad, b.area.y + b.pad, b.width, step);
    let first = corners(rect).map(|p| rotate(p, (0., 0.), b.angle));
    let edges = bounds(first);
    let (s, c) = b.angle.sin_cos();
    // At the horizontal crop edge continue downwards. Vertical scrolling
    // can then reach every character of a long paragraph.
    let room = if s > 0. {
        edges.x / s
    } else if s < 0. {
        (size.0 - edges.right()) / -s
    } else {
        f32::INFINITY
    }
    .max(0.);
    row.physical = None;
    row.runs.clear();
    row.selection = None;
    row.stops.clear();
    row.runs.clear();
    let mut rows = Vec::with_capacity(fragments.len());
    for (i, text) in fragments.into_iter().enumerate() {
        let offset = step * i as f32;
        let normal = offset.min(room);
        let overflow = (offset - normal) / c.abs().max(0.5);
        let q = first.map(|(x, y)| {
            (
                (x - normal * s) / size.0,
                (y + normal * c + overflow) / size.1,
            )
        });
        let r = bounds(q);
        row.raw = [r.x, r.y, r.right(), r.bottom()];
        row.quad = Some(q);
        row.text = text.into();
        row.separator = if i == 0 { "\n".into() } else { String::new() };
        rows.push(row.clone());
    }
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_slanted_lines_share_the_fit_and_respect_the_dpi_floor() {
        let size = (260., 160.);
        let region = |y| {
            let q = corners(Rect::new(20., y, 100., 24.)).map(|p| {
                let (x, y) = rotate(p, (0., 0.), 0.1);
                (x / size.0, y / size.1)
            });
            let r = bounds(q);
            Some(capture::OcrRegion {
                bounds: [r.x, r.y, r.right(), r.bottom()],
                quad: Some(q),
                vertical: false,
            })
        };
        let pixels = RgbaImage::new(260, 160);
        let doc =
            Document::from_regions(&pixels, ("abc\nxyz".into(), vec![region(10.), region(40.)]));
        let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
        let text = "long translated phrase ".repeat(20);
        let paragraphs = [
            Placement {
                rows: std::iter::once(0..1).collect(),
                text: &text,
            },
            Placement {
                rows: std::iter::once(1..2).collect(),
                text: "short",
            },
        ];
        let b = block(&doc.rows[..1], size, &text, &doc.rows).unwrap();
        assert!(b.width > 100. && b.limit.is_finite());
        assert_eq!(scales(&paragraphs, size, &fonts, 1., &doc.rows), [0.4, 0.4]);
        let high_dpi = scales(&paragraphs, size, &fonts, 2., &doc.rows);
        assert_eq!(high_dpi[0], high_dpi[1]);
        assert!((high_dpi[0] * b.source_px - 16.).abs() < 0.001);
    }

    #[test]
    fn tilted_marquee_and_wrapped_translation_use_the_baseline() {
        let size = (200., 100.);
        let q = corners(Rect::new(40., 44., 120., 12.)).map(|p| {
            let (x, y) = rotate(p, (100., 50.), 0.5);
            (x / size.0, y / size.1)
        });
        let region = capture::OcrRegion {
            bounds: [0.2, 0.12, 0.8, 0.88],
            quad: Some(q),
            vertical: false,
        };
        let pixels = RgbaImage::new(200, 100);
        let mut doc = Document::from_regions(&pixels, ("abc".into(), vec![Some(region)]));
        let row = &mut doc.rows[0];
        (row.rect, row.angle) = frame(q, size);
        assert!(row.intersects(Rect::new(99., 49., 2., 2.)));
        assert!(!row.intersects(Rect::new(48., 78., 3., 3.)));
        assert!(doc.hit((100., 50.), false).is_some());
        assert_eq!(doc.hit((49., 79.), false), None);
        let text = ["a much longer translated sentence keeps its baseline"; 5].join(" ");
        let result = doc.translated(&text).unwrap();
        assert!(result.rows.len() > 1);
        assert!(result.max_scroll > 0.);
        assert_eq!(result.all_text(), text);
        for row in result.rows {
            let (rect, angle) = frame(row.quad.unwrap(), size);
            assert!((angle - 0.5).abs() < 0.001);
            assert!((row.font_size(rect.h) - 10.8).abs() < 0.001);
            assert!(row.raw[0] >= -0.0001 && row.raw[2] <= 1.0001);
        }
    }
}
