//! Copy-only Xdnd source for X11. The CPUI window keeps its own pointer
//! handling. This worker owns only XdndSelection, never CLIPBOARD or PRIMARY.
use anyhow::{Result, ensure};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        Event,
        xproto::{
            AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask,
            KeyButMask, PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent,
            SelectionRequestEvent, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        XdndAware, XdndProxy, XdndSelection, XdndEnter, XdndLeave, XdndPosition,
        XdndStatus, XdndDrop, XdndFinished, XdndActionCopy, XdndActionList, TARGETS, UTF8_STRING,
        plain: b"text/plain", utf8: b"text/plain;charset=utf-8", uris: b"text/uri-list",
    }
}

#[derive(Default)]
pub(in crate::desktop) enum DragOut {
    #[default]
    Empty,
    Text(String),
    Files(Vec<PathBuf>),
    // Keep the closure and its TempDir owner alive through XdndFinished.
    Deferred(Box<dyn Fn() -> Vec<PathBuf> + Send>),
}

impl DragOut {
    pub(in crate::desktop) fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }
    pub(in crate::desktop) fn files(paths: impl IntoIterator<Item = impl Into<PathBuf>>) -> Self {
        Self::Files(paths.into_iter().map(Into::into).collect())
    }
    pub(super) fn files_later(
        _: usize,
        prepare: impl Fn() -> Vec<PathBuf> + Send + 'static,
    ) -> Self {
        Self::Deferred(Box::new(prepare))
    }
    pub(super) fn start(self, origin: u32) {
        if origin != 0 && !matches!(self, Self::Empty) {
            let _ = thread::Builder::new()
                .name("Xoop Xdnd".into())
                .spawn(move || {
                    let _ = Source::open().and_then(|src| src.run(origin, self));
                });
        }
    }
    fn bytes(&self) -> Vec<u8> {
        let deferred;
        let paths = match self {
            Self::Text(text) => return text.as_bytes().to_vec(),
            Self::Empty => return Vec::new(),
            Self::Files(paths) => paths,
            Self::Deferred(make) => {
                deferred = make();
                &deferred
            }
        };
        let mut data = String::new();
        for path in paths {
            let Ok(uri) = url::Url::from_file_path(path) else {
                return Vec::new();
            };
            data.push_str(uri.as_str());
            data.push_str("\r\n");
        }
        data.into_bytes()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Destination {
    window: u32,
    proxy: u32,
    version: u32,
}

struct Source {
    conn: RustConnection,
    root: u32,
    id: u32,
    a: Atoms,
}

impl Source {
    fn open() -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let a = Atoms::new(&conn)?.reply()?;
        let id = conn.generate_id()?;
        conn.create_window(
            0,
            id,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )?
        .check()?;
        conn.change_property32(
            PropMode::REPLACE,
            id,
            a.XdndActionList,
            AtomEnum::ATOM,
            &[a.XdndActionCopy],
        )?
        .check()?;
        conn.set_selection_owner(id, a.XdndSelection, x11rb::CURRENT_TIME)?
            .check()?;
        ensure!(conn.get_selection_owner(a.XdndSelection)?.reply()?.owner == id);
        Ok(Self { conn, root, id, a })
    }

    fn destination(&self, mut window: u32, origin: u32) -> Option<Destination> {
        if window == 0 {
            window = self.root;
        }
        let property = |w: u32, atom: u32| -> Option<u32> {
            let r = self
                .conn
                .get_property(false, w, atom, AtomEnum::ANY, 0, 1)
                .ok()?
                .reply()
                .ok()?;
            r.value32()?.next()
        };
        // A reparenting WM usually returns a decoration as the root's child.
        // Descend to the first Xdnd-aware client. Honor only self-validating proxies.
        for _ in 0..16 {
            if window == 0 || window == origin {
                return None;
            }
            let proxy = property(window, self.a.XdndProxy)
                .filter(|&p| p != 0 && property(p, self.a.XdndProxy) == Some(p))
                .unwrap_or(window);
            if let Some(version) = property(proxy, self.a.XdndAware).filter(|v| *v >= 3) {
                return Some(Destination {
                    window,
                    proxy,
                    version: version.min(5),
                });
            }
            window = self.conn.query_pointer(window).ok()?.reply().ok()?.child;
        }
        None
    }

    fn send(&self, to: Destination, kind: u32, args: [u32; 4]) -> Result<()> {
        let [b, c, d, e] = args;
        let event = ClientMessageEvent::new(32, to.window, kind, [self.id, b, c, d, e]);
        self.conn
            .send_event(false, to.proxy, EventMask::NO_EVENT, event)?;
        self.conn.flush()?;
        Ok(())
    }

    fn reply(&self, q: SelectionRequestEvent, types: &[u32], data: Option<&[u8]>) -> Result<()> {
        let mut prop = if q.property == 0 {
            q.target
        } else {
            q.property
        };
        if q.target == self.a.TARGETS {
            self.conn.change_property32(
                PropMode::REPLACE,
                q.requestor,
                prop,
                AtomEnum::ATOM,
                types,
            )?;
        } else if let Some(bytes) = data.filter(|b| !b.is_empty() && types.contains(&q.target)) {
            let limit = self.conn.maximum_request_bytes().saturating_sub(28).max(1);
            for (index, chunk) in bytes.chunks(limit).enumerate() {
                let mode = if index == 0 {
                    PropMode::REPLACE
                } else {
                    PropMode::APPEND
                };
                self.conn
                    .change_property8(mode, q.requestor, prop, q.target, chunk)?;
            }
        } else {
            prop = 0;
        }
        let reply = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: q.time,
            requestor: q.requestor,
            selection: q.selection,
            target: q.target,
            property: prop,
        };
        self.conn
            .send_event(false, q.requestor, EventMask::NO_EVENT, reply)?;
        self.conn.flush()?;
        Ok(())
    }

    fn run(&self, origin: u32, payload: DragOut) -> Result<()> {
        let a = &self.a;
        let formats = if matches!(payload, DragOut::Text(_)) {
            [a.utf8, a.UTF8_STRING, a.plain]
        } else {
            [a.uris, 0, 0]
        };
        let offered = &formats[..if formats[1] == 0 { 1 } else { 3 }];
        let mut dest: Option<Destination> = None;
        let mut last = None;
        let mut sent = None;
        let mut accepted = None;
        let mut released = None;
        let mut dropped = false;
        let mut data = None;
        let start = Instant::now();
        let mut deadline = start + Duration::from_secs(60);
        while Instant::now() < deadline {
            while let Some(event) = self.conn.poll_for_event()? {
                match event {
                    Event::SelectionClear(_) => return Ok(()),
                    Event::ClientMessage(e) if e.window == self.id && e.format == 32 => {
                        let words = e.data.as_data32();
                        if !dest.is_some_and(|d| d.window == words[0] || d.proxy == words[0]) {
                            continue;
                        }
                        if dropped && e.type_ == a.XdndFinished {
                            return Ok(());
                        }
                        if e.type_ == a.XdndStatus {
                            accepted = Some(words[1] & 1 != 0 && words[4] == a.XdndActionCopy);
                        }
                    }
                    Event::SelectionRequest(q)
                        if q.owner == self.id && q.selection == a.XdndSelection =>
                    {
                        // Keep hover/cancellation free of file exports. A receiver may
                        // query the available formats before accepting the drop.
                        if dropped && offered.contains(&q.target) {
                            data.get_or_insert_with(|| payload.bytes());
                        }
                        self.reply(q, offered, data.as_deref())?;
                    }
                    _ => {}
                }
            }
            if !dropped {
                if crate::desktop::key_down(0x1b) {
                    break;
                }
                let (child, point) = if let Some(position) = released {
                    position
                } else {
                    let p = self.conn.query_pointer(self.root)?.reply()?;
                    let position = (
                        p.child,
                        (p.root_x as u16 as u32) << 16 | p.root_y as u16 as u32,
                    );
                    if !p.mask.contains(KeyButMask::BUTTON1) {
                        if last.is_none() {
                            return Ok(());
                        }
                        // Freeze the release point while waiting for the last status.
                        released = Some(position);
                        deadline = Instant::now() + Duration::from_millis(300);
                    }
                    position
                };
                if last != Some((child, point)) {
                    last = Some((child, point));
                    let next = self.destination(child, origin);
                    if dest != next {
                        if let Some(old) = dest {
                            self.send(old, a.XdndLeave, [0; 4])?;
                        }
                        dest = next;
                        sent = None;
                        if let Some(to) = dest {
                            self.send(
                                to,
                                a.XdndEnter,
                                [to.version << 24, formats[0], formats[1], formats[2]],
                            )?;
                        }
                    }
                }
                if let Some(to) = dest {
                    // Xdnd permits one outstanding Position per destination.
                    if sent.is_none() || sent != Some(point) && accepted.is_some() {
                        self.send(
                            to,
                            a.XdndPosition,
                            [0, point, x11rb::CURRENT_TIME, a.XdndActionCopy],
                        )?;
                        sent = Some(point);
                        accepted = None;
                    }
                    if released.is_some()
                        && let Some(ok) = accepted
                    {
                        if !ok {
                            break;
                        }
                        self.send(to, a.XdndDrop, [0, x11rb::CURRENT_TIME, 0, 0])?;
                        dropped = true;
                        deadline = Instant::now() + Duration::from_secs(5);
                    }
                } else if released.is_some() {
                    return Ok(());
                }
            }
            thread::sleep(Duration::from_millis(12));
        }
        if !dropped && let Some(to) = dest {
            self.send(to, a.XdndLeave, [0; 4])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_lists_preserve_path_boundaries_and_require_absolute_paths() {
        assert_eq!(
            DragOut::files(["/tmp/a b", "/tmp/#x"]).bytes(),
            b"file:///tmp/a%20b\r\nfile:///tmp/%23x\r\n"
        );
        assert!(DragOut::files(["relative"]).bytes().is_empty());
        assert_eq!(DragOut::text("剪切板").bytes(), "剪切板".as_bytes());
    }
}
