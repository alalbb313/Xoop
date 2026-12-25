use super::*;
use raw_window_handle::HasWindowHandle;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use windows_sys::Win32::{
    Foundation::{LRESULT, WPARAM},
    UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
};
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
    index: usize,
    dpi: u32,
    large: Icon,
    small: Icon,
}

// WM_SETICON borrows both handles. Popup windows outlive one another and
// may have different DPIs. Share artwork only while a live HWND needs it.
thread_local! {
    static WINDOWS: RefCell<HashMap<usize, Rc<WindowIcons>>> = RefCell::default();
}

// Custom captions use the exact icon selection already applied to this HWND.
// CPUI retires the bitmap when the window closes, its DPI changes or the
// user selects another icon. Offscreen renderers use the default artwork.
pub(crate) fn title_icon(ui: &mut cpui::Ui<'_>) -> Option<cpui::Bitmap> {
    let index = match ui.window_handle().ok().map(|handle| handle.as_raw()) {
        Some(RawWindowHandle::Win32(handle)) => WINDOWS.with_borrow(|icons| {
            icons
                .get(&(handle.hwnd.get() as usize))
                .map_or(0, |item| item.index)
        }),
        _ => 0,
    };
    let side = (16. * ui.scale_factor()).round().clamp(1., 256.) as u32;
    ui.local(("xoop-title-icon", index, side), || {
        let rgba = crate::icons::icon(index).taskbar_rgba(side).ok()?;
        cpui::Bitmap::from_rgba(side, side, rgba.into_raw())
    })
}

pub fn set_app_icon(window: &impl HasWindowHandle, index: usize) -> Result<()> {
    let RawWindowHandle::Win32(handle) = window.window_handle()?.as_raw() else {
        bail!("需要 Win32 窗口");
    };
    let hwnd = handle.hwnd.get() as HWND;
    apply(hwnd, index, unsafe { GetDpiForWindow(hwnd) })?;
    // Even an idle popup must follow the selected Xoop icon immediately.
    let rest = WINDOWS.with_borrow(|all| {
        all.iter()
            .filter_map(|(&key, icons)| (icons.index != index).then_some(key))
            .collect::<Vec<_>>()
    });
    for key in rest {
        if WINDOWS.with_borrow(|all| all.contains_key(&key)) {
            let other = key as HWND;
            apply(other, index, unsafe { GetDpiForWindow(other) })?;
        }
    }
    Ok(())
}

pub(super) fn rescale(hwnd: HWND) -> Result<()> {
    let index = WINDOWS.with_borrow(|all| all.get(&(hwnd as usize)).map(|icons| icons.index));
    if let Some(index) = index {
        apply(hwnd, index, unsafe { GetDpiForWindow(hwnd) })?;
    }
    Ok(())
}

// The callback is installed on the CPUI owner thread. Keep the final handles
// alive through default destruction and remove the entry before HWND reuse.
unsafe extern "system" fn icon_window(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(icon_window), id);
            let _keep_alive = WINDOWS.try_with(|all| all.borrow_mut().remove(&(hwnd as usize)));
            return DefSubclassProc(hwnd, msg, w, l);
        }
        let result = DefSubclassProc(hwnd, msg, w, l);
        if msg == WM_DPICHANGED
            && let Err(e) = rescale(hwnd)
        {
            eprintln!("无法更新窗口图标尺寸 • {e:#}");
        }
        result
    }
}

fn app_icon(index: usize, metric: SYSTEM_METRICS_INDEX, dpi: u32) -> Result<Icon> {
    let size = unsafe { GetSystemMetricsForDpi(metric, dpi) };
    ensure!(size > 0, "无法获取窗口图标尺寸");
    // Supply native pixels for each slot so USER32 never resizes the artwork.
    let png = crate::icons::icon(index).taskbar_png(size as u32)?;
    icon(&png, size)
}

pub(super) fn apply(hwnd: HWND, index: usize, dpi: u32) -> Result<()> {
    let key = hwnd as usize;
    let (previous, shared) = WINDOWS.with_borrow(|all| {
        let shared = all
            .values()
            .find(|icons| icons.dpi == dpi && icons.index == index)
            .cloned();
        (all.get(&key).cloned(), shared)
    });
    if previous
        .as_ref()
        .is_some_and(|icons| icons.dpi == dpi && icons.index == index)
    {
        return Ok(());
    }
    let next = match shared {
        Some(shared) => shared,
        None => Rc::new(WindowIcons {
            index,
            dpi,
            large: app_icon(index, SM_CXICON, dpi)?,
            small: app_icon(index, SM_CXSMICON, dpi)?,
        }),
    };
    if previous.is_none() {
        checked(unsafe { SetWindowSubclass(hwnd, Some(icon_window), 1, 0) })
            .context("SetWindowSubclass (icon)")?;
    }
    WINDOWS.with_borrow_mut(|all| all.insert(key, next.clone()));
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
    drop(previous);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW};

    #[test]
    fn clipboard_caption_renders_the_app_artwork_at_the_window_dpi() {
        #[derive(Default)]
        struct Caption(Option<cpui::Bitmap>);
        impl cpui::App for Caption {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                self.0 = title_icon(ui);
            }
        }
        for (scale, side) in [(1., 16), (1.25, 20), (1.5, 24), (2., 32)] {
            let mut app = Caption::default();
            let mut ctx = cpui::Context::new(cpui::Theme::dark());
            let mut out = cpui::Offscreen::new(360., 40., scale).unwrap();
            ctx.frame(&mut out, &mut app);
            let image = app.0.as_ref().unwrap();
            assert_eq!(image.size(), (side, side));
            let expected = crate::icons::icon(0).taskbar_rgba(side).unwrap();
            assert_eq!(image.rgba(), expected.as_raw().as_slice());
        }
    }

    #[test]
    fn capture_popup_and_settings_hold_icons_until_their_own_destruction() {
        unsafe {
            let window = || {
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    null(),
                    WS_POPUP,
                    -30000,
                    -30000,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                );
                assert!(!hwnd.is_null());
                hwnd
            };
            let icons = |hwnd| {
                [ICON_BIG, ICON_SMALL].map(|slot| {
                    let handle = SendMessageW(hwnd, WM_GETICON, slot as usize, 0) as HICON;
                    let mut info = ICONINFO::default();
                    assert_ne!(GetIconInfo(handle, &mut info), 0);
                    DeleteObject(info.hbmColor);
                    DeleteObject(info.hbmMask);
                    handle
                })
            };
            let settings = window();
            let popup = window();
            let dpi = GetDpiForWindow(settings);
            apply(settings, 0, dpi).unwrap();
            apply(popup, 0, dpi).unwrap();
            let original = icons(settings);
            assert_eq!(icons(popup), original);
            apply(settings, 5, dpi).unwrap();
            assert_ne!(icons(settings), original);
            assert_eq!(icons(popup), original);
            apply(popup, 5, dpi).unwrap();
            assert_eq!(icons(popup), icons(settings));
            let selected = icons(settings);
            assert_ne!(DestroyWindow(popup), 0);
            assert!(!WINDOWS.with_borrow(|all| all.contains_key(&(popup as usize))));
            assert_eq!(icons(settings), selected);
            assert_ne!(DestroyWindow(settings), 0);
            assert!(!WINDOWS.with_borrow(|all| all.contains_key(&(settings as usize))));
        }
    }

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
