//! Window coordinates are in logical points. Scroll offsets are non-positive.
use std::{cell::RefCell, rc::Rc};

pub type Pixels = f32;

pub fn px(value: f32) -> Pixels {
    value
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point<T = Pixels> {
    pub x: T,
    pub y: T,
}
pub fn point<T>(x: T, y: T) -> Point<T> {
    Point { x, y }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size<T = Pixels> {
    pub width: T,
    pub height: T,
}
pub fn size<T>(width: T, height: T) -> Size<T> {
    Size { width, height }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds<T = Pixels> {
    pub origin: Point<T>,
    pub size: Size<T>,
}
impl Bounds {
    pub fn new(origin: Point, size: Size) -> Self {
        Self { origin, size }
    }
    pub fn left(self) -> Pixels {
        self.origin.x
    }
    pub fn top(self) -> Pixels {
        self.origin.y
    }
    pub fn right(self) -> Pixels {
        self.left() + self.size.width
    }
    pub fn bottom(self) -> Pixels {
        self.top() + self.size.height
    }
    pub fn center(self) -> Point {
        point(
            self.left() + self.size.width / 2.,
            self.top() + self.size.height / 2.,
        )
    }
    pub fn left_center(self) -> Point {
        point(self.left(), self.center().y)
    }
    pub fn contains(self, p: Point) -> bool {
        self.left() <= p.x && p.x < self.right() && self.top() <= p.y && p.y < self.bottom()
    }
    pub(super) fn intersect(self, b: Self) -> Self {
        let start = point(self.left().max(b.left()), self.top().max(b.top()));
        Self::new(
            start,
            size(
                (self.right().min(b.right()) - start.x).max(0.),
                (self.bottom().min(b.bottom()) - start.y).max(0.),
            ),
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScrollHandle(Rc<RefCell<Scroll>>);
#[derive(Default, Debug)]
struct Scroll {
    viewport: Bounds,
    rows: Vec<Bounds>,
    offset: f32,
    max: f32,
    pending: Option<(usize, bool)>,
}
impl ScrollHandle {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn offset(&self) -> Point {
        point(0., self.0.borrow().offset)
    }
    pub fn max_offset(&self) -> Point {
        point(0., self.0.borrow().max)
    }
    pub fn set_offset(&self, p: Point) {
        let mut s = self.0.borrow_mut();
        s.pending = None;
        s.offset = p.y.clamp(-s.max, 0.);
    }
    pub fn bounds(&self) -> Bounds {
        self.0.borrow().viewport
    }
    pub fn bounds_for_item(&self, idx: usize) -> Option<Bounds> {
        self.0.borrow().rows.get(idx).copied()
    }
    pub fn top_item(&self) -> usize {
        let s = self.0.borrow();
        s.rows
            .partition_point(|r| r.bottom() + s.offset <= s.viewport.top())
            .min(s.rows.len().saturating_sub(1))
    }
    pub fn scroll_to_item(&self, idx: usize) {
        self.0.borrow_mut().pending = Some((idx, false));
    }
    pub fn scroll_to_top_of_item(&self, idx: usize) {
        self.0.borrow_mut().pending = Some((idx, true));
    }
    /// Row coordinates are always stored unscrolled. This allows a keyboard
    /// command to target a row even before the list has been laid out.
    pub(super) fn layout(&self, viewport: Bounds, rows: Vec<Bounds>, content_height: f32) -> f32 {
        let mut s = self.0.borrow_mut();
        s.viewport = viewport;
        s.rows = rows;
        s.max = (content_height - viewport.size.height).max(0.);
        if let Some((idx, top)) = s.pending.take()
            && let Some(row) = s.rows.get(idx).copied()
        {
            if top || row.top() + s.offset < viewport.top() {
                s.offset = viewport.top() - row.top()
            } else if row.bottom() + s.offset > viewport.bottom() {
                s.offset = viewport.bottom() - row.bottom()
            }
        }
        s.offset = s.offset.clamp(-s.max, 0.);
        s.offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scroll_requests_apply_after_layout_and_clamp_on_shrink() {
        let s = ScrollHandle::new();
        let viewport = Bounds::new(point(25., 50.), size(120., 60.));
        let layout = |n| {
            let rows = (0..n)
                .map(|i| Bounds::new(point(25., 50. + 20. * i as f32), size(120., 20.)))
                .collect();
            s.layout(viewport, rows, n as f32 * 20.)
        };
        s.scroll_to_item(7);
        assert_eq!(layout(12), -100.);
        assert_eq!(s.top_item(), 5);
        s.scroll_to_top_of_item(3);
        assert_eq!(layout(12), -60.);
        assert_eq!(s.bounds_for_item(3).unwrap().top(), 110.);
        assert_eq!(layout(4), -20.);
        assert_eq!(layout(1), 0.);
    }
}
