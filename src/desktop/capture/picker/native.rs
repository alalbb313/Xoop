//! Keep UI Automation on the picker worker's MTA. Only expand one layer
//! at a time, cache it for nearby points and read geometry locally.
use super::{
    Query, Response, WindowFrame, WindowHit,
    anchors::{self, Anchors},
    intersection, nested,
    tree::{self, Node},
};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Accessibility::{
            AutomationElementMode_Full, CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest,
            IUIAutomationElement, IUIAutomationElementArray, TreeScope, TreeScope_Children,
            TreeScope_Element, UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId,
            UIA_DocumentControlTypeId, UIA_E_TIMEOUT, UIA_GroupControlTypeId,
            UIA_IsOffscreenPropertyId, UIA_ListControlTypeId, UIA_PaneControlTypeId,
            UIA_ToolBarControlTypeId, UIA_TreeControlTypeId,
        },
    },
    core::Result,
};

const MAX_NODES: usize = 12000;
const CACHE_TTL: Duration = Duration::from_millis(700);

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Automation {
    client: IUIAutomation2,
    cache: IUIAutomationCacheRequest,
}

impl Automation {
    fn new() -> Result<Self> {
        unsafe {
            let client: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            let cache = client.CreateCacheRequest()?;
            for property in [
                UIA_BoundingRectanglePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_ControlTypePropertyId,
            ] {
                cache.AddProperty(property)?;
            }
            cache.SetTreeScope(TreeScope(TreeScope_Element.0 | TreeScope_Children.0))?;
            cache.SetAutomationElementMode(AutomationElementMode_Full)?;
            cache.SetTreeFilter(&client.ControlViewCondition()?)?;
            Ok(Self { client, cache })
        }
    }

    fn arm(&self, ms: u32) {
        unsafe {
            let _ = self.client.SetConnectionTimeout(ms);
            let _ = self.client.SetTransactionTimeout(ms);
        }
    }
}

struct Element {
    item: IUIAutomationElement,
    children: Children,
}

enum Children {
    New,
    Reading {
        array: IUIAutomationElementArray,
        count: i32,
        next: i32,
        items: Vec<Node<Element>>,
    },
    Done,
}

impl Element {
    fn new(item: IUIAutomationElement) -> Self {
        Self {
            item,
            children: Children::New,
        }
    }
}

struct Tree {
    hit: WindowHit,
    stamp: Instant,
    nodes: Vec<Node<Element>>,
}

struct Pass<'a> {
    client: &'a Automation,
    current: &'a dyn Fn() -> bool,
    deadline: Instant,
    limit: u32,
}

impl Pass<'_> {
    fn active(&self) -> bool {
        (self.current)() && Instant::now() < self.deadline
    }

    fn expand(&self, nodes: &mut Vec<Node<Element>>, index: usize) -> bool {
        if !self.active() {
            return false;
        }
        if nodes.len() >= MAX_NODES || matches!(nodes[index].data.children, Children::Done) {
            return true;
        }
        let bounds = nodes[0].frame;
        let capacity = MAX_NODES - nodes.len();
        let data = &mut nodes[index].data;
        if matches!(data.children, Children::New) {
            // The root already includes its children. Each deeper level
            // costs a single provider call even if it has hundreds of rows.
            let holder = if index == 0 {
                data.item.clone()
            } else {
                let ms = self
                    .deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u32;
                if ms < 2 {
                    return false;
                }
                self.client.arm(ms.min(self.limit));
                match unsafe { data.item.BuildUpdatedCache(&self.client.cache) } {
                    Ok(value) => value,
                    Err(e) if e.code().0 as u32 == UIA_E_TIMEOUT => return false,
                    Err(_) => {
                        data.children = Children::Done;
                        return true;
                    }
                }
            };
            let Ok(array) = (unsafe { holder.GetCachedChildren() }) else {
                data.children = Children::Done;
                return true;
            };
            let count = unsafe { array.Length() }
                .unwrap_or_default()
                .min(MAX_NODES as i32);
            data.children = Children::Reading {
                array,
                count,
                next: 0,
                items: vec![],
            };
        }
        let Children::Reading {
            array,
            count,
            next,
            items,
        } = &mut data.children
        else {
            return true;
        };
        // Keep partially decoded layers across requests. Never block the
        // UI on a document with a very large number of direct children.
        while *next < *count && items.len() < capacity {
            if *next % 32 == 0 && !self.active() {
                return false;
            }
            let n = *next;
            *next += 1;
            unsafe {
                let Ok(element) = array.GetElement(n) else {
                    continue;
                };
                if element.CachedIsOffscreen().is_ok_and(|off| off.as_bool()) {
                    continue;
                }
                let Ok(r) = element.CachedBoundingRectangle() else {
                    continue;
                };
                let frame = intersection((r.left, r.top, r.right, r.bottom), bounds);
                if frame.2.saturating_sub(frame.0) < 2 || frame.3.saturating_sub(frame.1) < 2 {
                    continue;
                }
                let wrapper = element.CachedControlType().is_ok_and(|kind| {
                    kind == UIA_GroupControlTypeId || kind == UIA_PaneControlTypeId
                });
                items.push(Node::new(frame, wrapper, Element::new(element)));
            }
        }
        let mut children = std::mem::take(items);
        data.children = Children::Done;
        let start = nodes.len();
        nodes.append(&mut children);
        nodes[index].children = start..nodes.len();
        true
    }
}

// A toolbar or split pane need not span 80% of the window to host
// controls. A second provider may refine it, but must never jump sideways
// to a different overlapping element or discard a useful wheel ancestor.
fn refine(
    path: &[WindowFrame],
    frames: &[WindowFrame],
    at: super::Point,
) -> Option<Vec<WindowFrame>> {
    let parent = *path.last()?;
    let leaf = *frames.last()?;
    if leaf == parent || nested(parent, leaf, at) != Some(leaf) {
        return None;
    }
    let inside = frames
        .iter()
        .copied()
        .filter(|&f| nested(parent, f, at) == Some(f));
    Some(tree::path(path[0], path.iter().copied().chain(inside), at))
}

pub(super) struct Inspector {
    trees: Vec<Tree>,
    anchors: Anchors,
    automation: Option<Automation>,
    // Drop last, after all COM objects and cached views on this thread.
    apartment: Option<Apartment>,
}

impl Inspector {
    pub fn new() -> Self {
        let apartment = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .ok()
            .map(|_| Apartment);
        let automation = apartment.as_ref().and_then(|_| Automation::new().ok());
        Self {
            trees: vec![],
            anchors: Anchors::default(),
            automation,
            apartment,
        }
    }

    fn lookup(
        &mut self,
        hit: WindowHit,
        q: Query,
        current: &dyn Fn() -> bool,
        progress: &mut impl FnMut(&[WindowFrame]),
    ) -> (Vec<WindowFrame>, bool, bool) {
        let Some(client) = self.automation.as_ref() else {
            return (vec![], false, false);
        };
        let mut last = Instant::now();
        let deadline = last + Duration::from_millis(if q.attempt == 0 { 168 } else { 1500 });
        let limit = if q.attempt == 0 { 168 } else { 500 };
        self.trees.retain(|t| t.stamp.elapsed() < CACHE_TTL);
        let index = match self.trees.iter().position(|t| t.hit == hit) {
            Some(i) => i,
            None => {
                client.arm(limit);
                // ElementFromPoint would see our overlay. The original
                // frozen HWND remains the root throughout the interaction.
                let Ok(item) = (unsafe {
                    client
                        .client
                        .ElementFromHandleBuildCache(HWND(hit.hwnd as _), &client.cache)
                }) else {
                    return (vec![], true, false);
                };
                if self.trees.len() >= 3 {
                    let i = self
                        .trees
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, t)| t.stamp)
                        .unwrap()
                        .0;
                    self.trees.swap_remove(i);
                }
                self.trees.push(Tree {
                    hit,
                    stamp: Instant::now(),
                    nodes: vec![Node::new(hit.frame, false, Element::new(item))],
                });
                self.trees.len() - 1
            }
        };
        let tree = &mut self.trees[index];
        tree.stamp = Instant::now();
        let pass = Pass {
            client,
            current,
            deadline,
            limit,
        };
        if q.hit.is_none() {
            // The desktop list's first level contains icon+caption pairs.
            if !pass.expand(&mut tree.nodes, 0) {
                return (vec![], true, false);
            }
            return (
                tree.nodes[0]
                    .children
                    .clone()
                    .filter_map(|i| nested(q.root, tree.nodes[i].frame, q.at))
                    .filter(|&r| !tree::page(r, q.root))
                    .min_by_key(|&r| tree::area(r))
                    .into_iter()
                    .collect(),
                false,
                false,
            );
        }
        let mut last_control = None;
        let (frames, pending) = tree::walk(
            &mut tree.nodes,
            q.at,
            |nodes, i| pass.expand(nodes, i),
            |trail, nodes| {
                last_control = trail.last().copied();
                // Cached walks usually finish in one pass. Avoid rebuilding
                // a full path for every individual ancestor on those walks.
                if q.attempt > 0 && last.elapsed() >= Duration::from_millis(32) {
                    last = Instant::now();
                    let frames = trail.iter().map(|&index| nodes[index].frame);
                    progress(&tree::path(q.root, frames, q.at));
                }
            },
        );
        let container = last_control.is_some_and(|index| {
            let node = &tree.nodes[index];
            node.wrapper
                || unsafe { node.data.item.CachedControlType() }.is_ok_and(|kind| {
                    kind == UIA_DocumentControlTypeId
                        || kind == UIA_ToolBarControlTypeId
                        || kind == UIA_ListControlTypeId
                        || kind == UIA_TreeControlTypeId
                })
        });
        (frames, pending, container)
    }

    pub fn inspect(
        &mut self,
        q: Query,
        current: impl Fn() -> bool,
        mut progress: impl FnMut(&[WindowFrame]),
    ) -> Response {
        let mut out = Response {
            query: q,
            path: vec![q.root],
            retry: false,
        };
        let Some(hit) = q.hit else {
            if let Some(desktop) = self.anchors.hit(None, q.at) {
                let (icons, pending, _) = self.lookup(desktop, q, &current, &mut progress);
                out.path.extend(icons);
                out.retry = pending;
            }
            return out;
        };
        if !anchors::current_top(hit) {
            return out;
        }
        let (top, pending, mut container) = self.lookup(hit, q, &current, &mut progress);
        out.path = tree::path(q.root, top, q.at);
        let mut retry = pending;
        let mut base = q.root;
        let page = tree::page(*out.path.last().unwrap(), base);
        // A real toolbar, list or pane is already a useful target while the
        // mouse moves. Only ask an additional provider about it on dwell.
        if container && !page && q.attempt == 0 {
            retry = true;
        } else if current() && (container || page) {
            let anchor = self.anchors.hit(Some(hit), q.at).unwrap_or(hit);
            if anchor.hwnd != hit.hwnd
                && current()
                && let Some(frame) = nested(q.root, anchor.frame, q.at)
            {
                let (controls, unfinished, child_container) =
                    self.lookup(anchor, q, &current, &mut |frames| {
                        if let Some(path) = refine(&out.path, frames, q.at) {
                            progress(&path);
                        }
                    });
                retry |= unfinished;
                let candidate = tree::path(q.root, std::iter::once(frame).chain(controls), q.at);
                if let Some(path) = refine(&out.path, &candidate, q.at) {
                    base = frame;
                    out.path = path;
                    container = child_container;
                }
            }
            if current()
                && self.apartment.is_some()
                && (tree::page(*out.path.last().unwrap(), base) || (container && q.attempt > 0))
            {
                progress(&out.path);
                if let Some(frame) = anchors::msaa(anchor, q.at)
                    && let Some(leaf) = nested(intersection(q.root, anchor.frame), frame, q.at)
                    && let Some(path) = refine(&out.path, &[leaf], q.at)
                {
                    out.path = path;
                }
            } else if container && q.attempt == 0 {
                retry = true;
            }
            // Chromium can expose just one huge pane until it has built
            // its accessibility tree. Refresh a coarse tree on dwell rather
            // than rebuilding it every time the pointer moves by a pixel.
            if current() && !retry && tree::page(*out.path.last().unwrap(), base) {
                if matches!(q.attempt, 1 | 3) {
                    self.trees.retain(|t| t.hit != hit && t.hit != anchor);
                }
                retry = true;
            }
        }
        if current() && !anchors::current_top(hit) {
            out.path.truncate(1);
            retry = false;
        }
        out.retry = retry;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_refinements_preserve_the_toolbar_and_require_a_real_descendant() {
        let root = (-1200, -300, -100, 800);
        let bar = (-1000, -270, -180, -220);
        let group = (-920, -269, -730, -225);
        let button = (-910, -265, -850, -230);
        let at = (-870, -240);
        let path = [root, bar];
        assert_eq!(
            refine(&path, &[root, group, button], at).unwrap(),
            [root, bar, group, button]
        );
        assert_eq!(refine(&path, &[bar], at), None);
        assert_eq!(refine(&path, &[(-880, -290, -820, -230)], at), None);
        assert_eq!(refine(&path, &[button], (-850, -240)), None);
    }
}
