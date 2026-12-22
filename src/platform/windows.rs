use super::*;
mod icon;
pub use icon::set_app_icon;
mod fullscreen;
mod monitor;
pub(crate) mod refresh;
mod touchpad;
mod tray;
use anyhow::{Context, bail, ensure};
pub use fullscreen::{fullscreen, is_fullscreen, restore_fullscreen};
pub use monitor::Monitor;
use raw_window_handle::RawWindowHandle;
use std::ptr::{null, null_mut};
pub use tray::{Tray, TrayEvent};
use windows_sys::Win32::{
    Foundation::{GetLastError, HWND, LPARAM, POINT, RECT, SetLastError},
    Graphics::{
        Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO},
    },
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

// Must run before creating a CPUI window. An application manifest may already set it.
pub fn init_dpi() {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

pub fn register_settings_window(window: &impl raw_window_handle::HasWindowHandle) -> Result<()> {
    let RawWindowHandle::Win32(handle) = window.window_handle()?.as_raw() else {
        bail!("需要 Win32 设置窗口");
    };
    let hwnd = handle.hwnd.get() as HWND;
    ensure!(window_pid(hwnd) == std::process::id(), "需要 Xoop 设置窗口");
    set_settings_window(hwnd as usize);
    Ok(())
}

fn checked(ok: i32) -> Result<()> {
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

fn cursor() -> Result<POINT> {
    let mut point = POINT::default();
    checked(unsafe { GetCursorPos(&mut point) }).context("GetCursorPos")?;
    Ok(point)
}

pub fn status() -> Result<()> {
    cursor().map(|_| ())
}

fn key_code(name: &str) -> Option<VIRTUAL_KEY> {
    Some(match name {
        "left-command" => VK_LWIN,
        "right-command" => VK_RWIN,
        "left-alt" => VK_LMENU,
        "left-control" => VK_LCONTROL,
        "left-shift" => VK_LSHIFT,
        "right-alt" => VK_RMENU,
        "right-control" => VK_RCONTROL,
        "right-shift" => VK_RSHIFT,
        "middle-mouse" => VK_MBUTTON,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "space" => VK_SPACE,
        "escape" => VK_ESCAPE,
        "enter" => VK_RETURN,
        "backspace" => VK_BACK,
        "tab" => VK_TAB,
        "home" => VK_HOME,
        "end" => VK_END,
        "delete" => VK_DELETE,
        "insert" => VK_INSERT,
        "pageup" => VK_PRIOR,
        "pagedown" => VK_NEXT,
        "numpad-add" => VK_ADD,
        "numpad-subtract" => VK_SUBTRACT,
        "numpad-divide" => VK_DIVIDE,
        "numpad-multiply" => VK_MULTIPLY,
        "numpad-clear" => VK_CLEAR,
        "numpad-decimal" => VK_DECIMAL,
        "numpad-equal" => VK_OEM_NEC_EQUAL,
        "`" => VK_OEM_3,
        "-" => VK_OEM_MINUS,
        "=" => VK_OEM_PLUS,
        "[" => VK_OEM_4,
        "]" => VK_OEM_6,
        "\\" => VK_OEM_5,
        ";" => VK_OEM_1,
        "'" => VK_OEM_7,
        "," => VK_OEM_COMMA,
        "." => VK_OEM_PERIOD,
        "/" => VK_OEM_2,
        n if n.len() > 1 && n.starts_with('f') => {
            VK_F1
                + (n[1..]
                    .parse::<u16>()
                    .ok()
                    .filter(|v| (1..=20).contains(v))?
                    - 1)
        }
        n if n.starts_with("numpad-") => {
            VK_NUMPAD0 + n[7..].parse::<u16>().ok().filter(|v| *v <= 9)?
        }
        _ => match name.as_bytes() {
            [c] if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().into(),
            _ => return None,
        },
    })
}

fn pressed(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.into()) < 0 }
}

// Recording runs on CPUI's message thread. Use the state at the time of
// the modifier message, even if a quick tap has already been released.
pub fn recording_key_down(name: &str) -> bool {
    key_code(name).is_some_and(|key| unsafe { GetKeyState(key.into()) < 0 })
}

fn pointer_input() -> Result<Input> {
    let point = cursor()?;
    Ok(Input {
        x: point.x as f32,
        y: point.y as f32,
        left: pressed(VK_LBUTTON),
        shift: pressed(VK_LSHIFT) || pressed(VK_RSHIFT),
        ..Default::default()
    })
}

pub fn poll(trigger: &str, keys: &[String]) -> Result<Input> {
    let mut input = pointer_input()?;
    if !trigger.is_empty() {
        input.trigger = true;
        for part in trigger.split('+') {
            let key = key_code(part).context("Windows 不支持该触发键")?;
            input.trigger &= pressed(key);
            if matches!(key, VK_LSHIFT | VK_RSHIFT) {
                input.shift = false;
            }
        }
    }
    if input.trigger {
        input.keys.extend(
            keys.iter()
                .filter(|k| key_code(k).is_some_and(pressed))
                .cloned(),
        );
    }
    Ok(input)
}

fn rect(r: RECT) -> Rect {
    Rect::new(
        r.left as f32,
        r.top as f32,
        (r.right - r.left) as f32,
        (r.bottom - r.top) as f32,
    )
}

pub fn screens() -> Result<Vec<Screen>> {
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> i32 {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            // EnumDisplayMonitors calls us synchronously with a pointer to the local Vec.
            let screens = unsafe { &mut *(data as *mut Vec<Screen>) };
            screens.push(Screen {
                bounds: rect(info.rcMonitor),
                work: rect(info.rcWork),
            });
        }
        1
    }
    let mut screens: Vec<Screen> = vec![];
    checked(unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect),
            (&raw mut screens) as LPARAM,
        )
    })
    .context("EnumDisplayMonitors")?;
    ensure!(!screens.is_empty(), "未找到显示器");
    Ok(screens)
}

pub struct Target {
    pub id: u64,
    pub frame: Rect,
    pub app: String,
    hwnd: HWND,
    pid: u32,
    pub(super) minimum: Option<(f32, f32)>,
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

fn owner(hwnd: HWND) -> Result<u32> {
    let pid = window_pid(hwnd);
    ensure!(
        pid != 0 && allowed_owner(hwnd as usize, Some(pid)),
        "当前窗口不支持调整"
    );
    Ok(pid)
}

// Win32 moves the outer rectangle. DWM reports what is actually visible, excluding
// invisible resize handles. Keep both in physical pixels even on mixed-DPI displays.
fn frames(hwnd: HWND) -> Result<(Rect, Rect)> {
    let mut outer = RECT::default();
    checked(unsafe { GetWindowRect(hwnd, &mut outer) }).context("GetWindowRect")?;
    let mut visible = RECT::default();
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut visible).cast(),
            size_of::<RECT>() as u32,
        )
    };
    if result < 0 || visible.right <= visible.left || visible.bottom <= visible.top {
        visible = outer;
    }
    Ok((rect(outer), rect(visible)))
}

fn settings_minimum(hwnd: HWND, outer: Rect, visible: Rect) -> Option<(f32, f32)> {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    // The hook worker only records the ID. Never send a synchronous message
    // from a low-level hook to the UI thread that may be waiting on it.
    if unsafe { GetWindowThreadProcessId(hwnd, null_mut()) != GetCurrentThreadId() } {
        return None;
    }
    let mut limits = MINMAXINFO::default();
    // Winit fills this stack buffer synchronously on the owning thread in
    // physical outer pixels. DWM's visible frame omits the resize margins.
    unsafe { SendMessageW(hwnd, WM_GETMINMAXINFO, 0, (&raw mut limits) as LPARAM) };
    let min = limits.ptMinTrackSize;
    (min.x > 0 && min.y > 0).then_some((
        min.x as f32 - (outer.w - visible.w),
        min.y as f32 - (outer.h - visible.h),
    ))
}

fn window_at_pointer() -> Result<HWND> {
    Ok(window_at(cursor()?))
}

fn window_at(point: POINT) -> HWND {
    unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) }
}

pub fn capture_at(x: f32, y: f32) -> Result<Target> {
    target(window_at(POINT {
        x: x as i32,
        y: y as i32,
    }))
}

pub fn capture_id(id: u64) -> Result<Target> {
    // USER handles use the low 32 bits. Check the owning PID as well so
    // a recycled handle cannot redirect the gesture to another process.
    let handle = if id >> 32 == u64::from(std::process::id()) {
        settings_window()
    } else {
        id as u32 as usize
    };
    let window = target(handle as HWND)?;
    ensure!(window.id == id, "目标窗口已更换或关闭");
    Ok(window)
}

pub fn capture(under_pointer: bool) -> Result<Target> {
    let hwnd = if under_pointer {
        window_at_pointer()?
    } else {
        unsafe { GetForegroundWindow() }
    };
    target(hwnd)
}

fn class_name(hwnd: HWND) -> String {
    let mut class = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    String::from_utf16_lossy(&class[..len as usize])
}

fn desktop_class(class: &str) -> bool {
    matches!(
        class,
        "WorkerW" | "Progman" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

fn target(hwnd: HWND) -> Result<Target> {
    let pid = owner(hwnd)?;
    let class = class_name(hwnd);
    ensure!(
        !desktop_class(&class)
            && unsafe {
                IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && hwnd != GetDesktopWindow()
            },
        "当前窗口不支持调整"
    );
    let mut cloaked: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            windows_sys::Win32::Graphics::Dwm::DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
    }
    ensure!(
        cloaked == 0
            && unsafe {
                GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)
                    == 0
            },
        "窗口不可操作"
    );
    let (outer, frame) = frames(hwnd)?;
    ensure!(frame.w > 0. && frame.h > 0., "窗口大小无效");
    Ok(Target {
        id: (u64::from(pid) << 32) | u64::from(hwnd as u32),
        frame,
        app: process_name(pid).unwrap_or(class),
        hwnd,
        pid,
        minimum: if pid == std::process::id() {
            settings_minimum(hwnd, outer, frame)
        } else {
            None
        },
    })
}

fn validate(target: &Target) -> Result<HWND> {
    let hwnd = target.hwnd;
    ensure!(
        owner(hwnd)? == target.pid && unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 },
        "目标窗口已更换或关闭"
    );
    ensure!(unsafe { IsHungAppWindow(hwnd) == 0 }, "目标应用未响应");
    Ok(hwnd)
}

fn outer_frame(desired: Rect, outer: Rect, visible: Rect) -> Rect {
    Rect::new(
        desired.x + outer.x - visible.x,
        desired.y + outer.y - visible.y,
        desired.w + outer.w - visible.w,
        desired.h + outer.h - visible.h,
    )
}

fn position(hwnd: HWND, after: HWND, frame: Rect, flags: SET_WINDOW_POS_FLAGS) -> Result<()> {
    checked(unsafe {
        SetWindowPos(
            hwnd,
            after,
            frame.x.round() as i32,
            frame.y.round() as i32,
            frame.w.round().max(1.0) as i32,
            frame.h.round().max(1.0) as i32,
            flags | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    })
    .context("SetWindowPos")
}

pub fn place(target: &Target, frame: Rect) -> Result<()> {
    ensure!(
        [frame.x, frame.y, frame.w, frame.h]
            .into_iter()
            .all(f32::is_finite)
            && frame.w > 0.
            && frame.h > 0.,
        "窗口尺寸无效"
    );
    let hwnd = validate(target)?;
    fullscreen::leave(target)?;
    if unsafe { IsZoomed(hwnd) } != 0 {
        unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    }
    let (outer, visible) = frames(hwnd)?;
    let frame = target.fit_for_placement(frame);
    position(
        hwnd,
        null_mut(),
        outer_frame(frame, outer, visible),
        SWP_NOZORDER,
    )
}

fn process_name(pid: u32) -> Option<String> {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let mut path = [0u16; 1024];
    let mut n = path.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut n) };
    unsafe { CloseHandle(process) };
    if ok == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&path[..n as usize]);
    path.rsplit(['/', '\\']).next().map(str::to_string)
}

pub fn windows() -> Result<Vec<Target>> {
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
        // EnumWindows calls this callback synchronously with a borrowed Vec.
        let handles = unsafe { &mut *(data as *mut Vec<HWND>) };
        handles.push(hwnd);
        1
    }
    let mut handles: Vec<HWND> = vec![];
    checked(unsafe { EnumWindows(Some(collect), (&raw mut handles) as LPARAM) })?;
    let settings = settings_window();
    Ok(handles
        .into_iter()
        .filter(|&h| h as usize != settings)
        .filter_map(|h| target(h).ok())
        .collect())
}

pub fn apps() -> Result<Vec<String>> {
    let mut apps: Vec<_> = windows()?.into_iter().map(|t| t.app).collect();
    apps.sort();
    apps.dedup();
    Ok(apps)
}

pub fn current_frame(t: &Target) -> Result<Rect> {
    Ok(frames(validate(t)?)?.1)
}

pub fn focus(t: &Target) -> Result<()> {
    let hwnd = validate(t)?;
    ensure!(
        unsafe { SetForegroundWindow(hwnd) } != 0,
        "Windows 拒绝聚焦此窗口"
    );
    Ok(())
}

pub fn hide(t: &Target) -> Result<()> {
    if t.pid == std::process::id() {
        return minimize(t);
    }
    validate(t)?;
    for win in windows()?.into_iter().filter(|w| w.pid == t.pid) {
        minimize(&win)?;
    }
    Ok(())
}

pub fn move_space(_: &Target, _: i32) -> Result<()> {
    bail!("Windows 不支持按编号移动其他应用到虚拟桌面")
}

pub fn move_pointer(x: f32, y: f32) {
    unsafe {
        SetCursorPos(x.round() as i32, y.round() as i32);
    }
}

pub fn haptic() {
    // No global haptic output interface is available on all Windows versions.
}

pub fn minimize(target: &Target) -> Result<()> {
    let hwnd = validate(target)?;
    checked(unsafe { ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE) }).context("ShowWindowAsync")
}

pub fn overlay(handle: RawWindowHandle, bounds: Rect) -> Result<()> {
    let RawWindowHandle::Win32(window) = handle else {
        bail!("需要 Win32 预览窗口");
    };
    let hwnd = window.hwnd.get() as HWND;
    // WS_EX_TRANSPARENT by itself only affects painting. Layered windows also
    // pass pointer hits to other processes; NOACTIVATE keeps keyboard focus.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32
            | WS_EX_NOACTIVATE
            | WS_EX_TOOLWINDOW
            | WS_EX_TRANSPARENT
            | WS_EX_LAYERED;
        SetLastError(0);
        if SetWindowLongW(hwnd, GWL_EXSTYLE, style as i32) == 0 && GetLastError() != 0 {
            return Err(std::io::Error::last_os_error()).context("SetWindowLongW");
        }
        // CPUI calls UpdateLayeredWindow with per-pixel alpha. Setting a
        // window-wide alpha here would prevent those updates from working.
    }
    position(hwnd, HWND_TOPMOST, bounds, SWP_FRAMECHANGED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_codes_cover_non_modifier_bindings_without_collisions() {
        let mut seen = std::collections::HashSet::new();
        let mut names: Vec<_> = (b'!'..=b'~')
            .map(|v| char::from(v).to_string())
            .filter(|s| crate::config::valid_key(s))
            .collect();
        names.extend((1..=20).map(|i| format!("f{i}")));
        names.extend((0..=9).map(|i| format!("numpad-{i}")));
        names.extend(
            [
                "home",
                "end",
                "pageup",
                "pagedown",
                "insert",
                "delete",
                "up",
                "down",
                "left",
                "right",
                "space",
                "enter",
                "backspace",
                "tab",
                "numpad-add",
                "numpad-subtract",
                "numpad-divide",
                "numpad-multiply",
                "numpad-decimal",
                "numpad-clear",
                "numpad-equal",
            ]
            .map(str::to_string),
        );
        for name in names {
            let code = key_code(&name).unwrap_or_else(|| panic!("missing {name}"));
            assert!(seen.insert(code), "duplicate: {name}");
        }
    }

    #[test]
    fn hidden_borders_are_outside_the_visible_target() {
        let desired = Rect::new(-950., 20., 900., 800.);
        let outer = Rect::new(192., 100., 616., 408.);
        let visible = Rect::new(200., 100., 600., 400.);
        assert_eq!(
            outer_frame(desired, outer, visible),
            Rect::new(-958., 20., 916., 808.)
        );
    }
}
