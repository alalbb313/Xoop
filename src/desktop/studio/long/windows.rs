//! Keep the window that was under the frozen selection. A scrolling list
//! may replace its row HWNDs, so resolve the recipient on each wheel event.
use crate::{
    desktop::capture::{WindowHit, frame_of, window_hit},
    platform::{visible, window_pid},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ScreenToClient,
    UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target {
    root: WindowHit,
    // A hosted document can run in a different process than its frame.
    pub(super) pid: u32,
}

fn center([x, y, w, h]: [i32; 4]) -> POINT {
    POINT {
        x: x + w / 2,
        y: y + h / 2,
    }
}

pub(in crate::desktop::studio) fn outside(hwnd: HWND, [x, y, w, h]: [i32; 4]) -> bool {
    let mut r = RECT::default();
    (unsafe { GetWindowRect(hwnd, &mut r) != 0 })
        && (r.right <= x || r.bottom <= y || x + w <= r.left || y + h <= r.top)
}

fn cursor() -> Option<POINT> {
    let mut p = POINT::default();
    (unsafe { GetCursorPos(&mut p) != 0 }).then_some(p)
}

fn contains([x, y, w, h]: [i32; 4], p: POINT) -> bool {
    (x..x + w).contains(&p.x) && (y..y + h).contains(&p.y)
}

pub(super) fn over(region: [i32; 4]) -> bool {
    cursor().is_some_and(|p| contains(region, p))
}

// WindowFromPoint can return a static label or the frame instead of the
// scrollable child. Descend using each parent's own client coordinates.
fn receiver(root: HWND, p: POINT) -> HWND {
    let mut hwnd = root;
    for _ in 0..16 {
        let mut client = p;
        if unsafe { ScreenToClient(hwnd, &mut client) } == 0 {
            break;
        }
        let child = unsafe {
            ChildWindowFromPointEx(
                hwnd,
                client,
                CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT,
            )
        };
        if child.is_null() || child == hwnd {
            break;
        }
        hwnd = child;
    }
    hwnd
}

impl Target {
    // Only the CPUI thread owns the frozen Z-order. Pass a copy of the
    // identity to the worker instead of looking it up on that thread.
    pub(super) fn original(region: [i32; 4]) -> Option<Self> {
        let p = center(region);
        let frozen = window_hit(p.x, p.y)?;
        let target = Self::at(region)?;
        (target.root == frozen).then_some(target)
    }

    pub(super) fn at(region: [i32; 4]) -> Option<Self> {
        Self::resolve(center(region)).map(|(target, _)| target)
    }

    fn resolve(p: POINT) -> Option<(Self, HWND)> {
        let root = unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) };
        if root.is_null() || !visible(root) || unsafe { IsWindowEnabled(root) } == 0 {
            return None;
        }
        let owner = window_pid(root);
        if owner == 0 || owner == std::process::id() {
            return None;
        }
        let child = receiver(root, p);
        let pid = window_pid(child);
        if pid == 0 || pid == std::process::id() || unsafe { GetAncestor(child, GA_ROOT) } != root {
            return None;
        }
        let root = WindowHit {
            hwnd: root as usize,
            pid: owner,
            frame: frame_of(root)?,
        };
        Some((Self { root, pid }, child))
    }

    fn recipient(
        self,
        region: [i32; 4],
        pointer: Option<POINT>,
        mut hit: impl FnMut(POINT) -> Option<(Self, HWND)>,
    ) -> Option<(HWND, POINT)> {
        let at = center(region);
        let (target, child) = hit(at)?;
        if self != target {
            return None;
        }
        if let Some(p) = pointer.filter(|&p| contains(region, p))
            && let Some((under, hwnd)) = hit(p)
            && self == under
        {
            return Some((hwnd, p));
        }
        Some((child, at))
    }

    pub(super) fn manual_step(self, region: [i32; 4], delta: i16) -> bool {
        self.post(region, delta, cursor())
    }

    pub(super) fn step(self, region: [i32; 4], delta: i16) -> bool {
        self.post(region, delta, None)
    }

    fn post(self, region: [i32; 4], delta: i16, pointer: Option<POINT>) -> bool {
        let Some((child, p)) = self.recipient(region, pointer, Self::resolve) else {
            return false;
        };
        let (Ok(x), Ok(y)) = (i16::try_from(p.x), i16::try_from(p.y)) else {
            return false;
        };
        if delta == 0
            || window_pid(child) != self.pid
            || unsafe { GetAncestor(child, GA_ROOT) } as usize != self.root.hwnd
        {
            return false;
        }
        let xy = (x as u16 as u32) | ((y as u16 as u32) << 16);
        // WM_MOUSEWHEEL takes signed screen coordinates and a signed high word.
        unsafe {
            PostMessageW(
                child,
                WM_MOUSEWHEEL,
                (delta as u16 as usize) << 16,
                xy as isize,
            ) != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The full DWM frame crosses both monitors and extends above the
    // virtual desktop. The crop is confined to the negative-X monitor.
    const REGION: [i32; 4] = [-600, -70, 500, 200];
    const PAGE: Target = Target {
        root: WindowHit {
            frame: (-900, -150, 240, 600),
            hwnd: 10,
            pid: 42,
        },
        pid: 51,
    };

    #[test]
    fn recycled_rows_use_the_current_receiver_at_the_original_centre() {
        for id in [21usize, 22] {
            let (child, p) = PAGE
                .recipient(REGION, None, |_| Some((PAGE, id as HWND)))
                .unwrap();
            assert_eq!(child as usize, id);
            assert_eq!((p.x, p.y), (-350, 30));
        }
    }

    #[test]
    fn pointer_only_overrides_the_centre_in_the_same_window_and_crop() {
        for (x, y, target, expected) in [
            (-600, -70, PAGE, 22),
            (-101, 129, PAGE, 22),
            (-100, 80, PAGE, 21),
            (-150, 130, PAGE, 21),
            (
                -250,
                40,
                Target {
                    root: WindowHit {
                        hwnd: 13,
                        ..PAGE.root
                    },
                    ..PAGE
                },
                21,
            ),
            (-250, 40, Target { pid: 99, ..PAGE }, 21),
        ] {
            let (child, at) = PAGE
                .recipient(REGION, Some(POINT { x, y }), |p| {
                    if p.x == -350 {
                        Some((PAGE, 21usize as HWND))
                    } else {
                        Some((target, 22usize as HWND))
                    }
                })
                .unwrap();
            assert_eq!(child as usize, expected);
            assert_eq!(
                (at.x, at.y),
                if expected == 21 { (-350, 30) } else { (x, y) }
            );
        }
    }

    #[test]
    fn a_replaced_or_moved_window_blocks_delivery_even_if_pointer_still_matches() {
        for root in [
            WindowHit {
                hwnd: 11,
                ..PAGE.root
            },
            WindowHit {
                pid: 43,
                ..PAGE.root
            },
            WindowHit {
                frame: (-901, -150, 239, 600),
                ..PAGE.root
            },
        ] {
            let recipient = PAGE.recipient(REGION, Some(POINT { x: -250, y: 40 }), |p| {
                let t = if p.x == -350 {
                    Target { root, ..PAGE }
                } else {
                    PAGE
                };
                Some((t, 21usize as HWND))
            });
            assert!(recipient.is_none());
        }
    }
}
