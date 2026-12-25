//! Match CPUI's first frame to the native desktop, including negative origins.
//! A press which began before the first CPUI pointer event can still be
//! completed with the system pointer position even when it leaves the window.
use super::*;

pub(super) struct Initial {
    start: Option<Point>,
    first: bool,
}
impl Initial {
    pub(super) fn arm(origin: (i32, i32), size: (u32, u32)) -> Option<Self> {
        let (x, y, down, _, _) = crate::platform::desktop_pointer()?;
        let (x, y) = ((x - origin.0) as f32, (y - origin.1) as f32);
        (x >= 0. && y >= 0. && x < size.0 as f32 && y < size.1 as f32).then_some(Self {
            start: down.then_some((x, y)),
            first: true,
        })
    }
}

impl Board {
    pub(super) fn position(&mut self, ui: &mut Ui<'_>) {
        if self.file {
            return;
        }
        let Some(id) = crate::desktop::window_hwnd(ui) else {
            return;
        };
        if self.mounted == id {
            return;
        }
        self.mounted = id;
        if self.live {
            // Some X11 compositors cannot exclude an individual translucent
            // window from root capture. Retain the frozen canvas in that case.
            #[cfg(target_os = "macos")]
            {
                self.live = capture::exclude_overlay(id);
            }
            #[cfg(target_os = "linux")]
            {
                self.live = has_compositor().unwrap_or(false);
            }
        }
        let (w, h) = self.source.size();
        let frame = crate::layout::Rect::new(
            self.origin.0 as f32,
            self.origin.1 as f32,
            w as f32,
            h as f32,
        );
        #[cfg(target_os = "linux")]
        let frame = crate::platform::refresh::logical_frame(ui, frame);
        ui.set_window_size(frame.w, frame.h);
        ui.set_window_position(frame.x, frame.y);
        ui.request_repaint();
    }
    pub(super) fn nudge_pointer(&self, (dx, dy): Point) {
        if let Some((x, y)) = crate::desktop::pointer() {
            crate::platform::move_pointer(x as f32 + dx, y as f32 + dy);
        }
    }
    pub(super) fn initial_stroke(&mut self, ui: &mut Ui<'_>, view: View) -> Option<Option<Output>> {
        let mut initial = self.initial.take()?;
        if ui.key_pressed(Key::Escape) {
            return Some(Some(Output::Cancel));
        }
        if ui.input().pressed || ui.input().cancel {
            return None;
        }
        let (x, y, down, _, _) = crate::platform::desktop_pointer()?;
        let point = ((x - self.origin.0) as f32, (y - self.origin.1) as f32);
        if initial.first && !down && initial.start.is_none() {
            initial.first = false;
            self.initial = Some(initial);
            ui.request_repaint();
            return None;
        }
        if down && initial.start.is_none() && inside(view.bounds, view.screen(point)) {
            initial.start = Some(point);
        }
        let at = initial.start?;
        if self.drag.is_none() {
            self.highlight(ui, view, view.screen(at));
            self.drag = Some(Drag::Crop(at, at, false));
        }
        self.motion(view, view.screen(point));
        if !down {
            self.control = ui.input().command || crate::desktop::key_down(0x11);
            self.last_click = Some((Instant::now(), at, self.edits.len()));
            ui.request_repaint();
            return Some(self.finish(None));
        }
        self.initial = Some(initial);
        ui.request_repaint_after(Duration::from_millis(8));
        Some(None)
    }
}

#[cfg(target_os = "linux")]
fn has_compositor() -> Result<bool> {
    use x11rb::protocol::xproto::ConnectionExt;
    let (conn, screen) = x11rb::connect(None)?;
    let selection = format!("_NET_WM_CM_S{screen}");
    let atom = conn.intern_atom(true, selection.as_bytes())?.reply()?.atom;
    Ok(atom != 0 && conn.get_selection_owner(atom)?.reply()?.owner != 0)
}
