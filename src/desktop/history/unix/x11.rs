//! XFixes observes clipboard ownership changes without polling the data.
//! Request TARGETS separately and reject confidential formats before reads.
use super::*;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, WindowClass},
    },
    rust_connection::RustConnection,
};
struct Listener {
    connection: RustConnection,
    id: u32,
}
impl Listener {
    fn start() -> Result<Self> {
        let (connection, screen) = x11rb::connect(None)?;
        let atom = connection.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
        connection.xfixes_query_version(5, 0)?.reply()?;
        connection
            .xfixes_select_selection_input(
                connection.setup().roots[screen].root,
                atom,
                SelectionEventMask::SET_SELECTION_OWNER
                    | SelectionEventMask::SELECTION_CLIENT_CLOSE
                    | SelectionEventMask::SELECTION_WINDOW_DESTROY,
            )?
            .check()?;
        Ok(Self { connection, id: 1 })
    }
    fn generation(&mut self, after_write: bool) -> Result<u32> {
        if after_write {
            // A round trip on the listener queues outstanding XFixes events.
            // Avoid adding that cost to the regular nonblocking history poll.
            self.connection.get_input_focus()?.reply()?;
        }
        while let Some(event) = self.connection.poll_for_event()? {
            if let Event::XfixesSelectionNotify(_) = event {
                self.id = self.id.wrapping_add(1).max(1);
            }
        }
        Ok(self.id)
    }
}
pub(super) fn sequence() -> u32 {
    generation(false)
}
pub(super) fn after_write() -> u32 {
    generation(true)
}
fn generation(after_write: bool) -> u32 {
    static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);
    let mut slot = LISTENER.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        *slot = Listener::start().ok();
    }
    if let Some(listener) = slot.as_mut()
        && let Ok(n) = listener.generation(after_write)
    {
        return n;
    }
    *slot = None;
    0
}
fn cut_payloads(path: &std::path::Path) -> Result<[Vec<u8>; 3]> {
    let uri =
        url::Url::from_file_path(path).map_err(|_| anyhow::anyhow!("Invalid clipboard path"))?;
    Ok([
        format!("{uri}\r\n").into_bytes(),
        format!("cut\n{uri}").into_bytes(),
        b"1".to_vec(),
    ])
}

// arboard publishes a URI list but cannot attach a file manager's move hint.
// Only the file manager performs the move. A plain URI consumer gets a copy.
pub(super) fn cut_file(path: &std::path::Path) -> Result<()> {
    use x11rb::{
        protocol::xproto::{EventMask, PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent},
        wrapper::ConnectionExt as _,
    };
    let payloads = cut_payloads(path)?;
    let (conn, screen) = x11rb::connect(None)?;
    let atom = |name: &[u8]| -> Result<u32> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
    let selection = atom(b"CLIPBOARD")?;
    let targets = atom(b"TARGETS")?;
    let formats = [
        atom(b"text/uri-list")?,
        atom(b"x-special/gnome-copied-files")?,
        atom(b"application/x-kde-cutselection")?,
        targets,
    ];
    let owner = conn.generate_id()?;
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        owner,
        conn.setup().roots[screen].root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )?
    .check()?;
    conn.set_selection_owner(owner, selection, x11rb::CURRENT_TIME)?
        .check()?;
    ensure!(
        conn.get_selection_owner(selection)?.reply()?.owner == owner,
        "操作失败"
    );
    thread::Builder::new()
        .name("Xoop file clipboard".into())
        .spawn(move || {
            while let Ok(event) = conn.wait_for_event() {
                let request = match event {
                    Event::SelectionClear(e) if e.selection == selection => break,
                    Event::SelectionRequest(e) if e.selection == selection && e.owner == owner => e,
                    _ => continue,
                };
                let property = if request.property == 0 {
                    request.target
                } else {
                    request.property
                };
                let ok = if request.target == targets {
                    conn.change_property32(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        AtomEnum::ATOM,
                        &formats,
                    )
                    .is_ok_and(|c| c.check().is_ok())
                } else if let Some((_, data)) = formats
                    .iter()
                    .zip(&payloads)
                    .find(|(t, _)| **t == request.target)
                {
                    conn.change_property8(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        request.target,
                        data,
                    )
                    .is_ok_and(|c| c.check().is_ok())
                } else {
                    false
                };
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: request.time,
                    requestor: request.requestor,
                    selection,
                    target: request.target,
                    property: if ok { property } else { 0 },
                };
                if conn
                    .send_event(false, request.requestor, EventMask::NO_EVENT, notify)
                    .is_err()
                    || conn.flush().is_err()
                {
                    break;
                }
            }
        })?;
    Ok(())
}

#[test]
fn file_manager_move_hints_share_the_encoded_uri() {
    let [uri, gnome, kde] = cut_payloads(std::path::Path::new("/tmp/a b#1.png")).unwrap();
    assert_eq!(uri, b"file:///tmp/a%20b%231.png\r\n");
    assert_eq!(gnome, b"cut\nfile:///tmp/a%20b%231.png");
    assert_eq!(kde, b"1");
    assert!(cut_payloads(std::path::Path::new("relative.png")).is_err());
}

pub(super) fn types() -> Result<Vec<String>> {
    let (conn, screen) = x11rb::connect(None)?;
    let selection = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
    let targets = conn.intern_atom(false, b"TARGETS")?.reply()?.atom;
    let property = conn
        .intern_atom(false, b"XOOP_CLIPBOARD_TARGETS")?
        .reply()?
        .atom;
    let window = conn.generate_id()?;
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        conn.setup().roots[screen].root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )?
    .check()?;
    conn.convert_selection(window, selection, targets, property, x11rb::CURRENT_TIME)?;
    conn.flush()?;
    let start = Instant::now();
    loop {
        if let Some(Event::SelectionNotify(ev)) = conn.poll_for_event()?
            && ev.requestor == window
            && ev.selection == selection
            && ev.target == targets
        {
            ensure!(ev.property == property);
            break;
        }
        ensure!(start.elapsed() < Duration::from_millis(300));
        thread::sleep(Duration::from_millis(3));
    }
    let raw = conn
        .get_property(true, window, property, AtomEnum::ATOM, 0, 256)?
        .reply()?;
    ensure!(raw.bytes_after == 0);
    let names = raw
        .value32()
        .context("selection targets")?
        .map(|atom| conn.get_atom_name(atom))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    names
        .into_iter()
        .map(|name| Ok(String::from_utf8_lossy(&name.reply()?.name).into_owned()))
        .collect()
}
