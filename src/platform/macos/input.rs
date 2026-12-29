//! An active session event tap, attached to CPUI's main run loop. Only the
//! physical codes of configured shortcut components are tracked until key-up.
//! No Unicode, clipboard data or unrelated key history enters the queue.
use super::*;
use crate::config::{Binding, Config, MODIFIERS, trigger_modifier};
use crate::layout::Action;
use objc2_app_kit::NSEvent;
use objc2_core_foundation::{CFMachPort, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEventField as Field, CGEventFlags as Flags, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType as Event,
};
use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct Monitor {
    events: Events,
    tap: Rc<Tap>,
    gestures: Option<touch::Trackpad>,
}

enum Events {
    Session(CFRetained<CFMachPort>, CFRetained<CFRunLoopSource>),
    Settings(objc2::rc::Retained<objc2::runtime::AnyObject>),
}

impl Drop for Events {
    fn drop(&mut self) {
        match self {
            Self::Session(port, source) => {
                CGEvent::tap_enable(port, false);
                source.invalidate();
                port.invalidate();
            }
            // SAFETY: this token was registered once on the same main thread.
            Self::Settings(token) => unsafe { NSEvent::removeMonitor(token) },
        }
    }
}

struct Tap {
    state: RefCell<State>,
    wake: async_channel::Sender<()>,
}

impl Tap {
    fn dispatch(&self, handle: impl FnOnce(&mut State) -> bool) -> bool {
        // A nested run loop should pass input through unchanged.
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return false;
        };
        let empty = state.queue.is_empty();
        let consumed = handle(&mut state);
        // Only wake for new native events. The hardware poll can also emit
        // edges, but those are already drained by the current sample.
        if empty && !state.queue.is_empty() {
            let _ = self.wake.try_send(());
        }
        consumed
    }
}

impl Monitor {
    pub fn new(
        cfg: &Config,
        settings_active: bool,
        wake: async_channel::Sender<()>,
    ) -> Result<Self> {
        MainThreadMarker::new().context("全局快捷键需要主线程")?;
        let interval = Duration::from_secs_f64(NSEvent::doubleClickInterval().clamp(0.01, 0.4));
        let tap = Rc::new(Tap {
            state: RefCell::new(State::new(cfg, interval)),
            wake,
        });
        tap.state.borrow_mut().settings_active = settings_active;
        if let Err(error) = status() {
            return if settings_active {
                Self::local(tap)
            } else {
                Err(error)
            };
        }
        let events = [
            Event::KeyDown,
            Event::KeyUp,
            Event::FlagsChanged,
            Event::LeftMouseDown,
            Event::LeftMouseUp,
            Event::OtherMouseDown,
            Event::OtherMouseUp,
            Event::ScrollWheel,
            touch::GESTURE,
            touch::DOCK,
        ];
        let mask = events.iter().fold(0u64, |mask, e| mask | (1u64 << e.0));
        // SAFETY: The Rc gives the state a stable address. The tap runs only
        // on this thread, and both source and port are invalidated before drop.
        let port = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(handle_event),
                Rc::as_ptr(&tap).cast_mut().cast(),
            )
        }
        .context("无法启用全局快捷键，请检查辅助功能和输入监控权限")?;
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)
            .context("无法创建快捷键事件源")?;
        let event_loop = CFRunLoop::main().context("无法获取主事件循环")?;
        event_loop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        CGEvent::tap_enable(&port, true);
        let gestures = (cfg.enable_gestures && !settings_active).then(touch::Trackpad::new);
        tap.state.borrow_mut().filter.fallback =
            gestures.as_ref().is_some_and(touch::Trackpad::fallback);
        Ok(Self {
            events: Events::Session(port, source),
            tap,
            gestures,
        })
    }

    // AppKit already delivers events to our key window, even while the user
    // hasn't granted Accessibility. Keep this path scoped to that window.
    fn local(tap: Rc<Tap>) -> Result<Self> {
        use objc2_app_kit::NSEventMask;
        tap.state.borrow_mut().local_only = true;
        let listener = Rc::clone(&tap);
        let handler = block2::RcBlock::new(move |raw: NonNull<NSEvent>| {
            // SAFETY: AppKit retains the original event for the callback.
            let event = unsafe { raw.as_ref() };
            if settings_hit(None).is_none() {
                return raw.as_ptr();
            }
            let Some(cg) = event.CGEvent() else {
                return raw.as_ptr();
            };
            let kind = CGEvent::r#type(Some(&cg));
            if listener.dispatch(|s| handle_input(s, ptr::null_mut(), kind, &cg)) {
                ptr::null_mut()
            } else {
                raw.as_ptr()
            }
        });
        // No gesture events here, so handle_input never uses a tap proxy.
        let mask = NSEventMask::KeyDown
            | NSEventMask::KeyUp
            | NSEventMask::FlagsChanged
            | NSEventMask::OtherMouseDown
            | NSEventMask::OtherMouseUp
            | NSEventMask::LeftMouseDown
            | NSEventMask::LeftMouseUp;
        // SAFETY: AppKit copies the block. Events removes it before releasing the tap.
        let token =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) }
                .context("无法监听设置窗口按键")?;
        Ok(Self {
            events: Events::Settings(token),
            tap,
            gestures: None,
        })
    }

    pub fn is_listening(&self) -> bool {
        match &self.events {
            Events::Session(port, _) => port.is_valid() && CGEvent::tap_is_enabled(port),
            Events::Settings(_) => true,
        }
    }

    pub fn settings_active(&self) -> bool {
        self.tap.state.borrow().settings_active
    }

    pub fn trigger_count(&self) -> u64 {
        self.tap.state.borrow().trigger_count
    }

    pub fn cancel(&mut self) {
        let mut state = self.tap.state.borrow_mut();
        state.reset();
        state.queue.clear();
        state.filter.reset();
        if let Some(touch) = &mut self.gestures {
            touch.cancel();
        }
    }

    pub fn samples(&mut self, cfg: &Config) -> Result<Vec<Input>> {
        if let Events::Session(port, _) = &self.events {
            ensure!(port.is_valid(), "全局快捷键连接失效");
            if !CGEvent::tap_is_enabled(port) {
                CGEvent::tap_enable(port, true);
                self.cancel();
                bail!("全局快捷键已重新连接，请重新触发");
            }
        }
        let source = CGEventSourceStateID::CombinedSessionState;
        let point = cursor()?;
        let mut state = self.tap.state.borrow_mut();
        if &state.cfg != cfg {
            if state.cfg.trigger != cfg.trigger || state.cfg.side_dependent != cfg.side_dependent {
                state.chord = Chord::default();
                state.modifier = ModifierState::default();
                state.clicks[0] = Clicks::default();
                if state.active && !state.middle {
                    state.abort(point);
                }
            }
            // Indices can refer to different actions after editing bindings.
            if state.cfg.bindings != cfg.bindings {
                state.queue.clear();
                if state.active {
                    state.abort(point);
                }
            }
            state.cfg = cfg.clone();
        }
        if !cfg.enabled {
            state.reset();
            state.queue.clear();
        }
        if state.active && !state.authorize(point) {
            state.abort(point);
        }
        let now = Instant::now();
        state.system.refresh(now);
        if cfg.enabled && !state.local_only {
            let flags = CGEventSource::flags_state(source);
            state.shift = shift(flags, cfg);
            if !state.captured_left {
                state.left = CGEventSource::button_state(source, CGMouseButton::Left);
            }
            // A hardware poll supplements the event tap. A modifier flag on
            // arrows or media keys alone must never start a Fn session.
            state.function.sample(physical_key_down(FN_CODE));
            state.check_independent(flags, point, now);
            let changed = if cfg.trigger.contains('+') {
                state.chord.update(cfg, None, physical_key_down)
            } else {
                physical_trigger_down(cfg).and_then(|down| state.modifier.sample(down))
            };
            if let Some(pressed) = changed {
                state.trigger(false, pressed, flags, point, now);
            }
            state.complete_armed(flags, point, now);
        }
        if cfg.enabled {
            state.open_if_due(now);
            if state.open() && state.cfg.pointer_control && state.origin != point {
                state.pointer_moved = true;
            }
        }
        let settings_active = state.settings_active;
        let mut latest = state.snapshot(point);
        // Settings clicks must not start a global drag between trigger sessions.
        latest.preview_only |= settings_active && !state.open();
        let mut batch = std::mem::take(&mut state.queue);
        drop(state);
        if !settings_active && cfg.enable_gestures && cfg.enabled {
            let device = self.gestures.get_or_insert_with(touch::Trackpad::new);
            let titlebar = device.append(cfg, &latest, &mut batch);
            let mut state = self.tap.state.borrow_mut();
            state.filter.fallback = device.fallback();
            for delta in batch.iter().filter_map(|input| input.touch) {
                state.filter.observe(cfg, delta, titlebar);
            }
        } else {
            self.gestures = None;
            self.tap.state.borrow_mut().filter.reset();
        }
        batch.push(latest);
        Ok(batch)
    }
}

unsafe extern "C-unwind" fn handle_event(
    proxy: CGEventTapProxy,
    kind: Event,
    event: NonNull<CGEvent>,
    data: *mut c_void,
) -> *mut CGEvent {
    // Do not dereference the event on a tap-disabled notification. The next
    // sample detects a disabled port and resets the entire gesture safely.
    if matches!(
        kind,
        Event::TapDisabledByTimeout | Event::TapDisabledByUserInput
    ) {
        return event.as_ptr();
    }
    // SAFETY: Monitor owns this tap on the main thread. Core Graphics
    // lends the event for the duration of this callback.
    let tap = unsafe { &*data.cast::<Tap>() };
    let borrowed = unsafe { event.as_ref() };
    if tap.dispatch(|state| handle_input(state, proxy, kind, borrowed)) {
        ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

fn handle_input(
    state: &mut State,
    proxy: CGEventTapProxy,
    kind: Event,
    borrowed: &CGEvent,
) -> bool {
    if matches!(kind, Event::ScrollWheel | touch::GESTURE | touch::DOCK) {
        if kind == Event::ScrollWheel {
            let delta = CGEvent::integer_value_field(
                Some(borrowed),
                Field::ScrollWheelEventPointDeltaAxis1,
            );
            let delta = if delta == 0 {
                CGEvent::integer_value_field(Some(borrowed), Field::ScrollWheelEventDeltaAxis1)
            } else {
                delta
            };
            crate::desktop::presenter::wheel(delta.signum() as i16);
        }
        return state.cfg.enabled
            && !state.settings_active
            && state.cfg.enable_gestures
            && !state.active
            && !state.left
            && state.filter.handle(&state.cfg, kind, borrowed, proxy);
    }
    let cg = Some(borrowed);
    let flags = CGEvent::flags(cg);
    let point = CGEvent::location(cg);
    let field = |key| CGEvent::integer_value_field(cg, key);
    let now = Instant::now();
    state.shift = shift(flags, &state.cfg);
    if matches!(kind, Event::FlagsChanged | Event::KeyDown | Event::KeyUp) {
        let code = field(Field::KeyboardEventKeycode) as u16;
        use crate::desktop::modifier_tap::{self, Key as TapKey};
        let (modifier, down) = match code {
            59 | 62 => (TapKey::Control, flags.contains(Flags::MaskControl)),
            56 | 60 => (TapKey::Shift, flags.contains(Flags::MaskShift)),
            58 | 61 => (TapKey::Alt, flags.contains(Flags::MaskAlternate)),
            _ => (TapKey::Other, kind != Event::KeyUp),
        };
        modifier_tap::event(modifier, down);
        if !state.cfg.enabled {
            return false;
        }
        if code == FN_CODE {
            let down = match kind {
                Event::FlagsChanged => flags.contains(Flags::MaskSecondaryFn),
                Event::KeyDown => true,
                _ => false,
            };
            state.function.event(down);
        }
        if kind == Event::FlagsChanged || code == FN_CODE {
            state.check_independent(flags, point, now);
        }
    }
    if !state.cfg.enabled {
        return false;
    }
    if state.cfg.trigger.contains('+')
        && matches!(kind, Event::FlagsChanged | Event::KeyDown | Event::KeyUp)
    {
        let code = field(Field::KeyboardEventKeycode) as u16;
        if let Some(held) = state
            .chord
            .update(&state.cfg, Some((kind, code, flags)), |key| {
                !state.local_only && physical_key_down(key)
            })
        {
            state.trigger(false, held, flags, point, now);
        }
        if code == FN_CODE && has_modifier(&state.cfg.trigger, "fn") {
            return false;
        }
    }
    if state.cfg.trigger == "fn"
        && matches!(kind, Event::FlagsChanged | Event::KeyDown | Event::KeyUp)
    {
        let code = field(Field::KeyboardEventKeycode) as u16;
        if code == FN_CODE {
            let pressed = match kind {
                Event::FlagsChanged => flags.contains(Flags::MaskSecondaryFn),
                Event::KeyDown => true,
                _ => false,
            };
            if let Some(held) = state.modifier.event(pressed) {
                state.trigger(false, held, flags, point, now);
            }
            return false;
        }
        // Some keyboards deliver the first shortcut in the same sampling
        // interval as the press. Resolve the physical key before routing it.
        if kind == Event::KeyDown
            && !state.modifier.held
            && !state.local_only
            && physical_key_down(FN_CODE)
            && let Some(held) = state.modifier.sample(true)
        {
            state.trigger(false, held, flags, point, now);
        }
    }
    match kind {
        Event::FlagsChanged => {
            let code = field(Field::KeyboardEventKeycode) as u16;
            if let Some(down) = modifier_change(&state.cfg, code, flags)
                && let Some(held) = state.modifier.event(down)
            {
                state.trigger(false, held, flags, point, now);
            }
            state.complete_armed(flags, point, now);
            false
        }
        Event::OtherMouseDown | Event::OtherMouseUp
            if field(Field::MouseEventButtonNumber) == 2 =>
        {
            let pressed = kind == Event::OtherMouseDown;
            state.trigger(true, pressed, flags, point, now);
            if pressed {
                state.captured_middle = state.middle && state.ready(now);
                state.captured_middle
            } else {
                std::mem::take(&mut state.captured_middle)
            }
        }
        Event::LeftMouseDown | Event::LeftMouseUp => {
            state.left = kind == Event::LeftMouseDown;
            if state.left {
                state.captured_left = state.cfg.pointer_control
                    && state.independent.is_none()
                    && state.ready(now)
                    && state.authorize(point);
            }
            state.open_if_due(now);
            if state.open() {
                state.emit(point);
            }
            if state.left {
                state.captured_left
            } else {
                std::mem::take(&mut state.captured_left)
            }
        }
        Event::KeyDown | Event::KeyUp => {
            let code = field(Field::KeyboardEventKeycode) as u16;
            let repeat = field(Field::KeyboardEventAutorepeat) != 0;
            state.key(
                Key {
                    code,
                    pressed: kind == Event::KeyDown,
                    repeat,
                    flags,
                },
                point,
                now,
                |s, detached| s.authorize_for(point, detached),
            )
        }
        _ => false,
    }
}

fn shift(flags: Flags, cfg: &Config) -> bool {
    let left = has_modifier(&cfg.trigger, "left-shift");
    let right = has_modifier(&cfg.trigger, "right-shift");
    if left || right {
        return cfg.side_dependent
            && ((!left && flags.0 & 0x02 != 0) || (!right && flags.0 & 0x04 != 0));
    }
    flags.contains(Flags::MaskShift)
}

const FN_CODE: u16 = 0x3f;
const GLOBE_EMOJI: u16 = 0xb3;

fn physical_key_down(code: u16) -> bool {
    CGEventSource::key_state(CGEventSourceStateID::HIDSystemState, code)
        || CGEventSource::key_state(CGEventSourceStateID::CombinedSessionState, code)
}

fn physical_trigger_down(cfg: &Config) -> Option<bool> {
    if cfg.trigger == "fn" {
        return Some(physical_key_down(FN_CODE));
    }
    let (other, selected, _, _) = modifier_codes(&cfg.trigger)?;
    Some(physical_key_down(selected) || (!cfg.side_dependent && physical_key_down(other)))
}

/// A flagsChanged edge and the key-state API can refer to the same press.
/// Never synthesize release for an event-only keyboard that always polls up.
#[derive(Default)]
struct ModifierState {
    held: bool,
    sampled_down: bool,
}
impl ModifierState {
    fn event(&mut self, down: bool) -> Option<bool> {
        (std::mem::replace(&mut self.held, down) != down).then_some(down)
    }
    fn sample(&mut self, down: bool) -> Option<bool> {
        if std::mem::replace(&mut self.sampled_down, down) == down {
            return None;
        }
        self.event(down)
    }
}

// The low bits are the device-specific modifiers in IOKit/IOLLEvent.h.
fn modifier_codes(key: &str) -> Option<(u16, u16, Flags, u64)> {
    Some(match key {
        "left-control" => (62, 59, Flags::MaskControl, 0x01),
        "left-shift" => (60, 56, Flags::MaskShift, 0x02),
        "left-command" => (54, 55, Flags::MaskCommand, 0x08),
        "right-command" => (55, 54, Flags::MaskCommand, 0x10),
        "left-alt" => (61, 58, Flags::MaskAlternate, 0x20),
        "right-control" => (59, 62, Flags::MaskControl, 0x2000),
        "right-alt" => (58, 61, Flags::MaskAlternate, 0x40),
        "right-shift" => (56, 60, Flags::MaskShift, 0x04),
        _ => return None,
    })
}
fn modifier_change(cfg: &Config, code: u16, flags: Flags) -> Option<bool> {
    changed_side(&cfg.trigger, cfg.side_dependent, code, flags)
}

fn pair_bits(mask: Flags) -> u64 {
    match mask {
        Flags::MaskControl => 0x2001,
        Flags::MaskShift => 0x06,
        Flags::MaskCommand => 0x18,
        _ => 0x60,
    }
}

fn only_left_command(raw: Flags, down: impl Fn(u16) -> bool) -> bool {
    let Some((right, left, mask, left_bit)) = modifier_codes("left-command") else {
        return false;
    };
    let sides = raw.0 & pair_bits(mask);
    if sides != 0 {
        return sides == left_bit;
    }
    // Some devices provide only the combined Command flag. Never guess a
    // side if neither physical key (or both) can be identified as pressed.
    raw.contains(mask) && down(left) && !down(right)
}

fn changed_side(key: &str, sided: bool, code: u16, flags: Flags) -> Option<bool> {
    let (other, selected, mask, side) = modifier_codes(key)?;
    if sided {
        // Some keyboards expose only device-independent flags. In that case
        // the changed key code still identifies the requested side.
        let pair_bits = pair_bits(mask);
        (code == selected)
            .then_some(flags.0 & side != 0 || (flags.0 & pair_bits == 0 && flags.contains(mask)))
    } else {
        (code == other || code == selected).then_some(flags.contains(mask))
    }
}

/// An AppKit flagsChanged event identifies the physical modifier even on
/// keyboards where Fn never appears in the polled key state.
pub fn recorded_modifier(code: u16, raw: u64) -> Option<(&'static str, bool)> {
    let flags = Flags(raw);
    if code == FN_CODE {
        return Some(("fn", flags.contains(Flags::MaskSecondaryFn)));
    }
    crate::config::TRIGGERS
        .iter()
        .find_map(|&(key, _)| changed_side(key, true, code, flags).map(|down| (key, down)))
}

pub(super) fn polled_trigger(
    trigger: &str,
    flags: u64,
    middle: bool,
    down: impl Fn(u16) -> bool,
) -> Result<bool> {
    match trigger {
        "" => return Ok(false),
        "middle-mouse" => return Ok(middle),
        _ => {}
    }
    let mut held = true;
    for key in trigger.split('+') {
        held &= if key == "fn" {
            down(FN_CODE)
        } else {
            let Some((_, code, _, side)) = modifier_codes(key) else {
                bail!(crate::i18n::tr("未知触发键 {trigger}").replace("{trigger}", trigger))
            };
            down(code) || flags & side != 0
        };
    }
    Ok(held)
}

// Track each edge independently. Some keyboards only report Fn through an
// event, while another modifier in the same chord can be visible only to HID.
#[derive(Default)]
struct Chord {
    parts: [ModifierState; 5],
    held: bool,
}
impl Chord {
    fn update(
        &mut self,
        cfg: &Config,
        event: Option<(Event, u16, Flags)>,
        down: impl Fn(u16) -> bool,
    ) -> Option<bool> {
        let mut complete = true;
        for (i, key) in cfg.trigger.split('+').enumerate() {
            let part = self.parts.get_mut(i)?;
            let sided = crate::config::trigger_side_matters(&cfg.trigger, key, cfg.side_dependent);
            let changed = event.and_then(|(kind, code, flags)| {
                if key == "fn" && code == FN_CODE {
                    Some(match kind {
                        Event::FlagsChanged => flags.contains(Flags::MaskSecondaryFn),
                        Event::KeyDown => true,
                        _ => false,
                    })
                } else if kind == Event::FlagsChanged {
                    changed_side(key, sided, code, flags)
                } else {
                    None
                }
            });
            if let Some(pressed) = changed {
                part.event(pressed);
            } else if key == "fn" {
                // A navigation key's Fn flag alone must never complete the chord.
                part.sample(down(FN_CODE));
            } else {
                let (other, selected, mask, side) = modifier_codes(key)?;
                let sampled = down(selected) || (!sided && down(other));
                if event.is_some_and(|(_, _, flags)| {
                    flags.0 & side != 0 || (!sided && flags.contains(mask))
                }) {
                    part.event(true);
                } else {
                    part.sample(sampled);
                }
            }
            complete &= part.held;
        }
        (std::mem::replace(&mut self.held, complete) != complete).then_some(complete)
    }
}

#[derive(Default)]
struct Clicks {
    down: Option<Instant>,
    released: Option<Instant>,
}

impl Clicks {
    fn press(&mut self, now: Instant, interval: Duration) -> bool {
        self.down = Some(now);
        self.released
            .take()
            .is_some_and(|last| now.duration_since(last) < interval)
    }
    fn release(&mut self, now: Instant, interval: Duration) {
        self.released = self
            .down
            .take()
            .filter(|start| now.duration_since(*start) < interval)
            .map(|_| now);
    }
}

#[derive(Clone, Copy)]
struct Key {
    code: u16,
    pressed: bool,
    repeat: bool,
    flags: Flags,
}

// Releasing Fn before the navigation key can change the virtual key code
// between down and up, e.g. Home reappears as the physical left arrow.
fn base_code(code: u16) -> u16 {
    match code {
        76 => 36,
        115 => 123,
        119 => 124,
        121 => 125,
        116 => 126,
        117 => 51,
        _ => code,
    }
}

fn modifier_flag(name: &str) -> Flags {
    match name {
        "ctrl" => Flags::MaskControl,
        "cmd" => Flags::MaskCommand,
        "alt" => Flags::MaskAlternate,
        "shift" => Flags::MaskShift,
        "fn" => Flags::MaskSecondaryFn,
        _ => Flags::empty(),
    }
}

// Navigation and function keys can carry the secondaryFn flag even when the
// physical Fn key was never pressed. Only real Fn edges count as shortcuts.
fn modifiers(raw: Flags, function: bool) -> Flags {
    let mut flags = Flags::empty();
    for family in MODIFIERS {
        let mask = modifier_flag(family);
        let held = if family == "fn" {
            function
        } else {
            raw.contains(mask) || raw.0 & pair_bits(mask) != 0
        };
        if held {
            flags |= mask;
        }
    }
    flags
}

fn extra_modifiers(cfg: &Config, raw: Flags, all: Flags) -> Option<Flags> {
    let mut extra = all;
    for trigger in cfg.trigger.split('+') {
        let Some(family) = trigger_modifier(trigger) else {
            continue;
        };
        let mask = modifier_flag(family);
        if !all.contains(mask) {
            return None;
        }
        if let Some((_, _, _, selected)) = modifier_codes(trigger)
            && crate::config::trigger_side_matters(&cfg.trigger, trigger, cfg.side_dependent)
            && raw.0 & pair_bits(mask) != 0
        {
            if raw.0 & selected == 0 {
                return None;
            }
            // Keep the other side available as an extra modifier unless
            // both sides are themselves part of the trigger.
            if raw.0 & pair_bits(mask) & !selected != 0
                && cfg
                    .trigger
                    .split('+')
                    .filter_map(trigger_modifier)
                    .filter(|k| *k == family)
                    .count()
                    == 1
            {
                continue;
            }
        }
        extra.remove(mask);
    }
    Some(extra)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Shortcut {
    index: usize,
    reverse: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct DetachedModifiers {
    required: Flags,
    left_command: bool,
}

impl DetachedModifiers {
    fn new(binding: &Binding, required: Flags) -> Self {
        Self {
            required,
            left_command: binding.bypass_trigger_key
                && binding.left_command
                && required.contains(Flags::MaskCommand),
        }
    }

    fn held(self, raw: Flags, all: Flags) -> bool {
        all.contains(self.required)
            && (!self.left_command || only_left_command(raw, physical_key_down))
    }
}

fn repeatable(binding: &Binding) -> bool {
    binding.cycle.is_none()
        && (binding.action.adjusts() || binding.action.focuses() || binding.action == Action::Undo)
}

// Match modifiers as a set, independently of the order the physical keys
// arrived. Never discard an unrelated modifier in the fast-tap fallback.
fn resolve(
    cfg: &Config,
    keys: &[&str],
    raw: Flags,
    flags: Flags,
    bypass: bool,
    prefix: &mut bool,
) -> Option<Shortcut> {
    let mut reverse = None;
    for (index, binding) in cfg.bindings.iter().enumerate() {
        if binding.bypass_trigger_key != bypass
            || binding.key.is_empty()
            || binding.cycle.as_ref().is_some_and(Vec::is_empty)
        {
            continue;
        }
        let mut required = Flags::empty();
        let mut count = 0;
        let mut matched = 0;
        for key in binding.key.split('+') {
            if MODIFIERS.contains(&key) {
                required |= modifier_flag(key);
            } else {
                count += 1;
                matched += usize::from(keys.contains(&key));
            }
        }
        if matched != keys.len() {
            continue;
        }
        let backwards = flags != required
            && !bypass
            && (!cfg.trigger.is_empty() || !required.is_empty())
            && cfg.reverse
            && (binding.cycle.is_some() || binding.action == Action::Cycle)
            && flags == required | Flags::MaskShift
            && !cfg.trigger.split('+').any(|key| key.ends_with("-shift"));
        if required != flags && !backwards {
            continue;
        }
        if bypass && !DetachedModifiers::new(binding, required).held(raw, flags) {
            continue;
        }
        if matched < count {
            *prefix = true;
        } else if backwards {
            // An explicit Shift binding always wins, regardless of row order.
            reverse.get_or_insert(Shortcut {
                index,
                reverse: true,
            });
        } else {
            return Some(Shortcut {
                index,
                reverse: false,
            });
        }
    }
    reverse
}

// Carbon reports enabled symbolic hotkeys as an array of dictionaries. Read
// it off the event-tap path; an unknown shortcut simply passes through.
#[derive(Default)]
struct SystemShortcuts {
    updated: Option<Instant>,
    entries: Vec<(u16, Flags)>,
}

impl SystemShortcuts {
    fn refresh(&mut self, now: Instant) {
        use objc2::rc::Retained;
        use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
        type HotKeys = NSArray<NSDictionary<NSString, NSNumber>>;
        #[link(name = "Carbon", kind = "framework")]
        unsafe extern "C" {
            fn CopySymbolicHotKeys(out: *mut *mut HotKeys) -> i32;
        }
        if self
            .updated
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(30))
        {
            return;
        }
        self.updated = Some(now);
        let mut result = ptr::null_mut();
        // SAFETY: CopySymbolicHotKeys returns an owned CFArray toll-free
        // bridged to NSArray. The documented scalar entries are CFNumbers.
        if unsafe { CopySymbolicHotKeys(&mut result) } != 0 {
            return;
        }
        let Some(hotkeys) = (unsafe { Retained::from_raw(result) }) else {
            return;
        };
        let enabled = NSString::from_str("enabled");
        let key = NSString::from_str("keycode");
        let mods = NSString::from_str("modifiers");
        self.entries.clear();
        for index in 0..hotkeys.count() {
            let item = hotkeys.objectAtIndex(index);
            if !item.objectForKey(&enabled).is_some_and(|n| n.boolValue()) {
                continue;
            }
            if let (Some(key), Some(mask)) = (item.objectForKey(&key), item.objectForKey(&mods)) {
                let raw = mask.unsignedLongLongValue();
                let mut flags = Flags::empty();
                for (bits, family) in [
                    (0x100, "cmd"),
                    (0x2200, "shift"),
                    (0x4800, "alt"),
                    (0x9000, "ctrl"),
                    (0x800000, "fn"),
                ] {
                    if raw & (bits | modifier_flag(family).0) != 0 {
                        flags |= modifier_flag(family);
                    }
                }
                self.entries.push((key.unsignedShortValue(), flags));
            }
        }
    }
}

struct HeldKey {
    code: u16,
    name: &'static str,
    // Prefixes and key-downs that raced the delay are forwarded. Never
    // swallow their release or repeat, even if a later chord completes.
    captured: bool,
    current: bool,
}

impl HeldKey {
    fn matches(&self, code: u16) -> bool {
        self.code == code
            || (key_name(base_code(self.code)) == Some(self.name)
                && base_code(self.code) == base_code(code))
    }
}

enum Hit {
    Settings(SettingsHit),
    External(u64),
}

fn destination(
    cfg: &Config,
    settings_active: bool,
    detached: bool,
    hit_test: impl FnOnce(bool) -> Result<Hit>,
) -> Option<PressMode> {
    let pointer = cfg.under_pointer && !detached;
    if !pointer && !settings_active && !cfg.ignore_fullscreen {
        return Some(PressMode::Deferred);
    }
    match hit_test(pointer) {
        Ok(Hit::Settings(hit)) => {
            if cfg.excluded("app.loop.gpui") || (cfg.ignore_fullscreen && hit.fullscreen) {
                return None;
            }
            PressMode::Preview.for_trigger(cfg, detached)
        }
        Ok(Hit::External(id)) => Some(PressMode::Control(id)),
        // A busy AX client can miss the tap's short deadline. Let the engine
        // retry at the original point outside the tap, never at the foreground.
        Err(e) if pointer && e.is::<AxUnresponsive>() => {
            (cfg.excluded_apps.is_empty() && !cfg.ignore_fullscreen).then_some(PressMode::Deferred)
        }
        // A missing target can be previewed. Excluded windows pass through.
        Err(e) if (pointer || settings_active) && e.is::<NoWindow>() => {
            PressMode::Preview.for_trigger(cfg, detached)
        }
        Err(_) => None,
    }
}

struct State {
    modifier: ModifierState,
    function: ModifierState,
    chord: Chord,
    settings_active: bool,
    local_only: bool,
    destination: PressMode,
    trigger_count: u64,
    filter: touch::Filter,
    cfg: Config,
    system: SystemShortcuts,
    queue: Vec<Input>,
    pressed: Option<Instant>,
    waiting: Option<CGPoint>,
    pending: Option<Shortcut>,
    independent: Option<DetachedModifiers>,
    active: bool,
    armed: bool,
    origin: CGPoint,
    pointer_moved: bool,
    middle: bool,
    left: bool,
    shift: bool,
    captured_left: bool,
    captured_middle: bool,
    held: Vec<HeldKey>,
    visible: Vec<String>,
    repeat: Option<(u16, Shortcut)>,
    clicks: [Clicks; 3],
    independent_click: Option<(u16, usize)>,
    interval: Duration,
    owner: i32,
    follow_focus: Option<Instant>,
}

impl State {
    fn new(cfg: &Config, interval: Duration) -> Self {
        Self {
            modifier: ModifierState::default(),
            function: ModifierState::default(),
            chord: Chord::default(),
            settings_active: false,
            local_only: false,
            destination: PressMode::Deferred,
            trigger_count: 0,
            filter: touch::Filter::default(),
            cfg: cfg.clone(),
            system: SystemShortcuts::default(),
            queue: Vec::new(),
            pressed: None,
            waiting: None,
            pending: None,
            independent: None,
            active: false,
            armed: false,
            origin: CGPoint::default(),
            pointer_moved: false,
            middle: false,
            left: false,
            shift: false,
            captured_left: false,
            captured_middle: false,
            held: Vec::new(),
            visible: Vec::new(),
            repeat: None,
            clicks: Default::default(),
            independent_click: None,
            interval,
            owner: 0,
            follow_focus: None,
        }
    }

    fn open(&self) -> bool {
        self.active && self.waiting.is_none()
    }

    fn snapshot(&self, p: CGPoint) -> Input {
        Input {
            preview_only: self.destination == PressMode::Preview,
            target_id: self.destination.target_id(),
            detached: self.independent.is_some(),
            binding_index: None,
            x: p.x as f32,
            y: p.y as f32,
            trigger: self.open(),
            left: self.left,
            shift: self.shift,
            middle: self.middle,
            touch: None,
            keys: self.visible.clone(),
        }
    }

    fn emit(&mut self, p: CGPoint) {
        if self.queue.len() >= 128 {
            self.queue.clear();
            self.abort(p);
            return;
        }
        self.queue.push(self.snapshot(p));
    }

    fn dispatch(&mut self, p: CGPoint, shortcut: Shortcut) {
        let binding = &self.cfg.bindings[shortcut.index];
        // Old profiles stored a pair of directional singles instead of
        // explicit corners. Let Gesture derive that synthetic action.
        if self.held.len() >= 2 && crate::gesture::legacy_bindings(&self.cfg) {
            let keys = self
                .held
                .iter()
                .filter(|k| k.current)
                .map(|k| k.name.to_owned())
                .collect::<Vec<_>>();
            if crate::gesture::key_action(&keys, &binding.key, &self.cfg)
                .is_some_and(|action| action != binding.action)
            {
                self.visible = keys;
                self.emit(p);
                return;
            }
        }
        self.visible = binding.key.split('+').map(str::to_string).collect();
        if binding.action.focuses()
            || binding
                .cycle
                .as_ref()
                .is_some_and(|cycle| cycle.iter().any(|a| a.focuses()))
        {
            // The engine applies this edge after the next sample. Allow one
            // foreground transition while the requested focus change lands.
            self.follow_focus = Some(Instant::now() + Duration::from_millis(200));
        }
        self.emit(p);
        if self.active
            && let Some(input) = self.queue.last_mut()
        {
            input.binding_index = Some(shortcut.index);
            input.shift = shortcut.reverse;
        }
    }

    fn reset(&mut self) {
        self.active = false;
        self.middle = false;
        self.pressed = None;
        self.waiting = None;
        self.pending = None;
        self.repeat = None;
        self.independent = None;
        self.destination = PressMode::Deferred;
        self.owner = 0;
        self.follow_focus = None;
        self.armed = false;
        self.pointer_moved = false;
        self.visible.clear();
        // Keep ownership of paired key-ups past trigger release or Esc.
        self.held.retain(|key| key.captured);
        for key in &mut self.held {
            key.current = false;
        }
    }

    fn abort(&mut self, p: CGPoint) {
        let mut cancel = self.snapshot(p);
        cancel.keys = vec!["escape".into()];
        self.queue.push(cancel);
        self.reset();
    }

    fn foreground(&self) -> Option<(i32, String)> {
        if self.settings_active || settings_window::recorder_hit(None).is_some() {
            let mtm = MainThreadMarker::new()?;
            return objc2_app_kit::NSApplication::sharedApplication(mtm)
                .isActive()
                .then(|| (std::process::id() as i32, "app.loop.gpui".to_string()));
        }
        windows::foreground()
    }

    fn trigger(&mut self, middle: bool, pressed: bool, flags: Flags, p: CGPoint, now: Instant) {
        if !self.cfg.enabled
            || self.independent.is_some()
            || (middle && self.cfg.trigger != "middle-mouse" && !self.cfg.middle_click)
        {
            return;
        }
        let clicks = &mut self.clicks[usize::from(middle)];
        if !pressed {
            clicks.release(now, self.interval);
            if !middle {
                self.armed = false;
            }
            if self.active && self.middle == middle {
                self.finish(p, now);
            }
            return;
        }
        if self.active || (!clicks.press(now, self.interval) && self.cfg.double_click) {
            return;
        }
        if !middle && self.has_extras(flags) {
            // Ctrl, then the trigger, should not open the ring unless the
            // remaining chord matches or Ctrl is released first.
            self.armed = true;
        } else if self.authorize(p) {
            self.start(middle, p, now);
        }
    }

    fn has_extras(&self, flags: Flags) -> bool {
        let function = self.function.held || has_modifier(&self.cfg.trigger, "fn");
        extra_modifiers(&self.cfg, flags, modifiers(flags, function))
            .is_some_and(|extra| !extra.is_empty())
    }

    fn complete_armed(&mut self, flags: Flags, p: CGPoint, now: Instant) {
        if self.armed && !self.has_extras(flags) {
            self.armed = false;
            if self.authorize(p) {
                self.start(false, p, now);
            }
        }
    }

    fn start(&mut self, middle: bool, p: CGPoint, now: Instant) {
        self.trigger_count = self.trigger_count.saturating_add(1);
        self.active = true;
        self.armed = false;
        self.origin = p;
        self.middle = middle;
        self.pressed = Some(now);
        if self.ready(now) {
            self.emit(p);
        } else {
            self.waiting = Some(p);
        }
    }

    fn finish(&mut self, p: CGPoint, now: Instant) {
        if !self.authorize(p) {
            self.abort(p);
            return;
        }
        self.release(p, now);
    }

    fn release(&mut self, p: CGPoint, now: Instant) {
        self.open_if_due(now);
        if self.open() {
            // Retain a fast pointer stroke between two CPUI timer ticks.
            self.emit(p);
            // The release belongs to the same target, even with settings active.
            self.active = false;
            self.emit(p);
        }
        self.reset();
    }

    fn check_independent(&mut self, flags: Flags, p: CGPoint, now: Instant) {
        if let Some(required) = self.independent
            && !required.held(flags, modifiers(flags, self.function.held))
        {
            self.finish(p, now);
        }
    }

    fn authorize(&mut self, p: CGPoint) -> bool {
        self.authorize_for(p, self.independent.is_some())
    }

    fn authorize_for(&mut self, p: CGPoint, detached: bool) -> bool {
        let cfg = &self.cfg;
        let Some((pid, app)) = self.foreground() else {
            return false;
        };
        if !cfg.enabled || cfg.excluded(&app) || (!self.local_only && status().is_err()) {
            return false;
        }
        if self.active && pid == self.owner && detached == self.independent.is_some() {
            return true;
        }
        if self.active
            && pid != self.owner
            && (self.destination == PressMode::Preview
                || self
                    .follow_focus
                    .take()
                    .is_none_or(|until| Instant::now() > until))
        {
            return false;
        }
        let local = self.settings_active || settings_window::recorder_hit(None).is_some();
        let target = destination(cfg, local, detached, |pointer| {
            if let Some(hit) = settings_hit(pointer.then_some(p)) {
                return Ok(Hit::Settings(hit));
            }
            if self.local_only || (!pointer && local) {
                return Err(NoWindow.into());
            }
            let window = selected_window(pointer.then_some(p), 0.035)?;
            let owner = window_owner(&window)?;
            if owner as u32 == std::process::id() {
                return Err(NoWindow.into());
            }
            ensure!(
                !cfg.excluded(&windows::application_id(owner)?),
                "此窗口已排除"
            );
            if cfg.ignore_fullscreen
                && attribute::<CFBoolean>(&window, "AXFullScreen")
                    .is_ok_and(|value| value.as_bool())
            {
                bail!("已忽略全屏窗口");
            }
            Ok(Hit::External(target_id(owner, &window)))
        });
        let Some(target) = target else {
            return false;
        };
        self.destination = target;
        self.owner = pid;
        true
    }

    fn ready(&self, now: Instant) -> bool {
        let delay = if self.cfg.delay <= 100 || (self.middle && !self.cfg.middle_delay) {
            0
        } else {
            self.cfg.delay
        };
        self.active
            && self.pressed.is_some_and(|start| {
                now.duration_since(start) >= Duration::from_millis(delay.into())
            })
    }

    fn open_if_due(&mut self, now: Instant) {
        if self.waiting.is_some()
            && self.ready(now)
            && let Some(origin) = self.waiting.take()
        {
            self.emit(origin);
            if let Some(shortcut) = self.pending.take() {
                self.dispatch(origin, shortcut);
            }
        }
    }

    fn shortcut(
        &self,
        names: &[&str],
        raw: Flags,
        all: Flags,
        prefix: &mut bool,
    ) -> Option<Shortcut> {
        let mut lookup =
            |keys: &[&str], flags, bypass| resolve(&self.cfg, keys, raw, flags, bypass, prefix);
        if (self.active || self.armed) && self.independent.is_none() {
            let extra = if self.middle {
                all
            } else {
                extra_modifiers(&self.cfg, raw, all)?
            };
            // A second fast key can overlap the first one's release. Prefer
            // an exact chord before falling back to the newest key alone.
            if let Some(found) = lookup(names, extra, false) {
                return Some(found);
            }
            if !all.is_empty()
                && let Some(found) = lookup(names, all, true)
            {
                return Some(found);
            }
            if names.len() > 1 {
                return lookup(&names[names.len() - 1..], extra, false);
            }
            return None;
        }
        // Detached bindings remain usable when the main trigger is unbound.
        // Never install a global bare-letter shortcut, even for imported data.
        if all.is_empty() {
            return None;
        }
        if self.cfg.trigger.is_empty()
            && let Some(found) = lookup(names, all, false)
        {
            return Some(found);
        }
        lookup(names, all, true)
    }

    fn key(
        &mut self,
        event: Key,
        p: CGPoint,
        now: Instant,
        allowed: impl FnOnce(&mut Self, bool) -> bool,
    ) -> bool {
        let Key {
            code,
            pressed,
            repeat,
            flags,
        } = event;
        if !pressed && self.independent_click.is_some_and(|(key, _)| key == code) {
            self.clicks[2].release(now, self.interval);
        }
        let held = self
            .held
            .iter()
            .position(|key| key.code == code)
            .or_else(|| {
                if pressed && !repeat {
                    return None;
                }
                self.held.iter().position(|key| key.matches(code))
            });
        if !pressed {
            let Some(index) = held else { return false };
            let key = self.held.remove(index);
            if self.repeat.is_some_and(|(code, _)| code == key.code) {
                self.repeat = None;
            }
            if self.open() && key.current {
                self.visible.retain(|name| name != key.name);
                self.emit(p);
            }
            return key.captured;
        }
        let function = self.function.held
            || ((self.active || self.armed)
                && !self.middle
                && self.independent.is_none()
                && has_modifier(&self.cfg.trigger, "fn"));
        let all = modifiers(flags, function);
        if repeat {
            // Key ownership survives cancellation. Repeats of keys delivered
            // to another app must also stay in that app.
            let Some(index) = held else { return false };
            if !self.held[index].captured {
                return false;
            }
            if self.open()
                && self.held[index].current
                && let Some((owner, shortcut)) = self.repeat
                && owner == self.held[index].code
                && repeatable(&self.cfg.bindings[shortcut.index])
            {
                let names = self
                    .held
                    .iter()
                    .filter(|k| k.current)
                    .map(|k| k.name)
                    .collect::<Vec<_>>();
                if self.shortcut(&names, flags, all, &mut false) == Some(shortcut) {
                    if allowed(self, self.independent.is_some()) {
                        self.dispatch(p, shortcut);
                    } else {
                        self.abort(p);
                    }
                }
            }
            return true;
        }
        if let Some(index) = held {
            // A new physical press supersedes a stale owner after sleep.
            self.held.remove(index);
        }
        if !self.cfg.enabled || (!self.active && all.is_empty()) {
            return false;
        }
        if code == GLOBE_EMOJI {
            if self.open() && self.pointer_moved && allowed(self, self.independent.is_some()) {
                self.held.push(HeldKey {
                    code,
                    name: "",
                    captured: true,
                    current: false,
                });
                return true;
            }
            return false;
        }
        let Some(name) = key_name(if function { base_code(code) } else { code }) else {
            return false;
        };
        let mut key = HeldKey {
            code,
            name,
            captured: false,
            current: true,
        };
        if name == "escape" && self.active {
            let capture = self.ready(now) && allowed(self, self.independent.is_some());
            key.captured = capture;
            self.held.push(key);
            self.abort(p);
            return capture;
        }
        let mut names = self
            .held
            .iter()
            .filter(|k| k.current)
            .map(|k| k.name)
            .collect::<Vec<_>>();
        names.push(name);
        let mut prefix = false;
        let Some(shortcut) = self.shortcut(&names, flags, all, &mut prefix) else {
            if self.open() && self.system.entries.contains(&(code, all)) {
                self.abort(p);
            } else if prefix {
                self.held.push(key);
            }
            return false;
        };
        let detached = self.independent.is_some()
            || self.cfg.bindings[shortcut.index].bypass_trigger_key
            || (!self.active && !self.armed);
        if !allowed(self, detached) {
            if self.active {
                self.abort(p);
            }
            return false;
        }
        if detached && self.independent.is_none() {
            if !self.active && !self.armed && self.cfg.double_click {
                let click = (code, shortcut.index);
                if self.independent_click.replace(click) != Some(click) {
                    self.clicks[2] = Clicks::default();
                }
                if !self.clicks[2].press(now, self.interval) {
                    return false;
                }
            }
            self.independent = Some(DetachedModifiers::new(
                &self.cfg.bindings[shortcut.index],
                all,
            ));
        }
        if !self.active {
            self.start(false, p, now);
        }
        // While opening, keep the most recent action without restarting the
        // timer. The foreground application still owns these early events.
        self.open_if_due(now);
        if !self.ready(now) {
            self.pending = Some(shortcut);
            self.held.push(key);
            return false;
        }
        key.captured = true;
        self.held.push(key);
        self.repeat = Some((code, shortcut));
        self.dispatch(p, shortcut);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn active() -> State {
        let cfg = Config {
            trigger: "fn".into(),
            ..Config::default()
        };
        let mut state = State::new(&cfg, Duration::from_millis(300));
        state.active = true;
        state.pressed = Some(Instant::now());
        state
    }

    fn send(state: &mut State, code: u16, pressed: bool) -> bool {
        state.key(
            Key {
                code,
                pressed,
                repeat: false,
                flags: Flags::MaskSecondaryFn,
            },
            CGPoint::default(),
            Instant::now(),
            |_, _| true,
        )
    }

    fn binding(key: &str, action: Action, bypass: bool) -> Binding {
        Binding {
            key: key.into(),
            action,
            bypass_trigger_key: bypass,
            ..Default::default()
        }
    }

    fn add_detached_screen_shortcuts(cfg: &mut Config) {
        for (key, action) in [
            ("cmd+ctrl+left", Action::Prev),
            ("cmd+ctrl+right", Action::Next),
        ] {
            cfg.bindings.push(Binding {
                left_command: true,
                ..binding(key, action, true)
            });
        }
    }

    fn down(code: u16, flags: Flags) -> Key {
        Key {
            code,
            flags,
            pressed: true,
            repeat: false,
        }
    }

    fn route(s: &mut State, event: Key) -> bool {
        s.key(event, CGPoint::default(), Instant::now(), |_, _| true)
    }

    fn actions(s: &State) -> Vec<usize> {
        s.queue
            .iter()
            .filter_map(|input| input.binding_index)
            .collect()
    }

    #[test]
    fn settings_focus_keeps_the_external_window_at_the_press_through_release() {
        let cfg = Config {
            delay: 200,
            ..Config::default()
        };
        let mut s = State::new(&cfg, Duration::from_millis(300));
        s.settings_active = true;
        s.destination = destination(&cfg, s.settings_active, false, |pointer| {
            assert!(pointer);
            Ok(Hit::External(1234))
        })
        .unwrap();
        let now = Instant::now();
        s.start(false, CGPoint::new(-200., 100.), now);
        assert!(s.queue.is_empty());
        s.release(CGPoint::new(700., 300.), now + Duration::from_millis(250));
        assert_eq!(s.queue.len(), 3);
        assert_eq!((s.queue[0].x, s.queue[0].y), (-200., 100.));
        assert!(s.queue[0].trigger && s.queue[1].trigger && !s.queue[2].trigger);
        assert!(
            s.queue
                .iter()
                .all(|i| !i.preview_only && i.target_id == Some(1234))
        );
        assert_eq!(s.snapshot(CGPoint::default()).target_id, None);
    }

    #[test]
    fn settings_are_preview_only_in_pointer_and_foreground_modes() {
        let mut cfg = Config::default();
        let no_probe = |_| -> Result<Hit> { panic!("unexpected AX lookup") };
        let settings = |_| Ok(Hit::Settings(SettingsHit { fullscreen: false }));
        for active in [false, true] {
            assert_eq!(
                destination(&cfg, active, false, |pointer| {
                    assert!(pointer);
                    settings(pointer)
                }),
                Some(PressMode::Preview)
            );
            assert_eq!(
                destination(&cfg, active, false, |_| Err(NoWindow.into())),
                Some(PressMode::Preview)
            );
            assert_eq!(
                destination(&cfg, active, false, |_| bail!("excluded")),
                None
            );
        }
        assert_eq!(destination(&cfg, true, true, settings), None);
        assert_eq!(
            destination(&cfg, true, true, |_| Err(NoWindow.into())),
            None
        );
        assert_eq!(
            destination(&cfg, false, true, no_probe),
            Some(PressMode::Deferred)
        );
        cfg.under_pointer = false;
        assert_eq!(
            destination(&cfg, true, false, |pointer| {
                assert!(!pointer);
                settings(pointer)
            }),
            Some(PressMode::Preview)
        );
        assert_eq!(
            destination(&cfg, false, false, no_probe),
            Some(PressMode::Deferred)
        );
        cfg.ignore_fullscreen = true;
        assert_eq!(
            destination(&cfg, true, false, |_| Ok(Hit::Settings(SettingsHit {
                fullscreen: true
            }))),
            None
        );
        cfg.excluded_apps.push("app.loop.gpui".into());
        assert_eq!(destination(&cfg, true, false, settings), None);
        cfg.excluded_apps.clear();
        cfg.radial = false;
        assert_eq!(destination(&cfg, true, false, settings), None);
    }

    #[test]
    fn delayed_settings_press_stays_preview_only_through_release() {
        let cfg = Config {
            delay: 200,
            preview: false,
            ..Config::default()
        };
        let mut s = State::new(&cfg, Duration::from_millis(300));
        s.settings_active = true;
        s.destination = destination(&cfg, true, false, |_| {
            Ok(Hit::Settings(SettingsHit { fullscreen: false }))
        })
        .unwrap();
        let now = Instant::now();
        s.start(false, CGPoint::new(700., 300.), now);
        assert!(s.queue.is_empty());
        s.release(CGPoint::new(-200., 100.), now + Duration::from_millis(250));
        assert_eq!(s.queue.len(), 3);
        assert!(s.queue[0].trigger && s.queue[1].trigger && !s.queue[2].trigger);
        assert!(
            s.queue
                .iter()
                .all(|i| i.preview_only && i.target_id.is_none())
        );
    }

    #[test]
    fn a_tap_timeout_can_retry_outside_the_tap_without_bypassing_exclusions() {
        let mut cfg = Config::default();
        let timeout = |_| {
            ax_check(AXError::CannotComplete, "hit test").context(NoWindow)?;
            Ok(Hit::External(1))
        };
        assert_eq!(
            destination(&cfg, true, false, timeout),
            Some(PressMode::Deferred)
        );
        cfg.excluded_apps.push("example".into());
        assert_eq!(destination(&cfg, false, false, timeout), None);
        cfg.excluded_apps.clear();
        cfg.ignore_fullscreen = true;
        assert_eq!(destination(&cfg, true, false, timeout), None);
    }

    #[test]
    fn tap_wakes_on_new_edges_without_waking_itself_on_poll() {
        let (wake, rx) = async_channel::bounded(1);
        let tap = Tap {
            state: RefCell::new(State::new(&Config::default(), Duration::from_millis(300))),
            wake,
        };
        let p = CGPoint::default();
        assert!(!tap.dispatch(|_| false));
        assert!(rx.is_empty());
        assert!(!tap.dispatch(|s| {
            s.start(false, p, Instant::now());
            false
        }));
        assert_eq!(rx.try_recv(), Ok(()));
        assert!(tap.dispatch(|s| {
            s.abort(p);
            true
        }));
        assert!(rx.is_empty());
        let batch = std::mem::take(&mut tap.state.borrow_mut().queue);
        assert_eq!(batch.len(), 2);
        assert!(batch[0].trigger);
        assert_eq!(batch[1].keys, ["escape"]);
        tap.state.borrow_mut().emit(p);
        assert!(rx.is_empty());
    }

    #[test]
    fn exact_modifier_matches_override_reverse_and_do_not_steal_other_combinations() {
        let mut s = active();
        let shift = Flags::MaskShift | Flags::MaskSecondaryFn;
        assert!(route(&mut s, down(123, shift)));
        assert!(s.queue.last().unwrap().shift);
        assert!(send(&mut s, 123, false));
        s.cfg
            .bindings
            .push(binding("shift+left", Action::Center, false));
        s.cfg
            .bindings
            .push(binding("cmd+ctrl+;", Action::Right, false));
        let explicit = s.cfg.bindings.len() - 2;
        assert!(route(&mut s, down(123, shift)));
        assert!(!s.queue.last().unwrap().shift);
        assert_eq!(actions(&s).last(), Some(&explicit));
        assert!(send(&mut s, 123, false));
        let flags = Flags::MaskControl | Flags::MaskCommand;
        assert!(!route(&mut s, down(41, flags | Flags::MaskAlternate)));
        assert!(!route(&mut s, down(41, Flags::MaskControl)));
        assert!(route(&mut s, down(41, flags)));
        assert_eq!(actions(&s).last(), Some(&(explicit + 1)));
        assert_eq!(s.queue.last().unwrap().keys, ["cmd", "ctrl", ";"]);
        assert!(send(&mut s, 41, false));
        assert!(!route(&mut s, down(49, shift)));
    }

    #[test]
    fn detached_shortcuts_obey_exclusions_and_are_disambiguated_from_normal_bindings() {
        let cfg = Config {
            trigger: "fn".into(),
            bindings: vec![
                binding("cmd+a", Action::Left, false),
                binding("cmd+a", Action::Right, true),
                binding("a", Action::Center, true),
            ],
            ..Default::default()
        };
        let mut s = State::new(&cfg, Duration::from_millis(300));
        let event = down(0, Flags::MaskCommand);
        assert!(!route(&mut s, down(0, Flags::empty())));
        assert!(!s.key(event, CGPoint::default(), Instant::now(), |_, _| false));
        assert!(s.queue.is_empty());
        assert!(route(&mut s, event));
        assert_eq!(s.independent.unwrap().required, Flags::MaskCommand);
        assert_eq!(actions(&s), [1]);
        assert!(send(&mut s, 0, false));
        assert!(s.active);
        s.reset();
        s.start(false, CGPoint::default(), Instant::now());
        assert!(route(&mut s, event));
        assert_eq!(actions(&s), [1, 0]);
        s.reset();
        assert!(send(&mut s, 0, false));
        s.cfg.trigger.clear();
        assert!(!route(&mut s, down(0, Flags::empty())));
        assert!(route(&mut s, event));
        assert_eq!(actions(&s), [1, 0, 0]);
    }

    #[test]
    fn detached_screen_shortcuts_require_left_command_and_keep_trigger_arrows() {
        let mut cfg = Config {
            trigger: "left-command+left-alt".into(),
            ..Default::default()
        };
        add_detached_screen_shortcuts(&mut cfg);
        let selected = |s: &State| {
            actions(s)
                .into_iter()
                .map(|i| cfg.bindings[i].action)
                .collect::<Vec<_>>()
        };
        let modifiers = Flags::MaskCommand | Flags::MaskControl | Flags::MaskSecondaryFn;
        for (code, screen, half) in [
            (123, Action::Prev, Action::Left),
            (124, Action::Next, Action::Right),
        ] {
            for ctrl in [0x01, 0x2000] {
                let mut s = State::new(&cfg, Duration::from_millis(300));
                for cmd in [0x10, 0x18] {
                    assert!(!route(&mut s, down(code, modifiers | Flags(cmd | ctrl))));
                    assert!(!send(&mut s, code, false));
                    assert!(!s.active && s.queue.is_empty());
                }
                assert!(route(&mut s, down(code, modifiers | Flags(0x08 | ctrl))));
                assert!(send(&mut s, code, false));
                assert!(s.queue.iter().all(|sample| sample.detached));
                let capture = s.independent.unwrap();
                assert!(!capture.held(modifiers | Flags(0x10 | ctrl), capture.required));
                assert_eq!(selected(&s), [screen]);
            }
            let mut s = State::new(&cfg, Duration::from_millis(300));
            let trigger = Flags::MaskCommand | Flags::MaskAlternate | Flags(0x28);
            s.start(false, CGPoint::default(), Instant::now());
            assert!(route(&mut s, down(code, trigger)));
            assert!(send(&mut s, code, false));
            assert!(s.independent.is_none());
            assert!(s.queue.iter().all(|sample| !sample.detached));
            assert_eq!(selected(&s), [half]);
        }
    }

    #[test]
    fn detached_shortcut_can_complete_after_the_trigger_has_opened_the_ring() {
        let mut s = active();
        s.cfg.trigger = "left-command".into();
        add_detached_screen_shortcuts(&mut s.cfg);
        s.emit(CGPoint::new(-200., 100.));
        let flags = Flags::MaskCommand | Flags::MaskControl | Flags(9);
        assert!(s.key(
            down(124, flags),
            CGPoint::default(),
            Instant::now(),
            |_, detached| detached
        ));
        assert!(!s.queue[0].detached);
        assert!(s.queue[1].detached);
        assert!(s.snapshot(CGPoint::default()).detached);
        let index = s.queue[1].binding_index.unwrap();
        assert_eq!(s.cfg.bindings[index].action, Action::Next);
        s.reset();
        assert!(!s.snapshot(CGPoint::default()).detached);
    }

    #[test]
    fn command_side_prefers_device_flags_and_falls_back_to_physical_keys() {
        let cmd = Flags::MaskCommand;
        let no_poll = |_| -> bool { panic!("unexpected poll") };
        assert!(only_left_command(cmd | Flags(8), no_poll));
        assert!(!only_left_command(cmd | Flags(16), no_poll));
        assert!(only_left_command(cmd, |code| code == 55));
        assert!(!only_left_command(cmd, |code| code == 54));
        assert!(!only_left_command(cmd, |_| true));
        assert!(!only_left_command(cmd, |_| false));

        let cfg = Config {
            bindings: vec![binding("cmd+ctrl+left", Action::Prev, true)],
            ..Default::default()
        };
        let mut s = State::new(&cfg, Duration::from_millis(300));
        assert!(route(
            &mut s,
            down(123, cmd | Flags::MaskControl | Flags(0x11))
        ));
        assert_eq!(actions(&s), [0]);
    }

    #[test]
    fn detached_fn_requires_physical_input_and_translates_navigation() {
        let cfg = Config {
            trigger: "left-command".into(),
            bindings: vec![binding("fn+left", Action::Left, true)],
            ..Default::default()
        };
        let mut s = State::new(&cfg, Duration::from_millis(300));
        assert!(!route(&mut s, down(123, Flags::MaskSecondaryFn)));
        assert!(!route(&mut s, down(115, Flags::MaskSecondaryFn)));
        s.function.event(true);
        assert!(route(&mut s, down(115, Flags::MaskSecondaryFn)));
        assert_eq!(actions(&s), [0]);
        s.function.event(false);
        s.reset();
        assert!(send(&mut s, 123, false));
        assert!(!send(&mut s, 123, false));
    }

    #[test]
    fn only_the_last_repeatable_action_generates_repeat_edges() {
        for (action, repeatable) in [
            (Action::MoveLeft, true),
            (Action::Larger, true),
            (Action::FocusRight, true),
            (Action::Undo, true),
            (Action::Maximize, false),
            (Action::Cycle, false),
        ] {
            let mut s = active();
            s.cfg.bindings = vec![binding("f20", action, false)];
            let press = down(90, Flags::MaskSecondaryFn);
            let repeat = Key {
                repeat: true,
                ..press
            };
            assert!(route(&mut s, press));
            assert!(route(&mut s, repeat));
            assert_eq!(actions(&s).len(), 1 + usize::from(repeatable));
            s.reset();
            assert!(route(&mut s, repeat));
            assert_eq!(actions(&s).len(), 1 + usize::from(repeatable));
            assert!(send(&mut s, 90, false));
            assert!(!route(&mut s, repeat));
        }
    }

    #[test]
    fn pending_actions_use_the_original_deadline_and_latest_shortcut() {
        let mut s = active();
        s.reset();
        s.cfg.delay = 200;
        let now = Instant::now();
        let p = CGPoint::default();
        s.start(false, p, now);
        assert!(!s.open());
        let press = |code| down(code, Flags::MaskSecondaryFn);
        assert!(!s.key(press(123), p, now, |_, _| true));
        assert!(!send(&mut s, 123, false));
        assert!(!s.key(press(49), p, now + Duration::from_millis(150), |_, _| true));
        assert!(!send(&mut s, 49, false));
        s.open_if_due(now + Duration::from_millis(199));
        assert!(s.queue.is_empty());
        s.open_if_due(now + Duration::from_millis(200));
        assert!(s.open());
        assert!(s.queue[0].trigger);
        assert_eq!(s.queue[1].keys, ["space"]);
        let center = actions(&s);
        assert_eq!(center.len(), 1);
        assert_eq!(s.cfg.bindings[center[0]].action, Action::Center);
        s.open_if_due(now + Duration::from_millis(500));
        assert_eq!(actions(&s), center);
        s.reset();
        s.queue.clear();
        s.start(false, p, now);
        assert!(!s.key(press(49), p, now, |_, _| true));
        s.reset();
        s.open_if_due(now + Duration::from_millis(300));
        assert!(s.queue.is_empty());
        s.cfg.delay = 100;
        s.start(false, p, now);
        assert!(s.open());
    }

    #[test]
    fn partial_chords_keep_paired_passthrough_and_fast_taps_use_latest_key() {
        let mut s = active();
        s.cfg.bindings = vec![
            binding("a+b", Action::Center, false),
            binding("c", Action::Right, false),
        ];
        assert!(!send(&mut s, 0, true));
        assert!(s.queue.is_empty());
        assert!(send(&mut s, 11, true));
        assert!(send(&mut s, 8, true));
        assert_eq!(actions(&s), [0, 1]);
        assert_eq!(s.queue.last().unwrap().keys, ["c"]);
        assert!(send(&mut s, 11, false));
        assert!(!send(&mut s, 0, false));
        assert!(send(&mut s, 8, false));
        assert_eq!(actions(&s), [0, 1]);
    }

    #[test]
    fn system_shortcuts_cancel_without_swallowing_unmatched_keys() {
        let mut s = active();
        let masks = Flags::MaskCommand | Flags::MaskShift | Flags::MaskSecondaryFn;
        s.system.entries.push((20, masks));
        assert!(!route(&mut s, down(20, masks)));
        assert!(!s.active);
        assert_eq!(s.queue.last().unwrap().keys, ["escape"]);
        assert!(!send(&mut s, 20, false));
    }

    #[test]
    fn legacy_directional_singles_keep_implicit_corner_actions() {
        let mut s = active();
        s.cfg.bindings = vec![
            binding("left", Action::Left, false),
            binding("up", Action::Top, false),
        ];
        assert!(send(&mut s, 123, true));
        assert!(send(&mut s, 126, true));
        let mut gesture = crate::gesture::Gesture::new(&Input::default());
        for event in s.queue {
            gesture.update(event, &s.cfg);
        }
        assert_eq!(gesture.choice.action, Some(Action::NW));
    }

    #[test]
    fn preheld_modifiers_defer_activation_until_an_exact_binding() {
        let cfg = Config {
            trigger: "fn".into(),
            bindings: vec![binding("ctrl+a", Action::Center, false)],
            ..Default::default()
        };
        let mut s = State::new(&cfg, Duration::from_millis(300));
        let flags = Flags::MaskControl | Flags::MaskSecondaryFn;
        s.trigger(false, true, flags, CGPoint::default(), Instant::now());
        assert!(s.armed);
        assert!(!s.open());
        assert!(!route(&mut s, down(11, flags)));
        assert!(s.queue.is_empty());
        assert!(route(&mut s, down(0, flags)));
        assert!(s.open());
        assert_eq!(s.independent, None);
        assert_eq!(actions(&s), [0]);
    }

    #[test]
    fn globe_is_only_captured_after_the_pointer_steers_an_open_session() {
        let mut s = active();
        assert!(!send(&mut s, GLOBE_EMOJI, true));
        s.pointer_moved = true;
        assert!(send(&mut s, GLOBE_EMOJI, true));
        s.reset();
        assert!(send(&mut s, GLOBE_EMOJI, false));
        assert!(!send(&mut s, GLOBE_EMOJI, true));
    }

    #[test]
    fn unbound_trigger_does_not_reserve_plain_or_shifted_arrows() {
        let mut s = active();
        s.reset();
        s.cfg.trigger.clear();
        assert!(!route(&mut s, down(123, Flags::MaskSecondaryFn)));
        assert!(!route(
            &mut s,
            down(123, Flags::MaskShift | Flags::MaskSecondaryFn)
        ));
        assert!(s.queue.is_empty());
    }

    #[test]
    fn detached_double_press_does_not_consume_the_first_click() {
        let cfg = Config {
            double_click: true,
            bindings: vec![binding("cmd+a", Action::Center, true)],
            ..Default::default()
        };
        let mut s = State::new(&cfg, Duration::from_millis(300));
        let event = down(0, Flags::MaskCommand);
        assert!(!route(&mut s, event));
        assert!(!send(&mut s, 0, false));
        assert!(route(&mut s, event));
        assert!(send(&mut s, 0, false));
        assert_eq!(actions(&s), [0]);
    }

    #[test]
    fn default_trigger_requires_left_command_and_left_shift_in_either_order() {
        let cfg = Config::default();
        let cmd = Flags::MaskCommand | Flags(0x08);
        let shift = Flags::MaskShift | Flags(0x02);
        let event = |code, flags| Some((Event::FlagsChanged, code, flags));
        for (first, a, second, b) in [(55, cmd, 56, shift), (56, shift, 55, cmd)] {
            let mut chord = Chord::default();
            assert_eq!(chord.update(&cfg, event(first, a), |_| false), None);
            assert_eq!(
                chord.update(&cfg, event(second, a | b), |_| false),
                Some(true)
            );
            assert_eq!(chord.update(&cfg, event(first, b), |_| false), Some(false));
        }
        for (command, shift_key) in [(55, 60), (54, 56), (54, 60)] {
            let held = |code| code == command || code == shift_key;
            assert_eq!(Chord::default().update(&cfg, None, held), None);
            assert!(!polled_trigger(&cfg.trigger, 0, false, held).unwrap());
        }
        assert!(polled_trigger(&cfg.trigger, (cmd | shift).0, false, |_| false).unwrap());
    }

    #[test]
    fn screen_and_initial_shortcuts_use_the_physical_keys_and_follow_the_trigger() {
        let mut cfg = Config::default();
        let default = Flags::MaskCommand | Flags::MaskShift | Flags(0x0a);
        let option = Flags::MaskAlternate | Flags(0x20);
        for (flags, stale) in [(default, option), (option, default)] {
            let mut s = State::new(&cfg, Duration::from_millis(300));
            s.start(false, CGPoint::default(), Instant::now());
            // Shift is already in the default trigger. Quartz sends the same
            // physical key codes for the shifted legends _, + and |.
            for (code, key, action) in [
                (27, "-", Action::Prev),
                (24, "=", Action::Next),
                (42, "\\", Action::Initial),
            ] {
                assert_eq!(key_code(key), Some(code));
                assert!(!route(&mut s, down(code, stale)));
                assert!(route(&mut s, down(code, flags)));
                let sample = s.queue.last().unwrap();
                assert_eq!(cfg.bindings[sample.binding_index.unwrap()].action, action);
                assert_eq!(sample.keys, [key]);
                assert!(!sample.shift && !sample.detached);
                assert!(route(
                    &mut s,
                    Key {
                        pressed: false,
                        ..down(code, flags)
                    }
                ));
            }
            assert_eq!(actions(&s).len(), 3);
            cfg.trigger = "left-alt".into();
        }
    }

    #[test]
    fn default_screen_shortcuts_leave_command_control_arrows_unclaimed() {
        let mut s = State::new(&Config::default(), Duration::from_millis(300));
        let flags = Flags::MaskCommand | Flags::MaskControl | Flags(0x09);
        for code in [123, 124] {
            assert!(!route(&mut s, down(code, flags)));
            assert!(!send(&mut s, code, false));
        }
        assert!(s.queue.is_empty());
    }

    #[test]
    fn default_trigger_shift_does_not_reverse_arrow_bindings() {
        let cfg = Config::default();
        let flags = Flags::MaskCommand | Flags::MaskShift | Flags(0x0a);
        assert!(!shift(flags, &cfg));
        let mut s = State::new(&cfg, Duration::from_millis(300));
        s.start(false, CGPoint::default(), Instant::now());
        assert!(route(&mut s, down(123, flags | Flags::MaskSecondaryFn)));
        let sample = s.queue.last().unwrap();
        assert_eq!(
            cfg.bindings[sample.binding_index.unwrap()].action,
            Action::Left
        );
        assert!(!sample.shift && !sample.detached);
    }

    #[test]
    fn multi_trigger_completes_in_either_order_and_releases_once() {
        let cfg = Config {
            trigger: "left-control+left-command".into(),
            ..Config::default()
        };
        let mut chord = Chord::default();
        let event = |code, flags| Some((Event::FlagsChanged, code, flags));
        let ctrl = Flags::MaskControl;
        let cmd = Flags::MaskCommand;
        for (first, a, second, b) in [(59, ctrl, 55, cmd), (55, cmd, 59, ctrl)] {
            assert_eq!(chord.update(&cfg, event(first, a), |_| false), None);
            assert_eq!(
                chord.update(&cfg, event(second, a | b), |_| false),
                Some(true)
            );
            assert_eq!(chord.update(&cfg, None, |_| false), None);
            assert_eq!(chord.update(&cfg, event(second, a | b), |_| false), None);
            assert_eq!(chord.update(&cfg, event(first, b), |_| false), Some(false));
            assert_eq!(
                chord.update(&cfg, event(second, Flags::empty()), |_| false),
                None
            );
        }
    }

    #[test]
    fn physical_chord_handles_sides_five_keys_and_unbound_poll() {
        let mut cfg = Config {
            trigger: "fn+left-shift+right-alt+left-control+right-command".into(),
            ..Config::default()
        };
        let mut chord = Chord::default();
        let all = |c| [63, 56, 61, 59, 54].contains(&c);
        assert_eq!(chord.update(&cfg, None, |c| c != 63 && all(c)), None);
        assert_eq!(chord.update(&cfg, None, all), Some(true));
        assert_eq!(chord.update(&cfg, None, all), None);
        assert_eq!(chord.update(&cfg, None, |c| c != 54 && all(c)), Some(false));
        assert!(polled_trigger(&cfg.trigger, 0, false, all).unwrap());
        assert!(
            !polled_trigger(&cfg.trigger, Flags::MaskSecondaryFn.0, false, |c| c != 63
                && all(c))
            .unwrap()
        );
        assert!(polled_trigger("left-control+left-command", 9, false, |_| false).unwrap());
        assert!(!polled_trigger("", u64::MAX, true, |_| true).unwrap());
        assert!(polled_trigger("middle-mouse", 0, true, |_| false).unwrap());
        assert!(polled_trigger("left-command+bad", 0, false, |_| true).is_err());
        assert_eq!(
            chord.update(&cfg, None, |c| [63, 60, 58, 62, 55].contains(&c)),
            None
        );
        cfg.side_dependent = false;
        assert_eq!(
            chord.update(&cfg, None, |c| [63, 60, 58, 62, 55].contains(&c)),
            Some(true)
        );
        cfg.trigger = "left-command+right-command".into();
        let mut both = Chord::default();
        assert_eq!(both.update(&cfg, None, |c| c == 55), None);
        assert_eq!(both.update(&cfg, None, |c| c == 55 || c == 54), Some(true));
    }

    #[test]
    fn fn_chord_needs_a_real_fn_edge_and_pairs_translated_navigation() {
        let mut s = active();
        s.cfg.trigger = "fn+left-command".into();
        let flags = Flags::MaskCommand | Flags::MaskSecondaryFn | Flags(8);
        let arrow = Some((Event::KeyDown, 123, flags));
        assert_eq!(s.chord.update(&s.cfg, arrow, |_| false), None);
        assert_eq!(
            s.chord
                .update(&s.cfg, Some((Event::KeyDown, FN_CODE, flags)), |_| false),
            Some(true)
        );
        let press = Key {
            code: 115,
            pressed: true,
            flags,
            repeat: false,
        };
        assert!(s.key(press, CGPoint::default(), Instant::now(), |_, _| true));
        assert_eq!(s.queue.last().unwrap().keys, ["left"]);
        assert_eq!(
            s.chord.update(
                &s.cfg,
                Some((Event::KeyUp, FN_CODE, Flags::MaskCommand)),
                |_| false
            ),
            Some(false)
        );
        s.reset();
        assert!(send(&mut s, 123, false));
        assert!(!send(&mut s, 123, false));
    }

    #[test]
    fn chord_swallows_only_matching_shortcut_and_preserves_reverse_shift() {
        let mut s = active();
        s.cfg.trigger = "left-command+left-control".into();
        let valid = Flags::MaskControl | Flags::MaskCommand | Flags(9);
        let key = Key {
            code: 123,
            pressed: true,
            flags: valid,
            repeat: false,
        };
        for flags in [
            Flags::MaskCommand,
            valid | Flags::MaskAlternate,
            Flags::MaskControl | Flags::MaskCommand | Flags(0x11),
        ] {
            assert!(!s.key(
                Key { flags, ..key },
                CGPoint::default(),
                Instant::now(),
                |_, _| true
            ));
        }
        assert!(!s.key(
            Key { code: 48, ..key },
            CGPoint::default(),
            Instant::now(),
            |_, _| true
        ));
        assert!(s.key(key, CGPoint::default(), Instant::now(), |_, _| true));
        assert!(s.key(
            Key {
                repeat: true,
                ..key
            },
            CGPoint::default(),
            Instant::now(),
            |_, _| true
        ));
        assert!(send(&mut s, 123, false));
        s.cfg.trigger = "left-shift+left-command".into();
        assert!(!shift(Flags::MaskShift | Flags(2), &s.cfg));
        assert!(shift(Flags::MaskShift | Flags(6), &s.cfg));
        s.cfg.side_dependent = false;
        assert!(!shift(Flags::MaskShift | Flags(6), &s.cfg));
    }

    #[test]
    fn short_taps_and_chords_are_queued_until_timer_tick() {
        let mut s = active();
        for (code, pressed) in [
            (115, true),
            (115, false),
            (115, true),
            (116, true),
            (116, false),
            (115, false),
        ] {
            assert!(send(&mut s, code, pressed));
        }
        let names = s
            .queue
            .into_iter()
            .map(|sample| sample.keys.join("+"))
            .collect::<Vec<_>>();
        assert_eq!(names, ["left", "", "left", "left+up", "left", ""]);
    }

    #[test]
    fn releases_are_paired_even_after_fn_up_or_cancel() {
        let mut s = active();
        assert!(send(&mut s, 115, true));
        assert!(send(&mut s, 53, true));
        assert!(!s.active);
        assert!(send(&mut s, 123, false));
        assert!(send(&mut s, 53, false));
        assert!(!send(&mut s, 123, false));
        assert!(!send(&mut s, 53, true));
        assert!(s.held.is_empty());
    }

    #[test]
    fn denied_or_unbound_and_extra_modifiers_pass_through() {
        let mut s = active();
        assert!(!send(&mut s, 48, true));
        assert!(!send(&mut s, 48, false));
        let key = Key {
            code: 123,
            pressed: true,
            flags: Flags::MaskCommand,
            repeat: false,
        };
        assert!(!s.key(key, CGPoint::default(), Instant::now(), |_, _| true));
        assert!(s.queue.is_empty());
        assert!(!s.key(
            Key {
                flags: Flags::empty(),
                ..key
            },
            CGPoint::default(),
            Instant::now(),
            |_, _| false
        ));
        assert!(!s.active);
        assert_eq!(s.queue[0].keys, ["escape"]);
    }

    #[test]
    fn delayed_trigger_does_not_consume_a_premature_key_or_its_repeat() {
        let mut s = active();
        s.cfg.delay = 200;
        assert!(!send(&mut s, 123, true));
        let after = s.pressed.unwrap() + Duration::from_millis(202);
        let key = Key {
            code: 123,
            pressed: true,
            repeat: true,
            flags: Flags::MaskSecondaryFn,
        };
        assert!(!s.key(key, CGPoint::default(), after, |_, _| true));
        assert!(!send(&mut s, 123, false));
        assert!(s.key(
            Key {
                repeat: false,
                ..key
            },
            CGPoint::default(),
            after,
            |_, _| true
        ));
    }

    #[test]
    fn fn_poll_compensates_missing_edges_and_ignores_duplicates() {
        let mut f = ModifierState::default();
        assert_eq!(f.event(true), Some(true));
        assert_eq!(f.sample(false), None);
        assert!(f.held);
        assert_eq!(f.sample(true), None);
        assert_eq!(f.sample(false), Some(false));
        assert_eq!(f.event(false), None);
        assert_eq!(f.sample(true), Some(true));
        assert_eq!(f.event(true), None);
        assert_eq!(f.event(false), Some(false));
        assert_eq!(f.sample(true), None);
        assert_eq!(f.sample(false), None);
        assert!(!f.held);
    }

    #[test]
    fn physical_side_and_double_press_are_independent() {
        let mut cfg = Config {
            trigger: "right-shift".into(),
            ..Config::default()
        };
        assert_eq!(modifier_change(&cfg, 56, Flags::MaskShift), None);
        assert_eq!(modifier_change(&cfg, 60, Flags(0x20004)), Some(true));
        assert_eq!(modifier_change(&cfg, 60, Flags::MaskShift), Some(true));
        assert_eq!(modifier_change(&cfg, 60, Flags(0x20002)), Some(false));
        assert_eq!(modifier_change(&cfg, 60, Flags::empty()), Some(false));
        cfg.side_dependent = false;
        assert_eq!(modifier_change(&cfg, 56, Flags::MaskShift), Some(true));
        cfg.trigger = "fn".into();
        assert_eq!(modifier_change(&cfg, 123, Flags::MaskSecondaryFn), None);
        let start = Instant::now();
        let interval = Duration::from_millis(300);
        let mut clicks = Clicks::default();
        assert!(!clicks.press(start, interval));
        clicks.release(start + interval, interval);
        assert!(!clicks.press(start + interval, interval));
        clicks.release(start + interval, interval);
        assert!(clicks.press(start + interval, interval));
    }
}
