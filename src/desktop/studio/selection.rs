//! One-shot foreground selection for a user-initiated Quick Pin.
//! All COM objects are created and released on the caller's worker thread.
use crate::{
    desktop::history::Content,
    platform::{class_name, process_name, window_pid},
};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::HWND as ComWindow,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance,
                CoInitializeEx, CoTaskMemFree, CoUninitialize, IDispatch, IServiceProvider,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern,
                UIA_TextPatternId,
            },
            Shell::{
                CSIDL_DESKTOP, IFolderView, IShellBrowser, IShellItemArray, IShellWindows,
                SID_STopLevelBrowser, SIGDN_FILESYSPATH, SVGIO_SELECTION, SWC_DESKTOP,
                SWFO_NEEDDISPATCH, ShellWindows,
            },
        },
    },
    core::Interface,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        ES_PASSWORD, GA_ROOT, GUITHREADINFO, GWL_STYLE, GetAncestor, GetForegroundWindow,
        GetGUIThreadInfo, GetWindowLongW, IsWindowVisible,
    },
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Target {
    hwnd: HWND,
    pid: u32,
    start: Instant,
}
impl Target {
    fn active(&self) -> bool {
        self.start.elapsed() < Duration::from_millis(900)
            && unsafe { GetForegroundWindow() } == self.hwnd
            && window_pid(self.hwnd) == self.pid
    }
}

pub(super) fn foreground() -> Option<Content> {
    let hwnd = unsafe { GetForegroundWindow() };
    let pid = window_pid(hwnd);
    if hwnd.is_null() || pid == 0 || pid == std::process::id() || native_password() {
        return None;
    }
    let target = Target {
        hwnd,
        pid,
        start: Instant::now(),
    };
    // S_FALSE also requires a matching CoUninitialize on this thread.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .ok()?;
    let _apartment = Apartment;
    let selected = explorer_files(&target)
        .map(Content::Files)
        .or_else(|| selected_text(&target).map(Content::Text))?;
    (target.active() && !native_password()).then_some(selected)
}

fn native_password() -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetGUIThreadInfo(0, &mut info) } == 0 || info.hwndFocus.is_null() {
        return false;
    }
    let class = class_name(info.hwndFocus).to_ascii_lowercase();
    (class == "edit" || class.starts_with("richedit"))
        && unsafe { GetWindowLongW(info.hwndFocus, GWL_STYLE) } & ES_PASSWORD != 0
}

fn folder(dispatch: IDispatch, window: Option<HWND>) -> Option<IFolderView> {
    let provider: IServiceProvider = dispatch.cast().ok()?;
    let browser: IShellBrowser = unsafe { provider.QueryService(&SID_STopLevelBrowser) }.ok()?;
    if let Some(target) = window {
        let handle = unsafe { browser.GetWindow() }.ok()?.0;
        if handle.is_null() || unsafe { GetAncestor(handle, GA_ROOT) } != target {
            return None;
        }
    }
    let view = unsafe { browser.QueryActiveShellView() }.ok()?;
    if let Some(target) = window {
        // Several Explorer tabs may share the same top-level HWND.
        let handle = unsafe { view.GetWindow() }.ok()?.0;
        if handle.is_null()
            || unsafe { GetAncestor(handle, GA_ROOT) } != target
            || unsafe { IsWindowVisible(handle) } == 0
        {
            return None;
        }
    }
    view.cast().ok()
}

fn explorer_files(target: &Target) -> Option<Vec<String>> {
    let desktop = match class_name(target.hwnd).as_str() {
        "Progman" | "WorkerW" | "SysListView32" => true,
        "CabinetWClass" | "ExploreWClass" => false,
        _ => return None,
    };
    if !target.active() || !process_name(target.pid)?.eq_ignore_ascii_case("explorer.exe") {
        return None;
    }
    let windows: IShellWindows = unsafe {
        CoCreateInstance(
            &ShellWindows,
            None,
            CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER,
        )
    }
    .ok()?;
    let view = if desktop {
        let mut handle = 0;
        let item = unsafe {
            windows.FindWindowSW(
                &VARIANT::from(CSIDL_DESKTOP as i32),
                &VARIANT::default(),
                SWC_DESKTOP,
                &mut handle,
                SWFO_NEEDDISPATCH,
            )
        }
        .ok()?;
        folder(item, None)?
    } else {
        let root = unsafe { GetAncestor(target.hwnd, GA_ROOT) };
        if root.is_null() {
            return None;
        }
        let count = unsafe { windows.Count() }.ok()?.min(128);
        let mut found = None;
        for i in 0..count {
            if !target.active() {
                return None;
            }
            let Ok(item) = (unsafe { windows.Item(&VARIANT::from(i)) }) else {
                continue;
            };
            if let Some(view) = folder(item, Some(root)) {
                found = Some(view);
                break;
            }
        }
        found?
    };
    let items: IShellItemArray = unsafe { view.Items(SVGIO_SELECTION) }.ok()?;
    let count = unsafe { items.GetCount() }.ok()?;
    if !(1..=512).contains(&count) {
        return None;
    }
    let mut result = Vec::new();
    let mut bytes = 0;
    for i in 0..count {
        if !target.active() {
            return None;
        }
        let item = unsafe { items.GetItemAt(i) }.ok()?;
        // A virtual shell item need not have a filesystem path. Do not
        // open the file, resolve shortcuts or read any file contents here.
        let Ok(path) = (unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }) else {
            continue;
        };
        if path.is_null() {
            continue;
        }
        let value = unsafe { path.to_string() };
        unsafe { CoTaskMemFree(Some(path.0.cast())) };
        if let Ok(value) = value
            && !value.is_empty()
        {
            bytes += value.len();
            if bytes > 1 << 20 {
                return None;
            }
            result.push(value);
        }
    }
    (!result.is_empty()).then_some(result)
}

// Fail closed when the provider cannot establish which process owns the
// element or whether it is protected. A rejected focus must not fall through
// to the window-level TextPattern.
fn readable(element: &IUIAutomationElement, target: &Target) -> bool {
    target.active()
        && unsafe { element.CurrentProcessId() }.is_ok_and(|pid| pid as u32 == target.pid)
        && unsafe { element.CurrentIsPassword() }.is_ok_and(|password| !password.as_bool())
}

fn selected_text(target: &Target) -> Option<String> {
    if !target.active() {
        return None;
    }
    let automation: IUIAutomation2 =
        unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }.ok()?;
    unsafe {
        automation.SetConnectionTimeout(200).ok()?;
        automation.SetTransactionTimeout(400).ok()?;
    }
    let focused = unsafe { automation.GetFocusedElement() }.ok()?;
    if !readable(&focused, target) {
        return None;
    }
    let pattern = |el: &IUIAutomationElement| {
        unsafe { el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }.ok()
    };
    let selection = if let Some(current) = pattern(&focused) {
        current
    } else {
        let window = unsafe { automation.ElementFromHandle(ComWindow(target.hwnd)) }.ok()?;
        if !readable(&window, target) {
            return None;
        }
        pattern(&window)?
    };
    let ranges = unsafe { selection.GetSelection() }.ok()?;
    let count = unsafe { ranges.Length() }.ok()?;
    if !(1..=32).contains(&count) {
        return None;
    }
    let mut text = Vec::new();
    const LIMIT: usize = 256 * 1024;
    for i in 0..count {
        if !target.active() {
            return None;
        }
        let range = unsafe { ranges.GetElement(i) }.ok()?;
        let piece = unsafe { range.GetText((LIMIT + 1 - text.len()) as i32) }.ok()?;
        if piece.len() > LIMIT - text.len() {
            return None;
        }
        text.extend_from_slice(&piece);
    }
    let text = String::from_utf16(&text).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty() && !trimmed.contains('\0')).then(|| trimmed.to_owned())
}
