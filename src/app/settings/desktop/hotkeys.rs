//! Capture global shortcuts are independent of Xoop's trigger-linked bindings.
use super::*;
use crate::desktop::{Binding as Chord, DemoKey, HOTKEYS, ToolsConfig};

fn session_key(i: usize) -> Option<DemoKey> {
    DemoKey::ALL.get(i.checked_sub(HOTKEYS.len())?).copied()
}
fn row_key(tools: &ToolsConfig, i: usize) -> Option<Chord> {
    if let Some(key) = session_key(i) {
        tools.demo_hotkeys[key as usize]
    } else {
        tools.hotkeys[i]
    }
}
fn edit_key(tools: &mut ToolsConfig, i: usize) -> &mut Option<Chord> {
    if let Some(key) = session_key(i) {
        &mut tools.demo_hotkeys[key as usize]
    } else {
        &mut tools.hotkeys[i]
    }
}

use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

fn label(i: usize) -> &'static str {
    if let Some(key) = session_key(i) {
        return tr(key.label());
    }
    tr(match HOTKEYS[i].1 {
        "capture" => "区域截图",
        "record" => "屏幕录制",
        "fullscreen_canvas" => "演示画布",
        "capture_fullscreen" => "截取全屏",
        "capture_repeat" => "重复截图",
        "capture_delay" => "延时截图",
        "capture_focused_window" => "截取焦点窗口",
        "quick_pin" => "快速贴屏",
        "open_clipboard" => "打开剪切板",
        "rack_quick_hang" => "快速上绳",
        "rack_toggle" => "显示或隐藏晾衣架",
        "quick_translate" => "快捷翻译",
        "toggle_hotkeys" => "开关热键",
        "show_main" => "开关设置",
        "make_collage" => "图片编辑",
        "open_screenshot_dir" => "打开截图目录",
        "open_history" => "开关历史记录",
        "restore_pin" => "恢复历史贴图",
        "toggle_pins" => "隐藏/显示贴图",
        name => name,
    })
}

#[derive(Default)]
pub(super) struct Editor {
    active: Option<usize>,
    mods: Modifiers,
    held_modifiers: u32,
    pressed: Option<(String, Chord)>,
    pending: Option<(usize, Chord)>,
    selected: std::collections::BTreeSet<usize>,
    anchor: Option<usize>,
}

impl ToolUi {
    pub(in crate::app::settings) fn recording(&self) -> bool {
        self.keys.active.is_some()
    }
}

fn flags(m: Modifiers) -> u32 {
    u32::from(m.platform) * MOD_WIN
        | u32::from(m.control) * MOD_CONTROL
        | u32::from(m.alt) * MOD_ALT
        | u32::from(m.shift) * MOD_SHIFT
}

// Preserve the physical modifiers independently of the wheel's trigger.
fn legends(mods: u32, chord: Option<Chord>) -> Vec<String> {
    let mut keys: Vec<String> = [
        (MOD_WIN, "cmd"),
        (MOD_CONTROL, "ctrl"),
        (MOD_SHIFT, "shift"),
        (MOD_ALT, "alt"),
    ]
    .into_iter()
    .filter(|(bit, _)| mods & bit != 0)
    .map(|(_, key)| key.to_owned())
    .collect();
    keys.sort_by_key(|key| recorder::sort_key(key));
    if chord.is_some_and(|c| c.vk == 0) {
        keys.push("×2".to_owned());
        return keys;
    }
    let key = chord
        .map(|binding| Chord { mods: 0, ..binding }.label().to_lowercase())
        .unwrap_or_default();
    keys.push(if let Some(pad) = key.strip_prefix("num") {
        format!("numpad-{pad}")
    } else {
        key
    });
    keys
}

fn common(c: Chord) -> bool {
    let primary = c.mods & !MOD_SHIFT;
    if primary != MOD_CONTROL && !(cfg!(target_os = "macos") && primary == MOD_WIN) {
        return false;
    }
    if c.mods & MOD_SHIFT != 0 {
        return matches!(c.vk, VK_Z | VK_S | VK_TAB);
    }
    matches!(
        c.vk,
        VK_C | VK_V
            | VK_X
            | VK_Z
            | VK_Y
            | VK_A
            | VK_S
            | VK_F
            | VK_P
            | VK_B
            | VK_I
            | VK_U
            | VK_N
            | VK_O
            | VK_W
            | VK_T
            | VK_TAB
            | VK_R
    )
}

fn window_binding(cfg: &Config, chord: Chord) -> Option<&Binding> {
    cfg.bindings.iter().find(|b| {
        if b.key.is_empty()
            || (!b.bypass_trigger_key && (cfg.trigger.is_empty() || cfg.trigger == "middle-mouse"))
        {
            return false;
        }
        let (mut main, mut modifiers) = (None, 0);
        for key in b.effective_keys(&cfg.trigger) {
            match key {
                "cmd" => modifiers |= MOD_WIN,
                "ctrl" => modifiers |= MOD_CONTROL,
                "shift" => modifiers |= MOD_SHIFT,
                "alt" => modifiers |= MOD_ALT,
                name if main.is_none() => main = Some(name),
                _ => return false,
            }
        }
        main.and_then(|key| Chord::from_key(key, modifiers)) == Some(chord)
    })
}

fn conflict(cfg: &Config, i: usize, chord: Chord) -> Option<String> {
    let action = if let Some(binding) = window_binding(cfg, chord) {
        Settings::binding_label(binding)
    } else {
        let (j, _) = cfg
            .tools
            .hotkeys
            .iter()
            .chain(cfg.tools.demo_hotkeys.iter())
            .enumerate()
            .find(|(j, other)| {
                if *j == i || **other != Some(chord) {
                    return false;
                }
                // The reference deliberately reuses Capture and Record while F3 is open.
                let (global, session) = (i.min(*j), i.max(*j));
                !HOTKEYS.get(global).is_some_and(|(action, _)| {
                    DemoKey::for_global(*action)
                        .is_some_and(|key| session_key(session) == Some(key))
                })
            })?;
        label(j)
    };
    Some(tr("此快捷键已被{}占用。").replace("{}", action))
}

impl Settings {
    pub(in crate::app) fn capture_recording(&self) -> bool {
        self.ui.tools.recording()
    }

    pub(in crate::app::settings) fn cancel_capture_key(&mut self) {
        if !self.demo {
            self.desktop.recording(false);
        }
        self.ui.tools.keys = Editor::default();
    }

    fn listen_capture_key(&mut self, i: usize, pos: Point<Pixels>, cx: &mut Cx) {
        if self.ui.tools.keys.active == Some(i) || self.ui.tools.keys.selected.len() > 1 {
            return;
        }
        self.cancel_recording();
        self.ui.typing = None;
        self.ui.query.clear();
        self.held.clear();
        self.ui.recorder.anchor = pos;
        self.ui.tools.keys.active = Some(i);
        if !self.demo {
            self.monitor = None;
            self.engine.suspend();
            self.desktop.recording(true);
        }
        cx.notify();
    }

    pub(in crate::app::settings) fn capture_modifiers(&mut self, mods: Modifiers, cx: &mut Cx) {
        if self.capture_recording() {
            let editor = &mut self.ui.tools.keys;
            // Releasing Ctrl+Shift one key at a time must not record the
            // last modifier as a standalone double tap.
            editor.held_modifiers |= flags(mods);
            let released = (flags(mods) == 0).then(|| std::mem::take(&mut editor.held_modifiers));
            if let Some(i) = editor.active
                && session_key(i) == Some(DemoKey::Magnifier)
                && editor.pressed.is_none()
                && let Some(chord) = released.and_then(|bits| Chord::session(bits, 0))
            {
                self.commit_capture_key(i, chord, cx);
                return;
            }
            editor.mods = mods;
            cx.notify();
        }
    }

    pub(in crate::app::settings) fn clear_capture_key(&mut self, i: usize, cx: &mut Cx) {
        self.cancel_recording();
        if edit_key(&mut self.cfg.tools, i).take().is_some() {
            self.save(cx);
        }
        cx.notify();
    }

    fn remove_capture_keys(&mut self, cx: &mut Cx) {
        let selected = std::mem::take(&mut self.ui.tools.keys.selected);
        if selected.is_empty() {
            return;
        }
        self.cancel_recording();
        for i in selected {
            *edit_key(&mut self.cfg.tools, i) = None;
        }
        self.save(cx);
    }

    fn reset_capture_keys(&mut self, cx: &mut Cx) {
        self.cancel_recording();
        let defaults = ToolsConfig::default();
        self.cfg.tools.hotkeys = defaults.hotkeys;
        self.cfg.tools.demo_hotkeys = defaults.demo_hotkeys;
        self.save(cx);
    }

    pub(in crate::app::settings) fn capture_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Cx,
    ) -> bool {
        if self.page != DesktopTools || self.ui.tools.tab != Tab::Capture(CapturePage::Hotkeys) {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let mods = flags(event.keystroke.modifiers);
        let keys = &self.ui.tools.keys;
        if let Some(i) = keys.active {
            if !event.is_held && key != "ime" {
                if key == "escape" {
                    self.cancel_recording();
                } else if mods == 0 && matches!(key, "delete" | "backspace") {
                    self.clear_capture_key(i, cx);
                } else if keys.pressed.is_none() {
                    let name = recorder::normalized(key, event.keystroke.modifiers);
                    let key_chord = if session_key(i).is_some()
                        && matches!(name, "\x60" | "grave" | "backquote")
                    {
                        Chord::session(mods, VK_OEM_3)
                    } else {
                        Chord::from_key(name, mods)
                    };
                    if let Some(chord) = key_chord {
                        // RegisterHotKey accepts exactly one primary key.
                        self.ui.recorder.warning = None;
                        self.ui.tools.keys.pressed = Some((key.to_owned(), chord));
                    } else if mods == 0 {
                        self.warn_binding(i, tr("请至少包含一个修饰键。").into(), cx);
                    } else {
                        self.cancel_capture_key();
                        self.warn_binding(
                            i,
                            tr(if cfg!(windows) {
                                "Windows 已保留此快捷键。"
                            } else {
                                "系统已保留此快捷键。"
                            })
                            .into(),
                            cx,
                        );
                    }
                }
            }
        } else if keys.pending.is_some() {
            if key == "escape" {
                self.cancel_recording();
            }
        } else if event.is_held {
            // Repeats of a recorded Ctrl+Q or Ctrl+M cannot quit/minimize Xoop.
        } else if mods == 0 && matches!(key, "delete" | "backspace") && !keys.selected.is_empty() {
            self.remove_capture_keys(cx);
        } else if key == "escape"
            && (!keys.selected.is_empty() || self.ui.recorder.warning.is_some())
        {
            self.cancel_recording();
        } else {
            return false;
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(in crate::app::settings) fn capture_key_up(
        &mut self,
        event: &KeyUpEvent,
        cx: &mut Cx,
    ) -> bool {
        let keys = &self.ui.tools.keys;
        let Some(i) = keys.active else {
            return false;
        };
        cx.stop_propagation();
        let Some((name, chord)) = &keys.pressed else {
            return true;
        };
        if *name != event.keystroke.key {
            return true;
        }
        self.commit_capture_key(i, *chord, cx);
        true
    }

    fn commit_capture_key(&mut self, i: usize, chord: Chord, cx: &mut Cx) {
        self.cancel_capture_key();
        if let Some(msg) = conflict(&self.cfg, i, chord) {
            self.warn_binding(i, msg, cx);
        } else if common(chord) && row_key(&self.cfg.tools, i) != Some(chord) {
            self.ui.tools.keys.pending = Some((i, chord));
        } else {
            *edit_key(&mut self.cfg.tools, i) = Some(chord);
            self.save(cx);
        }
        cx.notify();
    }

    pub(in crate::app::settings) fn capture_confirm_panel(
        &self,
        size: Size<Pixels>,
        cx: &mut Cx,
    ) -> Option<Div> {
        let (i, key) = self.ui.tools.keys.pending?;
        let pos = self.ui.recorder.anchor;
        let panel = column()
            .id("capture-confirm-panel")
            .absolute()
            .left((pos.x - px(136.)).clamp(px(8.), (size.width - px(280.)).max(px(8.))))
            .top(if pos.y < px(165.) {
                pos.y + px(22.)
            } else {
                pos.y - px(145.)
            })
            .w(px(272.))
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(13.))
            .border_1()
            .border_color(self.line())
            .bg(self.tone(0xfafafa, 0x353538))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                s.cancel_recording();
                cx.notify();
            }))
            .child(self.capture_keycaps(key))
            .child(tr("其他应用将无法使用此快捷键。"))
            .child(
                center()
                    .gap(px(8.))
                    .child(
                        self.button(("capture-cancel", i), tr("取消"), cx, |s, cx| {
                            s.cancel_recording();
                            cx.notify();
                        })
                        .bg(self.fill())
                        .flex_1(),
                    )
                    .child(
                        self.button(("capture-use", i), tr("确认"), cx, move |s, cx| {
                            s.cancel_recording();
                            *edit_key(&mut s.cfg.tools, i) = Some(key);
                            s.save(cx)
                        })
                        .bg(self.accent().alpha(0.18))
                        .flex_1(),
                    ),
            );
        Some(div().absolute().inset_0().occlude().child(panel))
    }

    pub(super) fn capture_hotkeys(&self, cx: &mut Cx) -> Div {
        let selected = &self.ui.tools.keys.selected;
        let can_remove = selected
            .iter()
            .any(|&i| row_key(&self.cfg.tools, i).is_some());
        // Capture actions are fixed. Add uses the selection or the first
        // unbound action. Remove clears keys without deleting actions.
        let add_target = match selected.len() {
            0 => self
                .cfg
                .tools
                .hotkeys
                .iter()
                .chain(self.cfg.tools.demo_hotkeys.iter())
                .position(Option::is_none),
            1 => selected.first().copied(),
            _ => None,
        };
        let anchor = std::rc::Rc::new(std::cell::Cell::new(None));
        let origin = anchor.clone();
        let add = self
            .button("add-capture-key", tr("添加"), cx, move |s, cx| {
                if let Some(i) = add_target
                    && let Some(pos) = origin.get()
                {
                    s.listen_capture_key(i, pos, cx);
                }
            })
            .h(px(30.))
            .rounded(px(2.))
            .rounded_tl(px(8.))
            .border_1()
            .border_color(self.line())
            .bg(self.fill())
            .opacity(if add_target.is_some() { 1. } else { 0.5 });
        let remove = self
            .button(
                "remove-capture-key",
                tr("移除"),
                cx,
                Self::remove_capture_keys,
            )
            .h(px(30.))
            .rounded(px(2.))
            .rounded_tr(px(8.))
            .border_1()
            .border_color(self.line())
            .bg(rgb(0xff453a).alpha(0.16))
            .opacity(if can_remove { 1. } else { 0.5 });
        let reset = self
            .button(
                "reset-capture-keys",
                tr("重置"),
                cx,
                Self::reset_capture_keys,
            )
            .h(px(30.))
            .rounded(px(8.))
            .border_1()
            .border_color(self.line())
            .bg(self.fill())
            .tooltip(tr("恢复默认设置"));
        let header = div()
            .flex()
            .p(px(4.))
            .gap(px(4.))
            .child(add)
            .child(remove)
            .child(div().flex_1())
            .child(reset);
        let mut list = self.group().child(header);
        let mut demo = self.group();
        let mut capture = self.group();
        for i in 0..HOTKEYS.len() + DemoKey::ALL.len() {
            let row = self.hotkey_row(i, cx).when(add_target == Some(i), |row| {
                let anchor = anchor.clone();
                row.on_children_prepainted(move |children, _, _| {
                    anchor.set(children.last().map(|b| b.center()));
                })
            });
            if session_key(i) == Some(DemoKey::ScrollOffset) {
                capture = capture.child(row);
            } else if session_key(i).is_some() {
                if i > HOTKEYS.len() {
                    demo = demo.child(self.separator());
                }
                demo = demo.child(row);
            } else {
                list = list.child(self.separator()).child(row);
            }
        }
        stack()
            .gap(px(12.))
            .child(self.section(tr("快捷键"), list))
            .child(self.section(tr("截图"), capture))
            .child(self.section(tr("演示画布"), demo))
    }

    fn delay_field(&self, cx: &mut Cx) -> Div {
        let seconds = self.cfg.tools.delay_seconds;
        let mut field = center().gap(px(2.)).flex_none();
        for (i, key) in ["−", "+"].into_iter().enumerate() {
            if i == 1 {
                field = field.child(
                    center()
                        .w(px(32.))
                        .text_size(px(11.))
                        .child(format!("{seconds}{}", tr("秒"))),
                );
            }
            field = field.child(
                self.button(("capture-delay", i), key, cx, move |s, cx| {
                    let seconds = &mut s.cfg.tools.delay_seconds;
                    *seconds = if i == 0 {
                        seconds.saturating_sub(1)
                    } else {
                        seconds.saturating_add(1)
                    }
                    .clamp(1, 13);
                    s.save(cx)
                })
                .flex_none()
                .w(px(22.))
                .h(px(24.))
                .bg(self.fill()),
            )
        }
        field
    }

    pub(super) fn capture_keycaps(&self, key: Chord) -> Div {
        center()
            .gap(px(4.))
            .flex_none()
            .children(key.platform_label().split('+').map(|name| {
                self.key_plate()
                    .flex_none()
                    .px(px(5.))
                    .child(name.to_owned())
            }))
    }

    fn hotkey_row(&self, i: usize, cx: &mut Cx) -> Div {
        let keys = &self.ui.tools.keys;
        let recording = keys.active == Some(i);
        let chord = if recording {
            keys.pressed.as_ref().map(|(_, key)| *key)
        } else {
            row_key(&self.cfg.tools, i)
        };
        let mods = chord.map_or_else(|| if recording { flags(keys.mods) } else { 0 }, |c| c.mods);
        let caps = legends(mods, chord);
        let duplicate = !recording && chord.is_some_and(|c| conflict(&self.cfg, i, c).is_some());
        let trigger = self
            .shortcut_recorder(
                ("capture-key", i),
                caps.iter().map(String::as_str),
                recording,
                duplicate,
                false,
                Self::listen_capture_key,
                cx,
            )
            .flex_none()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    s.open_key_menu(i, e.position, cx);
                }),
            )
            .when(duplicate, |d| {
                d.on_hover(cx.listener(move |s, hover: &bool, w, cx| {
                    if *hover {
                        s.ui.recorder.anchor = w.mouse_position();
                        s.warn_binding(i, tr("此按键组合与已有快捷键冲突。").into(), cx)
                    }
                }))
            });
        let path = match HOTKEYS.get(i).map_or(ToolAction::Demo, |row| row.0) {
            ToolAction::Focused => "M3 5h18v14H3ZM3 9h18M6 7h1",
            ToolAction::QuickPin | ToolAction::RestorePin => action_path(ToolAction::Pin),
            ToolAction::TogglePins => {
                "M2 12Q12 -1 22 12Q12 25 2 12ZM9 12a3 3 0 1 0 6 0a3 3 0 1 0-6 0"
            }
            ToolAction::ToggleHotkeys => "M2 5h20v14H2ZM5 9h1M9 9h1M13 9h1M17 9h1M7 15h10",
            ToolAction::Settings => "M3 7h5M12 7h9M3 17h9M16 17h5M8 5h4v4H8ZM12 15h4v4h-4Z",
            action => action_path(action),
        };
        let title = center()
            .flex_1()
            .min_w_0()
            .justify_start()
            .gap(px(8.))
            .child(symbol(
                "",
                path,
                if self.cfg.dark { 0xe0e0e5 } else { 0x515155 },
                16.,
            ))
            .child(div().truncate().child(label(i)))
            .tooltip(label(i));
        self.shortcut_list_row(("capture-item", i), keys.selected.contains(&i))
            .child(title)
            .when(
                HOTKEYS.get(i).is_some_and(|row| row.1 == "capture_delay"),
                |d| d.child(self.delay_field(cx)),
            )
            .child(trigger)
            .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                let editor = &mut s.ui.tools.keys;
                editor.anchor =
                    pages::select_rows(&mut editor.selected, editor.anchor, i, event.modifiers());
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_executor::LocalExecutor;
    use std::rc::Rc;

    fn press(s: &mut Settings, cx: &mut App, key: &str, modifiers: Modifiers) {
        let e = KeyDownEvent {
            keystroke: Keystroke {
                key: key.into(),
                key_char: None,
                modifiers,
            },
            is_held: false,
        };
        assert!(s.recorder_key(&e, cx));
        s.capture_key_up(
            &KeyUpEvent {
                keystroke: e.keystroke,
            },
            cx,
        );
    }

    #[test]
    fn demo_rows_reuse_global_defaults_and_can_be_rebound_independently() {
        let owner = Settings::test_window(Config::default());
        let executor = Rc::new(LocalExecutor::new());
        let mut cx = App::new(&owner, &executor);
        let mut s = owner.borrow_mut();
        s.show_desktop_tools(&mut cx);
        s.ui.tools.tab = Tab::Capture(CapturePage::Hotkeys);
        let global = s.cfg.tools.hotkeys;
        let row = |key: DemoKey| HOTKEYS.len() + key as usize;
        for key in DemoKey::ALL {
            if let Some(chord) = key.default_binding() {
                assert!(conflict(&s.cfg, row(key), chord).is_none());
            }
        }
        let i = row(DemoKey::Snapshot);
        s.listen_capture_key(i, Point::default(), &mut cx);
        press(&mut s, &mut cx, "f24", Modifiers::alt());
        let chord = Chord::from_key("f24", MOD_ALT).unwrap();
        assert_eq!(row_key(&s.cfg.tools, i), Some(chord));
        assert!(conflict(&s.cfg, row(DemoKey::Magnifier), chord).is_some());
        s.clear_capture_key(row(DemoKey::Toolbar), &mut cx);
        let saved = serde_json::to_string(&s.cfg.tools).unwrap();
        let tools: ToolsConfig = serde_json::from_str(&saved).unwrap();
        assert_eq!(tools.hotkeys, global);
        assert!(saved.contains("cmd_demo_snapshot"));
        assert_eq!(tools.demo_hotkeys, s.cfg.tools.demo_hotkeys);
        assert_eq!(row_key(&tools, row(DemoKey::Toolbar)), None);
        s.reset_capture_keys(&mut cx);
        assert_eq!(
            s.cfg.tools.demo_hotkeys,
            ToolsConfig::default().demo_hotkeys
        );
        assert_eq!(s.cfg.tools.hotkeys, global);
    }

    #[test]
    fn hotkeys_cancel_clear_refuse_duplicates_and_reset_in_isolation() {
        let owner = Settings::test_window(Config::default());
        let executor = Rc::new(LocalExecutor::new());
        let mut cx = App::new(&owner, &executor);
        let mut s = owner.borrow_mut();
        s.show_desktop_tools(&mut cx);
        s.ui.tools.tab = Tab::Capture(CapturePage::Hotkeys);
        s.cfg.tools.delay_seconds = 12;
        let original = s.cfg.tools;
        let bindings = s.cfg.bindings.clone();
        let plain = Modifiers::default();
        s.listen_capture_key(0, Point::default(), &mut cx);
        assert!(s.ui.editing() && s.recording.is_none());
        press(&mut s, &mut cx, "escape", plain);
        assert_eq!(s.cfg.tools, original);
        assert!(!s.ui.editing());
        s.listen_capture_key(0, Point::default(), &mut cx);
        press(&mut s, &mut cx, "f2", plain);
        assert!(
            s.ui.recorder
                .warning
                .as_ref()
                .is_some_and(|(_, msg, _)| msg.contains(label(1)))
        );
        assert_eq!(s.cfg.tools, original);
        assert!(!s.capture_recording());
        s.listen_capture_key(0, Point::default(), &mut cx);
        press(&mut s, &mut cx, "backspace", plain);
        assert_eq!(s.cfg.tools.hotkeys[0], None);
        s.listen_capture_key(4, Point::default(), &mut cx);
        press(&mut s, &mut cx, "f24", Modifiers::alt());
        assert_eq!(s.cfg.tools.hotkeys[4], Chord::from_key("f24", MOD_ALT));
        assert!(s.cfg.tools.hotkeys[4].is_some());
        s.reset_capture_keys(&mut cx);
        assert_eq!(s.cfg.tools, original);
        assert_eq!(s.cfg.bindings, bindings);
    }

    #[test]
    fn commit_waits_for_the_recorded_key_and_keeps_trigger_modifiers() {
        let owner = Settings::test_window(Config::default());
        let executor = Rc::new(LocalExecutor::new());
        let mut cx = App::new(&owner, &executor);
        let mut s = owner.borrow_mut();
        s.open_capture_settings(false, &mut cx);
        let before = s.cfg.tools;
        let mods = Modifiers {
            platform: true,
            shift: true,
            ..Default::default()
        };
        let stroke = |k: &str| Keystroke {
            key: k.into(),
            key_char: None,
            modifiers: mods,
        };
        s.listen_capture_key(0, Point::default(), &mut cx);
        assert!(s.recorder_key(
            &KeyDownEvent {
                keystroke: stroke("f8"),
                is_held: false
            },
            &mut cx
        ));
        assert_eq!(s.cfg.tools, before);
        assert!(s.capture_key_up(
            &KeyUpEvent {
                keystroke: stroke("q")
            },
            &mut cx
        ));
        assert_eq!(s.cfg.tools, before);
        assert!(s.capture_key_up(
            &KeyUpEvent {
                keystroke: stroke("f8")
            },
            &mut cx
        ));
        let chord = Chord::from_key("f8", MOD_WIN | MOD_SHIFT);
        assert_eq!(s.cfg.tools.hotkeys[0], chord);
        assert_eq!(legends(MOD_WIN | MOD_SHIFT, chord), ["cmd", "shift", "f8"]);
        let windows = s.cfg.bindings.clone();
        s.listen_capture_key(0, Point::default(), &mut cx);
        press(&mut s, &mut cx, "left", mods);
        assert_eq!(s.cfg.tools.hotkeys[0], chord);
        assert_eq!(s.cfg.bindings, windows);
        assert!(s.ui.recorder.warning.is_some());
    }

    #[test]
    fn reserved_and_common_keys_do_not_silently_replace_a_binding() {
        let owner = Settings::test_window(Config::default());
        let executor = Rc::new(LocalExecutor::new());
        let mut cx = App::new(&owner, &executor);
        let mut s = owner.borrow_mut();
        s.show_desktop_tools(&mut cx);
        s.ui.tools.tab = Tab::Capture(CapturePage::Hotkeys);
        let original = s.cfg.tools;
        s.listen_capture_key(0, Point::default(), &mut cx);
        press(&mut s, &mut cx, "a", Modifiers::default());
        assert!(s.capture_recording());
        press(&mut s, &mut cx, "f4", Modifiers::alt());
        assert!(s.ui.recorder.warning.is_some());
        assert!(!s.capture_recording());
        s.listen_capture_key(0, Point::default(), &mut cx);
        press(&mut s, &mut cx, "c", Modifiers::control());
        assert!(s.ui.tools.keys.pending.is_some());
        press(&mut s, &mut cx, "escape", Modifiers::default());
        s.listen_capture_key(0, Point::default(), &mut cx);
        s.finish_window_input(&mut cx);
        assert!(!s.capture_recording() && !s.ui.editing());
        s.listen_capture_key(0, Point::default(), &mut cx);
        s.select_page(Page::Keys, &mut cx);
        assert!(!s.capture_recording() && !s.ui.editing());
        assert_eq!(s.cfg.tools, original);
    }
}
