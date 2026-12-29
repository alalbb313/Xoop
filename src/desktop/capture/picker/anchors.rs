//! Native HWND fallback for embedded content, old WebViews and the desktop.
use super::{Point, WindowFrame, WindowHit, contains, intersection, nested, tree::area};
use crate::platform::{class_name, window_pid};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::HWND as ComWindow,
        System::{Com::IDispatch, Variant::VARIANT},
        UI::Accessibility::{AccessibleObjectFromWindow, IAccessible},
    },
    core::Interface,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ScreenToClient,
    },
    UI::WindowsAndMessaging::*,
};

pub(super) fn monitor_at((x, y): Point) -> Option<WindowFrame> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let handle = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        if handle.is_null() || GetMonitorInfoW(handle, &mut info) == 0 {
            return None;
        }
    }
    let r = info.rcMonitor;
    Some((r.left, r.top, r.right, r.bottom))
}

fn rect(hwnd: HWND) -> Option<WindowFrame> {
    let mut r = RECT::default();
    (unsafe { GetWindowRect(hwnd, &mut r) } != 0 && r.left < r.right && r.top < r.bottom)
        .then_some((r.left, r.top, r.right, r.bottom))
}

pub(super) fn current_top(hit: WindowHit) -> bool {
    let hwnd = hit.hwnd as HWND;
    window_pid(hwnd) == hit.pid
        && super::super::frame_of(hwnd) == Some(hit.frame)
        && unsafe { IsWindowVisible(hwnd) != 0 && IsHungAppWindow(hwnd) == 0 }
}

// Pick among immediate siblings in native z-order at each level. A deeper
// descendant of a covered sibling is not visible, even if its rect is smaller.
fn child_at(parent: usize, (x, y): Point) -> Option<(WindowFrame, WindowHit)> {
    let parent = parent as HWND;
    let mut point = POINT { x, y };
    let mut client = RECT::default();
    // SAFETY: all handles are borrowed. These calls only query the window
    // manager; they never send WM_NCHITTEST to the application or the overlay.
    let child = unsafe {
        if ScreenToClient(parent, &mut point) == 0 || GetClientRect(parent, &mut client) == 0 {
            return None;
        }
        ChildWindowFromPointEx(parent, point, CWP_SKIPINVISIBLE | CWP_SKIPTRANSPARENT)
    };
    if child.is_null() || child == parent || unsafe { GetParent(child) != parent } {
        return None;
    }
    let left = x.checked_sub(point.x)?;
    let top = y.checked_sub(point.y)?;
    let clip = (
        left,
        top,
        left.checked_add(client.right)?,
        top.checked_add(client.bottom)?,
    );
    let frame = rect(child)?;
    let pid = window_pid(child);
    (pid != 0 && unsafe { IsWindowVisible(child) != 0 && IsHungAppWindow(child) == 0 }).then_some((
        clip,
        WindowHit {
            frame,
            hwnd: child as usize,
            pid,
        },
    ))
}

fn descend(
    root: WindowHit,
    point: Point,
    mut next: impl FnMut(usize, Point) -> Option<(WindowFrame, WindowHit)>,
) -> Option<WindowHit> {
    let mut parent = root;
    let mut selected = None;
    for _ in 0..64 {
        let Some((client, mut child)) = next(parent.hwnd, point) else {
            break;
        };
        // Scroll views often leave a much larger child HWND behind a small
        // viewport. Keep clipping as we descend, including its non-client rim.
        let Some(visible) = nested(intersection(parent.frame, client), child.frame, point) else {
            break;
        };
        child.frame = visible;
        selected = Some(child);
        parent = child;
    }
    selected
}

struct Scan {
    children: Vec<WindowHit>,
    start: Instant,
}

// Both enumerations are synchronous. Each callback receives only the
// stack-owned Scan supplied to that enumeration; it holds no COM objects.
unsafe extern "system" fn child(hwnd: HWND, data: LPARAM) -> i32 {
    let scan = unsafe { &mut *(data as *mut Scan) };
    if scan.children.len() >= 12000 || scan.start.elapsed() > Duration::from_millis(32) {
        return 0;
    }
    if unsafe {
        IsWindowVisible(hwnd) == 0
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0
    } || class_name(hwnd) != "SysListView32"
    {
        return 1;
    }
    if let Some(frame) = rect(hwnd) {
        let pid = window_pid(hwnd);
        if pid != 0 {
            scan.children.push(WindowHit {
                frame,
                hwnd: hwnd as usize,
                pid,
            });
        }
    }
    1
}

unsafe extern "system" fn desktop(hwnd: HWND, data: LPARAM) -> i32 {
    if unsafe { IsWindowVisible(hwnd) } != 0
        && matches!(class_name(hwnd).as_str(), "Progman" | "WorkerW")
    {
        unsafe { EnumChildWindows(hwnd, Some(child), data) };
    }
    1
}

#[derive(Default)]
pub(super) struct Anchors(Option<Scan>);

impl Anchors {
    pub fn hit(&mut self, top: Option<WindowHit>, point: Point) -> Option<WindowHit> {
        if let Some(root) = top {
            return descend(root, point, child_at);
        }
        if self
            .0
            .as_ref()
            .is_none_or(|s| s.start.elapsed() >= Duration::from_millis(400))
        {
            let mut scan = Scan {
                children: vec![],
                start: Instant::now(),
            };
            unsafe { EnumWindows(Some(desktop), (&raw mut scan) as LPARAM) };
            self.0 = Some(scan);
        }
        let &hit = self
            .0
            .as_ref()?
            .children
            .iter()
            .filter(|h| contains(h.frame, point))
            .min_by_key(|h| area(h.frame))?;
        let hwnd = hit.hwnd as HWND;
        (window_pid(hwnd) == hit.pid
            && rect(hwnd) == Some(hit.frame)
            && unsafe { IsWindowVisible(hwnd) != 0 && IsHungAppWindow(hwnd) == 0 })
        .then_some(hit)
    }
}

fn location(accessible: &IAccessible, id: &VARIANT) -> Option<WindowFrame> {
    let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
    unsafe { accessible.accLocation(&mut x, &mut y, &mut w, &mut h, id) }.ok()?;
    (w >= 5 && h >= 5).then_some((x, y, x.checked_add(w)?, y.checked_add(h)?))
}

// A client's legacy hit test can expose geometry missing from UIA. Query
// only its client area; never ask for text, invoke an action or move focus.
pub(super) fn msaa(hit: WindowHit, at: Point) -> Option<WindowFrame> {
    let target_hwnd = hit.hwnd as HWND;
    if hit.pid == std::process::id() || window_pid(target_hwnd) != hit.pid {
        return None;
    }
    // Unlike UIA, MSAA has no per-request timeout. Probe the target queue
    // first so we do not enter a synchronous legacy call on a stalled app.
    if unsafe {
        SendMessageTimeoutW(
            target_hwnd,
            WM_NULL,
            0,
            0,
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            120,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return None;
    }
    let hwnd = ComWindow(hit.hwnd as _);
    unsafe {
        let mut raw = std::ptr::null_mut();
        AccessibleObjectFromWindow(hwnd, OBJID_CLIENT as u32, &IAccessible::IID, &mut raw).ok()?;
        if raw.is_null() {
            return None;
        }
        let client = IAccessible::from_raw(raw);
        let target = client.accHitTest(at.0, at.1).ok()?;
        let own = VARIANT::from(0i32);
        let frame = if let Ok(dispatch) = IDispatch::try_from(&target) {
            location(&dispatch.cast().ok()?, &own)?
        } else {
            // Accept integer child IDs only; do not coerce other variants.
            if target.Anonymous.Anonymous.vt != windows::Win32::System::Variant::VT_I4 {
                return None;
            }
            location(&client, &target).or_else(|| {
                let child = client.get_accChild(&target).ok()?.cast().ok()?;
                location(&child, &own)
            })?
        };
        contains(frame, at).then_some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(hwnd: usize, frame: WindowFrame) -> WindowHit {
        WindowHit {
            hwnd,
            pid: 7,
            frame,
        }
    }

    #[test]
    fn child_hits_stay_in_the_visible_ancestor_viewport() {
        let root = window(1, (-1500, -100, -500, 600));
        let pane = window(2, (-1300, -50, -900, 500));
        let viewport = (-1290, -10, -910, 490);
        let document = window(3, (-1800, -800, -300, 2400));
        let button = window(4, (-1320, -20, -1190, 30));
        let picker = |hwnd, _| match hwnd {
            1 => Some((root.frame, pane)),
            2 => Some((viewport, document)),
            3 => Some((document.frame, button)),
            _ => None,
        };
        assert_eq!(
            descend(root, (-1250, 15), picker),
            Some(window(4, (-1290, -10, -1190, 30)))
        );
        assert_eq!(
            descend(root, (-1250, 160), picker),
            Some(window(3, viewport))
        );
        assert_eq!(descend(root, (-1250, -15), picker), Some(pane));
        assert_eq!(descend(root, (-900, 15), picker), None);
    }
}
