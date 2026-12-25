//! Deliver only to the same application window captured before opening the panel.
use super::{output::Batch, *};
use crate::platform;
pub(super) fn sequence() -> u32 {
    unix::sequence()
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Target {
    id: u64,
    identity: u64,
}
impl Target {
    pub fn from_history(history: &History) -> Option<Self> {
        let id = history.paste_target as u64;
        if id == 0 {
            return None;
        }
        let selected = platform::windows()
            .ok()?
            .into_iter()
            .find(|t| platform::public_id(t) == id)?;
        Some(Self {
            id,
            identity: selected.id,
        })
    }
    fn live(self) -> Option<platform::Target> {
        platform::windows()
            .ok()?
            .into_iter()
            .find(|t| t.id == self.identity && platform::public_id(t) == self.id)
    }
    pub fn ready(self, owner: usize) -> bool {
        owner != 0 && panel_active(owner) && self.live().is_some()
    }
    pub fn refocus(self, owner: usize) -> bool {
        owner != 0
            && panel_active(owner)
            && self.live().is_some_and(|t| platform::focus(&t).is_ok())
    }
    pub fn restoring(self, owner: usize) -> bool {
        panel_active(owner)
    }
    pub fn focused(self) -> bool {
        platform::capture(false)
            .is_ok_and(|t| t.id == self.identity && platform::public_id(&t) == self.id)
    }
    pub fn send(self, owner: usize, previous: u32, batch: &Batch) -> Result<Option<u32>> {
        let part = batch.parts.first().context("clipboard data")?;
        let data = match part.format {
            CF_UNICODETEXT => Content::decode(Raw::Text(part.data.to_vec())),
            CF_DIBV5 => Content::decode(Raw::Dib(part.data.to_vec())),
            CF_HDROP => Content::decode(Raw::Files(part.data.to_vec())),
            _ => None,
        }
        .context("clipboard data")?;
        ensure!(owner != 0 && sequence() == previous && self.focused());
        ensure!(
            ![0x10, 0x11, 0x12, 0x5b, 0x5c, 0x56]
                .into_iter()
                .any(crate::desktop::key_down)
        );
        if let Some(html) = &batch.html
            && let Content::Text(text) = &data
        {
            let raw = std::str::from_utf8(html)?.trim_end_matches('\0');
            let fragment = raw
                .split_once("<!--StartFragment-->")
                .and_then(|(_, s)| s.split_once("<!--EndFragment-->"))
                .context("clipboard HTML")?
                .0;
            unix::copy_html(fragment, text)?;
        } else {
            copy_content(owner, &data)?;
        }
        let (written, owned) = unix::last_write();
        ensure!(owned && self.focused());
        paste()?;
        Ok(Some(written))
    }
}
#[cfg(target_os = "macos")]
fn panel_active(owner: usize) -> bool {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return false;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    app.keyWindow()
        .is_some_and(|w| (&*w as *const objc2_app_kit::NSWindow) as usize == owner)
}
#[cfg(target_os = "linux")]
fn panel_active(owner: usize) -> bool {
    use x11rb::protocol::xproto::ConnectionExt;
    let Ok((conn, _)) = x11rb::connect(None) else {
        return false;
    };
    conn.get_input_focus()
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some_and(|r| r.focus as usize == owner)
}
#[cfg(target_os = "macos")]
fn paste() -> Result<()> {
    use objc2_core_graphics::{CGEvent, CGEventFlags, CGEventTapLocation};
    crate::platform::status()?;
    let down = CGEvent::new_keyboard_event(None, 9, true).context("paste")?;
    let up = CGEvent::new_keyboard_event(None, 9, false).context("paste")?;
    for event in [down, up] {
        CGEvent::set_flags(Some(&event), CGEventFlags::MaskCommand);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
    Ok(())
}
#[cfg(target_os = "linux")]
fn paste() -> Result<()> {
    use x11rb::{
        connection::Connection,
        protocol::{
            xproto::{ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT},
            xtest::ConnectionExt as _,
        },
    };
    let (conn, _) = x11rb::connect(None)?;
    let setup = conn.setup();
    let map = conn
        .get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)?
        .reply()?;
    ensure!(map.keysyms_per_keycode > 0);
    let key = |sym| {
        map.keysyms
            .chunks(map.keysyms_per_keycode as usize)
            .position(|row| row.first() == Some(&sym))
            .map(|k| k as u8 + setup.min_keycode)
    };
    let ctrl = key(0xffe3).context("control")?;
    let v = key(0x76).context("v")?;
    for (event, code) in [
        (KEY_PRESS_EVENT, ctrl),
        (KEY_PRESS_EVENT, v),
        (KEY_RELEASE_EVENT, v),
        (KEY_RELEASE_EVENT, ctrl),
    ] {
        conn.xtest_fake_input(event, code, 0, 0, 0, 0, 0)?.check()?;
    }
    conn.flush()?;
    Ok(())
}
