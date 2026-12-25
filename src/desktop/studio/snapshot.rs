//! Capture I/O belongs on the worker. Only the accepted result is mounted,
//! on the CPUI thread. Dropping Pending on disable discards late results.
use super::{
    Action, AppControl, Origin, Result, Studio, capture, history, mpsc, thread, visibility, win,
};
use anyhow::Context;
use image::RgbaImage;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Plan {
    Select(Action, Option<[i32; 4]>),
    Copy([i32; 4]),
}

fn plan(action: Action, rect: Option<[i32; 4]>, silent: bool) -> Plan {
    match (rect, silent) {
        (None, _) => Plan::Select(action, None),
        (Some(region), true) => Plan::Copy(region),
        (Some(region), false) => Plan::Select(
            if action == Action::SilentFullscreen {
                Action::Fullscreen
            } else {
                Action::Capture
            },
            Some(region),
        ),
    }
}

enum Frame {
    Board(capture::Frozen, Action, Option<[i32; 4]>),
    Copy(RgbaImage, [i32; 4]),
}

impl Plan {
    fn read(self, black: bool, show_cursor: bool) -> Result<Frame> {
        Ok(match self {
            Plan::Select(action, preset) => {
                let cursor = !matches!(action, Action::Demo | Action::Long | Action::Video);
                let snapshot = capture::freeze(action == Action::Demo, cursor, black)?;
                Frame::Board(snapshot, action, preset)
            }
            Plan::Copy(rect) => {
                // Silent captures bypass the board, including its cursor layer.
                let cursor = show_cursor.then(capture::cursor_image).flatten();
                let mut pixels = capture::region(rect)?;
                if let Some((x, y, image)) = cursor {
                    overlay_cursor(&mut pixels, rect, x, y, &image);
                }
                Frame::Copy(pixels, rect)
            }
        })
    }
}

fn overlay_cursor(pixels: &mut RgbaImage, rect: [i32; 4], x: i32, y: i32, cursor: &RgbaImage) {
    image::imageops::overlay(
        pixels,
        cursor,
        i64::from(x) - i64::from(rect[0]),
        i64::from(y) - i64::from(rect[1]),
    );
}

pub(super) struct Pending(Stage);

enum Stage {
    WaitingForDesktop(Action),
    Reading(mpsc::Receiver<Result<Frame>>),
}

impl Studio {
    pub(super) fn capture(&mut self, app: &mut AppControl<'_>, action: Action) -> Result<()> {
        if self.snapshot.is_some() {
            return Ok(());
        }
        if self.board.is_some() {
            app.focus_window(win("board"));
            return Ok(());
        }
        // Settings may have been reopened from the tray during a countdown.
        // Resolve the foreground after hiding Xoop, before mounting any overlay.
        if self.hide_for_capture(app)? {
            // A login helper has no MAIN HWND. Without an HWND, only an
            // applied CPUI hide can establish that the screen is safe to read.
            #[cfg(windows)]
            super::ensure!(
                !app.is_window_visible(super::Window::MAIN)
                    || !crate::platform::settings_hwnd().is_null(),
                "无法读取屏幕画面"
            );
        }
        if self.waiting_for_desktop(app) {
            // Resolve the foreground only once CPUI has applied the hides.
            self.snapshot = Some(Pending(Stage::WaitingForDesktop(action)));
            return Ok(());
        }
        self.start_snapshot(app, action, false)
    }

    fn waiting_for_desktop(&self, app: &AppControl<'_>) -> bool {
        crate::desktop::rack::surface_open(app)
            || (cfg!(unix)
                && self.settings_hold.is_some()
                && app.is_window_visible(super::Window::MAIN)
                && !app.is_window_minimized(super::Window::MAIN))
    }

    fn start_snapshot(
        &mut self,
        app: &AppControl<'_>,
        action: Action,
        rack_closed: bool,
    ) -> Result<()> {
        let rect = match action {
            Action::Repeat => Some(
                self.last_rect
                    .and_then(capture::clip_to_desktop)
                    .context("没有可重复的选区")?,
            ),
            Action::Focused => Some(capture::focused(self.owner).context("未找到前台窗口")?),
            Action::SilentFullscreen => Some(capture::desktop_rect()),
            _ => None,
        };
        let request = plan(action, rect, self.silent_capture);
        let hidden = self.settings_hold.is_some();
        let black = self.demo_background == crate::desktop::CanvasBackground::Black;
        let show_cursor = self.demo_options.toolbar.initial.cursor;
        let (tx, rx) = mpsc::channel();
        let wake = app.waker();
        thread::Builder::new()
            .name("Xoop capture".into())
            .spawn(move || {
                let frame = visibility::read_hidden(hidden, rack_closed, || {
                    request.read(black, show_cursor)
                });
                if tx.send(frame).is_ok() {
                    wake.wake();
                }
            })?;
        self.snapshot = Some(Pending(Stage::Reading(rx)));
        Ok(())
    }

    pub(super) fn poll_snapshot(&mut self, app: &mut AppControl<'_>) -> Result<()> {
        let rx = match &self.snapshot {
            None => return Ok(()),
            Some(Pending(Stage::WaitingForDesktop(action))) => {
                if self.waiting_for_desktop(app) {
                    return Ok(());
                }
                let action = *action;
                self.snapshot = None;
                return self.start_snapshot(app, action, true);
            }
            Some(Pending(Stage::Reading(rx))) => rx,
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Ok(()),
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("无法读取屏幕画面")),
        };
        self.snapshot = None;
        match result? {
            Frame::Board(image, action, preset) => {
                let (shot, cursor) = image.activate();
                self.board(app, shot, action, false)?;
                if let Some(board) = &mut self.board {
                    board.captured_cursor(cursor);
                    if let Some(rect) = preset {
                        board.preselect(rect);
                    } else {
                        board.await_first_frame();
                    }
                }
            }
            Frame::Copy(pixels, rect) => {
                let owner = self.owner;
                self.complete_capture(pixels, Origin::Capture(Some(rect)), |img| {
                    history::copy_pixels(owner, img.width(), img.height(), img.as_raw())
                        .context("操作失败")
                })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_capture_clips_the_pointer_to_the_region_on_a_secondary_monitor() {
        let mut pixels = RgbaImage::new(4, 3);
        let cursor = RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]));
        let rect = [-900, 12, 4, 3];
        overlay_cursor(&mut pixels, rect, -901, 14, &cursor);
        assert_eq!(pixels.get_pixel(0, 2), cursor.get_pixel(1, 0));
        overlay_cursor(&mut pixels, rect, 12, 14, &cursor);
        assert_eq!(pixels.pixels().filter(|pixel| pixel[3] != 0).count(), 1);
    }

    #[test]
    fn waiting_for_the_rack_blocks_reopening_without_hiding_settings() {
        let mut studio = Studio {
            snapshot: Some(Pending(Stage::WaitingForDesktop(Action::Capture))),
            ..Default::default()
        };
        assert!(studio.busy() && studio.suspend_rack());
        assert!(studio.settings_hold.is_none());
        studio.snapshot = None;
        assert!(!studio.suspend_rack());
    }

    #[test]
    fn pending_capture_keeps_settings_hidden_and_failure_restores_once() {
        let (tx, rx) = mpsc::channel();
        let mut studio = Studio {
            hide_settings: true,
            snapshot: Some(Pending(Stage::Reading(rx))),
            ..Default::default()
        };
        cpui::doctest::update(|app| {
            studio.hide_for_capture(app).unwrap();
            studio.update(app);
            studio.finish_capture_update(app);
            assert!(studio.settings_hold.is_some() && studio.busy());
            drop(tx);
            studio.update(app);
            assert!(studio.settings_hold.is_some() && !studio.busy());
            studio.finish_capture_update(app);
            assert!(studio.settings_hold.is_none());
            #[cfg(windows)]
            assert!(!crate::platform::Tray::capture_active());
            studio.update(app);
            studio.finish_capture_update(app);
            assert!(studio.settings_hold.is_none());
        });
    }

    #[test]
    fn interactive_capture_always_starts_without_a_selection() {
        for silent in [true, false] {
            for action in [
                Action::Capture,
                Action::Ocr,
                Action::Pin,
                Action::Long,
                Action::Video,
            ] {
                assert_eq!(plan(action, None, silent), Plan::Select(action, None));
            }
        }
    }

    #[test]
    fn only_a_preset_can_copy_without_a_board() {
        let r = [-240, 14, 470, 240];
        for action in [Action::Repeat, Action::Focused, Action::SilentFullscreen] {
            assert_eq!(plan(action, Some(r), true), Plan::Copy(r));
            let Plan::Select(mode, Some(region)) = plan(action, Some(r), false) else {
                panic!()
            };
            assert_eq!(region, r);
            assert_eq!(
                mode == Action::Fullscreen,
                action == Action::SilentFullscreen
            );
        }
    }
}
