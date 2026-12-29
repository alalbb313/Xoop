//! Optional desktop tools. Nothing is registered in demo mode.
mod artifact;
mod board;
pub(crate) use board::{draw_video_tool, video_tool_label};
mod export;
pub(crate) use export::{Finish, StillFormat};
mod history;
mod hotkeys;
pub(crate) mod modifier_tap;
mod rack;
#[cfg(target_os = "macos")]
pub(crate) use capture::recording_client_at;
#[cfg(windows)]
pub(crate) use hotkeys::hotkey;
pub(crate) use hotkeys::{Binding, DemoKey, HOTKEYS};
use hotkeys::{Keys, defaults};
pub(crate) use rack::RackConfig;
mod capture;
mod mouse_badge;
pub(crate) mod presenter;
mod qr;
pub(crate) mod runtime;
pub(crate) use capture::{OCR_ENGINES, ocr_engine_index};
mod speed;
pub(crate) use capture::mp4::hevc_warning;
pub(crate) use speed::{DEFAULT_PING_HOST, normalize_ping_host};
mod studio;
pub(crate) use studio::clipboard_target;
#[cfg(windows)]
mod taskbar;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::{command, key_down, pick_color, pointer, window_hwnd};
mod toolbar_style;
// CPUI shares the runner's font set across windows. Use the same stack
// indices when measuring, drawing rotated rows, and exporting a snapshot.
pub(crate) fn ocr_fonts() -> cpui::FontSet {
    let mut fonts = cpui::FontSet::default();
    #[cfg(windows)]
    let families = ["Microsoft YaHei UI", "Microsoft YaHei"];
    #[cfg(target_os = "macos")]
    let families = ["PingFang SC", "Hiragino Sans", "Arial Unicode MS"];
    #[cfg(target_os = "linux")]
    let families = ["Noto Sans CJK SC", "WenQuanYi Micro Hei", "DejaVu Sans"];
    fonts.add(cpui::FontStack::proportional(
        families
            .into_iter()
            .map(|name| cpui::FontSpec::Name(name.into()))
            .collect::<Vec<_>>(),
    ));
    fonts
}
pub(crate) use board::draw_property;
pub(crate) use board::toolbar::{draw_pin_tool, pin_tool_label};
pub(crate) use board::{draw_tool, tool_label};
pub(crate) use toolbar_style::Property;
pub(crate) use toolbar_style::ToolbarKind;
pub(crate) use toolbar_style::ToolbarStyle;

pub(crate) const TRANSLATORS: [&str; 7] = [
    "离线翻译",
    "有道翻译",
    "百度翻译",
    "Index-Translate",
    "微软翻译",
    "谷歌翻译",
    "在线自动选择",
];
pub(crate) fn provider_index(code: u8) -> usize {
    match code {
        7 | 8 => 4,
        0..=6 => usize::from(code),
        _ => 0,
    }
}

use crate::i18n::tr;
use cpui::{AppControl, Ui};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum RackPopup {
    #[default]
    Envelope,
    Basket,
}

impl RackPopup {
    fn window(self) -> cpui::Window {
        studio::win(match self {
            Self::Envelope => "rack-envelope",
            Self::Basket => "rack-basket",
        })
    }

    fn hidden(self, config: RackConfig) -> bool {
        !config.enabled
            || match self {
                Self::Envelope => config.hide_envelope,
                Self::Basket => config.hide_basket,
            }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Envelope => "剪切板",
            Self::Basket => "截图历史",
        }
    }
}

// Indices refer to the current frame's Recent snapshot, before sorting or
// filtering. They are always consumed synchronously on the CPUI thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BasketAction {
    Edit(usize),
    Pin(usize),
    Remove(usize),
    Clear,
}

#[cfg(windows)]
fn window_hwnd(ui: &Ui<'_>) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::Win32(raw) = ui.window_handle().ok()?.as_raw() else {
        return None;
    };
    Some(raw.hwnd.get() as _)
}

// Both quick panels use the same DPI-aware artwork as their native windows.
fn quick_title_icon(ui: &mut Ui<'_>) {
    #[cfg(windows)]
    if let Some(icon) = crate::platform::title_icon(ui) {
        ui.image(&icon).size(16., 16.);
        return;
    }
    {
        ui.icon(cpui::IconName::Clipboard)
            .size(16)
            .text_color(cpui::Color::hex(0x34c759));
    }
}

// The selection, whiteboard and settings palette share the Windows custom swatches.
#[cfg(windows)]
pub(crate) fn pick_color(owner: usize, initial: u32) -> Option<u32> {
    use std::cell::Cell;
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW,
    };
    thread_local! {static CUSTOM:Cell<[u32;16]>=const{Cell::new([0;16])};}
    let mut custom = CUSTOM.get();
    let bgr = |v: u32| v.swap_bytes() >> 8;
    let mut picker = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner as _,
        rgbResult: bgr(initial),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..Default::default()
    };
    if unsafe { ChooseColorW(&mut picker) } != 0 {
        CUSTOM.set(custom);
        Some(bgr(picker.rgbResult))
    } else {
        None
    }
}

// Keep MP4 as the existing independent video switch. Profiles written before
// animated WebP and APNG default to GIF when that switch is off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AnimationFormat {
    #[default]
    Gif,
    Webp,
    Apng,
}

impl AnimationFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Webp => "webp",
            Self::Apng => "png",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CanvasBackground {
    #[default]
    Desktop,
    White,
    Black,
}
impl CanvasBackground {
    pub const ALL: [Self; 3] = [Self::Desktop, Self::White, Self::Black];
    pub fn label(self) -> &'static str {
        tr(match self {
            Self::Desktop => "实时桌面",
            Self::White => "白板",
            Self::Black => "黑板",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct ClipboardConfig {
    pub page_size: i32,
    pub persist: bool,
    pub encrypt: bool,
    pub days: i32,
    pub hover: bool,
    pub remember_size: bool,
    pub double_click: bool,
    pub merged: bool,
    pub position: u8,
    pub auto_ocr: bool,
    pub pinned: bool,
    pub order: [usize; 9],
    pub hidden: u16,
    pub sizes: [(u16, u16); 2],
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            page_size: 100,
            persist: false,
            encrypt: false,
            days: -1,
            hover: false,
            remember_size: false,
            double_click: false,
            merged: false,
            position: 0,
            auto_ocr: true,
            pinned: false,
            order: std::array::from_fn(|i| i),
            hidden: 0,
            sizes: Default::default(),
        }
    }
}

impl ClipboardConfig {
    pub fn normalized(mut self) -> Self {
        self.page_size = match self.page_size {
            -1 | 3334.. => -1,
            10..=3333 => self.page_size,
            _ => 100,
        };
        if !(1..=3333).contains(&self.days) {
            self.days = -1;
        }
        if self.position > 4 {
            self.position = 0;
        }
        self.hidden &= ((1 << self.order.len()) - 1) & !1;
        let mut order = self.order;
        order.sort_unstable();
        if order != Self::default().order {
            self.order = Self::default().order;
        }
        if !self.remember_size {
            self.sizes = Default::default();
        }
        self
    }
}

const DEFAULT_CAPTURE_BORDER: u32 = 0x34C759;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct ToolsConfig {
    #[serde(alias = "snow")]
    pub capture_enabled: bool,
    pub toolbar: ToolbarStyle,
    pub demo_toolbar: ToolbarStyle,
    pub video_toolbar: ToolbarStyle,
    pub pin_toolbar: ToolbarStyle,
    pub demo_magnifier: bool,
    pub hide_settings: bool,
    pub auto_save_on_close: bool,
    pub confirm_cancel: bool,
    pub silent_capture: bool,
    pub still: StillFormat,
    pub on_finish: Finish,
    pub demo_background: CanvasBackground,
    pub demo_tool: u8,
    pub demo_edge: u8,
    pub demo_trail: u8,
    pub demo_click: u8,
    pub mouse_state: u8,
    pub demo_color: u32,
    pub capture_border_color: u32,
    pub auto_qr: bool,
    pub pin_auto_ocr: bool,
    pub pin_wheel_action: u8,
    pub pin_auto_fit: bool,
    pub pin_double_click: u8,
    pub pin_border_radius: u8,
    pub pin_copy_ocr: bool,
    pub ocr_preference: u8,
    pub ocr_reflow: bool,
    pub translation_provider: u8,
    pub translation_dictionary: bool,
    pub ocr_auto_copy: bool,
    pub translate_copy_image: bool,
    pub translation_history: bool,
    pub find_window: bool,
    pub find_elements: bool,
    pub remember_tool_style: bool,
    pub tool_style: board::ToolStyle,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub demo_tool_style: Option<board::ToolStyle>,
    pub history: bool,
    pub clipboard: ClipboardConfig,
    #[serde(
        with = "studio::translate::preference_codes",
        skip_serializing_if = "Option::is_none"
    )]
    pub translation: Option<(usize, usize)>,
    pub recall: bool,
    pub mp4: bool,
    pub gif_format: AnimationFormat,
    pub video_quality: u8,
    pub video_fps: u8,
    pub video_mic_disabled: bool,
    pub video_encoder: u8,
    /// Software video encoding workers. Zero delegates to the encoder.
    pub video_threads: u8,
    pub video_hardware: bool,
    pub video_bitrate: u8,
    pub video_through: bool,
    pub video_key_overlay: u8,
    pub video_exclude_toolbar: bool,
    pub gif_quality: u8,
    pub gif_fps: u8,
    pub taskbar: bool,
    pub show_speed: bool,
    pub bar: BarConfig,
    pub rack: RackConfig,
    pub delay_seconds: u8,
    #[serde(with = "bindings")]
    pub hotkeys: [Option<Binding>; HOTKEYS.len()],
    #[serde(with = "demo_bindings")]
    pub demo_hotkeys: [Option<Binding>; DemoKey::ALL.len()],
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            capture_enabled: true,
            toolbar: ToolbarStyle::default(),
            demo_toolbar: ToolbarStyle::default(),
            video_toolbar: ToolbarStyle::default(),
            pin_toolbar: ToolbarKind::Pin.defaults(),
            demo_magnifier: false,
            hide_settings: false,
            auto_save_on_close: false,
            confirm_cancel: false,
            silent_capture: true,
            still: StillFormat::default(),
            on_finish: Finish::default(),
            demo_background: CanvasBackground::default(),
            demo_tool: 0,
            demo_edge: 0,
            demo_trail: 2,
            demo_click: 2,
            mouse_state: 2,
            demo_color: 0x0FDC78,
            capture_border_color: DEFAULT_CAPTURE_BORDER,
            auto_qr: true,
            pin_auto_ocr: false,
            pin_wheel_action: 0,
            pin_auto_fit: true,
            pin_double_click: 0,
            pin_border_radius: 6,
            pin_copy_ocr: false,
            ocr_preference: 0,
            ocr_reflow: false,
            translation_provider: 0,
            translation_dictionary: false,
            ocr_auto_copy: true,
            translate_copy_image: false,
            translation_history: false,
            find_window: true,
            find_elements: true,
            remember_tool_style: false,
            tool_style: Default::default(),
            demo_tool_style: None,
            history: true,
            clipboard: ClipboardConfig::default(),
            translation: None,
            recall: true,
            mp4: true,
            gif_format: AnimationFormat::Gif,
            // The original feature values are menu indices, not raw rates.
            video_quality: 4,
            video_fps: 0,
            video_mic_disabled: false,
            video_encoder: 0,
            video_threads: 0,
            video_hardware: true,
            video_bitrate: 1,
            video_through: false,
            video_key_overlay: 2,
            video_exclude_toolbar: true,
            gif_quality: 1,
            gif_fps: 1,
            taskbar: false,
            show_speed: false,
            bar: BarConfig::default(),
            rack: RackConfig::default(),
            delay_seconds: 3,
            hotkeys: defaults(),
            demo_hotkeys: DemoKey::ALL.map(DemoKey::default_binding),
        }
    }
}

// Save by upstream ID, never by row number. Absent IDs inherit the original
// defaults. A null value means the user deliberately cleared this hotkey.
mod demo_bindings {
    use super::*;
    use serde::{Deserializer, Serializer};
    use std::collections::BTreeMap;
    type Keys = [Option<Binding>; DemoKey::ALL.len()];

    pub fn serialize<S: Serializer>(keys: &Keys, s: S) -> Result<S::Ok, S::Error> {
        DemoKey::ALL
            .iter()
            .zip(keys)
            .map(|(key, value)| (key.id(), value))
            .collect::<BTreeMap<_, _>>()
            .serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Keys, D::Error> {
        let map = BTreeMap::<String, Option<Binding>>::deserialize(d)?;
        Ok(DemoKey::ALL.map(|k| match map.get(k.id()) {
            Some(v) => v
                .filter(|b| b.vk != 0 || k == DemoKey::Magnifier)
                .and_then(|b| Binding::session(b.mods, b.vk)),
            None => k.default_binding(),
        }))
    }
}

mod bindings {
    use super::*;
    use serde::{Deserializer, Serializer};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer>(
        values: &[Option<Binding>; HOTKEYS.len()],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        HOTKEYS
            .iter()
            .zip(values)
            .map(|((_, id), binding)| (*id, binding))
            .collect::<BTreeMap<_, _>>()
            .serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<[Option<Binding>; HOTKEYS.len()], D::Error> {
        let entries = BTreeMap::<String, Option<Binding>>::deserialize(d)?;
        let mut keys = defaults();
        for (i, (_, id)) in HOTKEYS.iter().enumerate() {
            if let Some(value) = entries.get(*id) {
                keys[i] = value.and_then(|b| Binding::new(b.mods, b.vk));
            }
        }
        Ok(keys)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct BarConfig {
    pub desktop: Effect,
    pub visible: Option<Effect>,
    pub maximized: Option<Effect>,
    pub start: Option<Effect>,
    pub search: Option<Effect>,
    pub task_view: Option<Effect>,
    pub battery: Option<Effect>,
    pub color: [u8; 4],
    pub show_line: bool,
    pub show_peek: bool,
}
impl Default for BarConfig {
    fn default() -> Self {
        Self {
            desktop: Effect::Clear,
            visible: None,
            maximized: None,
            start: None,
            search: None,
            task_view: Some(Effect::Normal),
            battery: None,
            color: [0; 4],
            show_line: false,
            show_peek: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Effect {
    Normal,
    #[default]
    Clear,
    Opaque,
    Blur,
    Acrylic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Capture,
    Long,
    Video,
    Demo,
    Pin,
    Ocr,
    Translate,
    Clipboard,
    Edit,
    Fullscreen,
    Recall,
    SilentFullscreen,
    Repeat,
    Delay,
    Focused,
    QuickPin,
    RackHang,
    RackToggle,
    ToggleHotkeys,
    Settings,
    Collage,
    Folder,
    CaptureHistory,
    RestorePin,
    TogglePins,
}

pub(crate) const ACTIONS: &[(Action, &str)] = &[
    (Action::Capture, "截图"),
    (Action::SilentFullscreen, "全屏截图"),
    (Action::Repeat, "重复截图"),
    (Action::Delay, "延时截图"),
    (Action::Long, "长截图"),
    (Action::Video, "录屏"),
    (Action::Demo, "演示画布"),
    (Action::Pin, "贴图"),
    (Action::Ocr, "文字识别"),
    (Action::Translate, "翻译"),
    (Action::Clipboard, "剪切板"),
    (Action::Collage, "图片编辑"),
    (Action::Folder, "打开截图目录"),
    (Action::CaptureHistory, "截图历史"),
    (Action::Recall, "截图回溯"),
    (Action::RackHang, "快速上绳"),
    (Action::RackToggle, "显示或隐藏晾衣架"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureLookup {
    Manual,
    Window,
    Elements,
}

impl ToolsConfig {
    // Element inspection refines a window hit. Never run the picker when
    // its parent setting is off, even for an inconsistent imported profile.
    pub(crate) fn capture_lookup(&self) -> CaptureLookup {
        if !self.find_window {
            CaptureLookup::Manual
        } else if self.find_elements {
            CaptureLookup::Elements
        } else {
            CaptureLookup::Window
        }
    }

    pub(crate) fn toggle_window_lookup(&mut self) {
        self.find_window = !self.find_window;
        self.find_elements = false;
    }

    pub(crate) fn toggle_element_lookup(&mut self) {
        self.find_elements = self.find_window && !self.find_elements;
    }

    pub fn remembered_style(&self, demo: bool) -> board::ToolStyle {
        if demo {
            self.demo_tool_style.unwrap_or(self.tool_style)
        } else {
            self.tool_style
        }
    }

    pub fn remembered_style_mut(&mut self, demo: bool) -> &mut board::ToolStyle {
        // Legacy profiles shared both sets of brush settings. Preserve the
        // old values for the other canvas before either one changes.
        let presentation = self.demo_tool_style.get_or_insert(self.tool_style);
        if demo {
            presentation
        } else {
            &mut self.tool_style
        }
    }

    pub fn bar_style(&self, kind: ToolbarKind) -> ToolbarStyle {
        match kind {
            ToolbarKind::Capture => self.toolbar,
            ToolbarKind::Demo => self.demo_toolbar,
            ToolbarKind::Video => self.video_toolbar,
            ToolbarKind::Pin => self.pin_toolbar,
        }
    }
    pub fn bar_style_mut(&mut self, kind: ToolbarKind) -> &mut ToolbarStyle {
        match kind {
            ToolbarKind::Capture => &mut self.toolbar,
            ToolbarKind::Demo => &mut self.demo_toolbar,
            ToolbarKind::Video => &mut self.video_toolbar,
            ToolbarKind::Pin => &mut self.pin_toolbar,
        }
    }
    pub(crate) fn encoder_threads(&self) -> u8 {
        match self.video_threads {
            n @ 1..=64 => n,
            _ => 0,
        }
    }
    pub fn recording_index(&self) -> usize {
        if self.mp4 {
            3
        } else {
            self.gif_format as usize
        }
    }

    pub fn select_recording(&mut self, index: usize) {
        match index {
            0 => self.gif_format = AnimationFormat::Gif,
            1 => self.gif_format = AnimationFormat::Webp,
            2 => self.gif_format = AnimationFormat::Apng,
            3 => {}
            _ => return,
        }
        self.mp4 = index == 3;
    }

    pub(crate) fn tray_mask(&self) -> u32 {
        ACTIONS
            .iter()
            .enumerate()
            .fold(0, |mask, (i, &(action, _))| {
                mask | (u32::from(self.allows(action)) << i)
            })
    }

    pub fn allows(&self, action: Action) -> bool {
        self.capture_enabled
            && match action {
                Action::Clipboard => self.history,
                Action::Recall | Action::CaptureHistory => self.recall,
                Action::RackHang | Action::RackToggle => self.rack.enabled,
                _ => true,
            }
    }
}

struct QueuedAction {
    action: Action,
    #[cfg(windows)]
    shortcut: Option<Binding>,
    // None means capture the editor at invocation. A tray menu may have
    // explicitly found no target, in which case retain Some((0, 0)).
    target: Option<(usize, usize)>,
}

#[derive(Default)]
pub(crate) struct Desktop {
    config: ToolsConfig,
    keys: Keys,
    rack: rack::Rack,
    rack_preview: bool,
    muted: bool,
    recording: bool,
    toggle_settings: Option<bool>,
    studio: studio::Studio,
    #[cfg(windows)]
    taskbar: taskbar::Taskbar,
    speed_peaks: speed::SessionPeaks,
    pending: VecDeque<QueuedAction>,
    bar_error: Option<String>,
    retry_keys: bool,
    retry_bar: bool,
}

impl Desktop {
    pub fn take_clipboard_layout(&mut self) -> Option<ClipboardConfig> {
        self.studio.take_layout(self.config.clipboard)
    }

    pub fn take_tool_style(&mut self) -> Option<(bool, board::ToolStyle)> {
        self.studio.take_tool_style()
    }

    pub fn take_tool_color(&mut self) -> Option<(ToolbarKind, u32)> {
        self.studio.take_tool_color()
    }

    pub fn take_translation_pair(&mut self) -> Option<(usize, usize)> {
        self.studio.take_translation_pair()
    }

    pub fn clipboard_error(&self) -> Option<&'static str> {
        self.studio.clipboard_error()
    }

    pub fn clipboard_notice(&self, cfg: &ToolsConfig) -> Option<String> {
        if !cfg.history {
            return None;
        }
        if !cfg.capture_enabled {
            return Some(format!(
                "{} → {} · {}",
                tr("通用"),
                tr("启用截图"),
                tr("未启用")
            ));
        }
        if self.studio.clipboard_retrying() {
            return Some(tr("剪切板监听中断，正在重试").into());
        }
        if self.muted {
            return Some(tr("全局热键已暂停").into());
        }
        let i = HOTKEYS.iter().position(|row| row.0 == Action::Clipboard)?;
        let Some(key) = cfg.hotkeys[i] else {
            return Some(format!("{} · {}", tr("打开剪切板"), tr("未绑定")));
        };
        if !self.recording
            && self.keys.conflicts.contains(&key.platform_label())
            && self.keys.registered(cfg, Action::Clipboard).is_none()
        {
            return Some(format!("{} · {}", tr("快捷键冲突"), key.platform_label()));
        }
        None
    }

    pub fn xaml(&self) -> bool {
        #[cfg(windows)]
        return self.taskbar.xaml();
        #[cfg(unix)]
        false
    }
    pub fn capture_notice(&self) -> Option<String> {
        if !self.config.capture_enabled {
            return None;
        }
        if self.muted {
            return Some(tr("全局热键已暂停").into());
        }
        if self.rack.failed() {
            return Some(tr("晾衣架启动失败").into());
        }
        (!self.keys.conflicts.is_empty())
            .then(|| format!("{} · {}", tr("快捷键冲突"), self.keys.conflicts.join(", ")))
    }

    pub fn taskbar_status(&self) -> String {
        #[cfg(windows)]
        {
            if let Some(e) = &self.bar_error {
                return format!("{} · {}", tr("操作失败"), tr(e));
            }
            if self.taskbar.pending() {
                return tr("等待任务栏就绪").into();
            }
            if !self.config.taskbar {
                return tr("未启用").into();
            }
            let report = self.taskbar.report();
            let material = tr(match report.primary {
                Effect::Normal => "系统",
                Effect::Clear => "透明",
                Effect::Opaque => "不透明",
                Effect::Blur => "模糊",
                Effect::Acrylic => "亚克力",
            });
            if report.xaml {
                return format!("{} · Windows 11 · {material}", tr("运行中"));
            }
            format!("{} · {material}", tr("运行中"))
        }
        #[cfg(unix)]
        tr("运行中").into()
    }
    pub fn taskbar_failed(&self) -> bool {
        self.bar_error.is_some()
    }
    pub fn retry(&mut self, capture: bool) {
        if capture {
            self.retry_keys = true;
        } else {
            self.retry_bar = true;
        }
    }
    pub fn muted(&self) -> bool {
        self.muted
    }
    pub fn recording(&mut self, active: bool) {
        if self.recording != active {
            self.recording = active;
            if active {
                #[cfg(windows)]
                self.studio.release_session_hotkeys();
                self.keys.clear();
            } else {
                self.retry_keys = true;
            }
        }
    }
    #[cfg(unix)]
    pub fn holds_settings(&self) -> bool {
        self.studio.holds_settings()
    }
    pub fn settings_request(&mut self) -> Option<bool> {
        self.toggle_settings.take()
    }
    pub fn queue(&mut self, action: Action) {
        self.enqueue(action, None);
    }
    #[cfg(windows)]
    pub(crate) fn queue_shortcut(&mut self, action: Action) {
        if self.pending.len() < 8
            && let Some(chord) = self.keys.registered(&self.config, action)
        {
            self.pending.push_back(QueuedAction {
                action,
                shortcut: Some(chord),
                target: None,
            });
        }
    }
    pub(crate) fn queue_clipboard(&mut self, target: (usize, usize)) {
        self.enqueue(Action::Clipboard, Some(target));
    }
    fn enqueue(&mut self, action: Action, target: Option<(usize, usize)>) {
        if self.pending.len() < 8 {
            self.pending.push_back(QueuedAction {
                action,
                target,
                #[cfg(windows)]
                shortcut: None,
            });
        }
    }
    fn refresh_keys(&mut self, cfg: ToolsConfig, hwnd: usize) {
        // Editing or resetting a binding must not end an explicit pause.
        // The resume command remains accessible in settings even if its own
        // shortcut has just been cleared.
        if !cfg.capture_enabled {
            self.muted = false;
        }
        if !self.recording {
            // Return any borrowed chords before changing the global bindings.
            #[cfg(windows)]
            self.studio.release_session_hotkeys();
            self.keys.update(hwnd, cfg, self.muted);
        }
    }
    fn session_options(&self, mut cfg: ToolsConfig) -> ToolsConfig {
        if self.recording || self.muted || !cfg.capture_enabled {
            cfg.demo_hotkeys.fill(None);
            return cfg;
        }
        cfg.demo_hotkeys = self.keys.session(&cfg);
        cfg
    }

    pub fn preview_rack(&mut self, visible: bool) {
        self.rack_preview = visible;
    }
    pub fn take_translation_provider(&mut self) -> Option<u8> {
        self.studio.take_translation_provider()
    }
    pub fn update(&mut self, cfg: ToolsConfig, hwnd: usize, app: &mut AppControl<'_>) {
        self.rack.update(cfg, app.waker(), self.retry_keys);
        self.rack.preview(self.rack_preview);
        let retry = self.retry_keys;
        if self.retry_keys
            || self.config.capture_enabled != cfg.capture_enabled
            || self.config.history != cfg.history
            || self.config.hotkeys != cfg.hotkeys
            || self.config.rack.enabled != cfg.rack.enabled
            || self.config.recall != cfg.recall
            || (cfg.capture_enabled && !self.recording && self.keys.owner != hwnd)
        {
            self.retry_keys = false;
            #[cfg(unix)]
            if cfg.capture_enabled {
                self.keys.enable(app.waker());
            }
            self.refresh_keys(cfg, hwnd);

            if !cfg.capture_enabled && self.config.capture_enabled {
                self.pending.clear();
                self.studio.clear(app);
            }
        }
        capture::set_ocr_preference(cfg.ocr_preference);
        self.studio.set_history(
            cfg.capture_enabled && cfg.history,
            cfg.clipboard.normalized(),
            retry,
        );
        speed::sync(app, cfg.show_speed);
        #[cfg(windows)]
        {
            if self.retry_bar
                || cfg.taskbar != self.config.taskbar
                || (cfg.taskbar && cfg.bar != self.config.bar)
            {
                self.retry_bar = false;
                let result = if cfg.taskbar {
                    self.taskbar.apply(&cfg.bar, app.waker())
                } else {
                    self.taskbar.disable()
                };
                self.bar_error = result.err().map(|e| e.to_string());
            }
            if let Some(e) = self.taskbar.take_error() {
                self.bar_error = Some(e);
            }
            if cfg.taskbar && self.bar_error.is_none() && !self.taskbar.running() {
                self.bar_error = Some("已停止".into());
            }
        }
        self.studio.set_owner(hwnd);
        self.studio.shortcuts = [Action::Capture, Action::Video, Action::Demo]
            .map(|action| self.keys.registered(&cfg, action));
        self.studio.options(self.session_options(cfg));
        self.config = cfg;
        self.studio.update(app);
        if cfg.capture_enabled && cfg.rack.enabled {
            self.rack.counts(self.studio.rack_counts());
        }
        for event in rack::events() {
            match event {
                rack::Event::Settings => self.toggle_settings = Some(true),
                rack::Event::Clipboard(pos) => {
                    if !self.recording {
                        self.studio.toggle_rack_popup(RackPopup::Envelope, pos, app);
                    }
                }
                rack::Event::PinAck(item, anchor, id) => {
                    if self.studio.try_pin_content(item, anchor, app) {
                        self.rack.pin_confirmed(id);
                    }
                }
                rack::Event::History(pos) => {
                    if !self.recording {
                        self.studio.toggle_rack_popup(RackPopup::Basket, pos, app);
                    }
                }
                rack::Event::Edit(path) => self.studio.open_image(path, app),
                rack::Event::Pin(item, anchor) => self.studio.pin_content(item, anchor, app),
                rack::Event::HangFailed => self.studio.notify(app, "无法挂到晾衣架".into()),
            }
        }
        #[cfg(unix)]
        {
            let session = if cfg.capture_enabled && !self.recording && !self.muted {
                self.studio.session_bindings()
            } else {
                None
            };
            for press in self.keys.actions(session) {
                match press {
                    hotkeys::NativePress::Session(chord) => {
                        if self.studio.demo_shortcut(chord) {
                            app.waker().wake();
                        }
                    }
                    hotkeys::NativePress::Global(Action::Clipboard) => {
                        self.queue_clipboard(clipboard_target())
                    }
                    hotkeys::NativePress::Global(action) => self.queue(action),
                }
            }
        }
        while let Some(command) = self.pending.pop_front() {
            let QueuedAction { action, target, .. } = command;
            if !cfg.allows(action) || self.recording {
                continue;
            }
            // Unix routes the actual native key press before queuing global actions.
            #[cfg(windows)]
            if let Some(chord) = command.shortcut {
                if self.keys.registered(&cfg, action) != Some(chord) {
                    continue;
                }
                if self.studio.demo_shortcut(chord) {
                    app.waker().wake();
                    continue;
                }
            }
            match action {
                Action::ToggleHotkeys => {
                    self.muted = !self.muted;
                    self.refresh_keys(cfg, hwnd);
                    self.studio.options(self.session_options(cfg));
                    self.studio.hotkey_notice(app, self.muted);
                    app.waker().wake();
                }
                Action::Settings => self.toggle_settings = Some(false),
                Action::RackToggle if self.rack.failed() => {
                    self.studio.notify(app, "晾衣架启动失败".into())
                }
                Action::RackToggle => self.rack.toggle(),
                _ => self.studio.action(action, target, app),
            }
        }
        self.studio.finish_capture_update(app);
        if let Some(chord) = modifier_tap::sync(self.studio.tap_binding(), app.waker())
            && self.studio.demo_shortcut(chord)
        {
            app.waker().wake();
        }
        let (scene, recording) = self.studio.pointer_scene();
        mouse_badge::sync(
            app,
            cfg.capture_enabled && (cfg.mouse_state == 0 || cfg.mouse_state == 1 && scene),
            recording,
        );
        #[cfg(target_os = "macos")]
        crate::platform::set_recording_handle(self.studio.recording_handle());
        // A capture requested in this update must also prevent a queued
        // edge visit from opening the strip before the worker reads pixels.
        self.rack.suspend(self.studio.suspend_rack());
        let rack_available = self.rack.sync(app);
        self.studio.sync_history(app, rack_available);
    }
    pub fn ui(&mut self, ui: &mut Ui<'_>, ping_host: &str) -> bool {
        mouse_badge::ui(ui, self.studio.picker_lens())
            || speed::ui(ui, ping_host, &self.speed_peaks)
            || self.rack.ui(ui, self.studio.envelope_editing())
            || self.studio.ui(ui)
    }
    pub fn blocks_window_management(&self) -> bool {
        self.studio.blocks_window_management()
    }
    pub(crate) fn needs_pointer_observer(&self) -> bool {
        self.config.capture_enabled
            && (self.config.mouse_state == 0
                || self.studio.pointer_scene().0
                || self.studio.tap_binding().is_some())
    }
    #[cfg(any(windows, target_os = "linux"))]
    pub fn recording_window(&self) -> Option<(usize, [i32; 4])> {
        self.studio.recording_window()
    }
    pub fn shutdown(&mut self) {
        modifier_tap::clear();
        #[cfg(target_os = "macos")]
        crate::platform::set_recording_handle(None);
        self.keys.clear();
        self.rack.stop();
        #[cfg(windows)]
        let _ = self.taskbar.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_capture_toggle_keeps_its_value_and_writes_the_new_key() {
        let config: ToolsConfig = serde_json::from_str(r#"{"snow":false}"#).unwrap();
        assert!(!config.capture_enabled);
        let value = serde_json::to_value(config).unwrap();
        assert_eq!(value["capture_enabled"], false);
        assert!(value.get("snow").is_none());
    }

    #[test]
    fn clipboard_target_is_scoped_to_its_own_tray_command() {
        let mut desktop = Desktop::default();
        desktop.queue_clipboard((11, 12));
        desktop.queue(Action::Clipboard);
        desktop.queue_clipboard((0, 0));
        assert_eq!(
            desktop.pending.iter().map(|q| q.target).collect::<Vec<_>>(),
            [Some((11, 12)), None, Some((0, 0))]
        );
    }

    #[test]
    fn capture_notice_is_reserved_for_problems_the_user_can_resolve() {
        let mut desktop = Desktop::default();
        desktop.config.capture_enabled = true;
        assert_eq!(desktop.capture_notice(), None);
        desktop.keys.conflicts.push("F1".into());
        assert_eq!(
            desktop.capture_notice(),
            Some(format!("{} · F1", tr("快捷键冲突")))
        );
        desktop.muted = true;
        assert_eq!(
            desktop.capture_notice().as_deref(),
            Some(tr("全局热键已暂停"))
        );
        desktop.config.capture_enabled = false;
        assert_eq!(desktop.capture_notice(), None);
    }

    #[test]
    fn editing_resetting_or_clearing_hotkeys_preserves_pause_until_disabled() {
        let mut tools = ToolsConfig {
            capture_enabled: true,
            ..Default::default()
        };
        let mut desktop = Desktop {
            muted: true,
            config: tools,
            ..Default::default()
        };
        desktop.recording(true);
        tools.hotkeys[0] = Binding::from_key("f8", 0);
        desktop.recording(false);
        // A null HWND never calls User32. Any attempted registration would
        // show up as a conflict, so only the optional resume key can appear.
        desktop.refresh_keys(tools, 0);
        assert!(desktop.muted() && desktop.keys.conflicts.is_empty());
        let toggle = HOTKEYS
            .iter()
            .position(|&(a, _)| a == Action::ToggleHotkeys)
            .unwrap();
        tools.hotkeys[toggle] = Binding::from_key("f9", 0);
        desktop.refresh_keys(tools, 0);
        assert_eq!(desktop.keys.conflicts, ["F9"]);
        tools.hotkeys = defaults();
        desktop.refresh_keys(tools, 0);
        assert!(desktop.muted() && desktop.keys.conflicts.is_empty());
        tools.capture_enabled = false;
        desktop.refresh_keys(tools, 0);
        assert!(!desktop.muted());
    }
    #[test]
    fn default_shortcuts_and_materials_match_the_imported_references() {
        let reference: serde_json::Value =
            serde_json::from_str(include_str!("../../docs/craft/desktop-tools.json")).unwrap();
        let keys = defaults();
        let mut count = 0;
        for ((_, id), key) in HOTKEYS.iter().zip(keys) {
            assert_eq!(
                key.map(|k| k.label()),
                reference["keys"][*id].as_str().map(String::from)
            );
            if key.is_some() {
                count += 1;
            }
        }
        assert_eq!(count, 5);
        let effects = [
            Effect::Normal,
            Effect::Opaque,
            Effect::Clear,
            Effect::Blur,
            Effect::Acrylic,
        ];
        assert_eq!(reference["effects"], serde_json::to_value(effects).unwrap());
        assert_eq!(
            reference["desktop"],
            serde_json::to_value(BarConfig::default().desktop).unwrap()
        );
    }
    #[test]
    fn existing_video_choice_and_all_animation_formats_round_trip() {
        let mut cfg: ToolsConfig = serde_json::from_str(r#"{"mp4":true}"#).unwrap();
        assert_eq!(cfg.recording_index(), 3);
        assert_eq!(ToolsConfig::default().recording_index(), 3);
        let legacy: ToolsConfig = serde_json::from_str(r#"{"mp4":false}"#).unwrap();
        assert_eq!(legacy.recording_index(), 0);
        for (index, extension) in ["gif", "webp", "png", "mp4"].into_iter().enumerate() {
            cfg.select_recording(index);
            let saved = serde_json::to_value(cfg).unwrap();
            assert_eq!(saved["mp4"], index == 3);
            let loaded: ToolsConfig = serde_json::from_value(saved).unwrap();
            assert_eq!(loaded.recording_index(), index);
            assert_eq!(
                if loaded.mp4 {
                    "mp4"
                } else {
                    loaded.gif_format.extension()
                },
                extension
            );
        }
        cfg.select_recording(1);
        assert!(!cfg.mp4);
        assert_eq!(cfg.gif_format, AnimationFormat::Webp);
    }

    #[test]
    fn element_lookup_requires_window_lookup_and_stays_off_after_reenabling() {
        use CaptureLookup::*;
        let mut cfg = ToolsConfig::default();
        assert_eq!(cfg.capture_lookup(), Elements);
        let window: fn(&mut ToolsConfig) = ToolsConfig::toggle_window_lookup;
        let elements: fn(&mut ToolsConfig) = ToolsConfig::toggle_element_lookup;
        for (toggle, expected) in [
            (window, Manual),
            (elements, Manual),
            (window, Window),
            (elements, Elements),
            (elements, Window),
            (window, Manual),
        ] {
            toggle(&mut cfg);
            cfg = serde_json::from_value(serde_json::to_value(cfg).unwrap()).unwrap();
            assert_eq!(cfg.capture_lookup(), expected);
            assert_eq!(cfg.find_window, expected != Manual);
            assert_eq!(cfg.find_elements, expected == Elements);
        }
    }

    #[test]
    fn legacy_clipboard_profiles_stay_memory_only_and_preserve_their_shortcuts() {
        let cfg: ToolsConfig =
            serde_json::from_str(r#"{"capture_enabled":true,"history":true}"#).unwrap();
        assert_eq!(cfg.clipboard, ClipboardConfig::default());
        assert!(cfg.allows(Action::Clipboard) && !cfg.clipboard.persist);
        assert!(cfg.clipboard.auto_ocr && !cfg.clipboard.double_click && !cfg.clipboard.merged);
        assert!(cfg.find_elements);
        let mut edited = cfg;
        edited.find_elements = false;
        edited.clipboard = ClipboardConfig {
            page_size: 120,
            days: 45,
            position: 4,
            double_click: true,
            persist: true,
            encrypt: true,
            merged: true,
            hover: true,
            remember_size: true,
            auto_ocr: false,
            pinned: true,
            sizes: [(372, 400), (0, 0)],
            order: [0, 1, 2, 3, 4, 5, 8, 7, 6],
            hidden: 0b1010,
        };
        let saved: ToolsConfig =
            serde_json::from_value(serde_json::to_value(edited).unwrap()).unwrap();
        assert_eq!(saved, edited);
        assert_eq!(saved.hotkeys, cfg.hotkeys);
        assert_eq!(
            ClipboardConfig {
                days: 3334,
                position: 5,
                order: [4; 9],
                ..cfg.clipboard
            }
            .normalized(),
            cfg.clipboard
        );
    }

    #[test]
    fn fresh_and_reset_profiles_enable_the_three_capture_tools() {
        let fresh = crate::config::Config::default();
        let mut saved = fresh.clone();
        saved.tools.capture_enabled = false;
        saved.tools.history = false;
        saved.tools.recall = false;
        saved.tools.rack.enabled = false;
        saved.tools.taskbar = true;
        let loaded: crate::config::Config =
            serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(loaded.tools, saved.tools);
        let reset = loaded.restored_defaults();
        assert_eq!(reset.tools, fresh.tools);
        for cfg in [fresh.tools, reset.tools] {
            for action in [
                Action::Capture,
                Action::Clipboard,
                Action::RackHang,
                Action::RackToggle,
                Action::Recall,
                Action::CaptureHistory,
            ] {
                assert!(cfg.allows(action));
            }
            assert!(!cfg.clipboard.persist && !cfg.taskbar && !cfg.show_speed);
        }
    }

    #[test]
    fn omitted_capture_flags_inherit_defaults_and_explicit_choices_win() {
        let missing: ToolsConfig = serde_json::from_str(r#"{"rack":{"size":2}}"#).unwrap();
        assert!(
            missing.capture_enabled && missing.history && missing.rack.enabled && missing.recall
        );
        assert_eq!(missing.rack.size, 2);
        let saved: ToolsConfig =
            serde_json::from_str(r#"{"history":false,"recall":false,"rack":{"enabled":false}}"#)
                .unwrap();
        assert!(saved.allows(Action::Capture));
        assert!(!saved.allows(Action::Clipboard));
        assert!(!saved.allows(Action::RackToggle));
        assert!(!saved.allows(Action::CaptureHistory));
    }

    #[test]
    fn speed_window_is_opt_in_and_independent_of_taskbar_effects() {
        let legacy: ToolsConfig = serde_json::from_str(r#"{"taskbar":true}"#).unwrap();
        assert!(legacy.taskbar && !legacy.show_speed);
        let mut cfg = crate::config::Config::default();
        cfg.tools.capture_enabled = false;
        cfg.tools.show_speed = true;
        let saved: crate::config::Config =
            serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        assert!(saved.tools.show_speed && !saved.tools.taskbar && !saved.tools.capture_enabled);
        assert!(!saved.restored_defaults().tools.show_speed);
    }
    #[test]
    fn upgrading_preserves_bindings_and_the_capture_switch_gates_the_rack() {
        let mut tools: ToolsConfig = serde_json::from_str(
            r#"{"capture_enabled":true,"rack":{"enabled":true},"hotkeys":{"capture":null}}"#,
        )
        .unwrap();
        assert!(tools.silent_capture);
        assert!(!tools.hide_settings);
        assert!(!tools.auto_save_on_close && !tools.confirm_cancel);
        assert_eq!(tools.toolbar, ToolbarStyle::default());
        assert_eq!(tools.hotkeys[0], None);
        tools.toolbar.move_to(0, 4);
        tools.toolbar.toggle(1);
        tools.capture_enabled = false;
        for &(action, _) in &HOTKEYS {
            assert!(!tools.allows(action));
        }
        assert!(!tools.allows(Action::RackHang));
        assert!(tools.rack.enabled);
        let mut restored: ToolsConfig =
            serde_json::from_value(serde_json::to_value(tools).unwrap()).unwrap();
        assert_eq!(restored, tools);
        restored.capture_enabled = true;
        assert!(restored.allows(Action::RackToggle));
        assert!(!restored.taskbar);
    }

    #[test]
    fn magnifier_inherits_double_control_but_respects_an_explicit_unbind() {
        let slot = DemoKey::Magnifier as usize;
        let empty: ToolsConfig = serde_json::from_str(r#"{"demo_hotkeys":{}}"#).unwrap();
        assert_eq!(
            empty.demo_hotkeys[slot],
            Binding::session(
                windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_CONTROL,
                0
            )
        );
        assert!(empty.demo_hotkeys[slot].is_some());
        let saved: ToolsConfig =
            serde_json::from_str(r#"{"demo_hotkeys":{"cmd_toggle_magnifier":null}}"#).unwrap();
        assert_eq!(saved.demo_hotkeys[slot], None);
        let reopened: ToolsConfig =
            serde_json::from_value(serde_json::to_value(saved).unwrap()).unwrap();
        assert_eq!(reopened.demo_hotkeys[slot], None);
    }

    #[test]
    fn missing_bindings_inherit_but_explicit_null_stays_empty() {
        let c: ToolsConfig =
            serde_json::from_str(r#"{"hotkeys":{"capture":null,"unknown":null}}"#).unwrap();
        assert_eq!(c.hotkeys[0], None);
        assert_eq!(c.hotkeys[1], defaults()[1]);
        let encoded = serde_json::to_value(c).unwrap();
        assert_eq!(encoded["hotkeys"].as_object().unwrap().len(), 19);
        assert_eq!(serde_json::from_value::<ToolsConfig>(encoded).unwrap(), c);
        assert!(c.rack.enabled);
        assert_eq!(c.delay_seconds, 3);
    }
}
