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
        if self.gif && matches!(c, Control::Audio | Control::Mic) {
            return (
                if c == Control::Audio {
                    '\u{e644}'
                } else {
                    '\u{e63b}'
                },
                c.label(),
                false,
            );
        }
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

impl Board {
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
        let busy = consumed || self.media_input(ui, bar, pos);
        #[cfg(windows)]
        {
            let full = self.full();
            let scale = View::new(ui.window_size(), full, false, 0.).scale;
            let open = if self.dock.through {
                self.selected
            } else {
                None
            };
            if !self
                .aperture
                .show(self.mounted, full, open, scale, &[bar.bounds()])
            {
                self.dock.through = false;
                self.copy_error = Some(tr("操作失败").into());
            }
            if self.media.closing.is_some() {
                return true;
            }
        }
        #[cfg(unix)]
        {
            let open = self.dock.through
                && self.selected.is_some_and(|r| {
                    let view = View::new(ui.window_size(), self.full(), false, 0.);
                    pos.is_some_and(|at| inside(view.rect(r), at) && !bar.contains(at))
                });
            ui.set_click_through(open);
            if self.dock.through {
                ui.request_repaint_after(Duration::from_millis(8));
            }
            if self.media.closing.is_some() {
                return true;
            }
        }
        busy
    }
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
