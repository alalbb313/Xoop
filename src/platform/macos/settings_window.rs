//! AppKit owns the settings window on the same thread that runs our event
//! tap. Calling back into it through Accessibility can block that thread.
use super::*;
use objc2::{MainThreadOnly, rc::Retained};
use objc2_app_kit::{NSApplication, NSNormalWindowLevel, NSWindow, NSWindowStyleMask};
use raw_window_handle::HasWindowHandle;
use std::cell::RefCell;

thread_local! {
    // Only the main settings client may register. Popups, wheel and preview
    // windows must never become targets just because they share our PID.
    static SETTINGS: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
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

pub(super) fn settings_target(at: Option<CGPoint>) -> Option<Target> {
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
    let number = u32::try_from(number).ok()?;
    Some(Target {
        id: (u64::from(std::process::id()) << 32) | u64::from(number),
        frame,
        app: "app.loop.gpui".into(),
        window: TargetWindow::Settings(SettingsWindow { window, number }),
    })
}

pub(super) struct SettingsWindow {
    window: Retained<NSWindow>,
    number: u32,
}

impl SettingsWindow {
    // Revalidate the retained window before a delayed trigger, resize
    // animation or restore can write to a closed/replaced settings window.
    pub(super) fn number(&self) -> Result<u32> {
        ensure!(
            SETTINGS.with_borrow(|registered| registered
                .as_ref()
                .is_some_and(|w| std::ptr::eq(&**w, &*self.window)))
                && self.window.windowNumber() == self.number as isize,
            "目标窗口已失效"
        );
        Ok(self.number)
    }

    pub(super) fn frame(&self) -> Result<Rect> {
        self.number()?;
        let height = primary_height(self.window.mtm()).context("未找到显示器")?;
        Ok(from_appkit(self.window.frame(), height))
    }

    pub(super) fn is_fullscreen(&self) -> bool {
        self.window
            .styleMask()
            .contains(NSWindowStyleMask::FullScreen)
    }

    fn minimum(&self) -> CGSize {
        // Winit sets the minimum content size. Convert it to the outer
        // frame with the native style (including CPUI's integrated title bar).
        self.window
            .frameRectForContentRect(CGRect::new(
                CGPoint::default(),
                self.window.contentMinSize(),
            ))
            .size
    }

    pub(super) fn fit_frame(&self, frame: Rect, work: Rect) -> Rect {
        let min = self.minimum();
        super::super::fit_minimum(frame, work, min.width as f32, min.height as f32)
    }

    pub(super) fn place(&self, mut frame: Rect) -> Result<()> {
        self.number()?;
        ensure!(available(&self.window), "目标窗口已失效");
        let height = primary_height(self.window.mtm()).context("未找到显示器")?;
        let min = self.minimum();
        // Sessions normally fit their preview first. A direct placement (e.g.
        // a restore) can still need clamping on a different display.
        if f64::from(frame.w) < min.width || f64::from(frame.h) < min.height {
            let (x, y) = frame.center();
            let screens = screens()?;
            let screen = screens
                .iter()
                .find(|s| s.bounds.contains(x, y))
                .or_else(|| screens.first())
                .context("未找到显示器")?;
            frame = self.fit_frame(frame, screen.work);
        }
        self.window
            .setFrame_display(to_appkit(frame, height), false);
        Ok(())
    }

    pub(super) fn minimize(&self) -> Result<()> {
        self.number()?;
        self.window.miniaturize(None);
        Ok(())
    }

    pub(super) fn fullscreen(&self) -> Result<()> {
        self.number()?;
        self.window.toggleFullScreen(None);
        Ok(())
    }

    pub(super) fn hide(&self) -> Result<()> {
        self.number()?;
        NSApplication::sharedApplication(self.window.mtm()).hide(None);
        Ok(())
    }

    pub(super) fn focus(&self) -> Result<()> {
        self.number()?;
        let app = NSApplication::sharedApplication(self.window.mtm());
        if app.isHidden() {
            app.unhideWithoutActivation();
        }
        if self.window.isMiniaturized() {
            self.window.deminiaturize(None);
        }
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        self.window.makeKeyAndOrderFront(None);
        Ok(())
    }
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
