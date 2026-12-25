//! Button and Ctrl tap share one state. This is the annotation host's
//! anchor mode, independent of the artboard lock and divider handles.
use super::*;

#[derive(Default)]
pub(super) struct AnchorMode {
    enabled: bool,
    down: bool,
    pending: bool,
}

impl AnchorMode {
    pub(super) fn toggle(&mut self) {
        self.enabled = !self.enabled;
        self.pending = false;
    }

    fn sample(&mut self, down: bool, interrupted: bool) -> bool {
        if interrupted {
            self.pending = false;
        } else if down && !self.down {
            self.pending = true;
        }
        let tap = !down && self.down && self.pending;
        self.down = down;
        if tap {
            self.toggle();
        }
        tap
    }
}

impl Divider {
    pub(in super::super) fn anchor_mode(&self) -> bool {
        self.anchors.enabled
    }

    /// Read before either editor consumes shortcut events. A held Ctrl
    /// that participated in copy, undo, etc. must not toggle on release.
    pub(in super::super) fn anchor_shortcut(&mut self, ui: &Ui<'_>, editing: bool) {
        let input = ui.input();
        let interrupted = editing
            || input.cancel
            || input.shift
            || input.pressed
            || input.secondary
            || input.middle_pressed
            || !ui.window_focused()
            || !input.keys.is_empty()
            || !input.shortcuts.is_empty()
            || !input.text.is_empty()
            || !input.preedit.is_empty()
            || (input.command && position::alt_down());
        if self.anchors.sample(input.command, interrupted) {
            ui.waker().wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_standalone_control_release_toggles_anchor_mode() {
        let mut mode = AnchorMode::default();
        assert!(!mode.enabled);
        assert!(!mode.sample(true, false));
        assert!(!mode.sample(true, false));
        assert!(mode.sample(false, false));
        assert!(mode.enabled);
        assert!(!mode.sample(false, false));
        // Ctrl+C, with another repaint before releasing Ctrl.
        mode.sample(true, false);
        mode.sample(true, true);
        mode.sample(true, false);
        assert!(!mode.sample(false, false));
        assert!(mode.enabled);
        // A text field has focus at release.
        mode.sample(true, false);
        assert!(!mode.sample(false, true));
        assert!(mode.enabled);
        // Clicking the toolbar while holding Ctrl toggles exactly once.
        mode.sample(true, false);
        mode.toggle();
        assert!(!mode.sample(false, false));
        assert!(!mode.enabled);
    }
}
