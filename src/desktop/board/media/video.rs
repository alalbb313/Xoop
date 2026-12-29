//! Selection recorder. The presentation recorder already owns audio mixing,
//! animation encoding and file export. Keep the two front ends on that path.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop::board) enum Control {
    Play,
    Clock,
    Audio,
    Mic,
    Gif,
}
impl Control {
    pub(in crate::desktop::board) fn label(self) -> &'static str {
        match self {
            Self::Play => "开始或暂停录制",
            Self::Clock => "录制时长",
            Self::Audio => "录制系统声音",
            Self::Mic => "录制麦克风",
            Self::Gif => "录制动图",
        }
    }
    fn button(self) -> Option<Button> {
        Some(match self {
            Self::Play => Button::Play,
            Self::Clock => return None,
            Self::Audio => Button::Audio,
            Self::Mic => Button::Mic,
            Self::Gif => Button::Gif,
        })
    }
}
impl State {
    pub(in crate::desktop::board) fn for_preview(format: crate::desktop::AnimationFormat) -> Self {
        Self {
            gif_format: format,
            ..Default::default()
        }
    }
    pub(in crate::desktop::board) fn video_icon(&self, c: Control) -> (char, &'static str, bool) {
        c.button().map_or((' ', "", false), |b| b.glyph(self))
    }
    pub(in crate::desktop::board) fn clock_text(&self) -> String {
        let t = if self.gif && !self.recording() {
            600
        } else {
            self.elapsed()
        };
        format!("{:02}.{:02}", t / 60, t % 60)
    }
}
fn record_shortcut(
    recording: bool,
    pressed: impl Fn(Key) -> bool,
    command: impl Fn(char) -> bool,
) -> Option<Button> {
    if recording && pressed(Key::Escape) {
        Some(Button::Discard)
    } else if recording && (pressed(Key::Enter) || pressed(Key::Copy) || command('c')) {
        Some(Button::Done)
    } else if recording && command('s') {
        Some(Button::SaveVideo)
    } else if pressed(Key::Space) {
        Some(Button::Play)
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
fn input_rect(view: View, bounds: Region, r: Rect) -> Option<[u32; 4]> {
    let (left, top) = view.pixel((r.x, r.y));
    let (right, bottom) = view.pixel((r.right(), r.bottom()));
    let pixels = Region::between(
        bounds.clamp((left.floor(), top.floor())),
        bounds.clamp((right.ceil(), bottom.ceil())),
    )?;
    Some([pixels.x, pixels.y, pixels.w, pixels.h])
}

impl Board {
    // Recording owns the capture session, but an idle board is not a
    // modal editor. A paused recorder still has a live desktop behind it.
    pub(in crate::desktop) fn allows_window_management(&self) -> bool {
        self.media.recording()
            && (self.live_video() || (self.demo && self.dock.through))
            && !self.media.blocks_through()
            && !self.media.exit
            && self.drag.is_none()
            && self.text.is_none()
            && self.number.is_none()
            && !self.watermark.focused()
            && self.typography.popup.is_none()
            && self.typography.serial.is_none()
            && !self.palette
            && !self.backdrop.open
    }

    #[cfg(target_os = "macos")]
    pub(in crate::desktop) fn recording_handle(&self) -> Option<usize> {
        (self.mounted != 0 && self.allows_window_management()).then_some(self.mounted)
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(in crate::desktop) fn recording_window(&self) -> Option<(usize, [i32; 4])> {
        if self.mounted == 0 || !self.live_video() || !self.media.recording() {
            return None;
        }
        Some((self.mounted, self.screen_rect()?))
    }

    pub(in crate::desktop::board) fn live_video(&self) -> bool {
        self.primary == Tool::Record && self.selected.is_some() && !self.file
    }

    pub(in crate::desktop::board) fn video_desktop_open(&self) -> bool {
        self.live_video()
            && (self.media.recording() || self.dock.through)
            && !self.media.panel_open()
    }

    pub(in crate::desktop::board) fn video_locked(&self) -> bool {
        self.primary == Tool::Record
            && (self.media.recording() || self.media.dialog || self.dock.through)
    }
    pub(in crate::desktop::board) fn video_disabled(&self, t: Tool) -> bool {
        if self.primary != Tool::Record {
            return false;
        }
        match t {
            Tool::Video(c) => c.button().is_none_or(|b| self.media.disabled(b)),
            Tool::Save | Tool::Copy => !self.media.recording(),
            _ => false,
        }
    }
    pub(in crate::desktop::board) fn video_command(&mut self, tool: Tool) -> bool {
        if self.video_disabled(tool) {
            return true;
        }
        let button = match tool {
            Tool::Through => {
                self.demo_through();
                self.tool = Tool::Move;
                self.focused.clear();
                return true;
            }
            Tool::Video(c) => c.button(),
            Tool::Record => Some(Button::Play),
            Tool::Copy => Some(Button::Done),
            Tool::Save => Some(Button::SaveVideo),
            Tool::Cancel if self.media.recording() => Some(Button::Discard),
            _ => {
                if tool.annotation() || tool == Tool::Eraser {
                    self.stop_through();
                }
                return false;
            }
        };
        self.media.queued = button;
        true
    }
    pub(in crate::desktop::board) fn video_input(
        &mut self,
        ui: &mut Ui<'_>,
        bar: &Toolbar,
        pos: Option<Point>,
    ) -> bool {
        if self.media.finalizing() {
            self.media_input(ui, bar, pos);
            return true;
        }
        let mut consumed = false;
        if !self.media.confirm
            && !self.media.dialog
            && self.text.is_none()
            && self.drag.is_none()
            && self.number.is_none()
            && !self.watermark.focused()
            && let Some(key) = record_shortcut(
                self.media.recording(),
                |k| ui.key_pressed(k),
                |c| ui.shortcut_pressed(Shortcut::command(c)),
            )
        {
            consumed = true;
            if key == Button::Discard {
                if self.dock.through {
                    self.stop_through();
                } else {
                    self.media.confirm = true;
                    self.media.discard_recording = true;
                    self.media.press = None;
                }
                ui.request_repaint();
            } else {
                self.media.queued = Some(key);
            }
        }
        if let Some(action) = self.media.queued.take() {
            #[cfg(any(windows, target_os = "macos"))]
            if action == Button::Play
                && !self.media.recording()
                && !capture::exclude_overlay(self.mounted as _)
            {
                self.copy_error = Some(tr("录屏启动失败").into());
                return true;
            }
            self.media_action(ui, action);
        }
        // A shortcut opening the discard dialog must not also dismiss it.
        consumed || self.media_input(ui, bar, pos) || self.media.finalizing()
    }

    pub(in crate::desktop::board) fn dismiss_video_controls(
        &mut self,
        ui: &mut Ui<'_>,
        view: View,
    ) {
        // Leave the board alive to receive the file dialog and worker result,
        // without covering the user's desktop or retaining any input regions.
        #[cfg(windows)]
        {
            self.update_video_surface(ui, view, false);
            self.dock.keys.pass(true);
        }
        #[cfg(unix)]
        {
            let _ = view;
            #[cfg(target_os = "linux")]
            self.reset_recording_input();
            ui.set_click_through(true);
        }
    }

    #[cfg(any(windows, target_os = "linux", test))]
    pub(in crate::desktop::board) fn video_controls<'a>(
        &self,
        view: View,
        bar: &'a Toolbar,
    ) -> impl Iterator<Item = Rect> + 'a {
        let ink = self
            .selected
            .filter(|_| !self.dock.through)
            .map(|r| view.rect(r));
        bar.control_rects().chain(ink)
    }

    #[cfg(target_os = "linux")]
    pub(in crate::desktop::board) fn reset_recording_input(&mut self) {
        if let Some((id, _)) = self.media.input_region.take()
            && self.mounted == id
        {
            let _ = crate::platform::recording_input(id, None);
        }
    }

    #[cfg(target_os = "linux")]
    fn sync_recording_input(&mut self, view: View, bar: &Toolbar) -> bool {
        if self.mounted == 0 {
            return false;
        }
        let areas = self
            .video_controls(view, bar)
            .filter_map(|r| input_rect(view, self.full(), r))
            .collect::<Vec<_>>();
        if self
            .media
            .input_region
            .as_ref()
            .is_some_and(|(id, old)| *id == self.mounted && *old == areas)
        {
            return true;
        }
        if crate::platform::recording_input(self.mounted, Some(&areas)).is_err() {
            self.reset_recording_input();
            return false;
        }
        self.media.input_region = Some((self.mounted, areas));
        true
    }

    // Reconcile hit testing *after* handle() has moved the strip, changed
    // tools or opened a confirmation. Never expose the previous frame's gap.
    pub(in crate::desktop::board) fn sync_video_input(
        &mut self,
        ui: &mut Ui<'_>,
        view: View,
        bar: &Toolbar,
        pointer: Option<Point>,
    ) {
        #[cfg(windows)]
        {
            if self.mounted == 0 {
                return;
            }
            let full = self.full();
            let open = self.video_desktop_open().then_some(full);
            self.update_video_surface(ui, view, open.is_some());
            // An OS that refuses to exclude the second window must not
            // record the border. Reuse the protected board in that case.
            let fallback = open.is_some() && self.dock.through && !self.video_surface_active();
            let pass = fallback && self.drag.is_none() && !pointer.is_some_and(|p| bar.contains(p));
            let input_ready = self.dock.keys.pass(pass);
            if fallback {
                ui.request_repaint_after(Duration::from_millis(8));
            }
            // The owned strip is passive. In fallback mode the parent also
            // paints the tips, but only controls get a hit-test background.
            let mut controls = Vec::new();
            if open.is_some() {
                controls.extend(self.video_controls(view, bar));
                controls.extend(self.bar_host.inline_frame(bar, ui));
                if fallback
                    && input_ready
                    && let Some(crop) = self.selected
                {
                    controls.push(view.rect(crop));
                }
            }
            if !self
                .aperture
                .show(self.mounted, full, open, view.scale, &controls)
            {
                self.aperture
                    .show(self.mounted, full, None, view.scale, &[]);
                self.dock.keys.pass(false);
                self.dock.through = false;
                self.update_video_surface(ui, view, false);
                self.copy_error = Some(tr("操作失败").into());
            }
        }
        #[cfg(unix)]
        {
            let live = self.video_desktop_open();
            if live {
                ui.request_repaint_after(Duration::from_millis(8));
                // Native X11 hit testing works even when a click arrives
                // between two pointer samples or the frame rate drops.
                #[cfg(target_os = "linux")]
                if self.sync_recording_input(view, bar) {
                    return;
                }
            } else {
                #[cfg(target_os = "linux")]
                self.reset_recording_input();
            }
            let pass = live
                && self.drag.is_none()
                && pointer.is_some_and(|at| {
                    !bar.contains(at)
                        && (self.dock.through
                            || !self.selected.is_some_and(|r| inside(view.rect(r), at)))
                });
            ui.set_click_through(pass);
        }
    }
}

#[test]
fn recording_input_rounds_outward_and_clips_at_the_monitor_edge() {
    let full = Region {
        x: 0,
        y: 0,
        w: 2000,
        h: 1200,
    };
    let view = View::new((1000., 600.), full, false, 0.);
    assert_eq!(
        input_rect(view, full, Rect::new(-1., 0.25, 30.25, 40.)),
        Some([0, 0, 59, 81])
    );
    assert_eq!(
        input_rect(view, full, Rect::new(998., 596., 40., 20.)),
        Some([1996, 1192, 4, 8])
    );
    assert_eq!(
        input_rect(view, full, Rect::new(1001., 50., 40., 20.)),
        None
    );
}

#[test]
fn active_or_paused_recording_finishes_on_enter_and_copy() {
    for k in [Key::Enter, Key::Copy] {
        assert!(record_shortcut(true, |v| v == k, |_| false) == Some(Button::Done));
        assert!(record_shortcut(false, |v| v == k, |_| false).is_none());
    }
    assert!(record_shortcut(true, |_| false, |c| c == 'c') == Some(Button::Done));
    assert!(record_shortcut(true, |_| false, |c| c == 's') == Some(Button::SaveVideo));
    assert!(record_shortcut(true, |v| v == Key::Escape, |_| false) == Some(Button::Discard));
    assert!(record_shortcut(false, |v| v == Key::Space, |_| false) == Some(Button::Play));
}
