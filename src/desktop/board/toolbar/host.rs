//! Owned, nonactivating toolbar for capture, scroll, presentation and video.
//! The canvas retains pointer capture, IME composition and keyboard focus.
//! Native geometry and hit targets derive from the same layout.
use super::*;
use crate::desktop::{studio::win, window_hwnd};
use cpui::{AppControl, Options};
use std::{cell::RefCell, rc::Rc};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{
        Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute},
        Gdi::{ClientToScreen, InvalidateRect},
    },
    UI::WindowsAndMessaging::*,
};

#[derive(Default, Clone)]
pub(in crate::desktop::board) struct Host(Rc<RefCell<State>>);
#[derive(Default)]
struct State {
    frame: Option<Frame>,
    properties: Option<(Rect, Rect)>,
    seen: bool,
    opening: bool,
    ready: bool,
    inline: bool,
    hwnd: usize,
    checked: Option<(bool, Tool)>,
    wake: Option<cpui::Waker>,
}
impl State {
    fn protect(&mut self, hwnd: HWND, board: &Board) -> bool {
        let mode = (board.demo, board.primary);
        if self.checked == Some(mode) {
            return true;
        }
        // A frozen screenshot can tolerate a failed exclusion. Before reusing
        // its strip for live capture, apply the affinity again on the same HWND.
        let excluded = capture::exclude_overlay(hwnd);
        if board.demo || matches!(board.primary, Tool::Record | Tool::Long) {
            // Some window styles allow setting affinity but not querying it.
            let mut affinity = WDA_NONE;
            if !excluded
                || (unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) } != 0
                    && affinity != WDA_EXCLUDEFROMCAPTURE)
            {
                return false;
            }
        }
        self.checked = Some(mode);
        true
    }

    fn fallback(&mut self, ui: &Ui<'_>, child: Option<HWND>) {
        self.inline = true;
        self.ready = false;
        self.frame = None;
        if let Some(hwnd) = child {
            // Do not leave a stale strip visible until CPUI closes it on wake.
            unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
        ui.waker().wake();
    }
}
struct Frame {
    physical: [i32; 4],
    dpi: f32,
    bar: Toolbar,
    point: Option<Point>,
    reading: bool,
    translated: bool,
    tool: Tool,
    through: bool,
    transport: Option<(char, &'static str, bool)>,
    second: u64,
}

pub(in crate::desktop::board) struct Pass(Host);
impl Drop for Pass {
    fn drop(&mut self) {
        let mut host = self.0.0.borrow_mut();
        if !host.seen && host.frame.take().is_some() {
            host.properties = None;
            host.ready = false;
            if let Some(wake) = &host.wake {
                wake.wake();
            }
        }
    }
}

impl Host {
    pub(in crate::desktop::board) fn pass(&self) -> Pass {
        self.0.borrow_mut().seen = false;
        Pass(self.clone())
    }
    pub(super) fn can_mount(&self, ui: &Ui<'_>) -> bool {
        ui.window() == win("board") && !self.0.borrow().inline
    }
    pub(in crate::desktop::board) fn strip_window(&self, parent: HWND) -> Option<HWND> {
        let host = self.0.borrow();
        let hwnd = host.hwnd as HWND;
        (host.ready && !hwnd.is_null() && unsafe { GetWindow(hwnd, GW_OWNER) } == parent)
            .then_some(hwnd)
    }
    pub(in crate::desktop::board) fn inline_frame(
        &self,
        bar: &Toolbar,
        ui: &Ui<'_>,
    ) -> Option<Rect> {
        // While the child is opening, or if it failed, the canvas must
        // also be able to paint the tip and caret outside the hit rectangles.
        if self.0.borrow().ready || bar.buttons.is_empty() {
            return None;
        }
        Some(self.frame_rect(bar, ui.window_size(), ui.scale_factor()))
    }

    pub(super) fn frame_rect(&self, bar: &Toolbar, size: Point, dpi: f32) -> Rect {
        bar.host_frame(size, dpi, &mut self.0.borrow_mut().properties)
    }
    // Return the toolbar for inline painting until the child is ready, or
    // immediately if moving or protecting it failed during this frame.
    pub(super) fn submit(
        &self,
        ui: &Ui<'_>,
        board: &Board,
        r: Rect,
        bar: Toolbar,
        point: Option<Point>,
        reading: bool,
    ) -> Option<Toolbar> {
        let mut host = self.0.borrow_mut();
        let Some(hwnd) = window_hwnd(ui) else {
            host.fallback(ui, None);
            return Some(bar);
        };
        let child = host.hwnd as HWND;
        let owned = !child.is_null() && unsafe { GetWindow(child, GW_OWNER) } == hwnd;
        let mut pos = POINT::default();
        if (host.ready && !owned) || unsafe { ClientToScreen(hwnd, &mut pos) } == 0 {
            host.fallback(ui, owned.then_some(child));
            return Some(bar);
        }
        let dpi = ui.scale_factor();
        let physical = [
            pos.x + (r.x * dpi).round() as i32,
            pos.y + (r.y * dpi).round() as i32,
            (r.w * dpi).round().max(1.) as i32,
            (r.h * dpi).round().max(1.) as i32,
        ];
        let second = board.media.elapsed();
        let translated = board.language_widths.is_some();
        let transport =
            (board.primary == Tool::Record).then(|| board.media.video_icon(media::Control::Play));
        let first = host.frame.is_none();
        let moved = host
            .frame
            .as_ref()
            .is_none_or(|old| old.physical != physical);
        let input = ui.input();
        let dirty = moved
            || host.checked != Some((board.demo, board.primary))
            || input.down
            || input.pressed
            || input.released
            || input.secondary
            || input.scroll != 0.
            || !input.keys.is_empty()
            || !input.shortcuts.is_empty()
            || !input.text.is_empty()
            || !input.preedit.is_empty()
            || host.frame.as_ref().is_none_or(|old| {
                old.reading != reading
                    || old.translated != translated
                    || old.tool != board.tool
                    || old.through != board.dock.through
                    || old.transport != transport
                    || old.bar.show_hint != bar.show_hint
                    || old.bar.panel != bar.panel
                    || old.bar.bubbles != bar.bubbles
                    || old.bar.buttons != bar.buttons
                    || bar.hover_changed(old.point, point)
                    || old.second != second
                    || old.dpi != dpi
            });
        if host.ready
            && dirty
            && (!host.protect(child, board)
                || (moved && !place_child(child, physical))
                || unsafe { InvalidateRect(child, std::ptr::null(), 0) } == 0)
        {
            host.fallback(ui, Some(child));
            return Some(bar);
        }
        let inline = (!host.ready).then(|| bar.clone());
        host.seen = true;
        host.frame = Some(Frame {
            physical,
            dpi,
            bar,
            point,
            reading,
            translated,
            tool: board.tool,
            through: board.dock.through,
            transport,
            second,
        });
        if first {
            host.wake = Some(ui.waker());
            ui.waker().wake();
        }
        inline
    }
}
fn at_target(hwnd: HWND, target: [i32; 4]) -> bool {
    let mut r = RECT::default();
    (unsafe { GetWindowRect(hwnd, &mut r) } != 0)
        && [r.left, r.top, r.right - r.left, r.bottom - r.top] == target
}
fn place_child(hwnd: HWND, [x, y, w, h]: [i32; 4]) -> bool {
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        ) != 0
    }
}
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
};

unsafe extern "system" fn passive(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_NCDESTROY => {
            unsafe { RemoveWindowSubclass(hwnd, Some(passive), id) };
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}
impl Board {
    pub(in crate::desktop) fn sync_tool_window(&self, app: &mut AppControl<'_>) {
        let id = win("tool-strip");
        let open = app.windows().contains(&id);
        let mut host = self.bar_host.0.borrow_mut();
        if host.inline || host.frame.is_none() {
            if open {
                app.close_window(id);
            }
            host.ready = false;
            host.opening = false;
            host.hwnd = 0;
            host.checked = None;
        } else if open {
            host.opening = false;
        } else if host.ready || host.opening {
            host.ready = false;
            host.inline = true;
            app.waker().wake();
        } else if let Some(frame) = &host.frame {
            let [x, y, w, h] = frame.physical;
            let scale = frame.dpi;
            host.opening = true;
            app.open_window(
                id,
                Options::new("Xoop")
                    .parent(win("board"))
                    .min_size(1., 1.)
                    .size(w as f32 / scale, h as f32 / scale)
                    .position(x as f32 / scale, y as f32 / scale)
                    .focused(false)
                    .resizable(false)
                    .decorations(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .transparent(true),
            );
        }
    }

    pub(in crate::desktop) fn tool_window_ui(&self, ui: &mut Ui<'_>) {
        let mut host = self.bar_host.0.borrow_mut();
        if host.inline || host.frame.is_none() {
            return;
        }
        let Some(hwnd) = window_hwnd(ui) else {
            host.fallback(ui, None);
            return;
        };
        let first = host.hwnd != hwnd as usize;
        unsafe {
            let prev = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let style =
                (prev | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) & !WS_EX_APPWINDOW;
            if style != prev {
                SetWindowLongW(hwnd, GWL_EXSTYLE, style as _);
            }
            if first {
                host.checked = None;
                let disable = 1i32;
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TRANSITIONS_FORCEDISABLED as _,
                    (&raw const disable).cast(),
                    size_of::<i32>() as u32,
                );
                if SetWindowSubclass(hwnd, Some(passive), 1, 0) == 0 {
                    host.fallback(ui, Some(hwnd));
                    return;
                }
            }
        }
        let Some(target) = host.frame.as_ref().map(|frame| frame.physical) else {
            return;
        };
        // A monitor/DPI change may have adjusted the strip after SetWindowPos.
        // Correct it once before exposing the parent's hit targets.
        if !host.protect(hwnd, self)
            || (!at_target(hwnd, target)
                && (!place_child(hwnd, target) || !at_target(hwnd, target)))
        {
            host.fallback(ui, Some(hwnd));
            return;
        }
        host.hwnd = hwnd as usize;
        let redraw = first || !host.ready;
        host.ready = true;
        let Some(frame) = host.frame.as_ref() else {
            return;
        };
        if redraw {
            ui.waker().wake();
        }
        let (w, h) = ui.window_size();
        let k = frame.dpi / ui.scale_factor();
        ui.canvas(w, h).pointer_events_none().paint(|p| {
            if (k - 1.).abs() < 0.001 {
                frame.bar.draw(p, self, frame.point, frame.reading);
            } else {
                let mut scaled = frame.bar.clone();
                scaled.rescale(k);
                scaled.draw(
                    p,
                    self,
                    frame.point.map(|(x, y)| (x * k, y * k)),
                    frame.reading,
                );
            }
        });
    }
}
impl Toolbar {
    fn rescale(&mut self, k: f32) {
        let scale = |r: &mut Rect| *r = Rect::new(r.x * k, r.y * k, r.w * k, r.h * k);
        scale(&mut self.panel);
        for (_, r) in &mut self.buttons {
            scale(r);
        }
        for r in &mut self.separators {
            scale(r);
        }
        for b in &mut self.bubbles {
            scale(&mut b.body);
            b.anchor *= k;
        }
        self.slot *= k;
        self.scale *= k;
        self.prop *= k;
        self.pad *= k;
        self.track *= k;
    }
}
