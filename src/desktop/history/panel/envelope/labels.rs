//! The rack edits labels in the bubble itself. Keep keyboard focus here
//! so closing the rack never leaves an independent tag window behind.
use super::*;

fn width(view: f32) -> f32 {
    (view - 20.).clamp(1., 320.)
}

fn inner(view: f32) -> f32 {
    (width(view) - 36.).max(1.)
}

pub(super) fn dialog(ui: &mut Ui<'_>, height: f32, body: impl FnOnce(&mut Ui<'_>)) -> bool {
    let (w, h) = ui.window_size();
    let width = width(w);
    let x = (w - width) / 2.;
    let y = (h - height) / 2.;
    let outside = ui.input().pressed
        && ui
            .input()
            .pointer
            .is_some_and(|(mx, my)| mx < x || mx > x + width || my < y || my > y + height);
    let mut theme = ui.theme().with_font_size(12.);
    theme.control_height = 30.;
    let dark = theme.is_dark();
    ui.container(
        Style::row()
            .absolute()
            .left(1.)
            .top(10.)
            .size((w - 2.).max(1.), (h - 11.).max(1.)),
    )
    .rounded(16)
    .bg(Color::hex(0).alpha(0.35))
    .children(|_| {});
    ui.container(
        Style::column()
            .absolute()
            .left(x)
            .top(y)
            .size(width, height),
    )
    .children(|ui| {
        ui.column()
            .fill()
            .px(18)
            .py(16)
            .gap(10)
            .rounded(12)
            .bg(Color::hex(if dark { 0x2c2c2c } else { 0xffffff }))
            .border(
                1,
                if dark {
                    Color::hex(0x4a4a4a)
                } else {
                    theme.border
                },
            )
            .children(|ui| ui.with_theme(theme, body));
    });
    outside
}

pub(super) fn footer(ui: &mut Ui<'_>, view: f32, ok: &str, enabled: bool) -> Option<bool> {
    let button = ((inner(view) - 8.) / 2.).clamp(1., 72.);
    ui.row()
        .h(30)
        .w_fill()
        .gap(8)
        .items_center()
        .children(|ui| {
            ui.spacer();
            let cancel = ui.button(tr("取消")).w(button).clicked();
            let save = ui
                .button(tr(ok))
                .w(button)
                .primary()
                .disabled(!enabled)
                .clicked();
            if cancel {
                Some(false)
            } else if save {
                Some(true)
            } else {
                None
            }
        })
}

// Layout uses the same dimensions as the rendered chips, including the
// trailing input field. Long labels wrap to the next row and truncate.
fn wrap(width: f32, sizes: impl Iterator<Item = f32>) -> f32 {
    let mut height = 0.;
    let mut x = 0.;
    for size in sizes {
        if x > 0. && x + size > width {
            height += 24.;
            x = 0.;
        }
        if height == 0. {
            height = 20.;
        }
        x += size + 4.;
    }
    height
}

fn chip(ui: &mut Ui<'_>, text: &str, w: f32, category: bool, active: bool) -> bool {
    let dark = ui.theme().is_dark();
    let bg = Color::hex(if dark { 0x3a3a3a } else { 0xe5e5e5 });
    let hot = Color::hex(if dark { 0x4a4a4a } else { 0xd4d4d4 });
    let ink = if active {
        Color::hex(0xffffff)
    } else {
        ui.theme().foreground
    };
    let (_, r) = ui
        .row()
        .size(w, 20)
        .center()
        .rounded(6)
        .bg(if active { SUCCESS } else { bg })
        .hover(|s| s.bg(if active { SUCCESS } else { hot }))
        .children_with_response(|ui| {
            ui.text(text).text_size(12).text_color(ink).truncate();
        });
    if r.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    ui.tooltip(
        &r,
        tr(if category {
            "点选分类"
        } else {
            "移除标签"
        }),
    );
    r.clicked()
}

pub(super) struct Editor {
    target: (u32, u64),
    selected: Vec<(String, bool)>,
    draft: String,
    focus: bool,
}

impl Editor {
    pub(super) fn new(item: &Item, categories: &[String]) -> Self {
        Self {
            target: (item.id, item.created_ms),
            selected: item
                .labels()
                .map(|(name, category)| {
                    (
                        name.to_owned(),
                        category || categories.iter().any(|c| c == name),
                    )
                })
                .collect(),
            draft: String::new(),
            focus: true,
        }
    }

    fn matches(&self, item: &Item) -> bool {
        self.target == (item.id, item.created_ms)
    }

    fn index(&self, name: &str) -> Option<usize> {
        self.selected
            .iter()
            .position(|(s, _)| s.eq_ignore_ascii_case(name))
    }

    fn commit(&mut self, categories: &[String]) -> bool {
        let value: String = self
            .draft
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect();
        let name = value.trim();
        if !name.is_empty() && self.index(name).is_none() {
            if self.selected.len() >= MAX_LABELS {
                return false;
            }
            if let Some(category) = categories.iter().find(|c| c.eq_ignore_ascii_case(name)) {
                self.selected.push((category.clone(), true));
            } else {
                self.selected.push((name.to_owned(), false));
            }
        }
        self.draft.clear();
        self.focus = true;
        true
    }

    fn encode(self) -> String {
        self.selected
            .into_iter()
            .map(|(name, cat)| {
                if cat {
                    format!("{}{name}", tags::CATEGORY)
                } else {
                    name
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn render(&mut self, ui: &mut Ui<'_>, categories: &[String]) -> Option<bool> {
        let composing = !ui.input().preedit.is_empty();
        if !composing
            && self.draft.is_empty()
            && (ui.take_key(Key::Backspace) || ui.take_key(Key::Delete))
        {
            self.selected.pop();
        }
        let space = !composing && ui.take_key(Key::Space);
        let (w, h) = ui.window_size();
        let width = inner(w);
        let field = (width - 12.).max(1.);
        let input_width = field.min(96.);
        let mut cat_sizes = Vec::with_capacity(categories.len());
        let mut tag_sizes = Vec::with_capacity(self.selected.len());
        tags::measure(ui, |p| {
            let width_of = |s: &str| p.measure(Font::ui(12.), s).ceil() + 10.;
            cat_sizes.extend(categories.iter().map(|s| width_of(s).min(width)));
            tag_sizes.extend(self.selected.iter().map(|(s, _)| width_of(s).min(field)));
        });
        let chips = wrap(width, cat_sizes.iter().copied());
        let field_h = wrap(field, tag_sizes.iter().copied().chain([input_width])) + 10.;
        // Vertical padding, title, two 10 DIP gaps, footer, label + gap, and field.
        let height =
            (121. + field_h + if chips > 0. { chips + 29. } else { 0. }).min((h - 24.).max(1.));
        let mut clicked = None;
        let mut removed = None;
        let mut action = None;
        let outside = dialog(ui, height, |ui| {
            ui.row().w_fill().h(20).items_center().children(|ui| {
                ui.text(tr("分类与标签"))
                    .font_medium()
                    .text_size(14)
                    .w_fill()
                    .truncate();
                if self.selected.len() >= MAX_LABELS {
                    ui.text(format!("{MAX_LABELS} / {MAX_LABELS}"))
                        .text_size(12)
                        .muted();
                }
            });
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().gap(10).children(|ui| {
                    if !categories.is_empty() {
                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.text(tr("分类")).text_size(12).line_height(15).muted();
                            ui.container(Style::row().w(width).flex_wrap().gap(4))
                                .children(|ui| {
                                    for (name, size) in categories.iter().zip(cat_sizes) {
                                        if chip(ui, name, size, true, self.index(name).is_some()) {
                                            clicked = Some(name);
                                        }
                                    }
                                });
                        });
                    }
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(tr("标签")).text_size(12).line_height(15).muted();
                        let bg = Color::hex(if ui.theme().is_dark() {
                            0x1a1a1a
                        } else {
                            0xf5f4f4
                        });
                        let (_, r) = ui
                            .container(
                                Style::row()
                                    .w(width)
                                    .h(field_h)
                                    .flex_wrap()
                                    .px(6)
                                    .py(5)
                                    .gap(4)
                                    .rounded(8)
                                    .bg(bg),
                            )
                            .children_with_response(|ui| {
                                for (i, ((name, _), size)) in
                                    self.selected.iter().zip(tag_sizes).enumerate()
                                {
                                    if chip(ui, name, size, false, false) {
                                        removed = Some(i);
                                    }
                                }
                                let input = ui
                                    .text_input(&mut self.draft)
                                    .small()
                                    .unframed()
                                    .w(input_width)
                                    .h(20)
                                    .max_length(80)
                                    .response();
                                if std::mem::take(&mut self.focus) {
                                    ui.focus(&input);
                                }
                                if !composing && input.submitted() {
                                    action = Some(true);
                                }
                            });
                        if r.pressed() {
                            self.focus = true;
                            ui.request_repaint();
                        }
                    });
                });
            });
            let enabled = self.selected.len() < MAX_LABELS
                || self.draft.trim().is_empty()
                || self.index(self.draft.trim()).is_some();
            action = footer(ui, w, "确定", enabled).or(action);
        });
        if outside || action == Some(false) {
            return Some(false);
        }
        if let Some(name) = clicked {
            if let Some(i) = self.index(name) {
                self.selected.remove(i);
            } else if self.selected.len() < MAX_LABELS {
                self.selected.push((name.clone(), true));
            }
            self.focus = true;
        } else if let Some(i) = removed {
            self.selected.remove(i);
            self.focus = true;
        }
        if (space || action == Some(true)) && self.commit(categories) && action == Some(true) {
            return Some(true);
        }
        if self.focus {
            ui.request_repaint();
        }
        None
    }
}

impl Envelope {
    pub(super) fn edit_labels(&mut self, ui: &mut Ui<'_>, history: &mut History) {
        let Some(editor) = &mut self.labels else {
            return;
        };
        let Some(save) = editor.render(ui, &history.catalog.names) else {
            return;
        };
        let editor = self.labels.take().unwrap();
        if save {
            // The archive can receive new entries while a dialog is open.
            // Never update a replacement that inherited the previous index.
            if let Some(shot) = self.shots.iter_mut().find(|item| editor.matches(item)) {
                shot.tag = editor.encode();
            } else if let Some(item) = history.entries.iter_mut().find(|item| editor.matches(item))
            {
                item.tag = editor.encode();
                history.apply_categories();
                history.trim();
            }
        }
        history.windows.focus_search = true;
        ui.request_repaint();
    }
}

#[test]
fn label_commit_keeps_categories_and_ignores_duplicates_and_markers() {
    let mut item = Item::from_content(7, &Content::Text("body".into()));
    item.tag = "old".into();
    let categories = vec!["Work".to_owned()];
    let mut editor = Editor::new(&item, &categories);
    for value in ["OLD", " work ", "\u{1f}family\u{1e}", " "] {
        editor.draft = value.to_owned();
        assert!(editor.commit(&categories));
        assert!(editor.draft.is_empty());
    }
    assert_eq!(editor.encode(), "old\n\u{1f}Work\nfamily");
    assert_eq!(wrap(96., [88., 34., 96.].into_iter()), 68.);
}
