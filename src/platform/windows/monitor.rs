use super::*;
use crate::config::{Config, MODIFIERS};
use crate::platform::shortcuts::{self, Taps};
use std::{
    cell::RefCell,
    sync::{Arc, Mutex, mpsc},
    thread,
};
use windows_sys::Win32::{
    Foundation::{LRESULT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
};

// Only bound commands enter the queue. No character translation, global key
// history or disk logging. A separate message loop keeps hooks off the UI path.
struct Feed {
    current: Input,
    edges: shortcuts::Events,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Control(u64),
    Preview,
}

impl Mode {
    fn target_id(self) -> Option<u64> {
        match self {
            Self::Control(id) => Some(id),
            Self::Preview => None,
        }
    }
}

// GetForegroundWindow may be NULL while the shell is changing focus. Keep
// that distinct from an inactive session and pin preview to the initial press.
#[derive(Clone, Copy)]
struct Session {
    owner: HWND,
    origin: POINT,
    mode: Mode,
}

impl Session {
    fn at_press(
        owner: HWND,
        origin: POINT,
        under_pointer: bool,
        detached: bool,
        hit: impl FnOnce(POINT) -> HWND,
        classify: impl FnOnce(HWND) -> Option<Mode>,
    ) -> Option<Self> {
        // The foreground HWND guards focus changes. It need not be the
        // window under the pointer (in particular, settings can be active).
        let hwnd = if under_pointer && !detached {
            hit(origin)
        } else {
            owner
        };
        Some(Self {
            owner,
            origin,
            mode: classify(hwnd)?,
        })
    }
}

struct Router {
    cfg: Config,
    commands: Vec<(VIRTUAL_KEY, String)>,
    trigger: Trigger,
    trigger_down: bool,
    began: u32,
    clicks: [Taps; 2],
    swallowed: Vec<VIRTUAL_KEY>,
    chord: shortcuts::Chord,
    session: Option<Session>,
    feed: Arc<Mutex<Feed>>,
}

thread_local! {
    static ROUTER: RefCell<Option<Router>> = const { RefCell::new(None) };
}

fn route(f: impl FnOnce(&mut Router) -> bool) -> bool {
    ROUTER.with(|slot| {
        slot.try_borrow_mut()
            .is_ok_and(|mut s| s.as_mut().is_some_and(f))
    })
}

const MODIFIER_PAIRS: [(u8, VIRTUAL_KEY, VIRTUAL_KEY); 4] = [
    (shortcuts::CTRL, VK_LCONTROL, VK_RCONTROL),
    (shortcuts::SHIFT, VK_LSHIFT, VK_RSHIFT),
    (shortcuts::ALT, VK_LMENU, VK_RMENU),
    (shortcuts::CMD, VK_LWIN, VK_RWIN),
];

fn modifiers(down: impl Fn(VIRTUAL_KEY) -> bool) -> u8 {
    let mut flags = 0;
    for (flag, left, right) in MODIFIER_PAIRS {
        if down(left) || down(right) {
            flags |= flag;
        }
    }
    flags
}

// Each part accepts its configured side and, optionally, the opposite side.
// Explicit left+right pairs still require two physical keys.
struct Trigger {
    parts: Vec<(VIRTUAL_KEY, VIRTUAL_KEY)>,
    armed: bool,
    ctrl_time: Option<u32>,
    altgr: bool,
}

impl Trigger {
    fn new(cfg: &Config) -> Result<Self> {
        let keys = cfg
            .trigger
            .split('+')
            .filter(|s| !s.is_empty() && *s != "middle-mouse")
            .map(|s| key_code(s).context("Windows 不支持该触发键"))
            .collect::<Result<Vec<_>>>()?;
        let mut parts = Vec::with_capacity(keys.len());
        for &key in &keys {
            let (_, left, right) = MODIFIER_PAIRS
                .into_iter()
                .find(|&(_, l, r)| l == key || r == key)
                .context("触发键必须是修饰键")?;
            let other = if left == key { right } else { left };
            let alternative = if cfg.side_dependent || keys.contains(&other) {
                key
            } else {
                other
            };
            parts.push((key, alternative));
        }
        Ok(Self {
            parts,
            armed: false,
            ctrl_time: None,
            altgr: false,
        })
    }

    fn includes(&self, key: VIRTUAL_KEY) -> bool {
        self.parts.iter().any(|&(a, b)| a == key || b == key)
    }

    fn complete(&self, down: impl Fn(VIRTUAL_KEY) -> bool) -> bool {
        !self.parts.is_empty()
            && self
                .parts
                .iter()
                .all(|&(a, b)| down(a) || (a != b && down(b)))
    }

    fn track_altgr(&mut self, key: VIRTUAL_KEY, down: bool, time: u32) {
        match key {
            VK_LCONTROL => {
                self.ctrl_time = down.then_some(time);
                self.altgr = false;
            }
            VK_RMENU if down && self.ctrl_time == Some(time) => self.altgr = true,
            _ => {}
        }
    }

    fn physical(&self, key: VIRTUAL_KEY) -> bool {
        !(self.altgr && key == VK_LCONTROL)
    }
}

fn sided_key(key: VIRTUAL_KEY, scan: u32, extended: bool) -> VIRTUAL_KEY {
    match key {
        VK_CONTROL if extended => VK_RCONTROL,
        VK_CONTROL => VK_LCONTROL,
        VK_MENU if extended => VK_RMENU,
        VK_MENU => VK_LMENU,
        VK_SHIFT if scan == 0x36 => VK_RSHIFT,
        VK_SHIFT => VK_LSHIFT,
        _ => key,
    }
}

fn preview_surface(own: bool, desktop: bool, class: &str) -> bool {
    !own && (desktop || desktop_class(class))
}

fn command_side_matches(left_only: bool, down: impl Fn(VIRTUAL_KEY) -> bool) -> bool {
    !left_only || (down(VK_LWIN) && !down(VK_RWIN))
}

fn window_mode(cfg: &Config, hwnd: HWND) -> Option<Mode> {
    match target(hwnd) {
        Ok(t) if !cfg.excluded(&t.app) && !(cfg.ignore_fullscreen && is_fullscreen(&t)) => {
            Some(Mode::Control(t.id))
        }
        Err(_) if cfg.radial => {
            let pid = window_pid(hwnd);
            let own = pid == std::process::id();
            let desktop = hwnd.is_null() || hwnd == unsafe { GetDesktopWindow() };
            if !preview_surface(own, desktop, &class_name(hwnd))
                || (!cfg.excluded_apps.is_empty()
                    && process_name(pid).is_some_and(|app| cfg.excluded(&app)))
            {
                return None;
            }
            Some(Mode::Preview)
        }
        _ => None,
    }
}

impl Router {
    fn extra_modifiers(&self) -> u8 {
        let middle = self.swallowed.contains(&VK_MBUTTON);
        modifiers(|k| {
            (middle || !self.trigger.includes(k)) && self.trigger.physical(k) && pressed(k)
        })
    }

    fn emit(&self, touch: Option<Touch>, change: impl FnOnce(&mut Input)) {
        let Ok(point) = cursor() else { return };
        let Ok(mut feed) = self.feed.lock() else {
            return;
        };
        let input = &mut feed.current;
        input.x = point.x as f32;
        input.y = point.y as f32;
        input.shift = self.extra_modifiers() & shortcuts::SHIFT != 0;
        input.left = pressed(VK_LBUTTON) || self.swallowed.contains(&VK_LBUTTON);
        change(input);
        let mut edge = input.clone();
        edge.touch = touch;
        feed.edges.push(edge);
    }

    fn ready(&self, time: u32) -> bool {
        shortcuts::ready(
            &self.cfg,
            self.swallowed.contains(&VK_MBUTTON),
            self.began,
            time,
        )
    }

    fn destination(&self, owner: HWND, detached: bool) -> Option<Session> {
        Session::at_press(
            owner,
            cursor().ok()?,
            self.cfg.under_pointer,
            detached,
            window_at,
            |hwnd| {
                if hwnd != owner {
                    let pid = window_pid(owner);
                    if (pid == std::process::id() && !allowed_owner(owner as usize, Some(pid)))
                        || (!self.cfg.excluded_apps.is_empty()
                            && process_name(pid).is_some_and(|app| self.cfg.excluded(&app)))
                    {
                        return None;
                    }
                }
                window_mode(&self.cfg, hwnd)
            },
        )
    }

    fn begin(&mut self, session: Session, middle: bool, time: u32) {
        self.trigger.armed = false;
        self.began = time;
        self.session = Some(session);
        if middle {
            self.swallowed.push(VK_MBUTTON);
        }
        self.emit(None, |v| {
            v.x = session.origin.x as f32;
            v.y = session.origin.y as f32;
            v.detached = self.chord.independent != 0;
            v.target_id = session.mode.target_id();
            v.preview_only = session.mode == Mode::Preview;
            v.trigger = true;
            v.middle = middle;
            v.keys.clear();
        });
    }

    fn event(&mut self, key: VIRTUAL_KEY, down: bool, time: u32) -> bool {
        // Complete the same pair even after releasing the modifier, pressing Esc,
        // switching applications, or disabling Xoop. Suppress auto-repeat.
        let interval = unsafe { GetDoubleClickTime() }.min(400);
        self.trigger.track_altgr(key, down, time);
        if !down {
            self.chord.release(key, time, interval);
            if key == VK_MBUTTON {
                self.clicks[1].release(time, interval);
            }
            let required = self.chord.independent;
            if required != 0
                && modifiers(|k| k != key && self.trigger.physical(k) && pressed(k)) & required
                    != required
            {
                self.finish();
            }
        }
        let interrupted = self.swallowed.iter().position(|k| *k == key);
        if let Some(i) = interrupted {
            if down {
                if self.cfg.enabled
                    && self.session.is_some()
                    && key != VK_MBUTTON
                    && key != VK_LBUTTON
                {
                    self.command(key, time, interval, true);
                }
                return true;
            }
            self.swallowed.swap_remove(i);
            if key == VK_LBUTTON {
                self.emit(None, |v| v.left = false);
            } else if key == VK_MBUTTON {
                self.finish();
            } else if self.session.is_some() {
                self.emit(None, |_| {});
            }
            return true;
        }
        if !self.cfg.enabled {
            return false;
        }
        if key == VK_MBUTTON && (self.cfg.middle_click || self.cfg.trigger == "middle-mouse") {
            if down
                && self.session.is_none()
                && !self.trigger_down
                && (self.clicks[1].press(time, interval) || !self.cfg.double_click)
                && let Some(session) = self.destination(unsafe { GetForegroundWindow() }, false)
            {
                self.begin(session, true, time);
                return true;
            }
            return false;
        }
        if MODIFIER_PAIRS.iter().any(|&(_, l, r)| key == l || key == r) {
            // A low-level hook runs before Windows updates GetAsyncKeyState
            // for this event. Overlay the current transition on the other keys.
            let held = |k| self.trigger.physical(k) && if k == key { down } else { pressed(k) };
            let complete = self.trigger.complete(held);
            if self.trigger_down && !complete {
                self.trigger_down = false;
                self.trigger.armed = false;
                self.clicks[0].release(time, interval);
                if !self.swallowed.contains(&VK_MBUTTON) && self.chord.independent == 0 {
                    if self.trigger.altgr && key == VK_RMENU && down && self.session.is_some() {
                        self.emit(None, |v| v.keys = vec!["escape".into()]);
                    }
                    self.finish();
                }
            } else if complete && self.session.is_none() {
                let extras = modifiers(|k| !self.trigger.includes(k) && held(k));
                if !self.trigger_down && down && self.trigger.includes(key) {
                    self.trigger_down = true;
                    self.trigger.armed =
                        self.clicks[0].press(time, interval) || !self.cfg.double_click;
                }
                if self.trigger.armed && extras == 0 {
                    self.trigger.armed = false;
                    if let Some(session) = self.destination(unsafe { GetForegroundWindow() }, false)
                    {
                        self.begin(session, false, time);
                    }
                }
            }
            // Keep the modifier itself available to unrelated system shortcuts.
            return false;
        }
        if !down {
            return false;
        }
        if key == VK_LBUTTON {
            if !self.cfg.pointer_control
                || self.chord.independent != 0
                || !self.ready(time)
                || self
                    .session
                    .is_none_or(|s| unsafe { GetForegroundWindow() } != s.owner)
            {
                return false;
            }
            let extras = self.extra_modifiers();
            if extras != 0 && !(self.cfg.reverse && extras == shortcuts::SHIFT) {
                return false;
            }
            self.swallowed.push(key);
            self.emit(None, |v| v.left = true);
            return true;
        }
        // A down already delivered to another application keeps its repeats.
        if !self.commands.iter().any(|(code, _)| *code == key) || pressed(key) {
            return false;
        }
        if self.command(key, time, interval, false) {
            self.swallowed.push(key);
            return true;
        }
        false
    }

    fn command(&mut self, key: VIRTUAL_KEY, time: u32, interval: u32, repeat: bool) -> bool {
        let active = self.session.is_some();
        let owner = unsafe { GetForegroundWindow() };
        if let Some(session) = self.session
            && owner != session.owner
        {
            if session.mode == Mode::Preview
                || !self.chord.follow_focus
                || self
                    .destination(owner, true)
                    .is_none_or(|s| s.mode == Mode::Preview)
            {
                return false;
            }
            self.session = Some(Session { owner, ..session });
            self.chord.follow_focus = false;
        }
        if key == VK_ESCAPE {
            if !active || repeat {
                return false;
            }
            let claim = self.ready(time);
            self.emit(None, |input| input.keys = vec!["escape".into()]);
            self.finish();
            return claim;
        }
        let Some((_, name)) = self.commands.iter().find(|(code, _)| *code == key) else {
            return false;
        };
        let all = modifiers(|k| self.trigger.physical(k) && pressed(k));
        let extra = if (active || self.trigger.armed) && self.chord.independent == 0 {
            Some(self.extra_modifiers())
        } else if self.cfg.trigger.is_empty() && all != 0 {
            Some(all)
        } else {
            None
        };
        let Some(hit) = self.chord.press(&self.cfg, key, name, all, extra, repeat) else {
            return false;
        };
        let binding = &self.cfg.bindings[hit.index];
        let independent = binding.bypass_trigger_key;
        let screen_shortcut = independent && binding.action.changes_screen();
        if !command_side_matches(binding.left_command, pressed) {
            self.chord.release(key, time, interval);
            return false;
        }
        if !active {
            let Some(session) = self.destination(owner, independent || !self.trigger.armed) else {
                self.chord.reset();
                return false;
            };
            if (!self.trigger.armed || independent)
                && (session.mode == Mode::Preview
                    || !self
                        .chord
                        .activate(key, hit, all, time, interval, self.cfg.double_click))
            {
                self.chord.reset();
                return false;
            }
            self.begin(session, false, time);
        } else if independent && self.chord.independent == 0 {
            // The trigger may be the first modifier of a detached chord.
            // Recheck the foreground even if the pointer was on the desktop.
            let Some(session) = self
                .destination(owner, true)
                .filter(|s| s.mode != Mode::Preview)
            else {
                self.chord.release(key, time, interval);
                return false;
            };
            self.session = Some(session);
            self.chord.independent = all;
        }
        // A matched Win+Ctrl+arrow must be claimed on the first key-down or
        // Windows can switch desktops while we wait for the radial menu.
        let wait = if screen_shortcut {
            0
        } else {
            shortcuts::wait(
                &self.cfg,
                self.swallowed.contains(&VK_MBUTTON),
                self.began,
                time,
            )
        };
        if let Ok(mut feed) = self.feed.lock() {
            if self.chord.independent != 0 {
                feed.current.detached = true;
                feed.current.preview_only = false;
                feed.current.target_id = self.session.and_then(|s| s.mode.target_id());
            }
            let mut input = feed.current.clone();
            if let Ok(point) = cursor() {
                input.x = point.x as f32;
                input.y = point.y as f32;
            }
            self.chord.dispatched(&self.cfg, hit);
            feed.edges.dispatch(input, &self.cfg, hit, wait);
            return wait == 0;
        }
        false
    }

    fn finish(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        // Include motion that both began and ended between UI samples.
        let owner = unsafe { GetForegroundWindow() };
        let cancelled = owner != session.owner
            && !(session.mode != Mode::Preview
                && self.chord.follow_focus
                && self
                    .destination(owner, true)
                    .is_some_and(|s| s.mode != Mode::Preview));
        self.emit(None, |v| {
            if cancelled {
                v.keys = vec!["escape".into()]
            }
        });
        self.chord.reset();
        self.emit(None, |v| {
            v.trigger = false;
            v.target_id = None;
            v.detached = false;
            v.middle = false;
            v.preview_only = false;
            v.keys.clear();
        });
    }
}

// These callbacks execute on the installing thread; Windows supplies a valid
// pointer to the corresponding event for HC_ACTION only.
unsafe extern "system" fn keyboard(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && data != 0 {
        let event = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
        if event.flags & LLKHF_INJECTED == 0
            && route(|r| {
                r.event(
                    sided_key(
                        event.vkCode as u16,
                        event.scanCode,
                        event.flags & LLKHF_EXTENDED != 0,
                    ),
                    matches!(msg as u32, WM_KEYDOWN | WM_SYSKEYDOWN),
                    event.time,
                )
            })
        {
            return 1;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, msg, data) }
}

unsafe extern "system" fn mouse(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && data != 0 {
        let key = match msg as u32 {
            WM_MBUTTONDOWN | WM_MBUTTONUP => Some(VK_MBUTTON),
            WM_LBUTTONDOWN | WM_LBUTTONUP => Some(VK_LBUTTON),
            _ => None,
        };
        if let Some(key) = key {
            let event = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
            if event.flags & LLMHF_INJECTED == 0
                && route(|r| {
                    r.event(
                        key,
                        matches!(msg as u32, WM_MBUTTONDOWN | WM_LBUTTONDOWN),
                        event.time,
                    )
                })
            {
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, msg, data) }
}

struct Hook(HHOOK);
impl Hook {
    fn install(kind: WINDOWS_HOOK_ID, handler: HOOKPROC) -> Result<Self> {
        let h = unsafe { SetWindowsHookExW(kind, handler, GetModuleHandleW(null()), 0) };
        if h.is_null() {
            return Err(std::io::Error::last_os_error()).context("快捷键监听失败");
        }
        Ok(Self(h))
    }
}
impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            UnhookWindowsHookEx(self.0);
        }
    }
}

fn listen(
    cfg: Config,
    feed: Arc<Mutex<Feed>>,
    start: &mpsc::SyncSender<Result<u32>>,
) -> Result<()> {
    let trigger = Trigger::new(&cfg)?;
    let commands = cfg
        .keys()
        .into_iter()
        .filter(|s| !MODIFIERS.contains(&s.as_str()))
        .filter_map(|s| Some((key_code(&s)?, s)))
        .collect();
    let mut pad = cfg.enable_gestures.then(touchpad::Pad::new).flatten();
    let _keyboard = Hook::install(WH_KEYBOARD_LL, Some(keyboard))?;
    let _mouse = Hook::install(WH_MOUSE_LL, Some(mouse))?;
    ROUTER.set(Some(Router {
        trigger,
        cfg,
        commands,
        feed,
        swallowed: vec![],
        chord: Default::default(),
        session: None,
        trigger_down: false,
        began: 0,
        clicks: Default::default(),
    }));
    let mut msg = MSG::default();
    unsafe {
        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
    }
    start.send(Ok(unsafe { GetCurrentThreadId() }))?;
    let mut stopped = false;
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        match msg.message {
            WM_CANCELMODE => {
                route(|r| {
                    // The UI already cleared its session. Never post a final
                    // command here, but keep consuming already claimed key-ups.
                    r.session = None;
                    r.trigger.armed = false;
                    r.chord.reset();
                    false
                });
            }
            WM_APP => {
                stopped = true;
                pad = None;
                route(|r| {
                    r.cfg.enabled = false;
                    false
                });
                // Allow paired key-ups to drain without keeping a stale hook forever.
                unsafe {
                    SetTimer(null_mut(), 1, 1500, None);
                }
            }
            WM_TIMER if stopped => break,
            WM_INPUT => {
                if let Some(pad) = pad.as_mut() {
                    pad.input(msg.lParam as _, |touch| {
                        route(|r| {
                            r.emit(Some(touch), |_| {});
                            false
                        });
                    });
                }
                unsafe {
                    DispatchMessageW(&msg);
                }
            }
            _ => unsafe {
                DispatchMessageW(&msg);
            },
        }
        if stopped && route(|r| r.swallowed.is_empty()) {
            break;
        }
    }
    ROUTER.set(None);
    Ok(())
}

pub struct Monitor {
    cfg: Config,
    feed: Arc<Mutex<Feed>>,
    wake: async_channel::Sender<()>,
    thread: u32,
}

impl Monitor {
    pub fn new(cfg: &Config, wake: async_channel::Sender<()>) -> Result<Self> {
        let (send, recv) = mpsc::sync_channel(1);
        let feed = Arc::new(Mutex::new(Feed {
            current: Input::default(),
            edges: shortcuts::Events::new(wake.clone()),
        }));
        let data = feed.clone();
        let config = cfg.clone();
        thread::Builder::new()
            .name("Xoop commands".into())
            .spawn(move || {
                if let Err(e) = listen(config, data, &send) {
                    let _ = send.send(Err(e));
                }
            })?;
        let thread = recv.recv()??;
        Ok(Self {
            cfg: cfg.clone(),
            feed,
            wake,
            thread,
        })
    }
    pub fn cancel(&mut self) {
        if let Ok(mut feed) = self.feed.lock() {
            feed.edges.clear();
            feed.current = Input::default();
        }
        unsafe {
            PostThreadMessageW(self.thread, WM_CANCELMODE, 0, 0);
        }
    }

    pub fn samples(&mut self, cfg: &Config) -> Result<Vec<Input>> {
        if shortcuts::rebind(&self.cfg, cfg) {
            *self = Self::new(cfg, self.wake.clone())?;
        }
        let mut latest = pointer_input()?;
        let mut feed = self
            .feed
            .lock()
            .map_err(|_| anyhow::anyhow!("快捷键监听异常"))?;
        let mut samples = feed.edges.take();
        latest.trigger = feed.current.trigger;
        latest.target_id = feed.current.target_id;
        latest.detached = feed.current.detached;
        latest.preview_only = latest.trigger && feed.current.preview_only;
        latest.middle = feed.current.middle;
        latest.keys.clone_from(&feed.current.keys);
        if latest.trigger {
            latest.left = feed.current.left;
            if !latest.middle && cfg.trigger.split('+').any(|k| k.ends_with("-shift")) {
                latest.shift = false;
            }
        }
        samples.push(latest);
        Ok(samples)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        unsafe {
            PostThreadMessageW(self.thread, WM_APP, 0, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pointer_target_is_pinned_before_delay_and_independent_keys_use_the_owner() {
        let owner = 99usize as HWND;
        let origin = POINT { x: -250, y: 120 };
        let hit = std::cell::Cell::new(4usize as HWND);
        let press = |enabled, detached| {
            Session::at_press(
                owner,
                origin,
                enabled,
                detached,
                |_| hit.get(),
                |hwnd| {
                    if hwnd.is_null() {
                        Some(Mode::Preview)
                    } else {
                        Some(Mode::Control(hwnd as u64))
                    }
                },
            )
            .unwrap()
        };
        let ring = press(true, false);
        assert_eq!(press(true, true).mode.target_id(), Some(99));
        assert_eq!(press(false, false).mode.target_id(), Some(99));
        hit.set(null_mut());
        assert_eq!(press(true, false).mode, Mode::Preview);
        hit.set(owner);
        assert_eq!(ring.mode.target_id(), Some(4));
        assert_eq!(ring.owner, owner);
    }

    #[test]
    fn only_shell_surfaces_fall_back_to_preview() {
        assert!(!preview_surface(true, false, "CPUI"));
        assert!(preview_surface(false, true, ""));
        for shell in [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
        ] {
            assert!(preview_surface(false, false, shell));
        }
        for other in ["", "CabinetWClass", "tool window", "Notepad"] {
            assert!(!preview_surface(false, false, other));
        }
    }

    #[test]
    fn generic_modifier_codes_preserve_the_physical_side() {
        assert_eq!(sided_key(VK_CONTROL, 0x1d, true), VK_RCONTROL);
        assert_eq!(sided_key(VK_CONTROL, 0x1d, false), VK_LCONTROL);
        assert_eq!(sided_key(VK_MENU, 0x38, true), VK_RMENU);
        assert_eq!(sided_key(VK_MENU, 0x38, false), VK_LMENU);
        assert_eq!(sided_key(VK_SHIFT, 0x36, false), VK_RSHIFT);
        assert_eq!(sided_key(VK_SHIFT, 0x2a, false), VK_LSHIFT);
        assert_eq!(sided_key(VK_RCONTROL, 0, false), VK_RCONTROL);
        assert_eq!(sided_key(VK_LEFT, 0x4b, true), VK_LEFT);
    }

    #[test]
    fn custom_detached_screen_shortcuts_still_support_left_win_and_ctrl() {
        use crate::config::Binding;
        use crate::layout::Action;
        let mut cfg = Config {
            trigger: "right-control".into(),
            ..Config::default()
        };
        for (vk, arrow, screen, half) in [
            (VK_LEFT, "left", Action::Prev, Action::Left),
            (VK_RIGHT, "right", Action::Next, Action::Right),
        ] {
            cfg.bindings.push(Binding {
                key: format!("cmd+ctrl+{arrow}"),
                action: screen,
                bypass_trigger_key: true,
                left_command: true,
                ..Binding::default()
            });
            let all = shortcuts::CTRL | shortcuts::CMD;
            // Either Ctrl works, including legacy right Ctrl triggers.
            for extra in [None, Some(shortcuts::CMD)] {
                let hit = shortcuts::Chord::default()
                    .press(&cfg, vk, arrow, all, extra, false)
                    .unwrap();
                let binding = &cfg.bindings[hit.index];
                assert_eq!(binding.action, screen);
                assert!(binding.bypass_trigger_key && binding.left_command);
                assert!(command_side_matches(binding.left_command, |key| key == VK_LWIN));
                assert!(!command_side_matches(binding.left_command, |key| key == VK_RWIN));
                assert!(!command_side_matches(binding.left_command, |_| true));
            }
            let hit = shortcuts::Chord::default()
                .press(&cfg, vk, arrow, shortcuts::CTRL, Some(0), false)
                .unwrap();
            assert_eq!(cfg.bindings[hit.index].action, half);
        }
    }

    #[test]
    fn default_trigger_requires_left_shift_and_left_win() {
        let trigger = Trigger::new(&Config::default()).unwrap();
        for shift in [VK_LSHIFT, VK_RSHIFT] {
            for win in [VK_LWIN, VK_RWIN] {
                assert!(!trigger.complete(|k| k == shift));
                assert!(!trigger.complete(|k| k == win));
                assert_eq!(
                    trigger.complete(|k| k == shift || k == win),
                    shift == VK_LSHIFT && win == VK_LWIN
                );
            }
        }
    }

    #[test]
    fn default_win_shift_dispatches_linked_oem_keys_and_arrow_cycles() {
        use crate::layout::Action;

        let cfg = Config::default();
        let trigger = Trigger::new(&cfg).unwrap();
        let held = |k| matches!(k, VK_LSHIFT | VK_LWIN);
        let flags = modifiers(held);
        let extra = modifiers(|k| !trigger.includes(k) && held(k));
        assert_eq!(extra, 0);
        assert!(shortcuts::ready(&cfg, false, 100, 100));
        let commands = cfg.keys();
        for (vk, key, action) in [
            (VK_OEM_MINUS, "-", Action::Prev),
            (VK_OEM_PLUS, "=", Action::Next),
            (VK_OEM_5, "\\", Action::Initial),
            (VK_LEFT, "left", Action::Left),
            (VK_RIGHT, "right", Action::Right),
        ] {
            assert!(commands.iter().any(|k| k == key));
            assert_eq!(key_code(key), Some(vk));
            let mut chord = shortcuts::Chord::default();
            assert!(chord.press(&cfg, vk, key, flags, None, false).is_none());
            let hit = chord
                .press(&cfg, vk, key, flags, Some(extra), false)
                .unwrap();
            assert_eq!(cfg.bindings[hit.index].action, action);
            assert!(!cfg.bindings[hit.index].bypass_trigger_key);
            assert!(!hit.reverse);
        }
        // Keep the Windows screenshot shortcut and virtual desktop commands available.
        assert!(!commands.iter().any(|k| k == "s"));
        assert!(
            shortcuts::Chord::default()
                .press(
                    &cfg,
                    VK_LEFT,
                    "left",
                    shortcuts::CMD | shortcuts::CTRL,
                    None,
                    false
                )
                .is_none()
        );
    }

    #[test]
    fn saved_shift_alt_can_still_use_either_side() {
        let trigger = Trigger::new(&Config {
            trigger: "left-shift+left-alt".into(),
            side_dependent: false,
            ..Config::default()
        })
        .unwrap();
        for shift in [VK_LSHIFT, VK_RSHIFT] {
            for alt in [VK_LMENU, VK_RMENU] {
                assert!(!trigger.complete(|k| k == shift));
                assert!(!trigger.complete(|k| k == alt));
                assert!(trigger.complete(|k| k == shift || k == alt));
                assert_eq!(
                    modifiers(|k| !trigger.includes(k) && (k == shift || k == alt)),
                    0
                );
            }
        }
    }

    #[test]
    fn side_selection_ignores_unrelated_modifiers() {
        for (name, left, right) in [
            ("left-alt", VK_LMENU, VK_RMENU),
            ("left-shift", VK_LSHIFT, VK_RSHIFT),
            ("left-control", VK_LCONTROL, VK_RCONTROL),
            ("left-command", VK_LWIN, VK_RWIN),
        ] {
            assert_eq!(key_code(name), Some(left));
            let mut cfg = Config {
                trigger: name.into(),
                side_dependent: true,
                ..Default::default()
            };
            let strict = Trigger::new(&cfg).unwrap();
            assert!(strict.complete(|k| k == left));
            assert!(!strict.complete(|k| k == right));
            cfg.side_dependent = false;
            let either = Trigger::new(&cfg).unwrap();
            assert!(either.complete(|k| k == right));
            assert!(!either.complete(|k| ![left, right].contains(&k)));
        }
    }

    #[test]
    fn win_alt_requires_both_modifiers_and_removes_only_the_trigger_keys() {
        let cfg = Config {
            trigger: "left-command+left-alt".into(),
            side_dependent: true,
            ..Default::default()
        };
        let trigger = Trigger::new(&cfg).unwrap();
        for key in [VK_LWIN, VK_LMENU] {
            assert!(!trigger.complete(|k| k == key));
        }
        let held = [VK_LWIN, VK_LMENU, VK_RSHIFT, VK_RMENU];
        assert!(trigger.complete(|k| held.contains(&k)));
        assert_eq!(
            modifiers(|k| !trigger.includes(k) && held.contains(&k)),
            shortcuts::SHIFT | shortcuts::ALT
        );
        assert!(!trigger.complete(|k| [VK_RWIN, VK_LMENU].contains(&k)));
    }

    #[test]
    fn double_sided_parts_remain_distinct_and_empty_does_not_activate() {
        let mut cfg = Config {
            trigger: "left-control+right-control+left-command".into(),
            side_dependent: false,
            ..Default::default()
        };
        let trigger = Trigger::new(&cfg).unwrap();
        assert!(!trigger.complete(|k| [VK_LCONTROL, VK_LWIN].contains(&k)));
        assert!(trigger.complete(|k| [VK_LCONTROL, VK_RCONTROL, VK_RWIN].contains(&k)));
        for name in ["", "middle-mouse"] {
            cfg.trigger = name.into();
            assert!(!Trigger::new(&cfg).unwrap().complete(|_| true));
        }
    }
}
