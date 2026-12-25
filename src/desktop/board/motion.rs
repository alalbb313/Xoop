//! Collect the motion between two delivered frames only while a drawing
//! tool owns a button drag. Points remain in CPUI client coordinates.
use super::*;

#[cfg(windows)]
mod native {
    use super::*;
    use crate::desktop::window_hwnd;
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::ClientToScreen,
        UI::{
            Input::KeyboardAndMouse::{
                GMMP_USE_DISPLAY_POINTS, GetMouseMovePointsEx, MOUSEMOVEPOINT,
            },
            WindowsAndMessaging::GetCursorPos,
        },
    };

    #[derive(PartialEq, Copy, Clone)]
    struct Client {
        origin: (i32, i32),
        scale: f32,
    }

    impl Client {
        fn new(ui: &Ui<'_>) -> Option<Self> {
            let hwnd = window_hwnd(ui)?;
            let mut p = POINT::default();
            if unsafe { ClientToScreen(hwnd, &mut p) } == 0 {
                return None;
            }
            Some(Self {
                origin: (p.x, p.y),
                scale: ui.scale_factor(),
            })
        }
        fn screen(self, p: Point) -> (i32, i32) {
            (
                self.origin.0 + (p.0 * self.scale).round() as i32,
                self.origin.1 + (p.1 * self.scale).round() as i32,
            )
        }
        fn logical(self, x: i32, y: i32) -> Point {
            (
                (x - self.origin.0) as f32 / self.scale,
                (y - self.origin.1) as f32 / self.scale,
            )
        }
    }

    // The OS can coalesce WM_MOUSEMOVE. Do not poll across the down / up
    // boundary: a queued button event owns its actual coordinate.
    pub(in crate::desktop::board) fn live(ui: &Ui<'_>) -> Option<Point> {
        let input = ui.input();
        if input.pressed || input.released || input.cancel || !input.down || input.touch {
            return None;
        }
        let client = Client::new(ui)?;
        let mut p = POINT::default();
        (unsafe { GetCursorPos(&mut p) } != 0).then(|| client.logical(p.x, p.y))
    }

    #[derive(Default)]
    pub(in crate::desktop::board) struct Track {
        last: Option<(Client, MOUSEMOVEPOINT)>,
    }
    // USER32 reports 16-bit display coordinates, including on monitors to
    // the left of the primary. Unwrap near the current physical coordinate.
    fn unwrap_axis(value: i32, near: i32) -> i32 {
        near + i32::from(value.wrapping_sub(near) as i16)
    }
    fn same(a: MOUSEMOVEPOINT, b: MOUSEMOVEPOINT) -> bool {
        a.time == b.time && (a.x ^ b.x) & 0xffff == 0 && (a.y ^ b.y) & 0xffff == 0
    }

    // Drop subpixel noise in each short input batch, preserving both ends,
    // sharp corners and reversals. Even a high polling rate then only adds
    // one point per straight run. Keep the original timestamps on bends.
    fn keep_bends(batch: &[Point], first: usize, last: usize, keep: &mut u64) {
        if last <= first + 1 {
            return;
        }
        let (x, y) = batch[first];
        let (dx, dy) = (batch[last].0 - x, batch[last].1 - y);
        let len2 = (dx * dx + dy * dy).max(0.0001);
        let mut farthest = 0.45f32.powi(2);
        let mut split = None;
        for i in first + 1..last {
            let (u, v) = (batch[i].0 - x, batch[i].1 - y);
            let t = ((u * dx + v * dy) / len2).clamp(0., 1.);
            let d = (u - t * dx).powi(2) + (v - t * dy).powi(2);
            if d > farthest {
                farthest = d;
                split = Some(i);
            }
        }
        if let Some(i) = split {
            *keep |= 1u64 << i;
            keep_bends(batch, first, i, keep);
            keep_bends(batch, i, last, keep);
        }
    }

    impl Track {
        pub(in crate::desktop::board) fn between(
            &mut self,
            ui: &Ui<'_>,
            pos: Point,
            reset: bool,
            mut emit: impl FnMut(Point, u32),
        ) {
            let prev = self.last.take();
            if ui.input().touch {
                return;
            }
            let Some(client) = Client::new(ui) else {
                return;
            };
            let (x, y) = client.screen(pos);
            let query = MOUSEMOVEPOINT {
                x: x & 0xffff,
                y: y & 0xffff,
                ..Default::default()
            };
            let mut points = [MOUSEMOVEPOINT::default(); 64];
            let n = unsafe {
                GetMouseMovePointsEx(
                    size_of::<MOUSEMOVEPOINT>() as u32,
                    &query,
                    points.as_mut_ptr(),
                    points.len() as i32,
                    GMMP_USE_DISPLAY_POINTS,
                )
            };
            if n <= 0 {
                return;
            }
            let last = points[0];
            self.last = Some((client, last));
            if reset {
                return;
            }
            let Some((old_client, anchor)) = prev else {
                return;
            };
            if old_client != client || same(anchor, last) {
                return;
            }
            // Never replay activity before this stroke, or guess when an old
            // sample has already fallen off the system's 64-point ring.
            let Some(index) = points[..n as usize].iter().position(|p| same(*p, anchor)) else {
                return;
            };
            if index < 2 {
                return;
            }
            let mut batch = [(0., 0.); 64];
            for (at, p) in batch.iter_mut().zip(&points[..=index]) {
                *at = client.logical(unwrap_axis(p.x, x), unwrap_axis(p.y, y));
            }
            let mut keep = 0u64;
            keep_bends(&batch, 0, index, &mut keep);
            for i in (1..index).rev() {
                if keep & (1u64 << i) != 0 {
                    emit(batch[i], last.time.wrapping_sub(points[i].time));
                }
            }
        }
    }

    #[test]
    fn straight_batches_collapse_without_losing_corners_or_turnarounds() {
        let mut keep = 0;
        keep_bends(
            &[(0., 0.), (1., 0.25), (2., 0.), (3., 0.), (4., 0.)],
            0,
            4,
            &mut keep,
        );
        assert_eq!(keep, 0);
        keep_bends(
            &[(0., 0.), (1., 0.), (2., 0.), (2., 5.), (2., 0.), (0., 0.)],
            0,
            5,
            &mut keep,
        );
        assert_eq!(keep, 0b11100);
    }

    #[test]
    fn negative_desktop_coordinates_wrap_near_cursor() {
        assert_eq!(unwrap_axis(65535, -2), -1);
        assert_eq!(unwrap_axis(2, -2), 2);
        let c = Client {
            origin: (-3840, -300),
            scale: 1.5,
        };
        assert_eq!(c.screen(c.logical(-10, 37)), (-10, 37));
    }
}

#[cfg(windows)]
pub(super) use native::{Track, live};
#[cfg(unix)]
#[derive(Default)]
pub(super) struct Track {
    last: Option<(Point, Instant)>,
}
#[cfg(unix)]
impl Track {
    pub(super) fn between(
        &mut self,
        ui: &Ui<'_>,
        pos: Point,
        reset: bool,
        mut emit: impl FnMut(Point, u32),
    ) {
        let now = Instant::now();
        let prev = self.last.replace((pos, now));
        if reset || ui.input().touch {
            return;
        }
        let Some(((x, y), then)) = prev else {
            return;
        };
        let age = now.saturating_duration_since(then);
        if age > Duration::from_millis(100) {
            return;
        }
        let (dx, dy) = (pos.0 - x, pos.1 - y);
        // Long, coalesced drags can otherwise jump across an eraser target.
        let steps = (dx.hypot(dy) / 3.).ceil().clamp(1., 64.) as u32;
        for i in 1..steps {
            let k = i as f32 / steps as f32;
            emit(
                (x + k * dx, y + k * dy),
                (age.as_millis() as f32 * (1. - k)) as u32,
            );
        }
    }
}
#[cfg(unix)]
pub(super) fn live(ui: &Ui<'_>) -> Option<Point> {
    let input = ui.input();
    if input.pressed || input.released || input.cancel || !input.down || input.touch {
        return None;
    }
    let (x, y) = ui.window_position()?;
    let (px, py) = crate::desktop::pointer()?;
    #[cfg(target_os = "linux")]
    let k = ui.scale_factor();
    #[cfg(target_os = "macos")]
    let k = 1.;
    Some((px as f32 / k - x, py as f32 / k - y))
}

impl Board {
    pub(super) fn stroke_motion(&mut self, ui: &Ui<'_>, view: View, pos: Point) {
        let pen = matches!(&self.drag, Some(Drag::Draw(m, _)) if m.tool.slot() == Tool::Pen);
        if pen || matches!(self.drag, Some(Drag::Erase(_))) {
            let mut track = std::mem::take(&mut self.track);
            let restart = ui.input().pressed || (pen && (self.shift || self.pen_straight));
            let elapsed = self
                .geometry
                .started
                .map_or(0, |t| t.elapsed().as_millis().min(u32::MAX as u128) as u32);
            track.between(ui, pos, restart, |pt, age| {
                let count = match &self.drag {
                    Some(Drag::Draw(m, _)) => m.points.len(),
                    _ => 0,
                };
                self.pointer_motion(view, pt, false);
                if let Some(Drag::Draw(m, _)) = &mut self.drag
                    && m.points.len() != count
                    && m.ticks.len() >= 2
                {
                    let old = m.ticks[m.ticks.len() - 2];
                    *m.ticks.last_mut().unwrap() = elapsed.saturating_sub(age).max(old);
                }
            });
            self.track = track;
        }
        self.pointer_motion(view, pos, ui.input().released);
    }
}
