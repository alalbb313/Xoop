use super::*;
use std::cell::RefCell;
use std::collections::HashMap;
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};

// Win32 has no cross-application command for the application's own fullscreen
// mode. Keep a reversible borderless placement for the resident Xoop session.
thread_local! {
    static SAVED: RefCell<HashMap<u64, Saved>> = RefCell::default();
}

struct Saved {
    hwnd: HWND,
    pid: u32,
    style: u32,
    placement: WINDOWPLACEMENT,
}

fn monitor(hwnd: HWND) -> Result<Rect> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    checked(unsafe {
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info)
    })?;
    Ok(rect(info.rcMonitor))
}

pub fn is_fullscreen(t: &Target) -> bool {
    window_is_fullscreen(t.hwnd) && validate(t).is_ok()
}

pub(super) fn window_is_fullscreen(hwnd: HWND) -> bool {
    (unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION == 0 })
        && monitor(hwnd).is_ok_and(|bounds| frames(hwnd).is_ok_and(|(_, frame)| frame.near(bounds)))
}

fn write_style(hwnd: HWND, style: u32) -> Result<()> {
    unsafe {
        SetLastError(0);
        if SetWindowLongW(hwnd, GWL_STYLE, style as i32) == 0 && GetLastError() != 0 {
            return Err(std::io::Error::last_os_error()).context("设置窗口样式失败");
        }
    }
    Ok(())
}

impl Saved {
    fn restore(&self) -> Result<()> {
        ensure!(owner(self.hwnd)? == self.pid, "原窗口已关闭");
        let dynamic = WS_VISIBLE | WS_MAXIMIZE | WS_MINIMIZE;
        let now = unsafe { GetWindowLongW(self.hwnd, GWL_STYLE) } as u32;
        write_style(self.hwnd, (self.style & !dynamic) | (now & dynamic))?;
        let mut placement = self.placement;
        if unsafe { IsIconic(self.hwnd) } != 0 {
            placement.showCmd = SW_SHOWMINNOACTIVE as u32;
        }
        checked(unsafe { SetWindowPlacement(self.hwnd, &placement) })?;
        position(
            self.hwnd,
            null_mut(),
            Rect::default(),
            SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED | SWP_NOZORDER,
        )
    }
}

pub(super) fn leave(t: &Target) -> Result<bool> {
    SAVED.with_borrow_mut(|map| {
        if let Some(saved) = map.get(&t.id) {
            saved.restore()?;
            map.remove(&t.id);
            return Ok(true);
        }
        Ok(false)
    })
}

pub fn restore_fullscreen() {
    let saved = SAVED.take();
    for state in saved.into_values() {
        let _ = state.restore();
    }
}

pub fn fullscreen(t: &Target) -> Result<()> {
    let hwnd = validate(t)?;
    if leave(t)? {
        return Ok(());
    }
    ensure!(!is_fullscreen(t), "请通过应用退出原生全屏");
    let bounds = monitor(hwnd)?;
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    checked(unsafe { GetWindowPlacement(hwnd, &mut placement) })?;
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    let saved = Saved {
        hwnd,
        pid: t.pid,
        style,
        placement,
    };
    if style & WS_MAXIMIZE != 0 {
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
    let stripped = style & !(WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZE);
    let result = write_style(hwnd, stripped)
        .and_then(|_| position(hwnd, null_mut(), bounds, SWP_FRAMECHANGED | SWP_NOZORDER));
    if let Err(e) = result {
        saved.restore()?;
        return Err(e);
    }
    SAVED.with_borrow_mut(|map| map.insert(t.id, saved));
    Ok(())
}
