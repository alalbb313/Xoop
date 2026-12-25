//! Deliver only to the same application window captured before opening the panel.
use super::{
    output::{Batch, Payload},
    *,
};
use crate::platform;
pub(super) fn sequence() -> u32 {
    unix::sequence()
}

fn idle() -> bool {
    let held = platform::recording_keys();
    ![0x10, 0x11, 0x12, 0x5b, 0x5c, 0x56]
        .into_iter()
        .any(|key| crate::desktop::unix::pressed(key, &held))
        && platform::desktop_pointer()
            .is_some_and(|(_, _, left, right, middle)| !left && !right && !middle)
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Target {
    id: u64,
    identity: u64,
}
impl Target {
    pub fn from_history(history: &History) -> Option<Self> {
        let id = super::super::join_target(history.paste_target, history.paste_focus);
        if id == 0 {
            return None;
        }
        let selected = PASTE_TARGET.with_borrow(Clone::clone)?;
        (platform::public_id(&selected) == id).then_some(Self {
            id,
            identity: selected.id,
        })
    }
    fn live(self, action: impl FnOnce(&platform::Target) -> bool) -> bool {
        // AppKit activation can re-enter the event loop. Hold a reference
        // to the target, but release the thread-local borrow before focusing.
        PASTE_TARGET.with_borrow(Clone::clone).is_some_and(|t| {
            t.id == self.identity
                && platform::public_id(&t) == self.id
                && platform::current_frame(&t).is_ok()
                && action(&t)
        })
    }
    pub fn ready(self, owner: usize) -> bool {
        owner != 0 && panel_active(owner) && self.live(|_| true)
    }
    pub fn refocus(self, owner: usize) -> bool {
        owner != 0 && panel_active(owner) && self.live(|t| platform::focus(t).is_ok())
    }
    pub fn restoring(self, owner: usize) -> bool {
        panel_active(owner)
    }
    pub fn focused(self) -> bool {
        platform::foreground_target()
            .is_ok_and(|t| t.id == self.identity && platform::public_id(&t) == self.id)
    }
    pub fn send(self, owner: usize, previous: u32, batch: &Batch) -> Result<Option<u32>> {
        let payload = batch.payload()?;
        ensure!(owner != 0 && sequence() == previous && idle() && self.focused());
        match payload {
            Payload::Html(fragment, text) => unix::copy_html(fragment, text.as_deref())?,
            Payload::Native(data) => copy_content(owner, &data)?,
        }
        let (written, owned) = unix::last_write();
        ensure!(owned && written != previous && idle() && self.focused() && sequence() == written);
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
