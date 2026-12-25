//! Copies retain the clipped photograph, not the relationship to the layout.
//! The crop is expressed in the new cell's coordinates so re-editing a copy
//! doesn't require rasterising the original or including the artboard colour.
use super::*;

impl Part {
    pub(in super::super) fn detached(&self, size: Point, gap: f32) -> Vec<(Part, Rect)> {
        if self.group.grid.is_none() && self.group.lines.is_empty() {
            return vec![(self.clone(), Rect::new(0., 0., size.0, size.1))];
        }
        self.group
            .cells(size, gap)
            .into_iter()
            .enumerate()
            .map(|(index, poly)| {
                let b = bounds(&poly);
                let x = b.x.floor().max(0.);
                let y = b.y.floor().max(0.);
                let w = (b.right().ceil().min(size.0) - x).max(1.);
                let h = (b.bottom().ceil().min(size.1) - y).max(1.);
                let normalized: Polygon = poly
                    .into_iter()
                    .map(|(u, v)| ((u - x) / w, (v - y) / h))
                    .collect();
                let rect = rectangle(Rect::new(0., 0., 1., 1.));
                let mask = (normalized.len() != 4 || !rect.iter().all(|p| normalized.contains(p)))
                    .then_some(normalized);
                let mut cell = Part {
                    label: self.label.clone(),
                    image: self.image.clone(),
                    turns: 0,
                    mirror: false,
                    blank: None,
                    placement: None,
                    group: Group {
                        mask,
                        ..Group::default()
                    },
                };
                if self.blank.is_some() && !self.group.filled(index) {
                    cell.blank = Some((w as u32, h as u32));
                } else {
                    let mut photo = self.photo(index);
                    let r = photo.frame;
                    photo.frame = Rect::new(
                        (r.x * size.0 - x) / w,
                        (r.y * size.1 - y) / h,
                        r.w * size.0 / w,
                        r.h * size.1 / h,
                    );
                    photo.index = 0;
                    cell.blank = None;
                    cell.turns = photo.turns;
                    cell.mirror = photo.mirror;
                    cell.image = photo.image.clone();
                    cell.group.base = Some(photo);
                }
                (cell, Rect::new(x, y, w, h))
            })
            .collect()
    }
}

impl Group {
    pub(in super::super) fn crossing(&self, stroke: Line, (w, h): Point) -> Option<Line> {
        let Some(mask) = self.mask.as_deref() else {
            return stroke.crossing((w, h));
        };
        // Parametric clipping against the actual polygon, not its bounding box.
        let Line((x, y), (r, b)) = stroke;
        if (r - x).hypot(b - y) < 1. {
            return None;
        }
        let mut enter = 0f32;
        let mut exit = 1f32;
        for (&(ax, ay), &(bx, by)) in mask.iter().zip(mask.iter().cycle().skip(1)) {
            let side = |u: f32, v: f32| (bx - ax) * (v / h - ay) - (by - ay) * (u / w - ax);
            let a = side(x, y);
            let z = side(r, b);
            if a < 0. && z < 0. {
                return None;
            }
            if a < 0. {
                enter = enter.max(a / (a - z));
            }
            if z < 0. {
                exit = exit.min(a / (a - z));
            }
        }
        if enter <= 0.001 || exit >= 0.999 || enter >= exit {
            return None;
        }
        let at = |t: f32| ((x + (r - x) * t) / w, (y + (b - y) * t) / h);
        Some(Line(at(enter), at(exit)))
    }

    pub(in super::super) fn slide(
        &self,
        line: Line,
        end: Option<usize>,
        start: Point,
        at: Point,
        size: Point,
    ) -> Line {
        let Some(mask) = self.mask.as_deref() else {
            return line.slide(end, start, at, size);
        };
        let project = |p: Point, index: usize| {
            if end.is_some_and(|e| e != index) {
                return p;
            }
            let original = (p.0 * size.0, p.1 * size.1);
            let target = if end.is_some() {
                at
            } else {
                (original.0 + at.0 - start.0, original.1 + at.1 - start.1)
            };
            let mut distance = f32::MAX;
            let mut result = p;
            for (&a, &b) in mask.iter().zip(mask.iter().cycle().skip(1)) {
                let edge = Line(a, b).scaled(size);
                let d = edge.distance(original);
                if d >= distance {
                    continue;
                }
                let (dx, dy) = (edge.1.0 - edge.0.0, edge.1.1 - edge.0.1);
                let len = dx * dx + dy * dy;
                if len < 0.0001 {
                    continue;
                }
                distance = d;
                let t =
                    (((target.0 - edge.0.0) * dx + (target.1 - edge.0.1) * dy) / len).clamp(0., 1.);
                result = (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
            }
            result
        };
        Line(project(line.0, 0), project(line.1, 1))
    }
}
