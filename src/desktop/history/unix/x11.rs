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
    fn generation(&mut self) -> Result<u32> {
        while let Some(event) = self.connection.poll_for_event()? {
            if let Event::XfixesSelectionNotify(_) = event {
                self.id = self.id.wrapping_add(1).max(1);
            }
        }
        Ok(self.id)
    }
}
pub(super) fn sequence() -> u32 {
    static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);
    let mut slot = LISTENER.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        *slot = Listener::start().ok();
    }
    if let Some(listener) = slot.as_mut()
        && let Ok(n) = listener.generation()
    {
        return n;
    }
    *slot = None;
    0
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
pub(super) fn window_rect(owner: usize) -> Result<crate::layout::Rect> {
    let (conn, _) = x11rb::connect(None)?;
    let id = u32::try_from(owner)?;
    let geom = conn.get_geometry(id)?.reply()?;
    let screen = conn.translate_coordinates(id, geom.root, 0, 0)?.reply()?;
    Ok(crate::layout::Rect::new(
        screen.dst_x as f32,
        screen.dst_y as f32,
        geom.width as f32,
        geom.height as f32,
    ))
}
