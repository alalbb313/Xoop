//! Keep the CPUI settings window and its global input monitor alive in the tray.
mod jump_list;

use super::*;
use crate::i18n::tr;
use crate::platform::status::{TrayTool, tray_tool, tray_tools, version_label};
use raw_window_handle::HasWindowHandle;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};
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
const OPEN_TOOLS: u32 = WM_APP + 4;
const CHECK_UPDATES: i32 = 6;
const TOOL_BASE: usize = 100;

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
    CheckUpdates,
    Quit,
    Clipboard((usize, usize)),
    Tool(TrayTool),
    Shortcut(crate::desktop::Action),
}

// The HWND and CPUI run on the same thread. Reserve one extra slot for a
// native visibility change even when a burst of commands fills the queue.
const MAX_PENDING: usize = 32;
thread_local! {
    static TOOLS: Cell<crate::desktop::ToolsConfig> = Cell::new(Default::default());
    static PENDING: RefCell<VecDeque<TrayEvent>> = const { RefCell::new(VecDeque::new()) };
    static WAKE: RefCell<Option<cpui::Waker>> = const { RefCell::new(None) };
    static LOGIN_OWNER: Cell<HWND> = const { Cell::new(null_mut()) };
    // Both the native subclass and CPUI run on the settings window's thread.
    static CAPTURE_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

fn emit(event: TrayEvent) {
    use TrayEvent::{Hide, Quit, Show};
    let wake = PENDING.with_borrow_mut(|pending| {
        if pending.front() == Some(&Quit) {
            return false;
        }
        let wake = pending.is_empty();
        match event {
            Quit => pending.clear(),
            Show | Hide => {
                if matches!(pending.back(), Some(Show | Hide)) {
                    pending.pop_back();
                }
            }
            _ if pending.len() >= MAX_PENDING => return false,
            _ => {}
        }
        pending.push_back(event);
        wake
    });
    if wake && let Some(waker) = WAKE.with_borrow(Clone::clone) {
        waker.wake();
    }
}

impl Tray {
    /// Deliver non-modal feedback without creating or activating a CPUI window.
    pub(crate) fn tool_notice(owner: usize, message: &str) {
        use windows_sys::Win32::UI::Shell::{NIF_INFO, NIIF_INFO, NIIF_NOSOUND};
        let mut item = data(owner as HWND);
        item.uFlags = NIF_INFO;
        item.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
        item.szInfoTitle = tray_text("Xoop");
        item.szInfo = tray_text(message);
        if owner == 0 || unsafe { notify(NIM_MODIFY, &item) } == 0 {
            eprintln!("Xoop · {message}");
        }
    }

    pub(crate) fn set_capture_active(active: bool) {
        CAPTURE_ACTIVE.set(active);
    }

    pub(crate) fn capture_active() -> bool {
        CAPTURE_ACTIVE.get()
    }

    pub fn owner(&self) -> usize {
        self.hwnd as usize
    }
    pub fn tools(config: crate::desktop::ToolsConfig) {
        TOOLS.set(config);
    }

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

    pub fn take_events() -> Vec<TrayEvent> {
        // CPUI applies window requests *after* update. Let a close or reopen
        // take effect before a following capture, and never batch two settings
        // toggles against the same visibility. Desktop::queue holds eight tools.
        use crate::desktop::Action;
        let (events, more) = PENDING.with_borrow_mut(|pending| {
            if pending.is_empty() {
                return (Vec::new(), false);
            }
            let count = pending
                .iter()
                .take(8)
                .take_while(|e| matches!(e, TrayEvent::Tool(TrayTool::Action(a)) | TrayEvent::Shortcut(a) if *a != Action::Settings))
                .count()
                .max(1);
            let events = pending.drain(..count).collect();
            (events, !pending.is_empty())
        });
        if more && let Some(waker) = WAKE.with_borrow(Clone::clone) {
            waker.wake();
        }
        events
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

    pub(crate) fn show_tools(&self) -> Result<()> {
        // Run the native popup after the IPC reply, outside the CPUI borrow.
        checked(unsafe { PostMessageW(self.hwnd, OPEN_TOOLS, 0, 0) })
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

// NOTIFYICONDATAW is packed on i686. Populate the buffer in aligned storage
// and assign it by value, reserving room for the terminating NUL.
fn tray_text<const N: usize>(text: &str) -> [u16; N] {
    let mut buffer = [0; N];
    let mut len = 0;
    for c in text.chars() {
        if len + c.len_utf16() >= N {
            break;
        }
        len += c.encode_utf16(&mut buffer[len..]).len();
    }
    buffer
}

#[test]
fn tray_text_keeps_complete_surrogate_pairs_and_terminator() {
    assert_eq!(tray_text::<4>("A🚀B"), [65, 0xd83d, 0xde80, 0]);
    assert_eq!(tray_text::<3>("A🚀B"), [65, 0, 0]);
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
            // Opening settings replaces the login owner. Its queued commands
            // still belong to this CPUI thread after the HWND handoff.
            if LOGIN_OWNER.get() != hwnd {
                PENDING.with_borrow_mut(VecDeque::clear);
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
        item.szTip = tray_text("Xoop");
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
    if Tray::capture_active() {
        return;
    }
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

fn popup_menu() -> HMENU {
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
        menu
    }
}

fn tools_menu() -> HMENU {
    let tools = popup_menu();
    if tools.is_null() {
        return tools;
    }
    let config = TOOLS.get();
    for (idx, tool, label) in tray_tools(config.tray_mask()) {
        let mut text = tr(label).replace('&', "&&");
        if let TrayTool::Action(action) = tool
            && let Some(key) = crate::desktop::HOTKEYS
                .iter()
                .position(|(id, _)| *id == action)
                .and_then(|i| config.hotkeys[i])
        {
            text.push('\t');
            text.push_str(&key.label());
        }
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: AppendMenuW copies the terminated label into the owned popup.
        unsafe { AppendMenuW(tools, MF_STRING, TOOL_BASE + idx, text.as_ptr()) };
    }
    tools
}

fn tray_menu() -> HMENU {
    let menu = popup_menu();
    if menu.is_null() {
        return menu;
    }
    // SAFETY: Win32 copies the strings. A successful append transfers the
    // submenu to its parent, which is destroyed after TrackPopupMenu returns.
    unsafe {
        let version: Vec<u16> = version_label().encode_utf16().chain([0]).collect();
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, version.as_ptr());
        let tools = tools_menu();
        if !tools.is_null()
            && AppendMenuW(
                menu,
                MF_POPUP,
                tools as usize,
                localized_wide("桌面工具").as_ptr(),
            ) == 0
        {
            DestroyMenu(tools);
        }
        AppendMenuW(
            menu,
            MF_STRING,
            CHECK_UPDATES as usize,
            localized_wide(crate::update::CHECK_FOR_UPDATES).as_ptr(),
        );
        AppendMenuW(menu, MF_STRING, 1, localized_wide("打开设置").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, 2, localized_wide("退出 Xoop").as_ptr());
        menu
    }
}

fn menu(hwnd: HWND, build: fn() -> HMENU) {
    let Ok(point) = cursor() else { return };
    let menu = build();
    if menu.is_null() {
        restore(hwnd);
        return;
    }
    // The native menu needs a foreground owner. Save the original editor
    // before the tray can take focus, and only for an enabled clipboard.
    let target = if TOOLS.get().allows(crate::desktop::Action::Clipboard) {
        crate::desktop::clipboard_target()
    } else {
        (0, 0)
    };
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
        let target = menu_target(hwnd as usize, GetForegroundWindow() as usize, target);
        menu_command(hwnd, command, target);
    }
}

fn menu_target(owner: usize, foreground: usize, target: (usize, usize)) -> (usize, usize) {
    // A canceled focus transfer may leave the original editor active. Never
    // redirect a pending paste to another app that took over during the menu.
    if foreground != 0 && (foreground == owner || foreground == target.0) {
        target
    } else {
        (0, 0)
    }
}

fn menu_command(hwnd: HWND, command: i32, target: (usize, usize)) {
    match command {
        1 => restore(hwnd),
        // winit owns the message loop. Ask CPUI to quit from its next update.
        2 => emit(TrayEvent::Quit),
        // CPUI restores the settings window when it opens the update sheet.
        CHECK_UPDATES => emit(TrayEvent::CheckUpdates),
        n if n >= TOOL_BASE as i32 => match tray_tool(n as usize - TOOL_BASE) {
            Some(TrayTool::Action(crate::desktop::Action::Clipboard)) => {
                emit(TrayEvent::Clipboard(target));
            }
            Some(tool) => emit(TrayEvent::Tool(tool)),
            None => {}
        },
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
            WM_WINDOWPOSCHANGING if Tray::capture_active() && l != 0 => {
                // Reentrant visibility requests can bypass the tray, including
                // a queued first CPUI frame. Never suppress a hide or a resize.
                let position = &mut *(l as *mut WINDOWPOS);
                position.flags &= !SWP_SHOWWINDOW;
            }
            WM_HOTKEY => {
                if let Some(action) = crate::desktop::hotkey(w) {
                    emit(TrayEvent::Shortcut(action));
                    return 0;
                }
            }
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
            OPEN_TOOLS => {
                if !Tray::capture_active() {
                    menu(hwnd, tools_menu);
                }
                return 0;
            }
            TRAY_EVENT if w == ID as usize => {
                match l as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => restore(hwnd),
                    WM_RBUTTONUP => menu(hwnd, tray_menu),
                    _ => {}
                }
                return 0;
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE | WM_THEMECHANGED | WM_SETTINGCHANGE => {
                // The window icon subclass handles DPI for all Xoop windows.
                let result = DefSubclassProc(hwnd, msg, w, l);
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
    fn only_adjacent_visibility_events_coalesce() {
        use crate::desktop::Action::{Capture, Settings, Translate};
        use TrayEvent::{CheckUpdates, Hide, Show, Tool};
        for event in [
            Show,
            Hide,
            Hide,
            Tool(TrayTool::Action(Capture)),
            Tool(TrayTool::Action(Capture)),
            Tool(TrayTool::Action(Translate)),
            Hide,
            Show,
            CheckUpdates,
            Tool(TrayTool::Action(Settings)),
            Tool(TrayTool::Action(Settings)),
        ] {
            emit(event);
        }
        assert_eq!(Tray::take_events(), [Hide]);
        assert_eq!(
            Tray::take_events(),
            [
                Tool(TrayTool::Action(Capture)),
                Tool(TrayTool::Action(Capture)),
                Tool(TrayTool::Action(Translate))
            ]
        );
        assert_eq!(Tray::take_events(), [Show]);
        assert_eq!(Tray::take_events(), [CheckUpdates]);
        assert_eq!(Tray::take_events(), [Tool(TrayTool::Action(Settings))]);
        assert_eq!(Tray::take_events(), [Tool(TrayTool::Action(Settings))]);
        assert!(Tray::take_events().is_empty());
    }

    #[test]
    fn bursts_are_bounded_and_quit_preempts_even_a_full_queue() {
        use crate::desktop::Action::{Capture, Translate};
        use TrayEvent::{Hide, Quit, Show, Tool};
        for _ in 0..MAX_PENDING {
            emit(Tool(TrayTool::Action(Capture)));
        }
        emit(Tool(TrayTool::Action(Translate)));
        emit(Show);
        emit(Hide);
        for _ in 0..MAX_PENDING / 8 {
            assert_eq!(Tray::take_events(), [Tool(TrayTool::Action(Capture)); 8]);
        }
        assert_eq!(Tray::take_events(), [Hide]);
        assert!(Tray::take_events().is_empty());
        for _ in 0..MAX_PENDING {
            emit(Tool(TrayTool::Action(Capture)));
        }
        emit(Quit);
        emit(Show);
        emit(Tool(TrayTool::Action(Translate)));
        assert_eq!(Tray::take_events(), [Quit]);
        assert!(Tray::take_events().is_empty());
    }

    #[test]
    fn tray_popup_has_no_check_column_and_keeps_native_commands() {
        let previous = TOOLS.replace(crate::desktop::ToolsConfig {
            capture_enabled: false,
            ..Default::default()
        });
        let menu = tray_menu();
        Tray::tools(previous);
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
            assert_eq!(GetMenuItemCount(menu), 6);
            assert_eq!(GetMenuItemID(menu, 0), 0);
            assert_ne!(GetMenuState(menu, 0, MF_BYPOSITION) & MF_GRAYED, 0);
            let sub = GetSubMenu(menu, 1);
            assert!(!sub.is_null());
            assert_eq!(GetMenuItemCount(sub), 1);
            menu_command(null_mut(), GetMenuItemID(sub, 0) as i32, (0, 0));
            assert_eq!(
                Tray::take_events(),
                [TrayEvent::Tool(TrayTool::ToggleNetwork)]
            );
            assert_eq!(GetMenuItemID(menu, 2), CHECK_UPDATES as u32);
            assert_eq!(GetMenuItemID(menu, 3), 1);
            assert_eq!(GetMenuItemID(menu, 5), 2);
            DestroyMenu(menu);
        }
    }

    #[test]
    fn clipboard_menu_preserves_only_the_pre_menu_target() {
        let target = (11, 12);
        assert_eq!(menu_target(31, 31, target), target);
        assert_eq!(menu_target(31, 11, target), target);
        assert_eq!(menu_target(31, 99, target), (0, 0));
        assert_eq!(menu_target(31, 0, target), (0, 0));
        assert_eq!(menu_target(31, 31, (0, 0)), (0, 0));
    }

    #[test]
    fn clipboard_menu_and_commands_follow_the_history_switch() {
        for history in [false, true] {
            Tray::tools(crate::desktop::ToolsConfig {
                capture_enabled: true,
                history,
                recall: !history,
                ..Default::default()
            });
            let menu = tray_menu();
            // SAFETY: this test owns the unshown popup and its submenu.
            unsafe {
                assert_eq!(GetMenuItemID(menu, 2), CHECK_UPDATES as u32);
                let sub = GetSubMenu(menu, 1);
                assert!(!sub.is_null());
                let count = GetMenuItemCount(sub);
                menu_command(null_mut(), GetMenuItemID(sub, count - 1) as i32, (11, 12));
                assert_eq!(
                    Tray::take_events(),
                    [TrayEvent::Tool(TrayTool::ToggleNetwork)]
                );
                let mut actions = Vec::new();
                for index in 0..count - 1 {
                    let id = GetMenuItemID(sub, index);
                    menu_command(null_mut(), id as i32, (11, 12));
                    let events = Tray::take_events();
                    match events.as_slice() {
                        [TrayEvent::Clipboard((11, 12))] => {
                            actions.push(crate::desktop::Action::Clipboard)
                        }
                        [TrayEvent::Tool(TrayTool::Action(action))]
                            if *action != crate::desktop::Action::Clipboard =>
                        {
                            actions.push(*action)
                        }
                        _ => panic!("unmapped desktop tool"),
                    }
                }
                assert_eq!(
                    actions.contains(&crate::desktop::Action::Clipboard),
                    history
                );
                assert_eq!(actions.contains(&crate::desktop::Action::Recall), !history);
                assert_eq!(
                    actions.len(),
                    crate::desktop::ACTIONS
                        .iter()
                        .filter(|(action, _)| TOOLS.get().allows(*action))
                        .count()
                );
                DestroyMenu(menu);
            }
        }
        Tray::tools(Default::default());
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
            menu_command(hwnd, CHECK_UPDATES, (0, 0));
            assert_eq!(Tray::take_events(), [TrayEvent::CheckUpdates]);
            assert_eq!(IsWindowVisible(hwnd), 0);
            let created = RegisterWindowMessageW(w!("TaskbarCreated"));
            EXPLORER.set(Some(false));
            SendMessageW(hwnd, created, 0, 0);
            assert_eq!(EXPLORER.get(), Some(true));
            assert!(Tray::take_events().is_empty());
            for (msg, w, l) in [
                (REOPEN, 0, 0),
                (TRAY_EVENT, ID as usize, WM_LBUTTONUP as LPARAM),
            ] {
                SendMessageW(hwnd, msg, w, l);
                assert_eq!(Tray::take_events(), [TrayEvent::Show]);
                assert_eq!(IsWindowVisible(hwnd), 0);
            }
            EXPLORER.set(None);
            SendMessageW(hwnd, created, 0, 0);
            assert_eq!(Tray::take_events(), [TrayEvent::Show]);
            assert_eq!(IsWindowVisible(hwnd), 0);
            EXPLORER.set(Some(true));
            menu_command(hwnd, 2, (0, 0));
            menu_command(hwnd, 1, (0, 0));
            drop(tray);
            assert_eq!(Tray::take_events(), [TrayEvent::Quit]);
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
                assert_eq!(Tray::take_events(), [event]);
                assert!(Tray::take_events().is_empty());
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
            // The native close and both hotkeys can all arrive before CPUI
            // runs one update. A follow-up wake must survive the hidden frame.
            let capture = crate::desktop::Action::Capture;
            let hotkey = (0..=u16::MAX as usize)
                .find(|&id| crate::desktop::hotkey(id) == Some(capture))
                .unwrap();
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
            SendMessageW(hwnd, WM_HOTKEY, hotkey, 0);
            SendMessageW(hwnd, WM_HOTKEY, hotkey, 0);
            assert_eq!(wakes.swap(0, Ordering::Relaxed), 1);
            assert_eq!(Tray::take_events(), [TrayEvent::Hide]);
            assert_eq!(wakes.swap(0, Ordering::Relaxed), 1);
            assert_eq!(Tray::take_events(), [TrayEvent::Shortcut(capture); 2]);
            assert!(Tray::take_events().is_empty());
            // Alt+V has no native popup and still takes its target at dispatch.
            let clipboard = crate::desktop::Action::Clipboard;
            let id = (0..=u16::MAX as usize)
                .find(|&id| crate::desktop::hotkey(id) == Some(clipboard))
                .unwrap();
            SendMessageW(hwnd, WM_HOTKEY, id, 0);
            expect(TrayEvent::Shortcut(clipboard));
            assert_eq!(IsWindowVisible(hwnd), 0);
            Tray::set_capture_active(true);
            SendMessageW(hwnd, TRAY_EVENT, ID as usize, WM_LBUTTONUP as LPARAM);
            SendMessageW(hwnd, REOPEN, 0, 0);
            assert_eq!(IsWindowVisible(hwnd), 0);
            assert!(Tray::take_events().is_empty());
            Tray::set_capture_active(false);
            SendMessageW(hwnd, TRAY_EVENT, ID as usize, WM_LBUTTONUP as LPARAM);
            expect(TrayEvent::Show);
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
                assert!(Tray::take_events().is_empty());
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
            menu_command(hwnd, CHECK_UPDATES, (0, 0));
            expect(TrayEvent::CheckUpdates);
            let created = RegisterWindowMessageW(w!("TaskbarCreated"));
            EXPLORER.set(Some(false));
            SendMessageW(hwnd, created, 0, 0);
            assert_eq!(EXPLORER.get(), Some(true));
            assert_eq!(current_icons(), original);
            assert_eq!(IsWindowVisible(hwnd), 0);
            assert!(Tray::take_events().is_empty());
            EXPLORER.set(None);
            SendMessageW(hwnd, created, 0, 0);
            assert_ne!(IsWindowVisible(hwnd), 0);
            expect(TrayEvent::Show);
            EXPLORER.set(Some(true));
            menu_command(hwnd, 2, (0, 0));
            // Late visibility messages before the next update cannot cancel quit.
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
            menu_command(hwnd, 1, (0, 0));
            expect(TrayEvent::Quit);
            drop(tray);
            assert_eq!(EXPLORER.get(), Some(false));
            DestroyWindow(hwnd);
        }
    }
}
