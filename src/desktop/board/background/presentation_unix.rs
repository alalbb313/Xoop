//! Attach only to an unambiguous full-screen slide show. Never send PageUp /
//! PageDown to the foreground app when the recorded presentation disappears.
use super::*;
use capture::WindowHit;

#[derive(Default)]
pub(super) struct Presentation {
    active: Option<(WindowHit, bool)>,
    waiting: Option<Opening>,
    check: Option<Instant>,
    lowered: bool,
}
struct Opening {
    existing: Vec<WindowHit>,
    deadline: Instant,
    failure: mpsc::Receiver<()>,
}
fn presenter(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "com.microsoft.powerpoint"
            | "com.apple.iwork.keynote"
            | "com.kingsoft.wpsoffice.mac"
            | "org.libreoffice.script"
            | "org.libreoffice"
            | "libreoffice-impress"
            | "soffice"
            | "wpp"
            | "wpspresentation"
            | "wps-office-wpp"
            | "wps-office-presentation"
    )
}
#[cfg(target_os = "macos")]
fn known_owner(hit: WindowHit) -> bool {
    objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(hit.pid as i32)
        .and_then(|app| app.bundleIdentifier())
        .is_some_and(|id| presenter(&id.to_string()))
}
#[cfg(target_os = "linux")]
fn known_owner(hit: WindowHit) -> bool {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let Ok((conn, _)) = x11rb::connect(None) else {
        return false;
    };
    let Ok(cookie) = conn.get_property(
        false,
        hit.hwnd as u32,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        0,
        256,
    ) else {
        return false;
    };
    cookie.reply().is_ok_and(|property| {
        property
            .value
            .split(|b| *b == 0)
            .any(|s| std::str::from_utf8(s).is_ok_and(presenter))
    })
}
fn shows() -> Vec<WindowHit> {
    let mut list = Vec::new();
    for screen in crate::platform::screens().unwrap_or_default() {
        let r = screen.bounds;
        let Some(hit) = capture::live_hit((r.x + r.w / 2.) as i32, (r.y + r.h / 2.) as i32) else {
            continue;
        };
        let (x, y, right, bottom) = hit.frame;
        if x <= r.x as i32 + 2
            && y <= r.y as i32 + 2
            && right >= (r.x + r.w) as i32 - 2
            && bottom >= (r.y + r.h) as i32 - 2
            && hit.hwnd != 0
            && hit.pid != std::process::id()
            && known_owner(hit)
            && !list.contains(&hit)
        {
            list.push(hit);
        }
    }
    list
}

#[cfg(target_os = "macos")]
fn turn(hit: WindowHit, next: bool) -> Result<()> {
    use objc2_core_graphics::CGEvent;
    ensure!(hit.pid > 0);
    crate::platform::status()?;
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(None, if next { 121 } else { 116 }, down)
            .context("操作失败")?;
        CGEvent::post_to_pid(hit.pid as i32, Some(&event));
    }
    Ok(())
}
#[cfg(target_os = "linux")]
fn turn(hit: WindowHit, next: bool) -> Result<()> {
    use x11rb::{connection::Connection, protocol::xproto::*};
    let (conn, index) = x11rb::connect(None)?;
    let setup = conn.setup();
    let map = conn
        .get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)?
        .reply()?;
    ensure!(map.keysyms_per_keycode > 0);
    let symbol = if next { 0xff56 } else { 0xff55 };
    let detail = map
        .keysyms
        .chunks(map.keysyms_per_keycode as usize)
        .position(|k| k.first() == Some(&symbol))
        .context("操作失败")? as u8
        + setup.min_keycode;
    let recipient = u32::try_from(hit.hwnd)?;
    for (response_type, mask) in [
        (KEY_PRESS_EVENT, EventMask::KEY_PRESS),
        (KEY_RELEASE_EVENT, EventMask::KEY_RELEASE),
    ] {
        let event = KeyPressEvent {
            response_type,
            detail,
            sequence: 0,
            time: x11rb::CURRENT_TIME,
            root: setup.roots[index].root,
            event: recipient,
            child: 0,
            root_x: 0,
            root_y: 0,
            event_x: 0,
            event_y: 0,
            state: KeyButMask::default(),
            same_screen: true,
        };
        conn.send_event(true, recipient, mask, event)?.check()?;
    }
    conn.flush()?;
    Ok(())
}

fn open(path: PathBuf) -> Result<()> {
    use crate::desktop::command;
    use std::process::Stdio;
    ensure!(path.is_absolute() && path.is_file() && deck(&path));
    #[cfg(target_os = "macos")]
    let mut cmd = command("open");
    #[cfg(target_os = "linux")]
    let mut cmd = if std::path::Path::new("/usr/bin/libreoffice").is_file() {
        let mut cmd = command("libreoffice");
        cmd.arg("--show");
        cmd
    } else {
        command("xdg-open")
    };
    ensure!(
        cmd.arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success()
    );
    Ok(())
}

impl Board {
    pub(super) fn showing_deck(&self) -> bool {
        let state = &self.backdrop.presentation;
        state.active.is_some() || state.waiting.is_some()
    }
    pub(in crate::desktop::board) fn stop_presentation(&mut self) {
        if let Some((_, live)) = self.backdrop.presentation.active.take() {
            self.live = live;
        }
        if self.backdrop.presentation.waiting.take().is_some() {
            self.copy_error = None;
        }
        self.backdrop.presentation.check = None;
    }
    pub(super) fn open_presentation(&mut self, ui: &mut Ui<'_>, path: PathBuf) {
        self.stop_presentation();
        let existing = shows();
        let (tx, failure) = mpsc::channel();
        let wake = ui.waker();
        let launched = std::thread::Builder::new()
            .name("Xoop open presentation".into())
            .spawn(move || {
                if open(path).is_err() {
                    let _ = tx.send(());
                    wake.wake();
                }
            });
        if launched.is_err() {
            self.copy_error = Some(tr("无法打开演示文稿").into());
            return;
        }
        self.backdrop.presentation.waiting = Some(Opening {
            existing,
            deadline: Instant::now() + Duration::from_secs(120),
            failure,
        });
        self.backdrop.presentation.lowered = true;
        ui.set_always_on_top(false);
        self.copy_error = Some(tr("请在 PowerPoint 或 WPS 中开始放映").into());
        ui.request_repaint_after(Duration::from_millis(300));
    }
    pub(super) fn attach_presentation(&mut self, ui: &mut Ui<'_>) {
        if let [show] = shows().as_slice() {
            self.bind_presentation(ui, *show);
        } else {
            self.copy_error = Some(tr("未找到放映窗口").into());
        }
    }
    fn bind_presentation(&mut self, ui: &mut Ui<'_>, target: WindowHit) {
        self.stop_presentation();
        self.media_live();
        self.backdrop.paths.clear();
        self.backdrop.page = 0;
        self.backdrop.state.new_deck(0);
        self.backdrop.presentation.active = Some((target, self.live));
        self.live = true;
        self.copy_error = None;
        self.backdrop.presentation.lowered = false;
        ui.set_always_on_top(true);
        ui.focus_window();
        ui.request_repaint_after(Duration::from_millis(400));
    }
    pub(super) fn poll_presentation(&mut self, ui: &mut Ui<'_>) {
        let now = Instant::now();
        let state = &mut self.backdrop.presentation;
        if state.lowered && state.waiting.is_none() {
            ui.set_always_on_top(true);
            state.lowered = false;
        }
        if let Some(check) = state.check
            && check > now
        {
            ui.request_repaint_after(check - now);
            return;
        }
        if let Some((target, _)) = state.active {
            if !shows().contains(&target) {
                self.stop_presentation();
                return;
            }
        } else if let Some(wait) = &state.waiting {
            let failed = wait.failure.try_recv().is_ok();
            if failed || now >= wait.deadline {
                self.stop_presentation();
                self.copy_error = Some(
                    tr(if failed {
                        "无法打开演示文稿"
                    } else {
                        "未找到放映窗口"
                    })
                    .into(),
                );
                ui.request_repaint();
                return;
            }
            let mut candidates = shows();
            candidates.retain(|show| !wait.existing.contains(show));
            if let [show] = candidates.as_slice() {
                self.bind_presentation(ui, *show);
                return;
            }
        } else {
            return;
        }
        let delay = Duration::from_millis(400);
        state.check = Some(now + delay);
        ui.request_repaint_after(delay);
    }
    pub(super) fn turn_presentation(&mut self, ui: &mut Ui<'_>, next: bool) -> bool {
        if self.backdrop.presentation.waiting.is_some() {
            return true;
        }
        if !self.showing_deck()
            && self.live
            && !self.whiteboard_active()
            && let [target] = shows().as_slice()
        {
            self.bind_presentation(ui, *target);
        }
        let Some((target, _)) = self.backdrop.presentation.active else {
            return false;
        };
        if !shows().contains(&target) {
            self.stop_presentation();
            return true;
        }
        if ui.window_focused() && turn(target, next).is_err() {
            self.copy_error = Some(tr("操作失败").into());
        }
        true
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn restrict_deck_events_to_presenters() {
        for id in [
            "com.microsoft.Powerpoint",
            "com.apple.iWork.Keynote",
            "libreoffice-impress",
            "wps-office-wpp",
        ] {
            assert!(super::presenter(id));
        }
        assert!(!super::presenter("browser"));
        assert!(!super::presenter("libreoffice-writer"));
    }
}
