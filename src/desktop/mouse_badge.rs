//! A non-activating, pointer-transparent hint. The recorder gets a separate
//! surface so it never inherits capture exclusion from the desktop hint.
use super::studio::win;
use cpui::{AppControl, Color, Options, Path, Rect, StrokeStyle, Ui};
use std::{
    sync::atomic::{AtomicI8, Ordering},
    time::{Duration, Instant},
};

const SIZE: (f32, f32) = (46., 50.);
const WINDOWS: [&str; 2] = ["pointer-badge", "record-pointer-badge"];
const OFF: i8 = 2;
static WHEEL: AtomicI8 = AtomicI8::new(OFF);

pub(super) fn wheel(delta: i16) {
    if WHEEL.load(Ordering::Relaxed) != OFF {
        WHEEL.store(delta.signum() as i8, Ordering::Relaxed);
    }
}

#[cfg(windows)]
pub(super) fn sample() -> Option<(i32, i32, u8)> {
    use windows_sys::Win32::{
        Foundation::POINT,
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON},
            WindowsAndMessaging::GetCursorPos,
        },
    };
    let mut p = POINT::default();
    if unsafe { GetCursorPos(&mut p) } == 0 {
        return None;
    }
    let buttons = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .into_iter()
        .enumerate()
        .fold(0, |bits, (i, vk)| {
            bits | (u8::from(unsafe { GetAsyncKeyState(vk as i32) } < 0) << i)
        });
    Some((p.x, p.y, buttons))
}

#[cfg(unix)]
pub(super) fn sample() -> Option<(i32, i32, u8)> {
    let (x, y, l, r, m) = crate::platform::desktop_pointer()?;
    Some((x, y, u8::from(l) | (u8::from(r) << 1) | (u8::from(m) << 2)))
}

pub(super) fn sync(app: &mut AppControl<'_>, enabled: bool, recording: bool) {
    if !enabled {
        WHEEL.store(OFF, Ordering::Relaxed);
    }
    for (i, name) in WINDOWS.into_iter().enumerate() {
        let id = win(name);
        let show = enabled && i == usize::from(recording);
        match (show, app.windows().contains(&id)) {
            (true, false) => {
                WHEEL.store(0, Ordering::Relaxed);
                if sample().is_none() {
                    continue;
                }
                // CPUI keeps the window hidden through the first frame.
                // Resolve its actual monitor before showing the first badge.
                app.open_window(
                    id,
                    Options::new("Xoop")
                        .min_size(1., 1.)
                        .size(SIZE.0, SIZE.1)
                        .focused(false)
                        .click_through(true)
                        .transparent(true)
                        .decorations(false)
                        .always_on_top(true)
                        .skip_taskbar(true)
                        .resizable(false),
                );
            }
            (false, true) => app.close_window(id),
            _ => {}
        }
    }
}

fn place(x: f32, y: f32, bounds: Rect, scale: f32) -> (f32, f32) {
    let axis = |at: f32, gap: f32, size: f32, start: f32, end: f32| {
        let candidate = if at + gap + size <= end {
            at + gap
        } else {
            at - gap - size
        };
        candidate.clamp(start, start.max(end - size))
    };
    (
        axis(x, 24. * scale, SIZE.0 * scale, bounds.x, bounds.right()),
        axis(y, 16. * scale, SIZE.1 * scale, bounds.y, bounds.bottom()),
    )
}

fn position(x: f32, y: f32, bounds: Rect, scale: f32, lens: Option<Rect>) -> (f32, f32) {
    let origin = place(x, y, bounds, scale);
    let Some(lens) = lens else { return origin };
    let (w, h) = (SIZE.0 * scale, SIZE.1 * scale);
    let left = x + (lens.x - 6.) * scale;
    let top = y + (lens.y - 6.) * scale;
    let right = x + (lens.right() + 6.) * scale;
    let bottom = y + (lens.bottom() + 6.) * scale;
    let (a, b) = origin;
    if a + w <= left || a >= right || b + h <= top || b >= bottom {
        return origin;
    }
    // Prefer flipping across the cursor. At a corner there may only be
    // room on the far side of the picker.
    let fits = |(u, v): &(f32, f32)| {
        *u >= bounds.x && *v >= bounds.y && *u + w <= bounds.right() && *v + h <= bounds.bottom()
    };
    [
        (2. * x - a - w, b),
        (a, 2. * y - b - h),
        (right, b),
        (left - w, b),
        (a, bottom),
        (a, top - h),
    ]
    .into_iter()
    .filter(fits)
    .find(|&(u, v)| u + w <= left || u >= right || v + h <= top || v >= bottom)
    .unwrap_or(origin)
}

// Windows presents a single physical desktop. Keep the native origin intact
// even if the hint itself is still mounted on a differently scaled monitor.
#[cfg(windows)]
fn follow(ui: &mut Ui<'_>, state: &mut State, x: i32, y: i32, lens: Option<Rect>) {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos},
    };
    let Some(hwnd) = super::window_hwnd(ui) else {
        return;
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: this is CPUI's own window on its UI thread. The monitor
    // rectangle is copied before returning from GetMonitorInfoW.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return;
        }
        let r = info.rcMonitor;
        let bounds = Rect::new(
            r.left as f32,
            r.top as f32,
            (r.right - r.left) as f32,
            (r.bottom - r.top) as f32,
        );
        let scale = crate::platform::refresh::scale(crate::layout::Rect::new(
            bounds.x, bounds.y, bounds.w, bounds.h,
        ));
        let (left, top) = position(x as f32, y as f32, bounds, scale, lens);
        let pos = (left.round(), top.round());
        if state.previous != Some(pos)
            && SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                pos.0 as i32,
                pos.1 as i32,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
            ) != 0
        {
            state.previous = Some(pos);
        }
    }
}

#[cfg(unix)]
fn follow(ui: &mut Ui<'_>, state: &mut State, x: i32, y: i32, lens: Option<Rect>) {
    #[cfg(target_os = "linux")]
    let (x, y) = {
        // Convert the centre of the X11 pointer pixel. Exact shared screen
        // edges can otherwise match the neighbouring monitor.
        let pixel = crate::layout::Rect::new(x as f32 + 0.5, y as f32 + 0.5, 1., 1.);
        let logical = crate::platform::refresh::logical_frame(ui, pixel);
        (logical.x, logical.y)
    };
    #[cfg(target_os = "macos")]
    let (x, y) = (x as f32, y as f32);
    let pos = ui
        .monitors()
        .iter()
        .find(|m| m.bounds.contains(x, y))
        .map_or((x + 24., y + 16.), |m| {
            // The half-pixel bias is only for matching a monitor.
            #[cfg(target_os = "linux")]
            let (x, y) = (x - 0.5 / m.scale, y - 0.5 / m.scale);
            position(x, y, m.bounds, 1., lens)
        });
    if state.previous != Some(pos) {
        ui.set_window_position(pos.0, pos.1);
        state.previous = Some(pos);
    }
}

#[derive(Clone, Default)]
struct State {
    mounted: bool,
    previous: Option<(f32, f32)>,
    wheel: Option<(Instant, i8)>,
    buttons: u8,
    latest: u8,
}

impl State {
    fn update(&mut self, pressed: u8, delta: i8, now: Instant) -> (u8, i8) {
        if matches!(delta, -1 | 1) {
            self.wheel = Some((now, delta));
        }
        let changed = pressed & !self.buttons;
        self.buttons = pressed;
        if changed != 0 || pressed & self.latest == 0 {
            let candidate = if changed != 0 { changed } else { pressed };
            self.latest = candidate & candidate.wrapping_neg();
        }
        let dir = self
            .wheel
            .filter(|(at, _)| now.duration_since(*at) < Duration::from_millis(300))
            .map_or(0, |(_, dir)| dir);
        (self.latest, if pressed == 0 { dir } else { 0 })
    }
}

pub(super) fn ui(ui: &mut Ui<'_>, lens: Option<Rect>) -> bool {
    let id = ui.window();
    if id != win(WINDOWS[0]) && id != win(WINDOWS[1]) {
        return false;
    }
    let Some((x, y, buttons)) = sample() else {
        ui.request_repaint_after(Duration::from_millis(100));
        return true;
    };
    let mut state = ui.local("pointer-follow", State::default);
    if !state.mounted
        && id == win(WINDOWS[0])
        && let Some(handle) = super::window_hwnd(ui)
    {
        super::capture::exclude_overlay(handle);
        state.mounted = true;
    }
    let before = state.previous;
    follow(ui, &mut state, x, y, lens);
    let moving = before != state.previous;
    let (button, wheel) = state.update(buttons, WHEEL.swap(0, Ordering::Relaxed), Instant::now());
    ui.local_mut("pointer-follow", State::default, |old| *old = state);
    ui.canvas(SIZE.0, SIZE.1).paint(|p| {
        let white = Color::hex(0xffffff);
        let green = Color::hex(0x34c759);
        p.rounded(Rect::new(0., 0., 46., 50.), 20., Color::hex(0).alpha(0.5));
        let mut outline = Path::new();
        outline.rounded_rect(Rect::new(12., 9., 22., 32.), 11.);
        if button == 1 || button == 2 {
            let (x, color) = if button == 1 {
                (13., green)
            } else {
                (23., Color::hex(0xff383c))
            };
            p.rounded(Rect::new(x, 12., 10., 13.), 4., color);
            p.rect(Rect::new(x, 19., 10., 7.), color);
        }
        p.stroke_path(&outline, StrokeStyle::new(2.), white);
        p.line((12., 26.), (34., 26.), 1.6, white);
        if wheel == 0 {
            p.line((23., 9.), (23., 15.), 1.6, white);
            p.rounded(
                Rect::new(20.5, 14., 5., 9.),
                2.5,
                if button == 4 { green } else { white },
            );
            if button != 4 {
                p.rounded(Rect::new(22., 15.5, 2., 6.), 1., Color::hex(0x303030));
            }
        } else {
            let dy = f32::from(wheel) * 4.;
            let tip = (23., 18. - dy);
            p.line(tip, (23., 18. + dy), 2., green);
            p.line(tip, (19., 18.), 2., green);
            p.line(tip, (27., 18.), 2., green);
        }
    });
    if moving {
        ui.request_repaint();
    } else {
        ui.request_repaint_after(Duration::from_millis(16));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_buttons_take_precedence_and_wheel_expires() {
        let mut s = State::default();
        let t = Instant::now();
        assert_eq!(s.update(1, 0, t), (1, 0));
        assert_eq!(s.update(3, 1, t), (2, 0));
        assert_eq!(s.update(1, 0, t), (1, 0));
        assert_eq!(s.update(0, 0, t), (0, 1));
        assert_eq!(s.update(0, 0, t + Duration::from_millis(300)), (0, 0));
        assert_eq!(
            place(-10., 990., Rect::new(-1280., 0., 1280., 1000.), 1.),
            (-80., 924.)
        );
    }

    #[test]
    fn pointer_hint_clears_the_picker_even_at_the_screen_corner() {
        let screen = Rect::new(0., 0., 1280., 720.);
        let lens = Some(Rect::new(12., 12., 128., 191.));
        assert_eq!(position(300., 300., screen, 1., lens), (230., 316.));
        assert_eq!(position(0., 0., screen, 1.5, lens), (219., 24.));
        assert_eq!(position(0., 0., screen, 1.5, None), (36., 24.));
    }

    #[test]
    fn mixed_dpi_scales_the_gap_and_icon_without_scaling_the_monitor_origin() {
        let secondary = Rect::new(1920., -240., 2560., 1440.);
        assert_eq!(place(1920., -240., secondary, 1.5), (1956., -216.));
        assert_eq!(place(4479., 1199., secondary, 1.5), (4374., 1100.));
    }
}
