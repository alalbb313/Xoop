use super::*;
use raw_window_handle::HasWindowHandle;
use std::cell::Cell;

struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}

fn icons(png: &[u8], dpi: u32) -> Result<(Icon, Icon)> {
    // An RT_ICON can be a PNG, but Windows requires DWORD-aligned resource data.
    let mut resource = vec![0u32; png.len().div_ceil(4)];
    unsafe {
        std::ptr::copy_nonoverlapping(png.as_ptr(), resource.as_mut_ptr().cast(), png.len());
    }
    let create = |width, height| {
        let handle = unsafe {
            CreateIconFromResourceEx(
                resource.as_ptr().cast(),
                png.len() as u32,
                1,
                0x0003_0000,
                GetSystemMetricsForDpi(width, dpi),
                GetSystemMetricsForDpi(height, dpi),
                LR_DEFAULTCOLOR,
            )
        };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error()).context("CreateIconFromResourceEx");
        }
        Ok(Icon(handle))
    };
    Ok((
        create(SM_CXICON, SM_CYICON)?,
        create(SM_CXSMICON, SM_CYSMICON)?,
    ))
}

pub fn set_app_icon(window: &gpui::Window, png: &[u8]) -> Result<()> {
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .as_raw()
    else {
        bail!("需要 Win32 窗口");
    };
    let hwnd = handle.hwnd.get() as HWND;
    let (large, small) = icons(png, unsafe { GetDpiForWindow(hwnd) })?;
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, large.0 as LPARAM);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small.0 as LPARAM);
    }
    // WM_SETICON borrows the handles. Keep both alive for the settings window,
    // replacing our own pair only after both messages have been processed.
    // The initial class icon belongs to GPUI and is never destroyed here.
    thread_local! {
        static CURRENT: Cell<Option<(Icon, Icon)>> = const { Cell::new(None) };
    }
    CURRENT.set(Some((large, small)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_decodes_default_and_selected_icons_at_multiple_dpi() {
        for png in [
            &include_bytes!("../../../assets/icons/Classic.png")[..],
            &include_bytes!("../../../assets/icons/White.png")[..],
        ] {
            for dpi in [96, 144, 192] {
                let (large, small) = icons(png, dpi).unwrap();
                assert_ne!(large.0, small.0);
            }
        }
    }
}
