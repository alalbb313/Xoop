//! WinCap owns the crop and toolbars. ToolOcr has its own interactive,
//! layered surface covering exactly the crop. Keeping the surface separate
//! avoids repainting the entire virtual desktop on every reveal/drag frame.
use super::*;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_DIFF, SetWindowRgn},
    UI::WindowsAndMessaging::*,
};

#[derive(Clone, PartialEq)]
struct Frame {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    dpi: f32,
    holes: Vec<[i32; 4]>,
}

impl Frame {
    fn new(screen: Rect, dpi: f32, area: Rect, scale: f32, controls: Vec<Rect>) -> Self {
        let w = screen.w.max(1.) as i32;
        let h = screen.h.max(1.) as i32;
        // SetWindowRgn consumes physical pixels relative to the result HWND.
        // Round outwards, including partial pixels along toolbar edges.
        let holes = controls
            .into_iter()
            .filter_map(|r| {
                if r.w <= 0. || r.h <= 0. {
                    return None;
                }
                let dx = (area.x * scale).round();
                let dy = (area.y * scale).round();
                let x = (r.x * scale).floor() - dx;
                let y = (r.y * scale).floor() - dy;
                let right = (r.right() * scale).ceil() - dx;
                let bottom = (r.bottom() * scale).ceil() - dy;
                let rect = [
                    (x as i32).max(0),
                    (y as i32).max(0),
                    (right as i32).min(w),
                    (bottom as i32).min(h),
                ];
                (rect[0] < rect[2] && rect[1] < rect[3]).then_some(rect)
            })
            .collect();
        Self {
            x: screen.x as i32,
            y: screen.y as i32,
            w,
            h,
            dpi,
            holes,
        }
    }

    fn options(&self) -> Options {
        Options::new(format!("Xoop · {}", tr("文字识别")))
            .parent(win("board"))
            .transparent(true)
            .min_size(1., 1.)
            .size(self.w as f32 / self.dpi, self.h as f32 / self.dpi)
            .position(self.x as f32 / self.dpi, self.y as f32 / self.dpi)
            .resizable(false)
            .focused(false)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
    }

    fn mount(&self, hwnd: HWND) -> bool {
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let wanted = (style | WS_EX_TOOLWINDOW) & !(WS_EX_APPWINDOW | WS_EX_NOACTIVATE);
            if style != wanted {
                SetWindowLongW(hwnd, GWL_EXSTYLE, wanted as i32);
            }
            let mut r = RECT::default();
            if (GetWindowRect(hwnd, &mut r) == 0
                || (r.left, r.top, r.right - r.left, r.bottom - r.top)
                    != (self.x, self.y, self.w, self.h))
                && SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    self.x,
                    self.y,
                    self.w,
                    self.h,
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                ) == 0
            {
                return false;
            }
            if self.holes.is_empty() {
                return SetWindowRgn(hwnd, std::ptr::null_mut(), 1) != 0;
            }
            let region = CreateRectRgn(0, 0, self.w, self.h);
            if region.is_null() {
                return false;
            }
            for &[x, y, r, b] in &self.holes {
                let hole = CreateRectRgn(x, y, r, b);
                if hole.is_null() {
                    DeleteObject(region);
                    return false;
                }
                let ok = CombineRgn(region, region, hole, RGN_DIFF) != 0;
                DeleteObject(hole);
                if !ok {
                    DeleteObject(region);
                    return false;
                }
            }
            // Only a successful SetWindowRgn transfers ownership to USER32.
            if SetWindowRgn(hwnd, region, 1) == 0 {
                DeleteObject(region);
                return false;
            }
        }
        true
    }
}

#[derive(Default)]
pub(super) struct Overlay {
    desired: Option<Frame>,
    current: Option<Frame>,
    opening: bool,
    fallback: bool,
}

impl Overlay {
    pub(super) fn mounted(&self) -> bool {
        self.current.is_some() && !self.fallback
    }
}

impl Reader {
    pub(in crate::desktop::studio) fn sync_window(&mut self, app: &mut AppControl<'_>) {
        let id = win("ocr-result");
        let live = app.windows().contains(&id);
        let overlay = &mut self.overlay;
        if self.hidden || overlay.fallback || overlay.desired.is_none() {
            if live {
                app.close_window(id);
            }
        } else if live {
            overlay.opening = false;
        } else if overlay.mounted() {
            // Alt+F4 on the result leaves the same crop and annotations.
            self.hide();
            app.waker().wake();
        } else if overlay.opening {
            overlay.fallback = true;
            app.waker().wake();
        } else if let Some(frame) = &overlay.desired {
            overlay.opening = true;
            app.open_window(id, frame.options());
        }
    }

    pub(super) fn plan_window(
        &mut self,
        ui: &mut Ui<'_>,
        board: &Board,
        area: Rect,
        bar: Rect,
        anchor: Option<crate::desktop::board::TranslateAnchor>,
    ) -> bool {
        if self.overlay.fallback {
            return false;
        }
        let Some((screen, _, dpi)) = compare::screen(ui, area) else {
            if self.overlay.desired.take().is_some() {
                self.overlay.fallback = true;
                ui.waker().wake();
            }
            return false;
        };
        let size = ui.window_size();
        let mut controls = board.reader_badges(size);
        for badge in &mut controls {
            // Match Board::qr_badge's slightly larger pointer hit area.
            let pad = badge.w / 18.;
            *badge = badge.inset(-pad, -pad);
        }
        controls.push(bar);
        if let Some(anchor) = anchor {
            controls.extend(self.targets.exclusions(anchor));
        }
        if let Some(prompt) = board.capture_prompt() {
            controls.push(prompt);
        } else if !self.targets.active()
            && let Some(prompt) = self
                .inline
                .as_ref()
                .and_then(|task| task.prompt(size, area, bar))
        {
            controls.push(prompt);
        }
        let frame = Frame::new(screen, dpi, area, ui.scale_factor(), controls);
        if self.overlay.desired.as_ref() != Some(&frame) {
            self.overlay.desired = Some(frame);
            ui.waker().wake();
        }
        true
    }

    pub(super) fn result_window(&mut self, ui: &mut Ui<'_>, board: &mut Board) -> Response {
        let Some(frame) = self.overlay.desired.as_ref() else {
            return Response::None;
        };
        if self.overlay.fallback {
            return Response::None;
        }
        if self.overlay.current.as_ref() != Some(frame) {
            if !crate::desktop::window_hwnd(ui).is_some_and(|hwnd| frame.mount(hwnd)) {
                self.overlay.fallback = true;
                ui.close_window();
                ui.waker().wake();
                return Response::None;
            }
            self.overlay.current = Some(frame.clone());
            ui.request_repaint();
        }
        let confirming = board.capture_prompt().is_some();
        if confirming && board.confirmation_key(ui) {
            ui.waker().wake();
            return Response::None;
        }
        let cancel = !confirming
            && (ui.input().secondary
                || (ui.input().preedit.is_empty() && ui.key_pressed(Key::Escape)));
        if (cancel || ui.input().pressed) && self.targets.escape() {
            ui.waker().wake();
            return Response::None;
        }
        if cancel {
            return Response::Clear;
        }
        if !confirming
            && !self.targets.active()
            && ui.input().preedit.is_empty()
            && ui.shortcut_pressed(Shortcut::command('s'))
            && let Some(image) = board.pin_selection()
        {
            return Response::Board(Output::Save(image));
        }
        let status = |r: &Reader| {
            (
                r.pending.is_some(),
                r.revealed.is_some(),
                r.inline.as_ref().map(Inline::running),
            )
        };
        let before = status(self);
        self.poll(ui);
        if status(self) != before {
            ui.waker().wake();
        }
        let (w, h) = ui.window_size();
        let mut response = Response::None;
        // A completely transparent Win32 layered pixel passes the mouse
        // through. The reference keeps alpha 2 even on unrecognized whitespace.
        ui.container(Style::stack().fill().bg(Color::hex(0).alpha(2. / 255.)))
            .children(|ui| {
                response = self.result_content(
                    ui,
                    board,
                    Rect::new(0., 0., w, h),
                    confirming || self.targets.active(),
                );
            });
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_cuts_only_intersecting_toolbar_and_picker_pixels() {
        let area = Rect::new(40., 20., 160., 80.);
        let frame = Frame::new(
            Rect::new(-1680., -50., 200., 100.),
            2.,
            area,
            1.25,
            vec![
                Rect::new(10., 10., 40., 18.5),
                Rect::new(110., 95., 127., 50.),
                Rect::new(100., 101., 40., 10.),
            ],
        );
        assert_eq!(frame.holes, [[0, 0, 13, 11], [87, 93, 200, 100]]);
    }
}
