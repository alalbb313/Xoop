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

#[derive(Clone, Copy)]
pub(super) struct Saving {
    started: Instant,
    completed: Option<Instant>,
}

impl Saving {
    fn frame(self, now: Instant) -> Option<(u8, f32, f32)> {
        // Neither sink exposes byte progress while finalizing. Estimate only
        // through 99%, and switch to success on actual publication.
        let seconds = self
            .completed
            .unwrap_or(now)
            .saturating_duration_since(self.started)
            .as_secs_f32();
        let estimate = (99. * (1. - (-seconds / 6.).exp())).round().clamp(1., 99.);
        let Some(done) = self.completed else {
            return Some((estimate as u8, 0., 1.));
        };
        let elapsed = now.saturating_duration_since(done).as_secs_f32();
        let ease = |t: f32| {
            let t = t.clamp(0., 1.);
            t * t * (3. - 2. * t)
        };
        let tint = ease(elapsed / 0.18);
        let alpha = ease((0.70 - elapsed) / 0.18);
        let value = (estimate + (100. - estimate) * tint).round() as u8;
        (elapsed < 0.70).then_some((value, tint, alpha))
    }
}

fn toast_options(width: f32, height: f32) -> Option<Options> {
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
        let x = (work.right as f32 / scale - width - 20.).max(work.left as f32 / scale);
        let y = (work.bottom as f32 / scale - height - 20.).max(work.top as f32 / scale);
        (x, y)
    };
    #[cfg(unix)]
    let (x, y) = {
        let Some(work) = crate::platform::screens()
            .ok()
            .and_then(|v| v.first().map(|s| s.work))
        else {
            return None;
        };
        (
            (work.x + work.w - width - 20.).max(work.x),
            (work.y + work.h - height - 20.).max(work.y),
        )
    };
    Some(
        Options::new("Xoop")
            .size(width, height)
            .min_size(1., 1.)
            .position(x, y)
            .focused(false)
            .click_through(true)
            .transparent(true)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false),
    )
}

fn passive(ui: &Ui<'_>) {
    #[cfg(unix)]
    let _ = ui;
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
}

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
        if !app.windows().contains(&id)
            && let Some(options) = toast_options(WIDTH, HEIGHT)
        {
            app.open_window(id, options);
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
        passive(ui);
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

    pub(super) fn sync_recording_toast(
        &mut self,
        app: &mut AppControl<'_>,
        started: Option<Instant>,
        published: bool,
    ) {
        let id = win("recording-toast");
        if let Some(started) = started {
            if self
                .recording_toast
                .is_none_or(|toast| toast.started != started)
            {
                self.recording_toast = Some(Saving {
                    started,
                    completed: None,
                });
                if !app.windows().contains(&id)
                    && let Some(options) = toast_options(300., HEIGHT)
                {
                    app.open_window(id, options);
                }
            }
            if published && let Some(toast) = &mut self.recording_toast {
                toast.completed = Some(Instant::now());
                app.waker().wake();
            }
        } else if self
            .recording_toast
            .is_some_and(|toast| toast.completed.is_none())
        {
            // Cancelled file picker, encoder error or a closed recording board.
            self.recording_toast = None;
            app.close_window(id);
        }
    }

    pub(super) fn recording_toast_ui(&mut self, ui: &mut Ui<'_>) {
        let Some((value, tint, alpha)) = self
            .recording_toast
            .and_then(|toast| toast.frame(Instant::now()))
        else {
            self.recording_toast = None;
            ui.close_window();
            return;
        };
        passive(ui);
        let (width, height) = ui.window_size();
        ui.canvas(width, height).paint(|p| {
            let label = tr("正在保存录屏");
            let green = Color::hex(0x34c759);
            let white = Color::hex(0xffffff);
            let bg = Color::hex(0x1e1e1f)
                .mix(green, tint)
                .alpha((0.96 + tint * 0.04) * alpha);
            let accent = green.mix(white, tint).alpha(alpha);
            p.rounded(Rect::new(0., 0., width, height), 8., bg);
            let number = format!("{value}%");
            let font = Font::ui(16.);
            let label_width = p.measure(font, label);
            let font = Font::ui(16. * (146. / label_width.max(1.)).min(1.));
            let left = p.measure(font, label) + 26.;
            let right = width - p.measure(font, "100%") - 26.;
            let y = (height - 20.) * 0.5;
            p.text(font, (14., y), label, white.alpha(alpha));
            let x = width - p.measure(font, &number) - 14.;
            p.text(font, (x, y), &number, accent);
            let track = Rect::new(left, (height - 5.) * 0.5, (right - left).max(0.), 5.);
            p.rounded(track, 2.5, white.alpha(0.16 * (1. + tint) * alpha));
            let fill = Rect::new(track.x, track.y, track.w * f32::from(value) / 100., track.h);
            p.rounded(fill, 2.5, accent);
        });
        if self
            .recording_toast
            .is_some_and(|toast| toast.completed.is_some())
        {
            ui.request_repaint();
        } else if value < 99 {
            ui.request_repaint_after(Duration::from_millis(64));
        } else {
            ui.request_repaint_after(Duration::from_millis(250));
        }
    }
}

#[test]
fn progress_never_claims_completion_before_publication_and_fades_afterwards() {
    let start = Instant::now();
    let mut toast = Saving {
        started: start,
        completed: None,
    };
    let mut last = 0;
    for ms in (0..60_000).step_by(35) {
        let (value, _, _) = toast.frame(start + Duration::from_millis(ms)).unwrap();
        assert!((last..=99).contains(&value));
        last = value;
    }
    let done = start + Duration::from_secs(60);
    toast.completed = Some(done);
    assert_eq!(
        toast.frame(done + Duration::from_millis(200)),
        Some((100, 1., 1.))
    );
    assert!(toast.frame(done + Duration::from_millis(700)).is_none());
}
