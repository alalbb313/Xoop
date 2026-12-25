use super::*;
use crate::desktop::rack;

// Only an explicit RackHang requires a working rack. QuickPin still owns the
// original content if the plugin isn't loaded or declines the item.
fn quick_destination(
    action: Action,
    prefer_rack: bool,
    content: Option<Content>,
    hang: impl FnOnce(&Content) -> bool,
) -> Result<Option<Content>> {
    let required = action == Action::RackHang;
    let content = content.context(if required {
        "无法挂到晾衣架"
    } else {
        "没有可贴出的内容"
    })?;
    if (required || prefer_rack) && hang(&content) {
        return Ok(None);
    }
    ensure!(!required, "无法挂到晾衣架");
    Ok(Some(content))
}

impl Studio {
    #[cfg(windows)]
    pub(in crate::desktop) fn release_session_hotkeys(&mut self) {
        if let Some(board) = &mut self.board {
            board.release_session_hotkeys();
        }
    }

    #[cfg(unix)]
    pub(in crate::desktop) fn session_bindings(
        &mut self,
    ) -> Option<crate::desktop::hotkeys::SessionBindings> {
        if self.picker.is_some() {
            return None;
        }
        self.board
            .as_mut()?
            .session_bindings(self.demo_options.demo_hotkeys)
    }

    pub(in crate::desktop) fn demo_shortcut(&mut self, chord: crate::desktop::Binding) -> bool {
        self.board
            .as_mut()
            .is_some_and(|board| board.demo_shortcut(chord))
    }

    pub fn open_image(&mut self, path: PathBuf, app: &mut AppControl<'_>) {
        if self.focus_picker() {
            return;
        }
        if self.snapshot.is_some() {
            return;
        }
        if self.busy() {
            app.focus_window(win("board"));
            return;
        }
        if let Err(e) = self.dispatch(app, Request::Open(path)) {
            self.notify(app, e.to_string());
        }
    }

    pub fn pin_content(
        &mut self,
        content: Content,
        anchor: Option<(i32, i32)>,
        app: &mut AppControl<'_>,
    ) {
        self.try_pin_content(content, anchor, app);
    }
    pub(in crate::desktop) fn try_pin_content(
        &mut self,
        content: Content,
        anchor: Option<(i32, i32)>,
        app: &mut AppControl<'_>,
    ) -> bool {
        if let Err(e) = self.pins.content(app, content, anchor) {
            self.notify(app, e.to_string());
            return false;
        }
        true
    }

    // Quick pin and the toolbar pin use the same visible translation.
    // RackHang always sends the underlying selection to the rack.
    pub(super) fn quick_selection(&mut self, action: Action) -> Option<RgbaImage> {
        let board = self.board.as_mut()?;
        match action {
            Action::QuickPin => self
                .reader
                .as_ref()
                .and_then(reader::Reader::translated_pixels)
                .or_else(|| board.pin_selection()),
            Action::RackHang => board.pin_selection(),
            _ => None,
        }
    }

    fn quick(&mut self, app: &mut AppControl<'_>, action: Action) -> Result<()> {
        ensure!(
            action != Action::RackHang || rack::enabled(),
            "无法挂到晾衣架"
        );
        if let Some(image) = self.quick_selection(action) {
            if action == Action::RackHang {
                ensure!(rack::hang(&Content::Image(image)), "无法挂到晾衣架");
            } else {
                self.dispatch(app, Request::Output(Output::Pin(image)))?;
            }
            return Ok(());
        }
        // UI Automation and shell COM queries must never block CPUI's owner
        // thread. Read the clipboard only if these yielded no selection.
        if self.quick.is_none() {
            let cursor = floating::cursor();
            let (send, recv) = mpsc::channel();
            let wake = app.waker();
            thread::Builder::new()
                .name("Xoop selection".into())
                .spawn(move || {
                    let _ = send.send(selection::foreground());
                    wake.wake();
                })?;
            self.quick = Some(QuickRequest {
                action,
                selection: recv,
                cursor,
            });
        }
        Ok(())
    }

    pub(super) fn poll_quick(&mut self, app: &mut AppControl<'_>) {
        let Some(pending) = &self.quick else {
            return;
        };
        let action = pending.action;
        let cursor = pending.cursor;
        let result = match pending.selection.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        self.quick = None;
        if action == Action::Translate {
            self.ocr = None;
            self.text = if let Some(Content::Text(text)) = result {
                text
            } else {
                String::new()
            };
            self.translate = true;
            app.open_window(win("text"), self.floats.open_at(true, cursor));
            return;
        }
        // Settings and plugin lifetime can change while the foreground
        // selection is being read on the worker thread.
        match quick_destination(
            action,
            self.quick_pin_to_rack && rack::enabled(),
            result.or_else(history::current),
            |content| {
                if action == Action::QuickPin {
                    rack::quick_pin(content)
                } else {
                    rack::hang(content)
                }
            },
        ) {
            Ok(Some(content)) => self.pin_content(content, None, app),
            Ok(None) => {}
            Err(error) => self.notify(app, error.to_string()),
        }
    }

    pub(super) fn schedule(
        &mut self,
        app: &AppControl<'_>,
        delay: Duration,
        work: Delayed,
    ) -> Result<()> {
        if self.delayed.is_some() {
            return Ok(());
        }
        let until = Instant::now() + delay;
        let wake = app.waker();
        // Timers wake CPUI even when all windows are hidden in the tray.
        thread::Builder::new()
            .name("Xoop capture delay".into())
            .spawn(move || {
                thread::sleep(until.saturating_duration_since(Instant::now()));
                wake.wake();
            })?;
        self.delayed = Some((until, work));
        Ok(())
    }

    pub fn action(
        &mut self,
        action: Action,
        target: Option<(usize, usize)>,
        app: &mut AppControl<'_>,
    ) {
        if let Err(e) = self.run(action, target, app) {
            self.notify(app, e.to_string());
        }
    }

    fn run(
        &mut self,
        action: Action,
        mut target: Option<(usize, usize)>,
        app: &mut AppControl<'_>,
    ) -> Result<()> {
        if self.focus_picker() {
            return Ok(());
        }
        // Close ephemeral panels before taking pixels. Window changes are
        // applied when update returns, so defer an immediate capture one tick.
        let mut closed = self.rack_popup.is_some();
        if closed {
            // Alt+V switches from the rack bubble to the full panel. The
            // bubble still owns focus until CPUI applies the close request.
            if action == Action::Clipboard {
                target.get_or_insert((self.history.paste_target, self.history.paste_focus));
            }
            self.close_rack_popup(app);
        }
        for (name, toggle) in [("history", Action::Clipboard), ("text", Action::Translate)] {
            if app.windows().contains(&win(name)) && (name == "history" || self.translate) {
                if name == "history" {
                    self.history.close_panel();
                }
                app.close_window(win(name));
                closed = true;
                if action == toggle {
                    return Ok(());
                }
            }
        }
        match action {
            Action::QuickPin | Action::RackHang => {
                return self.quick(app, action);
            }
            Action::TogglePins => {
                self.pins.toggle(app);
                return Ok(());
            }
            Action::RestorePin => return self.pins.restore(app),
            Action::Folder => return open(&capture_dir()?.to_string_lossy()),
            Action::Video if self.recording.is_some() => return self.dispatch(app, Request::Stop),
            _ => {}
        }
        if let Some(board) = self.board.as_mut()
            && board.session_key(action)
        {
            app.focus_window(win("board"));
            app.waker().wake();
            return Ok(());
        }
        if self.snapshot.is_some() {
            return Ok(());
        }
        if self.busy() {
            app.focus_window(win("board"));
            return Ok(());
        }
        if self.delayed.is_some() {
            return Ok(());
        }
        match action {
            Action::Delay => {
                self.hide_for_capture(app)?;
                self.schedule(
                    app,
                    Duration::from_secs(u64::from(self.delay_seconds.max(1))),
                    Delayed::Capture(Action::Capture),
                )?;
            }
            Action::Clipboard => {
                if self.history_enabled {
                    // A native close can bypass the panel's own dismiss path.
                    self.history.close_panel();
                    (self.history.paste_target, self.history.paste_focus) =
                        target.unwrap_or_else(floating::foreground);
                    app.open_window(win("history"), self.floats.open(false));
                }
            }
            Action::Translate => return self.quick(app, action),
            Action::Edit => {
                self.picker = Some(picture::Picker::start(self.owner, None, app.waker())?);
            }
            Action::Recall => {
                let image = self.recent.latest().context("没有可回溯的截图")?;
                self.dispatch(app, Request::Edit(image))?;
            }
            Action::CaptureHistory => {
                if app.windows().contains(&win("recent")) {
                    app.close_window(win("recent"));
                } else if self.recall_enabled {
                    app.open_window(
                        win("recent"),
                        panel("截图历史", 620., 530.).min_size(510., 280.),
                    );
                }
            }
            Action::Collage => {
                if app.windows().contains(&win("collage")) {
                    app.focus_window(win("collage"));
                } else {
                    app.open_window(
                        win("collage"),
                        panel("图片编辑", 1100., 690.).min_size(550., 420.),
                    );
                }
            }
            Action::Capture
            | Action::Focused
            | Action::Repeat
            | Action::SilentFullscreen
            | Action::Fullscreen
            | Action::Pin
            | Action::Long
            | Action::Ocr
            | Action::Video
            | Action::Demo => {
                if self.hide_for_capture(app)? || closed {
                    self.schedule(app, Duration::from_millis(100), Delayed::Capture(action))?;
                } else {
                    self.capture(app, action)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_pin_falls_back_but_explicit_rack_hang_does_not() {
        let content = || Some(Content::Text("sample".into()));
        for prefer_rack in [false, true] {
            let result = quick_destination(Action::QuickPin, prefer_rack, content(), |_| {
                assert!(prefer_rack);
                false
            })
            .unwrap();
            assert!(matches!(result, Some(Content::Text(t)) if t == "sample"));
        }
        assert!(
            quick_destination(Action::QuickPin, true, content(), |_| true)
                .unwrap()
                .is_none()
        );
        assert!(quick_destination(Action::RackHang, false, content(), |_| false).is_err());
        assert!(
            quick_destination(Action::RackHang, false, content(), |_| true)
                .unwrap()
                .is_none()
        );
        assert!(quick_destination(Action::QuickPin, true, None, |_| panic!()).is_err());
    }
}
