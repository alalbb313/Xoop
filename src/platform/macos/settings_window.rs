//! AppKit owns the settings window on the same thread that runs our event
//! tap. Calling back into it through Accessibility can block that thread.
use super::*;
use objc2::{MainThreadOnly, rc::Retained};
use objc2_app_kit::{NSApplication, NSNormalWindowLevel, NSWindow, NSWindowStyleMask};
use raw_window_handle::HasWindowHandle;
use std::cell::RefCell;

thread_local! {
    // Opaque identity only. Compare against a live AppKit window on the
    // main thread. A board can be closed between two event tap callbacks.
    static RECORDER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    // Only the main settings client may register. Popups, wheel and preview
    // windows must never become targets just because they share our PID.
    static SETTINGS: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
}

pub(crate) fn set_recording_handle(handle: Option<usize>) {
    RECORDER.set(handle);
}

pub(super) fn recorder_hit(at: Option<CGPoint>) -> Option<usize> {
    let handle = RECORDER.get()?;
    let mtm = MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(mtm);
    let window = match at {
        Some(point) => app.windowWithWindowNumber(window_at(point, primary_height(mtm)?, mtm))?,
        None if app.isActive() => app.keyWindow()?,
        None => return None,
    };
    if (&*window as *const NSWindow as usize) != handle
        || !window.isVisible()
        || window.isMiniaturized()
        || window.attachedSheet().is_some()
    {
        return None;
    }
    usize::try_from(window.windowNumber())
        .ok()
        .filter(|n| *n != 0)
}

pub fn register_settings_window(handle: &impl HasWindowHandle) -> Result<()> {
    MainThreadMarker::new().context("读取显示器需要在主线程执行")?;
    let handle = handle
        .window_handle()
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
        bail!("需要 AppKit");
    };
    // SAFETY: the handle borrows CPUI's live content view on the main thread.
    let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
    let window = view.window().context("未找到设置窗口")?;
    ensure!(
        window.level() == NSNormalWindowLevel
            && window.styleMask().contains(NSWindowStyleMask::Titled)
            && !window.isSheet(),
        "目标不是普通窗口"
    );
    SETTINGS.replace(Some(window));
    Ok(())
}

pub fn unregister_settings_window() {
    SETTINGS.take();
}

pub(crate) fn focused_settings_number() -> Option<usize> {
    settings_hit(None)?;
    SETTINGS.with_borrow(|slot| usize::try_from(slot.as_ref()?.windowNumber()).ok())
}

fn primary_height(mtm: MainThreadMarker) -> Option<f64> {
    Some(NSScreen::screens(mtm).firstObject()?.frame().size.height)
}

fn window_at(point: CGPoint, height: f64, mtm: MainThreadMarker) -> isize {
    // The global mouse position uses Quartz's top-left origin, while AppKit's
    // hit test uses the bottom left of the primary screen, even on other screens.
    NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
        CGPoint::new(point.x, height - point.y),
        0,
        mtm,
    )
}

pub(super) fn owns_hit(at: Option<CGPoint>) -> bool {
    if SETTINGS.with_borrow(Option::is_none) {
        return false;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    match at {
        None => app.isActive() && !app.isHidden(),
        Some(point) => primary_height(mtm).is_some_and(|height| {
            let id = window_at(point, height, mtm);
            id > 0 && app.windowWithWindowNumber(id).is_some()
        }),
    }
}

fn available(window: &NSWindow) -> bool {
    window.isVisible()
        && !NSApplication::sharedApplication(window.mtm()).isHidden()
        && !window.isMiniaturized()
        && window.isOnActiveSpace()
        && !window.ignoresMouseEvents()
        && window.attachedSheet().is_none()
}

fn selected(
    at: Option<CGPoint>,
    frame: Rect,
    number: isize,
    top: impl FnOnce(CGPoint) -> isize,
    is_focused: impl FnOnce() -> bool,
) -> bool {
    number > 0
        && match at {
            // A rectangle match alone would steal clicks from a covering app.
            Some(p) => frame.contains(p.x as f32, p.y as f32) && top(p) == number,
            None => is_focused(),
        }
}

// AppKit only supplies the information needed for wheel preview.
// A settings window can never be a placement target.
pub(super) struct SettingsHit {
    pub(super) fullscreen: bool,
}

pub(super) fn settings_hit(at: Option<CGPoint>) -> Option<SettingsHit> {
    let window = SETTINGS.with_borrow(Clone::clone)?;
    let mtm = window.mtm();
    if !available(&window) {
        return None;
    }
    let height = primary_height(mtm)?;
    let frame = from_appkit(window.frame(), height);
    let number = window.windowNumber();
    if !selected(
        at,
        frame,
        number,
        |p| window_at(p, height, mtm),
        || NSApplication::sharedApplication(mtm).isActive() && window.isKeyWindow(),
    ) {
        return None;
    }
    Some(SettingsHit {
        fullscreen: window.styleMask().contains(NSWindowStyleMask::FullScreen),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_requires_the_topmost_settings_window_even_if_settings_has_focus() {
        let frame = Rect::new(-1440., -900., 800., 600.);
        let point = Some(CGPoint::new(-1200., -740.));
        assert!(selected(point, frame, 7, |_| 7, || false));
        assert!(!selected(point, frame, 7, |_| 8, || true));
        assert!(!selected(point, frame, 0, |_| 0, || true));
        assert!(!selected(
            Some(CGPoint::default()),
            frame,
            7,
            |_| 7,
            || true
        ));
    }

    #[test]
    fn focused_mode_never_uses_pointer_location() {
        let frame = Rect::new(0., 0., 800., 600.);
        assert!(selected(None, frame, 7, |_| unreachable!(), || true));
        assert!(!selected(None, frame, 7, |_| unreachable!(), || false));
        assert!(!selected(None, frame, -1, |_| unreachable!(), || true));
    }
}
