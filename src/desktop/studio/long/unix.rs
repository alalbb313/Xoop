//! Scroll the original document only. The transparent selection is never
//! the event recipient. Reject stale window identities before each action.
use super::{CHANGED, pulse::Motion};
use crate::desktop::capture::{WindowHit, live_hit, window_hit};
use anyhow::{Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target(WindowHit);

fn center([x, y, w, h]: [i32; 4]) -> (i32, i32) {
    (x + w / 2, y + h / 2)
}

pub(super) fn over([x, y, w, h]: [i32; 4]) -> bool {
    crate::desktop::pointer()
        .is_some_and(|(px, py)| (x..x + w).contains(&px) && (y..y + h).contains(&py))
}

impl Target {
    pub(super) fn original(region: [i32; 4]) -> Option<Self> {
        let (x, y) = center(region);
        let frozen = window_hit(x, y)?;
        Self::at(region).filter(|target| target.0 == frozen)
    }
    pub(super) fn at(region: [i32; 4]) -> Option<Self> {
        let (x, y) = center(region);
        live_hit(x, y)
            .filter(|hit| hit.pid != std::process::id())
            .map(Self)
    }

    pub(super) fn manual_step(self, region: [i32; 4], delta: i16) -> bool {
        if delta == 0 || Self::at(region) != Some(self) {
            return false;
        }
        #[cfg(target_os = "macos")]
        return self.post(region, i32::from(delta));
        #[cfg(target_os = "linux")]
        self.post(region, delta.signum() as i32).is_ok()
    }
    #[cfg(target_os = "macos")]
    fn post(self, region: [i32; 4], pixels: i32) -> bool {
        use objc2_core_foundation::CGPoint;
        use objc2_core_graphics::{CGEvent, CGScrollEventUnit};
        if self.0.pid == 0 {
            return false;
        }
        let Some(event) =
            CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 1, pixels, 0, 0)
        else {
            return false;
        };
        let (x, y) = center(region);
        CGEvent::set_location(Some(&event), CGPoint::new(x as f64, y as f64));
        CGEvent::post_to_pid(self.0.pid as i32, Some(&event));
        true
    }

    #[cfg(target_os = "linux")]
    fn post(self, region: [i32; 4], direction: i32) -> Result<()> {
        use x11rb::{connection::Connection, protocol::xproto::*};
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let (x, y) = center(region);
        let (x, y) = (i16::try_from(x)?, i16::try_from(y)?);
        let mut recipient = u32::try_from(self.0.hwnd)?;
        // Resolve the document child again after a virtualized row moves.
        for _ in 0..16 {
            let at = conn.translate_coordinates(root, recipient, x, y)?.reply()?;
            if at.child != 0 && at.child != recipient {
                recipient = at.child;
                continue;
            }
            ensure!(Self::at(region) == Some(self), CHANGED);
            let detail = if direction < 0 { 5 } else { 4 };
            let mut event = ButtonPressEvent {
                response_type: BUTTON_PRESS_EVENT,
                detail,
                sequence: 0,
                time: x11rb::CURRENT_TIME,
                root,
                event: recipient,
                child: 0,
                root_x: x,
                root_y: y,
                event_x: at.dst_x,
                event_y: at.dst_y,
                state: KeyButMask::default(),
                same_screen: true,
            };
            conn.send_event(true, recipient, EventMask::BUTTON_PRESS, event)?
                .check()?;
            event.response_type = BUTTON_RELEASE_EVENT;
            event.state = if detail == 5 {
                KeyButMask::BUTTON5
            } else {
                KeyButMask::BUTTON4
            };
            conn.send_event(true, recipient, EventMask::BUTTON_RELEASE, event)?
                .check()?;
            conn.flush()?;
            return Ok(());
        }
        anyhow::bail!(CHANGED)
    }
}

pub(super) struct Driver {
    #[cfg(target_os = "linux")]
    units: i32,
}
impl Driver {
    pub fn new(_target: Target, _region: [i32; 4]) -> Self {
        Self {
            #[cfg(target_os = "linux")]
            units: 0,
        }
    }
    pub fn advance(
        &mut self,
        target: Target,
        region: [i32; 4],
        step: Motion,
        stop: &AtomicBool,
    ) -> Result<()> {
        ensure!(!stop.load(Ordering::Acquire), CHANGED);
        if step.pixels == 0 && step.wheel == 0 {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if step.pixels > 0 {
            ensure!(
                Target::at(region) == Some(target) && target.post(region, -step.pixels),
                CHANGED
            );
        }
        #[cfg(target_os = "linux")]
        {
            // X11 buttons are integral notches. Keep the fractional remainder.
            self.units += i32::from(step.wheel);
            if self.units.abs() >= 120 {
                ensure!(Target::at(region) == Some(target), CHANGED);
                target.post(region, self.units.signum())?;
                self.units -= self.units.signum() * 120;
            }
        }
        Ok(())
    }
}
