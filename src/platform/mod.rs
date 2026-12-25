//! Native coordinates are global logical points on macOS and physical pixels on Windows / X11.
use crate::layout::Rect;
use anyhow::Result;

pub(crate) mod status;
mod virtual_key;
pub(crate) use virtual_key::virtual_key;

#[derive(Clone, Debug)]
pub struct Screen {
    pub bounds: Rect,
    pub work: Rect,
}

// The hook worker uses the primary CPUI window ID for focus and preview only.
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod settings_registry {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SETTINGS_WINDOW: AtomicUsize = AtomicUsize::new(0);

    pub(super) fn set_settings_window(id: usize) {
        SETTINGS_WINDOW.store(id, Ordering::Relaxed);
    }

    pub(super) fn settings_window() -> usize {
        SETTINGS_WINDOW.load(Ordering::Relaxed)
    }

    pub fn unregister_settings_window() {
        set_settings_window(0);
    }

    pub(super) fn allowed_owner(win: usize, pid: Option<u32>) -> bool {
        super::can_control_window(win, pid, settings_window())
    }
}
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub use settings_registry::unregister_settings_window;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use settings_registry::{allowed_owner, set_settings_window, settings_window};

#[cfg(any(test, target_os = "linux", target_os = "windows"))]
fn can_control_window(win: usize, pid: Option<u32>, settings: usize) -> bool {
    // X11 may not supply a PID. Never accept the settings handle, even if
    // ownership is missing or the handle was recycled.
    win != 0 && win != settings && pid != Some(std::process::id())
}

#[test]
fn settings_and_other_xoop_windows_are_never_control_targets() {
    let own = Some(std::process::id());
    let other = Some(std::process::id().wrapping_add(1));
    assert!(!can_control_window(7, own, 7));
    assert!(!can_control_window(8, own, 7));
    assert!(!can_control_window(7, own, 0));
    assert!(!can_control_window(0, other, 0));
    assert!(!can_control_window(7, other, 7));
    assert!(!can_control_window(7, None, 7));
    assert!(can_control_window(8, other, 7));
    assert!(can_control_window(8, None, 7));
}

/// Decide at press time. The settings window can only yield Preview,
/// which has no window ID and cannot be used by a detached shortcut.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PressMode {
    Control(u64),
    Preview,
    // Resolve a foreground window or retry a slow AX hit outside the tap.
    #[cfg(target_os = "macos")]
    Deferred,
}

impl PressMode {
    fn for_trigger(self, cfg: &crate::config::Config, detached: bool) -> Option<Self> {
        (self != Self::Preview || (cfg.radial && !detached)).then_some(self)
    }

    fn target_id(self) -> Option<u64> {
        match self {
            Self::Control(id) => Some(id),
            Self::Preview => None,
            #[cfg(target_os = "macos")]
            Self::Deferred => None,
        }
    }
}

#[test]
fn settings_allow_only_a_radial_trigger_without_a_control_target() {
    use PressMode::{Control, Preview};
    let mut cfg = crate::config::Config::default();
    assert_eq!(Preview.for_trigger(&cfg, false), Some(Preview));
    assert_eq!(Preview.target_id(), None);
    assert_eq!(Preview.for_trigger(&cfg, true), None);
    cfg.radial = false;
    assert_eq!(Preview.for_trigger(&cfg, false), None);
    assert_eq!(Control(42).for_trigger(&cfg, true), Some(Control(42)));
}

#[derive(Clone, Debug, Default)]
pub struct Input {
    /// Window identity captured before the first pointer motion or trigger delay.
    pub target_id: Option<u64>,
    pub preview_only: bool,
    /// A shortcut independent of the radial trigger owns this session,
    /// including the initial press and samples without a binding edge.
    pub detached: bool,
    /// Set only on a dispatched shortcut edge (including allowed auto-repeat).
    /// Physical state and key-up samples never select an action.
    pub binding_index: Option<usize>,
    pub x: f32,
    pub y: f32,
    pub trigger: bool,
    pub left: bool, // mouse
    pub shift: bool,
    pub middle: bool,
    pub touch: Option<Touch>,
    pub keys: Vec<String>,
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
fn native_codes_cover_non_modifier_bindings_without_collisions() {
    #[cfg(target_os = "linux")]
    use linux::keysym as code_for;
    #[cfg(target_os = "windows")]
    use windows::key_code as code_for;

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
        let code = code_for(&name).unwrap_or_else(|| panic!("missing {name}"));
        assert!(seen.insert(code), "duplicate: {name}");
    }
}

/// Logical deltas since the previous contact frame. Positive y is downward,
/// positive zoom means spreading the fingers apart.
#[derive(Clone, Copy, Debug)]
pub struct Touch {
    pub fingers: u8,
    pub dx: f32,
    pub dy: f32,
    pub zoom: f32,
    pub phase: Phase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Start,
    Move,
    End,
    Cancel,
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod shortcuts;

pub fn public_id(target: &Target) -> u64 {
    #[cfg(target_os = "macos")]
    if let Ok(id) = target.window_id() {
        return u64::from(id);
    }
    target.id
}
