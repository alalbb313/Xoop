//! WinCap can span displays with different DPI settings. The compare popup
//! belongs to the selected display and must leave keyboard focus on WinCap.
use super::{Rect, Ui, compare_frame};
use crate::desktop::window_hwnd;
use windows_sys::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    },
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::*,
    },
};

pub(super) fn screen(ui: &Ui<'_>, area: Rect) -> Option<(Rect, Rect, f32)> {
    let owner = window_hwnd(ui)?;
    let scale = ui.scale_factor();
    let mut origin = POINT::default();
    if unsafe { ClientToScreen(owner, &mut origin) } == 0 {
        return None;
    }
    let rect = RECT {
        left: origin.x + (area.x * scale).round() as i32,
        top: origin.y + (area.y * scale).round() as i32,
        right: origin.x + (area.right() * scale).round() as i32,
        bottom: origin.y + (area.bottom() * scale).round() as i32,
    };
    let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return None;
    }
    let (mut dx, mut dy) = (0, 0);
    let dpi = if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) } >= 0
        && dx > 0
    {
        dx as f32 / 96.
    } else {
        scale
    };
    let bounds = |r: RECT| {
        Rect::new(
            r.left as f32,
            r.top as f32,
            (r.right - r.left) as f32,
            (r.bottom - r.top) as f32,
        )
    };
    Some((bounds(rect), bounds(info.rcWork), dpi))
}

pub(super) fn placement(ui: &Ui<'_>, area: Rect, (w, h): (u32, u32)) -> Option<(Rect, f32)> {
    let (screen, work, dpi) = screen(ui, area)?;
    let frame = compare_frame(screen, work, (w as f32, h as f32), (8. * dpi).round());
    Some((frame, dpi))
}

pub(super) fn mount(ui: &mut Ui<'_>, initial: Option<Rect>) {
    let Some(hwnd) = window_hwnd(ui) else {
        return;
    };
    // Set just the tool-window flags, retaining CPUI's layered backing
    // surface. A move after this first placement belongs to the user.
    unsafe {
        let old = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let new = (old | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) & !WS_EX_APPWINDOW;
        if old != new {
            SetWindowLongW(hwnd, GWL_EXSTYLE, new as _);
        }
        if let Some(r) = initial {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                r.x.round() as i32,
                r.y.round() as i32,
                r.w.round() as i32,
                r.h.round() as i32,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
            ui.request_repaint();
        }
    }
}
