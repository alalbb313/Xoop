use super::*;
use raw_window_handle::HasWindowHandle;
use std::cell::RefCell;
use windows_sys::{Win32::UI::Shell::SHRegGetBoolUSValueW, w};

use crate::platform::status;

pub(super) struct Icon(pub(super) HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}

fn icon(png: &[u8], size: i32) -> Result<Icon> {
    // An RT_ICON can be a PNG, but Windows requires DWORD-aligned resource data.
    let mut resource = vec![0u32; png.len().div_ceil(4)];
    let handle = unsafe {
        std::ptr::copy_nonoverlapping(png.as_ptr(), resource.as_mut_ptr().cast(), png.len());
        CreateIconFromResourceEx(
            resource.as_ptr().cast(),
            png.len() as u32,
            1,
            0x0003_0000,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error()).context("CreateIconFromResourceEx");
    }
    Ok(Icon(handle))
}

// Explorer's tray can be on a different display, with a different theme from
// the application. Always tint the menu bar template, never the Dock artwork.
pub(super) fn tray_icon(hwnd: HWND) -> Result<Icon> {
    let light = unsafe {
        SHRegGetBoolUSValueW(
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            0,
            0,
        ) != 0
    };
    let taskbar = unsafe { FindWindowW(w!("Shell_TrayWnd"), null()) };
    let dpi = unsafe { GetDpiForWindow(taskbar) };
    let dpi = if dpi == 0 {
        unsafe { GetDpiForWindow(hwnd) }
    } else {
        dpi
    };
    tray_icon_for(dpi, light)
}

fn tray_icon_for(dpi: u32, light: bool) -> Result<Icon> {
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) };
    ensure!(size > 0, "无法获取托盘图标尺寸");
    let png = status::status_png(size as u32, if light { 0 } else { 255 })?;
    icon(&png, size)
}

struct WindowIcons {
    hwnd: HWND,
    png: &'static [u8],
    dpi: u32,
    large: Icon,
    small: Icon,
}

// WM_SETICON borrows both handles. Keep them on the settings window's thread,
// independent of which page GPUI renders, until both slots have been replaced.
thread_local! {
    static CURRENT: RefCell<Option<WindowIcons>> = const { RefCell::new(None) };
}

pub fn set_app_icon(window: &gpui::Window, png: &'static [u8]) -> Result<()> {
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .as_raw()
    else {
        bail!("需要 Win32 窗口");
    };
    let hwnd = handle.hwnd.get() as HWND;
    apply(hwnd, png, unsafe { GetDpiForWindow(hwnd) })
}

pub(super) fn rescale(hwnd: HWND) -> Result<()> {
    let png = CURRENT.with_borrow(|current| {
        current
            .as_ref()
            .filter(|icons| icons.hwnd == hwnd)
            .map(|icons| icons.png)
    });
    if let Some(png) = png {
        apply(hwnd, png, unsafe { GetDpiForWindow(hwnd) })?;
    }
    Ok(())
}

pub(super) fn apply(hwnd: HWND, png: &'static [u8], dpi: u32) -> Result<()> {
    let unchanged = CURRENT.with_borrow(|current| {
        current.as_ref().is_some_and(|icons| {
            icons.hwnd == hwnd && icons.dpi == dpi && std::ptr::eq(icons.png, png)
        })
    });
    if unchanged {
        return Ok(());
    }
    let next = WindowIcons {
        hwnd,
        png,
        dpi,
        large: icon(png, unsafe { GetSystemMetricsForDpi(SM_CXICON, dpi) })?,
        small: icon(png, unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) })?,
    };
    // Do not hold a borrow across calls that can re-enter a native subclass.
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, next.large.0 as LPARAM);
        SendMessageW(
            hwnd,
            WM_SETICON,
            ICON_SMALL as usize,
            next.small.0 as LPARAM,
        );
    }
    CURRENT.replace(Some(next));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_decodes_both_tray_themes_at_multiple_dpi() {
        for dpi in [96, 144, 192, 240] {
            let light = tray_icon_for(dpi, true).unwrap();
            let dark = tray_icon_for(dpi, false).unwrap();
            assert_ne!(light.0, dark.0);
        }
    }
}
