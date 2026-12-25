//! Float sizes are saved in DIPs. Placement and edge detection use physical
//! coordinates so monitors to the left of the primary work at mixed DPI.
use super::{Options, Ui, panel};
#[cfg(windows)]
use crate::desktop::window_hwnd;
use crate::{desktop::ClipboardConfig, layout::Rect};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

#[cfg(windows)]
pub(super) fn foreground() -> (usize, usize) {
    // Capture the active editor before the floating window takes focus.
    unsafe {
        let root = GetForegroundWindow();
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if root.is_null()
            || GetGUIThreadInfo(0, &mut info) == 0
            || info.hwndFocus.is_null()
            || GetAncestor(info.hwndFocus, GA_ROOT) != root
        {
            return (0, 0);
        }
        (root as usize, info.hwndFocus as usize)
    }
}

#[cfg(windows)]
pub(super) fn cursor() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    (unsafe { GetCursorPos(&mut point) } != 0).then_some((point.x, point.y))
}

#[cfg(unix)]
pub(super) fn foreground() -> (usize, usize) {
    crate::desktop::history::capture_target()
}

#[cfg(unix)]
pub(super) fn cursor() -> Option<(i32, i32)> {
    crate::desktop::pointer()
}

#[cfg(unix)]
thread_local! {
    static SIDEBAR: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SIDEBAR_RESIZE: std::cell::Cell<Option<(f32, std::time::Instant)>> =
        const { std::cell::Cell::new(None) };
    static PREVIOUS_WINDOW: std::cell::RefCell<Option<crate::platform::Target>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(unix)]
pub(super) fn restore_focus(ui: &Ui<'_>) {
    let previous = PREVIOUS_WINDOW.take();
    if ui.window_focused()
        && let Some(editor) = previous
        && crate::platform::current_frame(&editor).is_ok()
    {
        let _ = crate::platform::focus(&editor);
    }
}

fn resolve(work: Rect, at: (f32, f32), size: (f32, f32), gap: f32, position: u8) -> Rect {
    let (x, y) = at;
    let (w, h) = (size.0.min(work.w), size.1.min(work.h));
    let left = if matches!(position, 3 | 4) {
        if x + gap + w > work.x + work.w {
            x - gap - w
        } else {
            x + gap
        }
    } else {
        x - (w / 2.).floor()
    };
    let top = match position {
        1 | 4 if y + gap + h > work.y + work.h => y - gap - h,
        1 | 4 => y + gap,
        2 | 3 if y - gap - h < work.y => y + gap,
        2 | 3 => y - gap - h,
        _ => y - (h / 2.).floor(),
    };
    Rect::new(left, top, w, h).bounded(work)
}

// Anchor each rack bubble at its own accessory. Keep it
// independent of the last Alt+V size, monitor and saved corner.
fn bubble(pos: (i32, i32), work: Rect, scale: f32) -> (Rect, f32) {
    // The arrow is inside the 550 DIP frame. Fit the entire bubble to
    // the work area first, then move it up if the anchor is near the bottom.
    let scale = scale.max(0.75);
    let pad_x = ((work.w - 1.) / 2.).clamp(0., 8.);
    let pad_y = ((work.h - 1.) / 2.).clamp(0., 8.);
    let w = (380. * scale).round().min((work.w - 2. * pad_x).max(1.));
    let h = (550. * scale).round().min((work.h - 2. * pad_y).max(1.));
    let x = (pos.0 as f32 - w + (80. * scale).floor())
        .min(work.x + work.w - w - pad_x)
        .max(work.x + pad_x);
    let y = (pos.1 as f32 + (5. * scale).floor())
        .min(work.y + work.h - h - pad_y)
        .max(work.y + pad_y);
    let margin = (w / scale / 2.).min(24.);
    let anchor = ((pos.0 as f32 - x) / scale).clamp(margin, w / scale - margin);
    (initial_frame(Rect::new(x, y, w, h), scale), anchor)
}

fn initial_frame(area: Rect, scale: f32) -> Rect {
    #[cfg(target_os = "linux")]
    {
        crate::platform::refresh::initial_frame(area, scale)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Rect::new(
            area.x / scale,
            area.y / scale,
            area.w / scale,
            area.h / scale,
        )
    }
}
pub(super) fn rack_popup(pos: (i32, i32), title: &str) -> (Options, f32) {
    let display = crate::platform::screens().ok().and_then(|screens| {
        screens
            .into_iter()
            .find(|s| s.bounds.contains(pos.0 as f32, pos.1 as f32))
    });
    let (frame, anchor) = if let Some(display) = display {
        bubble(
            pos,
            display.work,
            crate::platform::refresh::scale(display.bounds).max(0.5),
        )
    } else {
        (
            Rect::new(pos.0 as f32 - 300., pos.1 as f32 + 5., 380., 550.),
            300.,
        )
    };
    (
        Options::new(format!("Xoop · {}", crate::i18n::tr(title)))
            .position(frame.x, frame.y)
            .size(frame.w, frame.h)
            .min_size(1., 1.)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .transparent(true)
            .resizable(false),
        anchor,
    )
}
#[cfg(test)]
#[test]
fn envelope_tracks_mixed_dpi_monitors_and_never_uses_saved_alt_v_bounds() {
    let (r, x) = bubble((-400, 150), Rect::new(-2560., 0., 2560., 1360.), 2.);
    assert_eq!((r.x, r.y, r.w, r.h, x), (-500., 80., 380., 550., 300.));
    let (r, x) = bubble((15, 130), Rect::new(0., 0., 640., 480.), 1.);
    assert_eq!((r.x, r.y, r.h, x), (8., 8., 464., 24.));
    let (r, x) = bubble((1842, 122), Rect::new(0., 0., 1920., 1040.), 1.);
    assert_eq!(r.x + x, 1842.);
    assert_eq!(r.y, 127.);
    assert!(r.x + r.w <= 1912.);
}

#[cfg(test)]
#[test]
fn bubble_preserves_height_when_shifted_and_fits_narrow_work_areas() {
    let (r, x) = bubble((700, 500), Rect::new(0., 0., 1280., 800.), 1.25);
    assert_eq!((r.x, r.y, r.w, r.h, x), (260., 83.2, 380., 550.4, 300.));
    let (r, x) = bubble((-1, 120), Rect::new(-320., 0., 320., 960.), 2.);
    assert_eq!((r.x, r.y, r.w, r.h, x), (-156., 4., 152., 472., 128.));
    let (r, x) = bubble((0, 0), Rect::new(0., 0., 10., 10.), 1.);
    assert_eq!((r.x, r.y, r.w, r.h, x), (4.5, 4.5, 1., 1., 0.5));
}

type Dimensions = [(u16, u16); 2];
#[cfg(windows)]
const CLIPBOARD_WINDOW: usize = 1;
#[cfg(windows)]
const TRANSLATE_WINDOW: usize = 2;
// Store width + 1 on this HWND. Zero denotes a missing resize handler.
// The system's legacy common controls do not export the subclass getter by name.
#[cfg(windows)]
const SIDEBAR: *const u16 = windows_sys::w!("Xoop.QuickTranslate.Sidebar");
#[cfg(windows)]
const PREVIOUS_WINDOW: *const u16 = windows_sys::w!("Xoop.QuickTranslate.PreviousWindow");
#[cfg(windows)]
const PREVIOUS_THREAD: *const u16 = windows_sys::w!("Xoop.QuickTranslate.PreviousThread");

#[cfg(windows)]
fn restore_previous(hwnd: HWND) {
    // A click in another app already gave the user a new foreground window.
    // Only restore the previous editor for an explicit close while active.
    unsafe {
        let previous = RemovePropW(hwnd, PREVIOUS_WINDOW);
        let thread = RemovePropW(hwnd, PREVIOUS_THREAD) as usize as u32;
        if !previous.is_null()
            && thread != 0
            && GetForegroundWindow() == hwnd
            && GetWindowThreadProcessId(previous, std::ptr::null_mut()) == thread
            && IsWindowVisible(previous) != 0
            && IsIconic(previous) == 0
        {
            SetForegroundWindow(previous);
        }
    }
}

#[cfg(windows)]
pub(super) fn restore_focus(ui: &Ui<'_>) {
    if let Some(hwnd) = window_hwnd(ui) {
        restore_previous(hwnd);
    }
}

#[derive(Default)]
pub(super) struct Sizes {
    config: ClipboardConfig,
    #[cfg(windows)]
    previous: Option<(usize, u32)>,
    saved: Dimensions,
    resized: Option<std::time::Instant>,
    flush: bool,
    initial: [Option<Rect>; 2],
    last: [Option<(u16, u16)>; 2],
}

impl Sizes {
    pub(super) fn configure(&mut self, cfg: ClipboardConfig) {
        if !cfg.remember_size || !self.config.remember_size {
            self.saved = cfg.sizes;
            self.resized = None;
            self.flush = false;
        }
        self.config = cfg;
    }
    pub(super) fn open(&mut self, translation: bool) -> Options {
        self.open_at(translation, cursor())
    }

    pub(super) fn open_at(&mut self, translation: bool, at: Option<(i32, i32)>) -> Options {
        let i = translation as usize;
        let (title, min) = if translation {
            #[cfg(windows)]
            {
                self.previous = unsafe {
                    let hwnd = GetForegroundWindow();
                    let thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
                    (!hwnd.is_null() && thread != 0).then_some((hwnd as usize, thread))
                };
            }
            #[cfg(unix)]
            {
                PREVIOUS_WINDOW.replace(crate::platform::foreground_target().ok());
                SIDEBAR.set(0);
                SIDEBAR_RESIZE.set(None);
            }
            ("快捷翻译", (320., 300.))
        } else {
            ("剪切板", (320., 280.))
        };
        let mut size = (360., 520.);
        if self.config.remember_size {
            let (w, h) = self.saved[i];
            if w > 0 {
                size.0 = (w as f32).clamp(min.0, 2000.);
            }
            if h > 0 {
                size.1 = (h as f32).clamp(min.1, 2000.);
            }
        }
        self.initial[i] = None;
        self.last[i] = None;
        if let Some((x, y)) = at
            && let Ok(screens) = crate::platform::screens()
            && let Some(s) = screens
                .iter()
                .find(|s| s.bounds.contains(x as f32, y as f32))
        {
            let scale = crate::platform::refresh::scale(s.bounds).max(0.5);
            let area = resolve(
                s.work,
                (x as f32, y as f32),
                ((size.0 * scale).round(), (size.1 * scale).round()),
                (12. * scale).round(),
                self.config.position,
            );
            size = (area.w / scale, area.h / scale);
            self.initial[i] = Some(area);
        }
        let mut opts = panel(title, size.0, size.1)
            .min_size(min.0.min(size.0), min.1.min(size.1))
            .resizable(true)
            .skip_taskbar(true)
            .decorations(false)
            .transparent(true);
        if let Some(area) = self.initial[i] {
            let scale = crate::platform::refresh::scale(area).max(0.5);
            let frame = initial_frame(area, scale);
            opts = opts.position(frame.x, frame.y);
        }
        opts
    }

    pub(super) fn observe(&mut self, ui: &mut Ui<'_>, translation: bool) {
        let i = translation as usize;
        #[cfg(windows)]
        let mut extra = 0usize;
        #[cfg(windows)]
        if let Some(hwnd) = window_hwnd(ui) {
            // SAFETY: this is our own live CPUI HWND on its creating thread.
            unsafe {
                if self.last[i].is_none() {
                    let id = if translation {
                        TRANSLATE_WINDOW
                    } else {
                        CLIPBOARD_WINDOW
                    };
                    if SetWindowSubclass(hwnd, Some(resize), id, 0) != 0 && translation {
                        SetPropW(hwnd, SIDEBAR, 1usize as _);
                    }
                    if translation
                        && let Some((previous, thread)) = self.previous.take()
                        && previous != hwnd as usize
                    {
                        SetPropW(hwnd, PREVIOUS_WINDOW, previous as _);
                        SetPropW(hwnd, PREVIOUS_THREAD, thread as usize as _);
                    }
                } else if translation {
                    extra = (GetPropW(hwnd, SIDEBAR) as usize).saturating_sub(1);
                }
                if let Some(r) = self.initial[i].take() {
                    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        r.x as i32,
                        r.y as i32,
                        r.w as i32,
                        r.h as i32,
                        flags,
                    );
                }
                if IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 {
                    return;
                }
            }
        }
        #[cfg(unix)]
        let extra = if translation { SIDEBAR.get() } else { 0 };
        #[cfg(target_os = "linux")]
        if let Some(area) = self.initial[i].take() {
            let frame = crate::platform::refresh::logical_frame(ui, area);
            if ui
                .window_position()
                .is_none_or(|(x, y)| (x - frame.x).abs() >= 1. || (y - frame.y).abs() >= 1.)
            {
                ui.set_window_position(frame.x, frame.y);
            }
        }
        let (w, h) = ui.window_size();
        if w < 1. || h < 1. {
            return;
        }
        #[cfg(unix)]
        if translation && let Some((expected, at)) = SIDEBAR_RESIZE.get() {
            // CPUI applies the drawer resize after this frame. Don't persist
            // the old width with the new sidebar subtracted (or vice versa).
            if (w - expected).abs() >= 1. && at.elapsed() < std::time::Duration::from_millis(450) {
                return;
            }
            SIDEBAR_RESIZE.set(None);
        }
        // History is a transient second card. Remember only the editor
        // width; skip the frame between SetWindowPos and WM_SIZE.
        let width = w - extra as f32;
        if extra > 0 && width < 319. {
            return;
        }
        let size = (width.round() as u16, h.round() as u16);
        if self.last[i].replace(size).is_some_and(|last| last != size) && self.config.remember_size
        {
            self.saved[i] = size;
            self.resized = Some(std::time::Instant::now());
        }
    }

    pub(super) fn closed(&mut self, translation: bool) {
        let i = translation as usize;
        self.last[i] = None;
        if self.resized.is_some() && self.last.iter().all(Option::is_none) {
            self.flush = true;
        }
    }

    pub(super) fn take_resized(&mut self) -> Option<Dimensions> {
        // Commit once on close or after a resize settles, outside painting.
        if self
            .resized
            .is_some_and(|t| self.flush || t.elapsed() >= std::time::Duration::from_millis(450))
        {
            self.flush = false;
            self.resized = None;
            return Some(self.saved);
        }
        None
    }
}

// Keep the editor at the same physical position when the history card
// appears. SetWindowPos applies both changes in one pass on mixed-DPI displays.
fn history_frame(work: Rect, frame: Rect, expand: bool, left: bool, extra: f32) -> (Rect, bool) {
    let left = if expand {
        frame.x + frame.w + extra > work.x + work.w
    } else {
        left
    };
    let delta = if expand { extra } else { -extra };
    let width = frame.w + delta;
    let x = frame.x - if left { delta } else { 0. };
    (Rect::new(x, frame.y, width, frame.h).bounded(work), left)
}

#[cfg(windows)]
pub(super) fn set_history(ui: &mut Ui<'_>, expand: bool, left: bool, extra: usize) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    let Some(hwnd) = window_hwnd(ui) else {
        return false;
    };
    let mut bounds = RECT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    let before;
    unsafe {
        let Some(width) = (GetPropW(hwnd, SIDEBAR) as usize).checked_sub(1) else {
            return false;
        };
        before = width;
        if (before != 0) == expand
            || IsZoomed(hwnd) != 0
            || GetWindowRect(hwnd, &mut bounds) == 0
            || GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) == 0
        {
            return false;
        }
    }
    let rect = |r: RECT| {
        Rect::new(
            r.left as f32,
            r.top as f32,
            (r.right - r.left) as f32,
            (r.bottom - r.top) as f32,
        )
    };
    let work = rect(info.rcWork);
    let current = rect(bounds);
    let gap = (extra as f32 * ui.scale_factor()).round();
    // A maximized or nearly full-width editor can show the history in
    // place. Do not lose the saved editor dimensions by shrinking it.
    if expand && current.w + gap > work.w {
        return false;
    }
    let (frame, on_left) = history_frame(work, current, expand, left, gap);
    unsafe {
        let width = if expand { extra } else { 0 };
        if SetPropW(hwnd, SIDEBAR, (width + 1) as _) == 0 {
            return false;
        }
        if SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            frame.x as i32,
            frame.y as i32,
            frame.w as i32,
            frame.h as i32,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOREDRAW,
        ) == 0
        {
            SetPropW(hwnd, SIDEBAR, (before + 1) as _);
            return false;
        }
    }
    ui.request_repaint();
    on_left
}

#[cfg(unix)]
pub(super) fn set_history(ui: &mut Ui<'_>, expand: bool, left: bool, extra: usize) -> bool {
    let (Some((x, y)), Some(monitor)) = (ui.window_position(), ui.window_monitor()) else {
        return false;
    };
    let (w, h) = ui.window_size();
    let r = monitor.work_area;
    let work = Rect::new(r.x, r.y, r.w, r.h);
    let delta = if expand { extra } else { SIDEBAR.get() };
    if delta == 0 || expand && (SIDEBAR.get() != 0 || w + delta as f32 > work.w) {
        return false;
    }
    let (frame, on_left) = history_frame(work, Rect::new(x, y, w, h), expand, left, delta as f32);
    SIDEBAR.set(if expand { extra } else { 0 });
    SIDEBAR_RESIZE.set(Some((frame.w, std::time::Instant::now())));
    ui.set_window_size(frame.w, frame.h);
    ui.set_window_position(frame.x, frame.y);
    ui.request_repaint();
    on_left
}

// Without a native caption the window manager needs the edge hit test to
// provide its usual resize cursors and drag loop. Leave content events to CPUI.
#[cfg(windows)]
unsafe extern "system" fn resize(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_DESTROY && id == TRANSLATE_WINDOW {
            restore_previous(hwnd);
        } else if msg == WM_NCDESTROY {
            if id == TRANSLATE_WINDOW {
                RemovePropW(hwnd, SIDEBAR);
            }
            RemoveWindowSubclass(hwnd, Some(resize), id);
        } else if msg == WM_GETMINMAXINFO && id == TRANSLATE_WINDOW && l != 0 {
            let extra = (GetPropW(hwnd, SIDEBAR) as usize).saturating_sub(1);
            if extra == 0 {
                return DefSubclassProc(hwnd, msg, w, l);
            }
            let result = DefSubclassProc(hwnd, msg, w, l);
            let info = &mut *(l as *mut MINMAXINFO);
            let min =
                ((320 + extra) as f32 * GetDpiForWindow(hwnd).max(96) as f32 / 96.).round() as i32;
            info.ptMinTrackSize.x = info.ptMinTrackSize.x.max(min);
            return result;
        } else if msg == WM_NCHITTEST {
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r) != 0 && IsZoomed(hwnd) == 0 {
                let x = l as i16 as i32;
                let y = (l >> 16) as i16 as i32;
                let dpi = GetDpiForWindow(hwnd).max(96);
                let edge = if id == TRANSLATE_WINDOW {
                    ((6 * dpi + 48) / 96).max(4)
                } else {
                    (4 * dpi + 48) / 96
                } as i32;
                let hit = match (
                    x < r.left + edge,
                    x >= r.right - edge,
                    y < r.top + edge,
                    y >= r.bottom - edge,
                ) {
                    (true, _, true, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, _, _, _) => HTLEFT,
                    (_, true, _, _) => HTRIGHT,
                    (_, _, true, _) => HTTOP,
                    (_, _, _, true) => HTBOTTOM,
                    _ => HTCLIENT,
                };
                if hit != HTCLIENT {
                    return hit as LRESULT;
                }
            }
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_expands_on_the_available_side_and_restores_the_anchor() {
        let work = Rect::new(-1600., -50., 1600., 960.);
        for (x, expected) in [(-1250., false), (-500., true)] {
            let start = Rect::new(x, 50., 360., 520.);
            let (wide, left) = history_frame(work, start, true, false, 190.);
            assert_eq!(left, expected);
            assert_eq!(wide.w, 550.);
            assert_eq!(history_frame(work, wide, false, left, 190.).0, start);
        }
    }

    #[test]
    fn cursor_positions_flip_and_fit_negative_monitor_work_area() {
        let work = Rect::new(-1600., -50., 1600., 960.);
        for (i, p) in [
            (-960., 270.),
            (-960., 382.),
            (-960., 158.),
            (-768., 158.),
            (-768., 382.),
        ]
        .into_iter()
        .enumerate()
        {
            let r = resolve(work, (-780., 370.), (360., 200.), 12., i as u8);
            assert_eq!((r.x, r.y), p);
        }
        let r = resolve(work, (-5., -45.), (360., 520.), 12., 3);
        assert_eq!((r.x, r.y), (-377., -33.));
        assert_eq!(resolve(work, (-5., -45.), (2000., 2000.), 12., 4), work);
    }
}
