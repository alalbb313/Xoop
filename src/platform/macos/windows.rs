use super::*;
use crate::layout::Action;
use objc2::{AnyThread, rc::Retained};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSHapticFeedbackManager,
    NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime, NSHapticFeedbackPerformer,
    NSRunningApplication, NSWorkspace,
};
use objc2_core_foundation::{CFArray, CFEqual, Type};
use objc2_core_graphics::{CGWarpMouseCursorPosition, CGWindowListCreate, CGWindowListOption};
use objc2_foundation::{NSString, NSUserDefaults};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

fn running_app(pid: i32) -> Result<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid).context("目标应用已退出")
}

fn identifier(app: &NSRunningApplication) -> Option<String> {
    app.bundleIdentifier()
        .or_else(|| app.localizedName())
        .map(|value| value.to_string())
}

pub(super) fn application_id(pid: i32) -> Result<String> {
    identifier(&*running_app(pid)?).context("无法识别应用")
}

pub(super) fn foreground() -> Option<(i32, String)> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = app.processIdentifier();
    if pid <= 0 || pid as u32 == std::process::id() {
        return None;
    }
    Some((pid, identifier(&app)?))
}

fn regular_apps() -> impl Iterator<Item = Retained<NSRunningApplication>> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .to_vec()
        .into_iter()
        .filter(|app| {
            app.activationPolicy() == NSApplicationActivationPolicy::Regular
                && app.processIdentifier() > 0
                && app.processIdentifier() as u32 != std::process::id()
        })
}

pub fn apps() -> Result<Vec<String>> {
    let mut list = regular_apps()
        .filter_map(|app| identifier(&app))
        .collect::<Vec<_>>();
    list.sort_unstable();
    list.dedup();
    Ok(list)
}

pub fn current_frame(t: &Target) -> Result<Rect> {
    read_frame(&t.window)
}

pub fn is_fullscreen(t: &Target) -> bool {
    attribute::<CFBoolean>(&t.window, "AXFullScreen").is_ok_and(|value| value.as_bool())
}

pub fn focus(t: &Target) -> Result<()> {
    let window = &t.window;
    let app = running_app(window_pid(window)?)?;
    if app.isHidden() {
        app.unhide();
    }
    if attribute::<CFBoolean>(window, "AXMinimized").is_ok_and(|v| v.as_bool()) {
        set_attribute(window, "AXMinimized", CFBoolean::new(false))?;
    }
    // AXRaise targets the exact captured window; activating the app alone
    // would select whichever of its windows was active most recently.
    let _ = set_attribute(window, "AXMain", CFBoolean::new(true));
    app.activateWithOptions(NSApplicationActivationOptions::empty());
    // SAFETY: AXRaise is a no-argument action on this retained AXWindow.
    ax_check(
        unsafe { window.perform_action(&CFString::from_str("AXRaise")) },
        "AXRaise",
    )
}

pub fn system_window_manager_available() -> bool {
    objc2::available!(macos = 15.0)
}

fn window_manager_defaults<T>(f: impl FnOnce(&NSUserDefaults) -> T) -> Option<T> {
    thread_local! {
        static DEFAULTS: Option<Retained<NSUserDefaults>> = NSUserDefaults::initWithSuiteName(
            NSUserDefaults::alloc(),
            Some(&NSString::from_str("com.apple.WindowManager")),
        );
    }
    DEFAULTS.with(|defaults| defaults.as_deref().map(f))
}

fn tiled_spacing(enabled: bool, spacing: Option<f64>) -> f32 {
    if !enabled {
        return 0.;
    }
    spacing
        .filter(|v| v.is_finite() && *v >= 0.)
        .unwrap_or(8.)
        .min(256.) as f32
}

pub fn system_window_padding() -> f32 {
    window_manager_defaults(|defaults| {
        let enabled = defaults.boolForKey(&NSString::from_str("EnableTiledWindowMargins"));
        let key = NSString::from_str("TiledWindowSpacing");
        tiled_spacing(
            enabled,
            defaults
                .objectForKey(&key)
                .map(|_| defaults.doubleForKey(&key)),
        )
    })
    .unwrap_or_default()
}

pub fn system_window_animations() -> bool {
    window_manager_defaults(|defaults| {
        !defaults.boolForKey(&NSString::from_str("DisableTilingAnimations"))
    })
    .unwrap_or(true)
}

// Match AppKit action identifiers, which are independent of menu localization.
// Restore and Undo have different semantics. Only the former uses Untile.
fn tile_command(action: Action) -> Option<&'static str> {
    use Action::*;
    Some(match action {
        Maximize => "_zoomFill:",
        Center => "_zoomCenter:",
        Left => "_zoomLeft:",
        Right => "_zoomRight:",
        Top => "_zoomTop:",
        Bottom => "_zoomBottom:",
        NW => "_zoomTopLeft:",
        NE => "_zoomTopRight:",
        SW => "_zoomBottomLeft:",
        SE => "_zoomBottomRight:",
        Initial => "_zoomUntile:",
        _ => return None,
    })
}

fn same_focused_window(app: &AXUIElement, window: &AXUIElement, pid: i32) -> bool {
    // A frontmost process may own many windows, including modal sheets. Never
    // use AXMainWindow as a substitute for the focused window for a menu press.
    attribute::<AXUIElement>(app, "AXFocusedWindow").is_ok_and(|focused| {
        CFEqual(Some(&focused), Some(window))
            && foreground().is_some_and(|(active, _)| active == pid)
    })
}

fn menu_children(parent: &AXUIElement, deadline: Instant) -> Vec<CFRetained<AXUIElement>> {
    if Instant::now() >= deadline {
        return Vec::new();
    }
    // SAFETY: Bound each remote query independently, including submenu items.
    unsafe { parent.set_messaging_timeout(0.05) };
    let Ok(items) = attribute::<CFArray>(parent, "AXChildren") else {
        return Vec::new();
    };
    (0..items.count().min(256))
        .filter_map(|index| {
            // SAFETY: AXChildren is an array of CF objects. Check each element
            // and take our own retain before releasing its owning array.
            let child = unsafe { items.value_at_index(index).cast::<CFType>().as_ref() }?;
            child.downcast_ref::<AXUIElement>().map(Type::retain)
        })
        .collect()
}

fn find_tile_item(
    app: &AXUIElement,
    command: &str,
    direct: bool,
) -> Option<CFRetained<AXUIElement>> {
    // AppKit places fill/center directly in Window, with the other actions
    // in the nested Move & Resize menu. Stop promptly on slow or custom menus.
    let deadline = Instant::now() + Duration::from_millis(180);
    let menu_bar = attribute::<AXUIElement>(app, "AXMenuBar").ok()?;
    let matches = |item: &CFRetained<AXUIElement>| {
        if Instant::now() >= deadline {
            return false;
        }
        // SAFETY: As above, never let a remote menu block this thread indefinitely.
        unsafe { item.set_messaging_timeout(0.05) };
        attribute::<CFString>(item, "AXIdentifier").is_ok_and(|id| id.to_string() == command)
    };
    for root in menu_children(&menu_bar, deadline).into_iter().rev() {
        let Some(menu) = menu_children(&root, deadline).into_iter().next() else {
            continue;
        };
        let items = menu_children(&menu, deadline);
        if direct {
            if let Some(item) = items.into_iter().find(matches) {
                return Some(item);
            }
        } else {
            for item in items {
                if let Some(submenu) = menu_children(&item, deadline).first()
                    && let Some(item) = menu_children(submenu, deadline).into_iter().find(matches)
                {
                    return Some(item);
                }
            }
        }
    }
    None
}

pub fn try_system_resize(target: &Target, action: Action, screen: Rect) -> bool {
    let Some(command) = tile_command(action) else {
        return false;
    };
    let window = &target.window;
    let Ok(pid) = window_pid(window) else {
        return false;
    };
    if !foreground().is_some_and(|(active, _)| active == pid) {
        return false;
    }
    // SAFETY: The captured AXWindow supplied a positive, non-self process ID.
    let app = unsafe { AXUIElement::new_application(pid) };
    unsafe { app.set_messaging_timeout(0.05) };
    if !same_focused_window(&app, window, pid) || is_fullscreen(target) {
        return false;
    }
    let direct = matches!(action, Action::Maximize | Action::Center);
    let Some(item) = find_tile_item(&app, command, direct) else {
        return false;
    };
    if window_pid(&item).ok() != Some(pid)
        || !attribute::<CFString>(&item, "AXRole").is_ok_and(|r| r.to_string() == "AXMenuItem")
        || !attribute::<CFBoolean>(&item, "AXEnabled").is_ok_and(|v| v.as_bool())
        || !current_frame(target).is_ok_and(|frame| {
            let (x, y) = frame.center();
            screen.contains(x, y)
        })
        || !same_focused_window(&app, window, pid)
    {
        return false;
    }
    // SAFETY: AXPress takes no arguments and the enabled menu item, owner and
    // focused AXWindow were verified after traversing the application's menus.
    unsafe { item.perform_action(&CFString::from_str("AXPress")) == AXError::Success }
}

pub fn hide(t: &Target) -> Result<()> {
    let window = &t.window;
    ensure!(running_app(window_pid(window)?)?.hide(), "无法隐藏当前应用");
    Ok(())
}

pub fn haptic() {
    NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
        NSHapticFeedbackPattern::Alignment,
        NSHapticFeedbackPerformanceTime::Now,
    );
}

pub fn move_pointer(x: f32, y: f32) {
    if x.is_finite() && y.is_finite() {
        CGWarpMouseCursorPosition(CGPoint::new(x as f64, y as f64));
    }
}

impl Target {
    pub fn window_id(&self) -> Result<u32> {
        window_number(&self.window)
    }
}

fn window_number(window: &AXUIElement) -> Result<u32> {
    // Resolve the AX-to-Quartz bridge lazily. Its absence must not prevent
    // regular resizing on a different version of macOS.
    type GetWindow = unsafe extern "C" fn(&AXUIElement, *mut u32) -> AXError;
    static GET: OnceLock<Option<GetWindow>> = OnceLock::new();
    let get = GET
        .get_or_init(|| {
            unsafe extern "C" {
                fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
            }
            // SAFETY: RTLD_DEFAULT on Darwin is (void*)-2. Only cast this
            // symbol, whose native signature accepts AXUIElementRef, CGWindowID*.
            let symbol = unsafe { dlsym((-2isize) as *mut _, c"_AXUIElementGetWindow".as_ptr()) };
            if symbol.is_null() {
                None
            } else {
                Some(unsafe { std::mem::transmute::<*mut c_void, GetWindow>(symbol) })
            }
        })
        .context("此系统无法读取窗口编号")?;
    let mut id = 0;
    // SAFETY: The AX proxy and the output are valid for the entire call.
    ax_check(unsafe { get(window, &mut id) }, "窗口编号")?;
    ensure!(id != 0, "窗口编号无效");
    Ok(id)
}

// Only query the single process below the recorder. Never pick an arbitrary
// focused window when that process owns several overlapping documents.
pub(super) fn recording_target(pid: i32, id: u32, timeout: f32) -> Result<CFRetained<AXUIElement>> {
    ensure!(pid > 0 && pid as u32 != std::process::id(), NoWindow);
    // SAFETY: Quartz supplied a live external PID. The array owns its
    // elements until we retain the matching AX window.
    let app = unsafe { AXUIElement::new_application(pid) };
    unsafe { app.set_messaging_timeout(timeout) };
    let windows = attribute::<CFArray>(&app, "AXWindows")?;
    for i in 0..windows.count() {
        let Some(value) = (unsafe { windows.value_at_index(i).cast::<CFType>().as_ref() }) else {
            continue;
        };
        if let Some(window) = value.downcast_ref::<AXUIElement>()
            && window_number(window).ok() == Some(id)
            && window_pid(window).ok() == Some(pid)
        {
            unsafe { window.set_messaging_timeout(timeout) };
            return Ok(window.retain());
        }
    }
    Err(NoWindow.into())
}

/// Keep Quartz stacking order, exclude hidden/minimized/off-Space windows and
/// avoid requesting titles, screenshots or the screen recording permission.
pub fn windows() -> Result<Vec<Target>> {
    status()?;
    let ids = CGWindowListCreate(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )
    .context("无法读取屏幕上的窗口")?;
    let mut stacking = HashMap::new();
    for index in 0..ids.count() {
        // SAFETY: CGWindowListCreate stores window numbers in pointer-sized
        // slots. This array does not contain CFNumber objects.
        let id = unsafe { ids.value_at_index(index) } as usize as u32;
        stacking.insert(id, index);
    }
    let mut result = Vec::new();
    for app in regular_apps().filter(|app| !app.isHidden()) {
        // SAFETY: A valid, non-self process ID from NSWorkspace.
        let element = unsafe { AXUIElement::new_application(app.processIdentifier()) };
        unsafe { element.set_messaging_timeout(0.08) };
        let Ok(list) = attribute::<CFArray>(&element, "AXWindows") else {
            continue;
        };
        for index in 0..list.count() {
            // SAFETY: AXWindows returns an array of retained CF objects.
            // Check the concrete type before taking a separate retain.
            let Some(obj) = (unsafe { list.value_at_index(index).cast::<CFType>().as_ref() })
            else {
                continue;
            };
            let Some(window) = obj.downcast_ref::<AXUIElement>() else {
                continue;
            };
            if !attribute::<CFString>(window, "AXSubrole")
                .is_ok_and(|s| s.to_string() == "AXStandardWindow")
            {
                continue;
            }
            let Ok(target) = target_from_window(window.retain()) else {
                continue;
            };
            let Ok(id) = target.window_id() else { continue };
            if let Some(order) = stacking.remove(&id) {
                result.push((order, target));
            }
        }
    }
    result.sort_unstable_by_key(|(index, _)| *index);
    Ok(result.into_iter().map(|(_, window)| window).collect())
}

#[cfg(test)]
mod tests {
    use super::{tile_command, tiled_spacing};
    use crate::layout::Action::*;

    #[test]
    fn tile_identifiers_only_cover_same_display_system_actions() {
        for (action, command) in [
            (Maximize, "_zoomFill:"),
            (Center, "_zoomCenter:"),
            (Left, "_zoomLeft:"),
            (Right, "_zoomRight:"),
            (Top, "_zoomTop:"),
            (Bottom, "_zoomBottom:"),
            (NW, "_zoomTopLeft:"),
            (NE, "_zoomTopRight:"),
            (SW, "_zoomBottomLeft:"),
            (SE, "_zoomBottomRight:"),
            (Initial, "_zoomUntile:"),
        ] {
            assert_eq!(tile_command(action), Some(command));
        }
        for action in [
            Undo, Next, Prev, MacCenter, LeftThird, Custom, Stash, Hide, Fullscreen,
        ] {
            assert_eq!(tile_command(action), None);
        }
    }

    #[test]
    fn system_padding_distinguishes_a_missing_value_from_an_explicit_zero() {
        assert_eq!(tiled_spacing(false, Some(12.)), 0.);
        assert_eq!(tiled_spacing(true, None), 8.);
        assert_eq!(tiled_spacing(true, Some(0.)), 0.);
        assert_eq!(tiled_spacing(true, Some(18.5)), 18.5);
        assert_eq!(tiled_spacing(true, Some(f64::NAN)), 8.);
    }
}
