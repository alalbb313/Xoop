//! CPUI applies hide/show after update. Snapshot waits for the hidden frame.
use super::{AppControl, Result, Studio, Window};

pub(super) struct SettingsHold {
    restore: bool,
}

impl Studio {
    pub(in crate::desktop) fn holds_settings(&self) -> bool {
        self.settings_hold.is_some()
    }

    pub(super) fn hide_for_capture(&mut self, app: &mut AppControl<'_>) -> Result<bool> {
        if !self.hide_settings && self.settings_hold.is_none() {
            return Ok(false);
        }
        self.settings_hold.get_or_insert_with(|| SettingsHold {
            restore: app.is_window_visible(Window::MAIN) && !app.is_window_minimized(Window::MAIN),
        });
        if app.is_window_visible(Window::MAIN) && !app.is_window_minimized(Window::MAIN) {
            app.hide_window(Window::MAIN);
        }
        Ok(true)
    }

    pub(in crate::desktop) fn finish_capture_update(&mut self, app: &mut AppControl<'_>) {
        if !self.busy() && self.delayed.is_none() && self.recording.is_none() {
            self.restore_settings_if_needed(app);
        } else if self.holds_settings()
            && app.is_window_visible(Window::MAIN)
            && !app.is_window_minimized(Window::MAIN)
        {
            app.hide_window(Window::MAIN);
        }
    }

    pub(super) fn restore_settings_if_needed(&mut self, app: &mut AppControl<'_>) {
        if self.settings_hold.take().is_some_and(|hold| hold.restore) {
            app.show_window(Window::MAIN);
        }
    }
}

pub(super) fn read_hidden<T>(
    hidden: bool,
    rack_closed: bool,
    read: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if hidden || rack_closed {
        // Only the capture worker waits for the desktop compositor.
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    read()
}
