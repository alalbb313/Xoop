//! A fresh, read-only snapshot for both Explorer renderers. All queries
//! run on the taskbar worker, outside the UI mailbox lock.
use super::{BarConfig, Effect};
use crate::platform::{class_name, cloaked, process_name, visible, window_pid};
use std::{
    collections::HashMap,
    ptr::{null, null_mut},
};
use windows::Win32::{
    Foundation::HWND as ComWindow,
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::Shell::{AppVisibility, IAppVisibility, IVirtualDesktopManager, VirtualDesktopManager},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
            MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
        },
        System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
        UI::{
            Shell::{
                ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX, ABM_GETSTATE,
                ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
            },
            WindowsAndMessaging::{
                EnumWindows, FindWindowExW, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GetAncestor,
                GetForegroundWindow, GetShellWindow, GetWindowLongW, GetWindowRect,
                IsHungAppWindow, IsZoomed, WS_CHILD, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW,
            },
        },
    },
    core::w,
};

#[derive(Clone, Copy, Default)]
struct State {
    visible: bool,
    maximized: bool,
    start: bool,
    search: bool,
    task_view: bool,
}

impl State {
    fn effect(&self, style: &BarConfig, battery: bool) -> Effect {
        [
            (battery, style.battery),
            (self.task_view, style.task_view),
            (self.start, style.start),
            // On Windows 11 the Search surface also appears inside Start.
            // Suppress it even if the Start override itself is disabled.
            (!self.start && self.search, style.search),
            (self.maximized, style.maximized),
            (self.visible || self.maximized, style.visible),
        ]
        .into_iter()
        .find_map(|(active, effect)| effect.filter(|_| active))
        .unwrap_or(style.desktop)
    }
}

fn power_saver() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) != 0 && status.SystemStatusFlag == 1 }
}

// Bind the background operation to a top-level Explorer taskbar. Checking
// the class and process again protects against stale/reused window handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Bar {
    pub hwnd: HWND,
    pub pid: u32,
    pub primary: bool,
}

impl Bar {
    fn classify(class: &str, style: u32) -> Option<bool> {
        if style & WS_CHILD != 0 {
            return None;
        }
        match class {
            "Shell_TrayWnd" => Some(true),
            "Shell_SecondaryTrayWnd" => Some(false),
            _ => None,
        }
    }

    pub fn alive(self) -> bool {
        self.pid != 0
            && window_pid(self.hwnd) == self.pid
            && Self::classify(&class_name(self.hwnd), unsafe {
                GetWindowLongW(self.hwnd, GWL_STYLE)
            } as u32)
                == Some(self.primary)
            && shell_pid() == self.pid
    }

    pub fn all() -> Vec<Self> {
        let pid = shell_pid();
        let mut bars = Vec::new();
        if pid == 0 {
            return bars;
        }
        for (primary, class) in [
            (true, w!("Shell_TrayWnd")),
            (false, w!("Shell_SecondaryTrayWnd")),
        ] {
            let mut last = null_mut();
            // The window list can change during sign-in or a shell restart.
            // Bound the walk, and never mix processes or secondary-only sets.
            for _ in 0..256 {
                let hwnd = unsafe { FindWindowExW(null_mut(), last, class, null()) };
                if hwnd.is_null() || hwnd == last {
                    break;
                }
                last = hwnd;
                let bar = Self { hwnd, pid, primary };
                if bar.alive() {
                    if bars.contains(&bar) {
                        break;
                    }
                    bars.push(bar);
                    if primary {
                        break;
                    }
                }
            }
            if bars.is_empty() || shell_pid() != pid {
                return Vec::new();
            }
        }
        bars
    }
}

fn shell_pid() -> u32 {
    let shell = unsafe { GetShellWindow() };
    if shell.is_null() {
        0
    } else {
        window_pid(shell)
    }
}

fn monitor(hwnd: HWND) -> usize {
    // Wholly off-screen windows do not influence a neighbouring monitor.
    unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) as usize }
}

fn monitors(bars: &[Bar]) -> Vec<usize> {
    let mut ids: Vec<_> = bars
        .iter()
        .map(|b| unsafe { MonitorFromWindow(b.hwnd, MONITOR_DEFAULTTONEAREST) as usize })
        .collect();
    // A hidden bar can be *inside* the adjacent display. Prefer the
    // shell's appbar registration over its current animation coordinates.
    let mut query = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    if bars.is_empty()
        || unsafe { IsHungAppWindow(bars[0].hwnd) } != 0
        || unsafe { SHAppBarMessage(ABM_GETSTATE, &mut query) } & ABS_AUTOHIDE as usize == 0
    {
        return ids;
    }

    unsafe extern "system" fn collect(mon: HMONITOR, _: HDC, area: *mut RECT, data: LPARAM) -> i32 {
        // SAFETY: EnumDisplayMonitors invokes this synchronously. Copy
        // the display rectangles before consulting the shell.
        if !area.is_null() {
            unsafe { (&mut *(data as *mut Vec<(usize, RECT)>)).push((mon as usize, *area)) };
        }
        1
    }
    let mut displays = Vec::<(usize, RECT)>::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect),
            (&raw mut displays) as LPARAM,
        )
    };
    for (id, area) in displays {
        for edge in [ABE_BOTTOM, ABE_TOP, ABE_LEFT, ABE_RIGHT] {
            let mut query = APPBARDATA {
                cbSize: size_of::<APPBARDATA>() as u32,
                uEdge: edge,
                rc: area,
                ..Default::default()
            };
            let hwnd = unsafe { SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut query) } as HWND;
            if let Some(index) = bars.iter().position(|b| b.hwnd == hwnd) {
                ids[index] = id;
                break;
            }
        }
    }
    ids
}

// Balance S_OK and S_FALSE. If the worker already has a different COM
// apartment, it can still query these interfaces but we don't own its init.
struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn launcher_visible() -> bool {
    let launcher: Option<IAppVisibility> =
        unsafe { CoCreateInstance(&AppVisibility, None, CLSCTX_INPROC_SERVER) }.ok();
    launcher.is_some_and(|app| unsafe { app.IsLauncherVisible() }.is_ok_and(|v| v.as_bool()))
}

fn is_task_view(class: &str) -> bool {
    matches!(
        class,
        "MultitaskingViewFrame" | "TaskSwitcherWnd" | "TaskViewFrame"
    )
}

fn task_view_open(hwnd: HWND, shell: u32) -> bool {
    let class = class_name(hwnd);
    if is_task_view(&class) {
        return visible(hwnd) && !cloaked(hwnd);
    }
    // Some Windows 11 builds use a shared XAML host. A small flyout or
    // taskbar island is not Task View. Require a foreground Explorer
    // surface covering the monitor, without relying on a localized title.
    if class != "XamlExplorerHostIslandWindow"
        || window_pid(hwnd) != shell
        || !visible(hwnd)
        || cloaked(hwnd)
    {
        return false;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut rect = RECT::default();
    unsafe {
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL), &mut info) != 0
            && GetWindowRect(hwnd, &mut rect) != 0
            && rect.left <= info.rcMonitor.left
            && rect.top <= info.rcMonitor.top
            && rect.right >= info.rcMonitor.right
            && rect.bottom >= info.rcMonitor.bottom
    }
}

fn user_window(class: &str, ex: u32) -> bool {
    // Owned dialogs can be real windows. User32's extended styles,
    // not the mere existence of an owner, decide whether to count them.
    ex & WS_EX_TOOLWINDOW == 0
        && (ex & WS_EX_NOACTIVATE == 0 || ex & WS_EX_APPWINDOW != 0)
        && !is_task_view(class)
        && !matches!(
            class,
            "" | "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "Windows.UI.Composition.DesktopWindowContentBridge"
                | "XamlExplorerHostIslandWindow"
                | "NotifyIconOverflowWindow"
                | "SysShadow"
                | "tooltips_class32"
        )
}

fn collect_panels(hwnd: HWND, states: &mut HashMap<usize, State>) {
    if hwnd.is_null() {
        return;
    }
    let Some(state) = states.get_mut(&monitor(hwnd)) else {
        return;
    };
    let app = process_name(window_pid(hwnd))
        .unwrap_or_default()
        .to_ascii_lowercase();
    state.start = app == "startmenuexperiencehost.exe" || launcher_visible();
    state.search = matches!(
        app.as_str(),
        "searchui.exe" | "searchapp.exe" | "searchhost.exe"
    );
}

impl State {
    // No lower window in z-order can change this monitor's material.
    fn settled(&self, style: &BarConfig) -> bool {
        (self.start && style.start.is_some())
            || (!self.start && self.search && style.search.is_some())
            || self.maximized
            || (style.maximized.is_none() && (self.visible || style.visible.is_none()))
    }
}

fn collect_windows(style: &BarConfig, states: &mut HashMap<usize, State>) {
    if states.values().all(|s| s.settled(style)) {
        return;
    }
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
        if visible(hwnd) {
            // SAFETY: EnumWindows is synchronous and the vector lives
            // through the call. COM and DWM queries happen afterwards.
            unsafe { (&mut *(data as *mut Vec<HWND>)).push(hwnd) };
        }
        1
    }
    let mut handles = Vec::<HWND>::new();
    unsafe { EnumWindows(Some(collect), (&raw mut handles) as LPARAM) };
    let desktops: Option<IVirtualDesktopManager> =
        unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER) }.ok();
    for hwnd in handles {
        let Some(state) = states.get_mut(&monitor(hwnd)) else {
            continue;
        };
        if state.settled(style) {
            continue;
        }
        let maximized = unsafe { IsZoomed(hwnd) } != 0;
        if !maximized && (state.visible || style.visible.is_none()) {
            continue;
        }
        let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        let mut rect = RECT::default();
        if !user_window(&class_name(hwnd), ex)
            || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd
            || unsafe { GetWindowRect(hwnd, &mut rect) } == 0
            || rect.right <= rect.left
            || rect.bottom <= rect.top
            || cloaked(hwnd)
            || desktops.as_ref().is_some_and(|d| {
                unsafe { d.IsWindowOnCurrentVirtualDesktop(ComWindow(hwnd)) }
                    .is_ok_and(|v| !v.as_bool())
            })
        {
            continue;
        }
        state.visible = true;
        state.maximized |= maximized;
        if states.values().all(|s| s.settled(style)) {
            break;
        }
    }
}

pub(super) fn styles(style: &BarConfig) -> Vec<(Bar, Effect)> {
    let bars = Bar::all();
    if bars.is_empty() {
        return Vec::new();
    }
    let battery = style.battery.is_some() && power_saver();
    let panels_enabled = style.start.is_some() || style.search.is_some();
    let foreground = if !battery && (style.task_view.is_some() || panels_enabled) {
        unsafe { GetForegroundWindow() }
    } else {
        null_mut()
    };
    // Battery saver and Task View affect every taskbar, regardless of
    // which display currently owns the foreground shell surface.
    let task_view = style.task_view.is_some()
        && !foreground.is_null()
        && task_view_open(foreground, bars[0].pid);
    if battery
        || task_view
        || (!panels_enabled && style.visible.is_none() && style.maximized.is_none())
    {
        let effect = State {
            task_view,
            ..Default::default()
        }
        .effect(style, battery);
        return bars.into_iter().map(|bar| (bar, effect)).collect();
    }
    let ids = monitors(&bars);
    let mut states: HashMap<_, _> = ids
        .iter()
        .copied()
        .filter(|id| *id != 0)
        .map(|id| (id, State::default()))
        .collect();
    let _apartment = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .ok()
        .map(|()| Apartment);
    if panels_enabled {
        collect_panels(foreground, &mut states);
    }
    collect_windows(style, &mut states);
    bars.into_iter()
        .zip(ids)
        .map(|(bar, id)| {
            let state = states.get(&id).copied().unwrap_or_default();
            (bar, state.effect(style, false))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::WS_POPUP;

    #[test]
    fn start_suppresses_embedded_search_even_with_no_start_override() {
        let style = BarConfig {
            search: Some(Effect::Acrylic),
            visible: Some(Effect::Opaque),
            ..Default::default()
        };
        let mut state = State {
            search: true,
            start: true,
            ..Default::default()
        };
        assert!(!state.settled(&style));
        assert_eq!(state.effect(&style, false), style.desktop);
        state.visible = true;
        assert!(state.settled(&style));
        assert_eq!(state.effect(&style, false), Effect::Opaque);
        state.start = false;
        assert_eq!(state.effect(&style, false), Effect::Acrylic);
    }

    #[test]
    fn visible_windows_on_one_display_do_not_mask_maximized_windows_on_another() {
        let mut style = BarConfig {
            visible: Some(Effect::Blur),
            maximized: Some(Effect::Opaque),
            ..Default::default()
        };
        let first = State {
            visible: true,
            ..Default::default()
        };
        let second = State {
            maximized: true,
            ..Default::default()
        };
        assert!(!first.settled(&style));
        assert!(second.settled(&style));
        assert_eq!(first.effect(&style, false), Effect::Blur);
        assert_eq!(second.effect(&style, false), Effect::Opaque);
        style.maximized = None;
        assert!(first.settled(&style));
        assert_eq!(second.effect(&style, false), Effect::Blur);
    }

    #[test]
    fn shell_popups_and_nonactivating_tool_windows_do_not_count_as_apps() {
        for class in [
            "WorkerW",
            "Shell_SecondaryTrayWnd",
            "MultitaskingViewFrame",
            "Windows.UI.Core.CoreWindow",
            "XamlExplorerHostIslandWindow",
            "NotifyIconOverflowWindow",
        ] {
            assert!(!user_window(class, WS_EX_APPWINDOW));
        }
        assert!(user_window("#32770", 0));
        assert!(!user_window("App", WS_EX_NOACTIVATE));
        assert!(user_window("App", WS_EX_NOACTIVATE | WS_EX_APPWINDOW));
        assert!(!user_window("App", WS_EX_TOOLWINDOW | WS_EX_APPWINDOW));
    }
    #[test]
    fn dynamic_appearance_precedence_matches_the_reference() {
        let reference: serde_json::Value =
            serde_json::from_str(include_str!("../../../docs/craft/desktop-tools.json")).unwrap();
        let mut state = State {
            visible: true,
            maximized: true,
            start: true,
            search: true,
            task_view: true,
        };
        let mut style = BarConfig {
            visible: Some(Effect::Opaque),
            maximized: Some(Effect::Opaque),
            start: Some(Effect::Opaque),
            search: Some(Effect::Opaque),
            task_view: Some(Effect::Opaque),
            battery: Some(Effect::Opaque),
            ..Default::default()
        };
        for rule in reference["priority"].as_array().unwrap() {
            let slot: fn(&mut BarConfig) -> &mut Option<Effect> = match rule.as_str().unwrap() {
                "VisibleWindow" => |s| &mut s.visible,
                "MaximisedWindow" => |s| &mut s.maximized,
                "StartOpened" => |s| &mut s.start,
                "SearchOpened" => |s| &mut s.search,
                "TaskViewOpened" => |s| &mut s.task_view,
                "BatterySaver" => |s| &mut s.battery,
                other => panic!("unknown rule {other}"),
            };
            *slot(&mut style) = Some(Effect::Blur);
            assert_eq!(state.effect(&style, true), Effect::Blur, "{rule}");
            *slot(&mut style) = None;
            if rule.as_str() == Some("StartOpened") {
                state.start = false;
            }
        }
        assert_eq!(state.effect(&style, true), style.desktop);
    }

    #[test]
    fn battery_saver_overrides_shell_panels_then_window_states() {
        let style = BarConfig {
            desktop: Effect::Clear,
            visible: Some(Effect::Blur),
            maximized: Some(Effect::Opaque),
            start: Some(Effect::Normal),
            search: Some(Effect::Acrylic),
            task_view: Some(Effect::Clear),
            battery: Some(Effect::Opaque),
            show_peek: false,
            show_line: true,
            color: [0; 4],
        };
        let mut state = State::default();
        assert_eq!(state.effect(&style, false), Effect::Clear);
        state.visible = true;
        assert_eq!(state.effect(&style, false), Effect::Blur);
        state.maximized = true;
        assert_eq!(state.effect(&style, false), Effect::Opaque);
        state.search = true;
        assert_eq!(state.effect(&style, false), Effect::Acrylic);
        state.start = true;
        assert_eq!(state.effect(&style, false), Effect::Normal);
        state.task_view = true;
        assert_eq!(state.effect(&style, false), Effect::Clear);
        assert_eq!(state.effect(&style, true), Effect::Opaque);
    }

    #[test]
    fn only_top_level_taskbars_are_background_targets() {
        assert_eq!(Bar::classify("Shell_TrayWnd", WS_POPUP), Some(true));
        assert_eq!(
            Bar::classify("Shell_SecondaryTrayWnd", WS_POPUP),
            Some(false)
        );
        for class in [
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "MSTaskSwWClass",
            "TrayNotifyWnd",
            "TrayShowDesktopButtonWClass",
            "ToolbarWindow32",
        ] {
            assert_eq!(Bar::classify(class, WS_CHILD), None);
        }
        for class in [
            "MSTaskSwWClass",
            "TrayNotifyWnd",
            "TrayShowDesktopButtonWClass",
            "ToolbarWindow32",
        ] {
            assert_eq!(Bar::classify(class, WS_POPUP), None);
        }
    }
}
