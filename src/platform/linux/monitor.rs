//! X11 passive grabs for the configured command keys. The server decides
//! whether a modifier matches; the client checks its side and the foreground
//! application before accepting. A separate connection immediately replays
//! unrelated combinations, independent of CPUI's rendering thread.
use super::*;
use crate::config::{Config, MODIFIERS, trigger_side_matters};
use crate::platform::shortcuts::{self, Taps};
use std::{
    collections::HashMap,
    io::Write,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{Arc, Mutex, mpsc},
    thread,
};
use x11rb::protocol::{
    xinput::{self as xi, ConnectionExt as _, XIEventMask},
    xkb::{self, ConnectionExt as _},
    xproto::{Allow, ButtonIndex, GrabMode, ModMask},
};

struct Feed {
    latest: Input,
    events: shortcuts::Events,
    cancelled: bool,
    recorder: Option<Window>,
}

impl Feed {
    fn samples(&mut self, cfg: &Config, mut input: Input) -> Vec<Input> {
        let mut samples = self.events.take();
        input.keys.clone_from(&self.latest.keys);
        input.middle = self.latest.middle;
        input.trigger = self.latest.trigger;
        input.detached = self.latest.detached;
        input.target_id = self.latest.target_id;
        input.preview_only = self.latest.preview_only;
        if input.trigger
            && cfg.trigger.split('+').any(|k| k.ends_with("-shift"))
            && (input.middle || !cfg.side_dependent)
        {
            input.shift = self.latest.shift;
        }
        samples.push(input);
        samples
    }
}

pub struct Monitor {
    cfg: Config,
    feed: Arc<Mutex<Feed>>,
    wake: async_channel::Sender<()>,
    stop: UnixStream,
    worker: Option<thread::JoinHandle<Result<()>>>,
}

impl Monitor {
    pub fn new(cfg: &Config, wake: async_channel::Sender<()>) -> Result<Self> {
        let (stop, shutdown) = UnixStream::pair()?;
        let (start, ready) = mpsc::sync_channel(1);
        let feed = Arc::new(Mutex::new(Feed {
            latest: Input::default(),
            events: shortcuts::Events::new(wake.clone()),
            cancelled: false,
            recorder: None,
        }));
        let data = feed.clone();
        let config = cfg.clone();
        let worker = thread::Builder::new()
            .name("Xoop X11 shortcuts".into())
            .spawn(move || {
                display(|x| {
                    let mut router = Router::new(x, &config, data)?;
                    start.send(())?;
                    router.listen(shutdown)
                })
            })?;
        let mut monitor = Self {
            cfg: cfg.clone(),
            feed,
            wake,
            stop,
            worker: Some(worker),
        };
        if ready.recv().is_err() {
            monitor.close()?;
            bail!("X11 输入监听启动失败")
        }
        Ok(monitor)
    }

    fn close(&mut self) -> Result<()> {
        if let Some(thread) = self.worker.take() {
            let _ = self.stop.write_all(&[1]);
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("X11 输入监听异常"))??;
        }
        Ok(())
    }

    pub fn cancel(&mut self) {
        if let Ok(mut feed) = self.feed.lock() {
            feed.cancelled = true;
            feed.events.clear();
            feed.latest = Input::default();
        }
    }

    pub fn samples(
        &mut self,
        cfg: &Config,
        recording: Option<(usize, [i32; 4])>,
    ) -> Result<Vec<Input>> {
        if self
            .worker
            .as_ref()
            .is_some_and(|thread| thread.is_finished())
        {
            self.close()?;
            bail!("X11 输入连接已断开");
        }
        if shortcuts::rebind(&self.cfg, cfg)
            || self.cfg.gesture_allowed(2, true) != cfg.gesture_allowed(2, true)
        {
            self.close()?;
            *self = Self::new(cfg, self.wake.clone())?;
        }
        let input = poll(&cfg.trigger, &[])?;
        let mut feed = self
            .feed
            .lock()
            .map_err(|_| anyhow::anyhow!("X11 输入监听异常"))?;
        feed.recorder = recording.map(|(id, _)| id as Window);
        Ok(feed.samples(cfg, input))
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl PressMode {
    fn trigger(self) -> Input {
        Input {
            trigger: true,
            target_id: self.target_id(),
            preview_only: self == Self::Preview,
            ..Input::default()
        }
    }

    fn at_press(
        cfg: &Config,
        owner: Window,
        detached: bool,
        hit: impl FnOnce() -> Option<Window>,
        classify: impl Fn(Window) -> Option<Self>,
    ) -> Option<Self> {
        // Check both applications for exclusions. Settings may own focus
        // while the window selected under the pointer is an external app.
        let win = if cfg.under_pointer && !detached {
            let win = hit()?;
            if win != owner {
                classify(owner)?;
            }
            win
        } else {
            owner
        };
        classify(win)?.for_trigger(cfg, detached)
    }
}

struct Router<'a> {
    x: &'a mut X11,
    cfg: &'a Config,
    feed: Arc<Mutex<Feed>>,
    commands: HashMap<u8, String>,
    trigger: Trigger,
    held: Vec<u8>,
    chord: shortcuts::Chord,
    flags: [u8; 8],
    trigger_mask: u16,
    active: Option<Window>,
    clicks: [Taps; 2],
    input: Input,
    scale: f32,
    scroll: scroll::Scroll,
    began: u32,
    released: Option<(u8, u32)>,
}

fn trigger_symbol(name: &str, side: bool, symbol: u32) -> bool {
    keysym(name) == Some(symbol)
        || (name == "right-alt" && symbol == 0xfe03)
        || (!side
            && matches!(
                (name, symbol),
                ("right-control", 0xffe3)
                    | ("right-alt", 0xffe9)
                    | ("right-shift", 0xffe1)
                    | ("right-command", 0xffeb)
                    | ("left-control", 0xffe4)
                    | ("left-alt", 0xffea | 0xfe03)
                    | ("left-shift", 0xffe2)
                    | ("left-command", 0xffec)
            ))
}

// One set of possible physical keycodes per configured modifier. For example
// left or right Shift can satisfy one part, but never both Shift and Alt.
#[derive(Default)]
struct Trigger {
    parts: Vec<Vec<u8>>,
    held: Vec<u8>,
}

impl Trigger {
    fn new(cfg: &Config, symbols: &[u32; 256]) -> Self {
        let parts = cfg
            .trigger
            .split('+')
            .filter(|k| !k.is_empty() && *k != "middle-mouse")
            .map(|name| {
                let strict = trigger_side_matters(&cfg.trigger, name, cfg.side_dependent);
                symbols
                    .iter()
                    .enumerate()
                    .filter(|&(_, &sym)| trigger_symbol(name, strict, sym))
                    .map(|(i, _)| i as u8)
                    .collect()
            })
            .collect();
        Self {
            parts,
            held: Vec::new(),
        }
    }

    fn includes(&self, code: u8) -> bool {
        self.parts.iter().any(|p| p.contains(&code))
    }

    fn complete(&self) -> bool {
        !self.parts.is_empty()
            && self
                .parts
                .iter()
                .all(|p| p.iter().any(|code| self.held.contains(code)))
    }

    fn transition(&mut self, code: u8, down: bool) -> Option<bool> {
        if !self.includes(code) || self.held.contains(&code) == down {
            return None;
        }
        let before = self.complete();
        if down {
            self.held.push(code);
        } else {
            self.held.retain(|c| *c != code);
        }
        let after = self.complete();
        (before != after).then_some(after)
    }

    // Grabbing each part individually would also capture unrelated Shift
    // or Alt shortcuts. Build only combinations satisfying every part, even
    // when the keyboard maps Alt and AltGr to different modifier slots.
    fn bases(&self, mapping: &[u8], width: usize) -> Vec<u16> {
        if self.parts.is_empty() {
            return vec![];
        }
        let mut bases = vec![0u16];
        for part in &self.parts {
            let mut next = Vec::new();
            for (slot, codes) in mapping.chunks(width).enumerate() {
                if codes.iter().any(|code| part.contains(code)) {
                    next.extend(bases.iter().map(|base| base | (1 << slot)));
                }
            }
            next.sort_unstable();
            next.dedup();
            bases = next;
        }
        bases
    }
}

fn modifier_symbol(symbol: u32) -> u8 {
    match symbol {
        0xffe1 | 0xffe2 => shortcuts::SHIFT,
        0xffe3 | 0xffe4 => shortcuts::CTRL,
        0xffe9 | 0xffea | 0xfe03 => shortcuts::ALT,
        0xffeb | 0xffec | 0xffe7 | 0xffe8 => shortcuts::CMD,
        0x100811d0 => shortcuts::FUNCTION,
        _ => 0,
    }
}

fn flags(mask: u16, mapping: &[u8; 8]) -> u8 {
    mapping.iter().enumerate().fold(
        0,
        |bits, (i, f)| if mask & (1 << i) != 0 { bits | f } else { bits },
    )
}

// Bind only the requested modifier families. X11 can assign Alt and AltGr
// separate slots; Caps, Num and Scroll Lock must not change the shortcut.
fn masks(base: u16, required: u8, reverse: bool, mapping: &[u8; 8]) -> Vec<ModMask> {
    (0u16..=255)
        .filter(|m| {
            let extra = flags(m & !base, mapping);
            m & base == base
                && (extra == required || (reverse && extra == required | shortcuts::SHIFT))
        })
        .map(ModMask::from)
        .collect()
}

fn normalized_symbol(sym: u32) -> u32 {
    match sym {
        // Some layouts put '+' on the first XKB level of the main keyboard.
        // The shortcut uses the same stored key as the US '=' / '+' key.
        0x2b => 0x3d,
        // The first XKB level of the keypad is often its navigation alias.
        0xff8d => 0xff0d,
        0xff9f => 0xffae,
        0xff9e => 0xffb0,
        0xff9c => 0xffb1,
        0xff99 => 0xffb2,
        0xff9b => 0xffb3,
        0xff96 => 0xffb4,
        0xff9d => 0xffb5,
        0xff98 => 0xffb6,
        0xff95 => 0xffb7,
        0xff97 => 0xffb8,
        0xff9a => 0xffb9,
        _ => sym,
    }
}

impl<'a> Router<'a> {
    fn new(x: &'a mut X11, cfg: &'a Config, feed: Arc<Mutex<Feed>>) -> Result<Self> {
        let mut this = Self {
            x,
            cfg,
            feed,
            commands: HashMap::new(),
            trigger: Trigger::default(),
            held: vec![],
            chord: Default::default(),
            flags: [0; 8],
            trigger_mask: 0,
            active: None,
            clicks: Default::default(),
            input: Input::default(),
            scale: 1.,
            scroll: Default::default(),
            began: 0,
            released: None,
        };
        if !cfg.enabled {
            // Passive presentation feedback. Do not bind shortcuts or take
            // any passive key/button grabs away from the active application.
            let conn = &this.x.conn;
            conn.xinput_xi_query_version(2, 0)?.reply()?;
            conn.xinput_xi_select_events(
                this.x.root,
                &[xi::EventMask {
                    deviceid: 1,
                    mask: vec![
                        XIEventMask::RAW_KEY_PRESS
                            | XIEventMask::RAW_KEY_RELEASE
                            | XIEventMask::RAW_BUTTON_PRESS,
                    ],
                }],
            )?
            .check()?;
        } else {
            let conn = &this.x.conn;
            let version = conn
                .xinput_xi_query_version(2, 4)?
                .reply()
                .context("需要 XInput 2")?;
            // Raw keys identify trigger transitions and releases of claimed
            // shortcuts. Raw button presses relay wheel direction to the HUD.
            let mut mask = vec![
                XIEventMask::RAW_KEY_PRESS
                    | XIEventMask::RAW_KEY_RELEASE
                    | XIEventMask::RAW_BUTTON_PRESS,
            ];
            if cfg.middle_click || cfg.trigger == "middle-mouse" {
                mask[0] |= XIEventMask::RAW_BUTTON_RELEASE;
            }
            if cfg.enable_gestures && version.minor_version >= 4 {
                // XI 2.4 pinch (27..29) and swipe (30..32) cross the word boundary.
                mask[0] |= XIEventMask::from(0xf8000000u32);
                mask.push(XIEventMask::from(1u32));
            }
            let mut selection = vec![];
            if cfg.gesture_allowed(2, true) && version.minor_version >= 1 {
                mask[0] |= XIEventMask::RAW_MOTION;
                selection.push(xi::EventMask {
                    deviceid: 0,
                    mask: vec![XIEventMask::PROPERTY | XIEventMask::HIERARCHY],
                });
            }
            selection.push(xi::EventMask { deviceid: 1, mask });
            conn.xinput_xi_select_events(this.x.root, &selection)?
                .check()?;
            if conn.xkb_use_extension(1, 0)?.reply()?.supported {
                let flag = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
                let empty = xkb::BoolCtrl::default();
                conn.xkb_per_client_flags(
                    xkb::ID::USE_CORE_KBD.into(),
                    flag,
                    flag,
                    empty,
                    empty,
                    empty,
                )?
                .reply()?;
            }
            this.bind()?;
        }
        Ok(this)
    }

    fn bind(&mut self) -> Result<()> {
        if !self.cfg.enabled {
            return Ok(());
        }
        let x = &self.x;
        let conn = &x.conn;
        // Only this connection's passive grabs are removed.
        conn.ungrab_key(0u8, x.root, ModMask::ANY)?;
        conn.ungrab_button(ButtonIndex::ANY, x.root, ModMask::ANY)?;
        self.trigger = Trigger::new(self.cfg, &x.keysyms);
        self.commands.clear();
        let keys = self.cfg.keys();
        for (code, &symbol) in x.keysyms.iter().enumerate() {
            if let Some(name) = keys.iter().find(|k| {
                !MODIFIERS.contains(&k.as_str()) && keysym(k) == Some(normalized_symbol(symbol))
            }) {
                self.commands.insert(code as u8, name.clone());
            }
        }
        let mapping = conn.get_modifier_mapping()?.reply()?.keycodes;
        let width = (mapping.len() / 8).max(1);
        let bases = self.trigger.bases(&mapping, width);
        self.trigger_mask = bases.iter().fold(0, |mask, base| mask | base);
        self.flags = [128; 8];
        for (i, codes) in mapping.chunks(width).enumerate() {
            let mut family = 0;
            let mut lock = false;
            for &code in codes {
                let sym = x.keysyms[code as usize];
                family |= modifier_symbol(sym);
                lock |= matches!(sym, 0xffe5 | 0xffe6 | 0xff7f | 0xff14);
            }
            // Some XKB maps alias Meta to the Alt modifier slot.
            if family == shortcuts::CMD | shortcuts::ALT {
                family = shortcuts::ALT;
            }
            if family != 0 || lock {
                self.flags[i] = family;
            }
        }
        for base in bases {
            self.bind_keys(base, false)?;
        }
        self.bind_keys(0, true)?;
        if self.cfg.trigger == "middle-mouse" || self.cfg.middle_click {
            for mask in masks(0, 0, true, &self.flags) {
                let _ = conn
                    .grab_button(
                        false,
                        x.root,
                        EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE,
                        GrabMode::SYNC,
                        GrabMode::ASYNC,
                        0u32,
                        0u32,
                        ButtonIndex::M2,
                        mask,
                    )?
                    .check();
            }
        }
        conn.flush()?;
        Ok(())
    }

    fn bind_keys(&self, base: u16, independent: bool) -> Result<()> {
        let conn = &self.x.conn;
        let mut requests = vec![];
        let mut keys = std::collections::BTreeSet::new();
        let pointer_masks = masks(base, 0, true, &self.flags);
        for b in &self.cfg.bindings {
            if b.key.is_empty()
                || b.bypass_trigger_key != independent
                || b.cycle.as_ref().is_some_and(Vec::is_empty)
            {
                continue;
            }
            let required = shortcuts::required(b);
            if independent && required == 0 {
                continue;
            }
            let reverse = !independent
                && self.cfg.reverse
                && (b.cycle.is_some() || b.action == crate::layout::Action::Cycle);
            for mask in masks(base, required, reverse, &self.flags) {
                for (&code, name) in &self.commands {
                    if name == "escape" || b.key.split('+').any(|k| k == name) {
                        keys.insert((code, u16::from(mask)));
                    }
                }
            }
        }
        if !independent {
            for mask in pointer_masks {
                for (&code, _) in self
                    .commands
                    .iter()
                    .filter(|(_, name)| name.as_str() == "escape")
                {
                    keys.insert((code, u16::from(mask)));
                }
                if self.cfg.pointer_control && base != 0 {
                    requests.push(conn.grab_button(
                        false,
                        self.x.root,
                        EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE,
                        GrabMode::SYNC,
                        GrabMode::ASYNC,
                        0u32,
                        0u32,
                        ButtonIndex::M1,
                        mask,
                    )?);
                }
            }
        }
        for (code, mask) in keys {
            requests.push(conn.grab_key(
                false,
                self.x.root,
                mask.into(),
                code,
                GrabMode::ASYNC,
                GrabMode::SYNC,
            )?);
        }
        // The desktop may already own a shortcut. Never take over another grab.
        for req in requests {
            if let Err(e) = req.check()
                && !matches!(&e,x11rb::errors::ReplyError::X11Error(e) if e.error_kind==x11rb::protocol::ErrorKind::Access)
            {
                return Err(e.into());
            }
        }
        Ok(())
    }

    fn listen(&mut self, stop: UnixStream) -> Result<()> {
        let fd = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut fds = [fd(self.x.conn.stream().as_raw_fd()), fd(stop.as_raw_fd())];
        loop {
            while let Some(event) = self.x.conn.poll_for_event()? {
                if self
                    .feed
                    .lock()
                    .is_ok_and(|mut f| std::mem::take(&mut f.cancelled))
                {
                    // The engine has already abandoned this session. Keep
                    // ownership of claimed releases, without another commit.
                    self.active = None;
                    self.chord.reset();
                    if self.input.middle {
                        self.bind()?;
                    }
                    self.scroll.finish();
                    self.input = Input::default();
                }
                self.event(event)?;
                self.x.conn.flush()?;
            }
            let timeout = self.scroll.timeout();
            if timeout == 0 {
                self.end_scroll(Phase::End);
                continue;
            }
            // Both borrowed descriptors remain alive until the loop exits.
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) } < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e.into());
            }
            if fds[1].revents != 0 {
                return Ok(());
            }
        }
    }

    fn emit(&self, touch: Option<Touch>) {
        if let Ok(mut feed) = self.feed.lock() {
            let mut edge = self.input.clone();
            edge.touch = touch;
            feed.latest.clone_from(&self.input);
            feed.events.push(edge);
        }
    }

    fn window_mode(&self, win: Window) -> Option<PressMode> {
        let (mode, app) = if win != 0 && win as usize == settings_window() {
            // _NET_WM_PID is optional. Reject a recycled XID owned by a
            // different process, and never turn this client into a Target.
            let pid = self.x.first(win, self.x.atoms._NET_WM_PID).ok()?;
            if pid.is_some_and(|pid| pid != std::process::id()) || !self.x.viewable(win).ok()? {
                return None;
            }
            (PressMode::Preview, self.x.app_name(win, pid).ok()?)
        } else {
            let target = self.x.target(win).ok()?;
            (PressMode::Control(target.id), target.app)
        };
        if self.cfg.excluded(&app)
            || (self.cfg.ignore_fullscreen
                && self
                    .x
                    .prop(win, self.x.atoms._NET_WM_STATE)
                    .ok()?
                    .contains(&self.x.atoms._NET_WM_STATE_FULLSCREEN))
        {
            return None;
        }
        Some(mode)
    }

    fn allowed_id(&self, win: Window) -> Option<u64> {
        self.window_mode(win)?.target_id()
    }

    fn can_follow_focus(&self, foreground: Option<Window>) -> bool {
        !self.input.preview_only
            && self.chord.follow_focus
            && foreground.is_some_and(|id| self.allowed_id(id).is_some())
    }

    fn foreground(&self) -> Option<Window> {
        self.x
            .first(self.x.root, self.x.atoms._NET_ACTIVE_WINDOW)
            .ok()
            .flatten()
            .filter(|w| *w != 0)
    }

    fn ready(&self, time: u32) -> bool {
        shortcuts::ready(self.cfg, self.input.middle, self.began, time)
            && (!self.input.shift || self.cfg.reverse)
    }

    fn begin(&mut self, middle: bool) -> Result<bool> {
        if self.active.is_some() {
            return Ok(false);
        }
        let Some(win) = self.foreground() else {
            return Ok(false);
        };
        let p = self.x.conn.query_pointer(self.x.root)?.reply()?;
        let (x, y) = (p.root_x as f32, p.root_y as f32);
        let detached = self.chord.independent != 0;
        // EWMH stacking includes the entire video surface even when its
        // X11 input shape lets a click pass through to the underlying client.
        let recorder = self.feed.lock().ok().and_then(|feed| feed.recorder);
        let Some(mode) = PressMode::at_press(
            self.cfg,
            win,
            detached,
            || self.x.window_at_except(x, y, recorder).ok(),
            |id| {
                if Some(id) == recorder {
                    let pid = self.x.first(id, self.x.atoms._NET_WM_PID).ok()?;
                    let app = self.x.app_name(id, pid).ok()?;
                    (!pid.is_some_and(|p| p != std::process::id()) && !self.cfg.excluded(&app))
                        .then_some(PressMode::Preview)
                } else {
                    self.window_mode(id)
                }
            },
        ) else {
            return Ok(false);
        };
        self.end_scroll(Phase::Cancel);
        self.input = Input {
            x,
            y,
            detached,
            middle,
            left: p.mask.contains(KeyButMask::BUTTON1),
            shift: p.mask.contains(KeyButMask::SHIFT)
                && (middle || !self.cfg.trigger.split('+').any(|k| k.ends_with("-shift"))),
            ..mode.trigger()
        };
        if middle {
            self.bind_keys(0, false)?;
        }
        self.active = Some(win);
        self.emit(None);
        Ok(true)
    }

    fn finish(&mut self) -> Result<()> {
        let Some(win) = self.active.take() else {
            return Ok(());
        };
        let p = self.x.conn.query_pointer(self.x.root)?.reply()?;
        self.input.x = p.root_x as f32;
        self.input.y = p.root_y as f32;
        let foreground = self.foreground();
        if foreground != Some(win) && !self.can_follow_focus(foreground) {
            self.input.keys = vec!["escape".into()];
        }
        self.emit(None);
        if self.input.middle {
            self.bind()?;
        }
        self.input.trigger = false;
        self.input.target_id = None;
        self.input.preview_only = false;
        self.input.detached = false;
        self.chord.reset();
        self.input.middle = false;
        self.input.keys.clear();
        self.emit(None);
        Ok(())
    }

    fn release(&mut self, code: u8) {
        if let Some(i) = self.held.iter().position(|k| *k == code) {
            self.held.swap_remove(i);
            self.input
                .keys
                .retain(|name| Some(name) != self.commands.get(&code));
            self.emit(None);
        }
    }

    fn trigger_change(&mut self, code: u8, down: bool, time: u32) -> Result<()> {
        use crate::desktop::modifier_tap::{self, Key};
        modifier_tap::event(
            match self.x.keysyms[code as usize] {
                0xffe1 | 0xffe2 => Key::Shift,
                0xffe3 | 0xffe4 => Key::Control,
                0xffe9 | 0xffea => Key::Alt,
                _ => Key::Other,
            },
            down,
        );
        if !self.cfg.enabled {
            return Ok(());
        }
        if !down {
            self.chord.release(code.into(), time, 400);
            if self.chord.independent & modifier_symbol(self.x.keysyms[code as usize]) != 0 {
                self.finish()?;
            }
        }
        if !down && self.held.contains(&code) {
            // XI raw release precedes the core release. Mark it to ensure the
            // paired event is consumed even if the shortcut already left Input.
            self.released = Some((code, time));
            self.release(code);
        }
        if let Some(complete) = self.trigger.transition(code, down) {
            if complete && self.active.is_none() {
                self.began = time;
                let double = self.clicks[0].press(time, 400);
                if !self.cfg.double_click || double {
                    self.begin(false)?;
                }
            } else if !complete {
                self.clicks[0].release(time, 400);
                if !self.input.middle && self.chord.independent == 0 {
                    self.finish()?;
                }
            }
        }
        if (self.input.middle || !self.trigger.includes(code))
            && matches!(self.x.keysyms[code as usize], 0xffe1 | 0xffe2)
        {
            self.input.shift = down;
        }
        Ok(())
    }

    fn command(&mut self, code: u8, down: bool, time: u32, state: KeyButMask) -> Result<bool> {
        let repeat = self.held.contains(&code);
        if !down {
            self.chord.release(code.into(), time, 400);
            self.release(code);
            return Ok(repeat);
        }
        let Some(name) = self.commands.get(&code) else {
            return Ok(false);
        };
        let active = self.active.is_some();
        if active {
            let foreground = self.foreground();
            if self.active != foreground {
                if !self.can_follow_focus(foreground) {
                    return Ok(repeat);
                }
                self.active = foreground;
                self.chord.follow_focus = false;
            }
        }
        if name == "escape" {
            if !active || repeat {
                return Ok(repeat);
            }
            let claim = shortcuts::ready(self.cfg, self.input.middle, self.began, time);
            if claim {
                self.held.push(code);
            }
            self.input.keys = vec!["escape".into()];
            self.finish()?;
            return Ok(claim);
        }
        let raw = u16::from(state);
        let all = flags(raw, &self.flags);
        let extra = (active && self.chord.independent == 0).then(|| {
            if self.input.middle {
                return all;
            }
            let mut extra = flags(raw & !self.trigger_mask, &self.flags);
            if self.input.shift {
                extra |= shortcuts::SHIFT;
            }
            extra
        });
        let Some(hit) = self
            .chord
            .press(self.cfg, code.into(), name, all, extra, repeat)
        else {
            return Ok(repeat);
        };
        if !active {
            self.began = time;
            if !self
                .chord
                .activate(code.into(), hit, all, time, 400, self.cfg.double_click)
                || !self.begin(false)?
            {
                self.chord.reset();
                return Ok(false);
            }
        } else if self.cfg.bindings[hit.index].bypass_trigger_key && !self.input.detached {
            let Some(id) = self.active.and_then(|win| self.allowed_id(win)) else {
                self.chord.release(code.into(), time, 400);
                return Ok(repeat);
            };
            self.chord.independent = all;
            self.input.detached = true;
            self.input.preview_only = false;
            self.input.target_id = Some(id);
        }
        let wait = shortcuts::wait(self.cfg, self.input.middle, self.began, time);
        if let Ok(mut feed) = self.feed.lock() {
            self.chord.dispatched(self.cfg, hit);
            feed.latest.detached = self.input.detached;
            feed.latest.preview_only = self.input.preview_only;
            feed.latest.target_id = self.input.target_id;
            feed.events
                .dispatch(self.input.clone(), self.cfg, hit, wait);
        }
        if wait != 0 {
            return Ok(false);
        }
        if !repeat {
            self.held.push(code);
        }
        Ok(true)
    }

    fn scroll_edge(&self, phase: Phase, dx: f32, dy: f32) {
        self.emit(Some(Touch {
            fingers: 2,
            dx,
            dy,
            zoom: 0.,
            phase,
        }));
    }

    fn end_scroll(&mut self, phase: Phase) {
        if self.scroll.finish() {
            self.scroll_edge(phase, 0., 0.);
        }
    }

    fn event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::MappingNotify(_) => {
                self.x.load_keymap()?;
                self.bind()?;
            }
            Event::XinputRawKeyPress(e) if !e.flags.contains(xi::KeyEventFlags::KEY_REPEAT) => {
                self.trigger_change(e.detail as u8, true, e.time)?;
            }
            Event::XinputRawKeyRelease(e) => self.trigger_change(e.detail as u8, false, e.time)?,
            Event::KeyPress(e) | Event::KeyRelease(e) => {
                self.input.x = e.root_x as f32;
                self.input.y = e.root_y as f32;
                let down = e.response_type == 2;
                let claim = if !down && self.released == Some((e.detail, e.time)) {
                    self.released = None;
                    true
                } else {
                    self.command(e.detail, down, e.time, e.state)?
                };
                let action = if claim {
                    Allow::SYNC_KEYBOARD
                } else {
                    Allow::REPLAY_KEYBOARD
                };
                self.x.conn.allow_events(action, e.time)?;
            }
            // CPUI cannot receive scroll messages from a click-through
            // selection. Only send the wheel direction to the opt-in HUD.
            Event::XinputRawButtonPress(e) if matches!(e.detail, 4 | 5) => {
                crate::desktop::presenter::wheel(if e.detail == 4 { 1 } else { -1 });
            }
            // The first click is replayed to the owner, so its release
            // reaches us only through the raw XI2 button transition.
            Event::XinputRawButtonRelease(e) if e.detail == 2 => {
                self.clicks[1].release(e.time, 400)
            }
            Event::ButtonPress(e) => {
                let claim = if e.detail == 2 {
                    if self.active.is_none() {
                        self.began = e.time;
                    }
                    (self.clicks[1].press(e.time, 400) || !self.cfg.double_click)
                        && self.begin(true)?
                } else if e.detail == 1
                    && self.ready(e.time)
                    && !self.input.detached
                    && self.active.is_some()
                    && self.active == self.foreground()
                {
                    self.input.left = true;
                    self.emit(None);
                    true
                } else {
                    false
                };
                let action = if claim {
                    Allow::ASYNC_POINTER
                } else {
                    Allow::REPLAY_POINTER
                };
                self.x.conn.allow_events(action, e.time)?;
            }
            Event::ButtonRelease(e) => {
                if e.detail == 2 && self.input.middle {
                    self.finish()?;
                }
                if e.detail == 1 {
                    self.input.left = false;
                    self.emit(None);
                }
            }
            Event::XinputProperty(_) | Event::XinputHierarchy(_) => self.scroll.invalidate(),
            Event::XinputRawMotion(e) if self.active.is_none() => {
                if let Some((dx, dy, start)) = self.scroll.motion(self.x, &e) {
                    if start {
                        let p = self.x.conn.query_pointer(self.x.root)?.reply()?;
                        self.input.x = p.root_x as f32;
                        self.input.y = p.root_y as f32;
                        self.input.left = p.mask.contains(KeyButMask::BUTTON1);
                        self.scroll_edge(Phase::Start, 0., 0.);
                    }
                    self.scroll_edge(Phase::Move, dx, dy);
                }
            }
            Event::XinputGestureSwipeBegin(e)
            | Event::XinputGestureSwipeUpdate(e)
            | Event::XinputGestureSwipeEnd(e) => {
                let phase = match e.event_type {
                    xi::GESTURE_SWIPE_BEGIN_EVENT => Phase::Start,
                    xi::GESTURE_SWIPE_END_EVENT
                        if e.flags
                            .contains(xi::GestureSwipeEventFlags::GESTURE_SWIPE_CANCELLED) =>
                    {
                        Phase::Cancel
                    }
                    xi::GESTURE_SWIPE_END_EVENT => Phase::End,
                    _ => Phase::Move,
                };
                self.end_scroll(Phase::Cancel);
                self.input.x = fixed(e.root_x);
                self.input.y = fixed(e.root_y);
                self.emit(Some(Touch {
                    phase,
                    fingers: e.detail as u8,
                    dx: fixed(e.delta_x),
                    dy: fixed(e.delta_y),
                    zoom: 0.,
                }));
            }
            Event::XinputGesturePinchBegin(e)
            | Event::XinputGesturePinchUpdate(e)
            | Event::XinputGesturePinchEnd(e) => {
                let phase = match e.event_type {
                    xi::GESTURE_PINCH_BEGIN_EVENT => {
                        self.scale = 1.;
                        Phase::Start
                    }
                    xi::GESTURE_PINCH_END_EVENT
                        if e.flags
                            .contains(xi::GesturePinchEventFlags::GESTURE_PINCH_CANCELLED) =>
                    {
                        Phase::Cancel
                    }
                    xi::GESTURE_PINCH_END_EVENT => Phase::End,
                    _ => Phase::Move,
                };
                let zoom = if phase == Phase::Move {
                    fixed(e.scale) - self.scale
                } else {
                    0.
                };
                self.scale = fixed(e.scale);
                self.end_scroll(Phase::Cancel);
                self.input.x = fixed(e.root_x);
                self.input.y = fixed(e.root_y);
                self.emit(Some(Touch {
                    phase,
                    fingers: e.detail as u8,
                    dx: fixed(e.delta_x),
                    dy: fixed(e.delta_y),
                    zoom,
                }));
            }
            _ => {}
        }
        Ok(())
    }
}

fn fixed(v: xi::Fp1616) -> f32 {
    v as f32 / 65536.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_preview_and_external_target_are_chosen_at_press() {
        let mut cfg = Config {
            under_pointer: true,
            radial: true,
            ..Config::default()
        };
        let press = |cfg: &Config, owner, pointer, detached| {
            PressMode::at_press(
                cfg,
                owner,
                detached,
                || pointer,
                |win| match win {
                    1 => Some(PressMode::Preview),
                    2 => Some(PressMode::Control(22)),
                    _ => None,
                },
            )
        };
        let external = Some(PressMode::Control(22));
        let preview = Some(PressMode::Preview);
        assert_eq!(press(&cfg, 1, Some(1), false), preview);
        assert_eq!(press(&cfg, 2, Some(1), false), preview);
        assert_eq!(press(&cfg, 1, Some(2), false), external);
        assert_eq!(press(&cfg, 2, None, false), None);
        assert_eq!(press(&cfg, 2, Some(3), false), None);
        assert_eq!(press(&cfg, 3, Some(1), false), None);
        // Detached shortcuts operate on the foreground app only.
        assert_eq!(press(&cfg, 1, Some(2), true), None);
        assert_eq!(press(&cfg, 2, Some(1), true), external);
        cfg.radial = false;
        assert_eq!(press(&cfg, 2, Some(1), false), None);
        assert_eq!(press(&cfg, 1, Some(2), false), external);
        cfg.under_pointer = false;
        cfg.radial = true;
        assert_eq!(press(&cfg, 1, Some(2), false), preview);
        assert_eq!(press(&cfg, 2, Some(1), false), external);
    }

    #[test]
    fn moving_off_settings_keeps_polled_samples_targetless_until_release() {
        let cfg = Config::default();
        let (wake, _rx) = async_channel::bounded(1);
        let mut feed = Feed {
            latest: Input {
                x: 25.,
                ..PressMode::Preview.trigger()
            },
            events: shortcuts::Events::new(wake),
            cancelled: false,
            recorder: None,
        };
        feed.events.push(feed.latest.clone());
        let moved = Input {
            x: 900.,
            ..Input::default()
        };
        for expected in [2, 1] {
            let samples = feed.samples(&cfg, moved.clone());
            assert_eq!(samples.len(), expected);
            assert_eq!(samples.last().unwrap().x, moved.x);
            assert!(samples.iter().all(|sample| {
                sample.trigger && sample.preview_only && sample.target_id.is_none()
            }));
        }
        feed.latest = Input::default();
        let samples = feed.samples(&cfg, moved);
        assert!(!samples[0].trigger && !samples[0].preview_only);
    }

    #[test]
    fn default_shift_super_requires_both_left_keys_in_either_order() {
        let mut symbols = [0; 256];
        symbols[50] = 0xffe1;
        symbols[62] = 0xffe2;
        symbols[133] = 0xffeb;
        symbols[134] = 0xffec;
        let cfg = Config::default();
        let mut trigger = Trigger::new(&cfg, &symbols);
        for (first, second) in [(50, 133), (133, 50)] {
            assert_eq!(trigger.transition(first, true), None);
            assert_eq!(trigger.transition(second, true), Some(true));
            assert_eq!(trigger.transition(second, true), None);
            assert_eq!(trigger.transition(first, false), Some(false));
            assert_eq!(trigger.transition(second, false), None);
        }
        for (first, second) in [(50, 134), (62, 133), (62, 134)] {
            assert_eq!(trigger.transition(first, true), None);
            assert_eq!(trigger.transition(second, true), None);
            assert!(!trigger.complete());
            assert_eq!(trigger.transition(first, false), None);
            assert_eq!(trigger.transition(second, false), None);
        }
        let mapping = [50, 62, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 133, 134, 0, 0];
        assert_eq!(trigger.bases(&mapping, 2), [1 | 64]);
    }

    #[test]
    fn screen_and_initial_size_shortcuts_consume_the_trigger_shift_once() {
        use crate::layout::Action;
        let cfg = Config::default();
        let mapping = [
            shortcuts::SHIFT,
            0,
            shortcuts::CTRL,
            shortcuts::ALT,
            0,
            128,
            shortcuts::CMD,
            128,
        ];
        let base = 1u16 | 64;
        let raw = base | 2 | 16; // trigger with Caps Lock and Num Lock
        let all = flags(raw, &mapping);
        let extra = flags(raw & !base, &mapping);
        assert_eq!(all, shortcuts::SHIFT | shortcuts::CMD);
        assert_eq!(extra, 0);
        for (symbol, action) in [
            (b'-', Action::Prev),
            (b'=', Action::Next),
            (b'+', Action::Next),
            (b'\\', Action::Initial),
        ] {
            let key = cfg
                .keys()
                .into_iter()
                .find(|key| keysym(key) == Some(normalized_symbol(symbol.into())))
                .unwrap();
            let mut chord = shortcuts::Chord::default();
            // Right-side keys can produce the same X11 mask but no active trigger.
            assert!(chord.press(&cfg, 20, &key, all, None, false).is_none());
            let hit = chord
                .press(&cfg, 20, &key, all, Some(extra), false)
                .unwrap();
            let binding = &cfg.bindings[hit.index];
            assert_eq!(binding.action, action);
            assert!(!hit.reverse && !binding.bypass_trigger_key);
        }
    }

    #[test]
    fn saved_shift_alt_and_two_sided_shift_keep_their_trigger_mappings() {
        let mut symbols = [0; 256];
        symbols[50] = 0xffe1;
        symbols[62] = 0xffe2;
        symbols[64] = 0xffe9;
        symbols[108] = 0xfe03;
        let cfg = Config {
            trigger: "left-shift+left-alt".into(),
            side_dependent: false,
            ..Default::default()
        };
        let mut trigger = Trigger::new(&cfg, &symbols);
        for (first, second) in [(50, 64), (64, 62), (108, 50), (62, 108)] {
            assert_eq!(trigger.transition(first, true), None);
            assert_eq!(trigger.transition(second, true), Some(true));
            assert_eq!(trigger.transition(second, true), None);
            assert_eq!(trigger.transition(first, false), Some(false));
            assert_eq!(trigger.transition(second, false), None);
        }
        let mapping = [50, 62, 0, 0, 0, 0, 64, 0, 0, 0, 0, 0, 0, 0, 108, 0];
        assert_eq!(trigger.bases(&mapping, 2), [1 | 8, 1 | 128]);
        let strict = Trigger::new(
            &Config {
                side_dependent: true,
                ..cfg
            },
            &symbols,
        );
        assert_eq!(strict.bases(&mapping, 2), [1 | 8]);
        assert!(!strict.includes(62));
        let mut both = Trigger::new(
            &Config {
                trigger: "left-shift+right-shift".into(),
                ..Default::default()
            },
            &symbols,
        );
        assert_eq!(both.bases(&mapping, 2), [1]);
        assert_eq!(both.transition(62, true), None);
        assert_eq!(both.transition(50, true), Some(true));
        assert_eq!(both.transition(50, false), Some(false));
    }

    #[test]
    fn detached_modifier_masks_do_not_grab_unrelated_chords() {
        let mapping = [
            shortcuts::SHIFT,
            0,
            shortcuts::CTRL,
            shortcuts::ALT,
            0,
            128,
            shortcuts::CMD,
            shortcuts::ALT,
        ];
        let detached = masks(0, shortcuts::CMD | shortcuts::ALT, false, &mapping);
        assert!(detached.contains(&ModMask::from(64u16 | 8)));
        assert!(detached.contains(&ModMask::from(64u16 | 128 | 16)));
        assert!(!detached.contains(&ModMask::from(64u16 | 8 | 4)));
        assert!(!detached.contains(&ModMask::from(0u16)));
        assert_eq!(normalized_symbol(0xff9e), keysym("numpad-0").unwrap());
        assert_eq!(normalized_symbol(0xff8d), keysym("enter").unwrap());
    }

    #[test]
    fn modifiers_are_specific_and_include_lock_states() {
        let mapping = [
            shortcuts::SHIFT,
            0,
            shortcuts::CTRL,
            shortcuts::ALT,
            0,
            128,
            shortcuts::CMD,
            128,
        ];
        let masks = |base| masks(base, 0, true, &mapping);
        assert_eq!(masks(4).len(), 8);
        assert!(masks(4).contains(&(ModMask::CONTROL | ModMask::LOCK | ModMask::SHIFT)));
        assert!(!masks(4).contains(&ModMask::SHIFT));
        assert_eq!(masks(1).len(), 4);
        assert!(!trigger_symbol("right-control", true, 0xffe3));
        assert!(trigger_symbol("right-control", false, 0xffe3));
        assert!(trigger_symbol("right-alt", true, 0xfe03));
        for (name, left, right) in [
            ("left-alt", 0xffe9, 0xffea),
            ("left-control", 0xffe3, 0xffe4),
            ("left-shift", 0xffe1, 0xffe2),
            ("left-command", 0xffeb, 0xffec),
            ("right-command", 0xffec, 0xffeb),
        ] {
            assert!(trigger_symbol(name, true, left));
            assert!(!trigger_symbol(name, true, right));
            assert!(trigger_symbol(name, false, right));
        }
        assert!(!trigger_symbol("left-alt", true, 0xfe03));
        assert!(trigger_symbol("left-alt", false, 0xfe03));
    }
}
