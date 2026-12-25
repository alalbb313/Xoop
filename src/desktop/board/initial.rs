//! Bridge the short interval between the frozen frame and CPUI's first
//! presentation. Only an explicit region capture installs this window.
//! Events are consumed as a drag on this Board, never replayed to other apps.
use super::*;
use std::cell::Cell;
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::{BLACK_BRUSH, GetStockObject},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

#[derive(Clone, Copy, Default)]
struct Stroke {
    hwnd: usize,
    start: Option<Point>,
    end: Point,
    released: bool,
    control: bool,
    cancelled: bool,
}
thread_local! {
    static STROKE: Cell<Stroke> = Cell::new(Stroke::default());
}
const TIMER: usize = 1;
const CLASS: *const u16 = w!("XoopCaptureStart");

unsafe extern "system" fn receive(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let mut s = STROKE.get();
    if s.hwnd != hwnd as usize {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let at = ((lp as i16) as f32, ((lp >> 16) as i16) as f32);
    match msg {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as _,
        WM_RBUTTONDOWN => {
            s.cancelled = true;
        }
        WM_LBUTTONDOWN if s.start.is_none() => {
            s.start = Some(at);
            s.end = at;
            STROKE.set(s);
            unsafe { SetCapture(hwnd) };
            return 0;
        }
        WM_MOUSEMOVE | WM_LBUTTONUP if s.start.is_some() && !s.released => {
            s.end = at;
            s.released = msg == WM_LBUTTONUP;
            s.control = wp & 8 != 0;
            STROKE.set(s);
            if s.released && unsafe { GetCapture() } == hwnd {
                unsafe { ReleaseCapture() };
            }
            return 0;
        }
        WM_TIMER if wp == TIMER => {
            unsafe { DestroyWindow(hwnd) };
            return 0;
        }
        WM_NCDESTROY => {
            STROKE.set(Stroke::default());
            return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    STROKE.set(s);
    0
}

pub(super) struct Initial(usize);
impl Initial {
    pub(super) fn arm(origin: (i32, i32), size: (u32, u32)) -> Option<Self> {
        if STROKE.get().hwnd != 0 || size.0 > i16::MAX as u32 || size.1 > i16::MAX as u32 {
            return None;
        }
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            static CLASS_OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if !*CLASS_OK.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    hInstance: instance,
                    lpszClassName: CLASS,
                    lpfnWndProc: Some(receive),
                    hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                    hbrBackground: GetStockObject(BLACK_BRUSH),
                    ..Default::default()
                }) != 0
            }) {
                return None;
            }
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS,
                std::ptr::null(),
                WS_POPUP,
                origin.0,
                origin.1,
                size.0 as i32,
                size.1 as i32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }
            if SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA) == 0
                || SetTimer(hwnd, TIMER, 2000, None) == 0
            {
                DestroyWindow(hwnd);
                return None;
            }
            STROKE.set(Stroke {
                hwnd: hwnd as usize,
                ..Default::default()
            });
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Some(Self(hwnd as usize))
        }
    }
}

impl Drop for Initial {
    fn drop(&mut self) {
        if STROKE.get().hwnd == self.0 {
            unsafe { DestroyWindow(self.0 as HWND) };
        }
    }
}

impl Board {
    // Arrow keys move the magnifier by physical pixels while looking for
    // the initial crop. Leave the system pointer alone if focus changed.
    pub(super) fn nudge_pointer(&self, (dx, dy): Point) {
        let mut p = windows_sys::Win32::Foundation::POINT::default();
        unsafe {
            if self.mounted != 0
                && GetForegroundWindow() == self.mounted as HWND
                && GetCursorPos(&mut p) != 0
            {
                SetCursorPos(p.x.saturating_add(dx as i32), p.y.saturating_add(dy as i32));
            }
        }
    }

    // The first pass is painted while the real HWND is still hidden. Keep
    // the bridge for one frame, then either hand the completed stroke to
    // the selector or retire it without changing the current selection.
    pub(super) fn initial_stroke(&mut self, ui: &mut Ui<'_>, view: View) -> Option<Option<Output>> {
        let start = self.initial.as_ref()?;
        let s = STROKE.get();
        if s.hwnd != start.0 {
            self.initial = None;
            self.cancel_drag();
            return None;
        }
        if s.cancelled || ui.key_pressed(Key::Escape) {
            self.initial = None;
            return Some(Some(Output::Cancel));
        }
        if s.start.is_none()
            && (self.mounted == 0 || unsafe { IsWindowVisible(self.mounted as HWND) } == 0)
        {
            ui.request_repaint();
            return None;
        }
        let Some(at) = s.start else {
            self.initial = None;
            return None;
        };
        if self.drag.is_none() {
            self.highlight(ui, view, view.screen(at));
            self.drag = Some(Drag::Crop(at, at, false));
        }
        self.motion(view, view.screen(s.end));
        if s.released {
            self.initial = None;
            self.control = s.control;
            self.last_click = Some((Instant::now(), at, self.edits.len()));
            ui.request_repaint();
            return Some(self.finish(None));
        }
        ui.request_repaint_after(Duration::from_millis(8));
        Some(None)
    }
}
