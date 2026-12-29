//! Capture global shortcut rows, in the same order as the settings editor.
use super::{Action, ToolsConfig};
#[cfg(unix)]
use global_hotkey::hotkey::HotKey;
use serde::{Deserialize, Serialize};
use std::fmt;
#[cfg(windows)]
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

const FIRST: i32 = 0x5850;

pub(crate) const HOTKEYS: [(Action, &str); 19] = [
    (Action::Capture, "capture"),
    (Action::Video, "record"),
    (Action::Demo, "fullscreen_canvas"),
    (Action::SilentFullscreen, "capture_fullscreen"),
    (Action::Repeat, "capture_repeat"),
    (Action::Delay, "capture_delay"),
    (Action::Focused, "capture_focused_window"),
    (Action::QuickPin, "quick_pin"),
    (Action::Clipboard, "open_clipboard"),
    (Action::RackHang, "rack_quick_hang"),
    (Action::RackToggle, "rack_toggle"),
    (Action::Translate, "quick_translate"),
    (Action::ToggleHotkeys, "toggle_hotkeys"),
    (Action::Settings, "show_main"),
    (Action::Collage, "make_collage"),
    (Action::Folder, "open_screenshot_dir"),
    (Action::CaptureHistory, "open_history"),
    (Action::RestorePin, "restore_pin"),
    (Action::TogglePins, "toggle_pins"),
];

// Session bindings belong to a canvas, recording or long capture. Keep their
// config IDs independent of the global hotkey table and of translated labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum DemoKey {
    Through,
    Toolbar,
    Record,
    Magnifier,
    Audio,
    Gif,
    Mic,
    Snapshot,
    ScrollOffset,
}
pub(super) type SessionBindings = [Option<Binding>; DemoKey::ALL.len()];
impl DemoKey {
    pub(crate) fn for_global(action: Action) -> Option<Self> {
        match action {
            Action::Capture => Some(Self::Toolbar),
            Action::Video => Some(Self::Record),
            _ => None,
        }
    }

    pub const ALL: [Self; 9] = [
        Self::Through,
        Self::Toolbar,
        Self::Record,
        Self::Magnifier,
        Self::Audio,
        Self::Gif,
        Self::Mic,
        Self::Snapshot,
        Self::ScrollOffset,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Through => "cmd_mouse_through",
            Self::Toolbar => "cmd_toggle_toolbar",
            Self::Record => "cmd_record_toggle",
            Self::Magnifier => "cmd_toggle_magnifier",
            Self::Audio => "cmd_toggle_system_audio",
            Self::Gif => "cmd_toggle_gif",
            Self::Mic => "cmd_toggle_mic",
            Self::Snapshot => "cmd_demo_snapshot",
            Self::ScrollOffset => "cmd_scroll_offset",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Through => "鼠标穿透",
            Self::Toolbar => "隐藏或显示工具栏",
            Self::Record => "开始或暂停录制",
            Self::Magnifier => "局部放大",
            Self::Audio => "录制系统声音",
            Self::Gif => "录制动图",
            Self::Mic => "录制麦克风",
            Self::Snapshot => "创建快照",
            Self::ScrollOffset => "选区偏移",
        }
    }

    pub fn default_binding(self) -> Option<Binding> {
        match self {
            Self::Through => Binding::session(0, VK_OEM_3),
            Self::Toolbar => Binding::session(0, VK_F1),
            Self::Record => Binding::session(0, VK_F2),
            Self::Magnifier => Binding::session(MOD_CONTROL, 0),
            _ => None,
        }
    }
}

pub(crate) fn hotkey(id: usize) -> Option<Action> {
    HOTKEYS
        .get(id.checked_sub(FIRST as usize)?)
        .map(|row| row.0)
}

pub(super) fn defaults() -> [Option<Binding>; HOTKEYS.len()] {
    HOTKEYS.map(|(action, _)| match action {
        Action::Capture => Binding::new(0, VK_F1),
        Action::Video => Binding::new(0, VK_F2),
        Action::Demo => Binding::new(0, VK_F3),
        Action::Clipboard => Binding::new(MOD_ALT, VK_V),
        Action::Translate => Binding::new(MOD_ALT, VK_C),
        _ => None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Binding {
    pub mods: u32,
    pub vk: u16,
}

impl Binding {
    pub fn from_key(name: &str, mods: u32) -> Option<Self> {
        Self::new(
            mods,
            crate::platform::virtual_key(&name.to_ascii_lowercase())?,
        )
    }

    pub fn session(mods: u32, vk: u16) -> Option<Self> {
        if (mods == 0 && vk == VK_OEM_3)
            || (vk == 0 && matches!(mods, MOD_CONTROL | MOD_SHIFT | MOD_ALT))
        {
            Some(Self { mods, vk })
        } else {
            Self::new(mods, vk)
        }
    }

    pub fn new(mods: u32, vk: u16) -> Option<Self> {
        if mods & !(MOD_CONTROL | MOD_SHIFT | MOD_ALT | MOD_WIN) != 0 {
            return None;
        }
        if mods == 0 && !matches!(vk, VK_F1..=VK_F24 | VK_SNAPSHOT | VK_SCROLL | VK_PAUSE) {
            return None;
        }
        // Match the system-reserved list of the upstream shortcut editor.
        let reserved = match mods {
            MOD_WIN => matches!(vk, VK_L | VK_D | VK_E | VK_R | VK_TAB),
            MOD_ALT => matches!(vk, VK_TAB | VK_ESCAPE | VK_F4),
            MOD_CONTROL => vk == VK_ESCAPE,
            m if m == (MOD_CONTROL | MOD_SHIFT) => vk == VK_ESCAPE,
            m if m == (MOD_CONTROL | MOD_ALT) => vk == VK_DELETE,
            _ => false,
        };
        if reserved {
            return None;
        }
        key_name(vk)?;
        Some(Self { mods, vk })
    }

    pub fn label(&self) -> String {
        self.to_string()
    }

    // Keep label() stable for portable shortcut names and reference data.
    pub fn platform_label(&self) -> String {
        let label = self.label();
        #[cfg(target_os = "macos")]
        let label = label.replace("Win+", "Cmd+").replace("Alt+", "Option+");
        #[cfg(target_os = "linux")]
        let label = label.replace("Win+", "Super+");
        label
    }
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.vk == 0 {
            let name = match self.mods {
                MOD_CONTROL => "Ctrl",
                MOD_ALT => {
                    if cfg!(target_os = "macos") {
                        "Option"
                    } else {
                        "Alt"
                    }
                }
                MOD_SHIFT => "Shift",
                _ => return Err(fmt::Error),
            };
            return write!(f, "{name} ×2");
        }
        for (bit, prefix) in [
            (MOD_WIN, "Win+"),
            (MOD_CONTROL, "Ctrl+"),
            (MOD_ALT, "Alt+"),
            (MOD_SHIFT, "Shift+"),
        ] {
            if self.mods & bit != 0 {
                f.write_str(prefix)?;
            }
        }
        if let Some(name) = key_name(self.vk) {
            f.write_str(&name)
        } else {
            write!(f, "VK {:#04X}", self.vk)
        }
    }
}

pub(super) fn key_name(vk: u16) -> Option<String> {
    Some(
        match vk {
            VK_F1..=VK_F24 => return Some(format!("F{}", vk - VK_F1 + 1)),
            VK_0..=VK_9 | VK_A..=VK_Z => return Some((vk as u8 as char).to_string()),
            VK_NUMPAD0..=VK_NUMPAD9 => return Some(format!("Num{}", vk - VK_NUMPAD0)),
            VK_SNAPSHOT => "PrintScreen",
            VK_SCROLL => "ScrollLock",
            VK_PAUSE => "Pause",
            VK_UP => "Up",
            VK_DOWN => "Down",
            VK_LEFT => "Left",
            VK_RIGHT => "Right",
            VK_SPACE => "Space",
            VK_ESCAPE => "Esc",
            VK_RETURN => "Enter",
            VK_BACK => "Backspace",
            VK_TAB => "Tab",
            VK_HOME => "Home",
            VK_END => "End",
            VK_DELETE => "Delete",
            VK_INSERT => "Insert",
            VK_PRIOR => "PageUp",
            VK_NEXT => "PageDown",
            VK_ADD => "NumAdd",
            VK_SUBTRACT => "NumSubtract",
            VK_MULTIPLY => "NumMultiply",
            VK_DIVIDE => "NumDivide",
            VK_CLEAR => "NumClear",
            VK_DECIMAL => "NumDecimal",
            VK_OEM_NEC_EQUAL => "NumEqual",
            VK_OEM_3 => "`",
            VK_OEM_MINUS => "-",
            VK_OEM_PLUS => "=",
            VK_OEM_4 => "[",
            VK_OEM_6 => "]",
            VK_OEM_5 => "\\",
            VK_OEM_1 => ";",
            VK_OEM_7 => "'",
            VK_OEM_COMMA => ",",
            VK_OEM_PERIOD => ".",
            VK_OEM_2 => "/",
            _ => return None,
        }
        .into(),
    )
}

#[derive(Default)]
pub(super) struct Keys {
    #[cfg(unix)]
    native: Option<NativeKeys>,
    pub(super) owner: usize,
    active: u32,
    pub(super) conflicts: Vec<String>,
}

impl Keys {
    pub(super) fn session(&self, cfg: &ToolsConfig) -> SessionBindings {
        // Imported profiles can contain conflicts the shortcut editor rejects.
        // Only the two deliberate overlaps may borrow an active global chord.
        let mut result = cfg.demo_hotkeys;
        for key in DemoKey::ALL {
            let index = key as usize;
            let Some(chord) = result[index] else { continue };
            if result[..index].contains(&Some(chord))
                || HOTKEYS.iter().enumerate().any(|(i, &(action, _))| {
                    self.active & (1 << i) != 0
                        && cfg.hotkeys[i] == Some(chord)
                        && DemoKey::for_global(action) != Some(key)
                })
            {
                result[index] = None;
            }
        }
        result
    }

    pub(super) fn registered(&self, cfg: &ToolsConfig, action: Action) -> Option<Binding> {
        let i = HOTKEYS.iter().position(|row| row.0 == action)?;
        cfg.hotkeys[i].filter(|_| self.active & (1 << i) != 0)
    }

    pub(super) fn update(&mut self, hwnd: usize, cfg: ToolsConfig, muted: bool) {
        self.clear();
        if !cfg.capture_enabled {
            return;
        }
        self.owner = hwnd;
        #[cfg(unix)]
        {
            (self.active, self.conflicts) = register(&cfg, muted, |id, binding| {
                self.native.as_mut().is_some_and(|n| n.install(id, binding))
            });
        }
        #[cfg(windows)]
        {
            (self.active, self.conflicts) = register(&cfg, muted, |id, binding| {
                hwnd != 0
                    && unsafe {
                        RegisterHotKey(
                            hwnd as HWND,
                            id,
                            binding.mods | MOD_NOREPEAT,
                            binding.vk.into(),
                        ) != 0
                    }
            });
        }
    }

    #[cfg(unix)]
    pub(super) fn enable(&mut self, waker: cpui::Waker) {
        if self.native.is_none() {
            self.native = NativeKeys::new(waker);
        }
    }

    #[cfg(unix)]
    pub(super) fn actions(&mut self, session: Option<SessionBindings>) -> Vec<NativePress> {
        let Some(native) = &mut self.native else {
            return Vec::new();
        };
        // Reconcile before looking up events so a late press from a closed
        // canvas never becomes a command on the next settings frame.
        native.sync_session(session.filter(|_| self.owner != 0).unwrap_or_default());
        native
            .pending
            .try_iter()
            .filter_map(|id| native.session.press(id, &native.registered))
            .collect()
    }

    pub(super) fn clear(&mut self) {
        #[cfg(unix)]
        if let Some(keys) = &mut self.native {
            keys.sync_session(Default::default());
            for (key, _) in keys.registered.drain(..) {
                let _ = keys.manager.unregister(key);
            }
            while keys.pending.try_recv().is_ok() {}
        }
        // The tray window registers and releases only its own successful IDs.
        #[cfg(windows)]
        for i in 0..HOTKEYS.len() {
            if self.active & (1 << i) != 0 {
                unsafe {
                    UnregisterHotKey(self.owner as HWND, FIRST + i as i32);
                }
            }
        }
        self.owner = 0;
        self.active = 0;
        self.conflicts.clear();
    }
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NativePress {
    Global(Action),
    Session(Binding),
}

#[cfg(unix)]
#[derive(Default)]
struct SessionKeys {
    requested: SessionBindings,
    active: Vec<(HotKey, Binding)>,
}

#[cfg(unix)]
impl SessionKeys {
    fn sync(
        &mut self,
        requested: SessionBindings,
        globals: &[(HotKey, Action)],
        mut register: impl FnMut(HotKey) -> bool,
        mut unregister: impl FnMut(HotKey),
    ) {
        // Do not grab and release keys on every UI frame. Global registration
        // changes always clear this cache first, including shortcut recording.
        if self.requested == requested {
            return;
        }
        self.requested = requested;
        for (key, _) in self.active.drain(..) {
            unregister(key);
        }
        for binding in requested.into_iter().flatten() {
            let Some(key) = Binding::session(binding.mods, binding.vk).and_then(native_hotkey)
            else {
                continue;
            };
            // F1/F2 normally belong to Capture/Video. Keep those registrations.
            if globals.iter().any(|(global, _)| global.id() == key.id())
                || self.binding(key.id()).is_some()
            {
                continue;
            }
            if register(key) {
                self.active.push((key, binding));
            }
        }
    }

    fn binding(&self, id: u32) -> Option<Binding> {
        self.active
            .iter()
            .find(|(key, _)| key.id() == id)
            .map(|p| p.1)
    }

    fn press(&self, id: u32, globals: &[(HotKey, Action)]) -> Option<NativePress> {
        if let Some(&(_, action)) = globals.iter().find(|(key, _)| key.id() == id) {
            // Only the two overlaps allowed by the settings editor can be
            // borrowed. An imported duplicate must not capture another action.
            let shared = DemoKey::for_global(action).and_then(|key| self.requested[key as usize]);
            if let Some(binding) = shared
                && native_hotkey(binding).is_some_and(|key| key.id() == id)
            {
                return Some(NativePress::Session(binding));
            }
            return Some(NativePress::Global(action));
        }
        self.binding(id).map(NativePress::Session)
    }
}

#[cfg(unix)]
struct NativeKeys {
    manager: global_hotkey::GlobalHotKeyManager,
    registered: Vec<(HotKey, Action)>,
    session: SessionKeys,
    pending: std::sync::mpsc::Receiver<u32>,
}

#[cfg(unix)]
fn native_hotkey(binding: Binding) -> Option<HotKey> {
    use global_hotkey::hotkey::{Code, Modifiers};
    let mut mods = Modifiers::empty();
    for (bit, m) in [
        (MOD_CONTROL, Modifiers::CONTROL),
        (MOD_SHIFT, Modifiers::SHIFT),
        (MOD_ALT, Modifiers::ALT),
        (MOD_WIN, Modifiers::SUPER),
    ] {
        if binding.mods & bit != 0 {
            mods |= m;
        }
    }
    if binding.vk == VK_OEM_3 {
        return Some(HotKey::new(Some(mods), Code::Backquote));
    }
    let key = key_name(binding.vk)?;
    let name = match key.as_str() {
        "NumDecimal" => "NumpadDecimal",
        "NumEqual" => "NumpadEqual",
        "NumMultiply" => "NumpadMultiply",
        "NumSubtract" => "NumpadSubtract",
        "NumDivide" => "NumpadDivide",
        other => other,
    };
    Some(HotKey::new(Some(mods), name.parse::<HotKey>().ok()?.key))
}

#[cfg(unix)]
impl NativeKeys {
    fn new(waker: cpui::Waker) -> Option<Self> {
        use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
        let manager = GlobalHotKeyManager::new()
            .inspect_err(|e| eprintln!("Xoop hotkeys: {e}"))
            .ok()?;
        let (sender, pending) = std::sync::mpsc::sync_channel(16);
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed && sender.try_send(event.id).is_ok() {
                waker.wake();
            }
        }));
        Some(Self {
            manager,
            pending,
            registered: vec![],
            session: SessionKeys::default(),
        })
    }
    fn sync_session(&mut self, requested: SessionBindings) {
        let manager = &self.manager;
        self.session.sync(
            requested,
            &self.registered,
            |key| manager.register(key).is_ok(),
            |key| {
                let _ = manager.unregister(key);
            },
        );
    }
    fn install(&mut self, id: i32, binding: Binding) -> bool {
        let Some((key, action)) = native_hotkey(binding).zip(hotkey(id as usize)) else {
            return false;
        };
        if self.manager.register(key).is_err() {
            return false;
        }
        self.registered.push((key, action));
        true
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.clear();
    }
}

fn register(
    cfg: &ToolsConfig,
    muted: bool,
    mut install: impl FnMut(i32, Binding) -> bool,
) -> (u32, Vec<String>) {
    let mut active = 0u32;
    let mut conflicts = vec![];
    for (i, &(action, _)) in HOTKEYS.iter().enumerate() {
        let Some(binding) = cfg.hotkeys[i] else {
            continue;
        };
        if !cfg.allows(action) || (muted && action != Action::ToggleHotkeys) {
            continue;
        }
        // Validate restored profiles too. Duplicate active rows must not both
        // fire, even if User32 allows two registrations on the same thread.
        let duplicate = (0..i).any(|j| active & (1 << j) != 0 && cfg.hotkeys[j] == Some(binding));
        if !duplicate
            && Binding::new(binding.mods, binding.vk).is_some()
            && install(FIRST + i as i32, binding)
        {
            active |= 1 << i;
        } else {
            conflicts.push(binding.platform_label());
        }
    }
    (active, conflicts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_reuses_only_allowed_chords_without_mutating_the_profile() {
        let mut cfg = ToolsConfig::default();
        let mut keys = Keys::default();
        let (active, _) = register(&cfg, false, |_, _| true);
        keys.active = active;
        let shared = cfg.demo_hotkeys;
        cfg.demo_hotkeys[DemoKey::Mic as usize] = keys.registered(&cfg, Action::Clipboard);
        cfg.demo_hotkeys[DemoKey::Audio as usize] = shared[DemoKey::Through as usize];
        let session = keys.session(&cfg);
        keys.active = 0;
        assert_eq!(session, shared);
        assert!(cfg.demo_hotkeys[DemoKey::Mic as usize].is_some());
    }

    #[test]
    fn nineteen_routes_use_the_five_upstream_defaults() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../docs/craft/desktop-tools.json")).unwrap();
        let defaults = defaults();
        assert_eq!(defaults.iter().flatten().count(), 5);
        let upstream = fixture["global_hotkeys"].as_array().unwrap();
        assert_eq!(upstream.len(), HOTKEYS.len());
        for (i, &(action, name)) in HOTKEYS.iter().enumerate() {
            assert!(
                upstream.iter().any(|key| key == name),
                "Missing upstream action {name}"
            );
            assert_eq!(hotkey(FIRST as usize + i), Some(action));
            assert!(!HOTKEYS[..i].iter().any(|&(a, n)| a == action || n == name));
            assert_eq!(
                defaults[i].map(|b| b.label()).as_deref(),
                fixture["keys"][name].as_str(),
                "{name}"
            );
        }
        for id in [
            0,
            FIRST as usize - 1,
            FIRST as usize + HOTKEYS.len(),
            usize::MAX,
        ] {
            assert_eq!(hotkey(id), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn session_borrows_global_shortcuts_and_releases_only_its_own_keys() {
        let globals = HOTKEYS
            .into_iter()
            .zip(defaults())
            .filter_map(|((action, _), binding)| Some((native_hotkey(binding?)?, action)))
            .collect::<Vec<_>>();
        let mut session = SessionKeys::default();
        let mut bindings = DemoKey::ALL.map(DemoKey::default_binding);
        let through = bindings[DemoKey::Through as usize].unwrap();
        let through_key = native_hotkey(through).unwrap();
        let f1 = native_hotkey(bindings[DemoKey::Toolbar as usize].unwrap()).unwrap();
        let f2 = native_hotkey(bindings[DemoKey::Record as usize].unwrap()).unwrap();
        let clipboard = defaults()[8].unwrap();
        bindings[DemoKey::Mic as usize] = Some(clipboard);
        bindings[DemoKey::Audio as usize] = Some(through);
        let mut installed = vec![];
        session.sync(
            bindings,
            &globals,
            |key| {
                installed.push(key.id());
                true
            },
            |_| panic!(),
        );
        assert_eq!(installed, [through_key.id()]);
        // A repaint should not register, retry or release any hotkey.
        session.sync(bindings, &globals, |_| panic!(), |_| panic!());
        for (key, slot) in [
            (through_key, DemoKey::Through),
            (f1, DemoKey::Toolbar),
            (f2, DemoKey::Record),
        ] {
            assert_eq!(
                session.press(key.id(), &globals),
                Some(NativePress::Session(bindings[slot as usize].unwrap()))
            );
        }
        assert_eq!(
            session.press(native_hotkey(clipboard).unwrap().id(), &globals),
            Some(NativePress::Global(Action::Clipboard))
        );
        let mut released = vec![];
        session.sync(
            Default::default(),
            &globals,
            |_| panic!(),
            |key| released.push(key.id()),
        );
        assert_eq!(installed, released);
        assert_eq!(session.press(through_key.id(), &globals), None);
        assert_eq!(
            session.press(f1.id(), &globals),
            Some(NativePress::Global(Action::Capture))
        );
        assert_eq!(
            session.press(f2.id(), &globals),
            Some(NativePress::Global(Action::Video))
        );
    }

    #[cfg(unix)]
    #[test]
    fn unavailable_session_chord_is_not_dispatched_or_unregistered() {
        let mut session = SessionKeys::default();
        let mut bindings = SessionBindings::default();
        let binding = Binding::from_key("f8", MOD_ALT).unwrap();
        bindings[DemoKey::Snapshot as usize] = Some(binding);
        let key = native_hotkey(binding).unwrap();
        session.sync(bindings, &[], |_| false, |_| panic!());
        assert_eq!(session.press(key.id(), &[]), None);
        session.sync(Default::default(), &[], |_| panic!(), |_| panic!());
        session.sync(bindings, &[], |_| true, |_| panic!());
        assert_eq!(
            session.press(key.id(), &[]),
            Some(NativePress::Session(binding))
        );
    }

    #[cfg(unix)]
    #[test]
    fn native_shortcuts_cover_defaults_and_common_custom_bindings() {
        for binding in defaults().into_iter().flatten().chain(
            [
                "left",
                "=",
                "-",
                "\\",
                "numpad-0",
                "numpad-add",
                "escape",
                "f12",
            ]
            .map(|name| Binding::from_key(name, MOD_ALT | MOD_CONTROL).unwrap()),
        ) {
            assert!(native_hotkey(binding).is_some(), "{binding}");
        }
    }

    #[test]
    fn omitted_bindings_use_defaults_and_explicit_empty_rows_stay_empty() {
        let mut cfg: ToolsConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.hotkeys, defaults());
        let partial: ToolsConfig =
            serde_json::from_str(r#"{"hotkeys":{"capture":null,"record":{"mods":0,"vk":65}}}"#)
                .unwrap();
        assert_eq!(partial.hotkeys[0], None);
        assert_eq!(partial.hotkeys[1], None);
        assert_eq!(partial.hotkeys[2], defaults()[2]);
        cfg.hotkeys.fill(None);
        cfg.hotkeys[18] = Binding::from_key("f24", MOD_CONTROL | MOD_ALT);
        let restored: ToolsConfig =
            serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        assert_eq!(restored.hotkeys, cfg.hotkeys);
        assert!(restored.hotkeys[0].is_none());
        assert_eq!(restored.hotkeys[18].unwrap().label(), "Ctrl+Alt+F24");
    }

    #[test]
    fn editor_accepts_single_function_keys_and_valid_combinations() {
        for i in 1..=24 {
            assert_eq!(
                Binding::from_key(&format!("f{i}"), 0).unwrap().vk,
                VK_F1 + i - 1
            );
        }
        for label in ["PrintScreen", "ScrollLock", "Pause"] {
            assert_eq!(Binding::from_key(label, 0).unwrap().label(), label);
        }
        assert_eq!(
            Binding::from_key("a", MOD_SHIFT | MOD_ALT | MOD_CONTROL | MOD_WIN)
                .unwrap()
                .label(),
            "Win+Ctrl+Alt+Shift+A"
        );
        for name in [
            "a",
            "1",
            "space",
            "right",
            "enter",
            "numpad-0",
            "numpad-add",
            "=",
            "\\",
            "/",
        ] {
            assert!(Binding::from_key(name, 0).is_none());
            assert!(Binding::from_key(name, MOD_CONTROL).is_some());
        }
        for name in [
            "",
            "f0",
            "f01",
            "f25",
            "f+1",
            "numpad-10",
            "left-command",
            "right-control",
            "middle-mouse",
        ] {
            assert!(Binding::from_key(name, MOD_ALT).is_none());
        }
        for (mods, key) in [
            (MOD_NOREPEAT, VK_A),
            (MOD_ALT, VK_TAB),
            (MOD_WIN, VK_L),
            (MOD_CONTROL | MOD_ALT, VK_DELETE),
            (MOD_CONTROL, VK_LCONTROL),
        ] {
            assert!(Binding::new(mods, key).is_none());
        }
    }

    #[test]
    fn simulated_registration_covers_last_slot_conflicts_muting_and_feature_gates() {
        let mut cfg = ToolsConfig {
            capture_enabled: true,
            history: true,
            recall: true,
            ..Default::default()
        };
        cfg.rack.enabled = true;
        cfg.hotkeys = std::array::from_fn(|i| Binding::new(0, VK_F1 + i as u16));
        let mut calls = vec![];
        let (active, conflicts) = register(&cfg, false, |id, _| {
            calls.push(hotkey(id as usize).unwrap());
            true
        });
        assert_eq!(active.count_ones(), 19);
        assert!(conflicts.is_empty());
        assert_eq!(calls, HOTKEYS.map(|row| row.0));
        cfg.hotkeys[18] = cfg.hotkeys[0];
        let (active, conflicts) = register(&cfg, false, |_, b| b.vk != VK_F3);
        assert_eq!(active.count_ones(), 17);
        assert_eq!(conflicts, ["F3", "F1"]);
        let (active, _) = register(&cfg, true, |id, _| {
            assert_eq!(hotkey(id as usize), Some(Action::ToggleHotkeys));
            true
        });
        assert_eq!(active.count_ones(), 1);
        cfg.history = false;
        cfg.rack.enabled = false;
        cfg.recall = false;
        let _ = register(&cfg, false, |id, _| {
            assert!(!matches!(
                hotkey(id as usize),
                Some(
                    Action::Clipboard
                        | Action::RackHang
                        | Action::RackToggle
                        | Action::CaptureHistory
                )
            ));
            true
        });
        cfg.capture_enabled = false;
        assert_eq!(register(&cfg, false, |_, _| panic!()).0, 0);
    }
}
