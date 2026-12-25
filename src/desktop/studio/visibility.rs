//! Keep native visibility and CPUI's queued window commands in sync from
//! the start of the countdown through the last capture or recording frame.
use super::{AppControl, Result, Studio, Window, capture, ensure};
use crate::platform::{self, Tray};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute},
    UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, SW_HIDE, SW_SHOWNOACTIVATE, SetWindowDisplayAffinity, ShowWindow,
        WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    },
};

/// Only touch the registered settings window, never the tray's login helper.
struct Native {
    hwnd: HWND,
    disabled_transitions: bool,
    affinity: Option<u32>,
}

impl Native {
    fn protect(hwnd: HWND) -> Self {
        // MAIN normally uses system transitions and WDA_NONE. The DWM flag
        // is write-only and GetWindowDisplayAffinity can fail on non-layered
        // windows even when setting an affinity works.
        let disabled_transitions = set_transitions(hwnd, 1);
        let mut previous = WDA_NONE;
        if unsafe { GetWindowDisplayAffinity(hwnd, &mut previous) } == 0 {
            previous = WDA_NONE;
        }
        let affinity = (previous != WDA_EXCLUDEFROMCAPTURE && capture::exclude_overlay(hwnd))
            .then_some(previous);
        Self {
            hwnd,
            disabled_transitions,
            affinity,
        }
    }
}

fn set_transitions(hwnd: HWND, value: i32) -> bool {
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED as _,
            (&raw const value).cast(),
            size_of::<i32>() as _,
        ) == 0
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        if self.hwnd != platform::settings_hwnd() {
            return;
        }
        if let Some(value) = self.affinity {
            unsafe { SetWindowDisplayAffinity(self.hwnd, value) };
        }
        if self.disabled_transitions {
            set_transitions(self.hwnd, 0);
        }
    }
}

pub(super) struct SettingsHold {
    restore: bool,
    native: Option<Native>,
}

impl SettingsHold {
    fn begin(app: &AppControl<'_>, hwnd: HWND) -> Self {
        // The native tray can already have hidden MAIN while CPUI still thinks
        // it visible. Before the first frame CPUI is the only source of truth.
        let restore = if hwnd.is_null() {
            app.is_window_visible(Window::MAIN) && !app.is_window_minimized(Window::MAIN)
        } else {
            platform::visible(hwnd)
        };
        Tray::set_capture_active(true);
        Self {
            restore,
            native: None,
        }
    }

    fn hide(&mut self, app: &mut AppControl<'_>, hwnd: HWND) {
        if !hwnd.is_null() && platform::visible(hwnd) {
            if self.native.as_ref().is_none_or(|n| n.hwnd != hwnd) {
                self.native = Some(Native::protect(hwnd));
            }
            unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
        app.hide_window(Window::MAIN);
    }
}

impl Drop for SettingsHold {
    fn drop(&mut self) {
        self.native.take();
        Tray::set_capture_active(false);
    }
}

impl Studio {
    pub(super) fn hide_for_capture(&mut self, app: &mut AppControl<'_>) -> Result<bool> {
        if !self.hide_settings && self.settings_hold.is_none() {
            return Ok(false);
        }
        let hwnd = platform::settings_hwnd();
        let hold = self
            .settings_hold
            .get_or_insert_with(|| SettingsHold::begin(app, hwnd));
        hold.hide(app, hwnd);
        ensure!(
            hwnd.is_null() || !platform::visible(hwnd),
            "无法读取屏幕画面"
        );
        // Even a tray-only instance must process pending MAIN commands first.
        Ok(true)
    }

    /// Run once after draining all actions. A second F1 can arrive during the
    /// same update that closes the previous board. Carry the original state
    /// across that boundary instead of queuing an intervening show.
    pub(in crate::desktop) fn finish_capture_update(&mut self, app: &mut AppControl<'_>) {
        if !self.busy() && self.delayed.is_none() && self.recording.is_none() {
            self.restore_settings_if_needed(app);
        } else if let Some(hold) = &mut self.settings_hold {
            hold.hide(app, platform::settings_hwnd());
        }
    }

    pub(super) fn restore_settings_if_needed(&mut self, app: &mut AppControl<'_>) {
        let Some(hold) = self.settings_hold.take() else {
            return;
        };
        let restore = hold.restore;
        drop(hold);
        if restore {
            // If setup failed in this very update CPUI still sees a visible
            // MAIN and won't call its platform show implementation.
            let hwnd = platform::settings_hwnd();
            if app.is_window_visible(Window::MAIN) && !hwnd.is_null() && !platform::visible(hwnd) {
                unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
            }
            app.show_window(Window::MAIN);
        }
    }
}

/// Read only after CPUI has applied the hide and the desktop has composed.
/// A hidden login instance legitimately has no registered MAIN HWND.
pub(super) fn read_hidden<T>(
    hidden: bool,
    rack_closed: bool,
    read: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if !hidden && !rack_closed {
        return read();
    }
    let check = || -> Result<()> {
        if !hidden {
            return Ok(());
        }
        let hwnd = platform::settings_hwnd();
        ensure!(
            hwnd.is_null() || !platform::visible(hwnd),
            "无法读取屏幕画面"
        );
        Ok(())
    };
    unsafe { DwmFlush() };
    check()?;
    capture::discard_pending_frames();
    let frame = read()?;
    check()?;
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::{Win32::UI::WindowsAndMessaging::*, w};

    #[test]
    fn native_hide_precedes_queued_cpui_commands_and_does_not_restore_tray_only() {
        // Keep this test independent of the process-wide settings registry.
        struct TestWindow(HWND);
        impl Drop for TestWindow {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }
        let win = TestWindow(unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                null(),
                WS_POPUP,
                -32000,
                -32000,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        });
        assert!(!win.0.is_null());
        cpui::doctest::update(|app| {
            {
                let mut hold = SettingsHold::begin(app, win.0);
                assert!(!hold.restore);
                hold.hide(app, win.0);
                assert!(!hold.restore);
            }
            assert!(!Tray::capture_active());
            unsafe { ShowWindow(win.0, SW_SHOWNOACTIVATE) };
            let mut hold = SettingsHold::begin(app, win.0);
            assert!(hold.restore && Tray::capture_active());
            for _ in 0..2 {
                unsafe { ShowWindow(win.0, SW_SHOWNOACTIVATE) };
                assert!(platform::visible(win.0));
                hold.hide(app, win.0);
                assert!(app.is_window_visible(Window::MAIN));
                assert!(!platform::visible(win.0));
                hold.hide(app, win.0);
                assert!(hold.restore);
            }
            drop(hold);
            assert!(!Tray::capture_active());
        });
    }

    #[test]
    fn another_capture_in_the_same_update_keeps_original_visibility() {
        cpui::doctest::update(|app| {
            let mut studio = Studio {
                hide_settings: true,
                settings_hold: Some(SettingsHold::begin(app, null_mut())),
                ..Default::default()
            };
            // A disabled or missing setting on the next action must not release
            // a live capture's hold. Clearing the tools should always release it.
            studio.hide_settings = false;
            studio.delayed = Some((
                std::time::Instant::now(),
                super::super::Delayed::Capture(crate::desktop::Action::Capture),
            ));
            studio.finish_capture_update(app);
            assert!(studio.settings_hold.as_ref().unwrap().restore);
            assert!(Tray::capture_active());
            studio.clear(app);
            assert!(studio.settings_hold.is_none() && !Tray::capture_active());
        });
    }
}
