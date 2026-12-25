//! ToolQrcode uses a separate, owned tool window above the capture.
//! The editor owns the data. A popup never owns another screenshot or editor.
use super::{
    Board, Output, Point, Ui,
    card::{Action, Geometry},
    tr,
};
use cpui::{AppControl, Key, Options, Window};

pub(in crate::desktop) fn id() -> Window {
    Window::named("xoop-qr-result")
}

#[derive(Clone, Copy)]
pub(super) struct Popup {
    parent: Window,
    geometry: Geometry,
    physical: [i32; 4],
    logical: Point,
    opened: bool,
    painted: bool,
}

impl Popup {
    fn options(self) -> Options {
        Options::new(format!("Xoop · {}", tr("二维码内容")))
            .parent(self.parent)
            .size(280., 86.)
            .position(self.logical.0, self.logical.1)
            .min_size(1., 1.)
            .decorations(false)
            .transparent(true)
            .skip_taskbar(true)
            .always_on_top(true)
            .resizable(false)
            .focused(false)
    }

    fn bounds(geometry: Geometry, origin: (i32, i32), scale: f32) -> [i32; 4] {
        let r = geometry.window();
        [
            origin.0.saturating_add((r.x * scale).round() as i32),
            origin.1.saturating_add((r.y * scale).round() as i32),
            (r.w * scale).round().max(1.) as i32,
            (r.h * scale).round().max(1.) as i32,
        ]
    }
}

impl super::Scan {
    // Update on the capture window's frame. Use a single CPUI window id even
    // when the user jumps directly from one symbol to another.
    pub(super) fn detach_card(&mut self, ui: &mut Ui<'_>, geometry: Geometry) -> bool {
        #[cfg(windows)]
        let origin = native::origin(ui);
        #[cfg(target_os = "linux")]
        let origin = ui.window_position().map(|(x, y)| {
            let (w, h) = ui.window_size();
            let bounds =
                crate::platform::refresh::physical_frame(ui, crate::layout::Rect::new(x, y, w, h));
            (bounds.x.round() as i32, bounds.y.round() as i32)
        });
        #[cfg(target_os = "macos")]
        let origin = ui.window_position().map(|(x, y)| {
            (
                (x * ui.scale_factor()).round() as i32,
                (y * ui.scale_factor()).round() as i32,
            )
        });
        if !self.inline
            && let Some(origin) = origin
        {
            let scale = ui.scale_factor();
            let physical = Popup::bounds(geometry, origin, scale);
            #[cfg(target_os = "linux")]
            let logical = {
                let [x, y, w, h] = physical.map(|n| n as f32);
                let r = crate::platform::refresh::logical_frame(
                    ui,
                    crate::layout::Rect::new(x, y, w, h),
                );
                (r.x, r.y)
            };
            #[cfg(not(target_os = "linux"))]
            let logical = {
                let frame = geometry.window();
                let host = ui
                    .window_position()
                    .unwrap_or((origin.0 as f32 / scale, origin.1 as f32 / scale));
                (host.0 + frame.x, host.1 + frame.y)
            };
            let changed = self.popup.as_ref().is_none_or(|p| p.physical != physical);
            self.popup = Some(Popup {
                parent: ui.window(),
                geometry,
                physical,
                logical,
                opened: self.popup.is_some_and(|p| p.opened),
                painted: self.popup.is_some_and(|p| p.painted),
            });
            if changed {
                ui.waker().wake();
            }
            return true;
        }
        false
    }
}

impl Board {
    pub(in crate::desktop) fn sync_qr_window(&mut self, app: &mut AppControl<'_>) {
        let open = app.windows().contains(&id());
        let Some(popup) = self.scan.popup.as_mut() else {
            if open {
                app.close_window(id());
            }
            return;
        };
        if open {
            popup.opened = true;
        } else if !popup.opened {
            app.open_window(id(), popup.options());
            popup.opened = true;
        } else {
            if popup.painted {
                // Alt+F4 on the tool window only closes the result.
                self.scan.dismiss();
            } else {
                // If creation failed, keep the same card usable in the editor.
                self.scan.inline = true;
                self.scan.popup = None;
            }
            app.waker().wake();
        }
    }

    pub(in crate::desktop) fn qr_window_ui(&mut self, ui: &mut Ui<'_>) -> Option<Output> {
        let (Some(popup), Some(card)) = (&mut self.scan.popup, &mut self.scan.card) else {
            ui.close_window();
            return None;
        };
        #[cfg(windows)]
        native::mount(ui, popup.physical, card.is_link(), !popup.painted);
        #[cfg(unix)]
        {
            #[cfg(target_os = "macos")]
            let frame = popup.geometry.window();
            #[cfg(target_os = "linux")]
            let frame = {
                let [x, y, w, h] = popup.physical.map(|n| n as f32);
                crate::platform::refresh::logical_frame(ui, crate::layout::Rect::new(x, y, w, h))
            };
            let size = ui.window_size();
            if !popup.painted || (size.0 - frame.w).abs() > 1. || (size.1 - frame.h).abs() > 1. {
                ui.set_window_size(frame.w, frame.h);
            }
            if ui.window_position().is_none_or(|(x, y)| {
                (x - popup.logical.0).abs() > 1. || (y - popup.logical.1).abs() > 1.
            }) {
                ui.set_window_position(popup.logical.0, popup.logical.1);
            }
        }
        popup.painted = true;
        let size = ui.window_size();
        if size.0 < 1. || size.1 < 1. {
            return None;
        }
        let g = popup.geometry.local(size);
        let point = ui.pointer();
        let action = if ui.key_pressed(Key::Escape) || ui.input().secondary {
            Action::Dismiss
        } else {
            card.input(ui, g, point, None)
        };
        card.paint(ui, g, point, &self.appearance);
        let result = self.apply_qr_action(ui, action);
        if self.scan.card.is_none() {
            ui.close_window();
            ui.waker().wake();
        }
        result
    }
}

#[cfg(windows)]
mod native {
    use super::Ui;
    use crate::desktop::window_hwnd;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute},
            Gdi::ClientToScreen,
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    };

    pub(super) fn origin(ui: &Ui<'_>) -> Option<(i32, i32)> {
        let hwnd = window_hwnd(ui)?;
        let mut pt = POINT::default();
        (unsafe { ClientToScreen(hwnd, &mut pt) } != 0).then_some((pt.x, pt.y))
    }

    unsafe extern "system" fn activation(
        hwnd: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
        id: usize,
        link: usize,
    ) -> LRESULT {
        if msg == WM_MOUSEACTIVATE && link != 0 {
            return MA_NOACTIVATE as LRESULT;
        }
        if msg == WM_NCDESTROY {
            unsafe { RemoveWindowSubclass(hwnd, Some(activation), id) };
        }
        unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
    }

    pub(super) fn mount(ui: &mut Ui<'_>, [x, y, w, h]: [i32; 4], link: bool, first: bool) {
        let Some(hwnd) = window_hwnd(ui) else {
            return;
        };
        // CPUI reveals its HWND after the first frame. Preserve layered window
        // flags and re-check styles after that transition, without stealing focus.
        unsafe {
            if first {
                let off = 1i32;
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TRANSITIONS_FORCEDISABLED as _,
                    (&raw const off).cast(),
                    size_of::<i32>() as _,
                );
                SetWindowSubclass(hwnd, Some(activation), 1, link as usize);
                ui.request_repaint();
            }
            let old = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let mut style = (old | WS_EX_TOOLWINDOW) & !(WS_EX_APPWINDOW | WS_EX_NOACTIVATE);
            if link {
                style |= WS_EX_NOACTIVATE;
            }
            let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            if old != style {
                SetWindowLongW(hwnd, GWL_EXSTYLE, style as _);
                flags |= SWP_FRAMECHANGED;
            }
            let mut r = RECT::default();
            if first
                || old != style
                || GetWindowRect(hwnd, &mut r) == 0
                || [r.left, r.top, r.right - r.left, r.bottom - r.top] != [x, y, w, h]
            {
                SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, flags);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Action as CaptureAction, capture::Shot};
    use cpui::{Context, Offscreen, Theme};
    use image::{Rgba, RgbaImage};
    use qrcodegen::{QrCode, QrCodeEcc};
    use std::time::{Duration, Instant};

    const URL: &str = "https://github.com/alalbb313/Xoop";
    const SELECTION: [i32; 4] = [58, 34, 804, 406];

    struct Capture(Board, Option<Output>, bool);
    impl cpui::App for Capture {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let output = if self.2 {
                self.0.qr_window_ui(ui)
            } else {
                self.0.ui(ui)
            };
            if let Some(output) = output {
                self.1 = Some(output);
            }
        }
    }

    fn child_frame(app: &mut Capture, cx: &mut Context, screen: &mut Offscreen) {
        app.2 = true;
        cx.frame(screen, app);
        app.2 = false;
    }

    fn sample(payload: Option<&str>, auto: bool) -> (Capture, Context, Offscreen) {
        let mut rgba = RgbaImage::from_pixel(920, 560, Rgba([232, 238, 245, 255]));
        if let Some(text) = payload {
            let code = QrCode::encode_text(text, QrCodeEcc::Medium).unwrap();
            let size = (code.size() as u32 + 8) * 8;
            let qr = RgbaImage::from_fn(size, size, |x, y| {
                if code.get_module((x / 8) as i32 - 4, (y / 8) as i32 - 4) {
                    Rgba([26, 38, 53, 255])
                } else {
                    Rgba([255; 4])
                }
            });
            image::imageops::overlay(
                &mut rgba,
                &qr,
                460 - size as i64 / 2,
                if auto { 250 - size as i64 / 2 } else { 45 },
            );
        }
        let mut board =
            Board::new(Shot { x: 0, y: 0, rgba }, CaptureAction::Capture, false).unwrap();
        board.auto_qr = auto;
        board.preselect(SELECTION);
        (
            Capture(board, None, false),
            Context::new(Theme::light()),
            Offscreen::new_transparent(920., 560., 1.).unwrap(),
        )
    }

    fn ready(app: &mut Capture, cx: &mut Context, screen: &mut Offscreen) {
        let start = Instant::now();
        loop {
            cx.frame(screen, app);
            if app.0.scan.card.is_some() || app.0.scan.visible() {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "no QR result");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn click(app: &mut Capture, cx: &mut Context, screen: &mut Offscreen, point: Point) {
        cx.input.pointer = Some(point);
        cx.input.pressed = true;
        cx.input.down = true;
        cx.frame(screen, app);
        cx.input.down = false;
        cx.input.released = true;
        cx.frame(screen, app);
    }

    fn detach(app: &mut Capture) -> Geometry {
        use super::super::{Toolbar, View};
        let board = &mut app.0;
        let size = (920., 560.);
        let view = View::new(
            size,
            board.full(),
            board.file,
            Toolbar::new(board, size).panel.h,
        );
        let geometry = board.scan.geometry(&board.dock, view, size).unwrap();
        board.scan.popup = Some(Popup {
            parent: Window::MAIN,
            geometry,
            physical: Popup::bounds(geometry, (0, 0), 1.),
            logical: (geometry.window().x, geometry.window().y),
            opened: true,
            painted: false,
        });
        geometry
    }

    #[test]
    fn auto_badge_toggles_child_and_outside_click_does_not_move_crop() {
        let (mut app, mut cx, mut screen) = sample(Some(URL), true);
        ready(&mut app, &mut cx, &mut screen);
        let center = app.0.scan.codes[0].center;
        assert!(app.0.over_qr_badge((920., 560.), center));
        click(&mut app, &mut cx, &mut screen, center);
        assert_eq!(
            app.0.scan.card.as_ref().unwrap().link().unwrap().as_str(),
            URL
        );
        let g = detach(&mut app);
        let bounds = Popup::bounds(g, (-1920, -300), 1.5);
        assert!(bounds[0] < 0 && bounds[1] < 0);
        assert_eq!(&bounds[2..], &[420, 129]);
        let mut child = Offscreen::new_transparent(280., 86., 1.5).unwrap();
        let mut child_cx = Context::new(Theme::light());
        child_cx.input.pointer = Some((44., 18.));
        child_frame(&mut app, &mut child_cx, &mut child);
        let frame = child.snapshot();
        assert_eq!(frame.pixels[0] >> 24, 0);
        assert!(frame.pixels[48 * 420 + 200] >> 24 > 200);
        assert!(frame.pixels[121 * 420 + 210] >> 24 > 100);
        assert!(app.1.is_none());
        click(&mut app, &mut cx, &mut screen, center);
        assert!(app.0.scan.card.is_none() && app.0.scan.popup.is_none());
        click(&mut app, &mut cx, &mut screen, center);
        detach(&mut app);
        click(&mut app, &mut cx, &mut screen, (148., 325.));
        assert!(app.0.scan.card.is_none() && app.0.scan.popup.is_none());
        assert_eq!(app.0.screen_rect(), Some(SELECTION));
        assert!(app.0.drag.is_none() && app.1.is_none());
    }

    #[test]
    fn manual_shortcut_works_without_auto_and_escape_closes_only_the_result() {
        let (mut app, mut cx, mut screen) = sample(Some("Xoop sample"), false);
        cx.input.text.push('q');
        ready(&mut app, &mut cx, &mut screen);
        assert_eq!(app.0.scan.card.as_ref().unwrap().text, "Xoop sample");
        let g = detach(&mut app);
        assert_eq!(g.body.y - g.window().y, 6.);
        let mut child = Offscreen::new_transparent(280., 86., 1.).unwrap();
        let mut child_cx = Context::new(Theme::dark());
        child_frame(&mut app, &mut child_cx, &mut child);
        assert!(child.snapshot().pixels[4 * 280 + 140] >> 24 > 100);
        child_cx.input.push_key(Key::Escape);
        child_frame(&mut app, &mut child_cx, &mut child);
        assert!(app.0.scan.card.is_none() && app.0.scan.popup.is_none());
        assert!(app.1.is_none());
        assert_eq!(app.0.screen_rect(), Some(SELECTION));
    }

    #[test]
    fn empty_result_finishes_without_exporting_an_image_or_opening_a_link() {
        let (mut app, mut cx, mut screen) = sample(None, false);
        cx.input.text.push('q');
        ready(&mut app, &mut cx, &mut screen);
        assert!(app.0.scan.card.as_ref().unwrap().text.is_empty());
        detach(&mut app);
        cx.input.push_key(Key::Enter);
        cx.frame(&mut screen, &mut app);
        assert!(matches!(app.1, Some(Output::QrComplete(None))));
    }

    #[test]
    fn early_copy_waits_for_the_decoder_and_escape_discards_a_late_result() {
        for cancel in [true, false] {
            let (mut app, mut cx, mut screen) = sample(None, false);
            let (tx, rx) = std::sync::mpsc::channel();
            app.0.scan.pending = Some(super::super::Request {
                region: app.0.selected.unwrap(),
                manual: true,
                copy_when_ready: false,
                results: rx,
            });
            cx.input.push_key(Key::Copy);
            cx.frame(&mut screen, &mut app);
            assert!(app.1.is_none());
            assert!(app.0.scan.pending.as_ref().unwrap().copy_when_ready);
            if cancel {
                cx.input.push_key(Key::Escape);
                cx.frame(&mut screen, &mut app);
                assert!(tx.send(vec![]).is_err());
                assert!(app.1.is_none() && app.0.scan.card.is_none());
            } else {
                tx.send(vec![]).unwrap();
                cx.frame(&mut screen, &mut app);
                assert!(matches!(app.1, Some(Output::QrComplete(None))));
            }
        }
    }

    #[test]
    fn save_shortcut_still_reaches_editor_behind_a_link() {
        let (mut app, mut cx, mut screen) = sample(Some(URL), false);
        cx.input.text.push('q');
        ready(&mut app, &mut cx, &mut screen);
        detach(&mut app);
        assert!(app.0.scan.card.as_ref().unwrap().is_link());
        cx.input.push_shortcut(cpui::Shortcut::command('s'));
        cx.frame(&mut screen, &mut app);
        assert!(matches!(app.1, Some(Output::Save(_))));
        assert!(app.0.scan.card.is_none() && app.0.scan.popup.is_none());
    }
}
