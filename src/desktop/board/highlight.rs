//! One 45% veil with the union of the highlighted areas cut out. Preview
//! and export use the same clipped spans, including for rotated ellipses.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Style {
    pub(super) ellipse: bool,
    pub(super) border: bool,
}

struct Hole {
    corners: [Point; 4],
    top: f32,
    bottom: f32,
    sloped: bool,
    ellipse: Option<Ellipse>,
}

// For a rotated ellipse the horizontal chord's center shifts linearly
// with y. Precompute its vertical extent, shear and central half-width.
struct Ellipse {
    center: Point,
    extent: f32,
    shear: f32,
    half: f32,
}

impl Hole {
    fn new(mark: &Mark, outset: f32) -> Option<Self> {
        let [a, b] = mark.points.as_slice() else {
            return None;
        };
        let center @ (cx, cy) = mark.center();
        let rx = (b.0 - a.0).abs() * 0.5 + outset;
        let ry = (b.1 - a.1).abs() * 0.5 + outset;
        if rx < 0.5 || ry < 0.5 {
            return None;
        }
        let ellipse = mark.highlight.ellipse.then(|| {
            let (s, c) = mark.angle.sin_cos();
            let extent = (rx * s).hypot(ry * c);
            Ellipse {
                center,
                extent,
                shear: s * c * (rx * rx - ry * ry) / (extent * extent),
                half: rx * ry / extent,
            }
        });
        let corners = [
            (cx - rx, cy - ry),
            (cx + rx, cy - ry),
            (cx + rx, cy + ry),
            (cx - rx, cy + ry),
        ]
        .map(|p| editing::rotate(p, center, mark.angle));
        let (top, bottom) = if let Some(e) = &ellipse {
            (cy - e.extent, cy + e.extent)
        } else {
            (
                corners.iter().map(|p| p.1).reduce(f32::min)?,
                corners.iter().map(|p| p.1).reduce(f32::max)?,
            )
        };
        Some(Self {
            corners,
            top,
            bottom,
            sloped: mark.angle != 0. || ellipse.is_some(),
            ellipse,
        })
    }

    fn span(&self, y: f32) -> Option<(u32, u32)> {
        if y < self.top || y >= self.bottom {
            return None;
        }
        if let Some(e) = &self.ellipse {
            let dy = y - e.center.1;
            let x = e.center.0 + dy * e.shear;
            let w = e.half * (1. - (dy / e.extent).powi(2)).max(0.).sqrt();
            return Some(((x - w).round() as u32, (x + w).round() as u32));
        }
        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
        let mut a = self.corners[3];
        for b in self.corners {
            if (a.1 <= y) != (b.1 <= y) {
                let x = a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1);
                left = left.min(x);
                right = right.max(x);
            }
            a = b;
        }
        (right > left).then_some((left.round() as u32, right.round() as u32))
    }
}

fn spans(holes: &[Hole], y: u32, rows: &mut Vec<(u32, u32)>) {
    rows.clear();
    rows.extend(holes.iter().filter_map(|h| h.span(y as f32 + 0.5)));
    rows.sort_unstable();
    rows.dedup_by(|next, last| {
        if last.1 >= next.0 {
            last.1 = last.1.max(next.1);
            true
        } else {
            false
        }
    });
}

// Paint union(outer) - union(inner). None denotes the full clip. Horizontal
// bands containing only axis-aligned rectangles need one pass per band.
fn shade(outer: Option<&[Hole]>, inner: &[Hole], clip: Region, mut paint: impl FnMut(Region)) {
    let end = clip.y + clip.h;
    let right = clip.x + clip.w;
    let holes = outer.unwrap_or_default().iter().chain(inner);
    let mut breaks = vec![clip.y, end];
    for hole in holes.clone() {
        let start = (hole.top.round() as u32).clamp(clip.y, end);
        let stop = (hole.bottom.round() as u32).clamp(clip.y, end);
        breaks.extend([start, stop]);
    }
    breaks.sort_unstable();
    breaks.dedup();
    let mut fill = vec![(clip.x, right)];
    let mut exclude = Vec::with_capacity(inner.len());
    for band in breaks.windows(2) {
        let mut y = band[0];
        let h = if holes
            .clone()
            .any(|h| h.sloped && h.top < (band[1] as f32) && h.bottom > y as f32)
        {
            1
        } else {
            band[1] - y
        };
        while y < band[1] {
            if let Some(outer) = outer {
                spans(outer, y, &mut fill);
            }
            spans(inner, y, &mut exclude);
            let mut j = 0;
            for &(a, b) in &fill {
                let mut x = a.max(clip.x);
                let limit = b.min(right);
                while j < exclude.len() && exclude[j].0 < limit && x < limit {
                    let (l, r) = exclude[j];
                    if l > x {
                        paint(Region { x, y, w: l - x, h });
                    }
                    x = x.max(r);
                    if r <= limit {
                        j += 1;
                    }
                }
                if x < limit {
                    paint(Region {
                        x,
                        y,
                        w: limit - x,
                        h,
                    });
                }
            }
            y += h;
        }
    }
}

struct Mask {
    holes: Vec<Hole>,
    border: Option<((u32, u8), Vec<Hole>, Vec<Hole>)>,
}

impl Mask {
    fn new<'a>(marks: impl Iterator<Item = &'a Mark>) -> Self {
        let mut holes = Vec::new();
        let mut bordered = Vec::new();
        let mut width = 1.0_f32;
        for m in marks.filter(|m| m.tool == Tool::Highlight) {
            if let Some(h) = Hole::new(m, 0.) {
                holes.push(h);
                if m.highlight.border {
                    bordered.push(m);
                    width = width.max(m.width);
                }
            }
        }
        let border = bordered.last().map(|m| {
            let outline = |amount| {
                bordered
                    .iter()
                    .filter_map(|m| Hole::new(m, amount))
                    .collect()
            };
            (
                (m.color, m.alpha()),
                outline(width * 0.5),
                outline(-width * 0.5),
            )
        });
        Self { holes, border }
    }

    fn paint(&self, clip: Region, mut draw: impl FnMut(Region, Option<(u32, u8)>)) {
        if self.holes.is_empty() {
            return;
        }
        shade(None, &self.holes, clip, |r| draw(r, None));
        if let Some((color, outer, inner)) = &self.border {
            shade(Some(outer), inner, clip, |r| draw(r, Some(*color)));
        }
    }
}

impl Board {
    pub(super) fn highlight_option(&mut self, tool: Tool) {
        match tool {
            Tool::HighlightBorder => self.highlight_style.border = !self.highlight_style.border,
            _ => self.highlight_style.ellipse = tool == Tool::HighlightEllipse,
        }
        if let Some((index, before)) = self.snapshot()
            && let Edit::Mark(mark) = &mut self.edits[index]
            && mark.tool == Tool::Highlight
        {
            mark.highlight = self.highlight_style;
            self.change(index, before);
        }
    }

    pub(super) fn draw_highlight(&self, view: View, p: &mut Painter<'_>) {
        let draft = match &self.drag {
            Some(Drag::Draw(m, _)) => Some(m),
            _ => None,
        };
        let mask = Mask::new(self.marks().chain(draft));
        if mask.holes.is_empty() {
            return;
        }
        let veil = Color::hex(0).alpha(0.45);
        // A desktop capture maps source pixels directly to device pixels.
        // Shade the disjoint spans directly instead of rasterizing a fresh
        // screen-sized vector mask on every pointer event. File editors can
        // be fractionally scaled, so retain area coverage for their edges.
        if !self.file && !self.embedded && self.pin.is_none() && self.scroll.is_none() {
            mask.paint(self.full(), |r, color| {
                let ink = color.map_or(veil, |(rgb, a)| Color::hex(rgb).alpha(a as f32 / 255.));
                p.rect(view.rect(r), ink);
            });
            return;
        }
        let (mut dim, mut border) = (Path::new(), Path::new());
        mask.paint(self.full(), |r, c| {
            let path = if c.is_some() { &mut border } else { &mut dim };
            path.rounded_rect(view.rect(r), 0.);
        });
        p.fill_path(&dim, cpui::FillRule::NonZero, veil);
        if let Some(((color, alpha), ..)) = mask.border {
            p.fill_path(
                &border,
                cpui::FillRule::NonZero,
                Color::hex(color).alpha(alpha as f32 / 255.),
            );
        }
    }

    pub(super) fn raster_highlight(&self, r: Region, top: u32, layer: &mut sk::Pixmap) {
        let mask = Mask::new(self.marks());
        let strip = Region {
            x: r.x,
            y: r.y + top,
            w: r.w,
            h: layer.height(),
        };
        let mut paint = sk::Paint {
            anti_alias: false,
            ..Default::default()
        };
        mask.paint(strip, |r, color| {
            if let Some((rgb, alpha)) = color {
                let [_, red, green, blue] = rgb.to_be_bytes();
                paint.set_color_rgba8(red, green, blue, alpha);
            } else {
                paint.set_color_rgba8(0, 0, 0, 115);
            }
            if let Some(rect) = sk::Rect::from_xywh(
                (r.x - strip.x) as f32,
                (r.y - strip.y) as f32,
                r.w as f32,
                r.h as f32,
            ) {
                layer.fill_rect(rect, &paint, sk::Transform::identity(), None);
            }
        });
    }
}
