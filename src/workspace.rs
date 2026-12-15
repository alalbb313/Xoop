use crate::{
    layout::{Action, Rect},
    platform::Screen,
};
use Action::*;

pub fn display_at(screens: &[Screen], (x, y): (f32, f32)) -> Option<usize> {
    screens.iter().position(|s| s.bounds.contains(x, y))
}

pub fn sort_screens(screens: &mut Vec<Screen>, clockwise: bool) {
    // Form rows with a common vertical span. This avoids non-transitive
    // pairwise ordering when a tall monitor overlaps two stacked ones.
    screens.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    let mut rows = Vec::new();
    let mut start = 0;
    while start < screens.len() {
        let mut bottom = f32::INFINITY;
        let mut end = start;
        for s in &screens[start..] {
            if s.bounds.y >= bottom {
                break;
            }
            bottom = bottom.min(s.bounds.y + s.bounds.h);
            end += 1;
        }
        screens[start..end].sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
        rows.push(std::collections::VecDeque::from(
            screens[start..end].to_vec(),
        ));
        start = end;
    }
    if !clockwise || rows.len() < 2 {
        return;
    }
    screens.clear();
    while !rows.is_empty() {
        screens.extend(rows.remove(0));
        if let Some(bottom) = rows.pop() {
            screens.extend(rows.iter_mut().filter_map(|row| row.pop_back()));
            screens.extend(bottom.into_iter().rev());
            screens.extend(rows.iter_mut().rev().filter_map(|row| row.pop_front()));
        }
        rows.retain(|row| !row.is_empty());
    }
}

pub fn relative(
    action: Action,
    origin: Rect,
    candidates: impl Iterator<Item = (usize, Rect)>,
) -> Option<usize> {
    let (cx, cy) = origin.center();
    candidates
        .filter_map(|(i, f)| {
            let (x, y) = f.center();
            let (dx, dy) = (x - cx, y - cy);
            let (forward, lateral) = match action {
                LeftScreen | FocusLeft => (-dx, dy),
                RightScreen | FocusRight => (dx, dy),
                TopScreen | FocusUp => (-dy, dx),
                BottomScreen | FocusDown => (dy, dx),
                FocusNextInStack if intersects(f, origin) => return Some((i, 0.)),
                _ => return None,
            };
            (forward > 1.).then_some((i, forward + 2. * lateral.abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}
pub fn screen_for(
    action: Option<Action>,
    screens: &[Screen],
    origin: usize,
    current: usize,
) -> usize {
    let n = screens.len();
    match action {
        Some(Next) => (origin + 1) % n,
        Some(Prev) => (origin + n - 1) % n,
        Some(a) if a.changes_screen() => relative(
            a,
            screens[origin].bounds,
            screens.iter().enumerate().map(|(i, s)| (i, s.bounds)),
        )
        .unwrap_or(origin),
        _ => current,
    }
}

pub fn intersects(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
}

/// Expand around the current frame. Windows already overlapping the target
/// do not constrain it. Loop tests six intervals per axis and retains the
/// largest obstacle-free combination.
pub fn fill(work: Rect, current: Rect, others: impl Iterator<Item = Rect>) -> Rect {
    let obs: Vec<_> = others
        .filter(|r| !intersects(*r, current) && intersects(*r, work))
        .collect();
    let bounds = |x: bool| {
        let axis = |r: Rect| {
            if x {
                (r.x, r.x + r.w)
            } else {
                (r.y, r.y + r.h)
            }
        };
        let (min, max) = axis(work);
        let (a, b) = axis(current);
        let (mut l, mut r) = (min, max);
        for &other in &obs {
            let (c, d) = axis(other);
            if d <= a {
                l = l.max(d)
            }
            if c >= b {
                r = r.min(c)
            }
        }
        [(l, r), (a, r), (l, b), (a, max), (min, b), (min, max)]
    };
    let mut best = current;
    for (x, r) in bounds(true) {
        for (y, b) in bounds(false) {
            let frame = Rect::new(x, y, r - x, b - y).bounded(work);
            if frame.w * frame.h > best.w * best.h && !obs.iter().any(|o| intersects(*o, frame)) {
                best = frame
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clockwise_and_directional_monitors() {
        let mut screens: Vec<_> = [(1, 1), (1, 0), (0, 1), (0, 0)]
            .into_iter()
            .map(|(x, y)| {
                let r = Rect::new(x as f32 * 600., y as f32 * 400., 600., 400.);
                Screen { bounds: r, work: r }
            })
            .collect();
        sort_screens(&mut screens, true);
        assert_eq!(screen_for(Some(BottomScreen), &screens, 0, 0), 3);
        assert_eq!(screen_for(Some(LeftScreen), &screens, 2, 2), 3);
        assert_eq!(screen_for(Some(Prev), &screens, 0, 0), 3);
        assert_eq!(screen_for(Some(Next), &screens, 3, 3), 0);
        sort_screens(&mut screens, false);
        assert_eq!(screen_for(Some(BottomScreen), &screens, 0, 0), 2);
    }
    #[test]
    fn expands_to_nearest_free_boundaries() {
        let bounds = Rect::new(0., 0., 1000., 800.);
        let focus = Rect::new(200., 120., 300., 360.);
        let right = Rect::new(700., 0., 300., 800.);
        assert_eq!(
            fill(bounds, focus, [right, focus].into_iter()),
            Rect::new(0., 0., 700., 800.)
        );
    }
}
