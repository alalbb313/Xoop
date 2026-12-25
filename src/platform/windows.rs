use super::*;
mod icon;
pub use icon::set_app_icon;
pub(crate) use icon::title_icon;
mod fullscreen;
mod monitor;
pub(crate) mod refresh;
mod touchpad;
mod tray;
use anyhow::{Context, bail, ensure};
pub use fullscreen::{fullscreen, is_fullscreen, restore_fullscreen};
pub use monitor::Monitor;
pub(crate) use monitor::ScrollWatch;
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
    if hwnd as usize != settings_window() {
        // Match the top-level identity returned by window_at, even when
        // CPUI supplies a child surface. GA_ROOT never follows popup owners.
        let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
        ensure!(window_pid(root) == std::process::id(), "需要 Xoop 设置窗口");
        set_settings_window(root as usize);
    }
    Ok(())
}

// Unlike the tray owner, this handle is never the invisible login helper.
pub(crate) fn settings_hwnd() -> HWND {
    let hwnd = settings_window() as HWND;
    if !hwnd.is_null() && window_pid(hwnd) == std::process::id() {
        hwnd
    } else {
        null_mut()
    }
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

pub(crate) use super::virtual_key as key_code;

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
}

pub(crate) fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

fn owner(hwnd: HWND) -> Result<u32> {
    let pid = window_pid(hwnd);
    // The Windows settings window can host a ring, but it can never be
    // controlled by a gesture, a shortcut or a delayed capture.
    ensure!(
        pid != 0 && allowed_owner(hwnd as usize, Some(pid)),
        "当前窗口不支持调整"
    );
    Ok(pid)
}

fn target_id(hwnd: HWND, pid: u32) -> u64 {
    (u64::from(pid) << 32) | u64::from(hwnd as u32)
}

pub(crate) fn visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
}

pub(crate) fn cloaked(hwnd: HWND) -> bool {
    let mut value: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            windows_sys::Win32::Graphics::Dwm::DWMWA_CLOAKED as u32,
            (&raw mut value).cast(),
            size_of::<u32>() as u32,
        );
    }
    value != 0
}

// Win32 moves the outer rectangle. DWM reports what is actually visible, excluding
// invisible resize handles. Keep both in physical pixels even on mixed-DPI displays.
fn frames(hwnd: HWND) -> Result<(Rect, Rect)> {
    let mut outer = RECT::default();
    checked(unsafe { GetWindowRect(hwnd, &mut outer) }).context("GetWindowRect")?;
    Ok((rect(outer), rect(visible_frame(hwnd, outer))))
}

fn visible_frame(hwnd: HWND, outer: RECT) -> RECT {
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
    visible
}

fn window_at_pointer() -> Result<HWND> {
    Ok(window_at(cursor()?))
}

fn window_at(point: POINT) -> HWND {
    unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) }
}

// Only the recording canvas and its passive overlays may obscure a gesture.
// Other applications and points outside the crop keep their native hit.
fn recording_hit(hit: HWND, point: POINT, recording: Option<(usize, [i32; 4])>) -> HWND {
    let Some((board, [x, y, w, h])) = recording else {
        return hit;
    };
    if board == 0
        || point.x < x
        || point.x >= x.saturating_add(w)
        || point.y < y
        || point.y >= y.saturating_add(h)
        || window_pid(hit) != std::process::id()
    {
        return hit;
    }
    if hit as usize != board {
        // A window lookup can report the visual overlay even when mouse
        // messages pass through it. Only skip the current board's own layer.
        let passive = WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE;
        if unsafe { GetWindow(hit, GW_OWNER) } as usize != board
            || unsafe { GetWindowLongW(hit, GWL_EXSTYLE) } as u32 & passive != passive
            || window_pid(board as HWND) != std::process::id()
        {
            return hit;
        }
    }

    struct Search {
        point: POINT,
        hit: HWND,
        below: bool,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        // EnumWindows visits top-level windows synchronously in Z order.
        let search = unsafe { &mut *(param as *mut Search) };
        if !search.below {
            search.below = hwnd == search.hit;
        } else if covers_point(hwnd, search.point) {
            // Stop even for an excluded application. The normal window policy
            // decides whether to accept this hit, never a window behind it.
            search.hit = hwnd;
            return 0;
        }
        1
    }
    let mut search = Search {
        point,
        hit: board as HWND,
        below: false,
    };
    unsafe { EnumWindows(Some(visit), (&raw mut search) as LPARAM) };
    search.hit
}

fn covers_point(hwnd: HWND, point: POINT) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{
        CreateRectRgn, DeleteObject, GetWindowRgn, PtInRegion,
    };

    // Keep the keyboard hook independent of other applications' event loops.
    // Only query metadata, and check cheap bounds before DWM or GDI calls.
    let mut outer = RECT::default();
    let (x, y) = (point.x as f32, point.y as f32);
    if !visible(hwnd)
        || unsafe { GetWindowRect(hwnd, &mut outer) } == 0
        || !rect(outer).contains(x, y)
    {
        return false;
    }
    let style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if style & WS_EX_TRANSPARENT != 0
        || cloaked(hwnd)
        || !rect(visible_frame(hwnd, outer)).contains(x, y)
    {
        return false;
    }
    if style & WS_EX_LAYERED != 0 {
        let (mut alpha, mut flags) = (0, 0);
        if unsafe { GetLayeredWindowAttributes(hwnd, null_mut(), &mut alpha, &mut flags) } != 0
            && flags & LWA_ALPHA != 0
            && alpha == 0
        {
            return false;
        }
    }
    // A window with no explicit region uses its frame. For a shaped window
    // the region is relative to the outer window, including its nonclient area.
    unsafe {
        let region = CreateRectRgn(0, 0, 0, 0);
        if region.is_null() {
            return true;
        }
        let covered = GetWindowRgn(hwnd, region) == 0
            || PtInRegion(region, point.x - outer.left, point.y - outer.top) != 0;
        DeleteObject(region);
        covered
    }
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
    let window = target(id as u32 as usize as HWND)?;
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

pub(crate) fn class_name(hwnd: HWND) -> String {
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
        !desktop_class(&class) && visible(hwnd) && hwnd != unsafe { GetDesktopWindow() },
        "当前窗口不支持调整"
    );
    ensure!(
        !cloaked(hwnd)
            && unsafe {
                GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)
                    == 0
            },
        "窗口不可操作"
    );
    let (_, frame) = frames(hwnd)?;
    ensure!(frame.w > 0. && frame.h > 0., "窗口大小无效");
    Ok(Target {
        id: target_id(hwnd, pid),
        frame,
        app: process_name(pid).unwrap_or(class),
        hwnd,
        pid,
    })
}

fn validate(target: &Target) -> Result<HWND> {
    let hwnd = target.hwnd;
    ensure!(
        owner(hwnd)? == target.pid && visible(hwnd),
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
    position(
        hwnd,
        null_mut(),
        outer_frame(frame, outer, visible),
        SWP_NOZORDER,
    )
}

pub(crate) fn process_name(pid: u32) -> Option<String> {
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
    Ok(handles.into_iter().filter_map(|h| target(h).ok()).collect())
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
    fn recording_sees_the_first_window_under_the_crop_even_without_mouse_passthrough() {
        use windows_sys::{
            Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn},
            w,
        };
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }
        let create_with_owner = |style, owner| {
            // Use real top-level HWNDs without moving the cursor or taking focus.
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOPMOST | style,
                    w!("STATIC"),
                    null(),
                    WS_POPUP,
                    32,
                    32,
                    160,
                    120,
                    owner,
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            assert!(!hwnd.is_null());
            Window(hwnd)
        };
        let create = |style| create_with_owner(style, null_mut());
        let bottom = create(0);
        let visible = create(0);
        let shaped = create(0);
        let invisible = create(WS_EX_LAYERED);
        let transparent = create(WS_EX_TRANSPARENT);
        let board = create(0);
        unsafe {
            let corner = CreateRectRgn(0, 0, 32, 32);
            assert!(!corner.is_null());
            // USER32 takes ownership on success.
            assert_ne!(SetWindowRgn(shaped.0, corner, 0), 0);
            assert_ne!(SetLayeredWindowAttributes(invisible.0, 0, 0, LWA_ALPHA), 0);
            let mut after = HWND_TOPMOST;
            for win in [&board, &transparent, &invisible, &shaped, &visible, &bottom] {
                assert_ne!(
                    SetWindowPos(
                        win.0,
                        after,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
                    ),
                    0
                );
                after = win.0;
            }
        }
        let crop = Some((board.0 as usize, [40, 40, 80, 60]));
        let center = POINT { x: 90, y: 80 };
        assert_eq!(recording_hit(board.0, center, None), board.0);
        assert_eq!(recording_hit(transparent.0, center, crop), transparent.0);
        for (x, y) in [(39, 80), (120, 80), (90, 39), (90, 100)] {
            assert_eq!(recording_hit(board.0, POINT { x, y }, crop), board.0);
        }
        assert_eq!(
            recording_hit(board.0, POINT { x: 40, y: 40 }, crop),
            shaped.0
        );
        assert_eq!(recording_hit(board.0, center, crop), visible.0);
        let unrelated = create(WS_EX_LAYERED | WS_EX_TRANSPARENT);
        assert_eq!(recording_hit(unrelated.0, center, crop), unrelated.0);
        let ink = create_with_owner(WS_EX_LAYERED | WS_EX_TRANSPARENT, board.0);
        assert_eq!(recording_hit(ink.0, center, crop), visible.0);
        assert_eq!(recording_hit(ink.0, POINT { x: 39, y: 80 }, crop), ink.0);
        unsafe { ShowWindow(visible.0, SW_HIDE) };
        assert_eq!(recording_hit(board.0, center, crop), bottom.0);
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
