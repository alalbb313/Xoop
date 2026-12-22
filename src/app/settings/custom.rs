use super::*;
use crate::i18n::tr;
use crate::{custom::ActionSettings, engine::Visual};

const TRACK: f32 = 374.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Number {
    X,
    Y,
    Width,
    Height,
}
impl Number {
    fn label(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::Y => "Y",
            Self::Width => tr("宽度"),
            Self::Height => tr("高度"),
        }
    }
    fn value(self, action: &ActionSettings) -> f64 {
        match self {
            Self::X => action.x_point,
            Self::Y => action.y_point,
            Self::Width => action.width,
            Self::Height => action.height,
        }
    }
    fn set(self, action: &mut ActionSettings, input: f64) {
        if !input.is_finite() || input < 0. {
            return;
        }
        let number = if action.unit == 0 {
            input.trunc()
        } else {
            (input * 1000.).trunc() / 1000.
        };
        if number > f64::from(f32::MAX) {
            return;
        }
        match self {
            Self::X => action.x_point = number,
            Self::Y => action.y_point = number,
            Self::Width => action.width = number,
            Self::Height => action.height = number,
        }
    }
}

pub(super) struct Editor {
    binding: usize,
    step: Option<usize>,
    stash: bool,
    draft: ActionSettings,
    screen: platform::Screen,
    size_tab: bool,
    preview: bool,
    editing_name: bool,
    typing: Option<Number>,
    dragging: Option<Number>,
    text: String,
}

impl Editor {
    fn finish_input(&mut self) {
        self.editing_name = false;
        self.typing = None;
        self.text.clear();
        self.dragging = None;
    }

    fn set_pixels(&mut self, pixels: bool) {
        self.draft.unit = u8::from(!pixels);
        if !pixels {
            let a = &mut self.draft;
            for value in [&mut a.x_point, &mut a.y_point, &mut a.width, &mut a.height] {
                *value = value.clamp(0., 100.);
            }
        }
    }

    fn limit(&self, n: Number) -> f64 {
        if self.draft.unit == 1 {
            100.
        } else if matches!(n, Number::X | Number::Width) {
            f64::from(self.screen.bounds.w.max(1.))
        } else {
            f64::from(self.screen.bounds.h.max(1.))
        }
    }

    fn drag(&mut self, n: Number, x: Pixels, w: &Window) {
        let mid = w.viewport_size().width / 2.;
        let fraction = ((x - mid) / (TRACK - 20.) + 0.5).clamp(0., 1.);
        let value = self.limit(n) * f64::from(fraction);
        n.set(&mut self.draft, value);
    }

    fn store(&self, binding: &mut Binding) {
        if let Some(step) = self.step {
            let Some(cycle) = &binding.cycle else {
                return;
            };
            if step >= cycle.len() {
                return;
            }
            binding.cycle_settings.resize(cycle.len(), None);
            binding.cycle_settings[step] = Some(self.draft.clone());
        } else {
            binding.name.clone_from(&self.draft.name);
            binding.settings = Some(self.draft.clone());
        }
    }
}

impl Settings {
    pub(super) fn open_custom(&mut self, target: Target, action: Action, cx: &mut Cx) {
        let (binding, step) = match target {
            Target::Binding(i) => (i, None),
            Target::Cycle(i) if self.page == Keys => {
                let Some(parent) = self.ui.selected else {
                    return;
                };
                (parent, Some(i))
            }
            _ => {
                if action == Action::Custom {
                    self.open(Sheet::Frame);
                }
                return;
            }
        };
        let Some(row) = self.cfg.bindings.get(binding) else {
            return;
        };
        let stash = action == Action::Stash;
        let mut draft = row
            .settings_at(step.unwrap_or_default())
            .cloned()
            .unwrap_or_else(|| {
                if stash {
                    ActionSettings::stash()
                } else {
                    ActionSettings::default()
                }
            });
        if step.is_none() && row.name.is_some() {
            draft.name.clone_from(&row.name);
        }
        if stash {
            if !matches!(draft.anchor, 0 | 2 | 3 | 4 | 6 | 7) {
                draft.anchor = 0;
            }
            draft.size_mode = draft.size_mode.min(1);
            draft.position_mode = 0;
        }
        let fallback = Rect::new(0., 0., 1440., 900.);
        let screen = platform::screens()
            .ok()
            .and_then(|v| v.into_iter().next())
            .unwrap_or(platform::Screen {
                bounds: fallback,
                work: fallback,
            });
        self.open(Sheet::Custom);
        self.ui.action_editor = Some(Editor {
            binding,
            step,
            stash,
            draft,
            screen,
            size_tab: false,
            preview: false,
            editing_name: false,
            typing: None,
            dragging: None,
            text: String::new(),
        });
        cx.notify();
    }

    // The original has a Close action (including Escape and clicking the
    // backdrop). Committing is scoped to the shortcut or cycle step opened.
    pub(super) fn cancel_custom(&mut self, cx: &mut Cx) {
        if let Some(editor) = self.ui.action_editor.take() {
            if let Some(row) = self.cfg.bindings.get_mut(editor.binding) {
                editor.store(row);
            }
            if editor.step.is_some() {
                self.open(Sheet::Cycle);
            } else {
                self.close();
            }
            self.save(cx);
        } else {
            self.close();
            cx.notify();
        }
    }

    pub(super) fn custom_name_focused(&self) -> bool {
        self.ui.sheet == Some(Sheet::Custom)
            && self
                .ui
                .action_editor
                .as_ref()
                .is_some_and(|e| e.editing_name)
    }

    pub(super) fn custom_name_changed(&mut self, cx: &mut Cx) {
        if let Some(editor) = &mut self.ui.action_editor {
            let text = &self.ui.field.text;
            editor.draft.name = (!text.is_empty()).then(|| text.clone());
            cx.notify();
        }
    }

    pub(super) fn custom_key(&mut self, event: &KeyDownEvent, cx: &mut Cx) {
        let Some(editor) = &mut self.ui.action_editor else {
            self.close();
            return;
        };
        let k = event.keystroke.key.as_str();
        if k == "escape" || (k == "enter" && editor.typing.is_none() && !editor.editing_name) {
            self.cancel_custom(cx);
            return;
        }
        if k == "enter" || k == "tab" {
            editor.finish_input();
            cx.notify();
            return;
        }
        let Some(n) = editor.typing else {
            return;
        };
        let mods = event.keystroke.modifiers;
        match k {
            "backspace" | "delete" => {
                editor.text.pop();
            }
            "a" if mods.platform || mods.control => editor.text.clear(),
            "v" if mods.platform || mods.control => {
                if let Some(paste) = cx.paste.clone() {
                    editor.text = paste
                        .trim()
                        .trim_end_matches(tr("像素"))
                        .trim_end_matches("像素")
                        .trim_end_matches("px")
                        .trim_end_matches('%')
                        .trim()
                        .to_owned();
                }
            }
            "up" | "down" => {
                let delta = if k == "up" { 1. } else { -1. };
                editor.text = (n.value(&editor.draft) + delta).max(0.).to_string();
            }
            _ if k.len() == 1
                && editor.text.len() < 12
                && (k.as_bytes()[0].is_ascii_digit() || k == "." && !editor.text.contains('.')) =>
            {
                editor.text.push_str(k)
            }
            _ => return,
        }
        if let Ok(value) = editor.text.parse() {
            n.set(&mut editor.draft, value);
        }
        cx.notify();
    }

    pub(in crate::app) fn custom_preview(&self) -> Option<Visual> {
        let e = self.ui.action_editor.as_ref()?;
        if self.ui.sheet != Some(Sheet::Custom) || !e.preview || e.draft.size_mode != 0 {
            return None;
        }
        let bounds = e.screen.bounds;
        let area = self.cfg.padded_work(e.screen.work);
        let frame = e.draft.frame(area, area, None, self.cfg.padding());
        Some(Visual {
            screen: bounds,
            anchor: bounds.center(),
            choice: Choice {
                action: Some(if e.stash {
                    Action::Stash
                } else {
                    Action::Custom
                }),
                ..Choice::default()
            },
            frame: Some(frame),
            ring: false,
            corner: self.cfg.corner as f32,
        })
    }

    fn edit_action<F: Fn(&mut Editor) + 'static>(
        &self,
        cx: &mut Cx,
        change: F,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |s, _, _, cx| {
            if let Some(editor) = &mut s.ui.action_editor {
                editor.finish_input();
                change(editor);
                cx.notify()
            }
        })
    }

    fn editor_toggle(
        &self,
        text: &'static str,
        on: bool,
        cx: &mut Cx,
        change: impl Fn(&mut Editor) + 'static,
    ) -> Div {
        let hover = self.fill();
        div().child(
            self.row()
                .id(text)
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .child(text)
                .child(self.switch(on))
                .on_click(self.edit_action(cx, change)),
        )
    }

    fn option_button(&self, id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
        let accent = self.control_accent();
        let hover = self.selection();
        center()
            .id(id)
            .flex_1()
            .h(px(30.))
            .gap(px(6.))
            .cursor_pointer()
            .rounded(px(5.))
            .border_1()
            .border_color(if active { accent } else { self.line() })
            .bg(if active {
                accent.alpha(0.17)
            } else {
                self.fill()
            })
            .when(!active, |d| d.hover(move |d| d.bg(hover)))
    }

    fn editor_slider(&self, e: &Editor, n: Number, cx: &mut Cx) -> Div {
        let a = &e.draft;
        let value = n.value(a);
        let editing = e.typing == Some(n);
        let text = if editing {
            format!("{}│", e.text)
        } else if a.unit == 0 {
            format!("{}{}", value.trunc(), tr("像素"))
        } else {
            let mut s = format!("{value:.3}");
            while s.ends_with('0') && !s.ends_with(".0") {
                s.pop();
            }
            format!("{s}%")
        };
        let fill = 10. + (TRACK - 20.) * (value / e.limit(n)).clamp(0., 1.) as f32;
        let field = center()
            .id(("edit-value", n as usize))
            .h(px(24.))
            .px(px(8.))
            .rounded_full()
            .border_1()
            .border_color(if editing {
                self.control_accent()
            } else {
                self.line()
            })
            .bg(self.fill())
            .cursor_text()
            .child(text)
            .on_click(self.edit_action(cx, move |editor| editor.typing = Some(n)));
        let track = div()
            .relative()
            .id(("edit-track", n as usize))
            .w(px(TRACK))
            .h(px(24.))
            .flex_none()
            .cursor_pointer()
            .child(
                div()
                    .absolute()
                    .top(px(9.))
                    .w_full()
                    .h(px(6.))
                    .rounded_full()
                    .bg(self.tone(0x000000, 0xffffff).alpha(0.10)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(9.))
                    .w(px(fill))
                    .h(px(6.))
                    .rounded_full()
                    .bg(self.control_accent()),
            )
            .child(
                div()
                    .absolute()
                    .left(px(fill - 10.))
                    .top(px(4.))
                    .w(px(20.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(self.tone(0xffffff, 0xe6e6e6))
                    .shadow_sm(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, event: &MouseDownEvent, w, cx| {
                    if let Some(editor) = &mut s.ui.action_editor {
                        editor.finish_input();
                        editor.dragging = Some(n);
                        editor.drag(n, event.position.x, w);
                        cx.notify()
                    }
                }),
            );
        stack()
            .h(px(78.))
            .pt(px(15.))
            .gap(px(7.))
            .child(self.row().h(px(24.)).child(n.label()).child(field))
            .child(center().child(track))
    }

    fn position_editor(&self, e: &Editor, cx: &mut Cx) -> Div {
        use Action::*;
        let a = &e.draft;
        let mut rows = Vec::new();
        if !e.stash {
            rows.push(
                self.editor_toggle(tr("使用坐标"), a.position_mode == 1, cx, |e| {
                    e.draft.position_mode ^= 1;
                }),
            );
        }
        if a.position_mode == 1 {
            rows.push(self.editor_slider(e, Number::X, cx));
            rows.push(self.editor_slider(e, Number::Y, cx));
        } else {
            let anchors: &[u8] = if e.stash {
                &[0, 2, 7, 3, 6, 4]
            } else {
                &[0, 1, 2, 7, 8, 3, 6, 5, 4]
            };
            let icons = [NW, Top, NE, Right, SE, Bottom, SW, Left, Center];
            let mut grid = stack().p(px(4.)).gap(px(4.));
            for chunk in anchors.chunks(anchors.len() / 3) {
                let mut row = div().flex().gap(px(4.));
                for &anchor in chunk {
                    let i = usize::from(anchor);
                    let active = a.anchor.min(8) == anchor;
                    row = row.child(
                        self.option_button(("custom-position", i), active)
                            .h(px(32.))
                            .child(self.action_icon(icons[i], false))
                            .on_click(self.edit_action(cx, move |e| e.draft.anchor = anchor)),
                    );
                }
                grid = grid.child(row);
            }
            rows.push(grid);
            if !e.stash && matches!(a.anchor, 8 | 9) {
                rows.push(self.editor_toggle(
                    tr("使用 macOS 屏幕中心"),
                    a.anchor == 9,
                    cx,
                    |e| {
                        e.draft.anchor = if e.draft.anchor == 9 { 8 } else { 9 };
                    },
                ));
            }
        }
        self.rows(rows)
    }

    fn size_editor(&self, e: &Editor, cx: &mut Cx) -> Div {
        let color = if self.cfg.dark { 0xe7e7e8 } else { 0x28282a };
        let mut options = div().flex().p(px(4.)).gap(px(4.));
        for (i, (text, icon, path)) in [
            (
                tr("自定义"),
                "ruler.fill",
                "M2 7H22V17H2ZM6 7V12M10 7V10M14 7V12M18 7V10",
            ),
            (
                tr("保持大小"),
                "lock.fill",
                "M5 10H19V21H5ZM8 10V7A4 4 0 0 1 16 7V10",
            ),
            (
                tr("初始大小"),
                "backward.fill",
                "M11 5L2 12L11 19ZM22 5L13 12L22 19Z",
            ),
        ]
        .into_iter()
        .enumerate()
        .take(if e.stash { 2 } else { 3 })
        {
            options = options.child(
                self.option_button(("custom-size", i), usize::from(e.draft.size_mode) == i)
                    .h(px(65.))
                    .flex_col()
                    .gap(px(4.))
                    .child(symbol(icon, path, color, 15.))
                    .child(text)
                    .on_click(self.edit_action(cx, move |e| e.draft.size_mode = i as u8)),
            );
        }
        let mut rows = vec![options];
        if e.draft.size_mode == 0 {
            rows.push(self.editor_slider(e, Number::Width, cx));
            rows.push(self.editor_slider(e, Number::Height, cx));
        }
        self.rows(rows)
    }

    fn editor_monitor(&self, e: &Editor) -> Div {
        let height =
            self.sheet_preview_height(if e.stash || e.size_tab && e.draft.size_mode != 0 {
                250.
            } else if e.size_tab {
                190.
            } else {
                225.
            });
        let area = Rect::new(0., 0., 388., height - 12.);
        let frame = e.draft.preview_frame(area, e.screen.bounds);
        div()
            .h(px(height))
            .flex_none()
            .rounded_t(px(12.))
            .border_1()
            .border_color(rgb(0x858585))
            .overflow_hidden()
            .child(
                div()
                    .size_full()
                    .relative()
                    .border(px(5.))
                    .border_color(black())
                    .rounded_t(px(11.))
                    .bg(self.accent().alpha(0.1))
                    .when(e.draft.size_mode == 0, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(frame.x))
                                .top(px(frame.y))
                                .w(px(frame.w))
                                .h(px(frame.h))
                                .rounded(px(7.))
                                .border_2()
                                .border_color(self.accent())
                                .bg(self.tone(0xc9c9cc, 0x38383c).alpha(0.82)),
                        )
                    }),
            )
    }

    pub(super) fn custom_editor(&self, cx: &mut Cx) -> Div {
        let Some(e) = self.ui.action_editor.as_ref() else {
            return div();
        };
        let hint = if e.stash {
            tr("收纳")
        } else {
            tr("自定义操作")
        };
        let name = self
            .group()
            .when(e.editing_name, |d| d.border_color(self.control_accent()))
            .child(
                self.row()
                    .id("custom-name")
                    .cursor_text()
                    .child(if e.editing_name {
                        self.field_view(hint, cx).flex_1()
                    } else if let Some(name) = &e.draft.name {
                        div().truncate().child(name.clone())
                    } else {
                        div().text_color(self.muted()).child(hint)
                    })
                    .when(!e.editing_name, |d| {
                        d.on_click(cx.listener(|s, _, _, cx| {
                            if let Some(editor) = &mut s.ui.action_editor {
                                editor.finish_input();
                                editor.editing_name = true;
                                let text = editor.draft.name.clone().unwrap_or_default();
                                s.begin_field(text);
                                cx.notify();
                            }
                        }))
                    }),
            );

        let color = if self.cfg.dark { 0xe7e7e8 } else { 0x28282a };
        let mut tabs = div().flex().p(px(4.)).gap(px(4.));
        for (i, (text, icon, path)) in [
            (
                tr("位置"),
                "viewfinder",
                "M3 9V3H9M15 3H21V9M21 15V21H15M9 21H3V15M11 12H13",
            ),
            (
                tr("大小"),
                "rectangle.expand.diagonal",
                "M3 5H21V19H3ZM7 15L17 9M12 9H17V13M7 11V15H12",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                self.option_button(("editor-tab", i), e.size_tab == (i == 1))
                    .child(symbol(icon, path, color, 14.))
                    .child(text)
                    .on_click(self.edit_action(cx, move |e| e.size_tab = i == 1)),
            );
        }
        let mut nav = vec![tabs];
        if !e.stash {
            nav.push(
                self.editor_toggle(tr("使用像素"), e.draft.unit == 0, cx, |e| {
                    e.set_pixels(e.draft.unit != 0);
                }),
            );
        }
        let settings = if e.size_tab {
            self.size_editor(e, cx)
        } else {
            self.position_editor(e, cx)
        };
        let preview = self
            .option_button("custom-preview", e.preview)
            .child(tr("预览"))
            .when(e.draft.size_mode != 0, |button| {
                button.opacity(0.45).cursor_default()
            })
            .when(e.draft.size_mode == 0, |button| {
                button.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        if let Some(e) = &mut s.ui.action_editor {
                            e.finish_input();
                            e.preview = true;
                            cx.notify();
                        }
                    }),
                )
            });
        let close = self
            .option_button("custom-close", false)
            .child(tr("关闭"))
            .on_click(cx.listener(|s, _, _, cx| s.cancel_custom(cx)));
        div().child(
            column()
                .id("custom-editor")
                .gap(px(12.))
                .child(self.editor_monitor(e))
                .child(name)
                .child(self.rows(nav))
                .child(settings)
                .child(div().flex().gap(px(8.)).child(preview).child(close))
                .on_mouse_move(cx.listener(|s, event: &MouseMoveEvent, w, cx| {
                    if event.pressed_button == Some(MouseButton::Left)
                        && let Some(e) = &mut s.ui.action_editor
                        && let Some(n) = e.dragging
                    {
                        e.drag(n, event.position.x, w);
                        cx.notify();
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_custom_press))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_custom_press)),
        )
    }

    fn finish_custom_press(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Cx) {
        if let Some(e) = &mut self.ui.action_editor {
            e.preview = false;
            e.dragging = None;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, ActionSettings, Binding, Editor, Number, Rect, platform};

    fn editor(step: Option<usize>) -> Editor {
        let bounds = Rect::new(0., 0., 1920., 1080.);
        Editor {
            binding: 0,
            step,
            stash: false,
            draft: ActionSettings::default(),
            screen: platform::Screen {
                bounds,
                work: bounds,
            },
            size_tab: false,
            preview: false,
            editing_name: false,
            typing: None,
            dragging: None,
            text: String::new(),
        }
    }

    #[test]
    fn changing_one_step_keeps_the_cycle_and_sibling_settings() {
        let mut binding = Binding {
            action: Action::Cycle,
            name: Some("布局".into()),
            cycle: Some(vec![Action::Custom, Action::Stash, Action::Custom]),
            cycle_settings: vec![None, Some(ActionSettings::stash())],
            ..Binding::default()
        };
        let mut e = editor(Some(2));
        e.draft.name = Some("另一屏".into());
        e.draft.width = 37.5;
        e.store(&mut binding);
        assert_eq!(binding.name.as_deref(), Some("布局"));
        assert_eq!(
            binding.cycle_settings,
            vec![None, Some(ActionSettings::stash()), Some(e.draft)]
        );
    }

    #[test]
    fn units_round_towards_zero_and_percent_switch_clamps_values() {
        let mut e = editor(None);
        Number::X.set(&mut e.draft, 24.1259);
        assert_eq!(e.draft.x_point, 24.125);
        e.set_pixels(true);
        assert_eq!(e.limit(Number::X), 1920.);
        assert_eq!(e.limit(Number::Height), 1080.);
        Number::Width.set(&mut e.draft, 482.7);
        assert_eq!(e.draft.width, 482.);
        e.set_pixels(false);
        assert_eq!(e.draft.width, 100.);
    }
}
