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

struct Router {
    cfg: Config,
    commands: Vec<(VIRTUAL_KEY, String)>,
    trigger: VIRTUAL_KEY,
    trigger_down: bool,
    began: u32,
    clicks: [Taps; 2],
    swallowed: Vec<VIRTUAL_KEY>,
    chord: shortcuts::Chord,
    window: HWND,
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

    fn eligible(&self) -> bool {
        if !self.cfg.enabled {
            return false;
        }
        let allowed = |target: Target| {
            !self.cfg.excluded(&target.app)
                && (!self.cfg.ignore_fullscreen || !is_fullscreen(&target))
        };
        capture(false).is_ok_and(allowed)
            && (!self.cfg.under_pointer || capture(true).is_ok_and(allowed))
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
                    && !self.window.is_null()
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
            } else if !self.window.is_null() {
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
            if self.trigger_down || !self.window.is_null() {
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
            if !self.eligible() {
                return false;
            }
            self.window = unsafe { GetForegroundWindow() };
            if middle {
                self.swallowed.push(key);
            }
            self.emit(None, |v| {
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
            if self.window.is_null()
                || !self.cfg.pointer_control
                || !self.ready(time)
                || unsafe { GetForegroundWindow() } != self.window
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
        let active = !self.window.is_null();
        let owner = unsafe { GetForegroundWindow() };
        if active && owner != self.window {
            if !self.chord.follow_focus || !self.eligible() {
                return false;
            }
            self.window = owner;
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
        if !active {
            if !self.eligible()
                || !self
                    .chord
                    .activate(key, hit, all, time, interval, self.cfg.double_click)
            {
                self.chord.reset();
                return false;
            }
            self.began = time;
            self.window = unsafe { GetForegroundWindow() };
            self.emit(None, |v| {
                v.trigger = true;
                v.middle = false;
                v.keys.clear();
            });
        }
        let wait = shortcuts::wait(
            &self.cfg,
            self.swallowed.contains(&VK_MBUTTON),
            self.began,
            time,
        );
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
        if self.window.is_null() {
            return;
        }
        // Include motion that both began and ended between UI samples.
        let cancelled = unsafe { GetForegroundWindow() } != self.window
            && !(self.chord.follow_focus && self.eligible());
        self.emit(None, |v| {
            if cancelled {
                v.keys = vec!["escape".into()]
            }
        });
        self.window = null_mut();
        self.chord.reset();
        self.emit(None, |v| {
            v.trigger = false;
            v.middle = false;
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
                    event.vkCode as u16,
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
        window: null_mut(),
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
                    r.window = null_mut();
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
