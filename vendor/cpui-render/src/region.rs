//! Bounded, disjoint damage in physical pixels. Preserve narrow crossing
//! strips when their bounding box would repaint a large unchanged interior.

use crate::draw::canvas::IRect;

/// Room for the outline, magnifier, size label and toolbar as well as
/// damage carried over from a previous presentation surface.
pub(crate) const MAX: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Region {
    rects: [IRect; MAX],
    count: usize,
}

impl Region {
    pub(crate) const EMPTY: Region = Region {
        rects: [IRect {
            x0: 0,
            y0: 0,
            x1: 0,
            y1: 0,
        }; MAX],
        count: 0,
    };

    pub(crate) fn add(&mut self, rect: IRect) {
        if rect.is_empty() {
            return;
        }
        // Keep damage disjoint. Coalesce neighbors that share a whole edge
        // where possible to avoid a second draw call.
        let mut merged = rect;
        while let Some(i) = (0..self.count).find(|&i| joins(self.rects[i], merged)) {
            let previous = self.rects[i];
            let bounds = previous.union(merged);
            if bounds == previous {
                return;
            }
            // Small overlaps still benefit from a single paint callback.
            // A corner of a wide outline can otherwise cost a full 4K frame.
            let extra = area(bounds) - area(previous) - area(merged);
            if extra > 8192 && self.count < MAX && self.add_uncovered(merged) {
                return;
            }
            merged = bounds;
            self.remove(i);
        }
        if self.count < MAX {
            self.rects[self.count] = merged;
            self.count += 1;
            return;
        }
        let grow = |r: IRect| area(r.union(merged)) - area(r);
        let best = (0..self.count).min_by_key(|&i| grow(self.rects[i])).unwrap_or(0);
        let combined = self.rects[best].union(merged);
        self.remove(best);
        self.add(combined);
    }

    // Append just the new pixels. Build in scratch space so capacity
    // exhaustion can fall back to a conservative union without losing ink.
    fn add_uncovered(&mut self, rect: IRect) -> bool {
        let mut pieces = Self::EMPTY;
        pieces.rects[0] = rect;
        pieces.count = 1;
        for &covered in self.iter() {
            for j in (0..pieces.count).rev() {
                let r = pieces.rects[j];
                let cut = covered.intersect(r);
                if cut.is_empty() {
                    continue;
                }
                pieces.remove(j);
                for part in [
                    IRect { y1: cut.y0, ..r },
                    IRect { y0: cut.y1, ..r },
                    IRect { x0: r.x0, x1: cut.x0, ..cut },
                    IRect { x0: cut.x1, x1: r.x1, ..cut },
                ] {
                    if !part.is_empty() {
                        if self.count + pieces.count >= MAX {
                            return false;
                        }
                        pieces.rects[pieces.count] = part;
                        pieces.count += 1;
                    }
                }
            }
        }
        let end = self.count + pieces.count;
        self.rects[self.count..end].copy_from_slice(&pieces.rects[..pieces.count]);
        self.count = end;
        true
    }

    pub(crate) fn merge(&mut self, other: &Region) {
        for &r in other.iter() {
            self.add(r);
        }
    }

    /// Disjoint rectangles.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &IRect> {
        self.rects[..self.count].iter()
    }

    /// Total area in pixels.
    pub(crate) fn area(&self) -> i64 {
        self.iter().map(|&r| area(r)).sum()
    }

    fn remove(&mut self, i: usize) {
        self.rects.copy_within(i + 1..self.count, i);
        self.count -= 1;
    }
}

fn area(r: IRect) -> i64 {
    r.pixels() as i64
}

/// Whether `a` and `b` overlap, or abut along a full edge so their union is a rectangle.
fn joins(a: IRect, b: IRect) -> bool {
    if !a.intersect(b).is_empty() {
        return true;
    }
    (a.x0 == b.x0 && a.x1 == b.x1 && (a.y0 == b.y1 || a.y1 == b.y0))
        || (a.y0 == b.y0 && a.y1 == b.y1 && (a.x0 == b.x1 || a.x1 == b.x0))
}

#[cfg(test)]
mod tests;
