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
    index: usize,
    dpi: u32,
    large: Icon,
    small: Icon,
}

// WM_SETICON borrows both handles. Keep them on the settings window's thread,
// independent of which page CPUI renders, until both slots have been replaced.
thread_local! {
    static CURRENT: RefCell<Option<WindowIcons>> = const { RefCell::new(None) };
}

pub fn set_app_icon(window: &impl HasWindowHandle, index: usize) -> Result<()> {
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .as_raw()
    else {
        bail!("需要 Win32 窗口");
    };
    let hwnd = handle.hwnd.get() as HWND;
    apply(hwnd, index, unsafe { GetDpiForWindow(hwnd) })
}

pub(super) fn rescale(hwnd: HWND) -> Result<()> {
    let index = CURRENT.with_borrow(|current| {
        current
            .as_ref()
            .filter(|icons| icons.hwnd == hwnd)
            .map(|icons| icons.index)
    });
    if let Some(index) = index {
        apply(hwnd, index, unsafe { GetDpiForWindow(hwnd) })?;
    }
    Ok(())
}

fn app_icon(index: usize, metric: SYSTEM_METRICS_INDEX, dpi: u32) -> Result<Icon> {
    let size = unsafe { GetSystemMetricsForDpi(metric, dpi) };
    ensure!(size > 0, "无法获取窗口图标尺寸");
    // Supply native pixels for each slot so USER32 never resizes the artwork.
    let png = crate::icons::icon(index).taskbar_png(size as u32)?;
    icon(&png, size)
}

pub(super) fn apply(hwnd: HWND, index: usize, dpi: u32) -> Result<()> {
    let unchanged = CURRENT.with_borrow(|current| {
        current
            .as_ref()
            .is_some_and(|icons| icons.hwnd == hwnd && icons.dpi == dpi && icons.index == index)
    });
    if unchanged {
        return Ok(());
    }
    let next = WindowIcons {
        hwnd,
        index,
        dpi,
        large: app_icon(index, SM_CXICON, dpi)?,
        small: app_icon(index, SM_CXSMICON, dpi)?,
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
    use windows_sys::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW};

    #[test]
    fn both_window_icon_slots_match_their_dpi_metrics() {
        for dpi in [96, 120, 144, 168, 192, 240] {
            for metric in [SM_CXICON, SM_CXSMICON] {
                let expected = unsafe { GetSystemMetricsForDpi(metric, dpi) };
                let icon = app_icon(0, metric, dpi).unwrap();
                let mut info = ICONINFO::default();
                let mut bitmap = BITMAP::default();
                let len = size_of::<BITMAP>() as i32;
                let copied = unsafe {
                    assert_ne!(GetIconInfo(icon.0, &mut info), 0);
                    let copied = GetObjectW(info.hbmColor, len, (&raw mut bitmap).cast());
                    // GetIconInfo gives us independent copies of both bitmaps.
                    DeleteObject(info.hbmColor);
                    DeleteObject(info.hbmMask);
                    copied
                };
                assert_eq!(copied, len);
                assert_eq!((bitmap.bmWidth, bitmap.bmHeight), (expected, expected));
            }
        }
    }

    #[test]
    fn windows_decodes_both_tray_themes_at_multiple_dpi() {
        for dpi in [96, 144, 192, 240] {
            let light = tray_icon_for(dpi, true).unwrap();
            let dark = tray_icon_for(dpi, false).unwrap();
            assert_ne!(light.0, dark.0);
        }
    }
}
