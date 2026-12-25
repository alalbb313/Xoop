//! HotkeyToast is passive, short lived and independent of the settings window.
use super::{AppControl, Duration, Instant, Options, Studio, Ui, tr, win};
#[cfg(windows)]
use crate::desktop::window_hwnd;
use cpui::{Color, Font, Rect};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::*},
};

#[cfg(windows)]
fn fullscreen() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == std::process::id()
            || (IsZoomed(hwnd) != 0 && GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION != 0)
        {
            return false;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        if matches!(
            String::from_utf16_lossy(&cls[..n.max(0) as usize]).as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd"
        ) {
            return false;
        }
        let mut r = RECT::default();
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetWindowRect(hwnd, &mut r) == 0
            || GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) == 0
        {
            return false;
        }
        let m = info.rcMonitor;
        r.left <= m.left + 1
            && r.top <= m.top + 1
            && r.right >= m.right - 1
            && r.bottom >= m.bottom - 1
    }
}

const WIDTH: f32 = 360.;
const HEIGHT: f32 = 42.;
impl Studio {
    pub(in crate::desktop) fn hotkey_notice(&mut self, app: &mut AppControl<'_>, off: bool) {
        let id = win("key-toast");
        #[cfg(windows)]
        if fullscreen() {
            // Let Windows handle its standard notification using the user's
            // sound scheme. A full-screen app must keep focus.
            unsafe { windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(MB_OK) };
            self.toast = None;
            if app.windows().contains(&id) {
                app.close_window(id);
            }
            return;
        }
        self.toast = Some((Instant::now() + Duration::from_millis(1800), off));
        if !app.windows().contains(&id) {
            #[cfg(windows)]
            let (x, y) = {
                let mut work = RECT::default();
                let scale = unsafe {
                    if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work).cast(), 0) == 0 {
                        work.right = GetSystemMetrics(SM_CXSCREEN);
                        work.bottom = GetSystemMetrics(SM_CYSCREEN);
                    }
                    (GetDpiForSystem() as f32 / 96.).max(1.)
                };
                let x = (work.right as f32 / scale - WIDTH - 20.).max(work.left as f32 / scale);
                let y = (work.bottom as f32 / scale - HEIGHT - 20.).max(work.top as f32 / scale);
                (x, y)
            };
            #[cfg(unix)]
            let (x, y) = {
                let Some(work) = crate::platform::screens()
                    .ok()
                    .and_then(|v| v.first().map(|s| s.work))
                else {
                    return;
                };
                (
                    (work.x + work.w - WIDTH - 20.).max(work.x),
                    (work.y + work.h - HEIGHT - 20.).max(work.y),
                )
            };
            app.open_window(
                id,
                Options::new("Xoop")
                    .size(WIDTH, HEIGHT)
                    .min_size(1., 1.)
                    .position(x, y)
                    .focused(false)
                    .click_through(true)
                    .transparent(true)
                    .decorations(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .resizable(false),
            );
        }
        app.waker().wake();
    }
    pub(super) fn toast_ui(&mut self, ui: &mut Ui<'_>) {
        let now = Instant::now();
        let Some((deadline, off)) = self.toast.filter(|(deadline, _)| *deadline > now) else {
            self.toast = None;
            ui.close_window();
            return;
        };
        #[cfg(windows)]
        if let Some(hwnd) = window_hwnd(ui) {
            unsafe {
                let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                let flags = WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
                if style & flags != flags {
                    SetWindowLongW(hwnd, GWL_EXSTYLE, (style | flags) as i32);
                }
            }
        }
        ui.canvas(WIDTH, HEIGHT).paint(|p| {
            let (w, h) = p.size();
            let font = Font::ui(17.);
            let label = tr(if off {
                "已停用热键"
            } else {
                "已开启热键"
            });
            let width = (p.measure(font, label) + 55.).ceil().min(w);
            let x = w - width;
            p.rounded(
                Rect::new(x, 0., width, h),
                8.,
                Color::hex(0x1e1e1f).alpha(0.94),
            );
            let (glyph, color) = if off {
                ('\u{e624}', 0xff383c)
            } else {
                ('\u{e616}', 0x34c759)
            };
            crate::desktop::board::toolbar::symbol(
                p,
                glyph,
                (x + 24., h * 0.5),
                20.,
                Color::hex(color),
            );
            p.text(font, (x + 41., (h - 22.) / 2.), label, Color::hex(0xffffff));
        });
        ui.request_repaint_after(deadline - now);
    }
}
