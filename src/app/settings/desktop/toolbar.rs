//! Reorder the same glyphs that the capture window uses. These edits are
//! independent of the window-manager shortcuts and of taskbar settings.
use super::*;
use crate::desktop::{ToolbarKind, draw_video_tool, video_tool_label};
use crate::desktop::{ToolbarStyle, draw_tool, tool_label};
use crate::desktop::{draw_pin_tool, pin_tool_label};

use crate::desktop::{Property, draw_property};
struct DraggedTool(u8);
struct FormDrag(Property, usize);

impl Settings {
    pub(super) fn capture_toolbar_settings(&self, cx: &mut Cx) -> Div {
        let kind = self.ui.tools.toolbar_kind;
        let demo = kind == ToolbarKind::Demo;
        let video = kind == ToolbarKind::Video;
        let pin = kind == ToolbarKind::Pin;
        let config = self.cfg.tools.bar_style(kind);
        let format = self.cfg.tools.gif_format;
        let capture_style = self.cfg.tools.toolbar;
        let locked = move |id| kind.locked(id);
        let slot_label = move |id| {
            if pin {
                pin_tool_label(id)
            } else if video {
                video_tool_label(id)
            } else if Property::Mosaic.slot(demo) == Some(id)
                && config.initial.form(Property::Mosaic) == 1
            {
                tr("模糊")
            } else {
                tool_label(id, demo)
            }
        };
        let reset = self
            .button("reset-capture-toolbar", tr("重置"), cx, move |s, cx| {
                *s.cfg.tools.bar_style_mut(kind) = kind.defaults();
                if matches!(kind, ToolbarKind::Capture | ToolbarKind::Demo) {
                    s.cfg.tools.remembered_style_mut(demo).reset_tools();
                }
                s.ui.tools.initial_form = None;
                s.save(cx)
            })
            .flex_none()
            .px(px(10.))
            .text_size(px(12.))
            .bg(self.fill())
            .when(config == kind.defaults(), |d| d.text_color(self.muted()));
        let choose = |id, label, value, cx: &mut Cx| {
            self.button(id, label, cx, move |s, cx| {
                s.ui.tools.toolbar_kind = value;
                s.ui.tools.initial_open = false;
                s.ui.tools.initial_tool = None;
                s.ui.tools.initial_color = false;
                s.ui.tools.initial_form = None;
                s.ui.tools.menu = None;
                cx.notify();
            })
            .flex_none()
            .px(px(9.))
            .text_size(px(12.))
            .when(kind == value, |v| v.bg(self.accent().alpha(0.14)))
        };
        let mut group = stack().gap(px(6.)).child(
            self.row()
                .h_auto()
                .child(
                    center()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(choose(
                            "capture-style",
                            tr("截图工具栏外观"),
                            ToolbarKind::Capture,
                            cx,
                        ))
                        .child(choose(
                            "video-style",
                            tr("录屏工具栏"),
                            ToolbarKind::Video,
                            cx,
                        ))
                        .child(choose(
                            "demo-style",
                            tr("演示工具栏"),
                            ToolbarKind::Demo,
                            cx,
                        ))
                        .child(choose("pin-style", tr("贴图工具栏"), ToolbarKind::Pin, cx)),
                )
                .child(reset),
        );
        if !video && !pin {
            let open = self.ui.tools.initial_open;
            group = group.child(
                self.row().h_auto().child(
                    self.button("initial-toolbar", tr("初始属性"), cx, |s, cx| {
                        s.ui.tools.initial_open = !s.ui.tools.initial_open;
                        s.ui.tools.initial_tool = None;
                        s.ui.tools.initial_color = false;
                        s.ui.tools.initial_form = None;
                        s.ui.tools.menu = None;
                        cx.notify();
                    })
                    .px(px(10.))
                    .bg(if open {
                        self.accent().alpha(0.14)
                    } else {
                        self.fill()
                    }),
                ),
            );
            if open {
                return column()
                    .child(group)
                    .child(self.initial_editor(config, demo, cx));
            }
        }
        let dark = config.dark(self.cfg.dark);
        let mut chips =
            self.group()
                .p(px(8.))
                .gap(px(5.))
                .bg(rgb(if dark { 0x1e1e1f } else { 0xffffff }));
        let edge = match config.size {
            0 => 35.,
            2 => 31.,
            _ => 34.,
        };
        let stroke = rgb(if dark { 0xffffff } else { 0x202026 });
        let hover = stroke.alpha(0.13);
        let order = kind.slots(config);
        for row in order.chunks(9) {
            let mut strip = center().gap(px(4.));
            for &id in row {
                let active = kind.enabled(config, id);
                let label = slot_label(id);
                let button = center()
                    .id(("capture-slot", id as usize))
                    .size(px(edge))
                    .flex_none()
                    .rounded(px(9.))
                    .border_1()
                    .border_color(stroke.alpha(if active { 0.14 } else { 0.04 }))
                    .bg(stroke.alpha(if locked(id) { 0.055 } else { 0. }))
                    .hover(move |d| d.bg(hover))
                    .cursor_pointer()
                    .tooltip(label)
                    .child(
                        paint(move |p, b| {
                            if pin {
                                draw_pin_tool(
                                    p,
                                    capture_style,
                                    id,
                                    (b.size.width / 2., b.size.height / 2.),
                                    config.slot() / 2.,
                                    dark,
                                );
                            } else if video {
                                let at = (b.size.width / 2., b.size.height / 2.);
                                if (5..=12).contains(&id) {
                                    draw_tool(
                                        p,
                                        capture_style,
                                        id - 4,
                                        false,
                                        at,
                                        config.slot() / 2.,
                                        dark,
                                    );
                                } else {
                                    draw_video_tool(p, id, at, config.slot() / 2., dark, format);
                                }
                            } else {
                                draw_tool(
                                    p,
                                    config,
                                    id,
                                    demo,
                                    (b.size.width / 2., b.size.height / 2.),
                                    config.slot() / 2.,
                                    dark,
                                );
                            }
                            if !active {
                                p.rect(
                                    cpui::Rect::new(0., 0., b.size.width, b.size.height),
                                    cpui::Color::hex(if dark { 0x1e1e1f } else { 0xffffff })
                                        .alpha(0.72),
                                );
                            }
                        })
                        .size(px(edge - 4.)),
                    )
                    .on_drag(DraggedTool(id), label)
                    .drag_over(self.accent().alpha(0.25))
                    .on_drop(cx.listener(move |s, source: &DraggedTool, _, cx| {
                        if source.0 != id {
                            kind.move_to(s.cfg.tools.bar_style_mut(kind), source.0, id);
                            s.save(cx);
                        }
                    }))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !locked(id) {
                            kind.toggle(s.cfg.tools.bar_style_mut(kind), id);
                            s.save(cx);
                        }
                    }));
                strip = strip.child(button);
            }
            chips = chips.child(strip);
        }
        group = group.child(chips);
        let mut rows = Vec::new();
        for (index, &id) in order.iter().enumerate() {
            if locked(id) {
                continue;
            }
            let active = kind.enabled(config, id);
            let mut row = self.row().h_auto().min_h(px(38.)).gap(px(5.)).child(
                div()
                    .id(("capture-enabled", id as usize))
                    .flex()
                    .min_w_0()
                    .flex_1()
                    .gap(px(8.))
                    .items_center()
                    .cursor_pointer()
                    .when(crate::i18n::is_rtl(), |d| d.flex_row_reverse())
                    .child(div().min_w_0().flex_1().child(slot_label(id)))
                    .child(self.switch(active))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        kind.toggle(s.cfg.tools.bar_style_mut(kind), id);
                        s.save(cx)
                    })),
            );
            for (up, delta) in [(true, -1), (false, 1)] {
                let other = index
                    .checked_add_signed(delta)
                    .and_then(|i| order.get(i))
                    .copied();
                row = row.child(
                    self.button(
                        (if up { "capture-up" } else { "capture-down" }, id as usize),
                        if up { "↑" } else { "↓" },
                        cx,
                        move |s, cx| {
                            if let Some(target) = other {
                                kind.move_to(s.cfg.tools.bar_style_mut(kind), id, target);
                                s.save(cx);
                            }
                        },
                    )
                    .flex_none()
                    .w(px(26.))
                    .text_size(px(15.))
                    .tooltip(tr(if up { "上移" } else { "下移" }))
                    .when(other.is_none(), |v| v.text_color(self.muted())),
                );
            }
            rows.push(row);
        }
        let mut styles = vec![self.tool_choice(OptionRow::ToolSize, cx)];
        if !demo {
            styles.push(self.tool_choice(OptionRow::ToolAlign, cx));
        }
        styles.push(self.tool_choice(OptionRow::ToolTheme, cx));
        column().child(group).child(self.rows(styles)).child(
            stack()
                .gap(px(5.))
                .child(self.title(tr("显示工具")))
                .child(
                    self.caption(tr("勾选要显示的工具，上下移动可调整顺序。"))
                        .mx(px(10.)),
                )
                .child(self.rows(rows)),
        )
    }
}

impl Settings {
    fn initial_color_button(&self, config: ToolbarStyle, cx: &mut Cx) -> Div {
        let selected = self.ui.tools.initial_color;
        let initial = config.initial;
        let fill = self.fill();
        center()
            .id("initial-color-button")
            .flex_1()
            .min_w_0()
            .h(px(33.))
            .rounded(px(7.))
            .cursor_pointer()
            .tooltip(tr("初始颜色"))
            .justify_center()
            .hover(move |d| d.bg(fill))
            .when(selected, |d| d.bg(fill))
            .child(
                center()
                    .size(px(22.))
                    .justify_center()
                    .rounded(px(4.))
                    .when(selected, |d| d.border_1().border_color(rgb(0x34c759)))
                    .child(
                        div()
                            .size(px(18.))
                            .rounded(px(2.))
                            .bg(rgb(initial.color & 0xffffff)
                                .alpha(initial.color_opacity.clamp(10, 100) as f32 / 100.)),
                    ),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.ui.tools.initial_color = !selected;
                s.ui.tools.initial_tool = None;
                s.ui.tools.initial_form = None;
                cx.notify()
            }))
    }

    fn initial_color_editor(&self, config: ToolbarStyle, cx: &mut Cx) -> Div {
        let kind = self.ui.tools.toolbar_kind;
        let initial = config.initial;
        let color = initial.color & 0xffffff;
        let opacity = initial.color_opacity.clamp(10, 100);
        let field = |hex: bool| {
            let owner = cx.weak_entity();
            let mut c = cx.clone();
            widget(move |ui, _| {
                ui.key(("initial-color", kind as u8, hex), |ui| {
                    let mut draft = ui.local("draft", Option::<String>::default);
                    let mut text = draft.take().unwrap_or_else(|| {
                        if hex {
                            format!("#{color:06X}")
                        } else {
                            opacity.to_string()
                        }
                    });
                    let input = ui
                        .text_input(&mut text)
                        .max_length(if hex { 7 } else { 3 })
                        .small()
                        .w_fill()
                        .response();
                    let commit = input.submitted() || input.lost_focus();
                    if input.changed() || commit {
                        let raw = text.trim();
                        let next = if hex {
                            let digits = raw.strip_prefix('#').unwrap_or(raw);
                            (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
                                .then(|| u32::from_str_radix(digits, 16).ok())
                                .flatten()
                        } else if commit {
                            raw.parse::<u32>().ok().map(|n| n.clamp(10, 100))
                        } else {
                            None
                        };
                        if let Some(value) = next
                            && value != if hex { color } else { u32::from(opacity) }
                        {
                            let _ = owner.update(&mut c, |s, cx| {
                                let target = &mut s.cfg.tools.bar_style_mut(kind).initial;
                                if hex {
                                    target.color = value;
                                } else {
                                    target.color_opacity = value as u8;
                                }
                                s.save(cx)
                            });
                        }
                    }
                    ui.local_mut("draft", Option::<String>::default, |saved| {
                        *saved = (input.focused() && !commit).then_some(text)
                    });
                })
            })
            .h(px(30.))
            .w(px(if hex { 90. } else { 48. }))
            .cursor_text()
        };
        let fields = center()
            .gap(px(4.))
            .child(field(true))
            .child(field(false))
            .child(self.caption("%"));
        self.group().child(
            self.row()
                .h_auto()
                .min_h(px(42.))
                .flex_wrap()
                .gap(px(8.))
                .child(
                    center()
                        .id("initial-color-link")
                        .gap(px(6.))
                        .cursor_pointer()
                        .child(tr("颜色跟随"))
                        .child(self.switch(initial.color_link))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.cfg.tools.bar_style_mut(kind).initial.color_link =
                                !initial.color_link;
                            s.save(cx)
                        })),
                )
                .child(
                    center()
                        .gap(px(6.))
                        .child(
                            div()
                                .id("initial-color-picker")
                                .size(px(18.))
                                .rounded(px(2.))
                                .cursor_pointer()
                                .tooltip(tr("初始颜色"))
                                .bg(rgb(color).alpha(opacity as f32 / 100.))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.select_tool_color(ToolColor::Initial(kind), color, cx)
                                })),
                        )
                        .child(fields),
                ),
        )
    }

    fn initial_editor(&self, config: ToolbarStyle, demo: bool, cx: &mut Cx) -> Div {
        let kind = self.ui.tools.toolbar_kind;
        let defaults = config.initial;
        let picked = self
            .ui
            .tools
            .initial_tool
            .filter(|t| t.slot(demo).is_some());
        let dark = self.cfg.dark;
        let mut bar = center().gap(px(2.));
        if demo {
            bar = bar.child(self.initial_color_button(config, cx));
        }
        let mut tools = Property::ALL;
        tools.sort_by_key(|t| {
            t.slot(demo)
                .and_then(|id| config.order().iter().position(|&i| i == id))
                .unwrap_or(100)
        });
        for t in tools.into_iter().filter(|t| t.slot(demo).is_some()) {
            let on = picked == Some(t);
            let f = defaults.form(t);
            bar = bar.child(
                center()
                    .id(("initial-tool", t as usize))
                    .flex_1()
                    .min_w_0()
                    .h(px(33.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .tooltip(tr(t.name()))
                    .justify_center()
                    .hover({
                        let fill = self.fill();
                        move |d| d.bg(fill)
                    })
                    .when(on, |d| d.bg(self.accent().alpha(0.14)))
                    .child(
                        paint(move |p, _| draw_property(p, t, f, (11., 11.), 20., dark, on, true))
                            .size(px(22.)),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.ui.tools.initial_tool = if on { None } else { Some(t) };
                        s.ui.tools.initial_color = false;
                        s.ui.tools.initial_form = None;
                        cx.notify()
                    })),
            );
            if t == Property::Cursor {
                bar = bar.child(self.initial_color_button(config, cx));
            }
        }
        let base = column().child(self.group().p(px(8.)).child(bar));
        if self.ui.tools.initial_color {
            return base.child(self.initial_color_editor(config, cx));
        }
        let Some(tool) = picked else {
            return base.child(
                self.group()
                    .p(px(14.))
                    .child(self.caption(tr("首个为默认工具，单击设置属性，拖拽可调整顺序"))),
            );
        };
        if tool == Property::Cursor {
            return base.child(
                self.group().child(
                    self.row()
                        .id("initial-cursor")
                        .cursor_pointer()
                        .child(tr("显示光标"))
                        .child(self.switch(defaults.cursor))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.cfg.tools.bar_style_mut(kind).initial.cursor = !defaults.cursor;
                            s.save(cx)
                        })),
                ),
            );
        }
        let mut form_row = center().gap(px(3.)).flex_none();
        let active = self.ui.tools.initial_form.unwrap_or(defaults.form(tool));
        for (i, &form) in defaults
            .forms(tool)
            .iter()
            .take(tool.choices().len())
            .enumerate()
        {
            let label = tr(tool.choices()[form as usize]);
            if i == 1 {
                form_row = form_row.child(div().mx(px(4.)).h(px(20.)).w(px(1.)).bg(self.line()));
            }
            let selected = active == form;
            form_row = form_row.child(
                center()
                    .id(("initial-choice", i))
                    .size(px(26.))
                    .justify_center()
                    .cursor_pointer()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(self.line())
                    .when(i == 0, |d| d.bg(self.fill()))
                    .tooltip(label)
                    .child(
                        paint(move |p, _| {
                            draw_property(p, tool, form, (11., 11.), 20., dark, selected, false)
                        })
                        .size(px(22.)),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.ui.tools.initial_form =
                            tool.specific(form).filter(|_| !selected).map(|_| form);
                        cx.notify()
                    }))
                    .on_drag(FormDrag(tool, i), label)
                    .drag_over(self.accent().alpha(0.25))
                    .on_drop(cx.listener(move |s, source: &FormDrag, _, cx| {
                        if source.0 == tool && source.1 != i {
                            if source.1 == 0 || i == 0 {
                                s.cfg.tools.remembered_style_mut(demo).forget_form(tool);
                            }
                            s.cfg
                                .tools
                                .bar_style_mut(kind)
                                .initial
                                .reorder(tool, source.1, i);
                            s.ui.tools.initial_form = None;
                            s.save(cx)
                        }
                    })),
            );
        }
        // Keep the form strip and its numeric controls together on a single row.
        // Longer translated labels need their own row in the narrow settings pane.
        let special = tool.specific(active);
        let compact = tr(defaults.info(tool.key()).0).chars().count() <= 3
            && special.is_none_or(|key| tr(defaults.info(key).0).chars().count() <= 3);
        let mut editor = if compact {
            center().w_full().gap(px(6.))
        } else {
            stack().gap(px(6.))
        };
        if !tool.choices().is_empty() {
            editor = editor.child(form_row);
        }
        if tool == Property::Watermark {
            let mut text = defaults.text();
            let owner = cx.weak_entity();
            let mut c = cx.clone();
            editor = editor.child(
                widget(move |ui, _| {
                    let field = ui
                        .text_input(&mut text)
                        .placeholder(tr("请输入默认水印"))
                        .w_fill()
                        .response();
                    if field.changed() {
                        let _ = owner.update(&mut c, |s, cx| {
                            s.cfg.tools.bar_style_mut(kind).initial.set_text(&text);
                            s.save(cx)
                        });
                    }
                })
                .h(px(32.))
                .when(compact, |d| d.flex_1().min_w_0())
                .when(!compact, |d| d.w_full())
                .cursor_text(),
            );
        }
        for key in special
            .into_iter()
            .chain((special.is_none() || active == defaults.form(tool)).then_some(tool.key()))
        {
            let (label, mut value, min, max) = defaults.info(key);
            let owner = cx.weak_entity();
            let mut c = cx.clone();
            let input = widget(move |ui, _| {
                ui.key(("initial-property", key), |ui| {
                    ui.row().fill().items_center().gap(3).children(|ui| {
                        let old = value;
                        ui.slider(&mut value, min..=max).step(1);
                        // Keep partial numbers (e.g. the first 1 of 120) out
                        // of the slider and the persisted settings until commit.
                        let mut draft = ui.local("numeric-draft", Option::<String>::default);
                        let mut text = draft.take().unwrap_or_else(|| value.to_string());
                        let field = ui
                            .text_input(&mut text)
                            .max_length(8)
                            .small()
                            .w(47)
                            .response();
                        if value == old {
                            if field.submitted() || field.lost_focus() {
                                if let Ok(n) = text.trim().parse::<u32>() {
                                    value = n.clamp(min, max);
                                }
                            } else if field.focused() {
                                draft = Some(text);
                            }
                        }
                        ui.local_mut("numeric-draft", Option::<String>::default, |saved| {
                            *saved = draft
                        });
                        if value != old {
                            let _ = owner.update(&mut c, |s, cx| {
                                s.cfg
                                    .tools
                                    .remembered_style_mut(demo)
                                    .forget_value(tool, key);
                                s.cfg.tools.bar_style_mut(kind).initial.set(key, value);
                                s.save(cx)
                            });
                        }
                    });
                });
            })
            .h(px(30.))
            .min_w_0()
            .flex_1();
            editor = editor.child(
                center()
                    .gap(px(4.))
                    .when(compact, |d| d.flex_1().min_w_0())
                    .child(self.caption(tr(label)))
                    .child(input),
            );
        }
        base.child(self.group().p(px(9.)).child(editor))
    }
}
