use super::*;
mod icon;
pub use icon::set_app_icon;
mod monitor;
pub(crate) mod refresh;
mod scroll;
mod tray;
use anyhow::{Context, bail, ensure};
pub use monitor::Monitor;
use raw_window_handle::RawWindowHandle;
use std::cell::RefCell;
pub use tray::{Tray, TrayEvent};
use x11rb::{
    connection::Connection,
    properties::WmSizeHints,
    protocol::{
        Event,
        randr::ConnectionExt as _,
        shape::{ConnectionExt as _, SK, SO},
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ClipOrdering,
            ConfigureWindowAux, ConnectionExt as _, EventMask, KeyButMask, MapState, StackMode,
            Window,
        },
    },
    rust_connection::RustConnection,
};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_ACTIVE_WINDOW, _NET_CLIENT_LIST_STACKING, _NET_WM_PID, _NET_WM_ICON, _NET_FRAME_EXTENTS,
        _NET_WM_WINDOW_TYPE, _NET_WM_WINDOW_TYPE_NORMAL, _NET_WM_WINDOW_TYPE_DIALOG,
        _NET_WM_STATE, _NET_WM_STATE_MAXIMIZED_VERT, _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_WM_STATE_FULLSCREEN, _NET_MOVERESIZE_WINDOW, _NET_SUPPORTED,
        _NET_CURRENT_DESKTOP, _NET_WORKAREA, WM_CHANGE_STATE,_NET_WM_DESKTOP,_NET_NUMBER_OF_DESKTOPS,
    }
}

struct X11 {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
    keysyms: [u32; 256],
}

// Reuse the connection and keyboard layout between polls. The CPUI display
// connection has its own queue and must never have events drained here.
thread_local! {
    static DISPLAY: RefCell<Option<X11>> = const { RefCell::new(None) };
}

fn display<T>(f: impl FnOnce(&mut X11) -> Result<T>) -> Result<T> {
    DISPLAY.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
            ensure!(
                session != "wayland"
                    && !(session.is_empty() && std::env::var_os("WAYLAND_DISPLAY").is_some()),
                "当前仅支持 X11 窗口管理，请切换到 X11 桌面会话"
            );
            let (conn, screen) = x11rb::connect(None).context("无法连接 X11")?;
            let root = conn.setup().roots[screen].root;
            let atoms = Atoms::new(&conn)?.reply()?;
            let mut x = X11 {
                conn,
                root,
                atoms,
                keysyms: [0; 256],
            };
            x.load_keymap()?;
            *slot = Some(x);
        }
        f(slot.as_mut().unwrap())
    })
}

impl X11 {
    fn refresh_keymap(&mut self) -> Result<()> {
        while let Some(event) = self.conn.poll_for_event()? {
            if matches!(event, Event::MappingNotify(_)) {
                self.load_keymap()?;
            }
        }
        Ok(())
    }

    fn load_keymap(&mut self) -> Result<()> {
        let setup = self.conn.setup();
        let start = setup.min_keycode;
        let reply = self
            .conn
            .get_keyboard_mapping(start, setup.max_keycode - start + 1)?
            .reply()?;
        ensure!(reply.keysyms_per_keycode != 0, "未找到 X11 键盘布局");
        for (code, symbols) in self.keysyms[start as usize..]
            .iter_mut()
            .zip(reply.keysyms.chunks(reply.keysyms_per_keycode as usize))
        {
            *code = symbols[0];
        }
        Ok(())
    }

    fn prop(&self, win: Window, atom: Atom) -> Result<Vec<u32>> {
        let reply = self
            .conn
            .get_property(false, win, atom, AtomEnum::ANY, 0, 16384)?
            .reply()?;
        Ok(reply.value32().into_iter().flatten().collect())
    }

    fn first(&self, win: Window, atom: Atom) -> Result<Option<u32>> {
        Ok(self.prop(win, atom)?.first().copied())
    }

    fn message(&self, win: Window, kind: Atom, data: [u32; 5]) -> Result<()> {
        let event = ClientMessageEvent::new(32, win, kind, data);
        let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        self.conn
            .send_event(false, self.root, mask, event)?
            .check()?;
        Ok(())
    }

    fn extents(&self, win: Window) -> Result<[f32; 4]> {
        let values = self.prop(win, self.atoms._NET_FRAME_EXTENTS)?;
        let edges: [u32; 4] = values.try_into().unwrap_or_default();
        Ok(edges.map(|v| v as f32))
    }

    fn frame(&self, win: Window) -> Result<Rect> {
        let geometry = self.conn.get_geometry(win)?;
        let position = self
            .conn
            .translate_coordinates(win, self.root, 0, 0)?
            .reply()?;
        let geometry = geometry.reply()?;
        let [left, right, top, bottom] = self.extents(win)?;
        Ok(Rect::new(
            position.dst_x as f32 - left,
            position.dst_y as f32 - top,
            geometry.width as f32 + left + right,
            geometry.height as f32 + top + bottom,
        ))
    }

    fn pointer_target(&self) -> Result<Window> {
        let pointer = self.conn.query_pointer(self.root)?.reply()?;
        self.window_at(pointer.root_x as f32, pointer.root_y as f32)
    }

    fn window_at(&self, x: f32, y: f32) -> Result<Window> {
        // The root child may be a window-manager decoration, not a client.
        // Look up visible EWMH clients from top to bottom instead.
        for win in self
            .prop(self.root, self.atoms._NET_CLIENT_LIST_STACKING)?
            .into_iter()
            .rev()
        {
            let visible = self
                .conn
                .get_window_attributes(win)?
                .reply()
                .is_ok_and(|attrs| attrs.map_state == MapState::VIEWABLE);
            if visible && self.frame(win).is_ok_and(|frame| frame.contains(x, y)) {
                return Ok(win);
            }
        }
        bail!("鼠标下没有可操作的窗口")
    }

    fn validate(&self, target: &Target) -> Result<Window> {
        let win = target.id as Window;
        ensure!(
            allowed_owner(win as usize, target.pid)
                && self.first(win, self.atoms._NET_WM_PID)? == target.pid
                && self.conn.get_window_attributes(win)?.reply()?.map_state == MapState::VIEWABLE,
            "目标窗口已更换或关闭"
        );
        Ok(win)
    }
}

pub fn status() -> Result<()> {
    display(|x| {
        let supported = x.prop(x.root, x.atoms._NET_SUPPORTED)?;
        ensure!(
            supported.contains(&x.atoms._NET_MOVERESIZE_WINDOW),
            "窗口管理器需要支持 EWMH 的 _NET_MOVERESIZE_WINDOW"
        );
        Ok(())
    })
}

fn keysym(name: &str) -> Option<u32> {
    Some(match name {
        "left-alt" => 0xffe9,
        "left-control" => 0xffe3,
        "left-shift" => 0xffe1,
        "left-command" => 0xffeb, // XK_Super_L
        "right-alt" => 0xffea,
        "right-control" => 0xffe4,
        "right-shift" => 0xffe2,
        "right-command" => 0xffec, // XK_Super_R
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "space" => 0x20,
        "escape" => 0xff1b,
        "enter" => 0xff0d,
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "home" => 0xff50,
        "end" => 0xff57,
        "insert" => 0xff63,
        "delete" => 0xffff,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "numpad-add" => 0xffab,
        "numpad-subtract" => 0xffad,
        "numpad-divide" => 0xffaf,
        "numpad-multiply" => 0xffaa,
        "numpad-clear" => 0xff0b,
        "numpad-decimal" => 0xffae,
        "numpad-equal" => 0xffbd,
        n if n.len() > 1 && n.starts_with('f') => {
            0xffbd
                + n[1..]
                    .parse::<u32>()
                    .ok()
                    .filter(|v| (1..=20).contains(v))?
        }
        n if n.starts_with("numpad-") => 0xffb0 + n[7..].parse::<u32>().ok().filter(|v| *v <= 9)?,
        _ => match name.as_bytes() {
            [c] if crate::config::valid_key(name) => u32::from(*c),
            _ => return None,
        },
    })
}

// A recording frame may need both sides of each modifier, key releases
// and F13–F20. Resolve them from a single X11 snapshot without querying the pointer.
pub(crate) fn recording_keys() -> impl Fn(&str) -> bool {
    let symbols = display(|x| {
        x.refresh_keymap()?;
        let keys = x.conn.query_keymap()?.reply()?.keys;
        Ok(x.keysyms
            .iter()
            .enumerate()
            .filter_map(|(i, &sym)| (keys[i / 8] & (1 << (i % 8)) != 0).then_some(sym))
            .collect::<Vec<_>>())
    })
    .unwrap_or_default();
    move |name| {
        keysym(name).is_some_and(|sym| symbols.contains(&sym))
            || (name == "right-alt" && symbols.contains(&0xfe03))
    }
}

pub fn poll(trigger: &str, keys: &[String]) -> Result<Input> {
    display(|x| {
        x.refresh_keymap()?;
        let query = x.conn.query_pointer(x.root)?;
        let keyboard = x.conn.query_keymap()?.reply()?.keys;
        let pointer = query.reply()?;
        let pressed = |symbol| {
            x.keysyms
                .iter()
                .enumerate()
                .any(|(code, &sym)| sym == symbol && keyboard[code / 8] & (1 << (code % 8)) != 0)
        };
        let shift = (!trigger.split('+').any(|key| key == "left-shift") && pressed(0xffe1))
            || (!trigger.split('+').any(|key| key == "right-shift") && pressed(0xffe2));
        let trigger = match trigger {
            "middle-mouse" => pointer.mask.contains(KeyButMask::BUTTON2),
            "" => false,
            _ => {
                let mut complete = true;
                for part in trigger.split('+') {
                    // Some layouts assign ISO_Level3_Shift to the right Alt key.
                    complete &= pressed(keysym(part).context("X11 不支持该触发键")?)
                        || (part == "right-alt" && pressed(0xfe03));
                }
                complete
            }
        };
        let mut input = Input {
            x: pointer.root_x as f32,
            y: pointer.root_y as f32,
            trigger,
            left: pointer.mask.contains(KeyButMask::BUTTON1),
            shift,
            ..Default::default()
        };
        if trigger {
            input.keys.extend(
                keys.iter()
                    .filter(|k| keysym(k).is_some_and(pressed))
                    .cloned(),
            );
        }
        Ok(input)
    })
}

fn work_area(bounds: Rect, desktop: &[u32]) -> Rect {
    let [x, y, w, h, ..] = *desktop else {
        return bounds;
    };
    let (x, y) = (x as i32 as f32, y as i32 as f32);
    let left = bounds.x.max(x);
    let top = bounds.y.max(y);
    let right = (bounds.x + bounds.w).min(x + w as f32);
    let bottom = (bounds.y + bounds.h).min(y + h as f32);
    if right <= left || bottom <= top {
        return bounds;
    }
    Rect::new(left, top, right - left, bottom - top)
}

pub fn screens() -> Result<Vec<Screen>> {
    display(|x| {
        let desktop = x.first(x.root, x.atoms._NET_CURRENT_DESKTOP)?.unwrap_or(0) as usize;
        let areas = x.prop(x.root, x.atoms._NET_WORKAREA)?;
        let area = areas.get(desktop.saturating_mul(4)..).unwrap_or_default();
        let mut bounds = vec![];
        if let Ok(cookie) = x.conn.randr_get_monitors(x.root, true)
            && let Ok(reply) = cookie.reply()
        {
            bounds.extend(
                reply
                    .monitors
                    .iter()
                    .map(|m| Rect::new(m.x as f32, m.y as f32, m.width as f32, m.height as f32)),
            );
        }
        if bounds.is_empty() {
            let root = x.conn.get_geometry(x.root)?.reply()?;
            bounds.push(Rect::new(0., 0., root.width as f32, root.height as f32));
        }
        Ok(bounds
            .into_iter()
            .map(|bounds| Screen {
                bounds,
                work: work_area(bounds, area),
            })
            .collect())
    })
}

pub struct Target {
    pub id: u64,
    pub frame: Rect,
    pub app: String,
    pid: Option<u32>,
    pub(super) minimum: Option<(f32, f32)>,
}

pub fn register_settings_window(window: &impl raw_window_handle::HasWindowHandle) -> Result<()> {
    let win = xid(window.window_handle()?.as_raw())?;
    ensure!(win != 0, "需要 X11 设置窗口");
    set_settings_window(win as usize);
    Ok(())
}

pub fn capture_at(x: f32, y: f32) -> Result<Target> {
    status()?;
    display(|d| d.target(d.window_at(x, y)?))
}

pub fn capture_id(id: u64) -> Result<Target> {
    status()?;
    let target = display(|d| d.target(id as Window))?;
    ensure!(target.id == id, "目标窗口已更换或关闭");
    Ok(target)
}

pub fn capture(under_pointer: bool) -> Result<Target> {
    status()?;
    display(|x| {
        let atoms = &x.atoms;
        let win = if under_pointer {
            x.pointer_target()?
        } else {
            x.first(x.root, atoms._NET_ACTIVE_WINDOW)?
                .context("没有前台窗口")?
        };
        x.target(win)
    })
}

impl X11 {
    fn target(&self, win: Window) -> Result<Target> {
        ensure!(win != 0 && win != self.root, "没有前台窗口");
        let atoms = &self.atoms;
        let pid = self.first(win, atoms._NET_WM_PID)?;
        ensure!(allowed_owner(win as usize, pid), "当前窗口不支持调整");
        if let Some(kind) = self.first(win, atoms._NET_WM_WINDOW_TYPE)? {
            ensure!(
                kind == atoms._NET_WM_WINDOW_TYPE_NORMAL
                    || kind == atoms._NET_WM_WINDOW_TYPE_DIALOG,
                "当前窗口不支持调整"
            );
        }
        let class = self
            .conn
            .get_property(false, win, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 512)?
            .reply()?
            .value;
        let app = class
            .split(|b| *b == 0)
            .rfind(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .or_else(|| {
                pid.and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok())
                    .map(|s| s.trim().into())
            })
            .unwrap_or_default();
        // WM_NORMAL_HINTS describes the client in X11 pixels. The engine
        // works with the outer frame, including the WM's decorations.
        let minimum = if pid == Some(std::process::id())
            && let Some((w, h)) = WmSizeHints::get_normal_hints(&self.conn, win)?
                .reply()?
                .and_then(|hints| hints.min_size)
        {
            let [left, right, top, bottom] = self.extents(win)?;
            Some((w as f32 + left + right, h as f32 + top + bottom))
        } else {
            None
        };
        let target = Target {
            id: (u64::from(pid.unwrap_or_default()) << 32) | u64::from(win),
            frame: self.frame(win)?,
            pid,
            app,
            minimum,
        };
        self.validate(&target)?;
        Ok(target)
    }
}

pub fn windows() -> Result<Vec<Target>> {
    display(|x| {
        let settings = settings_window();
        let desktop = x.first(x.root, x.atoms._NET_CURRENT_DESKTOP)?;
        let mut list = vec![];
        for win in x
            .prop(x.root, x.atoms._NET_CLIENT_LIST_STACKING)?
            .into_iter()
            .rev()
        {
            if win as usize != settings
                && let Ok(target) = x.target(win)
            {
                let workspace = x.first(win, x.atoms._NET_WM_DESKTOP).ok().flatten();
                if workspace.is_none()
                    || workspace == Some(u32::MAX)
                    || workspace == desktop
                    || desktop.is_none()
                {
                    list.push(target);
                }
            }
        }
        Ok(list)
    })
}

pub fn apps() -> Result<Vec<String>> {
    let mut apps: Vec<_> = windows()?
        .into_iter()
        .map(|t| t.app)
        .filter(|s| !s.is_empty())
        .collect();
    apps.sort();
    apps.dedup();
    Ok(apps)
}

pub fn current_frame(t: &Target) -> Result<Rect> {
    display(|x| x.frame(x.validate(t)?))
}

pub fn focus(t: &Target) -> Result<()> {
    display(|x| x.message(x.validate(t)?, x.atoms._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]))
}

pub fn hide(t: &Target) -> Result<()> {
    if t.pid == Some(std::process::id()) {
        return minimize(t);
    }
    current_frame(t)?;
    for win in windows()?
        .into_iter()
        .filter(|w| w.id == t.id || (w.pid.is_some() && w.pid == t.pid))
    {
        minimize(&win)?;
    }
    Ok(())
}

pub fn is_fullscreen(t: &Target) -> bool {
    display(|x| {
        Ok(x.prop(x.validate(t)?, x.atoms._NET_WM_STATE)?
            .contains(&x.atoms._NET_WM_STATE_FULLSCREEN))
    })
    .unwrap_or(false)
}

fn desktop_index(request: i32, current: u32, count: u32) -> Result<u32> {
    ensure!(count > 0 && current < count, "桌面编号无效");
    Ok(match request {
        0 => (current + 1) % count,
        -1 => {
            if current == 0 {
                count - 1
            } else {
                current - 1
            }
        }
        1..=16 if request as u32 <= count => request as u32 - 1,
        _ => bail!("该桌面不存在"),
    })
}

pub fn move_space(t: &Target, space: i32) -> Result<()> {
    display(|x| {
        let win = x.validate(t)?;
        let atom = x.atoms._NET_WM_DESKTOP;
        ensure!(
            x.prop(x.root, x.atoms._NET_SUPPORTED)?.contains(&atom),
            "窗口管理器不支持跨桌面移动"
        );
        let current = x
            .first(x.root, x.atoms._NET_CURRENT_DESKTOP)?
            .context("无法读取当前桌面")?;
        let count = x
            .first(x.root, x.atoms._NET_NUMBER_OF_DESKTOPS)?
            .context("无法读取桌面数量")?;
        let index = desktop_index(space, current, count)?;
        x.message(win, atom, [index, 2, 0, 0, 0])
    })
}

pub fn move_pointer(px: f32, py: f32) {
    let _ = display(|x| {
        x.conn
            .warp_pointer(
                0u32,
                x.root,
                0,
                0,
                0,
                0,
                px.round() as i16,
                py.round() as i16,
            )?
            .check()?;
        Ok(())
    });
}

pub fn haptic() {
    // Core X11 and XI2 provide no touchpad vibration command.
}

fn moveresize(frame: Rect, [left, right, top, bottom]: [f32; 4]) -> [u32; 5] {
    // EWMH StaticGravity takes the client's origin, including the offset of
    // top/left decorations. Set all four fields and pager source indication.
    [
        10 | (0xf << 8) | (2 << 12),
        (frame.x + left).round() as i32 as u32,
        (frame.y + top).round() as i32 as u32,
        (frame.w - left - right).round().max(1.) as u32,
        (frame.h - top - bottom).round().max(1.) as u32,
    ]
}

pub fn place(target: &Target, frame: Rect) -> Result<()> {
    ensure!(
        [frame.x, frame.y, frame.w, frame.h]
            .into_iter()
            .all(f32::is_finite)
            && frame.w > 0.
            && frame.h > 0.,
        "窗口尺寸无效"
    );
    let frame = target.fit_for_placement(frame);
    display(|x| {
        let win = x.validate(target)?;
        let atoms = &x.atoms;
        let state = x.prop(win, atoms._NET_WM_STATE)?;
        ensure!(
            !state.contains(&atoms._NET_WM_STATE_FULLSCREEN),
            "请先退出全屏，再调整窗口"
        );
        if state.contains(&atoms._NET_WM_STATE_MAXIMIZED_HORZ)
            || state.contains(&atoms._NET_WM_STATE_MAXIMIZED_VERT)
        {
            x.message(
                win,
                atoms._NET_WM_STATE,
                [
                    0,
                    atoms._NET_WM_STATE_MAXIMIZED_HORZ,
                    atoms._NET_WM_STATE_MAXIMIZED_VERT,
                    2,
                    0,
                ],
            )?;
        }
        x.message(
            win,
            atoms._NET_MOVERESIZE_WINDOW,
            moveresize(frame, x.extents(win)?),
        )
    })
}

pub fn fullscreen(target: &Target) -> Result<()> {
    display(|x| {
        let atom = x.atoms._NET_WM_STATE_FULLSCREEN;
        ensure!(
            x.prop(x.root, x.atoms._NET_SUPPORTED)?.contains(&atom),
            "窗口管理器不支持切换全屏"
        );
        x.message(
            x.validate(target)?,
            x.atoms._NET_WM_STATE,
            [2, atom, 0, 2, 0],
        )
    })
}

pub fn minimize(target: &Target) -> Result<()> {
    display(|x| {
        x.message(
            x.validate(target)?,
            x.atoms.WM_CHANGE_STATE,
            [3, 0, 0, 0, 0],
        )
    })
}

fn xid(handle: RawWindowHandle) -> Result<Window> {
    match handle {
        RawWindowHandle::Xcb(h) => Ok(h.window.get()),
        RawWindowHandle::Xlib(h) => Ok(h.window as Window),
        _ => bail!("需要 X11 窗口"),
    }
}

pub fn overlay(handle: RawWindowHandle, bounds: Rect) -> Result<()> {
    let win = xid(handle)?;
    display(|x| {
        // The CPUI window is still unmapped on its first frame. Avoid WM
        // placement/focus and leave the underlying application clickable.
        let attributes = ChangeWindowAttributesAux::new().override_redirect(1u32);
        x.conn.change_window_attributes(win, &attributes)?.check()?;
        x.conn
            .shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, win, 0, 0, &[])?
            .check()?;
        let config = ConfigureWindowAux::new()
            .x(bounds.x.round() as i32)
            .y(bounds.y.round() as i32)
            .width(bounds.w.round() as u32)
            .height(bounds.h.round() as u32)
            .stack_mode(StackMode::ABOVE);
        x.conn.configure_window(win, &config)?.check()?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_codes_cover_non_modifier_bindings_without_collisions() {
        let mut seen = std::collections::HashSet::new();
        let mut names: Vec<_> = (b'!'..=b'~')
            .map(|v| char::from(v).to_string())
            .filter(|s| crate::config::valid_key(s))
            .collect();
        names.extend((1..=20).map(|i| format!("f{i}")));
        names.extend((0..=9).map(|i| format!("numpad-{i}")));
        names.extend(
            [
                "home",
                "end",
                "pageup",
                "pagedown",
                "insert",
                "delete",
                "up",
                "down",
                "left",
                "right",
                "space",
                "enter",
                "backspace",
                "tab",
                "numpad-add",
                "numpad-subtract",
                "numpad-divide",
                "numpad-multiply",
                "numpad-decimal",
                "numpad-clear",
                "numpad-equal",
            ]
            .map(str::to_string),
        );
        for name in names {
            let code = keysym(&name).unwrap_or_else(|| panic!("missing {name}"));
            assert!(seen.insert(code), "duplicate: {name}");
        }
    }

    #[test]
    fn desktop_targets() {
        assert_eq!(desktop_index(-1, 0, 3).unwrap(), 2);
        assert_eq!(desktop_index(0, 2, 3).unwrap(), 0);
        assert_eq!(desktop_index(3, 0, 3).unwrap(), 2);
        assert!(desktop_index(4, 2, 3).is_err());
    }

    #[test]
    fn work_area_is_clipped_to_each_monitor() {
        let right = Rect::new(1440., 0., 1920., 1080.);
        assert_eq!(
            work_area(right, &[0, 28, 3360, 1100]),
            Rect::new(1440., 28., 1920., 1052.)
        );
        assert_eq!(work_area(right, &[]), right);
        assert_eq!(work_area(right, &[0, 0, 1440, 900]), right);
    }

    #[test]
    fn client_coordinates_preserve_signed_origin_and_exclude_decorations() {
        assert_eq!(
            moveresize(Rect::new(-1440., 32., 800., 600.), [3., 4., 25., 2.]),
            [0x2f0a, (-1437i32) as u32, 57, 793, 573]
        );
    }
}
