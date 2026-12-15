//! Edge regions and center transitions follow WindowDirection+Snapping.swift.
//! Calculate them in the global coordinate system, including negative origins.
use crate::{
    layout::{Action, Rect},
    platform::Screen,
};
use Action::*;

struct Edge {
    corners: [Action; 2],
    halves: [Action; 2],
    thirds: [Action; 2],
    wide: [Action; 2],
    half: Action,
    center: Action,
}
impl Edge {
    fn select(&self, p: f32, old: Option<Action>, simple: bool) -> Action {
        let i = usize::from(p > 0.5);
        let distance = p.min(1. - p);
        if distance < 1. / 95. {
            return self.corners[i];
        }
        if simple {
            return self.half;
        }
        if distance < 6. / 95. {
            return self.halves[i];
        }
        if distance < 1. / 3. {
            return self.thirds[i];
        }
        let Some(old) = old else { return self.half };
        if let Some(side) = self.corners.iter().position(|&a| a == old) {
            return self.wide[side];
        }
        if let Some(side) = self.wide.iter().position(|&a| a == old) {
            return if side != i && p != 0.5 {
                self.center
            } else {
                old
            };
        }
        if old == self.center || self.halves.contains(&old) || self.thirds.contains(&old) {
            return if distance < 0.45 {
                self.wide[i]
            } else {
                self.center
            };
        }
        self.half
    }
}

pub fn direction(
    screen: &Screen,
    x: f32,
    y: f32,
    threshold: f32,
    old: Option<Action>,
) -> Option<Action> {
    let a = screen.bounds;
    if !a.contains(x, y) {
        return None;
    }
    let (u, v) = ((x - a.x) / a.w, (y - a.y) / a.h);
    if x < a.x + threshold || x >= a.x + a.w - threshold {
        let left = u < 0.5;
        let edge = Edge {
            corners: if left { [NW, SW] } else { [NE, SE] },
            halves: [Top, Bottom],
            thirds: [TopThird, BottomThird],
            wide: [TopTwo, BottomTwo],
            center: CenterThirdY,
            half: if left { Left } else { Right },
        };
        return Some(edge.select(v, old, a.w / a.h > 4. / 3.));
    }
    if y < a.y + threshold.max((screen.work.y - a.y) / 2.) {
        return Some(if u < 1. / 95. {
            NW
        } else if u > 94. / 95. {
            NE
        } else if !(0.2..=0.8).contains(&u) {
            Top
        } else {
            Maximize
        });
    }
    if y >= a.y + a.h - threshold {
        let edge = Edge {
            corners: [SW, SE],
            halves: [Left, Right],
            thirds: [LeftThird, RightThird],
            wide: [LeftTwo, RightTwo],
            center: CenterThirdX,
            half: Bottom,
        };
        return Some(edge.select(u, old, a.h / a.w > 4. / 3.));
    }
    None
}

/// An edge resize leaves at least one original corner in place. A text drag
/// leaves all four in place. Neither should ever start a snap.
pub fn moved(before: Rect, after: Rect) -> bool {
    let dx = after.x - before.x;
    let dy = after.y - before.y;
    let dr = dx + after.w - before.w;
    let db = dy + after.h - before.h;
    [dx.hypot(dy), dx.hypot(db), dr.hypot(dy), dr.hypot(db)]
        .iter()
        .all(|d| *d >= 2.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edges_and_hysteresis() {
        let screen = Screen {
            bounds: Rect::new(-1600., 0., 1600., 900.),
            work: Rect::new(-1600., 30., 1600., 870.),
        };
        assert_eq!(direction(&screen, -1., 450., 1., None), Some(Right));
        assert_eq!(direction(&screen, -800., 899., 1., None), Some(Bottom));
        assert_eq!(direction(&screen, -2., 898., 1., None), None);
        let snap = |x: f32, y, old| direction(&screen, x - 1600., y, 2., old);
        assert_eq!(snap(430., 14., None), Some(Maximize));
        assert_eq!(snap(430., 15., None), None);
        assert_eq!(snap(1500., 0., None), Some(Top));
        assert_eq!(snap(1599., 0., None), Some(NE));
        assert_eq!(snap(0., 899., None), Some(SW));
        assert_eq!(snap(1., 175., None), Some(Left));
        assert_eq!(snap(1599., 730., None), Some(Right));
        for (x, old, want) in [
            (50., None, Left),
            (200., None, LeftThird),
            (800., None, Bottom),
            (650., Some(Bottom), Bottom),
            (650., Some(LeftThird), LeftTwo),
            (805., Some(LeftTwo), CenterThirdX),
            (905., Some(CenterThirdX), RightTwo),
            (1399., None, RightThird),
        ] {
            assert_eq!(snap(x, 899., old), Some(want));
        }
    }
    #[test]
    fn rejects_content_drag_and_any_stationary_corner() {
        let initial = Rect::new(1., 2., 300., 250.);
        assert!(!moved(initial, initial));
        assert!(!moved(initial, Rect::new(21., 10., 280., 242.)));
        assert!(moved(initial, Rect::new(1., 5., 300., 250.)));
    }
}
