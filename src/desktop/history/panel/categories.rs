//! Classification metadata never changes or removes the clipboard payload.
use super::*;
pub(in crate::desktop::history) mod catalog;
mod icons;
pub(super) mod manage;

#[derive(Clone, Default)]
pub(super) struct Dialog {
    old: Option<String>,
    builtin: Option<usize>,
    draft: String,
    remove: bool,
    category: bool,
    focus: bool,
    pub(super) style: catalog::Decoration,
    pub(super) picker: bool,
}

impl Dialog {
    pub(super) fn edit(old: Option<&str>) -> Self {
        Self {
            old: old.map(str::to_owned),
            draft: old.unwrap_or_default().to_owned(),
            category: true,
            focus: true,
            remove: false,
            ..Default::default()
        }
    }
    pub(super) fn remove(name: &str, category: bool) -> Self {
        Self {
            old: Some(name.to_owned()),
            remove: true,
            category,
            ..Self::default()
        }
    }

    fn next_name(&self, history: &History) -> Option<String> {
        let n = self.draft.trim();
        if n.is_empty()
            || n.chars().any(char::is_control)
            || n.chars().count() > 80
            || (self.old.is_none() && history.catalog.names.len() >= catalog::Catalog::LIMIT)
            || FILTERS
                .iter()
                .enumerate()
                .any(|(i, (_, label))| Some(i) != self.builtin && tr(label) == n)
            || history
                .catalog
                .builtins
                .iter()
                .any(|(id, (name, _))| Some(*id) != self.builtin && name == n)
            || (self.old.as_deref() != Some(n) && history.catalog.names.iter().any(|s| s == n))
        {
            return None;
        }
        Some(n.to_owned())
    }
    fn render(&mut self, ui: &mut Ui<'_>, history: &History) -> Option<bool> {
        let t = ui.theme();
        let (w, h) = ui.window_size();
        let width = (w - 16.).clamp(196., 320.);
        let valid = self.remove || self.next_name(history).is_some();
        let title = if self.remove {
            if self.category {
                "移除分类"
            } else {
                "移除标签"
            }
        } else if self.old.is_some() {
            "修改分类"
        } else {
            "添加分类"
        };
        let mut result = None;
        let mut inside = false;
        ui.container(
            cpui::Style::column()
                .absolute()
                .left(0.)
                .top(0.)
                .size(w, h)
                .center()
                .bg(Color::hex(0).alpha(if t.is_dark() { 0.45 } else { 0.20 }))
                .rounded(12),
        )
        .children(|ui| {
            let (_, card) = ui
                .column()
                .w(width)
                .gap(12)
                .p(16)
                .rounded(10)
                .border(1, t.border)
                .bg(Color::hex(if t.is_dark() { 0x2c2c2c } else { 0xffffff }))
                .children_with_response(|ui| {
                    ui.row()
                        .h(20)
                        .w_fill()
                        .items_center()
                        .gap(4)
                        .children(|ui| {
                            ui.text(tr(title))
                                .font_medium()
                                .text_size(14)
                                .w_fill()
                                .truncate();
                            if !self.remove {
                                ui.switch(&mut self.style.hide, "")
                                    .aria_label(tr("隐藏标题"))
                                    .tooltip(tr("隐藏标题"));
                            }
                        });
                    if self.remove {
                        let name = self.old.as_deref().unwrap_or_default();
                        let count = history
                            .entries
                            .iter()
                            .filter(|item| item.labels().any(|(s, _)| s == name))
                            .count();
                        ui.text(format!("{name} · {count}"))
                            .text_size(13)
                            .w_fill()
                            .truncate();
                        ui.text(tr("只移除关联，保留剪切板记录。"))
                            .text_size(12)
                            .w_fill()
                            .muted();
                    } else {
                        if icons::field(ui, self, width, h) {
                            result = Some(true);
                        }
                    }
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.spacer();
                        if ui.button(tr("取消")).small().outline().clicked() {
                            result = Some(false);
                        }
                        if self.remove {
                            if ui.button(tr("移除")).small().danger().clicked() {
                                result = Some(true);
                            }
                        } else if ui
                            .button(tr("保存"))
                            .small()
                            .primary()
                            .disabled(!valid)
                            .clicked()
                        {
                            result = Some(true);
                        }
                    });
                });
            inside = ui
                .pointer()
                .is_some_and(|(x, y)| card.rect().contains(x, y));
        });
        if self.remove && ui.take_key(Key::Enter) {
            return Some(true);
        }
        if ui.input().pressed && !inside {
            return Some(false);
        }
        result
    }

    fn commit(&self, history: &mut History, nav: &mut Navigation) -> bool {
        let next = if self.remove {
            None
        } else {
            let Some(name) = self.next_name(history) else {
                return false;
            };
            Some(name)
        };
        if let Some(id) = self.builtin {
            let Some(name) = next else {
                return false;
            };
            history
                .catalog
                .builtins
                .insert(id, (name, self.style.clone()));
            history.apply_categories();
            return true;
        }
        let old = self.old.as_deref();
        if self.category {
            let position = history
                .catalog
                .names
                .iter()
                .position(|name| Some(name.as_str()) == old)
                .unwrap_or(history.catalog.names.len());
            if let Some(old) = old {
                history.catalog.names.retain(|name| name != old);
                history.catalog.styles.remove(old);
            }
            if let Some(name) = &next {
                history.catalog.names.insert(position, name.clone());
                history
                    .catalog
                    .styles
                    .insert(name.clone(), self.style.clone());
            }
        }
        relabel(&mut history.entries, old, next.as_deref());
        if old.is_some() && nav.tag.as_deref() == old {
            nav.tag = next;
        }
        nav.reset_rows();
        history.apply_categories();
        history.trim();
        true
    }
}

fn relabel(entries: &mut VecDeque<Item>, old: Option<&str>, next: Option<&str>) {
    for item in entries {
        if !item
            .labels()
            .any(|(s, _)| Some(s) == old || Some(s) == next)
        {
            continue;
        }
        let mut labels = Vec::new();
        for (name, category) in item.labels() {
            let updated = if Some(name) == old || Some(name) == next {
                let Some(new) = next else { continue };
                format!("{}{new}", tags::CATEGORY)
            } else if category {
                format!("{}{name}", tags::CATEGORY)
            } else {
                name.to_owned()
            };
            if !labels.contains(&updated) {
                labels.push(updated);
            }
        }
        item.tag = labels.join("\n");
    }
}

pub(super) fn draw(ui: &mut Ui<'_>, history: &mut History, nav: &mut Navigation) {
    draw_with_shots(ui, history, nav, None);
}

pub(super) fn draw_with_shots(
    ui: &mut Ui<'_>,
    history: &mut History,
    nav: &mut Navigation,
    shots: Option<&mut VecDeque<Item>>,
) {
    let Some(mut modal) = nav.dialog.take() else {
        return;
    };
    match modal.render(ui, history) {
        Some(true) if modal.commit(history, nav) => {
            if modal.builtin.is_none()
                && let Some(shots) = shots
            {
                let next = (!modal.remove).then(|| modal.draft.trim());
                relabel(shots, modal.old.as_deref(), next);
            }
            ui.request_repaint()
        }
        Some(false) => ui.request_repaint(),
        _ => nav.dialog = Some(modal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builtin_alias_does_not_relabel_clipboard_entries() {
        let mut history = History::default();
        let mut nav = Navigation::default();
        let old = tr(FILTERS[0].1);
        let mut entry = Item::from_content(1, &Content::Text("body".into()));
        entry.tag = old.to_string();
        history.entries.push_back(entry);
        let mut edit = Dialog::edit(Some(old));
        edit.builtin = Some(0);
        edit.draft = "All things".into();
        assert!(edit.commit(&mut history, &mut nav));
        assert_eq!(history.catalog.builtins[&0].0, "All things");
        assert_eq!(history.entries[0].tag, old);
        assert!(history.catalog.names.is_empty());
    }
    #[test]
    fn changing_categories_keeps_payloads_and_other_labels() {
        let mut history = History::default();
        let mut entry = Item::from_content(43, &Content::Text("body".into()));
        let body = entry.data.clone();
        entry.tag = "notes\nwork".into();
        history.entries.push_back(entry);
        let mut nav = Navigation::default();
        let mut create = Dialog::edit(None);
        create.draft = "work".into();
        assert!(create.commit(&mut history, &mut nav));
        assert_eq!(history.entries[0].tag, "notes\n\u{1f}work");
        nav.tag = Some("work".into());
        let mut rename = Dialog::edit(Some("work"));
        rename.draft = "design".into();
        assert!(rename.commit(&mut history, &mut nav));
        assert_eq!(nav.tag.as_deref(), Some("design"));
        assert!(Dialog::remove("design", true).commit(&mut history, &mut nav));
        assert!(history.catalog.names.is_empty());
        assert_eq!(history.entries[0].tag, "notes");
        assert!(Arc::ptr_eq(&history.entries[0].data, &body));
        assert!(nav.tag.is_none());
    }
}
