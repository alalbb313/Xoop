//! CPUI reports logical scroll distance, scaled by the system line count
//! and the font. Keep the actual signed WM_MOUSEWHEEL units for forwarding.
#[cfg(any(not(target_os = "macos"), test))]
use std::cell::Cell;
#[cfg(windows)]
use std::rc::Rc;

#[cfg(any(not(target_os = "macos"), test))]
#[derive(Default)]
struct Pending(Cell<Option<i32>>);

#[cfg(any(not(target_os = "macos"), test))]
impl Pending {
    #[cfg(any(windows, test))]
    fn push(&self, wparam: usize) {
        let delta = (wparam >> 16) as i16;
        let sum = self
            .0
            .get()
            .unwrap_or_default()
            .saturating_add(i32::from(delta));
        self.0.set(Some(sum));
    }

    fn take(&self, cpui: f32) -> Option<i16> {
        let units = match self.0.take() {
            Some(raw) => raw.clamp(i16::MIN.into(), i16::MAX.into()) as i16,
            // CPUI's positive Y moves down. A logical pixel distance cannot
            // tell us the notch count if the native subclass was unavailable.
            None if cpui.is_finite() && cpui != 0. => {
                if cpui > 0. {
                    -120
                } else {
                    120
                }
            }
            None => 0,
        };
        (units != 0).then_some(units)
    }
}

#[derive(Default)]
pub(in crate::desktop) struct Wheel {
    #[cfg(windows)]
    pending: Rc<Pending>,
    #[cfg(target_os = "linux")]
    pending: Pending,
    #[cfg(target_os = "macos")]
    remainder: f32,
    pub(in crate::desktop) delta: Option<i16>,
}

impl Wheel {
    // The editor and side preview pan in steps. Only convert at that
    // boundary: CoreGraphics needs the original signed pixels to scroll the
    // source application, while Windows and X11 use 120 units per notch.
    pub(super) fn pan_steps(delta: i16) -> f32 {
        let units_per_step = if cfg!(target_os = "macos") { 60. } else { 120. };
        -f32::from(delta) / units_per_step
    }

    pub(in crate::desktop) fn frame(&mut self, cpui: f32) {
        // Drain every frame, including selection, dragging and toolbar use.
        #[cfg(not(target_os = "macos"))]
        {
            self.delta = self.pending.take(cpui);
        }
        #[cfg(target_os = "macos")]
        {
            self.delta = pixel_scroll(cpui, &mut self.remainder);
        }
    }

    #[cfg(windows)]
    pub(in crate::desktop) fn attach(&mut self, handle: usize) {
        use windows_sys::Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            UI::{
                Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
                WindowsAndMessaging::{WM_MOUSEWHEEL, WM_NCDESTROY},
            },
        };
        unsafe extern "system" fn observe(
            hwnd: HWND,
            msg: u32,
            w: WPARAM,
            l: LPARAM,
            id: usize,
            data: usize,
        ) -> LRESULT {
            unsafe {
                if msg == WM_MOUSEWHEEL {
                    // The window's own messages only. The target receives
                    // wheel input through the aperture without our involvement.
                    (&*(data as *const Pending)).push(w);
                } else if msg == WM_NCDESTROY {
                    RemoveWindowSubclass(hwnd, Some(observe), id);
                    drop(Rc::from_raw(data as *const Pending));
                }
                DefSubclassProc(hwnd, msg, w, l)
            }
        }
        // Each CPUI HWND has its own queue. The subclass owns one reference
        // until WM_NCDESTROY, even if the board is dropped first.
        self.pending = Rc::default();
        let ptr = Rc::into_raw(self.pending.clone());
        unsafe {
            if SetWindowSubclass(handle as HWND, Some(observe), ptr as usize, ptr as usize) == 0 {
                drop(Rc::from_raw(ptr));
            }
        }
    }
}

// CoreGraphics forwards pixel distances. Preserve fractional trackpad
// motion across frames instead of sending a full notch for every event.
#[cfg(any(target_os = "macos", test))]
fn pixel_scroll(distance: f32, remainder: &mut f32) -> Option<i16> {
    if !distance.is_finite() || distance == 0. {
        return None;
    }
    let pixels = *remainder - distance;
    *remainder = pixels.fract();
    let whole = pixels as i16;
    (whole != 0).then_some(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_wheel_message_delivered_to_another_window_is_not_forwarded() {
        use std::ptr::{null, null_mut};
        use windows_sys::{
            Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
            w,
        };
        struct TestWindow(HWND);
        impl Drop for TestWindow {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }
        let hidden = || {
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    null(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            assert!(!hwnd.is_null());
            TestWindow(hwnd)
        };
        let overlay = hidden();
        let target = hidden();
        let mut wheel = Wheel::default();
        wheel.attach(overlay.0 as usize);
        let send = |window: &TestWindow, delta: i16| unsafe {
            SendMessageW(window.0, WM_MOUSEWHEEL, (delta as u16 as usize) << 16, 0)
        };
        send(&target, -120);
        wheel.frame(0.);
        assert_eq!(wheel.delta, None);
        send(&overlay, -20);
        send(&overlay, -120);
        wheel.frame(70.);
        assert_eq!(wheel.delta, Some(-140));
        drop(overlay);
        assert_eq!(Rc::strong_count(&wheel.pending), 1);
        wheel.frame(0.);
        assert_eq!(wheel.delta, None);
    }

    #[test]
    fn trackpad_scroll_does_not_inflate_fractional_pixel_deltas() {
        let mut remainder = 0.;
        assert_eq!(pixel_scroll(0.75, &mut remainder), None);
        assert_eq!(pixel_scroll(0., &mut remainder), None);
        assert_eq!(pixel_scroll(0.5, &mut remainder), Some(-1));
        assert_eq!(pixel_scroll(-2.25, &mut remainder), Some(2));
        assert_eq!(pixel_scroll(f32::NAN, &mut remainder), None);
        assert_eq!(remainder, 0.);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn preview_panning_does_not_rescale_forwarded_trackpad_pixels() {
        let mut wheel = Wheel::default();
        for (distance, pixels, steps) in [(15., -15, 0.25), (-30., 30, -0.5), (60., -60, 1.)] {
            wheel.frame(distance);
            assert_eq!(wheel.delta, Some(pixels));
            assert_eq!(Wheel::pan_steps(pixels), steps);
        }
    }

    #[test]
    fn raw_units_replace_logical_distance_and_are_drained_once() {
        let p = Pending::default();
        let wheel = |delta: i16| p.push(((delta as u16 as usize) << 16) | 0x0004);
        wheel(-120);
        wheel(-240);
        wheel(-15);
        assert_eq!(p.take(137.), Some(-375));
        assert_eq!(p.take(0.), None);
        wheel(9);
        assert_eq!(p.take(-2.25), Some(9));
        wheel(15);
        wheel(-15);
        assert_eq!(p.take(0.001), None);
    }

    #[test]
    fn logical_scroll_falls_back_to_one_notch_in_windows_coordinates() {
        let p = Pending::default();
        assert_eq!(p.take(60.), Some(-120));
        assert_eq!(p.take(-42.), Some(120));
        assert_eq!(p.take(0.), None);
    }
}
