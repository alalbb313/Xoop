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
        // A provider can report a larger layout wrapper after a real
        // control, or repeat the root after clipping a scrolling document.
        // Insert genuine ancestors in wheel order without losing the hit.
        if surrounds(child, *result.last().unwrap()) {
            let depth = result.partition_point(|&r| surrounds(r, child));
            if depth < result.len() && result[depth - 1] != child && surrounds(child, result[depth])
            {
                result.insert(depth, child);
            }
            continue;
        }
        while result.len() > 1 && !surrounds(*result.last().unwrap(), child) {
            result.pop();
        }
        if result.last() != Some(&child) {
            result.push(child);
        }
    }
    result
}

// Chromium can expose an empty Pane or Group over the tab strip. Allow
// small border/rounding differences without ignoring distinct small panes.
#[cfg(any(windows, test))]
fn covers_parent(frame: WindowFrame, parent: WindowFrame) -> bool {
    frame.0.abs_diff(parent.0) <= 2
        && frame.1.abs_diff(parent.1) <= 2
        && frame.2.abs_diff(parent.2) <= 2
        && frame.3.abs_diff(parent.3) <= 2
        && page(frame, parent)
}

// Later children are painted on top. Backtrack only through provisional
// nodes, stopping at the first real control even if it fills its parent.
#[cfg(any(windows, test))]
pub(super) fn walk<T>(
    nodes: &mut Vec<Node<T>>,
    at: Point,
    mut expand: impl FnMut(&mut Vec<Node<T>>, usize) -> bool,
    mut progress: impl FnMut(&[usize], &[Node<T>]),
) -> (Vec<WindowFrame>, bool) {
    let mut trail = vec![0];
    let mut confirmed = trail.len();
    let mut pending = false;
    for _ in 0..80 {
        let i = *trail.last().unwrap();
        if !expand(nodes, i) {
            pending = true;
            break;
        }
        let last = |mut range: Range<usize>| range.rfind(|&j| contains(nodes[j].frame, at));
        let mut next = last(nodes[i].children.clone());
        while next.is_none() && trail.len() > confirmed {
            let skipped = trail.pop().unwrap();
            let parent = *trail.last().unwrap();
            next = last(nodes[parent].children.start..skipped);
        }
        let Some(child) = next else { break };
        let parent = nodes[*trail.last().unwrap()].frame;
        let node = &nodes[child];
        trail.push(child);
        // A thin separator can win the hit test but fail the final size
        // check. Explore its children before falling back to a sibling.
        // Never publish a provisional hit, even on a provider timeout.
        if nested(nodes[0].frame, node.frame, at).is_none()
            || (node.wrapper && covers_parent(node.frame, parent))
        {
            continue;
        }
        confirmed = trail.len();
        if node.frame != parent {
            progress(&trail, nodes);
        }
    }
    let frames = trail.into_iter().take(confirmed).map(|i| nodes[i].frame);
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
    fn near_full_panes_do_not_publish_or_mask_the_control_below() {
        let window = (-1200, -100, 0, 800);
        let tab = (-1100, -90, -900, -50);
        let pane = (-1199, -98, -2, 799);
        let at = (-1050, -70);
        let mut nodes = vec![
            node(window, false, 1..3),
            node(tab, false, 0..0),
            node(pane, true, 0..0),
        ];
        let mut updates = vec![];
        let (found, pending) = walk(
            &mut nodes,
            at,
            |_, _| true,
            |trail, nodes| updates.push(nodes[*trail.last().unwrap()].frame),
        );
        assert_eq!(found, vec![window, tab]);
        assert_eq!(updates, vec![tab]);
        assert!(!pending);
        assert_eq!(
            walk(&mut nodes, at, |_, i| i != 2, |_, _| {}),
            (vec![window], true)
        );
        assert_eq!(
            walk(&mut nodes, (-600, 400), |_, _| true, |_, _| {}).0,
            vec![window]
        );
        // A genuine control at the same bounds, or a visibly distinct
        // pane, must continue to obscure the tab.
        nodes[2].wrapper = false;
        assert_eq!(
            walk(&mut nodes, at, |_, _| true, |_, _| {}).0,
            vec![window, pane]
        );
        nodes[2].wrapper = true;
        nodes[2].frame.0 = window.0 + 3;
        assert_eq!(
            walk(&mut nodes, at, |_, _| true, |_, _| {}).0,
            vec![window, nodes[2].frame]
        );
    }

    #[test]
    fn thin_separators_allow_sibling_hits_and_keep_selectable_descendants() {
        let window = (0, 0, 900, 600);
        let bar = (0, 0, 900, 40);
        let button = (10, 5, 95, 35);
        let at = (50, 20);
        let mut nodes = vec![
            node(window, false, 1..2),
            node(bar, false, 2..4),
            node(button, false, 0..0),
            node((0, 19, 900, 22), false, 0..0),
        ];
        assert_eq!(
            walk(&mut nodes, at, |_, _| true, |_, _| {}).0,
            vec![window, bar, button]
        );
        assert_eq!(
            walk(&mut nodes, (200, 20), |_, _| true, |_, _| {}).0,
            vec![window, bar]
        );
        nodes[3].frame = (48, 0, 52, 40);
        assert_eq!(
            walk(&mut nodes, at, |_, _| true, |_, _| {}).0,
            vec![window, bar, button]
        );
        let icon = (40, 10, 60, 30);
        nodes[3].children = 4..5;
        nodes.push(node(icon, false, 0..0));
        assert_eq!(
            walk(&mut nodes, at, |_, _| true, |_, _| {}).0,
            vec![window, bar, icon]
        );
        nodes[3] = node((48, 0, 53, 40), false, 0..0);
        assert_eq!(
            walk(&mut nodes, at, |_, _| true, |_, _| {}).0,
            vec![window, bar, nodes[3].frame]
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
    fn late_or_repeated_wrappers_do_not_swallow_small_controls() {
        let window = (-400, 0, 900, 600);
        let bar = (-400, 0, 900, 60);
        let group = (-350, 1, -220, 57);
        let button = (-340, 5, -290, 42);
        let frames = [group, button, bar, window, group, (-500, -120, 900, 1000)];
        assert_eq!(
            path(window, frames, (-301, 39)),
            [window, bar, group, button]
        );
        assert_eq!(path(window, frames, (-290, 39)), [window, bar, group]);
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
