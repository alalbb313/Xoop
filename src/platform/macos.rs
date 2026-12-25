//! Quartz and Accessibility use logical points measured from the top left of
//! the primary screen. AppKit's origin is at the bottom left of that screen.
use super::*;

mod input;
mod settings_window;
mod touch;
mod windows;
pub use input::{Monitor, recorded_modifier};
use settings_window::{SettingsHit, settings_hit};
pub(crate) use settings_window::{focused_settings_number, set_recording_handle};
pub use settings_window::{register_settings_window, unregister_settings_window};
pub use windows::{
    apps, current_frame, focus, haptic, hide, is_fullscreen, move_pointer,
    system_window_animations, system_window_manager_available, system_window_padding,
    try_system_resize, windows,
};

use anyhow::{Context, bail, ensure};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSPopUpMenuWindowLevel, NSScreen, NSView, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior as Behavior, NSWorkspace,
};
use objc2_application_services::{AXError, AXIsProcessTrusted, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFBoolean, CFHash, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize, ConcreteType,
};
use objc2_core_graphics::{CGEvent, CGEventSource, CGEventSourceStateID, CGMouseButton};
use raw_window_handle::RawWindowHandle;
use std::ptr::{self, NonNull};

pub struct Target {
    pub app: String,
    pub id: u64,
    pub frame: Rect,
    // Keep the specific window alive across preview, even if focus changes.
    window: CFRetained<AXUIElement>,
}

pub fn status() -> Result<()> {
    // AXIsProcessTrusted is a read-only check, with no permission dialog.
    ensure!(
        unsafe { AXIsProcessTrusted() },
        "请在「系统设置 → 隐私与安全性 → 辅助功能」中允许 Xoop 或启动它的终端"
    );
    Ok(())
}

// Screen Recording and Accessibility are independent system permissions.
// Only an explicit request or a capture operation may trigger the prompt.
pub fn screen_capture_allowed() -> bool {
    objc2_core_graphics::CGPreflightScreenCaptureAccess()
}

pub fn request_screen_capture() -> bool {
    screen_capture_allowed() || objc2_core_graphics::CGRequestScreenCaptureAccess()
}

/// Ask for the running bundle's own entry only on an explicit user click.
/// The prompt is asynchronous. The listener rechecks trust independently.
pub fn request_accessibility() {
    use objc2_application_services::{AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
    use objc2_core_foundation::CFDictionary;
    // SAFETY: The system option is a CFString key and requires a CFBoolean.
    unsafe {
        let options =
            CFDictionary::from_slices(&[kAXTrustedCheckOptionPrompt], &[CFBoolean::new(true)]);
        AXIsProcessTrustedWithOptions(Some(options.as_opaque()));
    }
}

#[derive(Debug)]
struct AxUnresponsive(String);
impl std::fmt::Display for AxUnresponsive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            &crate::i18n::tr("目标应用未响应（{}）").replace("{}", crate::i18n::tr(&self.0)),
        )
    }
}
impl std::error::Error for AxUnresponsive {}

fn ax_check(error: AXError, action: &str) -> Result<()> {
    match error {
        AXError::Success => Ok(()),
        AXError::CannotComplete => Err(AxUnresponsive(action.to_owned()).into()),
        AXError::InvalidUIElement => bail!("目标窗口已失效"),
        _ => bail!(
            crate::i18n::tr("无法访问窗口属性 {action}（AX {}）")
                .replace("{}", &error.0.to_string())
                .replace("{action}", crate::i18n::tr(action))
        ),
    }
}

fn attribute<T: ConcreteType>(element: &AXUIElement, name: &str) -> Result<CFRetained<T>> {
    let mut value = ptr::null();
    // SAFETY: The Copy operation receives a valid output pointer and transfers
    // ownership of one retain. Check its runtime type before interpreting it.
    unsafe {
        ax_check(
            element.copy_attribute_value(&CFString::from_str(name), NonNull::from(&mut value)),
            name,
        )?;
        let raw = NonNull::new(value.cast_mut())
            .with_context(|| crate::i18n::tr("窗口缺少 {name}").replace("{name}", name))?;
        CFRetained::from_raw(raw)
            .downcast::<T>()
            .ok()
            .with_context(|| crate::i18n::tr("窗口属性 {name} 类型不匹配").replace("{name}", name))
    }
}

fn set_attribute(element: &AXUIElement, name: &str, value: &CFType) -> Result<()> {
    // SAFETY: Callers supply the matching AXValue or CFBoolean for the named attribute.
    ax_check(
        unsafe { element.set_attribute_value(&CFString::from_str(name), value) },
        name,
    )
}

fn under_cursor(system: &AXUIElement, cursor: CGPoint) -> Result<CFRetained<AXUIElement>> {
    let mut hit = ptr::null();
    // SAFETY: As above, the Copy operation transfers ownership of its result.
    let hit = unsafe {
        ax_check(
            system.copy_element_at_position(
                cursor.x as f32,
                cursor.y as f32,
                NonNull::from(&mut hit),
            ),
            "鼠标下的元素",
        )?;
        CFRetained::from_raw(NonNull::new(hit.cast_mut()).context("鼠标下没有可操作的窗口")?)
    };
    // The topmost window may have changed since the AppKit hit test.
    // Reject our process before querying attributes of the new element.
    window_pid(&hit)?;
    if attribute::<CFString>(&hit, "AXRole").is_ok_and(|r| r.to_string() == "AXWindow") {
        return Ok(hit);
    }
    attribute(&hit, "AXWindow").context("鼠标下没有可操作的窗口")
}

fn read_frame(window: &AXUIElement) -> Result<Rect> {
    let position: CFRetained<AXValue> = attribute(window, "AXPosition")?;
    let size: CFRetained<AXValue> = attribute(window, "AXSize")?;
    let mut point = CGPoint::default();
    let mut extent = CGSize::default();
    // SAFETY: Each output has the matching Core Graphics layout. AX returns
    // false without decoding if the remote value has a different type.
    let valid = unsafe {
        position.value(AXValueType::CGPoint, NonNull::from(&mut point).cast())
            && size.value(AXValueType::CGSize, NonNull::from(&mut extent).cast())
    };
    ensure!(valid, "无法读取窗口位置和大小");
    Ok(Rect::new(
        point.x as f32,
        point.y as f32,
        extent.width as f32,
        extent.height as f32,
    ))
}

/// Keep the ring usable on a desktop or in an app without an AX window.
/// Never turn a missing window into a different application's target.
#[derive(Debug)]
pub struct NoWindow;
impl std::fmt::Display for NoWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("前台应用没有可操作的窗口")
    }
}
impl std::error::Error for NoWindow {}

fn focused_window(app: &AXUIElement, timeout: f32) -> Result<CFRetained<AXUIElement>> {
    // SAFETY: AX messages to a slow client must be bounded, including in the event tap.
    unsafe { app.set_messaging_timeout(timeout) };
    attribute(app, "AXFocusedWindow").or_else(|_| attribute(app, "AXMainWindow"))
}

fn selected_window(at: Option<CGPoint>, timeout: f32) -> Result<CFRetained<AXUIElement>> {
    if let Some(point) = at
        && let Some(number) = settings_window::recorder_hit(at)
    {
        let (pid, id) = crate::desktop::recording_client_at(
            point.x.floor() as i32,
            point.y.floor() as i32,
            number,
        )
        .context(NoWindow)?;
        return windows::recording_target(pid, id, timeout);
    }
    // Never ask the main thread to service its own synchronous AX requests.
    // A sheet or a popup belongs to us, but is not a window we can move.
    if settings_window::owns_hit(at) {
        return Err(NoWindow.into());
    }
    // SAFETY: The system-wide AX object is retained by the binding.
    let system = unsafe { AXUIElement::new_system_wide() };
    unsafe { system.set_messaging_timeout(timeout) };
    if let Some(point) = at {
        return under_cursor(&system, point).context(NoWindow);
    }
    // AXFocusedApplication can return kAXErrorNoValue (-25212) even when
    // the frontmost process has a perfectly valid AXFocusedWindow. Ask that
    // application directly and check ownership again after the AX round trip.
    let expected = windows::foreground().map(|(pid, _)| pid);
    let resolve = || -> Result<CFRetained<AXUIElement>> {
        if let Some(pid) = expected {
            // SAFETY: NSWorkspace supplied a positive, non-self process ID.
            let app = unsafe { AXUIElement::new_application(pid) };
            if let Ok(window) = focused_window(&app, timeout)
                && window_pid(&window).ok() == Some(pid)
            {
                return Ok(window);
            }
        }
        let app: CFRetained<AXUIElement> = attribute(&system, "AXFocusedApplication")?;
        window_pid(&app)?;
        focused_window(&app, timeout)
    };
    let window = resolve().map_err(|_| NoWindow)?;
    let owner = window_pid(&window)?;
    let current = windows::foreground().map(|(pid, _)| pid);
    ensure!(
        expected.is_none_or(|pid| owner == pid) && current.is_none_or(|pid| owner == pid),
        "前台窗口已切换，请重新触发"
    );
    Ok(window)
}

fn window_owner(window: &AXUIElement) -> Result<i32> {
    let mut pid = 0;
    // SAFETY: The destination is local writable pid_t storage.
    ax_check(unsafe { window.pid(NonNull::from(&mut pid)) }, "应用进程")?;
    ensure!(pid > 0, "无法识别窗口进程");
    Ok(pid)
}

fn window_pid(window: &AXUIElement) -> Result<i32> {
    let pid = window_owner(window)?;
    ensure!(pid as u32 != std::process::id(), "请先选中其他应用的窗口");
    Ok(pid)
}

fn target_id(pid: i32, window: &AXUIElement) -> u64 {
    // CFHash is stable across equal AX proxies, unlike their pointer addresses.
    (pid as u64) << 32 ^ CFHash(Some(window)) as u64
}

pub fn capture(under_pointer: bool) -> Result<Target> {
    capture_target(under_pointer.then(cursor).transpose()?)
}

pub(crate) fn foreground_target() -> Result<Target> {
    capture_target(None)
}

pub fn capture_at(x: f32, y: f32) -> Result<Target> {
    capture_target(Some(CGPoint::new(x.into(), y.into())))
}

fn capture_target(at: Option<CGPoint>) -> Result<Target> {
    status()?;
    target_from_window(selected_window(at, 0.25)?)
}

fn target_from_window(window: CFRetained<AXUIElement>) -> Result<Target> {
    let pid = window_pid(&window)?;
    ensure!(
        attribute::<CFString>(&window, "AXRole")?.to_string() == "AXWindow",
        "目标不是普通窗口"
    );
    let frame = read_frame(&window)?;
    let id = target_id(pid, &window);
    let app = windows::application_id(pid)?;
    Ok(Target {
        id,
        frame,
        app,
        window,
    })
}

fn write_frame(window: &AXUIElement, frame: Rect, resize: bool) -> Result<()> {
    let point = CGPoint::new(frame.x as f64, frame.y as f64);
    let extent = CGSize::new(frame.w as f64, frame.h as f64);
    // SAFETY: AXValue copies these values synchronously with their declared types.
    let position = unsafe { AXValue::new(AXValueType::CGPoint, NonNull::from(&point).cast()) }
        .context("无法设置位置")?;
    let size = unsafe { AXValue::new(AXValueType::CGSize, NonNull::from(&extent).cast()) }
        .context("无法设置大小")?;
    // Shrink before moving, then reapply the size on the destination screen
    // because some apps constrain the first resize to the source display.
    if resize {
        set_attribute(window, "AXSize", &size)?;
    }
    set_attribute(window, "AXPosition", &position)?;
    if resize {
        set_attribute(window, "AXSize", &size)?;
    }
    Ok(())
}

pub fn place(target: &Target, frame: Rect) -> Result<()> {
    ensure!(
        [frame.x, frame.y, frame.w, frame.h]
            .into_iter()
            .all(f32::is_finite)
            && frame.w > 0.0
            && frame.h > 0.0,
        "窗口尺寸无效"
    );
    ensure!(!is_fullscreen(target), "请先退出 macOS 全屏模式");
    let window = &target.window;
    let before = read_frame(window)?;
    let resize = frame.w != before.w || frame.h != before.h;
    if let Err(error) = write_frame(window, frame, resize) {
        // A failure after a successful resize can otherwise leave a half-moved window.
        if read_frame(window).is_ok_and(|current| current != before) {
            write_frame(window, before, resize).with_context(|| {
                crate::i18n::tr("{error}，恢复原窗口也失败了")
                    .replace("{error}", crate::i18n::tr(&error.to_string()))
            })?;
        }
        return Err(error);
    }
    Ok(())
}

pub fn minimize(target: &Target) -> Result<()> {
    set_attribute(&target.window, "AXMinimized", CFBoolean::new(true))
}

pub fn fullscreen(target: &Target) -> Result<()> {
    let window = &target.window;
    let current =
        attribute::<CFBoolean>(window, "AXFullScreen").context("当前窗口不支持 macOS 原生全屏")?;
    set_attribute(window, "AXFullScreen", CFBoolean::new(!current.as_bool()))
}

fn from_appkit(frame: CGRect, primary_height: f64) -> Rect {
    Rect::new(
        frame.origin.x as f32,
        (primary_height - frame.origin.y - frame.size.height) as f32,
        frame.size.width as f32,
        frame.size.height as f32,
    )
}

fn to_appkit(frame: Rect, primary_height: f64) -> CGRect {
    CGRect::new(
        CGPoint::new(
            frame.x as f64,
            primary_height - frame.y as f64 - frame.h as f64,
        ),
        CGSize::new(frame.w as f64, frame.h as f64),
    )
}

/// The first NSScreen is the menu bar display. Its frame includes the Dock.
pub(crate) fn primary_display_bounds() -> Result<Rect> {
    let mtm = MainThreadMarker::new().context("读取显示器需要在主线程执行")?;
    let frame = NSScreen::screens(mtm)
        .firstObject()
        .context("未找到显示器")?
        .frame();
    Ok(from_appkit(frame, frame.size.height))
}

pub fn screens() -> Result<Vec<Screen>> {
    let mtm = MainThreadMarker::new().context("读取显示器需要在主线程执行")?;
    let screens = NSScreen::screens(mtm);
    let height = screens
        .firstObject()
        .context("未找到显示器")?
        .frame()
        .size
        .height;
    Ok(screens
        .to_vec()
        .into_iter()
        .map(|screen| Screen {
            bounds: from_appkit(screen.frame(), height),
            work: from_appkit(screen.visibleFrame(), height),
        })
        .collect())
}

/// Only the standalone `--preview` process has no interactive window at
/// launch. Winit asks AppKit to activate the process on launch even when
/// its first window is unfocused. Ignore that request in this process only.
pub(crate) fn prepare_preview() -> Result<()> {
    use objc2::{ClassType, MainThreadOnly, define_class, msg_send, rc::Retained};
    use objc2_app_kit::NSApplication;

    define_class!(
        // SAFETY: this is an NSApplication with no extra state. Its selector
        // has AppKit's BOOL argument and is invoked on the main thread.
        #[unsafe(super = NSApplication)]
        #[thread_kind=MainThreadOnly]
        struct XoopPreview;
        impl XoopPreview {
            #[unsafe(method(activateIgnoringOtherApps:))]
            fn activate_ignoring_other_apps(&self, _ignore: bool) {}
        }
    );
    MainThreadMarker::new().context("预览需要在主线程启动")?;
    // SAFETY: create the application singleton on the main thread, before
    // CPUI starts its event loop. AppKit retains it for the process lifetime.
    let _: Retained<NSApplication> = unsafe { msg_send![XoopPreview::class(), sharedApplication] };
    Ok(())
}

/// Window display links track the actual display. Also read its
/// preferred period for pointer sampling and the opening animation.
pub(crate) fn overlay_interval(bounds: Rect) -> Option<std::time::Duration> {
    let screens = NSScreen::screens(MainThreadMarker::new()?);
    let height = screens.firstObject()?.frame().size.height;
    let screen = (0..screens.count())
        .map(|i| screens.objectAtIndex(i))
        .find(|screen| from_appkit(screen.frame(), height) == bounds)?;
    let period = screen.minimumRefreshInterval();
    if (0.001..=1.).contains(&period) {
        return Some(std::time::Duration::from_secs_f64(period));
    }
    let hz = screen.maximumFramesPerSecond();
    (1..=1000)
        .contains(&hz)
        .then(|| std::time::Duration::from_secs_f64(1. / hz as f64))
}

pub(crate) fn reduce_motion() -> bool {
    let workspace = NSWorkspace::sharedWorkspace();
    // SAFETY: this public NSWorkspace getter returns BOOL and takes no arguments.
    unsafe { objc2::msg_send![&*workspace, accessibilityDisplayShouldReduceMotion] }
}

pub fn overlay(handle: RawWindowHandle, bounds: Rect) -> Result<()> {
    let RawWindowHandle::AppKit(raw) = handle else {
        bail!("窗口句柄不是 AppKit")
    };
    let mtm = MainThreadMarker::new().context("预览窗口需要在主线程设置")?;
    let height = NSScreen::screens(mtm)
        .firstObject()
        .context("未找到显示器")?
        .frame()
        .size
        .height;
    // SAFETY: Only called with the live CPUI overlay's NSView on its main thread.
    let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
    let window = view.window().context("预览窗口尚未挂载")?;
    // CPUI displays an unfocused macOS window with orderFront:, without
    // activating it. Keep the pointer transparent for its whole lifetime.
    window.setIgnoresMouseEvents(true);
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    window.setHasShadow(false);
    window.setOpaque(false);
    window.setHidesOnDeactivate(false);
    window.setExcludedFromWindowsMenu(true);
    window.setCollectionBehavior(
        Behavior::CanJoinAllSpaces
            | Behavior::FullScreenAuxiliary
            | Behavior::Transient
            | Behavior::IgnoresCycle,
    );
    window.setLevel(NSPopUpMenuWindowLevel);
    window.setFrame_display(to_appkit(bounds, height), false);
    Ok(())
}

fn cursor() -> Result<CGPoint> {
    let event = CGEvent::new(None).context("无法获取鼠标位置")?;
    Ok(CGEvent::location(Some(&event)))
}

// Virtual key codes from HIToolbox/Events.h. Alphabetic bindings use the
// physical ANSI layout, independent of the current text input method.
#[rustfmt::skip]
const KEY_NAMES: [&str; 128] = [
    // Each row starts at a multiple of eight in the ANSI virtual key table.
    "a", "s", "d", "f", "h", "g", "z", "x",                 // 0
    "c", "v", "", "b", "q", "w", "e", "r",                  // 8
    "y", "t", "1", "2", "3", "4", "6", "5",                 // 16
    "=", "9", "7", "-", "8", "0", "]", "o",                 // 24
    "u", "[", "i", "p", "enter", "l", "j", "'",             // 32
    "k", ";", "\\", ",", "/", "n", "m", ".",               // 40
    "tab", "space", "`", "backspace", "", "escape", "cmd", "cmd", // 48
    "shift", "", "alt", "ctrl", "shift", "alt", "ctrl", "fn",      // 56
    "f17", "numpad-decimal", "", "numpad-multiply", "", "numpad-add", "", "numpad-clear", // 64
    "", "", "", "numpad-divide", "enter", "", "numpad-subtract", "f18", // 72
    "f19", "numpad-equal", "numpad-0", "numpad-1", "numpad-2", "numpad-3", "numpad-4", "numpad-5", // 80
    "numpad-6", "numpad-7", "f20", "numpad-8", "numpad-9", "", "", "", // 88
    "f5", "f6", "f7", "f3", "f8", "f9", "", "f11",          // 96
    "", "f13", "f16", "f14", "", "f10", "", "f12",          // 104
    "", "f15", "insert", "home", "pageup", "delete", "f4", "end", // 112
    "f2", "pagedown", "f1", "left", "right", "down", "up", "", // 120
];

pub fn key_name(code: u16) -> Option<&'static str> {
    KEY_NAMES
        .get(usize::from(code))
        .copied()
        .filter(|name| !name.is_empty())
}

pub fn key_code(name: &str) -> Option<u16> {
    match name {
        "" => None,
        "cmd" => Some(55), // Use the left member for all modifier families.
        _ => KEY_NAMES
            .iter()
            .position(|&key| key == name)
            .map(|i| i as u16),
    }
}

// Some keyboards report Fn+arrow as Home/End/Page Up/Page Down. Accept
// those navigation codes only while the physical Fn key is held.
fn binding_down(key: &str, function: bool, down: impl Fn(u16) -> bool) -> bool {
    if key_code(key).is_some_and(&down) {
        return true;
    }
    match key {
        "enter" => down(76), // keypad Enter
        "left" if function => down(115),
        "right" if function => down(119),
        "up" if function => down(116),
        "down" if function => down(121),
        "backspace" if function => down(117),
        _ => false,
    }
}

fn has_modifier(trigger: &str, key: &str) -> bool {
    trigger.split('+').any(|part| part == key)
}

/// One flags snapshot per recording frame. Checking a key here must not
/// allocate a cursor event or sample mouse buttons for each modifier.
pub(crate) fn recording_keys() -> impl Fn(&str) -> bool {
    const SOURCE: CGEventSourceStateID = CGEventSourceStateID::CombinedSessionState;
    let flags = CGEventSource::flags_state(SOURCE).0;
    move |key| {
        let down = |code| CGEventSource::key_state(SOURCE, code);
        if crate::config::trigger_modifier(key).is_some() {
            return input::polled_trigger(key, flags, false, down).unwrap_or(false);
        }
        binding_down(key, false, down)
    }
}

pub fn poll(trigger: &str, keys: &[String]) -> Result<Input> {
    const SOURCE: CGEventSourceStateID = CGEventSourceStateID::CombinedSessionState;
    let down = |code| CGEventSource::key_state(SOURCE, code);
    // IOKit/hidsystem/IOLLEvent.h, device-specific left/right modifier bits.
    let flags = CGEventSource::flags_state(SOURCE).0;
    let modifier = |code, mask| down(code) || flags & mask != 0;
    let middle = CGEventSource::button_state(SOURCE, CGMouseButton::Center);
    let held = input::polled_trigger(trigger, flags, middle, down)?;
    let cursor = cursor()?;
    let mut input = Input {
        preview_only: false,
        target_id: None,
        detached: false,
        binding_index: None,
        x: cursor.x as f32,
        y: cursor.y as f32,
        trigger: held,
        left: CGEventSource::button_state(SOURCE, CGMouseButton::Left),
        shift: (!has_modifier(trigger, "left-shift") && modifier(56, 0x02))
            || (!has_modifier(trigger, "right-shift") && modifier(60, 0x04)),
        middle,
        touch: None,
        keys: Vec::new(),
    };
    if held {
        let function = has_modifier(trigger, "fn") || down(63);
        input.keys.extend(
            keys.iter()
                .filter(|key| binding_down(key, function, down))
                .cloned(),
        );
    }
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_at_display_corner_reaches_the_appkit_bottom_edge() {
        let screen = CGRect::new(CGPoint::new(0., 0.), CGSize::new(1718., 1232.));
        let bounds = from_appkit(screen, screen.size.height);
        let corner = Rect::new(bounds.w - 117., bounds.h - 61., 117., 61.);
        let native = to_appkit(corner, screen.size.height);
        assert_eq!(native.origin.x + native.size.width, screen.size.width);
        assert_eq!(native.origin.y, 0.);
    }

    #[test]
    fn screen_coordinates_round_trip_above_and_left_of_primary() {
        let frame = Rect::new(-1440., -900., 1440., 875.);
        let native = to_appkit(frame, 1080.);
        assert_eq!(native.origin.y, 1105.);
        assert_eq!(from_appkit(native, 1080.), frame);
    }

    #[test]
    fn translated_navigation_keys_only_match_with_fn() {
        for (key, code) in [
            ("left", 115),
            ("right", 119),
            ("up", 116),
            ("down", 121),
            ("backspace", 117),
        ] {
            let down = |pressed| pressed == code;
            assert!(binding_down(key, true, down));
            assert!(!binding_down(key, false, down));
            assert!(binding_down(key, true, |pressed| Some(pressed) == key_code(key)));
        }
        assert!(binding_down("enter", false, |pressed| pressed == 76));
    }

    #[test]
    fn keycodes_cover_all_supported_bindings_without_aliasing() {
        let mut keys: Vec<_> = ('a'..='z')
            .chain('0'..='9')
            .map(|c| c.to_string())
            .collect();
        keys.extend(
            [
                "up",
                "down",
                "left",
                "right",
                "space",
                "enter",
                "escape",
                "backspace",
                "tab",
            ]
            .map(str::to_owned),
        );
        let unique: std::collections::HashSet<_> =
            keys.iter().map(|key| key_code(key).unwrap()).collect();
        assert_eq!(unique.len(), keys.len());
        assert_eq!(key_code("left"), Some(123));
        assert_eq!(key_code(""), None);
        for code in 0..128 {
            if let Some(key) = key_name(code) {
                assert_eq!(key_code(key).and_then(key_name), Some(key));
            }
        }
        for f in 1..=20 {
            assert!(key_code(&format!("f{f}")).is_some());
        }
        assert_eq!(key_name(76), Some("enter"));
        assert_eq!(key_name(42), Some("\\"));
        assert_eq!(key_name(90), Some("f20"));
        assert_eq!(key_name(91), Some("numpad-8"));
        assert_eq!(key_name(0xffff), None);
    }
}

pub(crate) mod refresh {
    use crate::layout::Rect;
    // AppKit screens and CPUI placement are both in logical points.
    pub(crate) fn scale(_: Rect) -> f32 {
        1.
    }
}
pub(crate) fn desktop_pointer() -> Option<(i32, i32, bool, bool, bool)> {
    let point = cursor().ok()?;
    let button =
        |which| CGEventSource::button_state(CGEventSourceStateID::CombinedSessionState, which);
    Some((
        point.x.round() as i32,
        point.y.round() as i32,
        button(CGMouseButton::Left),
        button(CGMouseButton::Right),
        button(CGMouseButton::Center),
    ))
}
