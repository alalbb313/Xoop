use crate::{
    config::Config,
    gesture::{Choice, Gesture},
    layout::{Action, Rect},
    platform::{self, Input, Phase, Screen, Target},
    snap,
    touch::Stroke,
    workspace::{self, display_at},
};
use Action::*;
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashMap, VecDeque},
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Visual {
    pub screen: Rect,
    pub anchor: (f32, f32),
    pub choice: Choice,
    pub frame: Option<Rect>,
    pub ring: bool,
    pub corner: f32,
}

struct Session {
    gesture: Gesture,
    target: Target,
    screens: Vec<Screen>,
    screen: usize,
    origin_screen: usize,
    stroke: Option<Stroke>,
    drag: bool,
    started: Instant,
    resolved: Option<Rect>,
    live: bool,
    binding_index: Option<usize>,
    undo_depth: usize,
    corner: f32,
}
#[derive(Default)]
struct History {
    initial: Option<Rect>,
    undo: VecDeque<Rect>,
    last: Option<Choice>,
}
impl History {
    fn record(&mut self, old: Rect) {
        self.initial.get_or_insert(old);
        if self.undo.back() != Some(&old) {
            self.undo.push_back(old);
        }
        if self.undo.len() > 32 {
            self.undo.pop_front();
        }
    }
}
struct Stashed {
    target: Rc<Target>,
    strip: Rect,
    armed: bool,
    entered: Option<Instant>,
}
struct Tween {
    target: Rc<Target>,
    from: Rect,
    dest: Rect,
    started: Instant,
    duration: f32,
}
impl Tween {
    fn advance(&self, finish: bool) -> Result<bool> {
        let t = if finish {
            1.
        } else {
            (self.started.elapsed().as_secs_f32() / self.duration).min(1.)
        };
        let mix = |a: f32, b: f32| b + (a - b) * (1. - t).powi(3);
        let (a, b) = (self.from, self.dest);
        platform::place(
            &self.target,
            if t == 1. {
                b
            } else {
                Rect::new(mix(a.x, b.x), mix(a.y, b.y), mix(a.w, b.w), mix(a.h, b.h)).rounded()
            },
        )?;
        Ok(t == 1.)
    }
}

/// A preview must not acquire a different application after a press on
/// the desktop or on Xoop itself. There is intentionally no Target here.
#[cfg(any(target_os = "macos", target_os = "windows"))]
struct RingOnly {
    gesture: Gesture,
    screen: Rect,
    started: Instant,
}
#[cfg(any(target_os = "macos", target_os = "windows"))]
impl RingOnly {
    fn new(input: &Input) -> Result<Self> {
        let screens = platform::screens()?;
        let i = display_at(&screens, (input.x, input.y)).unwrap_or_default();
        let screen = screens.get(i).context("未找到显示器")?.bounds;
        Ok(Self {
            gesture: Gesture::new(input),
            screen,
            started: Instant::now(),
        })
    }
    fn update(&mut self, cfg: &Config, input: Input) -> Option<Visual> {
        if self.gesture.update(input, cfg) {
            self.started = Instant::now();
        }
        let choice = self.gesture.choice;
        if cfg.trigger_timeout > 0
            && self.started.elapsed() >= Duration::from_secs(cfg.trigger_timeout.into())
        {
            return None;
        }
        let (x, y) = self.gesture.anchor;
        let anchor = if cfg.lock_center || !self.screen.contains(x, y) {
            self.screen.center()
        } else {
            (x, y)
        };
        Some(Visual {
            screen: self.screen,
            anchor,
            choice,
            frame: None,
            corner: cfg.corner as f32,
            ring: !cfg.hide_no_selection || !matches!(choice.action, None | Some(NoAction)),
        })
    }
}

#[derive(Clone, Copy)]
enum CommitSource {
    Trigger,
    Gesture,
    Snap,
    Command,
}

impl CommitSource {
    // LoopManager.closeLoop records one use per interactive session. Snapping
    // and commands share the window operations, but never advance icon unlocks.
    fn final_action(self, choice: Choice) -> Option<(Action, bool)> {
        let action = choice.action?;
        // Focus is applied while selecting, not when the trigger is released.
        if action == NoAction || action.focuses() {
            return None;
        }
        let counts_as_loop = matches!(self, Self::Trigger | Self::Gesture);
        Some((action, counts_as_loop))
    }
}

#[derive(Default)]
pub struct Engine {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    ring_only: Option<RingOnly>,
    session: Option<Session>,
    history: HashMap<u64, History>,
    stash: Vec<Stashed>,
    pressed: Option<(Instant, Input)>,
    blocked: bool,
    mouse_down: bool,
    drag: Option<Session>,
    dragging: bool,
    tween: Option<Tween>,
    pub completed: u32,
}

fn allowed(cfg: &Config, target: &Target) -> bool {
    !cfg.excluded(&target.app) && !(cfg.ignore_fullscreen && platform::is_fullscreen(target))
}
fn candidates(cfg: &Config, t: &Target) -> Result<Vec<Target>> {
    Ok(platform::windows()?
        .into_iter()
        .filter(|w| w.id != t.id && allowed(cfg, w))
        .collect())
}
fn nearest(cfg: &Config, t: &Target, a: Action) -> Result<Target> {
    let mut list = candidates(cfg, t)?;
    let index = workspace::relative(
        a,
        t.frame,
        list.iter().enumerate().map(|(i, w)| (i, w.frame)),
    )
    .context("该方向没有其他窗口")?;
    Ok(list.swap_remove(index))
}
impl Session {
    fn pointer_origin(input: &Input, drag: bool, use_pointer: bool) -> Option<(f32, f32)> {
        (drag || (use_pointer && !input.detached)).then_some((input.x, input.y))
    }

    fn start(cfg: &Config, input: &Input, drag: bool) -> Result<Self> {
        // A pending animation can move a different window over the same
        // pixel before this sample arrives. Resolve the original window only.
        let target = match input.target_id.filter(|_| !drag) {
            #[cfg(not(target_os = "macos"))]
            Some(id) => platform::capture_id(id)?,
            _ => match Self::pointer_origin(input, drag, cfg.under_pointer) {
                Some((x, y)) => platform::capture_at(x, y)?,
                None => platform::capture(false)?,
            },
        };
        #[cfg(target_os = "macos")]
        ensure!(
            drag || input.target_id.is_none_or(|id| id == target.id),
            "目标窗口已更换或关闭"
        );
        Self::with_target(cfg, input, drag, target)
    }
    fn with_target(cfg: &Config, input: &Input, drag: bool, target: Target) -> Result<Self> {
        ensure!(allowed(cfg, &target), "此窗口已排除");
        let mut screens = platform::screens()?;
        ensure!(!screens.is_empty(), "未找到显示器");
        #[cfg(target_os = "macos")]
        crate::spaces::reserve_stage_strip(cfg, &mut screens);
        workspace::sort_screens(&mut screens, cfg.screen_order == 1);
        let origin_screen = display_at(&screens, target.frame.center()).unwrap_or_default();
        let screen = Self::pointer_origin(input, drag, cfg.pointer_screen)
            .and_then(|point| display_at(&screens, point))
            .unwrap_or(origin_screen);
        let corner = cfg.corner as f32;
        #[cfg(target_os = "macos")]
        let corner = if cfg.match_corner && !drag {
            crate::material::radius(&target)
                .map(|r| (r - cfg.inset as f32).max(0.))
                .unwrap_or(corner)
        } else {
            corner
        };
        Ok(Self {
            corner,
            gesture: Gesture::new(input),
            target,
            screens,
            screen,
            origin_screen,
            stroke: None,
            drag,
            started: Instant::now(),
            resolved: None,
            live: false,
            binding_index: None,
            undo_depth: 0,
        })
    }

    fn visual(&self, cfg: &Config, engine: &Engine) -> Visual {
        let choice = self.gesture.choice;
        let work = cfg.padded_work(self.screens[self.screen].work);
        let hist = engine.history.get(&self.target.id);
        let settings = self
            .binding_index
            .and_then(|i| cfg.bindings.get(i))
            .and_then(|b| b.settings_at(choice.index));
        let frame = match choice.action {
            None | Some(NoAction | Minimize | Hide | MinimizeOthers) => None,
            Some(a) if a.space().is_some() || a.focuses() => None,
            Some(Undo) => hist.and_then(|h| {
                h.undo
                    .iter()
                    .rev()
                    .nth(self.undo_depth.saturating_sub(1))
                    .copied()
            }),
            Some(Initial) => hist.and_then(|h| h.initial),
            Some(Unstash) => engine.stash.last().map(|w| w.target.frame),
            Some(Fullscreen) => Some(self.screens[self.screen].bounds),
            Some(Stash) if settings.is_some() => settings.map(|v| {
                v.stash_frame(
                    self.screens[self.screen].bounds,
                    work,
                    self.target.frame,
                    hist.and_then(|h| h.initial),
                    cfg.padding(),
                    cfg.stash_padding as f32,
                )
            }),
            Some(Custom) if settings.is_some() => settings.map(|v| {
                v.frame(
                    work,
                    self.target.frame,
                    hist.and_then(|h| h.initial),
                    cfg.padding(),
                )
            }),
            Some(Stash) => {
                let bounds = self.screens[self.screen].bounds;
                let mut r = self.target.frame.bounded(work);
                let pad = (cfg.stash_padding as f32).min(r.w);
                r.x = if r.center().0 < bounds.center().0 {
                    bounds.x - r.w + pad
                } else {
                    bounds.x + bounds.w - pad
                };
                Some(r)
            }
            Some(Custom) => {
                let [x, y, w, h] = cfg.custom_frame.map(|n| n as f32 / 100.);
                let a = work.inset(cfg.padding());
                Some(
                    Rect::new(a.x + x * a.w, a.y + y * a.h, w * a.w, h * a.h)
                        .bounded(a)
                        .rounded(),
                )
            }
            Some(FillAvailableSpace) => self.resolved,
            Some(a) if a.changes_screen() => self.resolved,
            Some(a) if a.adjusts() => self.resolved,
            Some(act) => Some(act.frame(work, self.target.frame, cfg.padding(), cfg.step as f32)),
        };
        // Preview the same minimum-size correction the native settings
        // window will apply on commit. Restore and stash use saved frames.
        #[cfg(not(target_os = "windows"))]
        let frame = match choice.action {
            Some(Undo | Initial | Fullscreen | Stash | Unstash) => frame,
            _ => frame.map(|r| self.target.fit_frame(r, work)),
        };
        let screen = frame
            .and_then(|r| display_at(&self.screens, r.center()))
            .filter(|_| choice.action != Some(Stash))
            .unwrap_or(self.screen);
        let screen = self.screens[screen].bounds;
        let (x, y) = self.gesture.anchor;
        let empty = matches!(choice.action, None | Some(NoAction));
        Visual {
            corner: self.corner,
            screen,
            anchor: if !cfg.lock_center && screen.contains(x, y) {
                (x, y)
            } else {
                screen.center()
            },
            choice,
            frame,
            ring: !self.drag && !(empty && (self.stroke.is_some() || cfg.hide_no_selection)),
        }
    }

    fn select(&mut self, cfg: &Config, previous: Option<Rect>) -> Result<()> {
        let Some(mut action) = self.gesture.choice.action else {
            self.resolved = None;
            return Ok(());
        };
        if action == Cycle {
            action = cfg.custom_cycle[0];
            self.gesture.choice.action = Some(action);
        }
        let work = cfg.padded_work(self.screens[self.screen].work);
        let origin = previous.unwrap_or(self.target.frame);
        self.resolved = if action.changes_screen() {
            let (dest, frame) = workspace::move_to_screen(
                cfg,
                &self.screens,
                action,
                self.origin_screen,
                self.screen,
                self.target.frame,
                previous,
            )
            .context("该方向没有其他显示器")?;
            self.screen = dest;
            Some(frame)
        } else if action == FillAvailableSpace {
            let windows = platform::windows()?;
            Some(
                workspace::fill(
                    work,
                    self.target.frame,
                    windows
                        .iter()
                        .filter(|w| w.id != self.target.id)
                        .map(|w| w.frame),
                )
                .inset(cfg.padding()),
            )
        } else if action.adjusts() {
            Some(action.frame(work, origin, cfg.padding(), cfg.step as f32))
        } else {
            None
        };
        Ok(())
    }
}

impl Engine {
    pub fn busy(&self) -> bool {
        self.pressed.is_some()
            || self.session.is_some()
            || self.drag.is_some()
            || self.tween.is_some()
    }
    pub fn blocked(&self) -> bool {
        self.blocked
    }
    pub fn suspend(&mut self) {
        self.cancel();
        self.blocked = false;
        self.mouse_down = false;
        let _ = self.animate(true);
    }
    pub fn cancel(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            self.ring_only = None;
        }
        self.blocked = true;
        self.pressed = None;
        self.drag = None;
        self.dragging = false;
        if let Some(s) = self.session.take()
            && s.live
        {
            let _ = platform::place(&s.target, s.target.frame);
        }
    }
    fn animate(&mut self, finish: bool) -> Result<()> {
        if let Some(tween) = self.tween.take()
            && !tween.advance(finish)?
        {
            self.tween = Some(tween);
        }
        Ok(())
    }
    pub fn tick(&mut self, cfg: &Config, input: Input) -> Result<Option<Visual>> {
        self.animate(input.trigger || input.left || input.touch.is_some())?;
        let pressed = input.left && !self.mouse_down;
        self.mouse_down = input.left;
        if !cfg.enabled || input.keys.iter().any(|k| k == "escape") {
            self.cancel();
            return Ok(None);
        }
        if self.blocked {
            if !input.trigger {
                self.blocked = false;
            }
            return Ok(None);
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if !input.trigger && self.ring_only.take().is_some() {
            self.pressed = None;
            return Ok(None);
        }
        // Settings suppresses idle drags and touches, never the release of
        // a real gesture that began over another app.
        if !input.trigger && input.preview_only && self.session.is_none() {
            self.pressed = None;
            return Ok(None);
        }
        if self.session.as_ref().is_some_and(|s| s.stroke.is_some())
            || (cfg.enable_gestures
                && input.touch.is_some()
                && !input.trigger
                && self.session.is_none()
                && !input.left)
        {
            return self.touch(cfg, input);
        }
        if !input.trigger {
            self.pressed = None;
            if let Some(s) = self.session.take() {
                self.commit(s, cfg, CommitSource::Trigger)?;
            } else if (cfg.window_snapping || cfg.restore_on_drag || !self.stash.is_empty())
                && (input.left || self.drag.is_some())
            {
                return self.drag(cfg, &input, pressed);
            } else if !self.stash.is_empty() {
                self.hover(input.x, input.y)?
            }
            return Ok(None);
        }
        self.drag = None;
        self.dragging = false;
        // A modifier may be both the radial trigger and the first part of a
        // detached binding. Abandon any preview (including live placement)
        // before selecting the foreground window for the completed chord.
        if self
            .pressed
            .as_ref()
            .is_some_and(|(_, start)| start.detached != input.detached)
        {
            self.cancel();
            self.blocked = false;
        }
        if self.session.is_none() {
            let (time, start) = self
                .pressed
                .get_or_insert_with(|| (Instant::now(), input.clone()));
            // The macOS tap buffers the last matched binding during the delay
            // and emits the session only once the timer fires.
            let delay = if cfg!(target_os = "macos")
                || input.binding_index.is_some()
                || (input.middle && !cfg.middle_delay)
            {
                0
            } else {
                cfg.delay
            };
            if time.elapsed() < Duration::from_millis(delay.into()) {
                return Ok(None);
            }
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                if self.ring_only.is_none() {
                    if start.preview_only || input.preview_only {
                        self.ring_only = Some(RingOnly::new(start)?);
                    } else {
                        match Session::start(cfg, start, false) {
                            Ok(session) => self.session = Some(session),
                            #[cfg(target_os = "macos")]
                            Err(e) if e.is::<platform::NoWindow>() => {
                                self.ring_only = Some(RingOnly::new(start)?)
                            }
                            Err(e) => return Err(e),
                        }
                    }
                }
                if let Some(ring) = self.ring_only.as_mut() {
                    let visual = ring.update(cfg, input);
                    if visual.is_none() {
                        self.cancel();
                    }
                    return Ok(visual);
                }
            }
            #[cfg(target_os = "linux")]
            {
                self.session = Some(Session::start(cfg, start, false)?);
            }
        }
        let mut s = self.session.take().unwrap();
        let old = s.visual(cfg, self);
        let change = s.gesture.update(input.clone(), cfg);
        if change {
            s.started = Instant::now();
            s.binding_index = input.binding_index.or_else(|| {
                if input.keys.is_empty() {
                    return None;
                }
                let matched = cfg.binding_for(&input.keys)?;
                cfg.bindings.iter().position(|b| std::ptr::eq(b, matched))
            });
            let binding = s.binding_index.and_then(|i| cfg.bindings.get(i));
            if old.choice.action.is_none()
                && !cfg.cycle_restart
                && let Some(last) = self.history.get(&s.target.id).and_then(|h| h.last)
            {
                if let Some(b) = binding {
                    if b.cycle.is_some() || b.action == Cycle {
                        s.gesture.choice = last;
                        s.gesture.choice.binding(b, cfg, cfg.reverse && input.shift);
                    }
                } else if let Some(slot) = last.slot
                    && Some(slot) == s.gesture.choice.slot
                {
                    let cycle = cfg.cycle(slot);
                    if cycle.len() > 1 && last.action == cycle.get(last.index).copied() {
                        s.gesture.choice = last;
                        s.gesture.choice.select(
                            Some(slot),
                            cycle,
                            true,
                            cfg.reverse && input.shift,
                        );
                    }
                }
            }
            s.undo_depth = if s.gesture.choice.action == Some(Undo) {
                let count = self.history.get(&s.target.id).map_or(0, |h| h.undo.len());
                (s.undo_depth + 1).min(count)
            } else {
                0
            };
        } else if cfg.trigger_timeout > 0
            && s.started.elapsed() >= Duration::from_secs(cfg.trigger_timeout.into())
        {
            self.pressed = None;
            self.blocked = true;
            self.commit(s, cfg, CommitSource::Trigger)?;
            return Ok(None);
        }
        self.update_selection(s, cfg, change, old.frame)
    }

    fn update_selection(
        &mut self,
        mut s: Session,
        cfg: &Config,
        changed: bool,
        old: Option<Rect>,
    ) -> Result<Option<Visual>> {
        if changed {
            if let Err(e) = s.select(cfg, old) {
                if s.live {
                    let _ = platform::place(&s.target, s.target.frame);
                }
                return Err(e);
            }
            if let Some(a) = s.gesture.choice.action
                && a != NoAction
            {
                if cfg.haptic_feedback {
                    platform::haptic();
                }
                if a.focuses() {
                    let new = nearest(cfg, &s.target, a)?;
                    platform::focus(&new)?;
                    s.target = new;
                    s.live = false;
                }
            }
        }
        let v = s.visual(cfg, self);
        self.session = Some(s);
        if changed && !cfg.preview {
            let s = self.session.as_mut().unwrap();
            let direct = !matches!(v.choice.action, Some(Fullscreen | Stash | Unstash));
            if let Some(dest) = v.frame.filter(|_| direct) {
                s.live = true;
                platform::place(&s.target, dest)?;
            } else if s.live {
                platform::place(&s.target, s.target.frame)?;
                s.live = false;
            }
        }
        Ok(Some(v))
    }

    fn touch(&mut self, cfg: &Config, input: Input) -> Result<Option<Visual>> {
        let Some(t) = input.touch else {
            return Ok(self.session.as_ref().map(|s| s.visual(cfg, self)));
        };
        if t.phase == Phase::Cancel || input.trigger || input.left {
            self.cancel();
            self.blocked = input.trigger;
            return Ok(None);
        }
        if t.phase == Phase::Start {
            if self.session.is_some() {
                self.cancel();
                self.blocked = false;
            }
            let Ok(mut s) = Session::start(cfg, &input, false) else {
                return Ok(None);
            };
            let r = s.target.frame;
            let titlebar = r.contains(input.x, input.y)
                && input.y <= r.y + cfg.titlebar_height as f32
                && (cfg.under_pointer
                    || platform::capture(true).is_ok_and(|w| w.id == s.target.id));
            if !cfg.gesture_allowed(t.fingers, titlebar) {
                return Ok(None);
            }
            s.stroke = Some(Stroke::new(t.fingers, titlebar));
            self.session = Some(s);
        }
        let Some(mut s) = self.session.take() else {
            return Ok(None);
        };
        let before = s.visual(cfg, self);
        let stroke = s.stroke.as_mut().unwrap();
        if t.fingers != stroke.fingers && t.phase != Phase::End {
            self.session = Some(s);
            self.cancel();
            return Ok(None);
        }
        let changed = stroke.update(t, cfg, &mut s.gesture.choice);
        let v = self.update_selection(s, cfg, changed, before.frame)?;
        if t.phase == Phase::End {
            let s = self.session.take().unwrap();
            self.commit(s, cfg, CommitSource::Gesture)?;
            return Ok(None);
        }
        Ok(v)
    }

    fn drag(&mut self, cfg: &Config, input: &Input, pressed: bool) -> Result<Option<Visual>> {
        if pressed {
            self.dragging = false;
            self.drag = Session::start(cfg, input, true).ok();
        }
        let Some(mut s) = self.drag.take() else {
            return Ok(None);
        };
        let Some(screen) = display_at(&s.screens, (input.x, input.y)) else {
            return Ok(None);
        };
        let Ok(current) = platform::current_frame(&s.target) else {
            return Ok(None);
        };
        if !self.dragging && snap::moved(s.target.frame, current) {
            self.dragging = true;
            self.stash.retain(|w| w.target.id != s.target.id);
            let original = self.history.remove(&s.target.id).and_then(|h| h.initial);
            if cfg.restore_on_drag
                && !cfg.native_layout()
                && let Some(initial) = original
            {
                let mut dest = Rect::new(current.x, current.y, initial.w, initial.h);
                if !dest.contains(input.x, input.y) {
                    dest.x = current.x + current.w - initial.w;
                }
                if !dest.contains(input.x, input.y) {
                    dest.x = input.x - initial.w / 2.;
                }
                dest = dest.bounded(s.screens[screen].work);
                platform::place(&s.target, dest)?;
                s.target.frame = dest;
            }
        }
        s.screen = screen;
        let mut visual = None;
        if self.dragging && cfg.window_snapping {
            let old = s.gesture.choice.action;
            let display = &s.screens[screen];
            let action = snap::direction(display, input.x, input.y, cfg.snap_threshold as f32, old);
            if cfg!(target_os = "macos")
                && cfg.suppress_mission_control
                && input.left
                && input.y == display.bounds.y
                && action.is_some()
            {
                platform::move_pointer(input.x, input.y + 1.);
            }
            if action.is_some() && old != action && cfg.haptic_feedback {
                platform::haptic()
            }
            s.gesture.choice.action = action;
            if action.is_some() {
                if !input.left {
                    s.target.frame = current;
                    self.commit(s, cfg, CommitSource::Snap)?;
                    return Ok(None);
                }
                visual = Some(s.visual(cfg, self));
            }
        }
        if input.left {
            self.drag = Some(s);
        }
        Ok(visual)
    }
    fn restore(&mut self, i: usize) -> Result<()> {
        self.animate(true)?;
        let t = &self.stash[i].target;
        platform::place(t, t.frame)?;
        let _ = platform::focus(t);
        self.stash.remove(i);
        Ok(())
    }
    fn hover(&mut self, x: f32, y: f32) -> Result<()> {
        for (i, s) in self.stash.iter_mut().enumerate().rev() {
            if !s.strip.contains(x, y) {
                s.entered = None;
                s.armed = true;
            } else if s.armed
                && s.entered.get_or_insert_with(Instant::now).elapsed()
                    >= Duration::from_millis(220)
            {
                s.armed = false;
                return self.restore(i);
            }
        }
        Ok(())
    }
    pub fn restore_all(&mut self) {
        self.cancel();
        let _ = self.animate(true);
        for i in (0..self.stash.len()).rev() {
            if let Err(e) = self.restore(i) {
                eprintln!("取回窗口失败 • {e}");
            }
        }
    }

    fn commit(&mut self, s: Session, cfg: &Config, source: CommitSource) -> Result<()> {
        let v = s.visual(cfg, self);
        let Some((act, counts_as_loop)) = source.final_action(v.choice) else {
            return Ok(());
        };
        let t = s.target;
        ensure!(allowed(cfg, &t), "此窗口已排除");
        if let Some(space) = act.space() {
            #[cfg(target_os = "macos")]
            crate::spaces::move_space(&t, space)?;
            #[cfg(not(target_os = "macos"))]
            platform::move_space(&t, space)?;
        } else {
            match act {
                Minimize => platform::minimize(&t)?,
                Hide => platform::hide(&t)?,
                MinimizeOthers => {
                    for w in candidates(cfg, &t)? {
                        platform::minimize(&w)?;
                    }
                }
                Fullscreen => platform::fullscreen(&t)?,
                Unstash => {
                    self.restore(self.stash.len().checked_sub(1).context("没有收起的窗口")?)?
                }
                _ => {
                    let dest = v.frame.context("该窗口没有历史记录")?;
                    if !dest.near(t.frame) || act == Undo || s.live {
                        let t = Rc::new(t);
                        let animate = if act == Stash {
                            cfg.animate_stash
                        } else {
                            cfg.animate_resizes
                        };
                        let system = cfg.native_layout();
                        #[cfg(target_os = "macos")]
                        let same_display = display_at(&s.screens, t.frame.center())
                            .is_some_and(|i| s.screens[i].bounds == v.screen);
                        #[cfg(target_os = "macos")]
                        let native = system
                            && same_display
                            && !s.live
                            && platform::try_system_resize(&t, act, v.screen);
                        #[cfg(not(target_os = "macos"))]
                        let native = false;
                        if !s.live && !native {
                            #[cfg(target_os = "macos")]
                            let animate = if system && same_display && act != Stash {
                                platform::system_window_animations()
                            } else {
                                animate
                            };
                            if animate && cfg.animation != 4 {
                                self.tween = Some(Tween {
                                    target: t.clone(),
                                    from: t.frame,
                                    dest,
                                    started: Instant::now(),
                                    duration: [0.32, 0.42, 0.22, 0.13][cfg.animation],
                                });
                                self.animate(false)?;
                            } else {
                                platform::place(&t, dest)?;
                            }
                        }
                        self.stash.retain(|w| w.target.id != t.id);
                        if act == Stash {
                            let screen = v.screen;
                            let pad = if dest.x < screen.x {
                                dest.x + dest.w - screen.x
                            } else {
                                screen.x + screen.w - dest.x
                            }
                            .clamp(1., dest.w.max(1.));
                            let x = if dest.x < screen.x {
                                screen.x
                            } else {
                                screen.x + screen.w - pad
                            };
                            if cfg.shift_focus_stashed
                                && let Ok(list) = candidates(cfg, &t)
                                && let Some(next) = list.first()
                            {
                                let _ = platform::focus(next);
                            }
                            self.stash.push(Stashed {
                                target: t,
                                strip: Rect::new(x, dest.y, pad, dest.h),
                                armed: false,
                                entered: None,
                            });
                        } else {
                            if self.history.len() >= 256 && !self.history.contains_key(&t.id) {
                                let key = *self.history.keys().next().unwrap();
                                self.history.remove(&key);
                            }
                            let h = self.history.entry(t.id).or_default();
                            if act == Undo {
                                h.undo
                                    .truncate(h.undo.len().saturating_sub(s.undo_depth.max(1)));
                            } else {
                                h.record(t.frame);
                            }
                            h.last = Some(v.choice);
                            if (cfg.focus_on_resize || system) && !s.drag && !native {
                                let _ = platform::focus(&t);
                            }
                            if cfg.move_cursor && cfg.preview && !s.drag && !native {
                                let (x, y) = dest.center();
                                platform::move_pointer(x, y);
                            }
                        }
                    }
                }
            }
        }
        if counts_as_loop {
            self.completed = self.completed.saturating_add(1);
        }
        Ok(())
    }
    pub fn run_command(
        &mut self,
        cfg: &Config,
        action: Action,
        cycle: Option<(Option<usize>, &[Action])>,
        binding_index: Option<usize>,
        options: crate::automation::Options,
    ) -> Result<String> {
        ensure!(
            self.session.is_none() && self.drag.is_none() && self.pressed.is_none(),
            "正在进行窗口操作，请稍后再试"
        );
        if !options.dry {
            self.animate(true)?;
        }
        let input = platform::poll(&cfg.trigger, &[])?;
        let mut session = Session::with_target(cfg, &input, false, options.target(cfg)?)?;
        if let Some(screen) = options.screen {
            ensure!(screen < session.screens.len(), "找不到指定显示器");
            session.screen = screen;
        }
        let last = self.history.get(&session.target.id).and_then(|h| h.last);
        session.binding_index = binding_index;
        session.gesture.choice = command_choice(action, cycle, last, cfg.cycle_restart);
        let action = session.gesture.choice.action.context("未绑定操作")?;
        ensure!(action != NoAction, "未绑定操作");
        ensure!(
            !action.changes_screen() || options.screen.is_none(),
            "切换显示器操作无法指定显示器编号"
        );
        session.select(cfg, None)?;
        if options.dry {
            let visual = session.visual(cfg, self);
            return Ok(format!(
                "{}  {:?} → {:?}\n",
                action.id(),
                session.target.frame,
                visual.frame
            ));
        }
        if action.focuses() {
            platform::focus(&nearest(cfg, &session.target, action)?)?;
        } else {
            self.commit(session, cfg, CommitSource::Command)?;
            self.animate(true)?;
        }
        Ok(String::new())
    }
}
fn command_choice(
    action: Action,
    cycle: Option<(Option<usize>, &[Action])>,
    last: Option<Choice>,
    restart: bool,
) -> Choice {
    let mut choice = Choice::default();
    if let Some((slot, steps)) = cycle {
        if !restart && let Some(previous) = last {
            choice = previous;
        }
        choice.select(slot, steps, true, false);
    } else {
        choice.keyboard(action, false);
    }
    choice
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.restore_all();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn radial_trigger_uses_press_location_but_detached_keys_use_the_focused_window_and_screen() {
        let cfg = Config::default();
        let mut press = Input {
            x: -124.,
            y: 210.,
            trigger: true,
            ..Default::default()
        };
        let origin = Some((press.x, press.y));
        assert_eq!(
            Session::pointer_origin(&press, false, cfg.under_pointer),
            origin
        );
        assert_eq!(
            Session::pointer_origin(&press, false, cfg.pointer_screen),
            origin
        );
        assert_eq!(Session::pointer_origin(&press, false, false), None);
        assert_eq!(Session::pointer_origin(&press, true, false), origin);
        press.detached = true;
        assert_eq!(
            Session::pointer_origin(&press, false, cfg.under_pointer),
            None
        );
        assert_eq!(
            Session::pointer_origin(&press, false, cfg.pointer_screen),
            None
        );
    }

    #[test]
    fn only_a_completed_interactive_action_earns_icon_progress() {
        for (source, counts) in [
            (CommitSource::Trigger, true),
            (CommitSource::Gesture, true),
            (CommitSource::Snap, false),
            (CommitSource::Command, false),
        ] {
            let mut choice = Choice::default();
            assert_eq!(source.final_action(choice), None);
            for action in [
                NoAction,
                FocusLeft,
                FocusRight,
                FocusUp,
                FocusDown,
                FocusNextInStack,
            ] {
                choice.action = Some(action);
                assert_eq!(source.final_action(choice), None);
            }
            choice.action = Some(Left);
            assert_eq!(source.final_action(choice), Some((Left, counts)));
        }
    }

    #[test]
    fn cli_cycles_advance_per_window_and_obey_restart() {
        let c = Config::default();
        let cycle = crate::automation::binding_cycle(&c, "keybind:left", Left);
        let first = command_choice(Left, cycle, None, false);
        let next = command_choice(Left, cycle, Some(first), false);
        assert_eq!(next.action, Some(LeftThird));
        assert_eq!(command_choice(Left, cycle, Some(next), true), first);
        assert_eq!(command_choice(Left, None, Some(first), false), first);
    }
    #[test]
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn windowless_preview_never_retargets_or_records_a_resize() {
        let start = Input {
            x: 300.,
            y: 250.,
            trigger: true,
            preview_only: true,
            ..Input::default()
        };
        let mut engine = Engine::default();
        engine.ring_only = Some(RingOnly {
            gesture: Gesture::new(&start),
            screen: Rect::new(0., 0., 1200., 900.),
            started: Instant::now(),
        });
        let cfg = Config::default();
        let v = engine.tick(&cfg, start.clone()).unwrap().unwrap();
        assert!(v.ring && v.frame.is_none());
        let v = engine
            .tick(&cfg, Input { x: 200., ..start })
            .unwrap()
            .unwrap();
        assert_eq!(v.choice.action, Some(Left));
        assert!(v.frame.is_none());
        assert!(engine.tick(&cfg, Input::default()).unwrap().is_none());
        assert!(!engine.busy() && engine.history.is_empty() && engine.ring_only.is_none());
        assert_eq!(engine.completed, 0);
    }
    #[test]
    fn cancel_latches_until_release() {
        let mut engine = Engine::default();
        let cfg = Config::default();
        let mut input = Input {
            trigger: true,
            keys: vec!["escape".into()],
            ..Default::default()
        };
        assert!(engine.tick(&cfg, input.clone()).unwrap().is_none());
        input.keys.clear();
        assert!(engine.tick(&cfg, input).unwrap().is_none());
        assert!(!engine.busy());
        engine.tick(&cfg, Input::default()).unwrap();
        assert!(!engine.blocked);
        assert_eq!(engine.completed, 0);
    }
    #[test]
    fn history_bounded_and_keeps_initial() {
        let mut h = History::default();
        for n in 0..50 {
            h.record(Rect::new(n as f32, 0., 300., 200.));
        }
        assert_eq!(h.undo.len(), 32);
        assert_eq!(h.initial.unwrap().x, 0.);
        assert_eq!(h.undo.pop_back().unwrap().x, 49.);
    }
}
