//! The tree contains only bounds, wrapper flags and worker-local references.
//! Path order is outermost to innermost, matching the wheel and drag code.
#[cfg(any(windows, test))]
use super::contains;
use super::{Point, WindowFrame, nested};
#[cfg(any(windows, test))]
use std::ops::Range;

pub(super) fn area(r: WindowFrame) -> i64 {
    i64::from(r.2.saturating_sub(r.0)) * i64::from(r.3.saturating_sub(r.1))
}

#[cfg(any(windows, test))]
pub(super) fn page(rect: WindowFrame, base: WindowFrame) -> bool {
    let wide = |l: i32, r: i32, a: i32, b: i32| {
        5 * i64::from(r.saturating_sub(l)) >= 4 * i64::from(b.saturating_sub(a))
    };
    wide(rect.0, rect.2, base.0, base.2) && wide(rect.1, rect.3, base.1, base.3)
}

#[cfg(any(windows, test))]
pub(super) struct Node<T> {
    pub frame: WindowFrame,
    pub wrapper: bool,
    pub children: Range<usize>,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub data: T,
}

#[cfg(any(windows, test))]
impl<T> Node<T> {
    pub fn new(frame: WindowFrame, wrapper: bool, data: T) -> Self {
        Self {
            frame,
            wrapper,
            children: 0..0,
            data,
        }
    }
}

fn surrounds(r: WindowFrame, inside: WindowFrame) -> bool {
    r.0 <= inside.0 && r.1 <= inside.1 && r.2 >= inside.2 && r.3 >= inside.3
}

// UIA can expose elements that extend outside a layout container. Clip
// against the screen and owning HWND, then keep only real enclosing parents.
pub(super) fn path(
    root: WindowFrame,
    trail: impl IntoIterator<Item = WindowFrame>,
    at: Point,
) -> Vec<WindowFrame> {
    let mut result = vec![root];
    for frame in trail {
        let Some(child) = nested(root, frame, at) else {
            continue;
        };
        while result.len() > 1 && !surrounds(*result.last().unwrap(), child) {
            result.pop();
        }
        if result.last() != Some(&child) {
            result.push(child);
        }
    }
    result
}

// Later children are painted on top. Chromium often appends a blank
// full-extent Pane or Group over its actual tab strip and web contents.
// Only backtrack through such wrappers, never through an actual control.
#[cfg(any(windows, test))]
pub(super) fn walk<T>(
    nodes: &mut Vec<Node<T>>,
    at: Point,
    mut expand: impl FnMut(&mut Vec<Node<T>>, usize) -> bool,
    mut progress: impl FnMut(&[usize], &[Node<T>]),
) -> (Vec<WindowFrame>, bool) {
    let mut trail = vec![0];
    let mut pending = false;
    for _ in 0..80 {
        let i = *trail.last().unwrap();
        if !expand(nodes, i) {
            pending = true;
            break;
        }
        let last = |mut range: Range<usize>| range.rfind(|&j| contains(nodes[j].frame, at));
        if let Some(child) = last(nodes[i].children.clone()) {
            trail.push(child);
            if nodes[child].frame != nodes[i].frame {
                progress(&trail, nodes);
            }
            continue;
        }
        let mut alternate = None;
        while trail.len() > 1 {
            let child = *trail.last().unwrap();
            let parent = trail[trail.len() - 2];
            if !nodes[child].wrapper || nodes[child].frame != nodes[parent].frame {
                break;
            }
            trail.pop();
            if let Some(earlier) = last(nodes[parent].children.start..child) {
                alternate = Some(earlier);
                break;
            }
        }
        let Some(earlier) = alternate else { break };
        trail.push(earlier);
    }
    let frames = trail.into_iter().map(|i| nodes[i].frame);
    (path(nodes[0].frame, frames, at), pending)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(frame: WindowFrame, wrapper: bool, children: Range<usize>) -> Node<()> {
        let mut item = Node::new(frame, wrapper, ());
        item.children = children;
        item
    }
    #[test]
    fn overlapping_browser_wrappers_allow_the_underlying_tab_to_be_selected() {
        let window = (0, 0, 1800, 1200);
        let bar = (0, 0, 1800, 50);
        let tab = (101, 2, 248, 44);
        let mut nodes = vec![
            node(window, false, 1..3),
            node(window, true, 3..4),
            node(window, true, 4..5),
            node(bar, false, 5..6),
            node(window, true, 0..0),
            node(tab, false, 0..0),
        ];
        let (found, pending) = walk(&mut nodes, (215, 7), |_, _| true, |_, _| {});
        assert_eq!(found, vec![window, bar, tab]);
        assert!(!pending);
        nodes[2] = node((0, 0, 600, 200), false, 0..0);
        assert_eq!(
            walk(&mut nodes, (215, 7), |_, _| true, |_, _| {}).0,
            vec![window, (0, 0, 600, 200)]
        );
    }

    #[test]
    fn wide_lists_deep_trees_and_interrupted_expansion() {
        let window = (-1100, -400, 0, 700);
        let button = (-901, 0, -863, 54);
        let mut nodes = vec![node(window, false, 1..601)];
        nodes.extend((1..601).map(|_| node((-60, 30, -32, 45), false, 0..0)));
        nodes[572] = node(window, true, 601..602);
        nodes.extend((601..634).map(|i| node(window, true, i + 1..i + 2)));
        nodes.push(node(button, false, 0..0));
        assert!(walk(&mut nodes, (-880, 4), |_, i| i < 610, |_, _| {}).1);
        assert_eq!(
            walk(&mut nodes, (-880, 4), |_, _| true, |_, _| {}).0,
            vec![window, button]
        );
    }

    #[test]
    fn long_documents_are_clipped_to_the_visible_monitor() {
        let root = (-1920, -180, 0, 720);
        let field = (-800, 26, -540, 71);
        let out = path(
            root,
            [(-3600, -320, 400, 5090), (-620, 0, -12, 700), field],
            (-600, 30),
        );
        assert_eq!(out, vec![root, field]);
        assert!(page((-1880, -170, -10, 711), root));
        assert!(!page((-1880, -170, -10, 380), root));
    }
}
