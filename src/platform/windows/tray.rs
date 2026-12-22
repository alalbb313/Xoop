//! Keep the CPUI settings window and its global input monitor alive in the tray.
use super::*;
use crate::i18n::tr;
use raw_window_handle::HasWindowHandle;
use std::cell::{Cell, RefCell};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Show,
    Hide,
    Quit,
}

// The settings HWND and CPUI's update run on the same thread. Keep only the
// final visibility transition and never let a later message overwrite Quit.
thread_local! {
    static PENDING: Cell<Option<TrayEvent>> = const { Cell::new(None) };
    static WAKE: RefCell<Option<cpui::Waker>> = const { RefCell::new(None) };
    static LOGIN_OWNER: Cell<HWND> = const { Cell::new(null_mut()) };
}

fn emit(event: TrayEvent) {
    if PENDING.get() == Some(TrayEvent::Quit) || PENDING.get() == Some(event) {
        return;
    }
    PENDING.set(Some(event));
    if let Some(waker) = WAKE.with_borrow(Clone::clone) {
        waker.wake();
    }
}

impl Tray {
    /// CPUI does not run the first UI frame of an initially hidden window.
    /// Own the tray from an invisible top-level window until settings opens.
    /// A message-only HWND would miss Explorer's TaskbarCreated broadcast.
    pub fn login(wake: cpui::Waker) -> Result<Self> {
        // SAFETY: STATIC is a predefined class. No pointer is retained by it.
        // The helper has no WS_VISIBLE and is destroyed on this same thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error()).context("CreateWindowExW");
        }
        LOGIN_OWNER.set(hwnd);
        match Self::attach(hwnd, wake) {
            Ok(tray) => Ok(tray),
            Err(error) => {
                LOGIN_OWNER.set(null_mut());
                unsafe { DestroyWindow(hwnd) };
                Err(error)
            }
        }
    }

    pub fn install(ui: &cpui::Ui<'_>) -> Result<Self> {
        let RawWindowHandle::Win32(handle) = ui
            .window_handle()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .as_raw()
        else {
            bail!(tr("需要 Win32 窗口"));
        };
        Self::attach(handle.hwnd.get() as HWND, ui.waker())
    }

    pub fn take_event() -> Option<TrayEvent> {
        PENDING.take()
    }

    fn attach(hwnd: HWND, wake: cpui::Waker) -> Result<Self> {
        // The subclass runs on the window thread and holds only a message ID.
        // No borrow of CPUI state can survive a reentrant native callback.
        let created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        ensure!(created != 0, tr("无法注册任务栏重建通知"));
        checked(unsafe { SetWindowSubclass(hwnd, Some(subclass), ID as usize, created as usize) })
            .context("SetWindowSubclass")?;
        WAKE.set(Some(wake));
        // A visible settings window can retry on TaskbarCreated. At login
        // there must already be a way back in, or CPUI must show settings.
        if !ensure_icon(hwnd) && LOGIN_OWNER.get() == hwnd {
            remove(hwnd);
            bail!("Shell_NotifyIconW");
        }
        Ok(Self { hwnd })
    }

    pub fn show(&self) -> Result<()> {
        // Activation can call back into CPUI. Defer it until IPC dispatch ends.
        checked(unsafe { PostMessageW(self.hwnd, REOPEN, 0, 0) })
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
        if LOGIN_OWNER.get() == self.hwnd {
            LOGIN_OWNER.set(null_mut());
            // SAFETY: only the temporary window belongs to Tray.
            unsafe { DestroyWindow(self.hwnd) };
        }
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
            WAKE.set(None);
            // Opening settings replaces the login owner. A Quit received
            // between the show request and that first frame still applies.
            if LOGIN_OWNER.get() != hwnd || PENDING.get() != Some(TrayEvent::Quit) {
                PENDING.set(None);
            }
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

fn hide(hwnd: HWND) {
    if unsafe { IsWindowVisible(hwnd) } != 0 {
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        emit(TrayEvent::Hide);
    }
}

fn restore(hwnd: HWND) {
    if LOGIN_OWNER.get() == hwnd {
        emit(TrayEvent::Show);
        return;
    }
    unsafe {
        // SW_RESTORE on a maximized (but hidden) window would unmaximize it.
        let minimized = IsIconic(hwnd) != 0;
        if minimized || IsWindowVisible(hwnd) == 0 {
            ShowWindow(hwnd, if minimized { SW_RESTORE } else { SW_SHOW });
            emit(TrayEvent::Show);
        }
        SetForegroundWindow(hwnd);
    }
}

fn tray_menu() -> HMENU {
    // SAFETY: Win32 copies the style and strings. The caller owns the popup.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return menu;
        }
        // No command has an icon or checkmark. Drop that empty column and
        // let Windows measure the localized labels at the current menu DPI.
        SetMenuInfo(
            menu,
            &MENUINFO {
                cbSize: size_of::<MENUINFO>() as u32,
                fMask: MIM_STYLE,
                dwStyle: MNS_NOCHECK,
                ..Default::default()
            },
        );
        AppendMenuW(menu, MF_STRING, 1, localized_wide("打开设置").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, 2, localized_wide("退出 Xoop").as_ptr());
        menu
    }
}

fn menu(hwnd: HWND) {
    let Ok(point) = cursor() else { return };
    let menu = tray_menu();
    if menu.is_null() {
        restore(hwnd);
        return;
    }
    unsafe {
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
        // winit owns the message loop. Ask CPUI to quit from its next update.
        2 => emit(TrayEvent::Quit),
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
    // normal size, activation, destruction and icon ownership to CPUI.
    unsafe {
        match msg {
            WM_CLOSE | WM_SYSCOMMAND if msg == WM_CLOSE || w as u32 & 0xfff0 == SC_MINIMIZE => {
                // Never hide the only way back into Xoop if Explorer is absent.
                if ensure_icon(hwnd) {
                    hide(hwnd);
                    return 0;
                }
            }
            WM_SIZE if w == SIZE_MINIMIZED as usize => {
                // ShowWindowAsync(SW_MINIMIZE), e.g. Ctrl+M, bypasses SC_MINIMIZE.
                // Let CPUI suspend its renderer before hiding the minimized HWND.
                PostMessageW(hwnd, HIDE_MINIMIZED, 0, 0);
            }
            HIDE_MINIMIZED => {
                if IsIconic(hwnd) != 0 && ensure_icon(hwnd) {
                    hide(hwnd);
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
                // Let CPUI handle the suggested window bounds before reading its DPI.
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
            WM_NCDESTROY => {
                if LOGIN_OWNER.get() == hwnd {
                    LOGIN_OWNER.set(null_mut());
                }
                remove(hwnd);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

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
    fn tray_popup_has_no_check_column_and_keeps_native_commands() {
        let menu = tray_menu();
        assert!(!menu.is_null());
        let mut info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_STYLE,
            ..Default::default()
        };
        // SAFETY: the popup is owned by this thread and never displayed.
        unsafe {
            assert_ne!(GetMenuInfo(menu, &mut info), 0);
            assert_ne!(info.dwStyle & MNS_NOCHECK, 0);
            assert_eq!(GetMenuItemCount(menu), 3);
            assert_eq!(GetMenuItemID(menu, 0), 1);
            assert_eq!(GetMenuItemID(menu, 2), 2);
            DestroyMenu(menu);
        }
    }

    #[test]
    fn login_owner_never_shows_and_falls_back_when_explorer_is_missing() {
        let waker = cpui::Waker::new(|| {});
        EXPLORER.set(None);
        assert!(Tray::login(waker.clone()).is_err());
        assert!(LOGIN_OWNER.get().is_null());
        assert!(WAKE.with_borrow(Option::is_none));
        EXPLORER.set(Some(false));
        let tray = Tray::login(waker).unwrap();
        let hwnd = tray.hwnd;
        // SAFETY: this test owns a real helper HWND on the current thread.
        unsafe {
            assert_eq!(IsWindowVisible(hwnd), 0);
            assert_eq!(EXPLORER.get(), Some(true));
            let created = RegisterWindowMessageW(w!("TaskbarCreated"));
            EXPLORER.set(Some(false));
            SendMessageW(hwnd, created, 0, 0);
            assert_eq!(EXPLORER.get(), Some(true));
            assert_eq!(Tray::take_event(), None);
            for (msg, w, l) in [
                (REOPEN, 0, 0),
                (TRAY_EVENT, ID as usize, WM_LBUTTONUP as LPARAM),
            ] {
                SendMessageW(hwnd, msg, w, l);
                assert_eq!(Tray::take_event(), Some(TrayEvent::Show));
                assert_eq!(IsWindowVisible(hwnd), 0);
            }
            EXPLORER.set(None);
            SendMessageW(hwnd, created, 0, 0);
            assert_eq!(Tray::take_event(), Some(TrayEvent::Show));
            assert_eq!(IsWindowVisible(hwnd), 0);
            EXPLORER.set(Some(true));
            menu_command(hwnd, 2);
            menu_command(hwnd, 1);
            drop(tray);
            assert_eq!(Tray::take_event(), Some(TrayEvent::Quit));
            assert_eq!(IsWindow(hwnd), 0);
            assert!(LOGIN_OWNER.get().is_null());
            assert_eq!(EXPLORER.get(), Some(false));
        }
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
            let wakes = Arc::new(AtomicUsize::new(0));
            let signal = wakes.clone();
            let tray = Tray::attach(
                hwnd,
                cpui::Waker::new(move || {
                    signal.fetch_add(1, Ordering::Relaxed);
                }),
            )
            .unwrap();
            let expect = |event| {
                assert_eq!(wakes.swap(0, Ordering::Relaxed), 1);
                assert_eq!(Tray::take_event(), Some(event));
                assert_eq!(Tray::take_event(), None);
            };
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
            // Dispatch deferred native window actions as the event loop does.
            let dispatch = |id| {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                loop {
                    assert!(std::time::Instant::now() < deadline, "Missing message {id}");
                    let mut msg = MSG::default();
                    if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        continue;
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
                expect(TrayEvent::Hide);
                SendMessageW(hwnd, TRAY_EVENT, ID as usize, WM_LBUTTONUP as LPARAM);
                assert_ne!(IsWindowVisible(hwnd), 0);
                expect(TrayEvent::Show);
                // A double-click may also send another button-up.
                SendMessageW(hwnd, TRAY_EVENT, ID as usize, WM_LBUTTONDBLCLK as LPARAM);
                assert_eq!(Tray::take_event(), None);
                assert_eq!(current_icons(), original);
            }
            ShowWindow(hwnd, SW_MINIMIZE);
            dispatch(HIDE_MINIMIZED);
            assert_eq!(IsWindowVisible(hwnd), 0);
            expect(TrayEvent::Hide);
            tray.show().unwrap();
            dispatch(REOPEN);
            expect(TrayEvent::Show);
            assert_ne!(IsWindowVisible(hwnd), 0);
            assert_eq!(IsIconic(hwnd), 0);
            assert_eq!(current_icons(), original);

            SendMessageW(hwnd, WM_CLOSE, 0, 0);
            expect(TrayEvent::Hide);
            let created = RegisterWindowMessageW(w!("TaskbarCreated"));
            EXPLORER.set(Some(false));
            SendMessageW(hwnd, created, 0, 0);
            assert_eq!(EXPLORER.get(), Some(true));
            assert_eq!(current_icons(), original);
            assert_eq!(IsWindowVisible(hwnd), 0);
            assert_eq!(Tray::take_event(), None);
            EXPLORER.set(None);
            SendMessageW(hwnd, created, 0, 0);
            assert_ne!(IsWindowVisible(hwnd), 0);
            expect(TrayEvent::Show);
            EXPLORER.set(Some(true));
            menu_command(hwnd, 2);
            // Late visibility messages before the next update cannot cancel quit.
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
            menu_command(hwnd, 1);
            expect(TrayEvent::Quit);
            drop(tray);
            assert_eq!(EXPLORER.get(), Some(false));
            DestroyWindow(hwnd);
        }
    }
}
