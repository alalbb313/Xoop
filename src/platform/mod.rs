//! Native coordinates are global logical points on macOS and physical pixels on Windows / X11.
use crate::layout::Rect;
use anyhow::Result;

pub(crate) mod status;

#[derive(Clone, Debug)]
pub struct Screen {
    pub bounds: Rect,
    pub work: Rect,
}

// Share only the primary CPUI window ID with the hook worker. Windows
// uses this ID for focus and preview. Linux also allows placement.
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
        super::matches_owner(win, pid, settings_window())
    }
}
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub use settings_registry::unregister_settings_window;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use settings_registry::{allowed_owner, set_settings_window, settings_window};

#[cfg(any(test, target_os = "linux", target_os = "windows"))]
fn matches_owner(win: usize, pid: Option<u32>, settings: usize) -> bool {
    // A recycled handle must not silently become another app's target.
    if pid == Some(std::process::id()) {
        win != 0 && win == settings
    } else {
        win != 0 && win != settings
    }
}

#[test]
fn only_the_registered_settings_window_matches_our_pid() {
    let own = Some(std::process::id());
    let other = Some(std::process::id().wrapping_add(1));
    assert!(matches_owner(7, own, 7));
    assert!(!matches_owner(8, own, 7));
    assert!(!matches_owner(7, own, 0));
    assert!(!matches_owner(0, own, 0));
    assert!(!matches_owner(7, other, 7));
    assert!(!matches_owner(7, None, 7));
    assert!(matches_owner(8, other, 7));
    assert!(matches_owner(8, None, 7));
}

#[cfg(target_os = "linux")]
impl Target {
    pub fn fit_frame(&self, frame: Rect, work: Rect) -> Rect {
        match self.minimum {
            Some((w, h)) => fit_minimum(frame, work, w, h),
            None => frame,
        }
    }

    fn fit_for_placement(&self, frame: Rect) -> Rect {
        // Normally the preview already applied the minimum. Only look up
        // the work area on a direct placement smaller than the minimum.
        if self
            .minimum
            .is_some_and(|(w, h)| frame.w < w || frame.h < h)
        {
            let (x, y) = frame.center();
            if let Ok(displays) = screens()
                && let Some(s) = displays.iter().find(|s| s.bounds.contains(x, y))
            {
                return self.fit_frame(frame, s.work);
            }
        }
        frame
    }
}

// Keep a small tile anchored to the requested edge instead of letting
// the window manager extend the settings window past the display.
#[cfg(any(test, not(target_os = "windows")))]
fn fit_minimum(frame: Rect, work: Rect, min_width: f32, min_height: f32) -> Rect {
    fn axis(pos: f32, size: f32, start: f32, span: f32, min: f32) -> (f32, f32) {
        if size >= min {
            return (pos, size);
        }
        let before = pos - start;
        let after = start + span - pos - size;
        let offset = if (before - after).abs() <= 1. {
            (min - size) / 2.
        } else if before > after {
            min - size
        } else {
            0.
        };
        (
            (pos - offset).clamp(start, start + (span - min).max(0.)),
            min,
        )
    }
    let (x, w) = axis(frame.x, frame.w, work.x, work.w, min_width);
    let (y, h) = axis(frame.y, frame.h, work.y, work.h, min_height);
    Rect::new(x, y, w, h)
}

#[test]
fn minimum_size_keeps_the_requested_edge_or_center_on_each_monitor() {
    let work = Rect::new(-1200., 40., 1200., 800.);
    let fit = |frame| fit_minimum(frame, work, 632., 546.);
    assert_eq!(fit(work), work);
    assert_eq!(
        fit(Rect::new(-600., 440., 600., 400.)),
        Rect::new(-632., 294., 632., 546.)
    );
    assert_eq!(
        fit(Rect::new(-1200., 40., 600., 400.)),
        Rect::new(-1200., 40., 632., 546.)
    );
    assert_eq!(
        fit(Rect::new(-800., 240., 400., 400.)),
        Rect::new(-916., 167., 632., 546.)
    );
    let tiny = Rect::new(0., 20., 500., 360.);
    assert_eq!(
        fit_minimum(tiny, tiny, 632., 546.),
        Rect::new(0., 20., 632., 546.)
    );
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
