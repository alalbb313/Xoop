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

const CHECK_SETTINGS_TRIGGER: u32 = WM_APP + 20;

// Only bound commands enter the queue. No character translation, global key
// history or disk logging. A separate message loop keeps hooks off the UI path.
struct Feed {
    current: Input,
    edges: shortcuts::Events,
    // The UI publishes only the current canvas and physical capture bounds.
    // The hook copies these before hit-testing, without holding the UI lock.
    recording: Option<(usize, [i32; 4])>,
    // Keep the focus guard until the UI has drained the release as well.
    focus: Focus,
}

impl Feed {
    fn clear_unless_owner(&mut self, keep: usize) -> bool {
        if self.focus.matches_settings(keep) {
            return false;
        }
        self.focus = Focus::default();
        self.current = Input::default();
        self.edges.clear();
        true
    }
}

// WindowFromPoint can already hit settings while GetForegroundWindow still
// returns the previous app or NULL. Only a targetless ring over that exact
// settings window may survive the handoff. Never retarget a real command.
#[derive(Clone, Copy, Default)]
struct Focus {
    owner: usize,
    preview: usize,
}

impl Focus {
    fn matches_settings(self, settings: usize) -> bool {
        settings != 0 && (self.owner == settings || self.preview == settings)
    }
}

// GetForegroundWindow may be NULL while the shell is changing focus. Keep
// that distinct from an inactive session and pin preview to the initial press.
#[derive(Clone, Copy)]
struct Session {
    focus: Focus,
    origin: POINT,
    mode: PressMode,
}

impl Session {
    fn accepts(&self, foreground: HWND) -> bool {
        let id = foreground as usize;
        id == self.focus.owner
            || (id != 0 && id == self.focus.preview && is_settings_window(foreground))
    }

    fn at_press(
        owner: HWND,
        origin: POINT,
        under_pointer: bool,
        detached: bool,
        hit: impl FnOnce(POINT) -> HWND,
        classify: impl FnOnce(HWND) -> Option<PressMode>,
    ) -> Option<Self> {
        // The foreground HWND guards focus changes. It need not be the
        // window under the pointer (in particular, settings can be active).
        let hwnd = if under_pointer && !detached {
            hit(origin)
        } else {
            owner
        };
        let mode = classify(hwnd)?;
        Some(Self {
            focus: Focus {
                owner: owner as usize,
                preview: if mode == PressMode::Preview && !detached {
                    hwnd as usize
                } else {
                    0
                },
            },
            origin,
            mode,
        })
    }
}

// Capture the target once, before the pointer starts moving around the ring.
// A rejected target must remain rejected on the confirming sample too.
struct SampledEdge {
    key: VIRTUAL_KEY,
    down: bool,
    time: u32,
    session: Option<Session>,
}

struct Router {
    cfg: Config,
    commands: Vec<(VIRTUAL_KEY, String)>,
    trigger: Trigger,
    trigger_down: bool,
    pending_edge: Option<SampledEdge>,
    sampled_press: bool,
    injected_modifiers: u8,
    began: u32,
    last_motion_wake: u32,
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

fn modifier_bit(key: VIRTUAL_KEY) -> u8 {
    MODIFIER_PAIRS
        .iter()
        .enumerate()
        .find_map(|(i, &(_, left, right))| {
            (key == left || key == right).then_some(1 << (i * 2 + usize::from(key == right)))
        })
        .unwrap_or(0)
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

    // Reconcile only the configured modifier chord. A held key is not a
    // second press, including after Escape, a double-tap or a rejected target.
    fn missing_edge(
        &self,
        was_down: bool,
        down: impl Fn(VIRTUAL_KEY) -> bool,
    ) -> Option<(VIRTUAL_KEY, bool)> {
        if self.parts.is_empty() || was_down == self.complete(&down) {
            return None;
        }
        if was_down {
            return self
                .parts
                .iter()
                .find(|&&(a, b)| !down(a) && !down(b))
                .map(|&(a, _)| (a, false));
        }
        if (down(VK_LCONTROL) && down(VK_RMENU)) || modifiers(|k| !self.includes(k) && down(k)) != 0
        {
            return None;
        }
        let &(a, b) = self.parts.last()?;
        Some((if down(a) { a } else { b }, true))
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

fn shell_surface(desktop: bool, class: &str) -> bool {
    desktop || desktop_class(class)
}

fn command_side_matches(left_only: bool, down: impl Fn(VIRTUAL_KEY) -> bool) -> bool {
    !left_only || (down(VK_LWIN) && !down(VK_RWIN))
}

fn is_settings_window(hwnd: HWND) -> bool {
    window_pid(hwnd) == std::process::id() && settings_surface(hwnd)
}

fn settings_surface(hwnd: HWND) -> bool {
    if !visible(hwnd) || cloaked(hwnd) {
        return false;
    }
    if hwnd as usize == settings_window() {
        return true;
    }
    // The main window may be visible before CPUI registers it. Exclude
    // the overlay, unlock toast, owned dialogs and helper windows.
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    style & (WS_CAPTION | WS_CHILD) == WS_CAPTION
        && ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) == 0
        && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null()
}

fn window_mode(cfg: &Config, hwnd: HWND) -> Option<PressMode> {
    match target(hwnd) {
        Ok(t) if !cfg.excluded(&t.app) && !(cfg.ignore_fullscreen && is_fullscreen(&t)) => {
            Some(PressMode::Control(t.id))
        }
        Err(_) if cfg.radial => {
            let pid = window_pid(hwnd);
            if pid == std::process::id() {
                // Pin a targetless ring for the entire press, including
                // after the pointer crosses into a different application.
                return (settings_surface(hwnd)
                    && !(cfg.ignore_fullscreen && fullscreen::window_is_fullscreen(hwnd))
                    && (cfg.excluded_apps.is_empty()
                        || process_name(pid).is_some_and(|app| !cfg.excluded(&app))))
                .then_some(PressMode::Preview);
            }
            let desktop = hwnd.is_null() || hwnd == unsafe { GetDesktopWindow() };
            if !shell_surface(desktop, &class_name(hwnd))
                || (!cfg.excluded_apps.is_empty()
                    && process_name(pid).is_some_and(|app| cfg.excluded(&app)))
            {
                return None;
            }
            Some(PressMode::Preview)
        }
        _ => None,
    }
}

impl Router {
    fn new(cfg: Config, feed: Arc<Mutex<Feed>>) -> Result<Self> {
        let trigger = Trigger::new(&cfg)?;
        let commands = cfg
            .keys()
            .into_iter()
            .filter(|s| !MODIFIERS.contains(&s.as_str()))
            .filter_map(|s| Some((key_code(&s)?, s)))
            .collect();
        Ok(Self {
            trigger,
            cfg,
            commands,
            feed,
            swallowed: vec![],
            chord: Default::default(),
            session: None,
            trigger_down: false,
            sampled_press: false,
            pending_edge: None,
            injected_modifiers: 0,
            began: 0,
            last_motion_wake: 0,
            clicks: Default::default(),
        })
    }

    fn extra_modifiers(&self) -> u8 {
        let middle = self.swallowed.contains(&VK_MBUTTON);
        modifiers(|k| {
            (middle || !self.trigger.includes(k)) && self.trigger.physical(k) && pressed(k)
        })
    }

    fn emit(&self, touch: Option<Touch>, change: impl FnOnce(&mut Input)) {
        // A temporarily unavailable pointer must not drop a key-up or
        // cancellation. Keep the last coordinates until the next sample.
        let point = cursor();
        let shift = self.extra_modifiers() & shortcuts::SHIFT != 0;
        let left = pressed(VK_LBUTTON) || self.swallowed.contains(&VK_LBUTTON);
        let Ok(mut feed) = self.feed.lock() else {
            return;
        };
        if let Some(session) = self.session {
            feed.focus = session.focus;
        }
        let input = &mut feed.current;
        if let Ok(point) = point {
            input.x = point.x as f32;
            input.y = point.y as f32;
        }
        input.shift = shift;
        input.left = left;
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

    fn recording(&self) -> Option<(usize, [i32; 4])> {
        self.feed.lock().ok()?.recording
    }

    fn claim_escape(&self, owner: HWND, time: u32) -> bool {
        // A pending ring over the focused canvas owns Escape even during its
        // opening delay. Otherwise the same press also discards the recording.
        self.ready(time)
            || (self.chord.independent == 0
                && self.cfg.radial
                && self
                    .recording()
                    .is_some_and(|(board, _)| board != 0 && board == owner as usize))
    }

    fn destination(&self, owner: HWND, detached: bool) -> Option<Session> {
        let recording = self.recording();
        Session::at_press(
            owner,
            cursor().ok()?,
            self.cfg.under_pointer,
            detached,
            |point| recording_hit(window_at(point), point, recording),
            |hwnd| {
                if hwnd != owner
                    && !self.cfg.excluded_apps.is_empty()
                    && process_name(window_pid(owner)).is_some_and(|app| self.cfg.excluded(&app))
                {
                    return None;
                }
                if recording.is_some_and(|(board, _)| board != 0 && board == hwnd as usize)
                    && window_pid(hwnd) == std::process::id()
                {
                    // A foreground-only gesture after clicking the recorder
                    // must not move the canvas or steal the last app's focus.
                    if !self.cfg.excluded_apps.is_empty()
                        && self.cfg.excluded(&process_name(std::process::id())?)
                    {
                        return None;
                    }
                    return PressMode::Preview.for_trigger(&self.cfg, detached);
                }
                window_mode(&self.cfg, hwnd)?.for_trigger(&self.cfg, detached)
            },
        )
    }

    fn begin(&mut self, session: Session, middle: bool, time: u32) {
        self.trigger.armed = false;
        self.began = time;
        self.last_motion_wake = time;
        self.session = Some(session);
        if middle {
            self.swallowed.push(VK_MBUTTON);
        }
        self.emit(None, |v| {
            v.x = session.origin.x as f32;
            v.y = session.origin.y as f32;
            v.detached = self.chord.independent != 0;
            v.target_id = session.mode.target_id();
            v.preview_only = session.mode == PressMode::Preview;
            v.trigger = true;
            v.middle = middle;
            v.keys.clear();
        });
    }

    fn motion(&mut self, time: u32) {
        // Moving outside the settings HWND doesn't generate a CPUI pointer
        // event. Wake the sampler without queuing positions or blocking the
        // hook. The regular display timer still samples high-rate motion.
        if self.session.is_some()
            && time.wrapping_sub(self.last_motion_wake) >= 8
            && let Ok(feed) = self.feed.try_lock()
            && feed.current.trigger
        {
            self.last_motion_wake = time;
            feed.edges.wake_pointer();
        }
    }

    fn check_settings_trigger(&mut self, settings: usize, time: u32) {
        // This runs on the hook thread, after Windows has updated its async
        // state. Check focus again because a posted sample can arrive late.
        let current = settings_window();
        let foreground = unsafe { GetForegroundWindow() };
        if current == 0 || foreground as usize != current {
            self.end_sampled_press();
            return;
        }
        if !self.cfg.enabled
            || settings != current
            || self.chord.independent != 0
            || self.swallowed.contains(&VK_MBUTTON)
            || self.injected_modifiers != 0
        {
            self.pending_edge = None;
            return;
        }
        let edge = self.trigger.missing_edge(self.trigger_down, |k| {
            self.trigger.physical(k) && pressed(k)
        });
        // Two successive samples rule out a hook that is still in flight.
        // A genuine hook transition below clears the pending correction.
        let pending = self.pending_edge.take();
        let Some((key, down)) = edge else { return };
        if let Some(first) = pending
            && (first.key, first.down) == (key, down)
        {
            self.handle_event(key, down, first.time, Some(first));
        } else {
            self.pending_edge = Some(SampledEdge {
                key,
                down,
                time,
                session: if down {
                    self.destination(foreground, false)
                } else {
                    None
                },
            });
        }
    }

    fn end_sampled_press(&mut self) {
        self.pending_edge = None;
        if !self.sampled_press {
            return;
        }
        self.sampled_press = false;
        self.trigger_down = false;
        self.trigger.armed = false;
        self.clicks[0] = Taps::default();
        if self.chord.independent == 0 && self.session.take().is_some() {
            self.end_session(true);
        }
    }

    fn event(&mut self, key: VIRTUAL_KEY, down: bool, time: u32) -> bool {
        self.handle_event(key, down, time, None)
    }

    fn handle_event(
        &mut self,
        key: VIRTUAL_KEY,
        down: bool,
        time: u32,
        sampled: Option<SampledEdge>,
    ) -> bool {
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
            self.pending_edge = None;
            // A low-level hook runs before Windows updates GetAsyncKeyState
            // for this event. Overlay the current transition on the other keys.
            let held = |k| self.trigger.physical(k) && if k == key { down } else { pressed(k) };
            let complete = self.trigger.complete(held);
            if self.trigger_down && !complete {
                self.trigger_down = false;
                self.sampled_press = false;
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
                    self.sampled_press = sampled.is_some();
                    self.trigger.armed =
                        self.clicks[0].press(time, interval) || !self.cfg.double_click;
                }
                if self.trigger.armed && extras == 0 {
                    self.trigger.armed = false;
                    let target = match sampled {
                        Some(first) => first.session,
                        None => self.destination(unsafe { GetForegroundWindow() }, false),
                    };
                    if let Some(session) = target {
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
                    .is_none_or(|s| !s.accepts(unsafe { GetForegroundWindow() }))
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
        if let Some(mut session) = self.session
            && !session.accepts(owner)
        {
            if session.mode == PressMode::Preview
                || !self.chord.follow_focus
                || self
                    .destination(owner, true)
                    .is_none_or(|s| s.mode == PressMode::Preview)
            {
                return false;
            }
            session.focus.owner = owner as usize;
            self.session = Some(session);
            self.chord.follow_focus = false;
        }
        if key == VK_ESCAPE {
            if !active || repeat {
                return false;
            }
            let claim = self.claim_escape(owner, time);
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
                && (session.mode == PressMode::Preview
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
                .filter(|s| s.mode != PressMode::Preview)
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
        let point = cursor();
        if let Ok(mut feed) = self.feed.lock() {
            if self.chord.independent != 0
                && let Some(session) = self.session
            {
                // A detached binding can replace a pending settings preview.
                feed.focus = session.focus;
                feed.current.detached = true;
                feed.current.preview_only = false;
                feed.current.target_id = session.mode.target_id();
            }
            let mut input = feed.current.clone();
            if let Ok(point) = point {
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
        let cancelled = !session.accepts(owner)
            && !(session.mode != PressMode::Preview
                && self.chord.follow_focus
                && self
                    .destination(owner, true)
                    .is_some_and(|s| s.mode != PressMode::Preview));
        self.end_session(cancelled);
    }

    fn end_session(&mut self, cancelled: bool) {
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
        let key = sided_key(
            event.vkCode as u16,
            event.scanCode,
            event.flags & LLKHF_EXTENDED != 0,
        );
        let down = matches!(msg as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if event.flags & LLKHF_INJECTED == 0 {
            use crate::desktop::modifier_tap::{self, Key};
            modifier_tap::event(
                match key {
                    VK_LCONTROL | VK_RCONTROL => Key::Control,
                    VK_LSHIFT | VK_RSHIFT => Key::Shift,
                    VK_LMENU | VK_RMENU => Key::Alt,
                    _ => Key::Other,
                },
                down,
            );
        }
        if event.flags & LLKHF_INJECTED == 0
            && route(|r| {
                r.injected_modifiers &= !modifier_bit(key);
                r.event(key, down, event.time)
            })
        {
            return 1;
        }
        if event.flags & LLKHF_INJECTED != 0 && modifier_bit(key) != 0 {
            route(|r| {
                let bit = modifier_bit(key);
                if down {
                    r.injected_modifiers |= bit;
                } else {
                    r.injected_modifiers &= !bit;
                }
                r.pending_edge = None;
                false
            });
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, msg, data) }
}

// Only while a long screenshot is auto-scrolling. A wheel event through
// the live aperture goes straight to the application, bypassing CPUI.
// Signal the driver to stop, without intercepting or replaying the input.
struct ActiveScroll {
    region: [i32; 4],
    stop: Arc<std::sync::atomic::AtomicBool>,
}
impl ActiveScroll {
    fn wheel(&self, x: i32, y: i32) {
        let [left, top, w, h] = self.region;
        if x >= left && x < left.saturating_add(w) && y >= top && y < top.saturating_add(h) {
            self.stop.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

static SCROLL: Mutex<Option<ActiveScroll>> = Mutex::new(None);
pub(crate) struct ScrollWatch(Arc<std::sync::atomic::AtomicBool>);
impl ScrollWatch {
    pub(crate) fn new(region: [i32; 4], cancel: &Arc<std::sync::atomic::AtomicBool>) -> Self {
        if let Ok(mut active) = SCROLL.lock() {
            *active = Some(ActiveScroll {
                region,
                stop: cancel.clone(),
            });
        }
        Self(cancel.clone())
    }
}
impl Drop for ScrollWatch {
    fn drop(&mut self) {
        if let Ok(mut active) = SCROLL.lock()
            && active
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(&s.stop, &self.0))
        {
            *active = None;
        }
    }
}

#[test]
fn only_the_live_aperture_releases_auto_scroll() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let scroll = ActiveScroll {
        region: [-120, -40, 100, 120],
        stop: Arc::new(AtomicBool::new(false)),
    };
    for (x, y) in [(-121, 0), (-20, 0), (-60, -41), (-60, 80)] {
        scroll.wheel(x, y);
        assert!(!scroll.stop.load(Ordering::Acquire));
    }
    scroll.wheel(-120, -40);
    assert!(scroll.stop.load(Ordering::Acquire));
}

unsafe extern "system" fn mouse(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && data != 0 {
        let event = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
        if msg as u32 == WM_MOUSEWHEEL && event.flags & LLMHF_INJECTED == 0 {
            crate::desktop::presenter::wheel((event.mouseData >> 16) as i16);
        }
        // Xoop posts WM_MOUSEWHEEL to its target window, so its steps
        // never pass this hook. Include smooth mouse drivers and VMs.
        if matches!(msg as u32, WM_MOUSEWHEEL | WM_MBUTTONDOWN)
            && let Ok(active) = SCROLL.try_lock()
            && let Some(s) = &*active
        {
            s.wheel(event.pt.x, event.pt.y);
        }
        let key = match msg as u32 {
            WM_MOUSEMOVE if event.flags & LLMHF_INJECTED == 0 => {
                route(|r| {
                    r.motion(event.time);
                    false
                });
                None
            }
            WM_MBUTTONDOWN | WM_MBUTTONUP => Some(VK_MBUTTON),
            WM_LBUTTONDOWN | WM_LBUTTONUP => Some(VK_LBUTTON),
            _ => None,
        };
        if let Some(key) = key {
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
    let router = Router::new(cfg, feed)?;
    let mut pad = router
        .cfg
        .enable_gestures
        .then(touchpad::Pad::new)
        .flatten();
    let _keyboard = Hook::install(WH_KEYBOARD_LL, Some(keyboard))?;
    let _mouse = Hook::install(WH_MOUSE_LL, Some(mouse))?;
    ROUTER.set(Some(router));
    let mut msg = MSG::default();
    unsafe {
        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
    }
    start.send(Ok(unsafe { GetCurrentThreadId() }))?;
    let mut stopped = false;
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        match msg.message {
            CHECK_SETTINGS_TRIGGER if !stopped => {
                route(|r| {
                    r.check_settings_trigger(msg.wParam, msg.time);
                    false
                });
            }
            WM_CANCELMODE => {
                route(|r| {
                    // This message is asynchronous. A fresh press may have
                    // arrived since the UI cleared the previous gesture.
                    if r.feed.lock().is_ok_and(|feed| feed.current.trigger) {
                        return false;
                    }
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
    worker: thread::JoinHandle<()>,
    thread: u32,
    sampling_settings: bool,
}

impl Monitor {
    pub fn new(cfg: &Config, wake: async_channel::Sender<()>) -> Result<Self> {
        let (send, recv) = mpsc::sync_channel(1);
        let feed = Arc::new(Mutex::new(Feed {
            current: Input::default(),
            edges: shortcuts::Events::new(wake),
            recording: None,
            focus: Focus::default(),
        }));
        let data = feed.clone();
        let config = cfg.clone();
        let worker = thread::Builder::new()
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
            worker,
            thread,
            sampling_settings: false,
        })
    }
    pub fn needs_restart(&self, cfg: &Config) -> bool {
        self.worker.is_finished() || shortcuts::rebind(&self.cfg, cfg)
    }

    pub fn cancel(&mut self) {
        self.cancel_unless_owner(0);
    }

    pub fn cancel_on_settings_focus(&mut self) -> bool {
        let mut settings = settings_window();
        if settings == 0 {
            // CPUI can receive activation before registration. A foreign
            // foreground window must never stand in for our settings HWND.
            let foreground = unsafe { GetForegroundWindow() };
            if is_settings_window(foreground) {
                settings = foreground as usize;
            }
        }
        self.cancel_unless_owner(settings)
    }

    fn cancel_unless_owner(&mut self, keep: usize) -> bool {
        if let Ok(mut feed) = self.feed.lock()
            && !feed.clear_unless_owner(keep)
        {
            return false;
        }
        unsafe {
            PostThreadMessageW(self.thread, WM_CANCELMODE, 0, 0);
        }
        true
    }

    pub fn samples(
        &mut self,
        cfg: &Config,
        recording: Option<(usize, [i32; 4])>,
    ) -> Result<Vec<Input>> {
        let mut latest = pointer_input()?;
        // Reuse the existing UI sampling clock. No background key polling,
        // extra timer, or synchronous cross-thread call on activation.
        let settings = settings_window();
        let focused = settings != 0
            && !cfg.trigger.is_empty()
            && cfg.trigger != "middle-mouse"
            && unsafe { GetForegroundWindow() } as usize == settings;
        // One final notification on blur cancels a recovered press. Do not
        // continue sampling keys in other applications to find its release.
        if focused || self.sampling_settings {
            unsafe {
                PostThreadMessageW(self.thread, CHECK_SETTINGS_TRIGGER, settings, 0);
            }
            self.sampling_settings = focused;
        }
        let mut feed = self
            .feed
            .lock()
            .map_err(|_| anyhow::anyhow!("快捷键监听异常"))?;
        feed.recording = recording;
        let mut samples = feed.edges.take();
        latest.trigger = feed.current.trigger;
        if !latest.trigger {
            feed.focus = Focus::default();
        }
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
        if !self.worker.is_finished() {
            unsafe {
                PostThreadMessageW(self.thread, WM_APP, 0, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listener_survives_appearance_changes_and_detects_worker_exit() {
        let (wake, _) = async_channel::bounded(1);
        let mut cfg = Config {
            enabled: false,
            ..Config::default()
        };
        let monitor = Monitor::new(&cfg, wake).unwrap();
        cfg.dark = !cfg.dark;
        cfg.icon += 1;
        assert!(!monitor.needs_restart(&cfg));
        cfg.trigger = "right-control".to_owned();
        assert!(monitor.needs_restart(&cfg));
        assert_ne!(
            unsafe { PostThreadMessageW(monitor.thread, WM_QUIT, 0, 0) },
            0
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !monitor.worker.is_finished() && std::time::Instant::now() < deadline {
            thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(monitor.needs_restart(&monitor.cfg));
    }

    #[test]
    fn focus_notification_keeps_the_first_press_and_its_original_pointer_target() {
        let (wake, _) = async_channel::bounded(1);
        let mut feed = Feed {
            current: Input {
                trigger: true,
                // Settings owns the keyboard, but the pointer is over another app.
                target_id: Some(33),
                ..Input::default()
            },
            edges: shortcuts::Events::new(wake),
            recording: None,
            focus: Focus {
                owner: 22,
                preview: 0,
            },
        };
        feed.edges.push(feed.current.clone());
        assert!(!feed.clear_unless_owner(22));
        assert_eq!(feed.edges.take()[0].target_id, Some(33));
        assert!(feed.current.trigger);
        feed.edges.push(feed.current.clone());
        assert!(feed.clear_unless_owner(44));
        assert!(!feed.current.trigger);
        assert!(feed.edges.take().is_empty());
        assert!(feed.clear_unless_owner(0));
    }

    #[test]
    fn settings_focus_during_a_held_press_keeps_only_the_matching_ring() {
        let settings = 22;
        let press = |owner: usize, hit: usize, mode: PressMode| {
            Session::at_press(
                owner as HWND,
                POINT::default(),
                true,
                false,
                |_| hit as HWND,
                |_| Some(mode),
            )
            .unwrap()
        };
        let (wake, _) = async_channel::bounded(1);
        let mut feed = Feed {
            current: Input::default(),
            edges: shortcuts::Events::new(wake),
            recording: None,
            focus: Focus::default(),
        };
        for owner in [0, 11] {
            let session = press(owner, settings, PressMode::Preview);
            assert!(session.accepts(owner as HWND));
            feed.focus = session.focus;
            feed.current = Input {
                trigger: true,
                preview_only: true,
                ..Input::default()
            };
            feed.edges.push(feed.current.clone());
            assert!(!feed.clear_unless_owner(settings));
            assert!(feed.edges.take()[0].preview_only);
            // No new key-down arrives while held.
            assert!(!feed.clear_unless_owner(settings));
            assert!(feed.current.trigger);
            assert!(feed.clear_unless_owner(0));
            assert!(!feed.current.trigger);
        }
        for other in [
            press(11, 33, PressMode::Preview),
            press(0, 0, PressMode::Preview),
            press(11, 33, PressMode::Control(33)),
        ] {
            feed.focus = other.focus;
            feed.current.trigger = true;
            feed.edges.push(feed.current.clone());
            assert!(feed.clear_unless_owner(settings));
            assert!(feed.edges.take().is_empty());
        }
    }

    #[test]
    fn settings_ring_stays_preview_only_across_tray_restore() {
        use crate::engine::Engine;
        use raw_window_handle::{Win32WindowHandle, WindowHandle};
        use std::num::NonZeroIsize;
        use windows_sys::w;

        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }
        struct Registration;
        impl Drop for Registration {
            fn drop(&mut self) {
                unregister_settings_window();
            }
        }
        let create = |parent: HWND, style, ex| {
            // Use real HWNDs without changing focus or moving the system cursor.
            let hwnd = unsafe {
                CreateWindowExW(
                    ex,
                    w!("BUTTON"),
                    null(),
                    style,
                    24,
                    24,
                    160,
                    120,
                    parent,
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            assert!(!hwnd.is_null());
            Window(hwnd)
        };
        let main = create(
            null_mut(),
            WS_POPUP,
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
        );
        let child = create(main.0, WS_CHILD | WS_VISIBLE, 0);
        let popup = create(main.0, WS_POPUP, WS_EX_TOOLWINDOW);
        let _registration = Registration;
        let raw = Win32WindowHandle::new(NonZeroIsize::new(child.0 as isize).unwrap());
        // SAFETY: child and its parent live until after the registration.
        register_settings_window(&unsafe { WindowHandle::borrow_raw(raw.into()) }).unwrap();
        assert_eq!(settings_window(), main.0 as usize);
        let mut cfg = Config {
            delay: 0,
            ..Config::default()
        };
        assert_eq!(window_mode(&cfg, main.0), None);
        unsafe {
            ShowWindow(main.0, SW_SHOWNOACTIVATE);
            ShowWindow(popup.0, SW_SHOWNOACTIVATE);
        }
        assert_eq!(window_mode(&cfg, popup.0), None);
        unsafe { ShowWindow(popup.0, SW_HIDE) };
        let press = Session::at_press(
            main.0,
            POINT { x: 70, y: 70 },
            true,
            false,
            window_at,
            |hwnd| window_mode(&cfg, hwnd),
        )
        .unwrap();
        assert_eq!(press.mode, PressMode::Preview);
        assert!(press.mode.target_id().is_none());
        let activating =
            Session::at_press(null_mut(), press.origin, true, false, window_at, |hwnd| {
                window_mode(&cfg, hwnd)
            })
            .unwrap();
        assert!(activating.accepts(main.0));
        assert!(!activating.accepts(popup.0));
        let id = target_id(main.0, std::process::id());
        assert!(capture_id(id).is_err());
        assert!(capture_at(70., 70.).is_err());
        let before = frames(main.0).unwrap().0;
        let mut engine = Engine::default();
        let start = Input {
            trigger: true,
            preview_only: press.mode == PressMode::Preview,
            target_id: press.mode.target_id(),
            x: press.origin.x as f32,
            y: press.origin.y as f32,
            ..Input::default()
        };
        let ring = engine.tick(&cfg, start.clone()).unwrap().unwrap();
        assert!(ring.ring && ring.frame.is_none());
        // Moving beyond the settings window must only change the selection.
        let mut selection = Input { x: 260., ..start };
        let right = engine.tick(&cfg, selection.clone()).unwrap().unwrap();
        assert_eq!(right.choice.action, Some(crate::layout::Action::Right));
        assert!(right.ring && right.frame.is_none());
        // A linked shortcut can also change the highlight, never placement.
        selection.keys.push("left".into());
        let left = engine.tick(&cfg, selection).unwrap().unwrap();
        assert_eq!(left.choice.action, Some(crate::layout::Action::Left));
        assert!(left.ring && left.frame.is_none());
        let release = Input {
            preview_only: true,
            ..Input::default()
        };
        assert!(engine.tick(&cfg, release).unwrap().is_none());
        assert!(!engine.busy());
        assert_eq!(engine.completed, 0);
        assert_eq!(frames(main.0).unwrap().0, before);
        cfg.radial = false;
        assert_eq!(window_mode(&cfg, main.0), None);
        cfg.radial = true;
        cfg.excluded_apps
            .push(process_name(std::process::id()).unwrap());
        assert_eq!(window_mode(&cfg, main.0), None);
        cfg.excluded_apps.clear();
        unsafe { ShowWindow(main.0, SW_HIDE) };
        assert_eq!(window_mode(&cfg, main.0), None);
        unsafe { ShowWindow(main.0, SW_SHOWNOACTIVATE) };
        assert_eq!(window_mode(&cfg, main.0), Some(PressMode::Preview));
        assert!(capture_id(id).is_err());
        unregister_settings_window();
        assert_eq!(window_mode(&cfg, main.0), None);
        assert!(capture_id(id).is_err());
    }

    #[test]
    fn unregistered_settings_still_show_only_the_ring() {
        use crate::engine::Engine;
        use windows_sys::w;

        // Simulate CPUI showing an ordinary main window before registration.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("Xoop"),
                WS_OVERLAPPEDWINDOW,
                40,
                40,
                500,
                300,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!hwnd.is_null());
        let id = target_id(hwnd, std::process::id());
        let mut cfg = Config {
            delay: 0,
            ..Config::default()
        };
        assert_eq!(window_mode(&cfg, hwnd), None);
        unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        assert_eq!(window_mode(&cfg, hwnd), Some(PressMode::Preview));
        assert!(capture_id(id).is_err());
        // A detached shortcut must also reject the window, even with its ID.
        let detached = Input {
            x: 250.,
            y: 180.,
            trigger: true,
            detached: true,
            target_id: Some(id),
            ..Input::default()
        };
        assert!(Engine::default().tick(&cfg, detached).is_err());
        cfg.excluded_apps
            .push(process_name(std::process::id()).unwrap());
        assert_eq!(window_mode(&cfg, hwnd), None);
        cfg.excluded_apps.clear();
        cfg.radial = false;
        assert_eq!(window_mode(&cfg, hwnd), None);
        unsafe { DestroyWindow(hwnd) };
        assert!(!settings_surface(hwnd));
    }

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
                        Some(PressMode::Preview)
                    } else {
                        Some(PressMode::Control(hwnd as u64))
                    }
                },
            )
            .unwrap()
        };
        let ring = press(true, false);
        assert_eq!(press(true, true).mode.target_id(), Some(99));
        assert_eq!(press(false, false).mode.target_id(), Some(99));
        hit.set(null_mut());
        assert_eq!(press(true, false).mode, PressMode::Preview);
        hit.set(owner);
        assert_eq!(ring.mode.target_id(), Some(4));
        assert_eq!(ring.focus.owner, owner as usize);
    }

    #[test]
    fn focused_recording_canvas_keeps_focus_guard_and_does_not_redirect_detached_keys() {
        let board = 77usize as HWND;
        let target = 42usize as HWND;
        let press = |under_pointer, detached| {
            Session::at_press(
                board,
                POINT { x: -640, y: 120 },
                under_pointer,
                detached,
                |_| target,
                |hwnd| (hwnd == target).then_some(PressMode::Control(123)),
            )
        };
        let session = press(true, false).unwrap();
        assert_eq!(session.mode.target_id(), Some(123));
        assert!(session.accepts(board));
        assert!(!session.accepts(target));
        assert!(press(true, true).is_none());
        assert!(press(false, false).is_none());
    }

    #[test]
    fn escape_during_ring_delay_does_not_also_cancel_the_focused_recording() {
        let (wake, _) = async_channel::bounded(1);
        let board = 77usize as HWND;
        let feed = Arc::new(Mutex::new(Feed {
            current: Input::default(),
            edges: shortcuts::Events::new(wake),
            recording: Some((board as usize, [-900, 0, 900, 600])),
            focus: Focus::default(),
        }));
        let cfg = Config {
            delay: 300,
            radial: true,
            ..Config::default()
        };
        let mut router = Router::new(cfg, feed.clone()).unwrap();
        router.began = 100;
        assert!(router.claim_escape(board, 120));
        assert!(!router.claim_escape(99usize as HWND, 120));
        router.chord.independent = shortcuts::CTRL;
        assert!(!router.claim_escape(board, 120));
        router.chord.independent = 0;
        feed.lock().unwrap().recording = None;
        assert!(!router.claim_escape(board, 120));
        assert!(router.claim_escape(board, 401));
    }

    #[test]
    fn only_foreign_shell_surfaces_fall_back_to_preview() {
        assert!(shell_surface(true, ""));
        for shell in [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
        ] {
            assert!(shell_surface(false, shell));
        }
        for other in ["", "CabinetWClass", "tool window", "Notepad"] {
            assert!(!shell_surface(false, other));
        }
    }

    #[test]
    fn sampled_press_keeps_its_first_target_and_cancels_on_blur() {
        let (wake, _) = async_channel::bounded(1);
        let feed = Arc::new(Mutex::new(Feed {
            current: Input::default(),
            edges: shortcuts::Events::new(wake),
            recording: None,
            focus: Focus::default(),
        }));
        let cfg = Config {
            trigger: "left-shift".into(),
            double_click: false,
            enabled: true,
            ..Config::default()
        };
        let mut router = Router::new(cfg, feed.clone()).unwrap();
        for mode in [PressMode::Preview, PressMode::Control(33)] {
            let first = SampledEdge {
                key: VK_LSHIFT,
                down: true,
                time: 50,
                session: Some(Session {
                    focus: Focus {
                        owner: 22,
                        preview: 0,
                    },
                    origin: POINT { x: -123, y: 456 },
                    mode,
                }),
            };
            router.handle_event(first.key, first.down, first.time, Some(first));
            let start = feed.lock().unwrap().current.clone();
            assert!(start.trigger);
            assert_eq!(start.preview_only, mode == PressMode::Preview);
            assert_eq!(start.target_id, mode.target_id());
            assert_eq!((start.x, start.y), (-123., 456.));
            router.end_sampled_press();
            assert!(router.session.is_none());
            assert!(!router.trigger_down && !router.sampled_press);
            let edges = feed.lock().unwrap().edges.take();
            assert!(
                edges[edges.len() - 2]
                    .keys
                    .iter()
                    .any(|key| key == "escape")
            );
            assert!(!edges.last().unwrap().trigger);
        }
    }

    #[test]
    fn settings_reconciliation_repairs_only_missing_chord_transitions() {
        let configured = |trigger: &str| {
            Trigger::new(&Config {
                trigger: trigger.into(),
                side_dependent: true,
                ..Config::default()
            })
            .unwrap()
        };
        let trigger = configured("left-shift+left-command");
        let edge = |held, keys: &[VIRTUAL_KEY]| trigger.missing_edge(held, |k| keys.contains(&k));
        assert_eq!(edge(false, &[VK_LSHIFT]), None);
        assert_eq!(edge(false, &[VK_LSHIFT, VK_RWIN]), None);
        assert_eq!(edge(false, &[VK_LSHIFT, VK_LWIN, VK_LCONTROL]), None);
        assert_eq!(edge(false, &[VK_LSHIFT, VK_LWIN]), Some((VK_LWIN, true)));
        assert_eq!(edge(true, &[VK_LSHIFT, VK_LWIN]), None);
        assert_eq!(edge(true, &[VK_LSHIFT]), Some((VK_LWIN, false)));
        assert_eq!(edge(true, &[VK_LWIN]), Some((VK_LSHIFT, false)));
        assert_eq!(configured("").missing_edge(false, |_| true), None);
        assert_eq!(
            configured("left-control+right-alt")
                .missing_edge(false, |k| [VK_LCONTROL, VK_RMENU].contains(&k)),
            None
        );
        let mut bits = 0;
        for (_, left, right) in MODIFIER_PAIRS {
            for key in [left, right] {
                let bit = modifier_bit(key);
                assert!(bit.is_power_of_two());
                assert_eq!(bits & bit, 0);
                bits |= bit;
            }
        }
        assert_eq!(modifier_bit(VK_LEFT), 0);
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
