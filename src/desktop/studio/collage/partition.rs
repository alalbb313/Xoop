//! Geometry in parent image pixels, stored as fractions for output resizing.
mod detached;
mod grid;
mod placement;
mod render;
pub(super) use placement::Placement;
mod split;
#[cfg(test)]
mod tests;
mod transform;

use super::*;
use cpui::Rect;
pub(super) use grid::{Grid, Kind, Seam};
pub(super) use split::Line;
pub(super) type Point = (f32, f32);
pub(super) type Polygon = Vec<Point>;
pub(super) fn rectangle(r: Rect) -> Polygon {
    vec![
        (r.x, r.y),
        (r.right(), r.y),
        (r.right(), r.bottom()),
        (r.x, r.bottom()),
    ]
}
pub(super) fn bounds(poly: &[Point]) -> Rect {
    let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in poly {
        l = l.min(x);
        t = t.min(y);
        r = r.max(x);
        b = b.max(y);
    }
    Rect::new(l, t, (r - l).max(0.), (b - t).max(0.))
}
pub(super) fn inside(poly: &[Point], (x, y): Point) -> bool {
    // All pieces remain convex and clockwise in y-down artboard space.
    poly.len() >= 3
        && poly
            .iter()
            .zip(poly.iter().cycle().skip(1))
            .all(|(&(ax, ay), &(bx, by))| (bx - ax) * (y - ay) - (by - ay) * (x - ax) >= -0.001)
}

#[derive(Clone)]
pub(super) struct Fill {
    index: usize,
    image: Arc<RgbaImage>,
    // The absolute image frame stays put when a layout seam moves.
    pub frame: Rect,
    pub angle: f32,
    pub zoom: f32,
    stretch: bool,
    turns: u8,
    mirror: bool,
}
impl Fill {
    fn fit(&mut self, cell: &[Point], (w, h): Point) {
        let r = bounds(cell);
        let (iw, ih) = self.image.dimensions();
        let (iw, ih) = if self.turns % 2 == 1 {
            (ih, iw)
        } else {
            (iw, ih)
        };
        let k = (r.w / iw as f32).max(r.h / ih as f32);
        let (fw, fh) = if self.stretch {
            (r.w, r.h)
        } else {
            (iw as f32 * k, ih as f32 * k)
        };
        self.frame = Rect::new(
            (r.x + (r.w - fw) * 0.5) / w,
            (r.y + (r.h - fh) * 0.5) / h,
            fw / w,
            fh / h,
        );
    }
}

#[derive(Clone, Default)]
pub(super) struct Group {
    // A copy of one sloping slice is a standalone convex container.
    // Keep its normalized outline when all group links have been removed.
    mask: Option<Polygon>,
    pub lines: Vec<Line>,
    pub grid: Option<Grid>,
    base: Option<Fill>,
    fills: Vec<Fill>,
}
/// Multiple pasted slices can reference the same decoded raster.
pub(super) fn source_pixels(parts: &[Part], destination: Option<Destination>) -> u64 {
    let mut seen = std::collections::HashSet::new();
    let mut pixels = 0;
    for (i, p) in parts.iter().enumerate() {
        let except = destination.filter(|d| d.tile == i).map(|d| d.cell);
        let group = &p.group;
        let mut count = |image: &Arc<RgbaImage>| {
            if seen.insert(Arc::as_ptr(image)) {
                pixels += image.as_raw().len() as u64 / 4;
            }
        };
        count(&p.image);
        for f in &group.fills {
            if Some(f.index) != except {
                count(&f.image);
            }
        }
        if let Some(base) = &group.base
            && (except.is_none() || group.grid.is_some() || !group.lines.is_empty())
        {
            count(&base.image);
        }
    }
    pixels
}

impl Group {
    pub fn plain(&self) -> bool {
        self.mask.is_none()
            && self.lines.is_empty()
            && self.grid.is_none()
            && self.fills.is_empty()
            && self.base.is_none()
    }
    pub fn has_image(&self) -> bool {
        self.base.is_some() || !self.fills.is_empty()
    }
    pub fn filled(&self, index: usize) -> bool {
        self.base.is_some() || self.fills.iter().any(|f| f.index == index)
    }
    pub fn replace(
        &mut self,
        index: usize,
        image: Arc<RgbaImage>,
        stretch: bool,
        size: Point,
        gap: f32,
    ) -> bool {
        let cells = self.cells(size, gap);
        let Some(cell) = cells.get(index) else {
            return false;
        };
        let mut fill = Fill {
            index,
            image,
            frame: Rect::new(0., 0., 1., 1.),
            stretch,
            angle: 0.,
            zoom: 1.,
            turns: 0,
            mirror: false,
        };
        fill.fit(cell, size);
        self.fills.retain(|f| f.index != index);
        if self.grid.is_none() && self.lines.is_empty() {
            self.base = Some(fill);
        } else {
            self.fills.push(fill);
        }
        true
    }
    pub fn cells(&self, size: Point, gap: f32) -> Vec<Polygon> {
        if let Some(grid) = &self.grid {
            grid.layout(size, gap)
                .0
                .into_iter()
                .map(rectangle)
                .collect()
        } else {
            split::pieces(&self.lines, size, gap, self.mask.as_deref())
        }
    }
    pub fn layout(&mut self, grid: Grid, size: Point, gap: f32) -> bool {
        if !self.lines.is_empty() {
            return false;
        }
        let (slots, _) = grid.layout(size, gap);
        if slots.iter().any(|r| r.w < 8. || r.h < 8.) {
            return false;
        }
        self.mask = None;
        self.grid = (slots.len() > 1).then_some(grid);
        self.fills.retain_mut(|f| {
            let Some(slot) = slots.get(f.index) else {
                return false;
            };
            f.fit(&rectangle(*slot), size);
            true
        });
        true
    }
    pub fn recut(&mut self, lines: Vec<Line>, size: Point, gap: f32) -> bool {
        if self.grid.is_some() {
            return false;
        }
        let after = split::pieces(&lines, size, gap, self.mask.as_deref());
        if !lines.is_empty() && after.len() < 2 {
            return false;
        }
        if lines.is_empty() {
            self.fills.clear();
        } else if !self.fills.is_empty() {
            let before = self.cells(size, gap);
            let mut used = vec![false; after.len()];
            // Keep the photo in its spatial piece when intersections reorder
            // the list. Never multiply one decoded image across new slots.
            self.fills.retain_mut(|fill| {
                let Some(old) = before.get(fill.index) else {
                    return false;
                };
                let center = split::centroid(old);
                let found = after
                    .iter()
                    .enumerate()
                    .find(|(i, poly)| !used[*i] && inside(poly, center))
                    .or_else(|| {
                        after
                            .iter()
                            .enumerate()
                            .find(|(i, poly)| !used[*i] && inside(old, split::centroid(poly)))
                    });
                let Some((i, cell)) = found else {
                    return false;
                };
                used[i] = true;
                fill.index = i;
                fill.fit(cell, size);
                true
            });
        }
        self.lines = lines;
        true
    }
}

impl Part {
    // When a photo is first adjusted in a slice, share the source raster and
    // take a private copy of only the image transform.
    pub fn photo(&self, index: usize) -> Fill {
        let mut fill = self
            .group
            .fills
            .iter()
            .find(|f| f.index == index)
            .or(self.group.base.as_ref())
            .cloned()
            .unwrap_or_else(|| Fill {
                image: self.image.clone(),
                index,
                frame: Rect::new(0., 0., 1., 1.),
                turns: self.turns,
                mirror: self.mirror,
                angle: 0.,
                zoom: 1.,
                stretch: false,
            });
        fill.index = index;
        fill
    }
    pub fn set_photo(&mut self, fill: Fill) {
        if self.group.grid.is_none() && self.group.lines.is_empty() {
            self.group.base = Some(fill);
        } else if let Some(old) = self.group.fills.iter_mut().find(|v| v.index == fill.index) {
            *old = fill;
        } else {
            self.group.fills.push(fill);
        }
    }
}
impl Fill {
    pub fn quick(&mut self, id: usize) {
        use std::f32::consts::{FRAC_PI_2, PI};
        match id {
            0 => self.angle += FRAC_PI_2,
            1 => self.angle -= FRAC_PI_2,
            2 | 3 => {
                self.angle = if id == 2 {
                    -self.angle
                } else {
                    PI - self.angle
                };
                self.mirror = !self.mirror;
            }
            _ => {}
        }
    }
}
