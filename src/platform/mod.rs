//! Native coordinates are global logical points on macOS and physical pixels on Windows / X11.
use crate::layout::Rect;
use anyhow::Result;

pub(crate) mod status;

#[derive(Clone, Debug)]
pub struct Screen {
    pub bounds: Rect,
    pub work: Rect,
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
