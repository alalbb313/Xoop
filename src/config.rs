use crate::layout::{Action, CYCLES, DIRECTIONS, Rect};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const PROFILE_VERSION: u32 = 3;

// Installer targets are shared by all users. Portable builds keep their
// profile next to the executable or application bundle.
#[cfg(unix)]
pub(crate) fn system_location(exe: &std::path::Path) -> bool {
    #[cfg(target_os = "linux")]
    let installed = "/usr/bin/xoop";
    #[cfg(target_os = "macos")]
    let installed = "/Applications/Xoop.app/Contents/MacOS/Xoop";
    exe == std::path::Path::new(installed)
}

#[cfg(unix)]
fn installed_profile() -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        // Keep the existing user's Applications profile when upgrading a ZIP.
        let legacy = std::path::Path::new("/Applications/.loop-data");
        if legacy.symlink_metadata().is_ok_and(|m| {
            m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0
        }) {
            return Ok(legacy.join("settings.json"));
        }
    }
    #[cfg(target_os = "macos")]
    let data = std::env::home_dir().map(|home| home.join("Library/Application Support"));
    #[cfg(target_os = "linux")]
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")));
    Ok(data
        .context("缺少配置目录")?
        .join("Xoop/.loop-data/settings.json"))
}

// Loop 1.4.2 release order, from Classic to Loop Master.
pub const ICON_UNLOCKS: [u32; 13] = [
    0, 25, 50, 100, 200, 400, 500, 1000, 1500, 2000, 2500, 3000, 5000,
];
pub const COLORS: [u32; 10] = [
    0x3587ff, 0x7762f6, 0xb05deb, 0xf05193, 0xff605b, 0xff9632, 0x36c682, 0x18b9ce, 0xffffff,
    0x000000,
];
pub const TRIGGERS: &[(&str, &str)] = &[
    #[cfg(target_os = "macos")]
    ("fn", "Fn"),
    ("right-control", "右 Ctrl"),
    ("right-alt", "右 Alt"),
    ("right-shift", "右 Shift"),
    ("left-control", "左 Ctrl"),
    ("left-alt", "左 Alt"),
    ("left-shift", "左 Shift"),
    #[cfg(target_os = "macos")]
    ("right-command", "右 ⌘"),
    #[cfg(target_os = "macos")]
    ("left-command", "左 ⌘"),
    #[cfg(target_os = "windows")]
    ("right-command", "右 Win"),
    #[cfg(target_os = "windows")]
    ("left-command", "左 Win"),
    #[cfg(target_os = "linux")]
    ("right-command", "右 Super"),
    #[cfg(target_os = "linux")]
    ("left-command", "左 Super"),
    ("middle-mouse", "鼠标中键"),
];
pub fn valid_trigger(trigger: &str) -> bool {
    if trigger.is_empty() {
        return cfg!(any(target_os = "macos", target_os = "windows"));
    }
    if trigger == "middle-mouse" {
        return true;
    }
    let mut keys = std::collections::HashSet::new();
    trigger.split('+').all(|key| {
        key != "middle-mouse"
            && TRIGGERS.iter().any(|t| t.0 == key)
            && keys.insert(key)
            && keys.len() <= 5
    })
}

pub fn key_label(key: &str) -> String {
    if key != "+" && key.contains('+') {
        return key
            .split('+')
            .map(key_label)
            .collect::<Vec<_>>()
            .join(" + ");
    }
    match key {
        "up" => "↑",
        "down" => "↓",
        "left" => "←",
        "right" => "→",
        "space" => "Space",
        "enter" => "Return",
        "backspace" => "⌫",
        "tab" => "Tab",
        "cmd" => {
            if cfg!(target_os = "windows") {
                "Win"
            } else if cfg!(target_os = "linux") {
                "Super"
            } else {
                "⌘"
            }
        }
        "ctrl" => {
            if cfg!(target_os = "windows") {
                "Ctrl"
            } else {
                "⌃"
            }
        }
        "alt" => {
            if cfg!(target_os = "windows") {
                "Alt"
            } else {
                "⌥"
            }
        }
        "shift" => {
            if cfg!(target_os = "windows") {
                "Shift"
            } else {
                "⇧"
            }
        }
        "fn" => "fn",
        "home" => "↖",
        "end" => "↘",
        "delete" => "⌦",
        "pageup" => "⇞",
        "pagedown" => "⇟",
        "insert" => "Ins",
        "numpad-add" => "+",
        "numpad-subtract" => "-",
        "numpad-divide" => "÷",
        "numpad-multiply" => "×",
        "numpad-clear" => "⌧",
        "numpad-decimal" => ".",
        "numpad-equal" => "=",
        n if n.starts_with("numpad-") => &n[7..],
        "" => crate::i18n::tr("未绑定"),
        other => return other.to_uppercase(),
    }
    .into()
}
pub const MODIFIERS: [&str; 5] = ["cmd", "shift", "alt", "ctrl", "fn"];

pub fn trigger_modifier(key: &str) -> Option<&'static str> {
    match key {
        "left-command" | "right-command" => Some("cmd"),
        "left-shift" | "right-shift" => Some("shift"),
        "left-alt" | "right-alt" => Some("alt"),
        "left-control" | "right-control" => Some("ctrl"),
        "fn" => Some("fn"),
        _ => None,
    }
}

// Left + right of the same modifier always means two physical keys, even
// when a single Shift or Alt may be pressed on either side.
pub fn trigger_side_matters(trigger: &str, key: &str, sides: bool) -> bool {
    sides
        || trigger
            .split('+')
            .any(|other| other != key && trigger_modifier(other) == trigger_modifier(key))
}

pub fn valid_key(key: &str) -> bool {
    MODIFIERS.contains(&key)
        || matches!(
            key,
            "up" | "down"
                | "left"
                | "right"
                | "space"
                | "enter"
                | "tab"
                | "backspace"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
                | "delete"
                | "insert"
                | "numpad-decimal"
                | "numpad-add"
                | "numpad-subtract"
                | "numpad-multiply"
                | "numpad-divide"
                | "numpad-clear"
                | "numpad-equal"
        )
        || key
            .strip_prefix('f')
            .is_some_and(|n| !n.starts_with('0') && matches!(n.parse::<u8>(), Ok(1..=20)))
        || key
            .strip_prefix("numpad-")
            .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        || (key.len() == 1
            && (key.as_bytes()[0].is_ascii_lowercase()
                || key.as_bytes()[0].is_ascii_digit()
                || r#"`-=[]\;',./"#.contains(key)))
}

pub const KEYBIND_LIMIT: usize = 6;

/// A binding remembers its display order. Physical keys may arrive in any
/// order, so validation and reassignment compare the unordered combination.
pub fn chord_identity(key: &str) -> Option<Vec<&str>> {
    binding_identity(key, false)
}

fn binding_identity(key: &str, bypass: bool) -> Option<Vec<&str>> {
    // Detaching can add up to five trigger modifiers to a six-key recording.
    let mut keys = key
        .split('+')
        .take(KEYBIND_LIMIT + MODIFIERS.len() + 1)
        .collect::<Vec<_>>();
    if keys
        .iter()
        .filter(|k| !bypass || !MODIFIERS.contains(k))
        .count()
        > KEYBIND_LIMIT
        || !keys.iter().all(|k| valid_key(k))
    {
        return None;
    }
    keys.sort_unstable();
    (!keys.windows(2).any(|pair| pair[0] == pair[1])).then_some(keys)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Binding {
    pub key: String,
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle: Option<Vec<Action>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        alias = "bypassTriggerKey",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub bypass_trigger_key: bool,
    /// Constrain a detached Cmd (Windows logo) modifier to its left key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left_command: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<crate::custom::ActionSettings>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cycle_settings: Vec<Option<crate::custom::ActionSettings>>,
}

impl Default for Binding {
    fn default() -> Self {
        Self {
            key: String::new(),
            action: Action::NoAction,
            cycle: None,
            name: None,
            bypass_trigger_key: false,
            left_command: false,
            settings: None,
            cycle_settings: Vec::new(),
        }
    }
}

impl Binding {
    fn window_shortcuts() -> impl Iterator<Item = Self> {
        [
            ("-", Action::Prev),
            ("=", Action::Next),
            ("\\", Action::Initial),
        ]
        .into_iter()
        .map(|(key, action)| Self {
            key: key.into(),
            action,
            ..Self::default()
        })
    }

    // The main keyboard's + shares the = key. Keep the physical key for
    // matching and serialization because + separates components of a chord.
    pub fn key_legend<'a>(&self, key: &'a str) -> &'a str {
        if self.action == Action::Next && key == "=" {
            "+"
        } else {
            key
        }
    }

    pub fn settings_at(&self, index: usize) -> Option<&crate::custom::ActionSettings> {
        if self.cycle.is_some() {
            self.cycle_settings.get(index)?.as_ref()
        } else {
            self.settings.as_ref()
        }
    }

    /// Keep a detached shortcut unchanged when the global trigger changes.
    pub fn effective_keys<'a>(&'a self, trigger: &str) -> Vec<&'a str> {
        let mut keys: Vec<_> = self.key.split('+').filter(|k| !k.is_empty()).collect();
        if !self.bypass_trigger_key {
            for modifier in trigger.split('+').filter_map(trigger_modifier) {
                keys.push(modifier);
            }
        }
        keys.sort_unstable();
        keys.dedup();
        keys
    }
    pub fn toggle_link(&mut self, trigger: &str) {
        let mut keys = self.effective_keys(trigger);
        if self.bypass_trigger_key {
            keys.retain(|key| {
                !trigger
                    .split('+')
                    .filter_map(trigger_modifier)
                    .any(|k| k == *key)
            });
        }
        self.key = keys.join("+");
        self.bypass_trigger_key = !self.bypass_trigger_key;
        self.left_command = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GestureKind {
    Radial,
    Up,
    Down,
    Left,
    Right,
    Pinch,
    Spread,
}

impl GestureKind {
    pub const ALL: [Self; 7] = [
        Self::Radial,
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::Pinch,
        Self::Spread,
    ];
    pub fn label(self) -> &'static str {
        crate::i18n::tr(match self {
            Self::Radial => "滑动或缩放",
            Self::Up => "向上滑动",
            Self::Down => "向下滑动",
            Self::Left => "向左滑动",
            Self::Right => "向右滑动",
            Self::Pinch => "捏合",
            Self::Spread => "张开",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GestureBinding {
    pub fingers: u8,
    pub kind: GestureKind,
    pub action: Action,
    pub anywhere: bool,
}
impl Default for GestureBinding {
    fn default() -> Self {
        Self {
            fingers: 2,
            kind: GestureKind::Radial,
            action: Action::NoAction,
            anywhere: false,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub profile_version: u32,
    pub double_click: bool,
    pub middle_click: bool,
    pub middle_delay: bool,
    pub enable_gestures: bool,
    pub ignore_fullscreen: bool,
    pub window_snapping: bool,
    pub restore_on_drag: bool,
    pub hide_no_selection: bool,
    pub lock_center: bool,
    pub move_cursor: bool,
    pub animate_resizes: bool,
    pub cycle_restart: bool,
    pub hide_menu_bar_icon: bool,
    #[serde(skip_serializing_if = "crate::i18n::Language::is_system")]
    pub language: crate::i18n::Language,
    pub use_system_window_manager: bool,
    // Round-trip legacy Loop preferences. Xoop only links to stable releases.
    pub include_development_versions: bool,
    pub automatically_update: bool,
    pub external_bar: u32,
    pub custom_colors: [Option<u32>; 2],
    pub show_dock: bool,
    pub custom_radial: bool,
    pub enable_padding: bool,
    pub blur: bool,
    pub wallpaper_accent: bool,
    pub launch_at_login: bool,
    pub tools: crate::desktop::ToolsConfig,
    // Keep the variable-length address out of the Copy tools snapshot.
    pub ping_host: String,
    pub side_dependent: bool,
    pub focus_on_resize: bool,
    pub haptic_feedback: bool,
    pub inspector: bool,
    pub notify_unlock: bool,
    pub match_corner: bool,
    pub system_accent: bool,
    pub respect_stage_manager: bool,
    pub suppress_mission_control: bool,
    pub animate_stash: bool,
    pub shift_focus_stashed: bool,
    pub titlebar_height: u32,
    pub snap_threshold: u32,
    pub stash_padding: u32,
    pub trigger_timeout: u32,
    pub times_looped: u32,
    pub stage_strip: u32,
    pub icon: usize,
    pub gradient_color: usize,
    pub animation: usize,
    pub background_style: usize,
    pub screen_order: usize,
    pub excluded_apps: Vec<String>,
    pub gestures: Vec<GestureBinding>,
    pub custom_frame: [u32; 4],
    pub custom_cycle: Vec<Action>,

    pub enabled: bool,
    pub trigger: String,
    pub delay: u32,
    pub under_pointer: bool,
    pub pointer_screen: bool,
    pub pointer_control: bool,
    pub reverse: bool,
    pub gap: u32,
    pub step: f64,
    pub radial: bool,
    pub radius: u32,
    pub thickness: u32,
    pub preview: bool,
    pub inset: u32,
    pub corner: f64,
    pub border: u32,
    pub opacity: u32,
    pub accent: usize,
    pub gradient: bool,
    pub dark: bool,
    pub cycles: Vec<Vec<Action>>,
    pub outer_padding: Option<[u32; 4]>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub screen_shortcuts_added: bool,
    pub bindings: Vec<Binding>,
}
impl Default for Config {
    fn default() -> Self {
        use Action::*;
        Self {
            profile_version: PROFILE_VERSION,
            double_click: false,
            middle_click: false,
            middle_delay: false,
            enable_gestures: false,
            ignore_fullscreen: false,
            window_snapping: false,
            restore_on_drag: false,
            hide_no_selection: false,
            lock_center: false,
            move_cursor: false,
            animate_resizes: false,
            cycle_restart: false,
            hide_menu_bar_icon: false,
            language: crate::i18n::Language::System,
            use_system_window_manager: false,
            include_development_versions: false,
            automatically_update: false,
            external_bar: 0,
            custom_colors: [Some(0xffffff), Some(0)],
            show_dock: false,
            custom_radial: false,
            enable_padding: false,
            blur: true,
            wallpaper_accent: false,
            launch_at_login: false,
            tools: Default::default(),
            ping_host: crate::desktop::DEFAULT_PING_HOST.to_owned(),
            side_dependent: true,
            focus_on_resize: true,
            haptic_feedback: true,
            inspector: true,
            notify_unlock: false,
            match_corner: true,
            system_accent: true,
            respect_stage_manager: true,
            suppress_mission_control: true,
            animate_stash: true,
            shift_focus_stashed: true,
            titlebar_height: 50,
            snap_threshold: 2,
            stash_padding: 20,
            trigger_timeout: 0,
            times_looped: 0,
            stage_strip: 150,
            icon: 0,
            gradient_color: 1,
            animation: 1,
            background_style: 1,
            screen_order: 0,
            excluded_apps: vec![],
            gestures: vec![GestureBinding::default()],
            custom_frame: [10, 10, 80, 80],
            custom_cycle: vec![Left, Right, Maximize],
            enabled: true,
            trigger: "left-shift+left-command".into(),
            delay: 0,
            under_pointer: true,
            pointer_screen: true,
            pointer_control: true,
            reverse: true,
            gap: 0,
            step: 20.,
            radial: true,
            radius: 50,
            thickness: 10,
            preview: true,
            inset: 10,
            corner: 10.42413330078125,
            border: 0,
            opacity: 0,
            accent: 0,
            gradient: true,
            dark: true,
            cycles: CYCLES.map(|a| a.to_vec()).to_vec(),
            outer_padding: None,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            screen_shortcuts_added: true,
            bindings: [
                ("enter", Maximize, None),
                ("space", Center, None),
                ("up", Top, Some(0)),
                ("down", Bottom, Some(4)),
                ("right", Right, Some(2)),
                ("left", Left, Some(6)),
                ("left+up", NW, None),
                ("right+up", NE, None),
                ("right+down", SE, None),
                ("left+down", SW, None),
            ]
            .into_iter()
            .map(|(key, action, slot)| Binding {
                key: key.into(),
                action,
                name: None,
                cycle: slot.map(|i: usize| CYCLES[i].to_vec()),
                ..Default::default()
            })
            .chain(Binding::window_shortcuts())
            .collect(),
        }
    }
}

impl Config {
    pub fn restored_capture_defaults(&self) -> Self {
        // The taskbar and speed meter share ToolsConfig with the capture pages.
        Self {
            tools: crate::desktop::ToolsConfig {
                taskbar: self.tools.taskbar,
                show_speed: self.tools.show_speed,
                bar: self.tools.bar,
                ..Default::default()
            },
            ..self.clone()
        }
    }

    /// Keep earned progress and system-managed state when resetting preferences.
    pub fn restored_defaults(&self) -> Self {
        Self {
            times_looped: self.times_looped,
            launch_at_login: self.launch_at_login,
            dark: self.dark,
            ..Self::default()
        }
    }

    pub fn path() -> Result<PathBuf> {
        let exe = std::env::current_exe()?;
        #[cfg(unix)]
        if system_location(&exe) {
            return installed_profile();
        }
        let dir = exe.parent().context("缺少程序目录")?;
        let root = dir
            .ancestors()
            .find(|p| p.join("Cargo.toml").is_file() && p.join("src/main.rs").is_file())
            .or_else(|| {
                dir.ancestors()
                    .find(|p| p.extension().is_some_and(|e| e == "app"))
                    .and_then(|p| p.parent())
            })
            .unwrap_or(dir);
        Ok(root.join(".loop-data/settings.json"))
    }
    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        Self::from_profile(&text).with_context(|| {
            crate::i18n::tr("设置文件格式错误 {}").replace("{}", &path.to_string_lossy())
        })
    }

    fn from_profile(text: &str) -> Result<Self> {
        let mut raw: serde_json::Value = serde_json::from_str(text)?;
        let saved_icon = raw.get("icon").and_then(serde_json::Value::as_u64);
        // Recover stale or malformed icon data without discarding unrelated preferences.
        for key in ["times_looped", "icon"] {
            if let Some(value) = raw.get_mut(key)
                && value.as_u64().is_none_or(|n| n > u32::MAX as u64)
            {
                *value = 0.into();
            }
        }
        if let Some(host) = raw.get_mut("ping_host") {
            *host = host
                .as_str()
                .and_then(crate::desktop::normalize_ping_host)
                .unwrap_or_else(|| crate::desktop::DEFAULT_PING_HOST.to_owned())
                .into();
        }
        let mut cfg = Self::deserialize(&raw)?;
        // Older profiles only had find_elements. Preserve manual selection
        // when that switch was off, and let an explicit parent switch win.
        if raw["tools"].get("find_window").is_none() {
            cfg.tools.find_window = cfg.tools.find_elements;
        }
        cfg.tools.find_elements &= cfg.tools.find_window;
        // Upgrade existing profiles once. An existing assignment wins, and a
        // shortcut the user later removes must stay removed on the next launch.
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if raw.get("screen_shortcuts_added").is_none() {
            for binding in Binding::window_shortcuts() {
                if !cfg.bindings.iter().any(|b| b.action == binding.action)
                    && cfg.conflict_for(usize::MAX, &binding).is_none()
                {
                    cfg.bindings.push(binding);
                }
            }
        }
        // Only 0.0.3 and 0.0.4 interchanged White and Classic. Profiles
        // without a version already use the original Loop order.
        if cfg.profile_version == 1 {
            cfg.icon = match saved_icon {
                Some(0) if cfg.icon_unlocked(5) => 5,
                Some(5) => 0,
                _ => cfg.icon,
            };
        }
        // Windows releases before 0.0.3 saved the old off-by-default value.
        // Apply the new default once, even if an intermediate upgrade copied
        // that preference. A later explicit opt-out must survive every load.
        #[cfg(target_os = "windows")]
        if cfg.profile_version < 3 || raw.get("profile_version").is_none() {
            cfg.under_pointer = true;
        }
        cfg.profile_version = cfg.profile_version.max(PROFILE_VERSION);
        if !cfg.icon_unlocked(cfg.icon) {
            cfg.icon = 0;
        }
        // Legacy profiles predate the separate enable switches.
        if raw.get("custom_radial").is_none() && raw.get("cycles").is_some() {
            cfg.custom_radial = cfg.cycles != CYCLES;
        }
        if raw.get("enable_padding").is_none() {
            cfg.enable_padding = cfg.gap != 0;
        }
        if raw.get("system_accent").is_none() {
            cfg.system_accent = cfg.accent == 0 && !cfg.wallpaper_accent;
        }
        if raw.get("gradient_color").is_none() {
            cfg.gradient_color = cfg.accent.wrapping_add(1) % COLORS.len();
        }
        if raw.get("background_style").is_none() {
            cfg.background_style = usize::from(cfg.opacity != 10 || cfg.blur);
        }
        if raw.get("match_corner").is_none() && raw.get("corner").is_some() {
            cfg.match_corner = cfg.corner == 10.;
        }
        cfg.validate()?;
        Ok(cfg)
    }
    pub fn icon_unlocked(&self, index: usize) -> bool {
        ICON_UNLOCKS
            .get(index)
            .is_some_and(|&n| self.times_looped >= n)
    }

    pub fn select_icon(&mut self, index: usize) -> bool {
        if !self.icon_unlocked(index) {
            return false;
        }
        self.icon = index;
        true
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(valid_trigger(&self.trigger), "当前系统不支持此触发键");
        ensure!(
            self.accent < COLORS.len()
                && self.radius <= 50
                && (1..=38).contains(&self.thickness)
                && self.inset <= 50
                && self.border <= 20
                && (0.0..=50.).contains(&self.corner)
                && self.external_bar <= 256
                && self.custom_colors.iter().flatten().all(|n| *n <= 0xffffff)
                && self.opacity <= 100
                && self.gap <= 256
                && (0.0..=200.).contains(&self.step)
                && self.delay <= 2000,
            "设置数值超出范围"
        );
        ensure!(
            (2..=33).contains(&self.cycles.len()) && self.cycles.iter().all(|c| !c.is_empty()),
            "轮盘每个方向至少需要一个操作"
        );
        ensure!(
            self.outer_padding
                .is_none_or(|p| p.iter().all(|&n| n <= 256))
                && self.gradient_color < COLORS.len()
                && self.icon_unlocked(self.icon)
                && self.screen_order < 2
                && self.animation < 5
                && self.background_style < 2
                && self.stash_padding <= 200
                && self.titlebar_height <= 500
                && self.snap_threshold <= 200
                && self.stage_strip <= 1000,
            "配置值超出范围"
        );
        ensure!(
            self.gestures.iter().all(|b| (2..=5).contains(&b.fingers)),
            "手势支持两到五指"
        );
        ensure!(
            !self.custom_cycle.is_empty() && !self.custom_cycle.contains(&Action::Cycle),
            "循环必须包含至少一个操作且不能引用自身"
        );
        ensure!(
            self.custom_frame.iter().all(|&n| n <= 100)
                && self.custom_frame[2] > 0
                && self.custom_frame[3] > 0,
            "无效的自定义窗口比例"
        );
        ensure!(
            self.excluded_apps.iter().all(|s| !s.trim().is_empty()),
            "应用标识不能为空"
        );
        let mut keys = std::collections::HashSet::new();
        for b in &self.bindings {
            ensure!(
                !b.left_command || (b.bypass_trigger_key && b.key.split('+').any(|k| k == "cmd")),
                "左侧 Command 或 Win 限定需要包含该键的独立快捷键"
            );
            ensure!(
                b.settings
                    .iter()
                    .chain(b.cycle_settings.iter().flatten())
                    .all(|v| v.valid()),
                "自定义动作参数无效"
            );
            ensure!(
                b.cycle
                    .as_ref()
                    .is_none_or(|actions| { !actions.contains(&Action::Cycle) }),
                "快捷键循环不能引用自身"
            );
            ensure!(
                b.key.is_empty()
                    || binding_identity(&b.key, b.bypass_trigger_key)
                        .is_some_and(|k| keys.insert((b.bypass_trigger_key, k))),
                crate::i18n::tr("无效或重复的快捷键 {}").replace("{}", &b.key)
            );
        }
        Ok(())
    }
    pub fn save(&self) -> Result<()> {
        self.validate()?;
        let path = Self::path()?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
    pub fn trigger_name(&self) -> String {
        if self.trigger.is_empty() {
            return "无".into();
        }
        self.trigger
            .split('+')
            .filter_map(|name| TRIGGERS.iter().find(|t| t.0 == name))
            .map(|&(key, label)| {
                if trigger_side_matters(&self.trigger, key, self.side_dependent) {
                    label
                } else {
                    label
                        .strip_prefix("左 ")
                        .or_else(|| label.strip_prefix("右 "))
                        .unwrap_or(label)
                }
            })
            .collect::<Vec<_>>()
            .join(" + ")
    }
    pub fn slot_count(&self) -> usize {
        if self.custom_radial {
            self.cycles.len()
        } else {
            CYCLES.len()
        }
    }
    pub fn direction(&self, i: usize) -> String {
        let n = self.slot_count() - 1;
        if i >= n {
            "◎".into()
        } else if (i * 8).is_multiple_of(n) {
            DIRECTIONS[i * 8 / n].into()
        } else {
            format!("{:.0}°", 360. * i as f32 / n as f32)
        }
    }
    pub fn hit(&self, dx: f32, dy: f32) -> Option<usize> {
        let n = self.slot_count() - 1;
        if n == 8 {
            return crate::layout::sector(dx, dy, self.thickness as f32);
        }
        let r = dx.hypot(dy);
        if r <= 10. {
            None
        } else if r <= 50. - self.thickness as f32 {
            Some(n)
        } else {
            Some(crate::layout::angle_slot(dx, dy, n, false))
        }
    }
    pub fn native_layout(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.use_system_window_manager
            && crate::platform::system_window_manager_available();
        #[cfg(not(target_os = "macos"))]
        false
    }
    pub fn padded_work(&self, r: Rect) -> Rect {
        if self.native_layout() {
            return r;
        }
        // Action::frame applies the inter-window gap uniformly. Compensate
        // the outer edges so adjacent windows keep the requested gap.
        if !self.enable_padding || (self.outer_padding.is_none() && self.external_bar == 0) {
            return r;
        }
        let pads = self.outer_padding.unwrap_or([self.gap; 4]);
        let [top, right, bottom, left] = pads.map(|v| v as f32);
        let gap = self.padding();
        let limit = |a: f32, size: f32| a.min(((size - 1.) / 2.).max(0.)) - gap;
        let (l, rgt, t, b) = (
            limit(left, r.w),
            limit(right, r.w),
            limit(top + self.external_bar as f32, r.h),
            limit(bottom, r.h),
        );
        Rect::new(r.x + l, r.y + t, r.w - l - rgt, r.h - t - b)
    }
    pub fn cycle(&self, slot: usize) -> &[Action] {
        if self.custom_radial {
            match self.cycles.get(slot).map(Vec::as_slice) {
                Some([Action::Cycle]) => &self.custom_cycle,
                Some(cycle) => cycle,
                None => &[Action::NoAction],
            }
        } else {
            CYCLES.get(slot).copied().unwrap_or(&[Action::NoAction])
        }
    }
    pub fn excluded(&self, app: &str) -> bool {
        self.excluded_apps
            .iter()
            .any(|id| id.trim().eq_ignore_ascii_case(app.trim()))
    }
    pub fn conflict(&self, index: usize) -> bool {
        self.gesture_conflict(Some(index), self.gestures[index])
    }
    pub fn gesture_conflict(&self, editing: Option<usize>, binding: GestureBinding) -> bool {
        self.gestures.iter().enumerate().any(|(i, b)| {
            Some(i) != editing && binding.fingers == b.fingers && binding.kind == b.kind
        })
    }
    pub fn active_gestures(
        &self,
        fingers: u8,
        titlebar: bool,
    ) -> impl Iterator<Item = &GestureBinding> {
        self.gestures
            .iter()
            .enumerate()
            .filter(move |(i, b)| {
                self.enable_gestures
                    && b.fingers == fingers
                    && (titlebar || (fingers > 2 && b.anywhere))
                    && !self.conflict(*i)
            })
            .map(|(_, b)| b)
    }
    pub fn gesture_allowed(&self, fingers: u8, titlebar: bool) -> bool {
        self.active_gestures(fingers, titlebar).next().is_some()
    }
    pub fn gradient_rgb(&self) -> u32 {
        #[cfg(target_os = "macos")]
        if self.wallpaper_accent
            && let Some((_, end)) = crate::wallpaper::colors()
        {
            return end;
        }
        if !self.wallpaper_accent
            && !self.system_accent
            && let Some(rgb) = self.custom_colors[1]
        {
            return rgb;
        }
        COLORS[self.gradient_color]
    }
    pub fn accent_rgb(&self) -> u32 {
        #[cfg(target_os = "macos")]
        if self.wallpaper_accent
            && let Some((start, _)) = crate::wallpaper::colors()
        {
            return start;
        }
        #[cfg(target_os = "macos")]
        if self.system_accent && objc2::MainThreadMarker::new().is_some() {
            use objc2_app_kit::{NSColor, NSColorSpace};
            if let Some(c) =
                NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
            {
                let rgb = |v: f64| (v.clamp(0., 1.) * 255.).round() as u32;
                return rgb(c.redComponent()) << 16
                    | rgb(c.greenComponent()) << 8
                    | rgb(c.blueComponent());
            }
        }
        if !self.wallpaper_accent
            && !self.system_accent
            && let Some(rgb) = self.custom_colors[0]
        {
            return rgb;
        }
        COLORS[self.accent]
    }
    pub fn padding(&self) -> f32 {
        #[cfg(target_os = "macos")]
        if self.native_layout() {
            return crate::platform::system_window_padding();
        }
        if self.enable_padding {
            self.gap as f32
        } else {
            0.
        }
    }
    pub fn binding_for(&self, keys: &[String]) -> Option<&Binding> {
        self.bindings.iter().find(|binding| {
            !binding.key.is_empty()
                && binding.key.split('+').count() == keys.len()
                && binding
                    .key
                    .split('+')
                    .all(|k| keys.iter().any(|key| key == k))
        })
    }

    #[cfg(any(test, not(target_os = "macos")))]
    pub fn keys(&self) -> Vec<String> {
        // OS monitors register individual key codes, including components
        // whose only assignment is in a chord.
        let mut seen = std::collections::HashSet::new();
        self.bindings
            .iter()
            .flat_map(|b| b.key.split('+'))
            .filter(|k| !k.is_empty() && seen.insert(*k))
            .map(str::to_owned)
            .chain(["escape".into()])
            .collect()
    }
    pub fn conflict_for(&self, index: usize, candidate: &Binding) -> Option<&Binding> {
        if candidate.key.is_empty() {
            return None;
        }
        let keys = candidate.effective_keys(&self.trigger);
        self.bindings
            .iter()
            .enumerate()
            .find(|(i, b)| {
                *i != index && !b.key.is_empty() && b.effective_keys(&self.trigger) == keys
            })
            .map(|(_, b)| b)
    }
    #[cfg(test)]
    pub fn bind(&mut self, index: usize, key: String) {
        let bypass = self.bindings[index].bypass_trigger_key;
        if let Some(keys) = binding_identity(&key, bypass) {
            for b in &mut self.bindings {
                if b.bypass_trigger_key == bypass
                    && binding_identity(&b.key, bypass).as_ref() == Some(&keys)
                {
                    b.key.clear();
                    b.left_command = false;
                }
            }
        }
        self.bindings[index].key = key;
        self.bindings[index].left_command = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn package_paths_are_distinct_from_portable_installations() {
        use std::path::Path;
        assert_eq!(
            system_location(Path::new("/usr/bin/xoop")),
            cfg!(target_os = "linux")
        );
        assert_eq!(
            system_location(Path::new("/Applications/Xoop.app/Contents/MacOS/Xoop")),
            cfg!(target_os = "macos")
        );
        assert!(!system_location(Path::new("/home/test/bin/xoop")));
        assert!(!system_location(Path::new(
            "/home/test/Xoop.app/Contents/MacOS/Xoop"
        )));
    }

    #[test]
    fn window_lookup_migrates_the_old_switch_and_normalizes_disabled_children() {
        for (tools, window, elements) in [
            (r#"{}"#, true, true),
            (r#"{"find_elements":false}"#, false, false),
            (r#"{"find_elements":true}"#, true, true),
            (
                r#"{"find_window":false,"find_elements":true}"#,
                false,
                false,
            ),
            (r#"{"find_window":true,"find_elements":false}"#, true, false),
        ] {
            let cfg = Config::from_profile(&format!(r#"{{"tools":{tools}}}"#)).unwrap();
            assert_eq!(
                (cfg.tools.find_window, cfg.tools.find_elements),
                (window, elements)
            );
            let saved = serde_json::to_string(&cfg).unwrap();
            assert_eq!(Config::from_profile(&saved).unwrap().tools, cfg.tools);
        }
    }

    #[test]
    fn ping_host_migrates_saves_and_resets_independently_of_the_switch() {
        use crate::desktop::DEFAULT_PING_HOST;

        let legacy = Config::from_profile(r#"{"tools":{"show_speed":true}}"#).unwrap();
        assert!(legacy.tools.show_speed);
        assert_eq!(legacy.ping_host, "223.5.5.5");
        let saved = Config::from_profile(r#"{"ping_host":"qq.com"}"#).unwrap();
        assert_eq!(saved.ping_host, "qq.com");
        let mut cfg = legacy;
        cfg.ping_host = "192.168.1.1".into();
        let reloaded = Config::from_profile(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(reloaded.ping_host, "192.168.1.1");
        assert!(reloaded.tools.show_speed);
        assert_eq!(reloaded.restored_defaults().ping_host, DEFAULT_PING_HOST);
        let invalid =
            Config::from_profile(r#"{"ping_host":"bad address","tools":{"show_speed":true}}"#)
                .unwrap();
        assert_eq!(invalid.ping_host, DEFAULT_PING_HOST);
        assert!(invalid.tools.show_speed);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn legacy_profiles_gain_only_unassigned_window_shortcuts_once() {
        let old = serde_json::json!({
            "bindings": [
                {"key":"right","action":"right-half"},
                {"key":"-","action":"center"},
                {"key":"ctrl+left+cmd","action":"previous-screen","bypass_trigger_key":true},
                {"key":"\\","action":"maximize"}
            ],
            "times_looped": 57
        });
        let mut cfg = Config::from_profile(&old.to_string()).unwrap();
        assert_eq!(cfg.times_looped, 57);
        assert_eq!(cfg.bindings.len(), 5);
        assert_eq!(cfg.bindings[0].action, Action::Right);
        assert_eq!(cfg.bindings[1].action, Action::Center);
        assert_eq!(cfg.bindings[2].key, "ctrl+left+cmd");
        assert!(cfg.bindings[2].bypass_trigger_key);
        assert_eq!(cfg.bindings[3].action, Action::Maximize);
        let b = cfg.bindings.pop().unwrap();
        assert_eq!(b.action, Action::Next);
        assert!(!b.bypass_trigger_key && !b.left_command);
        assert_eq!(b.effective_keys("left-alt"), ["=", "alt"]);
        let saved = serde_json::to_string(&cfg).unwrap();
        assert_eq!(Config::from_profile(&saved).unwrap().bindings, cfg.bindings);
    }

    #[test]
    fn classic_is_the_only_initial_icon_and_unlocks_require_completed_loops() {
        let mut cfg = Config::default();
        assert_eq!((cfg.icon, cfg.times_looped), (0, 0));
        assert!(!cfg.notify_unlock);
        assert!(cfg.icon_unlocked(0));
        for (index, &threshold) in ICON_UNLOCKS.iter().enumerate().skip(1) {
            assert!(!cfg.icon_unlocked(index));
            cfg.times_looped = threshold - 1;
            assert!(!cfg.select_icon(index));
            assert_eq!(cfg.icon, index - 1);
            cfg.times_looped += 1;
            assert!(cfg.icon_unlocked(index));
            assert_eq!(cfg.icon, index - 1);
            assert!(cfg.select_icon(index));
            cfg.validate().unwrap();
        }
        assert!(!cfg.select_icon(ICON_UNLOCKS.len()));
        assert!(cfg.select_icon(0));
    }

    #[test]
    fn invalid_or_locked_profile_icons_fall_back_without_resetting_preferences() {
        for text in [
            r#"{"icon":5,"show_dock":true}"#,
            r#"{"icon":5,"times_looped":399,"show_dock":true}"#,
            r#"{"icon":13,"times_looped":6000,"show_dock":true}"#,
            r#"{"icon":-1,"show_dock":true}"#,
            r#"{"icon":5,"times_looped":-1,"show_dock":true}"#,
        ] {
            let cfg = Config::from_profile(text).unwrap();
            assert_eq!(cfg.icon, 0);
            assert!(cfg.show_dock);
        }
        let mut cfg = Config::from_profile(r#"{"icon":5,"times_looped":400}"#).unwrap();
        assert_eq!((cfg.icon, cfg.times_looped), (5, 400));
        assert!(cfg.select_icon(5));
        assert_eq!(
            Config::from_profile(&serde_json::to_string(&cfg).unwrap()).unwrap(),
            cfg
        );
        cfg.times_looped = 399;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn icon_order_migrates_once_without_resetting_progress_or_shortcuts() {
        for (text, icon, count) in [
            (r#"{"icon":0,"times_looped":410}"#, 0, 410),
            (r#"{"icon":5,"times_looped":410}"#, 5, 410),
            (
                r#"{"profile_version":1,"icon":0,"times_looped":399}"#,
                0,
                399,
            ),
            (
                r#"{"profile_version":1,"icon":0,"times_looped":400}"#,
                5,
                400,
            ),
            (
                r#"{"profile_version":1,"icon":5,"times_looped":402}"#,
                0,
                402,
            ),
            (
                r#"{"profile_version":1,"icon":3,"times_looped":101}"#,
                3,
                101,
            ),
            (
                r#"{"profile_version":1,"icon":-1,"times_looped":500}"#,
                0,
                500,
            ),
            (r#"{"profile_version":1,"times_looped":500}"#, 0, 500),
        ] {
            let mut raw: serde_json::Value = serde_json::from_str(text).unwrap();
            raw["trigger"] = "right-control".into();
            let cfg = Config::from_profile(&raw.to_string()).unwrap();
            assert_eq!(cfg.profile_version, PROFILE_VERSION);
            assert_eq!((cfg.icon, cfg.times_looped), (icon, count), "{text}");
            assert_eq!(cfg.trigger, "right-control");
            let saved = serde_json::to_string(&cfg).unwrap();
            assert_eq!(Config::from_profile(&saved).unwrap(), cfg);
        }
    }

    #[test]
    fn legacy_binding_serde_keeps_shortcut_files_compatible() {
        let json = r#"{"key":"space","action":"maximize"}"#;
        let mut b: Binding = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&b).unwrap(), json);
        b.toggle_link("right-command+left-alt");
        assert_eq!(b.effective_keys("fn"), ["alt", "cmd", "space"]);
        b.toggle_link("left-alt+left-command");
        assert_eq!(serde_json::to_string(&b).unwrap(), json);
    }

    #[test]
    fn conflict_uses_the_effective_combo_after_trigger_changes() {
        let mut cfg = Config {
            trigger: "left-control".into(),
            ..Default::default()
        };
        let mut independent = Binding {
            action: Action::Undo,
            key: "enter+ctrl".into(),
            bypass_trigger_key: true,
            ..Default::default()
        };
        assert_eq!(
            cfg.conflict_for(1, &independent).unwrap().action,
            Action::Maximize
        );
        cfg.trigger = "right-alt".into();
        assert!(cfg.conflict_for(1, &independent).is_none());
        independent.toggle_link(&cfg.trigger);
        assert_eq!(
            independent.effective_keys("right-alt"),
            ["alt", "ctrl", "enter"]
        );
        assert!(cfg.conflict_for(1, &independent).is_none());
        assert_eq!(cfg.conflict_for(0, &cfg.bindings[0]), None);
    }

    #[test]
    fn every_recordable_key_can_be_saved() {
        for key in [
            "f1",
            "f20",
            "numpad-9",
            "numpad-add",
            "ctrl+;",
            "cmd+shift+=",
            "alt+/",
            "fn+left",
            "home",
            "pageup",
            "delete",
        ] {
            assert!(chord_identity(key).is_some(), "{key}");
        }
        for key in [
            "f0",
            "f21",
            "f04",
            "f-9",
            "numpad-10",
            "alt+alt",
            "esc",
            "q+",
            "a+b+c+d+e+f+g",
        ] {
            assert!(chord_identity(key).is_none(), "{key}");
        }
        #[cfg(target_os = "macos")]
        for n in 0..128 {
            if let Some(name) = crate::platform::key_name(n)
                && name != "escape"
            {
                assert!(valid_key(name), "{name}");
            }
        }
    }

    #[test]
    fn custom_settings_stay_with_their_own_cycle_step() {
        use crate::custom::ActionSettings;
        let mut cfg = Config::default();
        let b = &mut cfg.bindings[0];
        b.cycle = Some(vec![Action::Custom, Action::Stash, Action::Custom]);
        b.cycle_settings = vec![
            Some(ActionSettings::default()),
            Some(ActionSettings::stash()),
            Some(ActionSettings {
                width: 37.,
                ..Default::default()
            }),
        ];
        let saved = serde_json::to_string(&cfg).unwrap();
        let loaded: Config = serde_json::from_str(&saved).unwrap();
        loaded.validate().unwrap();
        assert_eq!(loaded.bindings[0].settings_at(0).unwrap().width, 80.);
        assert_eq!(loaded.bindings[0].settings_at(1).unwrap().anchor, 0);
        assert_eq!(loaded.bindings[0].settings_at(2).unwrap().width, 37.);
        cfg.bindings[0].cycle_settings[2].as_mut().unwrap().unit = 5;
        assert!(cfg.validate().is_err());
    }
    #[test]
    fn dynamic_ring_and_per_edge_padding() {
        let mut c = Config {
            custom_radial: true,
            enable_padding: true,
            gap: 12,
            outer_padding: Some([10, 14, 16, 20]),
            ..Default::default()
        };
        c.cycles = vec![
            vec![Action::Top],
            vec![Action::Right],
            vec![Action::Bottom],
            vec![Action::Left],
            vec![Action::Maximize],
        ];
        assert_eq!(c.hit(17., 0.), Some(4));
        assert_eq!(c.hit(80., 0.), Some(1));
        assert_eq!(c.direction(3), "←");
        let work = c.padded_work(Rect::new(0., 0., 1000., 800.));
        let frame = |a: Action| a.frame(work, work, c.padding(), 20.);
        assert_eq!(frame(Action::Maximize), Rect::new(20., 10., 966., 774.));
        let l = frame(Action::Left);
        assert_eq!(frame(Action::Right).x - (l.x + l.w), 12.);
        assert!(c.validate().is_ok());
        c.cycles.truncate(1);
        assert!(c.validate().is_err());
    }
    #[test]
    fn custom_ring_follows_edited_cycle_and_preserves_steps() {
        let mut c = Config {
            custom_radial: true,
            ..Config::default()
        };
        c.cycles[2] = vec![Action::Cycle];
        c.custom_cycle = vec![Action::Right, Action::RightThree, Action::RightThird];
        let mut choice = crate::gesture::Choice::default();
        for (next, reverse, want) in [
            (false, false, Action::Right),
            (true, false, Action::RightThree),
            (false, false, Action::RightThree),
            (true, true, Action::Right),
        ] {
            choice.pointer(Some(2), next, reverse, &c);
            assert_eq!(choice.action, Some(want));
        }
    }
    #[test]
    fn settings_round_trip_and_reassignment() {
        let mut c = Config::default();
        c.bind(0, "space".into());
        assert_eq!(c.bindings[1].key, "");
        assert_eq!(
            serde_json::from_str::<Config>(&serde_json::to_string(&c).unwrap()).unwrap(),
            c
        );
        c.validate().unwrap();
        c.cycles[0].clear();
        assert!(c.validate().is_err());
    }
    #[test]
    fn release_profile_preserves_corner_and_external_bar() {
        let c: Config = serde_json::from_str(
            r#"{
            "enable_padding":true,"gap":10,"external_bar":24,
            "corner":10.42413330078125,"hide_menu_bar_icon":true,
            "custom_colors":[16777215,0],"system_accent":false
        }"#,
        )
        .unwrap();
        c.validate().unwrap();
        assert_eq!(
            c.padded_work(Rect::new(0., 0., 800., 600.)),
            Rect::new(0., 24., 800., 576.)
        );
        assert_eq!((c.accent_rgb(), c.gradient_rgb()), (0xffffff, 0));
        assert_eq!(c.corner, 10.42413330078125);
        assert!(c.hide_menu_bar_icon);
        assert_eq!(
            c,
            serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap()
        );
        for data in [
            r#"{"corner":-0.01}"#,
            r#"{"custom_colors":[16777216,0]}"#,
            r#"{"external_bar":257}"#,
        ] {
            assert!(
                serde_json::from_str::<Config>(data)
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
    }

    #[test]
    fn default_profile_and_saved_preferences_are_distinct() {
        let c = Config::default();
        c.validate().unwrap();
        assert!(c.enabled && c.under_pointer && c.pointer_screen && c.pointer_control);
        assert!(c.focus_on_resize && c.haptic_feedback && c.reverse);
        assert!(!c.double_click && !c.middle_click && !c.enable_gestures);
        assert!(!c.window_snapping && !c.restore_on_drag && !c.enable_padding);
        assert!(!c.show_dock && !c.hide_menu_bar_icon && !c.launch_at_login);
        assert_eq!((c.delay, c.trigger_timeout, c.gap, c.step), (0, 0, 0, 20.));
        assert_eq!((c.icon, c.times_looped, c.notify_unlock), (0, 0, false));
        assert!(c.excluded_apps.is_empty());
        assert!(c.radial && !c.custom_radial && c.preview && c.inspector);
        assert_eq!(c.cycles, CYCLES);
        assert_eq!((c.radius, c.inset, c.corner), (50, 10, 10.42413330078125));
        assert!(c.match_corner && c.gradient && c.blur);
        assert!(c.system_accent && !c.wallpaper_accent);
        assert_eq!(c.custom_colors, [Some(0xffffff), Some(0)]);
        assert_eq!(
            (
                c.thickness,
                c.border,
                c.opacity,
                c.animation,
                c.background_style
            ),
            (10, 0, 0, 1, 1)
        );
        assert_eq!(c.trigger, "left-shift+left-command");
        assert!(c.side_dependent);
        assert_eq!(
            c.trigger_name(),
            if cfg!(target_os = "macos") {
                "左 Shift + 左 ⌘"
            } else if cfg!(target_os = "windows") {
                "左 Shift + 左 Win"
            } else {
                "左 Shift + 左 Super"
            }
        );
        assert_eq!(
            Config::from_profile(&serde_json::to_string(&c).unwrap()).unwrap(),
            c
        );
        let old=Config::from_profile(r#"{"trigger":"right-control","under_pointer":false,"thickness":22,"notify_unlock":true,"icon":3,"times_looped":133}"#).unwrap();
        assert_eq!(old.trigger, "right-control");
        assert_eq!(old.under_pointer, cfg!(target_os = "windows"));
        assert!(old.notify_unlock);
        assert_eq!((old.thickness, old.icon, old.times_looped), (22, 3, 133));
    }

    #[test]
    fn cursor_default_migrates_once_on_windows_and_respects_later_opt_out() {
        for version in [1, 2] {
            let old = Config {
                profile_version: version,
                under_pointer: false,
                pointer_screen: false,
                trigger: "right-control".into(),
                times_looped: 88,
                ..Config::default()
            };
            let mut cfg = Config::from_profile(&serde_json::to_string(&old).unwrap()).unwrap();
            assert_eq!(cfg.under_pointer, cfg!(target_os = "windows"));
            assert_eq!(cfg.profile_version, PROFILE_VERSION);
            assert!(!cfg.pointer_screen);
            assert_eq!(cfg.trigger, "right-control");
            assert_eq!(cfg.times_looped, 88);
            cfg.under_pointer = false;
            assert_eq!(
                Config::from_profile(&serde_json::to_string(&cfg).unwrap()).unwrap(),
                cfg
            );
        }
    }

    #[test]
    fn capture_reset_restores_all_five_pages_but_keeps_other_preferences() {
        let mut expected = Config {
            ping_host: "192.168.1.1".into(),
            trigger: "right-control".into(),
            inspector: false,
            excluded_apps: vec!["example.app".into()],
            ..Config::default()
        };
        expected.bindings.remove(0);
        expected.tools.taskbar = true;
        expected.tools.bar.color = [31, 41, 59, 128];
        expected.tools.show_speed = true;
        let mut current = expected.clone();
        let tools = &mut current.tools;
        tools.capture_enabled = false;
        tools.find_window = false;
        tools.find_elements = false;
        tools.recall = false;
        tools.ocr_reflow = true;
        tools.translation = Some((0, 1));
        tools.translation_provider = 4;
        tools.demo_magnifier = true;
        tools.capture_border_color = 0xff00cc;
        tools.demo_color = 0x020405;
        tools.video_hardware = false;
        tools.hotkeys.fill(None);
        tools.demo_hotkeys.fill(None);
        tools.toolbar.size = 0;
        tools.demo_toolbar.size = 0;
        tools.video_toolbar.size = 0;
        tools.pin_toolbar.size = 0;
        tools.history = false;
        tools.clipboard.persist = true;
        tools.clipboard.position = 2;
        tools.rack.enabled = false;
        tools.rack.hide_basket = true;

        let restored = current.restored_capture_defaults();
        assert_eq!(restored, expected);
        let saved = serde_json::to_string(&restored).unwrap();
        assert_eq!(Config::from_profile(&saved).unwrap(), expected);
    }

    #[test]
    fn restore_defaults_keeps_progress_and_system_state_after_reloading() {
        let current = Config {
            enabled: false,
            trigger: "right-control".into(),
            bindings: vec![],
            gestures: vec![],
            excluded_apps: vec!["example.app".into()],
            under_pointer: false,
            inspector: false,
            custom_radial: true,
            cycles: vec![vec![Action::Left], vec![Action::Right]],
            custom_frame: [20, 20, 60, 60],
            thickness: 22,
            times_looped: 400,
            icon: 5,
            launch_at_login: true,
            dark: false,
            ..Config::default()
        };
        let restored = current.restored_defaults();
        let saved = serde_json::to_string(&restored).unwrap();
        let reloaded = Config::from_profile(&saved).unwrap();
        assert_eq!(
            reloaded,
            Config {
                times_looped: 400,
                launch_at_login: true,
                dark: false,
                ..Config::default()
            }
        );
        assert_eq!(reloaded.icon, 0);
        assert!(reloaded.icon_unlocked(5));
        assert!(!reloaded.icon_unlocked(6));
        assert_eq!(reloaded.restored_defaults(), reloaded);
    }

    #[test]
    fn default_window_shortcuts_track_the_trigger_on_every_platform() {
        let c = Config::default();
        let expected = [
            ("-", "-", Action::Prev),
            ("=", "+", Action::Next),
            ("\\", "\\", Action::Initial),
        ];
        assert_eq!(c.bindings.len(), 10 + expected.len());
        assert!(
            c.bindings
                .iter()
                .all(|b| !b.bypass_trigger_key && !b.left_command)
        );
        for (binding, (key, legend, action)) in c.bindings[10..].iter().zip(expected) {
            assert_eq!(binding.action, action);
            assert_eq!(binding.key, key);
            assert_eq!(binding.key_legend(key), legend);
            assert_eq!(binding.effective_keys(&c.trigger), [key, "cmd", "shift"]);
            assert_eq!(binding.effective_keys("right-control"), [key, "ctrl"]);
        }
        assert_eq!(Binding::default().key_legend("="), "=");
        c.validate().unwrap();
    }

    #[test]
    fn explicit_both_sides_are_not_displayed_as_one_modifier() {
        let c = Config {
            trigger: "left-control+right-control+left-alt".into(),
            side_dependent: false,
            ..Default::default()
        };
        assert_eq!(c.trigger_name(), "左 Ctrl + 右 Ctrl + Alt");
    }

    #[test]
    fn supported_trigger_combinations_are_platform_specific() {
        for trigger in [
            "left-control",
            "right-alt",
            "middle-mouse",
            "left-alt+left-shift",
            "right-control+left-shift+left-alt",
            "left-control+left-command",
            "right-alt+left-shift+right-command+left-control+right-control",
        ] {
            assert!(valid_trigger(trigger));
        }
        for trigger in [
            "+",
            "left-control+",
            "left-control+left-control",
            "left-command+middle-mouse",
            "left-alt+left-control+left-shift+right-shift+right-control+left-command",
            "fn+middle-mouse",
            "fn+left-shift+left-control+left-alt+left-command+right-command",
        ] {
            assert!(!valid_trigger(trigger));
        }
        assert_eq!(
            valid_trigger(""),
            cfg!(any(target_os = "macos", target_os = "windows"))
        );
        assert_eq!(
            valid_trigger("fn+right-alt+left-shift+right-command+left-control"),
            cfg!(target_os = "macos")
        );
        #[cfg(target_os = "windows")]
        {
            let c = Config {
                trigger: "left-command+left-alt".into(),
                side_dependent: true,
                ..Config::default()
            };
            assert_eq!(c.trigger_name(), "左 Win + 左 Alt");
            assert_eq!(
                Config::from_profile(&serde_json::to_string(&c).unwrap()).unwrap(),
                c
            );
        }
        #[cfg(target_os = "macos")]
        {
            let c = Config {
                trigger: "left-control+left-command".into(),
                ..Config::default()
            };
            assert_eq!(c.trigger_name(), "左 Ctrl + 左 ⌘");
        }
    }
}
