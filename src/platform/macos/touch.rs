//! MultitouchSupport exposes contacts for built-in and Magic Trackpads. The
//! private API is optional. Its callbacks reduce a frame to centroid and
//! radius only, and never invoke AppKit or AX on a device thread.
use super::*;
use crate::config::Config;
use crate::{gesture::Choice, touch::Stroke};
use objc2_app_kit::{NSEvent, NSEventType};
use objc2_core_foundation::CFArray;
use objc2_core_graphics::{CGEventField as Field, CGEventTapProxy, CGEventType as Event};
use std::collections::VecDeque;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Contact {
    frame: i32,
    time: f64,
    id: i32,
    state: i32,
    finger: i32,
    hand: i32,
    x: f32,
    y: f32,
    velocity: [f32; 2],
    area: f32,
    pressure: f32,
    angle: f32,
    major: f32,
    minor: f32,
    absolute: [f32; 4],
    reserved: [f32; 2],
    density: f32,
}
const _: () = assert!(std::mem::size_of::<Contact>() == 96);

#[derive(Clone, Copy, Debug, Default)]
struct Frame {
    device: usize,
    fingers: u8,
    x: f32,
    y: f32,
    spacing: f32,
}

impl Frame {
    fn from_contacts(device: usize, contacts: &[Contact]) -> Self {
        let fingers = contacts.iter().filter(|c| {
            matches!(c.state, 3 | 4) && (0.0..=1.0).contains(&c.x) && (0.0..=1.0).contains(&c.y)
        });
        let n = fingers.clone().count();
        if !(2..=5).contains(&n) {
            return Self {
                device,
                ..Self::default()
            };
        }
        let x = fingers.clone().map(|c| c.x).sum::<f32>() / n as f32;
        let y = fingers.clone().map(|c| c.y).sum::<f32>() / n as f32;
        // Twice the mean radius equals the inter-finger distance for a pinch.
        let spacing = fingers.map(|c| (c.x - x).hypot(c.y - y)).sum::<f32>() * 2. / n as f32;
        Self {
            device,
            fingers: n as u8,
            x,
            y,
            spacing,
        }
    }
    fn delta(self, old: Self) -> Touch {
        Touch {
            phase: Phase::Move,
            fingers: self.fingers,
            dx: (self.x - old.x) * 1000.,
            dy: (old.y - self.y) * 1000.,
            zoom: self.spacing - old.spacing,
        }
    }
}

enum Sample {
    Raw(Frame),
    Fallback(Touch),
}

static QUEUE: Mutex<VecDeque<Sample>> = Mutex::new(VecDeque::new());

fn push(event: Sample) {
    if let Ok(mut queue) = QUEUE.try_lock() {
        if queue.len() >= 128 {
            queue.clear();
            queue.push_back(Sample::Fallback(touch(Phase::Cancel, 0)));
        }
        queue.push_back(event);
    }
}

fn touch(phase: Phase, fingers: u8) -> Touch {
    Touch {
        phase,
        fingers,
        dx: 0.,
        dy: 0.,
        zoom: 0.,
    }
}

type Device = *mut c_void;
type Callback = unsafe extern "C" fn(Device, *const Contact, i32, f64, i32) -> i32;
type Register = unsafe extern "C" fn(Device, Callback);

unsafe extern "C" fn contacts(device: Device, ptr: *const Contact, n: i32, _: f64, _: i32) -> i32 {
    if !(0..=32).contains(&n) {
        return 0;
    }
    let frame = if n == 0 || ptr.is_null() {
        &[]
    } else {
        // SAFETY: MultitouchSupport lends this array for the callback only.
        unsafe { std::slice::from_raw_parts(ptr, n as usize) }
    };
    push(Sample::Raw(Frame::from_contacts(device as usize, frame)));
    0
}

struct Api {
    list: unsafe extern "C" fn() -> *mut CFArray,
    family: unsafe extern "C" fn(Device, *mut i32) -> i32,
    builtin: unsafe extern "C" fn(Device) -> bool,
    register: Register,
    unregister: Register,
    start: unsafe extern "C" fn(Device, i32) -> i32,
    stop: unsafe extern "C" fn(Device) -> i32,
    alive: unsafe extern "C" fn(Device) -> bool,
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        unsafe extern "C" {
            fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
            fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        }
        // Keep one framework reference alive for the lifetime of the callbacks.
        let library = NonNull::new(unsafe {
            dlopen(
                c"/System/Library/PrivateFrameworks/MultitouchSupport.framework/MultitouchSupport"
                    .as_ptr(),
                1,
            )
        })?;
        macro_rules! symbol {
            ($name:literal,$ty:ty) => {{
                // SAFETY: Each C ABI declaration matches the corresponding
                // Subsurface MTSymbolLoader binding. Missing APIs fail closed.
                let address = NonNull::new(unsafe { dlsym(library.as_ptr(), $name.as_ptr()) })?;
                unsafe { std::mem::transmute::<*mut c_void, $ty>(address.as_ptr()) }
            }};
        }
        Some(Api {
            list: symbol!(
                c"MTDeviceCreateList",
                unsafe extern "C" fn() -> *mut CFArray
            ),
            family: symbol!(
                c"MTDeviceGetFamilyID",
                unsafe extern "C" fn(Device, *mut i32) -> i32
            ),
            builtin: symbol!(c"MTDeviceIsBuiltIn", unsafe extern "C" fn(Device) -> bool),
            register: symbol!(c"MTRegisterContactFrameCallback", Register),
            unregister: symbol!(c"MTUnregisterContactFrameCallback", Register),
            start: symbol!(c"MTDeviceStart", unsafe extern "C" fn(Device, i32) -> i32),
            stop: symbol!(c"MTDeviceStop", unsafe extern "C" fn(Device) -> i32),
            alive: symbol!(c"MTDeviceIsAlive", unsafe extern "C" fn(Device) -> bool),
        })
    })
    .as_ref()
}

struct Devices {
    api: &'static Api,
    _list: CFRetained<CFArray>,
    running: Vec<Device>,
}

impl Devices {
    fn open() -> Option<Self> {
        let api = api()?;
        // SAFETY: Create returns one retained array. Its elements stay alive
        // until after all registered callbacks have been removed in Drop.
        let list = unsafe { CFRetained::from_raw(NonNull::new((api.list)())?) };
        let mut running = Vec::new();
        for index in 0..list.count() {
            // SAFETY: The count comes from this immutable snapshot and all
            // elements are MTDeviceRefs, as consumed by the device routines.
            unsafe {
                let device = list.value_at_index(index).cast_mut();
                let mut family = 0;
                if device.is_null() || (api.family)(device, &mut family) != 0 {
                    continue;
                }
                if !matches!(family,98..=105|108|109|128..=130|137)
                    && !(family == 113 && (api.builtin)(device))
                {
                    continue;
                }
                (api.register)(device, contacts);
                if (api.start)(device, 0) == 0 {
                    running.push(device);
                } else {
                    (api.unregister)(device, contacts);
                }
            }
        }
        (!running.is_empty()).then_some(Self {
            api,
            _list: list,
            running,
        })
    }

    fn alive(&self) -> bool {
        self.running.iter().all(|d| unsafe { (self.api.alive)(*d) })
    }
}
impl Drop for Devices {
    fn drop(&mut self) {
        for &device in &self.running {
            // SAFETY: Only devices this instance registered and started.
            unsafe {
                (self.api.unregister)(device, contacts);
                (self.api.stop)(device);
            }
        }
    }
}

// The event tap receives the fallback before deciding whether to suppress
// it. A passive global NSEvent monitor would lose all suppressed movements.
struct Fallback;
fn fallback_delta(event: &CGEvent, phase: i64) -> Option<Touch> {
    let phase = match phase {
        1 => Phase::Start,
        2 => Phase::Move,
        4 => Phase::End,
        8 => Phase::Cancel,
        _ => return None,
    };
    let event = NSEvent::eventWithCGEvent(event)?;
    let mut delta = touch(phase, 2);
    match event.r#type() {
        NSEventType::ScrollWheel
            if event.hasPreciseScrollingDeltas() && event.momentumPhase().is_empty() =>
        {
            let sign = if event.isDirectionInvertedFromDevice() {
                1.
            } else {
                -1.
            };
            delta.dx = event.scrollingDeltaX() as f32 * sign;
            delta.dy = -event.scrollingDeltaY() as f32 * sign;
        }
        NSEventType::Magnify => delta.zoom = event.magnification() as f32,
        _ => return None,
    }
    Some(delta)
}

#[derive(Default)]
struct ContactStream {
    last: Option<Frame>,
    waiting_for_lift: bool,
}
impl ContactStream {
    fn update(&mut self, frame: Frame, events: &mut Vec<Touch>) {
        if let Some(old) = self.last {
            if old.device != frame.device {
                return;
            }
            if old.fingers == frame.fingers {
                self.last = Some(frame);
                events.push(frame.delta(old));
                return;
            }
            // Additional fingers may land a few milliseconds apart. Replace
            // the partial gesture rather than applying it as a separate one.
            let lifting = frame.fingers < old.fingers;
            events.push(touch(
                if lifting { Phase::End } else { Phase::Cancel },
                old.fingers,
            ));
            self.waiting_for_lift = lifting;
            self.last = None;
        }
        if frame.fingers < 2 {
            self.waiting_for_lift = false;
            return;
        }
        if self.waiting_for_lift {
            return;
        }
        events.push(touch(Phase::Start, frame.fingers));
        self.last = Some(frame);
    }
}

pub(super) struct Trackpad {
    devices: Option<Devices>,
    fallback: Option<Fallback>,
    stream: ContactStream,
    last_check: Instant,
    last_frame: Instant,
    accepted: Option<u8>,
}

impl Trackpad {
    pub(super) fn new() -> Self {
        if let Ok(mut queue) = QUEUE.lock() {
            queue.clear()
        }
        let devices = Devices::open();
        let fallback = if devices.is_none() {
            Some(Fallback)
        } else {
            None
        };
        let now = Instant::now();
        Self {
            devices,
            fallback,
            stream: ContactStream::default(),
            last_check: now,
            last_frame: now,
            accepted: None,
        }
    }

    pub(super) fn cancel(&mut self) {
        self.accepted = None;
        if let Ok(mut queue) = QUEUE.lock() {
            queue.clear()
        }
    }

    pub(super) fn fallback(&self) -> bool {
        self.fallback.is_some()
    }

    fn allowed(cfg: &Config, input: &Input, fingers: u8) -> Option<bool> {
        if !cfg.enabled || !cfg.gesture_allowed(fingers, true) {
            return None;
        }
        if !cfg.excluded_apps.is_empty()
            && windows::foreground().is_some_and(|(_, app)| cfg.excluded(&app))
        {
            return None;
        }
        let Ok(target) = capture(cfg.under_pointer) else {
            return None;
        };
        if cfg.excluded(&target.app) || (cfg.ignore_fullscreen && is_fullscreen(&target)) {
            return None;
        }
        let titlebar = target.frame.contains(input.x, input.y)
            && input.y < target.frame.y + cfg.titlebar_height as f32
            && (cfg.under_pointer || capture(true).is_ok_and(|w| w.id == target.id));
        cfg.gesture_allowed(fingers, titlebar).then_some(titlebar)
    }

    pub(super) fn append(&mut self, cfg: &Config, latest: &Input, batch: &mut Vec<Input>) -> bool {
        if self.last_check.elapsed() >= Duration::from_secs(5) {
            self.last_check = Instant::now();
            if self
                .devices
                .as_ref()
                .is_some_and(|devices| !devices.alive())
            {
                self.devices = None;
                self.stream = ContactStream::default();
            }
            if self.devices.is_none() {
                self.devices = Devices::open();
                if self.devices.is_some() {
                    self.fallback = None;
                } else if self.fallback.is_none() {
                    self.fallback = Some(Fallback);
                }
            }
        }
        let Ok(mut queue) = QUEUE.lock() else {
            return false;
        };
        let frames = std::mem::take(&mut *queue);
        drop(queue);
        let mut events = Vec::new();
        for event in frames {
            match event {
                Sample::Raw(frame) if self.devices.is_some() => {
                    self.stream.update(frame, &mut events)
                }
                Sample::Fallback(delta) => events.push(delta),
                _ => {}
            }
        }
        if events.is_empty()
            && self.accepted.is_some()
            && self.last_frame.elapsed() > Duration::from_millis(800)
        {
            events.push(touch(Phase::Cancel, 0));
            self.stream = ContactStream::default();
        }
        let mut titlebar = false;
        for mut delta in events {
            if delta.phase == Phase::Start {
                let origin = if latest.trigger || latest.left {
                    None
                } else {
                    Self::allowed(cfg, latest, delta.fingers)
                };
                self.accepted = origin.map(|bar| {
                    titlebar = bar;
                    delta.fingers
                });
            }
            let Some(fingers) = self.accepted else {
                continue;
            };
            if latest.trigger || latest.left {
                delta.phase = Phase::Cancel;
            }
            delta.fingers = fingers;
            self.last_frame = Instant::now();
            batch.push(Input {
                touch: Some(delta),
                ..latest.clone()
            });
            if matches!(delta.phase, Phase::End | Phase::Cancel) {
                self.accepted = None
            }
        }
        titlebar
    }
}

// NSEventTypeGesture and the Dock's gesture channel. As in Loop's
// CGEventField extensions, 110 is the HID subtype and 132 is its phase.
// Unrecognized events (including force clicks and touch frames) always pass.
pub(super) const GESTURE: Event = Event(29);
pub(super) const DOCK: Event = Event(30);
const SCROLL: usize = 0;
const ZOOM: usize = 1;
const NAVIGATION: usize = 2;
const SYSTEM: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Decision {
    Pass,
    Hold,
    Drop,
    Finish,
}

#[derive(Default)]
struct Sequence {
    pending: Vec<CFRetained<CGEvent>>,
    start: Option<Instant>,
    forwarded: bool,
    owned: bool,
    phase: i64,
}

impl Sequence {
    fn decide(&mut self, phase: i64, eligible: bool, claimed: bool, now: Instant) -> Decision {
        if phase == 128 || (phase == 1 && self.phase != 128) {
            self.start = Some(now);
            self.forwarded = false;
            self.owned = false;
        }
        self.phase = phase;
        let end = matches!(phase, 4 | 8);
        self.owned |= claimed;
        if self.owned {
            if end && self.forwarded {
                return Decision::Finish;
            }
            return Decision::Drop;
        }
        if eligible
            && !end
            && !self.forwarded
            && self.pending.len() < 12
            && self
                .start
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(40))
        {
            return Decision::Hold;
        }
        self.forwarded = true;
        Decision::Pass
    }

    fn flush(&mut self, proxy: CGEventTapProxy) {
        for held in self.pending.drain(..) {
            // SAFETY: Only called while handling the current tap callback.
            // Replaying after our tap preserves order and avoids recursion.
            unsafe { CGEvent::tap_post_event(proxy, Some(&held)) };
        }
    }

    fn filter(
        &mut self,
        channel: usize,
        phase: i64,
        eligible: bool,
        claimed: bool,
        event: &CGEvent,
        proxy: CGEventTapProxy,
    ) -> bool {
        if phase == 128 || (phase == 1 && self.phase != 128) {
            self.flush(proxy);
        }
        match self.decide(phase, eligible, claimed, Instant::now()) {
            Decision::Hold => {
                if let Some(copy) = CGEvent::new_copy(Some(event)) {
                    self.pending.push(copy);
                    true
                } else {
                    self.flush(proxy);
                    self.forwarded = true;
                    false
                }
            }
            Decision::Pass => {
                self.flush(proxy);
                false
            }
            Decision::Drop => {
                self.pending.clear();
                true
            }
            Decision::Finish => {
                // If an app saw a begin before recognition, send a matching end
                // without movement so it does not remain mid-scroll.
                if channel == SCROLL {
                    for field in [11, 12, 13, 96, 97, 98] {
                        CGEvent::set_integer_value_field(Some(event), Field(field), 0);
                    }
                    for field in [93, 94, 95] {
                        CGEvent::set_double_value_field(Some(event), Field(field), 0.);
                    }
                }
                false
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Filter {
    pub(super) fallback: bool,
    owner: Option<i32>,
    stroke: Option<Stroke>,
    choice: Choice,
    claimed: bool,
    channels: [Sequence; 4],
    last_end: Option<Instant>,
    momentum: bool,
}

impl Filter {
    pub(super) fn reset(&mut self) {
        *self = Self {
            fallback: self.fallback,
            ..Self::default()
        };
    }

    // Consume exactly the samples that passed the window, titlebar, fullscreen
    // and exclusion checks, using the same thresholds and bindings as Engine.
    pub(super) fn observe(&mut self, cfg: &Config, delta: Touch, titlebar: bool) {
        if delta.phase == Phase::Start {
            if !cfg.enabled || !cfg.gesture_allowed(delta.fingers, titlebar) {
                self.stroke = None;
                self.claimed = false;
                return;
            }
            self.stroke = Some(Stroke::new(delta.fingers, titlebar));
            self.choice = Choice::default();
            self.claimed = false;
        }
        if let Some(stroke) = &mut self.stroke
            && delta.phase != Phase::Cancel
        {
            stroke.update(delta, cfg, &mut self.choice);
            self.claimed |= self
                .choice
                .action
                .is_some_and(|a| a != crate::layout::Action::NoAction);
        }
        if self.claimed {
            for seq in &mut self.channels {
                if matches!(seq.phase, 1 | 2 | 128) {
                    seq.pending.clear();
                    seq.owned = true;
                }
            }
        }
        if matches!(delta.phase, Phase::End | Phase::Cancel) {
            self.stroke = None;
            self.claimed = false;
        }
    }

    fn inertia(&mut self, phase: i64, now: Instant) -> bool {
        if phase == 1 {
            self.momentum = self
                .last_end
                .take()
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(300))
                || self.channels[SCROLL].owned && matches!(self.channels[SCROLL].phase, 1 | 2);
        }
        let drop = self.momentum;
        if phase == 3 {
            self.momentum = false;
        }
        drop
    }

    fn identify(kind: Event, hid: i64, phase: i64, momentum: i64, source: i64) -> Option<usize> {
        match (kind, hid) {
            // Discrete wheels and phaseless smooth-scrolling utilities pass.
            (Event::ScrollWheel, _) if phase != 0 || momentum != 0 => Some(SCROLL),
            (GESTURE, 8) => Some(ZOOM),
            (GESTURE, 16) => Some(NAVIGATION),
            (DOCK, 23) if source == 0 => Some(SYSTEM),
            _ => None,
        }
    }

    pub(super) fn handle(
        &mut self,
        cfg: &Config,
        kind: Event,
        event: &CGEvent,
        proxy: CGEventTapProxy,
    ) -> bool {
        let field = |key| CGEvent::integer_value_field(Some(event), key);
        let (phase, momentum, hid) = if kind == Event::ScrollWheel {
            (
                field(Field::ScrollWheelEventScrollPhase),
                field(Field::ScrollWheelEventMomentumPhase),
                0,
            )
        } else {
            (field(Field(132)), 0, field(Field(110)))
        };
        let Some(channel) = Self::identify(
            kind,
            hid,
            phase,
            momentum,
            field(Field::EventSourceUnixProcessID),
        ) else {
            return false;
        };
        let Some((pid, app)) = windows::foreground() else {
            self.reset();
            return false;
        };
        if self.owner.is_some_and(|owner| owner != pid) {
            self.reset();
        }
        self.owner = Some(pid);
        if cfg.excluded(&app) {
            self.reset();
            return false;
        }
        if momentum != 0 {
            return self.inertia(momentum, Instant::now());
        }
        if !matches!(phase, 1 | 2 | 4 | 8 | 128) {
            return false;
        }
        if self.fallback
            && matches!(channel, SCROLL | ZOOM)
            && cfg.gesture_allowed(2, true)
            && let Some(delta) = fallback_delta(event, phase)
        {
            push(Sample::Fallback(delta));
        }
        // Raw contacts and AX titlebar approval may reach the next CPUI
        // tick slightly after the first scroll. Only hold possible matches.
        let eligible = self.stroke.is_some()
            || QUEUE.try_lock().is_ok_and(|queue| {
                queue.iter().any(|entry| match entry {
                    Sample::Raw(frame) => cfg.gesture_allowed(frame.fingers, true),
                    Sample::Fallback(delta) => delta.phase == Phase::Start,
                })
            });
        let seq = &mut self.channels[channel];
        let drop = seq.filter(channel, phase, eligible, self.claimed, event, proxy);
        if channel == SCROLL {
            if phase == 1 {
                self.last_end = None;
            }
            if matches!(phase, 4 | 8) {
                self.last_end = (seq.owned && phase == 4).then(Instant::now);
            }
        }
        drop
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discrete_and_unassigned_gestures_are_never_filtered() {
        assert_eq!(Filter::identify(Event::ScrollWheel, 0, 0, 0, 0), None);
        assert_eq!(
            Filter::identify(Event::ScrollWheel, 0, 2, 0, 0),
            Some(SCROLL)
        );
        assert_eq!(
            Filter::identify(Event::ScrollWheel, 0, 0, 1, 0),
            Some(SCROLL)
        );
        assert_eq!(Filter::identify(GESTURE, 8, 1, 0, 0), Some(ZOOM));
        assert_eq!(Filter::identify(GESTURE, 16, 1, 0, 0), Some(NAVIGATION));
        assert_eq!(Filter::identify(GESTURE, 5, 1, 0, 0), None);
        assert_eq!(Filter::identify(DOCK, 23, 1, 0, 0), Some(SYSTEM));
        assert_eq!(Filter::identify(DOCK, 23, 1, 0, 77), None);
    }

    #[test]
    fn ownership_requires_enabled_binding_origin_and_motion() {
        use crate::config::{GestureBinding, GestureKind};
        let mut cfg = Config {
            enable_gestures: true,
            gestures: vec![GestureBinding {
                fingers: 2,
                kind: GestureKind::Left,
                action: crate::layout::Action::Left,
                anywhere: false,
            }],
            ..Config::default()
        };
        let mut filter = Filter::default();
        for (bar, fingers, x, want) in [
            (false, 2, -50., false),
            (true, 3, -50., false),
            (true, 2, -10., false),
            (true, 2, 50., false),
            (true, 2, -50., true),
        ] {
            filter.observe(&cfg, touch(Phase::Start, fingers), bar);
            filter.observe(
                &cfg,
                Touch {
                    dx: x,
                    ..touch(Phase::Move, fingers)
                },
                bar,
            );
            assert_eq!(filter.claimed, want);
            filter.observe(&cfg, touch(Phase::End, fingers), bar);
            assert!(!filter.claimed);
        }
        cfg.enabled = false;
        filter.observe(&cfg, touch(Phase::Start, 2), true);
        filter.observe(
            &cfg,
            Touch {
                dx: -50.,
                ..touch(Phase::Move, 2)
            },
            true,
        );
        assert!(!filter.claimed);
    }

    #[test]
    fn unclaimed_prefix_replays_and_claimed_end_is_balanced() {
        let now = Instant::now();
        let mut seq = Sequence::default();
        assert_eq!(seq.decide(1, true, false, now), Decision::Hold);
        assert_eq!(seq.decide(2, false, false, now), Decision::Pass);
        assert_eq!(seq.decide(4, false, false, now), Decision::Pass);
        assert_eq!(seq.decide(1, true, false, now), Decision::Hold);
        assert_eq!(
            seq.decide(2, true, false, now + Duration::from_millis(41)),
            Decision::Pass
        );
        assert_eq!(seq.decide(2, true, true, now), Decision::Drop);
        assert_eq!(seq.decide(4, false, false, now), Decision::Finish);
        assert_eq!(seq.decide(128, true, false, now), Decision::Hold);
        assert_eq!(seq.decide(1, true, true, now), Decision::Drop);
        assert_eq!(seq.decide(8, false, false, now), Decision::Drop);
        assert_eq!(seq.decide(1, false, false, now), Decision::Pass);
    }

    #[test]
    fn momentum_ends_independently_of_the_next_possible_scroll() {
        let now = Instant::now();
        let mut f = Filter::default();
        assert!(!f.inertia(1, now));
        f.last_end = Some(now);
        assert!(f.inertia(1, now));
        f.channels[SCROLL].decide(128, false, false, now);
        assert!(f.inertia(2, now));
        assert!(f.inertia(3, now));
        assert!(!f.inertia(1, now));
        f.last_end = Some(now);
        assert!(!f.inertia(1, now + Duration::from_secs(1)));
    }

    #[test]
    fn centroid_spacing_and_lift() {
        let contact = |x, y| Contact {
            x,
            y,
            state: 4,
            ..Default::default()
        };
        let mut stream = ContactStream::default();
        let mut events = Vec::new();
        for pair in [
            [contact(0.25, 0.5), contact(0.75, 0.5)],
            [contact(0.25, 0.4), contact(0.95, 0.4)],
        ] {
            stream.update(Frame::from_contacts(3, &pair), &mut events);
        }
        stream.update(Frame::from_contacts(3, &[]), &mut events);
        assert_eq!(
            events.iter().map(|e| e.phase).collect::<Vec<_>>(),
            [Phase::Start, Phase::Move, Phase::End]
        );
        assert!((events[1].dx - 100.).abs() < 0.01);
        assert!((events[1].dy - 100.).abs() < 0.01);
        assert!((events[1].zoom - 0.2).abs() < 0.001);
    }

    #[test]
    fn one_three_finger_stroke_does_not_commit_a_two_finger_one() {
        let mut stream = ContactStream::default();
        let mut events = Vec::new();
        for fingers in [2, 3, 3, 2, 2, 0] {
            stream.update(
                Frame {
                    fingers,
                    ..Default::default()
                },
                &mut events,
            );
        }
        assert_eq!(
            events
                .iter()
                .map(|e| (e.fingers, e.phase))
                .collect::<Vec<_>>(),
            [
                (2, Phase::Start),
                (2, Phase::Cancel),
                (3, Phase::Start),
                (3, Phase::Move),
                (3, Phase::End)
            ]
        );
    }
}
