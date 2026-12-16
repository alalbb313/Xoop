use super::*;
use crate::config::{KEYBIND_LIMIT, MODIFIERS, trigger_modifier, valid_key};
use crate::i18n::tr;
use std::time::Instant;

#[cfg(target_os = "macos")]
mod native;

#[derive(Default)]
pub(super) struct Recorder {
    #[cfg(target_os = "macos")]
    monitor: Option<native::LocalKeys>,
    #[cfg(target_os = "windows")]
    pub(super) trigger: actions::WindowsTrigger,
    #[cfg(target_os = "windows")]
    _side_sampler: Option<Task<()>>,
    #[cfg(not(target_os = "macos"))]
    interceptor: Option<Subscription>,
    #[cfg(not(target_os = "macos"))]
    menu: Option<(usize, Point<Pixels>)>,
    anchor: Point<Pixels>,
    warning: Option<(usize, String, Instant)>,
}

fn normalized(key: &str, mods: Modifiers) -> &str {
    match key {
        "+" => "=",
        "_" => "-",
        "|" => "\\",
        "numpad-enter" => "enter",
        "home" if mods.function => "left",
        "end" if mods.function => "right",
        "pageup" if mods.function => "up",
        "pagedown" if mods.function => "down",
        "delete" if mods.function => "backspace",
        _ => key,
    }
}

fn capture_key(
    held: &mut Vec<String>,
    key: &str,
    m: Modifiers,
    trigger: &str,
    bypass: bool,
) -> bool {
    let base = normalized(key, m);
    if !valid_key(base) {
        return true;
    }
    // Function is also set by AppKit on plain arrow, help and function keys.
    let special = matches!(
        key,
        "up" | "down" | "left" | "right" | "backspace" | "insert"
    ) || key
        .strip_prefix('f')
        .is_some_and(|n| n.parse::<u8>().is_ok());
    let mut next = held.clone();
    if !next.iter().any(|k| k == base) {
        next.push(base.to_owned());
    }
    for (name, pressed) in MODIFIERS.into_iter().zip([
        m.platform,
        m.shift,
        m.alt,
        m.control,
        m.function && !special,
    ]) {
        if pressed
            && (bypass
                || !trigger
                    .split('+')
                    .filter_map(trigger_modifier)
                    .any(|k| k == name))
            && !next.iter().any(|k| k == name)
        {
            next.push(name.to_owned());
        }
    }
    if next.len() > KEYBIND_LIMIT {
        return false;
    }
    *held = next;
    true
}

fn special_caption(name: &str) -> Option<String> {
    let caption = match name {
        "space" => "␣",
        "enter" => "↩",
        "tab" => "⇥",
        "escape" => "⎋",
        "insert" => "?⃝",
        key if key.starts_with("numpad-") => {
            let symbol = match key {
                "numpad-clear" => "☒".into(),
                "numpad-divide" => "/".into(),
                "numpad-multiply" => "*".into(),
                "numpad-enter" => "↩".into(),
                _ => key_label(key),
            };
            return Some(format!("{symbol}\u{20e3}"));
        }
        _ => return None,
    };
    Some(caption.into())
}

pub(super) fn key_caption(name: &str, _cx: &Cx) -> String {
    if let Some(text) = special_caption(name) {
        return text;
    }
    #[cfg(target_os = "macos")]
    if name.len() == 1
        && let Some(code) = platform::key_code(name)
        && let Some(text) = native::layout_character(code, _cx.keyboard_layout().id())
    {
        return text;
    }
    key_label(name)
}

fn sort_key(name: &str) -> (bool, u16) {
    #[cfg(target_os = "macos")]
    let order = platform::key_code(name).unwrap_or(255);
    #[cfg(not(target_os = "macos"))]
    let order = match name {
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        other => MODIFIERS.iter().position(|k| *k == other).unwrap_or(99) as u16,
    };
    (!MODIFIERS.contains(&name), order)
}

impl Settings {
    pub(in crate::app) fn cancel_recording(&mut self) {
        #[cfg(target_os = "windows")]
        if self.ui.sheet == Some(Sheet::Trigger) {
            // A modifier released in another window must not be committed on return.
            self.close();
        }
        if self.recording.take().is_some() {
            self.held.clear();
        }
        self.ui.recorder = Recorder::default();
    }
    #[cfg(target_os = "windows")]
    pub(super) fn begin_trigger_recording(&mut self, cx: &mut Cx) {
        self.cancel_recording();
        self.monitor = None;
        self.engine.suspend();
        // GPUI only reports the first press and last release within each
        // modifier family. The extra sampling lives only as long as this sheet.
        self.ui.recorder._side_sampler = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep = this.update(cx, |s, cx| {
                    if !s.active || s.ui.sheet != Some(Sheet::Trigger) {
                        return false;
                    }
                    let before = s.ui.query.len();
                    if !s
                        .ui
                        .recorder
                        .trigger
                        .record_other_sides(&mut s.ui.query, platform::recording_key_down)
                    {
                        s.reject_trigger();
                        cx.notify();
                        return false;
                    }
                    if before != s.ui.query.len() {
                        cx.notify();
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        }));
        // GPUI routes Ctrl-Q and Ctrl-M before the settings key-down handler.
        // Leave the synthetic modifier-only release to modifiers_changed.
        let view = cx.weak_entity();
        self.ui.recorder.interceptor = Some(cx.intercept_keystrokes(move |e, w, app| {
            if !w.is_window_active() || !e.keystroke.modifiers.modified() {
                return;
            }
            let _ = view.update(app, |s, cx| {
                if s.ui.sheet == Some(Sheet::Trigger) {
                    cx.stop_propagation();
                    match e.keystroke.key.as_str() {
                        "escape" => s.close(),
                        "delete" | "backspace" => {
                            s.cfg.trigger.clear();
                            s.close();
                            s.save(cx);
                        }
                        _ => s.reject_trigger(),
                    }
                    cx.notify();
                }
            });
        }));
    }

    fn begin_recording(&mut self, i: usize, pos: Point<Pixels>, cx: &mut Cx) {
        if self.recording == Some(i) || self.ui.key_selection.len() > 1 {
            return;
        }
        self.close();
        self.cancel_recording();
        self.held.clear();
        self.monitor = None;
        self.engine.suspend();
        self.recording = Some(i);
        #[cfg(not(target_os = "macos"))]
        {
            // Capture before the app can route e.g. Ctrl-Q to Quit.
            let view = cx.weak_entity();
            self.ui.recorder.interceptor = Some(cx.intercept_keystrokes(move |e, w, app| {
                if !w.is_window_active() {
                    return;
                }
                let _ = view.update(app, |s, cx| {
                    if s.recording.is_some() {
                        cx.stop_propagation();
                        let k = &e.keystroke;
                        s.input_key(&k.key, k.modifiers, cx);
                    }
                });
            }));
        }
        self.ui.recorder.anchor = pos;
        #[cfg(target_os = "macos")]
        {
            self.ui.recorder.monitor = native::LocalKeys::start(cx);
        }
        cx.notify();
    }

    fn warn_binding(&mut self, i: usize, message: String, cx: &mut Cx) {
        self.ui.recorder.warning = Some((i, message, Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |s, cx| {
                if s.ui
                    .recorder
                    .warning
                    .as_ref()
                    .is_some_and(|(_, _, start)| start.elapsed() >= Duration::from_secs(4))
                {
                    s.ui.recorder.warning = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn input_key(&mut self, k: &str, mods: Modifiers, cx: &mut Cx) {
        let Some(i) = self.recording else {
            return;
        };
        if k == "escape" {
            self.cancel_recording();
            cx.notify();
            return;
        }
        let bypass = self.cfg.bindings[i].bypass_trigger_key;
        self.ui.recorder.warning = None;
        if !capture_key(&mut self.held, k, mods, &self.cfg.trigger, bypass) {
            self.warn_binding(i, tr("一个快捷键最多可包含 6 个按键。").into(), cx);
        }
        cx.notify();
    }

    fn commit_keys(&mut self, cx: &mut Cx) {
        let Some(i) = self.recording.take() else {
            return;
        };
        #[cfg(target_os = "macos")]
        {
            self.ui.recorder.monitor = None;
        }
        let mut keys = std::mem::take(&mut self.held);
        cx.notify();
        if keys.is_empty() || i >= self.cfg.bindings.len() {
            return;
        }
        keys.sort_by_key(|k| sort_key(k));
        let mut candidate = self.cfg.bindings[i].clone();
        if candidate.bypass_trigger_key && !keys.iter().any(|k| MODIFIERS.contains(&k.as_str())) {
            self.warn_binding(i, tr("请至少包含一个修饰键。").into(), cx);
            return;
        }
        candidate.key = keys.join("+");
        candidate.left_command = false;
        self.apply_binding(i, candidate, cx);
    }
    fn apply_binding(&mut self, i: usize, candidate: Binding, cx: &mut Cx) {
        if let Some(other) = self.cfg.conflict_for(i, &candidate) {
            let name = match other.action {
                Action::Custom if other.name.is_none() => tr("另一个快捷键"),
                Action::Stash if other.name.is_none() => tr("另一个收纳快捷键"),
                _ => Self::binding_label(other),
            };
            self.warn_binding(i, tr("此快捷键已被{}占用。").replace("{}", name), cx);
            return;
        }
        if !candidate.bypass_trigger_key
            && !candidate.key.is_empty()
            && crate::config::chord_identity(&candidate.key).is_none()
        {
            self.warn_binding(i, tr("一个快捷键最多可包含 6 个按键。").into(), cx);
            return;
        }
        self.cfg.bindings[i] = candidate;
        self.save(cx);
    }
    pub(super) fn recorder_key(&mut self, e: &KeyDownEvent, cx: &mut Cx) -> bool {
        #[cfg(not(target_os = "macos"))]
        if self.ui.recorder.menu.take().is_some() {
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        if self.recording.is_none() {
            return false;
        }
        cx.stop_propagation();
        if !e.is_held {
            self.input_key(&e.keystroke.key, e.keystroke.modifiers, cx);
        }
        true
    }
    pub(super) fn key_up(&mut self, e: &KeyUpEvent, _: &mut Window, cx: &mut Cx) {
        if self.recording.is_some() {
            cx.stop_propagation();
            self.commit_keys(cx);
        } else {
            self.held.retain(|k| k != &e.keystroke.key);
        }
    }

    fn link_action(&mut self, i: usize, clear: bool, cx: &mut Cx) {
        let Some(mut item) = self.cfg.bindings.get(i).cloned() else {
            return;
        };
        if clear {
            item.key.clear();
            item.bypass_trigger_key = false;
            item.left_command = false;
        } else {
            item.toggle_link(&self.cfg.trigger);
        }
        self.apply_binding(i, item, cx);
    }

    fn open_key_menu(&mut self, i: usize, pos: Point<Pixels>, cx: &mut Cx) {
        self.cancel_recording();
        self.ui.recorder.anchor = pos;
        #[cfg(target_os = "macos")]
        native::menu(i, self.cfg.bindings[i].bypass_trigger_key, cx);
        #[cfg(not(target_os = "macos"))]
        {
            self.ui.recorder.menu = Some((i, pos));
        }
        cx.notify();
    }

    pub(super) fn combination(&self, i: usize, bound_keys: &[&str], cx: &mut Cx) -> Stateful<Div> {
        let b = &self.cfg.bindings[i];
        let rec = self.recording == Some(i);
        let mut keys: Vec<&str> = if rec {
            self.held.iter().map(String::as_str).collect()
        } else {
            b.key.split('+').collect()
        };
        if keys.is_empty() {
            keys.push("");
        }
        keys.sort_by_key(|k| sort_key(k));
        let hover = self.selection();
        let duplicate = !rec && self.cfg.conflict_for(i, b).is_some();
        let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
        let capture = bounds.clone();
        let mut recorder = center()
            .on_children_prepainted(move |children, _, _| {
                if let (Some(first), Some(last)) = (children.first(), children.last()) {
                    capture.set(Some(point(
                        (first.left() + last.right()) / 2.,
                        first.center().y,
                    )));
                }
            })
            .id(("record", i))
            .gap(px(4.))
            .rounded(px(8.))
            .hover(move |d| d.bg(hover))
            .when(duplicate, |d| d.opacity(0.5))
            .children(
                keys.into_iter()
                    .map(|k| self.keycap(b.key_legend(k), rec, b.left_command, cx)),
            )
            .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                s.begin_recording(i, bounds.get().unwrap_or_else(|| e.position()), cx);
            }));
        if rec
            || self
                .ui
                .recorder
                .warning
                .as_ref()
                .is_some_and(|(n, _, _)| *n == i)
        {
            recorder = recorder.on_mouse_down_out(cx.listener(|s, _, _, cx| {
                s.cancel_recording();
                cx.notify();
            }));
        }
        if let Some((n, _, t)) = &self.ui.recorder.warning
            && *n == i
        {
            let elapsed = t.elapsed().as_secs_f32();
            if elapsed < 0.36 {
                recorder = recorder.relative().left(px(5. * (elapsed * 35.).sin()));
            }
        }
        center()
            .id(("chord", i))
            .flex_none()
            .gap(px(6.))
            .when(!b.bypass_trigger_key && !bound_keys.is_empty(), |d| {
                d.child(
                    center()
                        .h(px(27.))
                        .when(!cfg!(target_os = "macos"), |d| d.px(px(5.)))
                        .when(cfg!(target_os = "macos"), |d| {
                            d.w(px(25. + 17. * bound_keys.len().saturating_sub(1) as f32))
                        })
                        .gap(px(3.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(self.line())
                        .bg(self.fill())
                        .children(bound_keys.iter().map(|key| self.trigger_icon(key, 11.))),
                )
                .child(center().w(px(15.)).child(symbol(
                    "plus",
                    "M3 12H21M12 3V21",
                    if self.cfg.dark { 0xb9babc } else { 0x6e6e72 },
                    11.,
                )))
            })
            .child(recorder)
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
                        s.warn_binding(i, tr("此按键组合与已有快捷键冲突。").into(), cx);
                    }
                }))
            })
    }
    pub(super) fn recorder_panel(
        &mut self,
        size: Size<Pixels>,
        w: &mut Window,
        _cx: &mut Cx,
    ) -> Option<Div> {
        #[cfg(target_os = "macos")]
        if self.recording.is_none() {
            self.ui.recorder.monitor = None;
        }
        #[cfg(not(target_os = "macos"))]
        if self.recording.is_none() && self.ui.sheet != Some(Sheet::Trigger) {
            self.ui.recorder.interceptor = None;
        }
        #[cfg(not(target_os = "macos"))]
        if let Some((i, p)) = self.ui.recorder.menu
            && let Some(b) = self.cfg.bindings.get(i)
        {
            let title = if b.bypass_trigger_key {
                tr("关联触发键")
            } else {
                tr("解除与触发键的关联")
            };
            let mut menu = column()
                .absolute()
                .left((size.width - px(188.)).min(p.x))
                .top((size.height - px(68.)).min(p.y))
                .w(px(184.))
                .p(px(5.))
                .rounded(px(10.))
                .shadow_lg()
                .bg(self.tone(0xfafafa, 0x353538))
                .on_mouse_down_out(_cx.listener(|s, _, _, cx| {
                    s.ui.recorder.menu = None;
                    cx.notify();
                }));
            for (clear, label) in [(false, title), (true, tr("清空快捷键"))] {
                menu = menu.child(
                    self.button(
                        ("menu-key", usize::from(clear)),
                        label,
                        _cx,
                        move |s, cx| {
                            s.ui.recorder.menu = None;
                            s.link_action(i, clear, cx)
                        },
                    )
                    .justify_start()
                    .pl(px(8.))
                    .h(px(26.)),
                );
            }
            return Some(menu);
        }
        let (_, msg, t) = self.ui.recorder.warning.as_ref()?;
        if t.elapsed() < Duration::from_millis(365) {
            w.request_animation_frame();
        }
        let pos = self.ui.recorder.anchor;
        let width = (msg.chars().count() as f32 * 12. + 32.).clamp(154., 315.);
        let x =
            (f32::from(pos.x) - width / 2.).clamp(8., (f32::from(size.width) - width - 8.).max(8.));
        let below = pos.y < px(95.);
        let y = if below {
            pos.y + px(25.)
        } else {
            pos.y - px(65.)
        };
        let bg = self.tone(0xf6f6f7, 0x414144);
        let arrow = canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let mut path = PathBuilder::fill();
                let top = bounds.top();
                let bottom = bounds.bottom();
                let (base, tip) = if below { (bottom, top) } else { (top, bottom) };
                path.move_to(point(bounds.left(), base));
                path.line_to(point(bounds.center().x, tip));
                path.line_to(point(bounds.right(), base));
                path.close();
                if let Ok(p) = path.build() {
                    w.paint_path(p, bg);
                }
            },
        )
        .absolute()
        .left((pos.x - px(x + 11.)).clamp(px(8.), px(width - 28.)))
        .w(px(20.))
        .h(px(10.))
        .when(below, |d| d.top(px(-9.)))
        .when(!below, |d| d.bottom(px(-9.)));
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(y)
                .w(px(width))
                .text_center()
                .text_size(px(13.))
                .p(px(12.))
                .shadow_lg()
                .rounded(px(13.))
                .border_1()
                .border_color(self.line())
                .bg(bg)
                .child(arrow)
                .child(msg.clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Modifiers, capture_key, special_caption};
    #[test]
    fn keycap_symbols_distinguish_keypad_from_main_keyboard() {
        assert_eq!(special_caption("enter").as_deref(), Some("↩"));
        assert_eq!(special_caption("space").as_deref(), Some("␣"));
        assert_eq!(special_caption("numpad-5").as_deref(), Some("5\u{20e3}"));
        assert_eq!(
            special_caption("numpad-divide").as_deref(),
            Some("/\u{20e3}")
        );
        assert_eq!(special_caption("5"), None);
    }

    #[test]
    fn shifted_window_keys_record_the_physical_key_without_trigger_modifiers() {
        let mods = Modifiers {
            shift: true,
            platform: true,
            ..Default::default()
        };
        for (text, key) in [("_", "-"), ("+", "="), ("|", "\\")] {
            let mut keys = Vec::new();
            assert!(capture_key(
                &mut keys,
                text,
                mods,
                "left-shift+left-command",
                false
            ));
            assert_eq!(keys, [key]);
        }
    }

    #[test]
    fn recorder_keeps_modifiers_without_the_trigger_and_normalizes_fn() {
        let mut keys = Vec::new();
        let mods = Modifiers {
            shift: true,
            control: true,
            ..Default::default()
        };
        assert!(capture_key(&mut keys, "a", mods, "left-control", false));
        assert_eq!(keys, ["a", "shift"]);
        keys.clear();
        assert!(capture_key(&mut keys, "a", mods, "left-control", true));
        assert_eq!(keys, ["a", "shift", "ctrl"]);
        keys.clear();
        let function = Modifiers {
            function: true,
            ..Default::default()
        };
        assert!(capture_key(&mut keys, "home", function, "fn", false));
        assert!(capture_key(&mut keys, "f12", function, "left-alt", false));
        assert!(capture_key(
            &mut keys,
            "numpad-enter",
            function,
            "fn",
            false
        ));
        assert_eq!(keys, ["left", "f12", "enter"]);
    }
    #[test]
    fn capture_overflow_keeps_the_first_six_keys() {
        let mut keys = vec![];
        for k in ["a", "s", "d", "f", ";", "/"] {
            assert!(capture_key(&mut keys, k, Modifiers::default(), "", false));
        }
        assert!(!capture_key(
            &mut keys,
            "f19",
            Modifiers::default(),
            "",
            false
        ));
        assert_eq!(keys, ["a", "s", "d", "f", ";", "/"]);
    }
}
