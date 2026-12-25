//! Native HWND fallback for embedded content, old WebViews and the desktop.
use super::{Point, WindowFrame, WindowHit, contains, tree::area};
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
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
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

struct Scan {
    root: usize,
    children: Vec<(WindowHit, usize)>,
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
    } || (scan.root == 0 && class_name(hwnd) != "SysListView32")
    {
        return 1;
    }
    if let Some(frame) = rect(hwnd) {
        let mut depth = 0;
        let mut parent = unsafe { GetParent(hwnd) };
        while !parent.is_null() && parent as usize != scan.root && depth < 64 {
            depth += 1;
            parent = unsafe { GetParent(parent) };
        }
        let pid = window_pid(hwnd);
        if pid != 0 {
            scan.children.push((
                WindowHit {
                    frame,
                    hwnd: hwnd as usize,
                    pid,
                },
                depth,
            ));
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
        let root = top.map_or(0, |w| w.hwnd);
        if self
            .0
            .as_ref()
            .is_none_or(|s| s.root != root || s.start.elapsed() >= Duration::from_millis(400))
        {
            let mut scan = Scan {
                root,
                children: vec![],
                start: Instant::now(),
            };
            let data = (&raw mut scan) as LPARAM;
            unsafe {
                if root == 0 {
                    EnumWindows(Some(desktop), data);
                } else {
                    EnumChildWindows(root as HWND, Some(child), data);
                }
            }
            self.0 = Some(scan);
        }
        let &(hit, _) = self
            .0
            .as_ref()?
            .children
            .iter()
            .filter(|(h, _)| contains(h.frame, point))
            .min_by_key(|(h, d)| (std::cmp::Reverse(*d), area(h.frame)))?;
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
