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
#[derive(Default)]
struct Feed {
    current: Input,
    edges: shortcuts::Events,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Control,
    Preview,
}

// GetForegroundWindow may be NULL while the shell is changing focus. Keep
// that distinct from an inactive session and pin preview to the initial press.
#[derive(Clone, Copy)]
struct Session {
    owner: HWND,
    mode: Mode,
}

struct Router {
    cfg: Config,
    commands: Vec<(VIRTUAL_KEY, String)>,
    trigger: VIRTUAL_KEY,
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

fn modifiers(skip: VIRTUAL_KEY) -> u8 {
    let mut flags = 0;
    for (flag, left, right) in [
        (shortcuts::CTRL, VK_LCONTROL, VK_RCONTROL),
        (shortcuts::SHIFT, VK_LSHIFT, VK_RSHIFT),
        (shortcuts::ALT, VK_LMENU, VK_RMENU),
        (shortcuts::CMD, VK_LWIN, VK_RWIN),
    ] {
        if (skip != left && pressed(left)) || (skip != right && pressed(right)) {
            flags |= flag;
        }
    }
    flags
}

fn extra_shift(trigger: VIRTUAL_KEY) -> bool {
    (trigger != VK_LSHIFT && pressed(VK_LSHIFT)) || (trigger != VK_RSHIFT && pressed(VK_RSHIFT))
}

fn trigger_matches(trigger: VIRTUAL_KEY, key: VIRTUAL_KEY, side_dependent: bool) -> bool {
    trigger == key
        || (!side_dependent
            && matches!(
                (trigger, key),
                (VK_RCONTROL | VK_LCONTROL, VK_RCONTROL | VK_LCONTROL)
                    | (VK_RSHIFT | VK_LSHIFT, VK_RSHIFT | VK_LSHIFT)
                    | (VK_RMENU | VK_LMENU, VK_RMENU | VK_LMENU)
            ))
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
    own || desktop || desktop_class(class)
}

fn command_side_matches(left_only: bool, down: impl Fn(VIRTUAL_KEY) -> bool) -> bool {
    !left_only || (down(VK_LWIN) && !down(VK_RWIN))
}

fn window_mode(cfg: &Config, hwnd: HWND) -> Option<Mode> {
    match target(hwnd) {
        Ok(t) if !cfg.excluded(&t.app) && !(cfg.ignore_fullscreen && is_fullscreen(&t)) => {
            Some(Mode::Control)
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
    fn active_trigger(&self) -> VIRTUAL_KEY {
        if self.swallowed.contains(&VK_MBUTTON) {
            VK_MBUTTON
        } else {
            self.trigger
        }
    }

    fn emit(&self, touch: Option<Touch>, change: impl FnOnce(&mut Input)) {
        let Ok(point) = cursor() else { return };
        let Ok(mut feed) = self.feed.lock() else {
            return;
        };
        let input = &mut feed.current;
        input.x = point.x as f32;
        input.y = point.y as f32;
        input.shift = extra_shift(self.active_trigger());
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

    fn destination(&self, owner: HWND) -> Option<Session> {
        let mut mode = window_mode(&self.cfg, owner)?;
        if mode == Mode::Control && self.cfg.under_pointer {
            mode = window_mode(&self.cfg, window_at_pointer().ok()?)?;
        }
        Some(Session { owner, mode })
    }

    fn event(&mut self, key: VIRTUAL_KEY, down: bool, time: u32) -> bool {
        // Complete the same pair even after releasing the modifier, pressing Esc,
        // switching applications, or disabling Xoop. Suppress auto-repeat.
        let interval = unsafe { GetDoubleClickTime() }.min(400);
        if !down {
            self.chord.release(key, time, interval);
            if key == VK_MBUTTON {
                self.clicks[1].release(time, interval);
            }
            let required = self.chord.independent;
            if required != 0 && modifiers(key) & required != required {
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
        let middle = key == VK_MBUTTON;
        let is_trigger = trigger_matches(
            key_code(&self.cfg.trigger).unwrap_or_default(),
            key,
            self.cfg.side_dependent,
        ) || (middle && self.cfg.middle_click);
        if is_trigger {
            if !down {
                if self.trigger_down && key == self.trigger {
                    self.trigger_down = false;
                    self.clicks[0].release(time, interval);
                    if !self.swallowed.contains(&VK_MBUTTON) && self.chord.independent == 0 {
                        self.finish();
                    }
                }
                return false;
            }
            if self.trigger_down || self.session.is_some() {
                return false;
            }
            self.began = time;
            if !middle {
                self.trigger_down = true;
                self.trigger = key;
            }
            if !self.clicks[usize::from(middle)].press(time, interval) && self.cfg.double_click {
                return false;
            }
            let Some(session) = self.destination(unsafe { GetForegroundWindow() }) else {
                return false;
            };
            self.session = Some(session);
            if middle {
                self.swallowed.push(key);
            }
            self.emit(None, |v| {
                v.preview_only = session.mode == Mode::Preview;
                v.trigger = true;
                v.middle = middle;
                v.keys.clear();
            });
            // Forward bare keyboard modifiers so unrelated system shortcuts work.
            return middle;
        }
        if !down {
            return false;
        }
        if key == VK_LBUTTON {
            if !self.cfg.pointer_control
                || !self.ready(time)
                || self
                    .session
                    .is_none_or(|s| unsafe { GetForegroundWindow() } != s.owner)
            {
                return false;
            }
            let extras = modifiers(self.active_trigger());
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
            if session.mode != Mode::Control
                || !self.chord.follow_focus
                || self
                    .destination(owner)
                    .is_none_or(|s| s.mode != Mode::Control)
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
        let all = modifiers(0);
        let extra =
            (active && self.chord.independent == 0).then(|| modifiers(self.active_trigger()));
        let Some(hit) = self.chord.press(&self.cfg, key, name, all, extra, repeat) else {
            return false;
        };
        let binding = &self.cfg.bindings[hit.index];
        if !command_side_matches(binding.left_command, pressed)
            || (binding.bypass_trigger_key && self.session.is_some_and(|s| s.mode == Mode::Preview))
        {
            self.chord.release(key, time, interval);
            return false;
        }
        if !active {
            let session = self.destination(owner);
            if session.is_none_or(|s| s.mode != Mode::Control)
                || !self
                    .chord
                    .activate(key, hit, all, time, interval, self.cfg.double_click)
            {
                self.chord.reset();
                return false;
            }
            self.began = time;
            self.session = session;
            self.emit(None, |v| {
                v.preview_only = false;
                v.trigger = true;
                v.middle = false;
                v.keys.clear();
            });
        }
        // A matched Win+Ctrl+arrow must be claimed on the first key-down or
        // Windows can switch desktops while we wait for the radial menu.
        let wait = if binding.bypass_trigger_key && binding.action.changes_screen() {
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
            && !(session.mode == Mode::Control
                && self.chord.follow_focus
                && self
                    .destination(owner)
                    .is_some_and(|s| s.mode == Mode::Control));
        self.emit(None, |v| {
            if cancelled {
                v.keys = vec!["escape".into()]
            }
        });
        self.chord.reset();
        self.emit(None, |v| {
            v.trigger = false;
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
    let trigger = key_code(&cfg.trigger).context("Windows 不支持该触发键")?;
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
    thread: u32,
}

impl Monitor {
    pub fn new(cfg: &Config) -> Result<Self> {
        let (send, recv) = mpsc::sync_channel(1);
        let feed = Arc::<Mutex<Feed>>::default();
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
            *self = Self::new(cfg)?;
        }
        let mut latest = poll(&cfg.trigger, &[])?;
        let mut feed = self
            .feed
            .lock()
            .map_err(|_| anyhow::anyhow!("快捷键监听异常"))?;
        let mut samples = feed.edges.take();
        latest.trigger = feed.current.trigger;
        latest.preview_only = latest.trigger && feed.current.preview_only;
        latest.middle = feed.current.middle;
        latest.keys.clone_from(&feed.current.keys);
        if latest.trigger {
            latest.left = feed.current.left;
            if latest.middle {
                latest.shift = pressed(VK_RSHIFT) || pressed(VK_LSHIFT);
            } else if matches!(cfg.trigger.as_str(), "left-shift" | "right-shift")
                && !cfg.side_dependent
            {
                latest.shift = pressed(VK_RSHIFT) && pressed(VK_LSHIFT);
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
    fn only_settings_and_shell_surfaces_fall_back_to_preview() {
        assert!(preview_surface(true, false, "GPUI"));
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
    fn screen_shortcuts_require_left_win_and_preserve_the_trigger_arrows() {
        use crate::layout::Action;
        let cfg = Config::default();
        for (vk, arrow, screen, half) in [
            (VK_LEFT, "left", Action::Prev, Action::Left),
            (VK_RIGHT, "right", Action::Next, Action::Right),
        ] {
            let all = shortcuts::CTRL | shortcuts::CMD;
            // Either Ctrl works, including right Ctrl, the default trigger.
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
    fn side_selection_ignores_unrelated_modifiers() {
        assert!(!trigger_matches(VK_RCONTROL, VK_LCONTROL, true));
        assert!(trigger_matches(VK_RCONTROL, VK_LCONTROL, false));
        assert!(!trigger_matches(VK_RCONTROL, VK_LMENU, false));
        for (name, left, right) in [
            ("left-alt", VK_LMENU, VK_RMENU),
            ("left-shift", VK_LSHIFT, VK_RSHIFT),
            ("left-control", VK_LCONTROL, VK_RCONTROL),
        ] {
            assert_eq!(key_code(name), Some(left));
            assert!(trigger_matches(left, left, true));
            assert!(!trigger_matches(left, right, true));
            assert!(trigger_matches(left, right, false));
        }
    }
}
