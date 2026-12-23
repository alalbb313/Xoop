//! Shared timing and transition rules for the two native shortcut listeners.
use super::{Input, Phase};
use crate::config::{Binding, Config, MODIFIERS};
use crate::layout::Action;
use std::time::{Duration, Instant};

/// The native event sources both use wrapping millisecond timestamps.
/// Each input source has a separate timer, so a mouse click cannot complete
/// the first press of a keyboard double-tap.
#[derive(Default)]
pub(super) struct Taps {
    pressed: Option<u32>,
    released: Option<u32>,
}

impl Taps {
    pub fn press(&mut self, time: u32, interval: u32) -> bool {
        self.pressed = Some(time);
        self.released
            .take()
            .is_some_and(|last| time.wrapping_sub(last) < interval)
    }

    pub fn release(&mut self, time: u32, interval: u32) {
        if let Some(start) = self.pressed.take() {
            self.released = (time.wrapping_sub(start) < interval).then_some(time);
        }
    }
}

pub(super) fn wait(cfg: &Config, middle: bool, start: u32, now: u32) -> u32 {
    if middle && !cfg.middle_delay {
        0
    } else {
        cfg.delay.saturating_sub(now.wrapping_sub(start))
    }
}

pub(super) fn ready(cfg: &Config, middle: bool, start: u32, now: u32) -> bool {
    wait(cfg, middle, start, now) == 0
}

pub(super) const CMD: u8 = 1;
pub(super) const SHIFT: u8 = 2;
pub(super) const ALT: u8 = 4;
pub(super) const CTRL: u8 = 8;
pub(super) const FUNCTION: u8 = 16;
pub(super) fn modifier(name: &str) -> u8 {
    match name {
        "cmd" => CMD,
        "shift" => SHIFT,
        "alt" => ALT,
        "ctrl" => CTRL,
        "fn" => FUNCTION,
        _ => 0,
    }
}

pub(super) fn required(binding: &Binding) -> u8 {
    binding
        .key
        .split('+')
        .fold(0, |mask, name| mask | modifier(name))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shortcut {
    pub index: usize,
    pub reverse: bool,
}

fn resolve(
    cfg: &Config,
    keys: &[&str],
    flags: u8,
    independent: bool,
    prefix: &mut bool,
) -> Option<Shortcut> {
    if independent && flags == 0 {
        return None;
    }
    let mut reversed = None;
    for (index, b) in cfg.bindings.iter().enumerate() {
        if b.key.is_empty()
            || b.bypass_trigger_key != independent
            || b.cycle.as_ref().is_some_and(Vec::is_empty)
        {
            continue;
        }
        let mask = required(b);
        let reverse = mask != flags;
        if reverse
            && (independent
                || !cfg.reverse
                || (cfg.trigger.is_empty() && mask == 0)
                || cfg.trigger.split('+').any(|k| k.ends_with("-shift"))
                || (b.cycle.is_none() && b.action != Action::Cycle)
                || mask | SHIFT != flags)
        {
            continue;
        }
        let mut count = 0;
        let mut matches = 0;
        for key in b.key.split('+').filter(|key| !MODIFIERS.contains(key)) {
            count += 1;
            matches += usize::from(keys.contains(&key));
        }
        if matches != keys.len() {
            continue;
        }
        if count > matches {
            *prefix = true;
            continue;
        }
        let selection = Shortcut { index, reverse };
        if !reverse {
            return Some(selection);
        }
        reversed.get_or_insert(selection);
    }
    reversed
}

/// Only a key that participates in a configured shortcut or prefix enters
/// this state. Physical ownership of key-ups is tracked separately by the OS
/// routers, including after this session has been cancelled.
#[derive(Default)]
pub(super) struct Chord {
    held: Vec<(u16, String)>,
    pub independent: u8,
    pub follow_focus: bool,
    repeat: Option<(u16, Shortcut)>,
    tap: Taps,
    last: Option<(u16, usize)>,
}

impl Chord {
    pub fn reset(&mut self) {
        self.held.clear();
        self.repeat = None;
        self.independent = 0;
        self.follow_focus = false;
    }
    pub fn dispatched(&mut self, cfg: &Config, hit: Shortcut) {
        let binding = &cfg.bindings[hit.index];
        self.follow_focus = binding.action.focuses()
            || binding
                .cycle
                .as_ref()
                .is_some_and(|cycle| cycle.iter().any(|action| action.focuses()));
    }
    pub fn activate(
        &mut self,
        code: u16,
        shortcut: Shortcut,
        flags: u8,
        time: u32,
        interval: u32,
        double: bool,
    ) -> bool {
        if double {
            if self.last.replace((code, shortcut.index)) != Some((code, shortcut.index)) {
                self.tap = Taps::default();
            }
            if !self.tap.press(time, interval) {
                return false;
            }
        }
        self.independent = flags;
        true
    }
    pub fn release(&mut self, code: u16, time: u32, interval: u32) {
        if self.last.is_some_and(|(key, _)| key == code) {
            self.tap.release(time, interval);
        }
        if self.repeat.is_some_and(|(key, _)| key == code) {
            self.repeat = None;
        }
        self.held.retain(|(key, _)| *key != code);
    }

    /// The caller supplies all physical modifier families and, for an active
    /// linked shortcut only, the ones left after removing the trigger.
    pub fn press(
        &mut self,
        cfg: &Config,
        code: u16,
        name: &str,
        all: u8,
        extra: Option<u8>,
        repeat: bool,
    ) -> Option<Shortcut> {
        let existing = self.held.iter().any(|(key, _)| *key == code);
        if existing != repeat {
            return None;
        }
        let mut names: Vec<_> = self.held.iter().map(|(_, n)| n.as_str()).collect();
        if !repeat {
            names.push(name);
        }
        let mut prefix = false;
        let found = extra
            .and_then(|m| resolve(cfg, &names, m, false, &mut prefix))
            .or_else(|| resolve(cfg, &names, all, true, &mut prefix));
        if repeat {
            let hit = found?;
            let binding = &cfg.bindings[hit.index];
            let action = binding.action;
            return (self.repeat == Some((code, hit))
                && binding.cycle.is_none()
                && (action.adjusts() || action.focuses() || action == Action::Undo))
                .then_some(hit);
        }
        if found.is_some() || prefix {
            self.held.push((code, name.to_owned()));
            self.repeat = found.map(|hit| (code, hit));
        }
        found
    }
}

/// Keep only the most recent matched action while waiting for the trigger.
/// A quick release before the deadline discards it, and sampling never
/// reissues a previous binding_index.
pub(super) struct Events {
    edges: Vec<Input>,
    pending: Option<(Instant, Input)>,
    wake: async_channel::Sender<()>,
}

impl Events {
    #[cfg(target_os = "windows")]
    pub fn wake_pointer(&self) {
        let _ = self.wake.try_send(());
    }

    pub fn new(wake: async_channel::Sender<()>) -> Self {
        Self {
            edges: Vec::new(),
            pending: None,
            wake,
        }
    }

    pub fn clear(&mut self) {
        self.edges.clear();
        self.pending = None;
    }
    fn flush(&mut self) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(at, _)| Instant::now() >= *at)
            && let Some((_, event)) = self.pending.take()
        {
            queue(&mut self.edges, event);
        }
    }
    pub fn push(&mut self, edge: Input) {
        self.flush();
        if !edge.trigger || edge.keys.iter().any(|k| k == "escape") {
            self.pending = None;
        }
        let notify = edge.touch.is_none_or(|t| t.phase != Phase::Move);
        queue(&mut self.edges, edge);
        // Only the notification is coalesced. The hook must never wait for
        // the UI, and the next sample must still see every transition.
        if notify {
            let _ = self.wake.try_send(());
        }
    }
    pub fn dispatch(&mut self, mut input: Input, cfg: &Config, hit: Shortcut, wait: u32) {
        input.binding_index = Some(hit.index);
        input.shift = hit.reverse;
        input.keys = cfg.bindings[hit.index]
            .key
            .split('+')
            .map(str::to_string)
            .collect();
        self.pending = None;
        if wait == 0 {
            self.push(input);
        } else {
            self.pending = Some((Instant::now() + Duration::from_millis(wait.into()), input));
        }
    }
    pub fn take(&mut self) -> Vec<Input> {
        self.flush();
        std::mem::take(&mut self.edges)
    }
}

/// Counters and appearance edits leave active grabs and in-flight key-ups intact.
pub(super) fn rebind(old: &Config, new: &Config) -> bool {
    old.trigger != new.trigger
        || old.enabled != new.enabled
        || old.double_click != new.double_click
        || old.side_dependent != new.side_dependent
        || old.middle_click != new.middle_click
        || old.middle_delay != new.middle_delay
        || old.delay != new.delay
        || old.enable_gestures != new.enable_gestures
        || old.radial != new.radial
        || old.pointer_control != new.pointer_control
        || old.ignore_fullscreen != new.ignore_fullscreen
        || old.reverse != new.reverse
        || old.under_pointer != new.under_pointer
        || old.excluded_apps != new.excluded_apps
        || old.bindings != new.bindings
}

pub(super) fn queue(events: &mut Vec<Input>, edge: Input) {
    if events.len() >= 128 {
        // Never allow an incomplete chord to commit after UI starvation.
        events.clear();
        events.push(Input {
            keys: vec!["escape".into()],
            ..Input::default()
        });
    }
    events.push(edge);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn binding(key: &str, action: Action, independent: bool) -> Binding {
        Binding {
            key: key.into(),
            action,
            bypass_trigger_key: independent,
            ..Binding::default()
        }
    }

    #[test]
    fn exact_modifiers_and_prefixes_do_not_consume_unbound_keys() {
        let cfg = Config {
            bindings: vec![
                binding("alt+f20+home", Action::Left, false),
                binding("cmd+f20", Action::Right, true),
            ],
            ..Config::default()
        };
        let mut chord = Chord::default();
        assert_eq!(chord.press(&cfg, 1, "f20", CTRL, Some(0), false), None);
        assert!(chord.held.is_empty());
        assert_eq!(
            chord.press(&cfg, 2, "home", CTRL | ALT, Some(ALT), false),
            None
        );
        assert_eq!(
            chord
                .press(&cfg, 1, "f20", CTRL | ALT, Some(ALT), false)
                .unwrap()
                .index,
            0
        );
        assert_eq!(
            chord.press(&cfg, 1, "f20", CTRL | ALT, Some(ALT), true),
            None
        );
        chord.release(2, 1, 400);
        chord.release(1, 2, 400);
        assert_eq!(chord.press(&cfg, 1, "f20", CMD | ALT, None, false), None);
        assert_eq!(
            chord.press(&cfg, 1, "f20", CMD, None, false).unwrap().index,
            1
        );
    }

    #[test]
    fn reverse_cycle_never_overrides_an_explicit_shift_binding() {
        let mut cfg = Config {
            reverse: true,
            trigger: "right-control".into(),
            bindings: vec![
                binding("left", Action::Cycle, false),
                binding("shift+left", Action::Center, false),
            ],
            ..Config::default()
        };
        let find = |cfg: &Config| resolve(cfg, &["left"], SHIFT, false, &mut false);
        assert_eq!(
            find(&cfg),
            Some(Shortcut {
                index: 1,
                reverse: false
            })
        );
        cfg.bindings.pop();
        assert_eq!(
            find(&cfg),
            Some(Shortcut {
                index: 0,
                reverse: true
            })
        );
        cfg.reverse = false;
        assert_eq!(find(&cfg), None);
    }

    #[test]
    fn independent_shortcuts_require_modifiers_and_repeat_only_when_allowed() {
        let cfg = Config {
            bindings: vec![
                binding("x", Action::Undo, true),
                binding("ctrl+alt+x", Action::Undo, true),
            ],
            ..Config::default()
        };
        let mut chord = Chord::default();
        assert_eq!(chord.press(&cfg, 12, "x", 0, None, false), None);
        let hit = chord.press(&cfg, 12, "x", CTRL | ALT, None, false).unwrap();
        assert!(!chord.activate(12, hit, CTRL | ALT, 10, 400, true));
        chord.reset();
        chord.release(12, 30, 400);
        assert_eq!(
            chord.press(&cfg, 12, "x", CTRL | ALT, None, false),
            Some(hit)
        );
        assert!(chord.activate(12, hit, CTRL | ALT, 100, 400, true));
        assert_eq!(chord.independent, CTRL | ALT);
        assert_eq!(
            chord.press(&cfg, 12, "x", CTRL | ALT, None, true),
            Some(hit)
        );
        assert_eq!(chord.press(&cfg, 12, "x", CTRL, None, true), None);
        chord.reset();
        assert_eq!(chord.press(&cfg, 12, "x", CTRL | ALT, None, true), None);
    }

    #[test]
    fn delayed_matches_are_dispatched_once_or_cancelled_on_release() {
        let cfg = Config::default();
        let held = Input {
            trigger: true,
            ..Default::default()
        };
        let (wake, rx) = async_channel::bounded(1);
        let mut events = Events::new(wake);
        let hit = Shortcut {
            index: 1,
            reverse: false,
        };
        events.dispatch(held.clone(), &cfg, hit, 1000);
        assert!(events.take().is_empty());
        assert!(rx.is_empty());
        events.push(Input::default());
        assert_eq!(rx.try_recv(), Ok(()));
        assert!(events.pending.is_none());
        assert!(events.take()[0].binding_index.is_none());
        events.dispatch(held.clone(), &cfg, hit, 1000);
        events.pending.as_mut().unwrap().0 = Instant::now();
        events.push(held);
        let edges = events.take();
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].binding_index, Some(1));
        assert_eq!(edges[1].binding_index, None);
        assert!(events.take().is_empty());
    }

    #[test]
    fn wakeups_coalesce_without_losing_edges_or_waking_on_motion() {
        let (wake, rx) = async_channel::bounded(1);
        let mut events = Events::new(wake);
        events.push(Input {
            touch: Some(crate::platform::Touch {
                phase: Phase::Move,
                fingers: 2,
                dx: 1.,
                dy: 0.,
                zoom: 0.,
            }),
            ..Input::default()
        });
        assert!(rx.is_empty());
        let held = Input {
            trigger: true,
            ..Input::default()
        };
        events.push(held.clone());
        events.dispatch(
            held,
            &Config::default(),
            Shortcut {
                index: 0,
                reverse: false,
            },
            0,
        );
        events.push(Input::default());
        assert_eq!(rx.try_recv(), Ok(()));
        assert!(rx.is_empty());
        let edges = events.take();
        assert_eq!(edges.len(), 4);
        assert!(edges[0].touch.is_some() && edges[1].trigger);
        assert_eq!(edges[2].binding_index, Some(0));
        assert!(!edges[3].trigger);
        assert!(rx.is_empty());
    }

    #[test]
    fn double_tap_does_not_mix_sources_or_long_presses() {
        let mut keyboard = Taps::default();
        let mut mouse = Taps::default();
        assert!(!keyboard.press(10, 400));
        keyboard.release(50, 400);
        assert!(!mouse.press(60, 400));
        mouse.release(80, 400);
        assert!(keyboard.press(90, 400));
        assert!(mouse.press(100, 400));
        mouse.release(700, 400);
        assert!(!mouse.press(701, 400));
        mouse.release(u32::MAX - 1, 400);
        assert!(!mouse.press(u32::MAX, 400));
        mouse.release(2, 400);
        assert!(mouse.press(10, 400));
    }

    #[test]
    fn counts_keep_listeners_stable_but_exclusions_rebind() {
        let mut cfg = Config {
            delay: 200,
            ..Config::default()
        };
        let base = cfg.clone();
        cfg.times_looped += 1;
        cfg.icon += 1;
        cfg.dark = !cfg.dark;
        assert!(!rebind(&base, &cfg));
        cfg.radial = !cfg.radial;
        assert!(rebind(&base, &cfg));
        cfg.radial = base.radial;
        cfg.excluded_apps.push("example".into());
        assert!(rebind(&base, &cfg));
        assert!(!ready(&cfg, false, 50, 249));
        assert!(ready(&cfg, false, 50, 250));
        cfg.middle_delay = false;
        assert!(ready(&cfg, true, 50, 50));
    }

    #[test]
    fn fast_key_edges_are_ordered_and_overflow_cancels() {
        let mut events = vec![];
        let pressed = Input {
            trigger: true,
            keys: vec!["left".into()],
            ..Default::default()
        };
        queue(&mut events, pressed.clone());
        queue(
            &mut events,
            Input {
                trigger: true,
                ..Default::default()
            },
        );
        assert_eq!(events[0].keys, ["left"]);
        assert!(events[1].keys.is_empty());
        for _ in 0..127 {
            queue(&mut events, pressed.clone());
        }
        assert_eq!(events[0].keys, ["escape"]);
    }
}
