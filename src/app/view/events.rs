//! Route a CPUI frame to the controls under the pointer. The tree is rebuilt
//! each frame, so only stable paths, pressed keys and drag data survive it.
use super::*;
use cpui::{Input, Key, KeyCode};
use std::{
    any::Any,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    time::Duration,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Modifiers {
    pub platform: bool,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub function: bool,
}

impl Modifiers {
    pub fn modified(self) -> bool {
        self != Self::default()
    }

    fn from_pointer(input: &Input) -> Self {
        Self {
            shift: input.shift,
            platform: cfg!(target_os = "macos") && input.command,
            control: !cfg!(target_os = "macos") && input.command,
            ..Self::default()
        }
    }
}

#[cfg(test)]
impl Modifiers {
    pub fn control() -> Self {
        Self {
            control: true,
            ..Self::default()
        }
    }
    pub fn shift() -> Self {
        Self {
            shift: true,
            ..Self::default()
        }
    }
    pub fn alt() -> Self {
        Self {
            alt: true,
            ..Self::default()
        }
    }
    pub fn function() -> Self {
        Self {
            function: true,
            ..Self::default()
        }
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub fn windows() -> Self {
        Self {
            platform: true,
            ..Self::default()
        }
    }
}

#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub(crate) struct ModifiersChangedEvent {
    pub modifiers: Modifiers,
    physical: u16,
}

impl ModifiersChangedEvent {
    fn sample(down: impl Fn(&str) -> bool) -> Self {
        let mut sample = Self::default();
        for (i, &(key, _)) in crate::config::TRIGGERS.iter().enumerate() {
            let Some(name) = crate::config::trigger_modifier(key) else {
                continue;
            };
            if down(key) {
                sample.physical |= 1 << i;
                match name {
                    "cmd" => sample.modifiers.platform = true,
                    "ctrl" => sample.modifiers.control = true,
                    "alt" => sample.modifiers.alt = true,
                    "shift" => sample.modifiers.shift = true,
                    "fn" => sample.modifiers.function = true,
                    _ => {}
                }
            }
        }
        sample
    }

    pub fn pressed(&self, name: &str) -> bool {
        crate::config::TRIGGERS
            .iter()
            .enumerate()
            .any(|(i, &(key, _))| name == key && self.physical & (1 << i) != 0)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Keystroke {
    pub key: String,
    pub key_char: Option<String>,
    pub modifiers: Modifiers,
}

pub(crate) struct KeyDownEvent {
    pub keystroke: Keystroke,
    pub is_held: bool,
}

pub(crate) struct KeyUpEvent {
    pub keystroke: Keystroke,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MouseButton {
    Left,
    Right,
    Middle,
}

pub(crate) struct ClickEvent {
    position: Point<Pixels>,
    modifiers: Modifiers,
}

impl ClickEvent {
    pub fn position(&self) -> Point<Pixels> {
        self.position
    }
    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }
}

pub(crate) struct MouseDownEvent {
    pub position: Point<Pixels>,
    pub modifiers: Modifiers,
}

pub(crate) struct MouseMoveEvent {
    pub position: Point<Pixels>,
    pub pressed_button: Option<MouseButton>,
}

pub(crate) struct MouseUpEvent;

type Callback<T> = Box<dyn Fn(&T, &mut Window, &mut App)>;

struct Drag {
    value: Box<dyn Any>,
    label: String,
}

#[derive(Default)]
pub(super) struct Events {
    click: Option<Callback<ClickEvent>>,
    hover: Option<Callback<bool>>,
    moving: Option<Callback<MouseMoveEvent>>,
    down: Option<(MouseButton, Callback<MouseDownEvent>)>,
    down_out: Option<Callback<MouseDownEvent>>,
    up: Option<(MouseButton, Callback<MouseUpEvent>)>,
    up_out: Option<(MouseButton, Callback<MouseUpEvent>)>,
    key_down: Option<Callback<KeyDownEvent>>,
    key_up: Option<Callback<KeyUpEvent>>,
    modifiers: Option<Callback<ModifiersChangedEvent>>,
    prepaint: Option<Callback<[Bounds<Pixels>]>>,
    drag: Option<Rc<Drag>>,
    drop: Option<Callback<dyn Any>>,
    pub(super) drag_bg: Option<Rgba>,
    tip: Option<&'static str>,
}

macro_rules! listener {
    ($method:ident, $field:ident, $event:ty) => {
        pub fn $method(
            mut self,
            callback: impl Fn(&$event, &mut Window, &mut App) + 'static,
        ) -> Self {
            self.events.$field = Some(Box::new(callback));
            self
        }
    };
    ($method:ident, $field:ident, $event:ty, button) => {
        pub fn $method(
            mut self,
            button: MouseButton,
            callback: impl Fn(&$event, &mut Window, &mut App) + 'static,
        ) -> Self {
            self.events.$field = Some((button, Box::new(callback)));
            self
        }
    };
}

impl Div {
    listener!(on_click, click, ClickEvent);
    listener!(on_hover, hover, bool);
    listener!(on_mouse_move, moving, MouseMoveEvent);
    listener!(on_mouse_down, down, MouseDownEvent, button);
    listener!(on_mouse_down_out, down_out, MouseDownEvent);
    listener!(on_mouse_up, up, MouseUpEvent, button);
    listener!(on_mouse_up_out, up_out, MouseUpEvent, button);
    listener!(on_key_down, key_down, KeyDownEvent);
    listener!(on_key_up, key_up, KeyUpEvent);
    listener!(on_modifiers_changed, modifiers, ModifiersChangedEvent);
    listener!(on_children_prepainted, prepaint, [Bounds<Pixels>]);

    pub fn tooltip(mut self, text: &'static str) -> Self {
        self.events.tip = Some(text);
        self
    }

    pub fn on_drag(mut self, value: impl Any, label: impl Into<String>) -> Self {
        self.events.drag = Some(Rc::new(Drag {
            value: Box::new(value),
            label: label.into(),
        }));
        self
    }

    pub fn drag_over(mut self, color: Rgba) -> Self {
        self.events.drag_bg = Some(color);
        self
    }

    pub fn on_drop<T: Any>(
        mut self,
        callback: impl Fn(&T, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.events.drop = Some(Box::new(move |payload, w, app| {
            if let Some(value) = payload.downcast_ref::<T>() {
                callback(value, w, app);
            }
        }));
        self
    }

    fn receives_pointer(&self) -> bool {
        let e = &self.events;
        self.occlude
            || self.scroll.is_some()
            || self.cursor.is_some()
            || self.hover.is_some()
            || self.group.is_some()
            || e.click.is_some()
            || e.hover.is_some()
            || e.down.is_some()
            || e.moving.is_some()
            || e.up.is_some()
            || e.tip.is_some()
            || e.drag.is_some()
            || e.drop.is_some()
    }
}

// Use ids in preference to child indices so controls can move while pressed.
#[derive(Clone, Copy)]
struct Target<'a> {
    node: &'a Div,
    id: u64,
}

impl<'a> Target<'a> {
    fn child(&self, index: usize, node: &'a Div) -> Self {
        let mut hash = DefaultHasher::new();
        self.id.hash(&mut hash);
        if let Some(id) = &node.id {
            id.hash(&mut hash);
        } else {
            index.hash(&mut hash);
        }
        Self {
            node,
            id: hash.finish(),
        }
    }

    // Children are visited front to back. Absolute children can project past
    // their parent, and are clipped by the nearest actual overflow clip.
    fn hit(self, pos: Point<Pixels>, path: &mut Vec<Self>) -> bool {
        let child_hit = self
            .node
            .children
            .iter()
            .enumerate()
            .rev()
            .any(|(index, child)| self.child(index, child).hit(pos, path));
        let inside = self.node.is_hovered(pos);
        if inside && (child_hit || self.node.receives_pointer()) {
            path.push(self);
            true
        } else {
            child_hit
        }
    }

    fn visit(self, f: &mut impl FnMut(Self)) {
        f(self);
        for (index, child) in self.node.children.iter().enumerate() {
            self.child(index, child).visit(f);
        }
    }
}

fn scroll(path: &[Target<'_>], delta: f32) -> bool {
    if delta == 0. {
        return false;
    }
    for area in path.iter().filter_map(|t| t.node.scroll.as_ref()) {
        let old = area.offset();
        let y = (old.y - delta).clamp(-area.max_offset().y, 0.);
        if y != old.y {
            area.set_offset(point(old.x, y));
            return true;
        }
    }
    false
}

struct Press {
    position: Point<Pixels>,
    target: Option<u64>,
    payload: Option<(Rc<Drag>, Point)>,
    dragging: bool,
}

#[derive(Default)]
pub(crate) struct EventState {
    pointer: Option<Point<Pixels>>,
    hovered: Vec<u64>,
    press: Option<Press>,
    keys: Vec<Keystroke>,
    composing: bool,
    modifiers: ModifiersChangedEvent,
    tip: Option<(u64, Bounds, &'static str)>,
}

impl EventState {
    pub(super) fn dragging(&self) -> bool {
        self.press.as_ref().is_some_and(|p| p.dragging)
    }

    pub(super) fn present_overlay(&self, ui: &mut cpui::Ui<'_>) {
        if let Some(press) = &self.press {
            if press.dragging
                && let Some((payload, offset)) = &press.payload
                && let Some(pos) = self.pointer
            {
                let style = cpui::Style::row()
                    .absolute()
                    .left(pos.x - offset.x)
                    .top(pos.y - offset.y)
                    .h(32.)
                    .padding(cpui::Edges::xy(12., 0.))
                    .center()
                    .rounded(9.)
                    .bg(rgba(0x505054d0));
                ui.container(style).children(|ui| {
                    ui.text(&payload.label).text_size(13.).text_color(white());
                });
            }
        } else if let Some((id, bounds, text)) = self.tip {
            // CPUI places a tooltip next to its response. A canvas covering
            // the entire window would pin every tooltip to the window edge.
            let style = cpui::Style::stack()
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .size(bounds.size.width, bounds.size.height);
            ui.key(("tooltip", id), |ui| {
                ui.container(style).children(|ui| {
                    let anchor = ui
                        .canvas(bounds.size.width, bounds.size.height)
                        .track_pointer()
                        .paint(|_| {});
                    ui.tooltip(&anchor, text);
                });
            });
        }
    }

    fn start_press(
        &mut self,
        hit: &[Target<'_>],
        button: MouseButton,
        event: &MouseDownEvent,
        w: &mut Window,
        app: &mut App,
    ) {
        app.stopped = false;
        if button == MouseButton::Left {
            self.press = Some(Press {
                position: event.position,
                target: click_target(hit),
                payload: hit.iter().find_map(|t| {
                    let payload = t.node.events.drag.clone()?;
                    let origin = t.node.bounds.origin;
                    Some((
                        payload,
                        point(event.position.x - origin.x, event.position.y - origin.y),
                    ))
                }),
                dragging: false,
            });
        }
        for t in hit {
            if let Some((b, f)) = &t.node.events.down
                && button == *b
            {
                f(event, w, app);
                if app.stopped {
                    break;
                }
            }
        }
    }

    fn release(
        &mut self,
        hit: &[Target<'_>],
        position: Point<Pixels>,
        modifiers: Modifiers,
        w: &mut Window,
        app: &mut App,
    ) {
        app.stopped = false;
        for t in hit {
            if let Some((MouseButton::Left, f)) = &t.node.events.up {
                f(&MouseUpEvent, w, app);
                if app.stopped {
                    break;
                }
            }
        }
        let Some(press) = self.press.take() else {
            return;
        };
        app.stopped = false;
        if press.dragging {
            if let Some((payload, _)) = press.payload
                && let Some(drop) = hit.iter().find_map(|t| t.node.events.drop.as_ref())
            {
                drop(payload.value.as_ref(), w, app);
            }
        } else if press.target.is_some() && press.target == click_target(hit) {
            let click = ClickEvent {
                position,
                modifiers,
            };
            for t in hit {
                if let Some(f) = &t.node.events.click {
                    f(&click, w, app);
                    if app.stopped {
                        break;
                    }
                }
            }
        }
    }
}

fn click_target(hit: &[Target<'_>]) -> Option<u64> {
    hit.iter()
        .find(|t| t.node.events.click.is_some())
        .map(|t| t.id)
}

fn distance(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

pub(super) fn dispatch_and_present(
    ui: &mut cpui::Ui<'_>,
    mut view: Div,
    state: &mut EventState,
    w: &mut Window,
    app: &mut App,
) {
    let input = ui.input();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let keys = std::cell::OnceCell::new();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let physical_down = |key: &str| keys.get_or_init(crate::platform::recording_keys)(key);
    let pointer = input.pointer.map(|(x, y)| point(x, y));
    let root = Target { node: &view, id: 0 };
    let mut hit = Vec::new();
    if let Some(pos) = pointer {
        root.hit(pos, &mut hit);
        for t in &hit {
            t.node.hot.set(true);
        }
    }
    state.tip = hit.iter().find_map(|t| {
        let text = t.node.events.tip?;
        Some((t.id, t.node.bounds.intersect(t.node.clip), text))
    });
    let modifiers = if root.node.events.modifiers.is_some() && w.is_window_active() {
        let sample = ModifiersChangedEvent::sample(physical_down);
        if state.modifiers != sample {
            state.modifiers = sample;
            if let Some(f) = &root.node.events.modifiers {
                app.stopped = false;
                f(&sample, w, app);
            }
        }
        sample.modifiers
    } else {
        state.modifiers = ModifiersChangedEvent::default();
        Modifiers::from_pointer(input)
    };

    // On focus loss CPUI clears the held button without sending a release
    // or a cancel. End the view's drag too, even if the window was already
    // refocused by the next frame. A cancelled press never clicks or drops.
    let cancelled =
        input.cancel || (state.press.is_some() && !input.down && !input.released && !input.pressed);
    let moved = state.pointer != pointer;
    state.pointer = pointer;
    let pos = pointer.unwrap_or_else(|| point(-1., -1.));
    let down = MouseDownEvent {
        position: pos,
        modifiers,
    };
    let mut hovered = Vec::new();
    root.visit(&mut |t| {
        let e = &t.node.events;
        if let Some(f) = &e.prepaint {
            let bounds = t.node.children.iter().map(|d| d.bounds).collect::<Vec<_>>();
            f(&bounds, w, app);
        }
        if let Some(f) = &e.hover {
            let over = hit.iter().any(|h| h.id == t.id);
            if over {
                hovered.push(t.id);
            }
            if state.hovered.contains(&t.id) != over {
                app.stopped = false;
                f(&over, w, app);
            }
        }
        if (input.pressed || input.secondary || input.middle_pressed)
            && let Some(f) = &e.down_out
            && !t.node.is_hovered(pos)
        {
            app.stopped = false;
            f(&down, w, app);
        }
        if (input.released || cancelled)
            && let Some((MouseButton::Left, f)) = &e.up_out
            && !t.node.is_hovered(pos)
        {
            app.stopped = false;
            f(&MouseUpEvent, w, app);
        }
    });
    state.hovered = hovered;
    let scrolled = scroll(&hit, input.scroll);

    // CPUI can deliver two edges in one frame. The final held state tells
    // whether this was a click, or the end of one press and start of another.
    let release_first = input.pressed && input.released && input.down;
    if release_first {
        state.release(&hit, pos, modifiers, w, app);
    }
    for (pressed, button) in [
        (input.pressed, MouseButton::Left),
        (input.secondary, MouseButton::Right),
        (input.middle_pressed, MouseButton::Middle),
    ] {
        if pressed {
            state.start_press(&hit, button, &down, w, app);
        }
    }
    if moved && pointer.is_some() && !cancelled {
        if let Some(press) = &mut state.press
            && press.payload.is_some()
            && distance(press.position, pos) >= 4.
        {
            press.dragging = true;
        }
        let event = MouseMoveEvent {
            position: pos,
            pressed_button: input.down.then_some(MouseButton::Left),
        };
        app.stopped = false;
        for t in &hit {
            if let Some(f) = &t.node.events.moving {
                f(&event, w, app);
                if app.stopped {
                    break;
                }
            }
        }
    }
    if cancelled {
        state.press = None;
    }
    if (input.released && !release_first) || cancelled {
        state.release(&hit, pos, modifiers, w, app);
    }

    // Let CPUI's text editor commit this pass before the parent sees Down,
    // Enter or Tab. Otherwise a final character and the key that follows it
    // in the same frame navigate or save the previous value.
    let keyboard = Events {
        key_down: view.events.key_down.take(),
        key_up: view.events.key_up.take(),
        modifiers: view.events.modifiers.take(),
        ..Events::default()
    };
    view.present(ui, Point::default(), None, state.dragging());
    if w.is_window_active() {
        state.keyboard(ui, &keyboard, w, app, physical_down);
        if keyboard.modifiers.is_some() || !state.keys.is_empty() {
            ui.request_repaint_after(Duration::from_millis(8));
        }
    } else {
        state.keys.clear();
        state.composing = false;
        state.press = None;
    }
    if scrolled {
        ui.request_repaint();
    }
    app.stopped = false;
}

// CPUI sends key presses, not releases, and only exposes Shift and the
// platform's primary shortcut modifier outside a key press. Read other
// physical state only while recording or as long as a pressed key is pending.
#[cfg(target_os = "windows")]
fn physical_down(key: &str) -> bool {
    crate::platform::recording_key_down(key)
}

fn strokes(input: &Input, platform_held: bool) -> Vec<Keystroke> {
    let mut keys = Vec::new();
    let mut typed = input.text.chars();
    let mut paste = false;
    let mut add = |code: KeyCode, modifiers: Modifiers| {
        let Some(key) = cpui::Shortcut::new(code).to_text() else {
            return;
        };
        paste |= key == "v" && (modifiers.platform || modifiers.control);
        let printable = matches!(code, KeyCode::Char(_) | KeyCode::Named(Key::Space))
            && !modifiers.control
            && !modifiers.platform;
        let key_char = if printable {
            typed.next().map(|c| c.to_string())
        } else {
            None
        };
        keys.push(Keystroke {
            key,
            key_char,
            modifiers,
        });
    };
    // A window supplies the physical shortcuts as well as the editing keys.
    // CPUI can replay just the editing keys in a later pass of the frame.
    if input.shortcuts.is_empty() {
        for &key in &input.keys {
            add(key.into(), Modifiers::from_pointer(input));
        }
    } else {
        for &cpui::Shortcut { key, mods } in &input.shortcuts {
            add(
                key,
                Modifiers {
                    platform: mods.cmd || platform_held,
                    control: mods.ctrl,
                    alt: mods.alt,
                    shift: mods.shift,
                    function: false,
                },
            );
        }
    }
    // A composition can commit more characters than there were shortcuts.
    // CPUI defers text that comes after an edit, so the remaining text here
    // must reach the query before a coalesced Backspace or Enter.
    if !paste && !typed.as_str().is_empty() {
        if let Some(last) = keys.iter_mut().rev().find_map(|k| k.key_char.as_mut()) {
            last.push_str(typed.as_str());
        } else {
            keys.insert(
                0,
                Keystroke {
                    key: "ime".into(),
                    key_char: Some(typed.as_str().to_owned()),
                    modifiers: Modifiers::default(),
                },
            );
        }
    }
    keys
}

// CPUI 0.4 only names F1 through F12. The macOS recorder already receives
// raw AppKit keys; on Windows and X11 supplement CPUI while recording only.
#[cfg(any(not(target_os = "macos"), test))]
fn extended_keys(keys: &mut Vec<Keystroke>, held: &[Keystroke], down: impl Fn(&str) -> bool) {
    const WINDOWS_KEYS: &[&str] = if cfg!(target_os = "windows") {
        &[
            "f21",
            "f22",
            "f23",
            "f24",
            "printscreen",
            "scrolllock",
            "pause",
        ]
    } else {
        &[]
    };
    for key in ["f13", "f14", "f15", "f16", "f17", "f18", "f19", "f20"]
        .into_iter()
        .chain(WINDOWS_KEYS.iter().copied())
    {
        if down(key) && !held.iter().chain(keys.iter()).any(|k| k.key == key) {
            keys.push(Keystroke {
                key: key.to_owned(),
                key_char: None,
                modifiers: ModifiersChangedEvent::sample(&down).modifiers,
            });
        }
    }
}

impl EventState {
    fn keyboard(
        &mut self,
        ui: &mut cpui::Ui<'_>,
        events: &Events,
        w: &mut Window,
        app: &mut App,
        physical_down: impl Fn(&str) -> bool,
    ) {
        let Some(key_down) = &events.key_down else {
            self.keys.clear();
            return;
        };
        self.keys.retain(|stroke| {
            if physical_down(&stroke.key) {
                return true;
            }
            if let Some(f) = &events.key_up {
                app.stopped = false;
                f(
                    &KeyUpEvent {
                        keystroke: stroke.clone(),
                    },
                    w,
                    app,
                );
            }
            false
        });

        #[cfg(not(target_os = "macos"))]
        let recording = app
            .weak_entity()
            .update(app, |s, _| {
                if s.capture_recording() {
                    return true;
                }
                s.recording.is_some()
            })
            .unwrap_or_default();
        #[cfg(not(target_os = "macos"))]
        if recording {
            ui.request_repaint_after(Duration::from_millis(8));
        }
        let input = ui.input();
        // Candidate navigation and confirmation belong to the IME. In
        // particular, Escape must not close the surrounding action picker.
        let was_composing = std::mem::replace(&mut self.composing, !input.preedit.is_empty());
        if self.composing {
            return;
        }
        let platform_held = !cfg!(target_os = "macos")
            && !input.shortcuts.is_empty()
            && (physical_down("left-command") || physical_down("right-command"));
        let keys = strokes(input, platform_held);
        #[cfg(not(target_os = "macos"))]
        let keys = {
            let mut keys = keys;
            if recording {
                extended_keys(&mut keys, &self.keys, physical_down);
            }
            keys
        };
        for keystroke in keys {
            if was_composing
                && matches!(
                    keystroke.key.as_str(),
                    "enter" | "escape" | "up" | "down" | "tab"
                )
            {
                continue;
            }
            let is_held = self.keys.iter().any(|k| k.key == keystroke.key);
            if !is_held && events.key_up.is_some() {
                self.keys.push(keystroke.clone());
            }
            let paste = keystroke.key == "v"
                && (keystroke.modifiers.platform || keystroke.modifiers.control);
            if paste {
                // CPUI already places the system paste in this frame. Keep
                // that exact text if the clipboard changes before painting.
                let primary = if cfg!(target_os = "macos") {
                    keystroke.modifiers.platform
                } else {
                    keystroke.modifiers.control
                };
                app.paste = if primary && input.shortcuts.len() == 1 {
                    (!input.text.is_empty()).then(|| input.text.clone())
                } else {
                    ui.clipboard_text()
                };
            }
            app.stopped = false;
            key_down(&KeyDownEvent { keystroke, is_held }, w, app);
            if paste {
                app.paste = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Settings;
    use cpui::Shortcut;

    struct List {
        app: App,
        surface: Surface,
        scroll: ScrollHandle,
        modal: bool,
    }

    impl cpui::App for List {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            let rows = (0..8).map(|i: usize| {
                div()
                    .id(i)
                    .h(20.)
                    .flex_none()
                    .on_drag(i, format!("Row {i}"))
                    .on_drop(self.app.listener(move |s, index: &usize, _, _| {
                        s.held.push(format!("{index} -> {i}"));
                    }))
                    .on_click(self.app.listener(move |s, _, _, app| {
                        s.held.push(i.to_string());
                        app.stop_propagation();
                    }))
            });
            let root =
                div()
                    .size_full()
                    .on_click(|_, _, _| panic!("the child should have handled this click"))
                    .child(
                        div()
                            .h(80.)
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(rows),
                    )
                    .when(self.modal, |root| {
                        root.child(div().absolute().inset_0().occlude().on_click(
                            self.app.listener(|s, _, _, app| {
                                s.held.push("modal".into());
                                app.stop_propagation();
                            }),
                        ))
                    });
            let mut window = Window::new(ui);
            surface(root, ui, &mut self.surface, &mut window, &mut self.app);
        }
    }

    #[test]
    fn cpui_routes_coalesced_clicks_and_drag_drops_to_the_topmost_row() {
        let owner = Settings::test_window(Default::default());
        let executor = Rc::new(async_executor::LocalExecutor::new());
        let mut list = List {
            app: App::new(&owner, &executor),
            surface: Surface::default(),
            scroll: ScrollHandle::new(),
            modal: false,
        };
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut target = cpui::Offscreen::new(200., 100., 1.).unwrap();
        ctx.frame(&mut target, &mut list);
        ctx.input.pointer = Some((10., 10.));
        ctx.input.pressed = true;
        ctx.input.released = true;
        ctx.frame(&mut target, &mut list);
        assert_eq!(owner.borrow().held, ["0"]);
        ctx.input.pointer = Some((10., 35.));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut target, &mut list);
        ctx.input.pointer = Some((10., 65.));
        let before = target.snapshot().pixels.to_vec();
        ctx.frame(&mut target, &mut list);
        assert!(list.surface.events.dragging());
        // The drag preview follows the pressed row's top-left corner (x=0,
        // y=50) and must disappear on release without receiving the drop.
        let floating_label = (50..82).flat_map(|y| (0..60).map(move |x| y * 200 + x));
        assert!(
            floating_label
                .filter(|&i| target.snapshot().pixels[i] != before[i])
                .count()
                > 300
        );
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut target, &mut list);
        assert_eq!(owner.borrow().held, ["0", "1 -> 3"]);
        assert_eq!(&*target.snapshot().pixels, &before[..]);
        ctx.input.scroll = 20.;
        ctx.frame(&mut target, &mut list);
        for modal in [false, true] {
            list.modal = modal;
            ctx.input.pressed = true;
            ctx.input.released = true;
            ctx.frame(&mut target, &mut list);
        }
        assert_eq!(owner.borrow().held, ["0", "1 -> 3", "4", "modal"]);
    }

    #[test]
    fn focus_loss_ends_slider_drag_without_a_mouse_release() {
        use crate::app::{Page, Slider, visual_tests::TestView};
        let owner = Settings::test_window(Default::default());
        owner.borrow_mut().page = Page::Keys;
        let executor = Rc::new(async_executor::LocalExecutor::new());
        let mut settings = TestView {
            owner: owner.clone(),
            cx: App::new(&owner, &executor),
            view: Surface::default(),
        };
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut target = cpui::Offscreen::new(632., 652., 1.).unwrap();
        let track = if cfg!(target_os = "windows") {
            243.
        } else {
            252.
        };
        ctx.frame(&mut target, &mut settings);
        ctx.input.pointer = Some((436., track));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut target, &mut settings);
        assert!(owner.borrow().drag == Some(Slider::Delay));
        let delay = owner.borrow().cfg.delay;
        ctx.set_window_focused(false);
        ctx.frame(&mut target, &mut settings);
        assert!(owner.borrow().drag.is_none());
        ctx.set_window_focused(true);
        ctx.input.pointer = Some((280., track));
        ctx.frame(&mut target, &mut settings);
        assert_eq!(owner.borrow().cfg.delay, delay);
    }

    #[test]
    fn tooltip_appears_at_the_hovered_control() {
        struct Tip {
            app: App,
            surface: Surface,
        }
        impl cpui::App for Tip {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                let mut window = Window::new(ui);
                let root = div().size_full().child(
                    div()
                        .absolute()
                        .left(120.)
                        .top(40.)
                        .size(24.)
                        .tooltip("Move"),
                );
                surface(root, ui, &mut self.surface, &mut window, &mut self.app);
            }
        }
        let owner = Settings::test_window(Default::default());
        let executor = Rc::new(async_executor::LocalExecutor::new());
        let mut tip = Tip {
            app: App::new(&owner, &executor),
            surface: Surface::default(),
        };
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut target = cpui::Offscreen::new(320., 180., 1.).unwrap();
        ctx.frame(&mut target, &mut tip);
        let before = target.snapshot().pixels.to_vec();
        ctx.input.pointer = Some((125., 55.));
        let start = std::time::Instant::now();
        for ms in [0, 10, 250, 500, 750] {
            ctx.input.time = Some(start + Duration::from_millis(ms));
            ctx.frame(&mut target, &mut tip);
        }
        let nearby = (64..120).flat_map(|y| (112..212).map(move |x| y * 320 + x));
        assert!(
            nearby
                .filter(|&i| target.snapshot().pixels[i] != before[i])
                .count()
                > 100
        );
    }

    #[test]
    fn recorder_includes_extended_function_keys_once_with_their_modifiers() {
        let down = |key: &str| matches!(key, "f13" | "f20" | "left-control");
        let mut keys = Vec::new();
        extended_keys(&mut keys, &[], down);
        assert_eq!(
            keys.iter().map(|k| k.key.as_str()).collect::<Vec<_>>(),
            ["f13", "f20"]
        );
        assert!(keys.iter().all(|k| k.modifiers.control));
        let mut repeated = Vec::new();
        extended_keys(&mut repeated, &keys, down);
        assert!(repeated.is_empty());
    }

    #[test]
    fn shortcut_has_one_event_with_unshifted_name_and_real_typed_text() {
        let mut input = Input::default();
        input.push_shortcut(Shortcut::new('=').shift());
        input.text.push('+');
        input.push_shortcut(Shortcut::new(Key::Space));
        input.push_shortcut(Shortcut::new(Key::PageDown));
        let keys = strokes(&input, false);
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0].key, "=");
        assert_eq!(keys[0].key_char.as_deref(), Some("+"));
        assert!(keys[0].modifiers.shift);
        assert_eq!(keys[1].key_char.as_deref(), Some(" "));
        assert_eq!(keys[2].key, "pagedown");
    }

    #[test]
    fn paste_and_ime_commit_are_not_duplicated() {
        let mut input = Input::default();
        input.push_shortcut(Shortcut::command('v'));
        input.text.push_str("复制的内容");
        let keys = strokes(&input, false);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].key, "v");
        assert!(keys[0].key_char.is_none());
        let mut input = Input::default();
        input.text.push_str("窗口居中");
        let keys = strokes(&input, false);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].key_char.as_deref(), Some("窗口居中"));
    }

    #[test]
    fn second_side_is_a_new_event_even_with_same_modifier_family() {
        let left = ModifiersChangedEvent::sample(|k| k == "left-shift");
        let both = ModifiersChangedEvent::sample(|k| k.ends_with("-shift"));
        assert_eq!(left.modifiers, both.modifiers);
        assert!(left != both);
        assert!(left.pressed("left-shift"));
        assert!(!left.pressed("right-shift"));
        assert!(both.pressed("left-shift") && both.pressed("right-shift"));
        assert!(!both.pressed("middle-mouse"));
    }
}
