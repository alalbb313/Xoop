//! Keep the GPUI settings window and its global input monitor alive in the tray.
use super::*;
use crate::i18n::tr;
use raw_window_handle::HasWindowHandle;
#[cfg(test)]
use tests::notify;
#[cfg(not(test))]
use windows_sys::Win32::UI::Shell::Shell_NotifyIconW as notify;
use windows_sys::{
    Win32::{
        Foundation::{LRESULT, WPARAM},
        UI::Shell::{
            DefSubclassProc, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NOTIFYICONDATAW, RemoveWindowSubclass, SetWindowSubclass,
        },
    },
    w,
};

const ID: u32 = 1;
const TRAY_EVENT: u32 = WM_APP + 1;
const REOPEN: u32 = WM_APP + 2;
const HIDE_MINIMIZED: u32 = WM_APP + 3;

fn localized_wide(key: &'static str) -> Vec<u16> {
    tr(key).encode_utf16().chain([0]).collect()
}

pub struct Tray {
    hwnd: HWND,
}

impl Tray {
    pub fn install(window: &gpui::Window) -> Result<Self> {
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .as_raw()
        else {
            bail!(tr("需要 Win32 窗口"));
        };
        Self::attach(handle.hwnd.get() as HWND)
    }

    fn attach(hwnd: HWND) -> Result<Self> {
        // The subclass runs on the window thread and holds only a message ID.
        // No borrow of GPUI state can survive a reentrant native callback.
        let created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        ensure!(created != 0, tr("无法注册任务栏重建通知"));
        checked(unsafe { SetWindowSubclass(hwnd, Some(subclass), ID as usize, created as usize) })
            .context("SetWindowSubclass")?;
        // If Explorer is still starting, retry on TaskbarCreated or before hiding.
        ensure_icon(hwnd);
        Ok(Self { hwnd })
    }

    pub fn show(&self) -> Result<()> {
        // Activation can call back into GPUI. Defer it until IPC dispatch ends.
        checked(unsafe { PostMessageW(self.hwnd, REOPEN, 0, 0) })
    }

    pub fn is_available(&self) -> bool {
        ensure_icon(self.hwnd)
    }

    pub fn report_reopen_failure() {
        unsafe {
            MessageBoxW(
                null_mut(),
                localized_wide("暂时无法打开已有的 Xoop 窗口。请从系统托盘打开设置，或稍后重试。")
                    .as_ptr(),
                w!("Xoop"),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        remove(self.hwnd);
    }
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ID,
        ..Default::default()
    }
}

fn remove(hwnd: HWND) {
    unsafe {
        if RemoveWindowSubclass(hwnd, Some(subclass), ID as usize) != 0 {
            notify(NIM_DELETE, &data(hwnd));
        }
    }
}

fn ensure_icon(hwnd: HWND) -> bool {
    let icon = match icon::tray_icon(hwnd) {
        Ok(icon) => icon,
        Err(e) => {
            eprintln!("无法设置托盘图标 • {e:#}");
            return false;
        }
    };
    unsafe {
        let mut item = data(hwnd);
        item.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        item.uCallbackMessage = TRAY_EVENT;
        // Shell_NotifyIconW copies the icon synchronously.
        item.hIcon = icon.0;
        for (dst, src) in item.szTip.iter_mut().zip("Xoop".encode_utf16()) {
            *dst = src;
        }
        notify(NIM_MODIFY, &item) != 0 || notify(NIM_ADD, &item) != 0
    }
}

fn restore(hwnd: HWND) {
    unsafe {
        // SW_RESTORE on a maximized (but hidden) window would unmaximize it.
        ShowWindow(
            hwnd,
            if IsIconic(hwnd) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        SetForegroundWindow(hwnd);
    }
}

fn menu(hwnd: HWND) {
    let Ok(point) = cursor() else { return };
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            restore(hwnd);
            return;
        }
        AppendMenuW(menu, MF_STRING, 1, localized_wide("打开设置").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, 2, localized_wide("退出 Xoop").as_ptr());
        SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        menu_command(hwnd, command);
    }
}

fn menu_command(hwnd: HWND, command: i32) {
    match command {
        1 => restore(hwnd),
        // Same main-loop exit path as GPUI's Quit action. Its quit
        // observers restore managed windows and uninstall the monitor.
        2 => unsafe { PostQuitMessage(0) },
        _ => {}
    }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    taskbar_created: usize,
) -> LRESULT {
    // SAFETY: this is a live settings HWND on its owner thread. Always leave
    // normal size, activation, destruction and icon ownership to GPUI.
    unsafe {
        match msg {
            WM_CLOSE | WM_SYSCOMMAND if msg == WM_CLOSE || w as u32 & 0xfff0 == SC_MINIMIZE => {
                // Never hide the only way back into Xoop if Explorer is absent.
                if ensure_icon(hwnd) {
                    ShowWindow(hwnd, SW_HIDE);
                    return 0;
                }
            }
            WM_SIZE if w == SIZE_MINIMIZED as usize => {
                // ShowWindowAsync(SW_MINIMIZE), e.g. Ctrl+M, bypasses SC_MINIMIZE.
                // Let GPUI suspend its renderer before hiding the minimized HWND.
                PostMessageW(hwnd, HIDE_MINIMIZED, 0, 0);
            }
            HIDE_MINIMIZED => {
                if IsIconic(hwnd) != 0 && ensure_icon(hwnd) {
                    ShowWindow(hwnd, SW_HIDE);
                }
                return 0;
            }
            REOPEN => {
                restore(hwnd);
                return 0;
            }
            TRAY_EVENT if w == ID as usize => {
                match l as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => restore(hwnd),
                    WM_RBUTTONUP => menu(hwnd),
                    _ => {}
                }
                return 0;
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE | WM_THEMECHANGED | WM_SETTINGCHANGE => {
                // Let GPUI handle the suggested window bounds before reading its DPI.
                let result = DefSubclassProc(hwnd, msg, w, l);
                if msg == WM_DPICHANGED
                    && let Err(e) = icon::rescale(hwnd)
                {
                    eprintln!("无法更新窗口图标尺寸 • {e:#}");
                }
                ensure_icon(hwnd);
                return result;
            }
            _ if msg as usize == taskbar_created => {
                if !ensure_icon(hwnd) && IsWindowVisible(hwnd) == 0 {
                    restore(hwnd);
                }
                return 0;
            }
            WM_NCDESTROY => remove(hwnd),
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // The Windows CI account may have no interactive Explorer session. Stub
    // only the shell IPC. Exercise a real HWND, subclass and message queue.
    thread_local! {
        static EXPLORER: Cell<Option<bool>> = const { Cell::new(Some(false)) };
        static UPDATES: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) unsafe fn notify(action: u32, data: &NOTIFYICONDATAW) -> i32 {
        match (action, EXPLORER.get()) {
            (NIM_DELETE, Some(_)) => EXPLORER.set(Some(false)),
            (NIM_MODIFY, Some(true)) | (NIM_ADD, Some(false))
                if data.uCallbackMessage == TRAY_EVENT
                    && data.uID == ID
                    && !data.hIcon.is_null()
                    && [ICON_BIG, ICON_SMALL].iter().all(|slot| {
                        let window_icon =
                            unsafe { SendMessageW(data.hWnd, WM_GETICON, *slot as usize, 0) };
                        data.hIcon != window_icon as HICON
                    }) =>
            {
                EXPLORER.set(Some(true));
                UPDATES.set(UPDATES.get() + 1);
            }
            _ => return 0,
        }
        1
    }

    #[test]
    fn hide_reopen_and_recover_after_explorer_restarts() {
        unsafe {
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
            let current_icons = || {
                let large = SendMessageW(hwnd, WM_GETICON, ICON_BIG as usize, 0) as HICON;
                let small = SendMessageW(hwnd, WM_GETICON, ICON_SMALL as usize, 0) as HICON;
                assert!(!large.is_null() && !small.is_null());
                (large, small)
            };
            let white = 5;
            let classic = 0;
            let dpi = GetDpiForWindow(hwnd);
            icon::apply(hwnd, white, dpi).unwrap();
            let tray = Tray::attach(hwnd).unwrap();
            assert_eq!(EXPLORER.get(), Some(true));
            let updates = UPDATES.get();
            let initial = current_icons();
            icon::apply(hwnd, white, dpi).unwrap();
            assert_eq!(current_icons(), initial);
            icon::apply(hwnd, classic, dpi).unwrap();
            let selected = current_icons();
            assert_ne!(selected.0, initial.0);
            assert_ne!(selected.1, initial.1);
            icon::apply(hwnd, classic, dpi + 48).unwrap();
            let scaled = current_icons();
            assert_ne!(scaled.0, selected.0);
            assert_ne!(scaled.1, selected.1);
            icon::rescale(hwnd).unwrap();
            assert_eq!(UPDATES.get(), updates);
            let original = current_icons();
            for message in [WM_THEMECHANGED, WM_SETTINGCHANGE, WM_DISPLAYCHANGE] {
                let before = UPDATES.get();
                SendMessageW(hwnd, message, 0, 0);
                assert!(UPDATES.get() > before);
                assert_eq!(current_icons(), original);
            }
            // WM_QUIT may be synthesized only after previously posted messages
            // have drained. Dispatch them as the application's event loop does.
            let dispatch = |id| {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                loop {
                    assert!(std::time::Instant::now() < deadline, "Missing message {id}");
                    let mut msg = MSG::default();
                    if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        continue;
                    }
                    if msg.message == WM_QUIT {
                        assert_eq!(id, WM_QUIT);
                        break;
                    }
                    DispatchMessageW(&msg);
                    if msg.message == id && msg.hwnd == hwnd {
                        break;
                    }
                }
            };
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            for (msg, w) in [(WM_CLOSE, 0), (WM_SYSCOMMAND, SC_MINIMIZE)] {
                SendMessageW(hwnd, msg, w as usize, 0);
                assert_ne!(IsWindow(hwnd), 0);
                assert_eq!(IsWindowVisible(hwnd), 0);
                SendMessageW(hwnd, TRAY_EVENT, ID as usize, WM_LBUTTONUP as LPARAM);
                assert_ne!(IsWindowVisible(hwnd), 0);
                assert_eq!(current_icons(), original);
            }
            ShowWindow(hwnd, SW_MINIMIZE);
            dispatch(HIDE_MINIMIZED);
            assert_eq!(IsWindowVisible(hwnd), 0);
            tray.show().unwrap();
            dispatch(REOPEN);
            assert_ne!(IsWindowVisible(hwnd), 0);
            assert_eq!(IsIconic(hwnd), 0);
            assert_eq!(current_icons(), original);

            SendMessageW(hwnd, WM_CLOSE, 0, 0);
            let created = RegisterWindowMessageW(w!("TaskbarCreated"));
            EXPLORER.set(Some(false));
            SendMessageW(hwnd, created, 0, 0);
            assert_eq!(EXPLORER.get(), Some(true));
            assert_eq!(current_icons(), original);
            assert_eq!(IsWindowVisible(hwnd), 0);
            EXPLORER.set(None);
            SendMessageW(hwnd, created, 0, 0);
            assert_ne!(IsWindowVisible(hwnd), 0);
            EXPLORER.set(Some(true));
            menu_command(hwnd, 2);
            dispatch(WM_QUIT);
            drop(tray);
            assert_eq!(EXPLORER.get(), Some(false));
            DestroyWindow(hwnd);
        }
    }
}
