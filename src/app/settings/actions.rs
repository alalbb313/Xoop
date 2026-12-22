use super::*;
use crate::i18n::tr;

#[derive(Clone)]
struct DraggedBinding {
    index: usize,
    cycle: bool,
}

fn remove_bindings(bindings: &mut Vec<Binding>, selected: &std::collections::BTreeSet<usize>) {
    let mut index = 0;
    bindings.retain(|_| {
        let keep = !selected.contains(&index);
        index += 1;
        keep
    });
}

// Treat the anchor as fixed during Shift selection, so reversing direction
// first contracts the range before expanding past the original row.
fn move_selection(
    len: usize,
    selected: &mut std::collections::BTreeSet<usize>,
    anchor: &mut Option<usize>,
    down: bool,
    extend: bool,
    jump: bool,
) -> Option<usize> {
    let last = len.checked_sub(1)?;
    selected.retain(|i| *i < len);
    let first = selected.first().copied();
    let end = selected.last().copied();
    let start = anchor.filter(|a| selected.contains(a)).or(first);
    let cursor = if extend {
        if start == first { end } else { first }
    } else if down {
        end
    } else {
        first
    };
    let next = match (cursor, jump, down) {
        (None, _, true) => 0,
        (None, _, false) => last,
        (_, true, true) => last,
        (_, true, false) => 0,
        (Some(i), false, true) => (i + 1).min(last),
        (Some(i), false, false) => i.saturating_sub(1),
    };
    let origin = if extend { start.unwrap_or(next) } else { next };
    *anchor = Some(origin);
    selected.clear();
    selected.extend(origin.min(next)..=origin.max(next));
    Some(next)
}

// Keep the relative order of a dragged selection. The same permutation
// moves the per-step settings together with each cycle action.
fn move_order(
    len: usize,
    selected: &std::collections::BTreeSet<usize>,
    from: usize,
    to: usize,
) -> Option<(Vec<usize>, std::ops::Range<usize>)> {
    if from >= len || to >= len || from == to {
        return None;
    }
    let moving = if selected.contains(&from) {
        selected.clone()
    } else {
        [from].into()
    };
    if moving.contains(&to) || moving.last().is_some_and(|i| *i >= len) {
        return None;
    }
    let mut order: Vec<_> = (0..len).filter(|i| !moving.contains(i)).collect();
    let at = order.partition_point(|i| *i < to || (*i == to && from < to));
    let range = at..at + moving.len();
    order.splice(at..at, moving);
    Some((order, range))
}

fn reorder<T: Clone>(rows: &mut Vec<T>, order: &[usize]) {
    *rows = order.iter().map(|&i| rows[i].clone()).collect();
}

// The final row is the center. Like Loop, editing or moving that row
// changes which action occupies the center of the radial menu.
const MAX_SLOTS: usize = 33;

fn add_sector(cfg: &mut Config) -> Option<usize> {
    if cfg.cycles.len() >= MAX_SLOTS {
        return None;
    }
    cfg.cycles.insert(0, vec![Action::NoAction]);
    Some(0)
}

fn can_remove_sector(cfg: &Config, i: usize) -> bool {
    cfg.cycles.len() > 2 && i < cfg.cycles.len()
}

fn neighbour(i: usize, up: bool, len: usize) -> Option<usize> {
    if i >= len {
        return None;
    }
    if up {
        i.checked_sub(1)
    } else {
        (i + 1 < len).then_some(i + 1)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum GestureEdit {
    Conflict,
    ChooseAction,
    Saved(usize),
}

// Keep the editor transactional. Cancelling either sheet must leave both a
// new binding and the old trigger of a binding being edited untouched.
fn submit_gesture(
    cfg: &mut Config,
    index: Option<usize>,
    mut draft: GestureBinding,
    picked: Option<Action>,
) -> GestureEdit {
    if cfg.gesture_conflict(index, draft) {
        return GestureEdit::Conflict;
    }
    if draft.kind == GestureKind::Radial {
        draft.action = Action::NoAction;
    } else if let Some(action) = picked {
        draft.action = action;
    } else if index.is_none() || draft.action == Action::NoAction {
        return GestureEdit::ChooseAction;
    }
    if draft.fingers == 2 {
        draft.anywhere = false;
    }
    if let Some(i) = index {
        cfg.gestures[i] = draft;
    } else {
        cfg.gestures.insert(0, draft);
    }
    GestureEdit::Saved(index.unwrap_or(0))
}

fn record_trigger(selection: &mut String, name: &str) -> bool {
    if selection.split('+').any(|key| key == name) {
        return true;
    }
    if !selection.is_empty() {
        if selection.split('+').count() >= 5 {
            return false;
        }
        selection.push('+');
    }
    selection.push_str(name);
    true
}

// CPUI reports a modifier family. The platform backend identifies its side.
fn held_triggers(
    mods: Modifiers,
    down: impl Fn(&str) -> bool,
) -> impl Iterator<Item = &'static str> {
    TRIGGERS.iter().filter_map(move |&(name, _)| {
        let held = match crate::config::trigger_modifier(name) {
            Some("fn") => mods.function,
            Some("ctrl") => mods.control,
            Some("alt") => mods.alt,
            Some("cmd") => mods.platform,
            Some("shift") => mods.shift,
            _ => false,
        };
        (held && down(name)).then_some(name)
    })
}

#[cfg(any(target_os = "windows", test))]
#[derive(Default)]
pub(super) struct WindowsTrigger {
    left_control_at: Option<i32>,
    altgr: bool,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsTrigger {
    fn record(
        &mut self,
        selection: &mut String,
        mods: Modifiers,
        time: i32,
        down: impl Fn(&str) -> bool,
    ) -> bool {
        if mods.function {
            return false;
        }
        let keys: Vec<_> = held_triggers(mods, down).collect();
        if keys.is_empty() {
            return false;
        }
        // AltGr inserts a left Ctrl event with the same timestamp as right Alt.
        // Keep a deliberate Ctrl + right Alt chord if Ctrl was held earlier.
        if keys.contains(&"left-control") {
            let at = *self.left_control_at.get_or_insert(time);
            if keys.contains(&"right-alt")
                && time == at
                && !selection.split('+').any(|key| key == "right-alt")
            {
                self.altgr = true;
                *selection = selection
                    .split('+')
                    .filter(|&key| key != "left-control")
                    .collect::<Vec<_>>()
                    .join("+");
            }
        } else {
            self.left_control_at = None;
            self.altgr = false;
        }
        keys.into_iter()
            .filter(|&key| !(key == "left-control" && self.altgr))
            .all(|key| record_trigger(selection, key))
    }
}

impl Settings {
    pub(super) fn focus_sector(&mut self, i: usize) {
        self.ui.selected = Some(i);
        self.ui.cycle_step = 0;
        self.choice = Choice::default();
        self.choice.pointer(Some(i), false, false, &self.cfg);
    }

    pub(super) fn select(&mut self, i: usize) {
        let deselect = self.ui.selected == Some(i);
        self.ui.selected = (!deselect).then_some(i);
        self.recording = None;
        self.ui.cycle_step = 0;
        self.choice = Choice::default();
        match self.page {
            Radial => self.choice.pointer(Some(i), false, false, &self.cfg),
            Keys => self.choice.binding(&self.cfg.bindings[i], &self.cfg, false),
            Gestures => {
                let b = self.cfg.gestures[i];
                if b.kind == GestureKind::Radial {
                    self.choice.pointer(Some(0), false, false, &self.cfg);
                } else {
                    self.choice.keyboard(b.action, false)
                }
            }
            _ => {}
        }
    }
    pub(super) fn list_item(&self, i: usize, cx: &mut Cx) -> Stateful<Div> {
        let hover = self.selection();
        self.row()
            .id(("item", i))
            .px(px(11.))
            .gap(px(5.))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .when(self.ui.selected == Some(i), |d| {
                d.bg(self.accent().alpha(0.15))
            })
            .on_click(cx.listener(move |s, _, _, cx| {
                s.select(i);
                cx.notify()
            }))
    }
    pub(super) fn action_button(
        &self,
        a: Action,
        target: Target,
        i: usize,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        self.button(
            ("choose-action", i),
            format!("{}  ⌄", a.label()),
            cx,
            move |s, cx| {
                cx.stop_propagation();
                if let Target::Gesture(Some(index)) = target {
                    s.ui.draft = s.cfg.gestures[index];
                }
                // Editing a step should not change the selected parent action.
                if !matches!(target, Target::Cycle(_)) {
                    s.ui.selected = Some(i);
                }
                s.open(Sheet::Action(target))
            },
        )
        .justify_start()
        .pl(px(4.))
    }
    pub(super) fn sortable_binding(
        &self,
        row: Stateful<Div>,
        index: usize,
        cycle: bool,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let label = if cycle {
            Self::key_action_label(self.editing_cycle()[index])
        } else {
            Self::binding_label(&self.cfg.bindings[index])
        };
        let drag = DraggedBinding { index, cycle };
        let highlight = self.accent().alpha(0.18);
        row.on_drag(drag, label)
            .drag_over(highlight)
            .on_drop(cx.listener(move |s, item: &DraggedBinding, _, cx| {
                if item.cycle != cycle {
                    return;
                }
                if cycle {
                    s.finish_cycle_name(cx);
                    let Some((order, selected)) = move_order(
                        s.editing_cycle().len(),
                        &s.ui.cycle_selection,
                        item.index,
                        index,
                    ) else {
                        return;
                    };
                    s.update_cycle(|rows, settings| {
                        reorder(rows, &order);
                        reorder(settings, &order);
                    });
                    s.ui.cycle_anchor = Some(selected.start);
                    s.ui.cycle_selection = selected.collect();
                } else {
                    let Some((order, selected)) =
                        move_order(s.cfg.bindings.len(), &s.ui.key_selection, item.index, index)
                    else {
                        return;
                    };
                    reorder(&mut s.cfg.bindings, &order);
                    s.close();
                    s.ui.selected = Some(selected.start);
                    s.ui.key_selection = selected.collect();
                    s.held.clear();
                }
                s.save(cx)
            }))
    }

    pub(super) fn cycle_name_changed(&mut self, cx: &mut Cx) {
        if self.ui.editing_cycle_name
            && let Some(binding) = self.ui.selected.and_then(|i| self.cfg.bindings.get_mut(i))
        {
            let text = &self.ui.field.text;
            let name = (!text.is_empty()).then(|| text.clone());
            if binding.name != name {
                binding.name = name;
                self.save(cx);
            }
        }
    }

    pub(super) fn finish_cycle_name(&mut self, cx: &mut Cx) {
        if self.ui.editing_cycle_name {
            self.cycle_name_changed(cx);
            self.ui.editing_cycle_name = false;
            self.begin_field(String::new());
            cx.notify();
        }
    }

    pub(super) fn editing_cycle(&self) -> &[Action] {
        if self.page == Keys
            && let Some(i) = self.ui.selected
            && let Some(cycle) = self.cfg.bindings.get(i).and_then(|b| b.cycle.as_deref())
        {
            return cycle;
        }
        if self.page == Radial
            && let Some(i) = self.ui.selected
            && let Some(cycle) = self.cfg.cycles.get(i)
            && cycle.as_slice() != [Action::Cycle]
        {
            return cycle;
        }
        &self.cfg.custom_cycle
    }

    pub(super) fn editing_cycle_mut(&mut self) -> &mut Vec<Action> {
        if self.page == Keys
            && let Some(i) = self.ui.selected
            && let Some(binding) = self.cfg.bindings.get_mut(i)
        {
            return binding
                .cycle
                .get_or_insert_with(|| self.cfg.custom_cycle.clone());
        }
        if self.page == Radial
            && let Some(i) = self.ui.selected
            && let Some(cycle) = self.cfg.cycles.get_mut(i)
            && cycle.as_slice() != [Action::Cycle]
        {
            return cycle;
        }
        &mut self.cfg.custom_cycle
    }

    pub(super) fn update_cycle(
        &mut self,
        edit: impl FnOnce(&mut Vec<Action>, &mut Vec<Option<crate::custom::ActionSettings>>),
    ) {
        if self.page == Keys
            && let Some(i) = self.ui.selected
            && let Some(binding) = self.cfg.bindings.get_mut(i)
        {
            let rows = binding.cycle.get_or_insert_with(Vec::new);
            binding.cycle_settings.resize(rows.len(), None);
            edit(rows, &mut binding.cycle_settings);
            while binding.cycle_settings.last().is_some_and(Option::is_none) {
                binding.cycle_settings.pop();
            }
        } else {
            let rows = self.editing_cycle_mut();
            edit(rows, &mut vec![None; rows.len()]);
        }
    }

    pub(super) fn remove_cycle_steps(&mut self, cx: &mut Cx) {
        self.finish_cycle_name(cx);
        if self.ui.cycle_selection.is_empty()
            || (self.page != Keys && self.ui.cycle_selection.len() == self.editing_cycle().len())
        {
            return;
        }
        let selected = std::mem::take(&mut self.ui.cycle_selection);
        self.update_cycle(|rows, settings| {
            for i in selected.into_iter().rev() {
                rows.remove(i);
                settings.remove(i);
            }
        });
        self.ui.cycle_anchor = None;
        self.save(cx);
    }

    fn cycle_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) -> bool {
        if self.ui.sheet != Some(Sheet::Cycle) {
            return false;
        }
        if self.ui.editing_cycle_name && self.field_key(e, w, cx) {
            return true;
        }
        let key = e.keystroke.key.as_str();
        let mods = e.keystroke.modifiers;
        match key {
            "escape" if self.ui.editing_cycle_name => self.ui.editing_cycle_name = false,
            "escape" => self.close(),
            "enter" | "tab" => self.finish_cycle_name(cx),
            "delete" | "backspace" => self.remove_cycle_steps(cx),
            "a" if mods.platform || mods.control => {
                self.ui.cycle_selection = (0..self.editing_cycle().len()).collect();
                self.ui.cycle_anchor = self.ui.cycle_selection.first().copied();
            }
            "up" | "down" if !self.ui.editing_cycle_name => {
                if let Some(next) = move_selection(
                    self.editing_cycle().len(),
                    &mut self.ui.cycle_selection,
                    &mut self.ui.cycle_anchor,
                    key == "down",
                    mods.shift,
                    mods.platform || mods.control,
                ) {
                    self.ui.cycle_scroll.scroll_to_item(next);
                }
            }
            _ => {}
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(super) fn move_button(
        &self,
        i: usize,
        up: bool,
        cycle: bool,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let len = if cycle {
            self.editing_cycle().len()
        } else {
            self.cfg.cycles.len()
        };
        let destination = neighbour(i, up, len);
        self.button(
            (if up { "up" } else { "down" }, i),
            if up { "↑" } else { "↓" },
            cx,
            move |s, cx| {
                cx.stop_propagation();
                let Some(j) = destination else {
                    return;
                };
                if cycle {
                    s.editing_cycle_mut().swap(i, j)
                } else {
                    s.cfg.cycles.swap(i, j);
                    s.focus_sector(j)
                }
                s.save(cx)
            },
        )
        .flex_none()
        .size(px(26.))
        .opacity(if destination.is_none() { 0.3 } else { 1. })
    }
    pub(super) fn toolbar(&self, cx: &mut Cx) -> Div {
        let selected = match self.page {
            Keys => !self.ui.key_selection.is_empty(),
            Radial => self
                .ui
                .selected
                .is_some_and(|i| can_remove_sector(&self.cfg, i)),
            _ => self.ui.selected.is_some(),
        };
        let allow_add = self.page != Radial || self.cfg.cycles.len() < MAX_SLOTS;
        div()
            .flex()
            .p(px(4.))
            .gap(px(4.))
            .child(
                self.button("add", tr("添加"), cx, |s, cx| match s.page {
                    Gestures => s.open(Sheet::Gesture(None)),
                    Keys => {
                        s.close();
                        s.held.clear();
                        s.cfg.bindings.insert(
                            0,
                            Binding {
                                key: String::new(),
                                action: Action::NoAction,
                                ..Default::default()
                            },
                        );
                        s.ui.selected = None;
                        s.ui.key_selection.clear();
                        s.choice = Choice::default();
                        s.save(cx)
                    }
                    Radial => {
                        if let Some(i) = add_sector(&mut s.cfg) {
                            s.focus_sector(i);
                            s.save(cx)
                        }
                    }
                    Exclusions => {
                        #[cfg(target_os = "macos")]
                        if !s.demo && s.choose_applications(cx) {
                            return;
                        }
                        s.ui.apps = match platform::apps() {
                            Ok(apps) => apps,
                            Err(e) => {
                                s.error = Some(format!("{} • {e}", tr("无法读取应用列表")));
                                vec![]
                            }
                        };
                        s.open(Sheet::Apps)
                    }
                    _ => cx.notify(),
                })
                .h(px(30.))
                .rounded(px(2.))
                .rounded_tl(px(8.))
                .border_1()
                .border_color(self.line())
                .bg(self.fill())
                .opacity(if allow_add { 1. } else { 0.5 }),
            )
            .child(
                self.button("remove", tr("移除"), cx, |s, cx| s.remove_selected(cx))
                    .h(px(30.))
                    .rounded(px(2.))
                    .rounded_tr(px(8.))
                    .border_1()
                    .border_color(self.line())
                    .bg(rgb(0xff453a).alpha(0.16))
                    .opacity(if selected { 1. } else { 0.5 }),
            )
    }
    fn remove_selected(&mut self, cx: &mut Cx) {
        // The row hosting an action editor is not necessarily selected.
        let index = if self.page == Keys {
            self.ui.key_selection.first().copied()
        } else {
            self.ui.selected
        };
        let Some(i) = index else {
            return;
        };
        match self.page {
            Keys => {
                remove_bindings(&mut self.cfg.bindings, &self.ui.key_selection);
                self.ui.key_selection.clear();
            }
            Gestures => {
                self.cfg.gestures.remove(i);
            }
            Radial if can_remove_sector(&self.cfg, i) => {
                self.cfg.cycles.remove(i);
            }
            Exclusions => {
                let mut selected = std::mem::take(&mut self.ui.excluded_selection);
                selected.insert(i);
                for index in selected.into_iter().rev() {
                    if index < self.cfg.excluded_apps.len() {
                        self.cfg.excluded_apps.remove(index);
                    }
                }
                #[cfg(target_os = "macos")]
                self.ui.excluded_info.get_mut().clear();
            }
            _ => return,
        }
        self.ui.selected = None;
        self.recording = None;
        self.choice = Choice::default();
        if self.page == Radial {
            self.choice.pointer(
                Some(i.min(self.cfg.cycles.len() - 1)),
                false,
                false,
                &self.cfg,
            );
        }
        self.save(cx)
    }

    pub(super) fn open(&mut self, sheet: Sheet) {
        if let Sheet::Action(target) = sheet {
            self.open_picker(target, None);
            return;
        }
        self.close_picker();
        self.recording = None;
        self.ui.typing = None;
        self.ui.query.clear();
        if sheet == Sheet::Cycle && self.ui.sheet != Some(Sheet::Custom) {
            self.ui.cycle_selection.clear();
            self.ui.cycle_anchor = None;
            self.ui.cycle_scroll = ScrollHandle::new();
        }
        self.ui.sheet = Some(sheet);
        self.ui.editing_cycle_name = false;
        if let Sheet::Gesture(i) = sheet {
            self.ui.draft = i.map(|i| self.cfg.gestures[i]).unwrap_or_default();
            self.ui.gesture_picked = i.is_some();
            if self.ui.draft.fingers == 2 {
                self.ui.draft.anywhere = false;
            }
        }
    }
    pub(super) fn close(&mut self) {
        if self.ui.sheet == Some(Sheet::Trigger) {
            self.ui.recorder = Default::default();
        }
        if self.ui.sheet == Some(Sheet::Update) {
            if self.ui.updater.installing() {
                return;
            }
            self.ui.updater = Default::default();
        }
        self.close_picker();
        if matches!(self.ui.sheet, Some(Sheet::Cycle | Sheet::Custom)) && self.page == Keys {
            self.ui.selected = self.ui.key_selection.first().copied();
        }
        self.ui.sheet = None;
        self.ui.editing_cycle_name = false;
        self.ui.query.clear();
        self.ui.typing = None;
        self.recording = None;
        self.drag = None;
    }
    pub(super) fn commit_gesture(&mut self, index: Option<usize>, picked: Option<Action>) -> bool {
        match submit_gesture(&mut self.cfg, index, self.ui.draft, picked) {
            GestureEdit::Conflict => {
                self.open(Sheet::Message("此手势与其他手势冲突，请更改手指数或方向。"));
                false
            }
            GestureEdit::ChooseAction => {
                self.open(Sheet::Action(Target::Gesture(index)));
                false
            }
            GestureEdit::Saved(i) => {
                self.close();
                self.ui.selected = None;
                self.select(i);
                true
            }
        }
    }
    pub(super) fn assign(&mut self, target: Target, action: Action, cx: &mut Cx) {
        self.close_picker();
        // KeybindItemView only opens an editor when the direction changes.
        // Clicking an already selected action simply dismisses the picker.
        if matches!(target, Target::Binding(_) | Target::Cycle(_))
            && self.picked_action(target).is_none_or(|old| old == action)
        {
            cx.notify();
            return;
        }
        match target {
            Target::Ring(i) => {
                self.cfg.cycles[i] = vec![action];
                self.focus_sector(i);
            }
            Target::Binding(i) => {
                let binding = &mut self.cfg.bindings[i];
                binding.action = action;
                binding.name = None;
                binding.settings = None;
                binding.cycle_settings.clear();
                binding.cycle = (action == Action::Cycle).then(Vec::new);
                if matches!(action, Action::Cycle | Action::Custom | Action::Stash) {
                    self.ui.selected = Some(i);
                }
                self.choice = Choice::default();
                if self.cfg.bindings[i]
                    .cycle
                    .as_ref()
                    .is_none_or(|steps| !steps.is_empty())
                {
                    self.choice.binding(&self.cfg.bindings[i], &self.cfg, false);
                }
            }
            Target::Gesture(i) => {
                if !self.commit_gesture(i, Some(action)) {
                    return;
                }
            }
            Target::Cycle(i) => {
                self.update_cycle(|rows, settings| {
                    rows[i] = action;
                    settings[i] = None;
                });
            }
        }
        if action == Action::Cycle {
            self.open(Sheet::Cycle)
        } else if matches!(action, Action::Custom | Action::Stash) {
            self.open_custom(target, action, cx);
        }
        self.save(cx)
    }
    pub(super) fn exclude_app(&mut self, id: String, cx: &mut Cx) {
        let app = id.trim();
        if !app.is_empty() && !self.cfg.excluded(app) {
            self.cfg.excluded_apps.push(app.into());
            let index = self.cfg.excluded_apps.len() - 1;
            self.ui.selected = Some(index);
            self.ui.excluded_selection.clear();
            self.ui.excluded_selection.insert(index);
            self.close();
            self.save(cx);
        }
    }

    pub(super) fn transfer_keys(&mut self, write: bool, cx: &mut Cx) {
        // The portable app confines even user-initiated exports to its project folder.
        if self.demo {
            self.open(Sheet::Message("演示模式不会读写快捷键文件。"));
            return;
        }
        let result = (|| -> anyhow::Result<()> {
            let path = Config::path()?.with_file_name("keybindings.json");
            if write {
                std::fs::create_dir_all(path.parent().unwrap())?;
                std::fs::write(path, serde_json::to_vec_pretty(&self.cfg.bindings)?)?;
            } else {
                let mut config = self.cfg.clone();
                config.bindings = serde_json::from_slice(&std::fs::read(path)?)?;
                config.validate()?;
                self.cfg = config;
                self.close();
                self.held.clear();
                self.ui.key_selection.clear();
                self.ui.selected = None;
                self.choice = Choice::default();
                self.save(cx)
            }
            Ok(())
        })();
        if let Err(e) = result {
            let message = if write {
                tr("无法导出快捷键")
            } else {
                tr("无法导入快捷键")
            };
            self.error = Some(format!("{message} • .loop-data/keybindings.json • {e}"))
        } else {
            self.open(Sheet::Message(if write {
                "已导出到 .loop-data/keybindings.json。"
            } else {
                "已从 .loop-data/keybindings.json 导入快捷键。"
            }))
        }
    }

    #[cfg(target_os = "windows")]
    pub(super) fn reject_trigger(&mut self) {
        self.close();
        self.open(Sheet::Message(
            "请按下最多 5 个 Ctrl、Alt、Shift、Win 修饰键，或单独按鼠标中键。",
        ));
    }

    pub(super) fn commit_trigger(&mut self, cx: &mut Cx) {
        if self.ui.sheet == Some(Sheet::Trigger) && !self.ui.query.is_empty() {
            self.cfg.trigger = std::mem::take(&mut self.ui.query);
            self.close();
            self.save(cx);
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn record_modifier_edge(
        &mut self,
        key: &str,
        down: bool,
        mods: Modifiers,
        cx: &mut Cx,
    ) {
        if self.ui.sheet != Some(Sheet::Trigger) {
            return;
        }
        if down {
            if !record_trigger(&mut self.ui.query, key) {
                self.close();
                self.open(Sheet::Message("触发键最多只能使用 5 个修饰键。"));
            }
            cx.notify();
        } else if !mods.modified() {
            self.commit_trigger(cx);
        }
    }

    pub(super) fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Cx,
    ) {
        if self.ui.sheet != Some(Sheet::Trigger) {
            return;
        }
        let mods = event.modifiers;
        if !mods.modified() {
            self.commit_trigger(cx);
            return;
        }
        #[cfg(target_os = "windows")]
        {
            let time = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetMessageTime() };
            if !self
                .ui
                .recorder
                .trigger
                .record(&mut self.ui.query, mods, time, |name| event.pressed(name))
            {
                self.reject_trigger();
            }
            cx.notify();
        }
        #[cfg(not(target_os = "windows"))]
        for name in held_triggers(mods, |name| event.pressed(name)) {
            if !record_trigger(&mut self.ui.query, name) {
                self.open(Sheet::Message("触发键最多只能使用 5 个修饰键。"));
                cx.notify();
                return;
            }
            cx.notify();
        }
    }

    pub(super) fn key_down(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        if self.recorder_key(e, cx) {
            return;
        }
        let m = e.keystroke.modifiers;
        let primary = if cfg!(target_os = "macos") {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        };
        if self.ui.sheet != Some(Sheet::Trigger) && !m.alt && !m.shift && primary {
            match e.keystroke.key.as_str() {
                "q" => {
                    cx.quit();
                    return;
                }
                "m" => {
                    w.minimize_window();
                    return;
                }
                #[cfg(target_os = "macos")]
                "w" if !self.demo => {
                    status::close_settings(self.cfg.show_dock);
                    return;
                }
                _ => {}
            }
        }
        if self.picker_key(e, w, cx) || self.cycle_key(e, w, cx) {
            return;
        }
        if self.ui.sheet == Some(Sheet::Custom) {
            if !self.custom_name_focused() || !self.field_key(e, w, cx) {
                self.custom_key(e, cx);
            }
            return;
        }
        if self.page == Accent && self.color_key(e, cx) {
            return;
        }
        let k = e.keystroke.key.as_str();
        if k == "escape" {
            self.held.clear();
            if self.ui.editing_cycle_name {
                self.ui.editing_cycle_name = false;
                self.ui.query.clear();
            } else if self.ui.typing.take().is_some() {
                self.ui.query.clear()
            } else {
                self.close()
            }
            self.choice = Choice::default();
            cx.notify();
            return;
        }
        if let Some(t) = self.ui.typing {
            match k {
                "enter" => {
                    if let Ok(value) = self.ui.query.parse::<f32>() {
                        let scale = if t == Slider::Delay { 1000. } else { 1. };
                        t.set(&mut self.cfg, (scale * value).round() as u32);
                        self.save(cx);
                    }
                    self.ui.query.clear();
                    self.ui.typing = None
                }
                "backspace" | "delete" => {
                    self.ui.query.pop();
                }
                _ if self.ui.query.len() < 6
                    && k.len() == 1
                    && (k == "." || k.as_bytes()[0].is_ascii_digit()) =>
                {
                    self.ui.query.push_str(k)
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        if let Some(sheet) = self.ui.sheet {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            if sheet == Sheet::Trigger && matches!(k, "delete" | "backspace") {
                cx.stop_propagation();
                self.cfg.trigger.clear();
                self.close();
                self.save(cx);
                return;
            }
            #[cfg(target_os = "windows")]
            if sheet == Sheet::Trigger {
                cx.stop_propagation();
                self.reject_trigger();
                cx.notify();
                return;
            }
            if sheet == Sheet::Apps {
                let mods = e.keystroke.modifiers;
                match k {
                    "enter" if sheet == Sheet::Apps => self.exclude_app(self.ui.query.clone(), cx),
                    "backspace" | "delete" => {
                        self.ui.query.pop();
                    }
                    "v" if mods.platform || mods.control => {
                        if let Some(value) = cx.paste.clone() {
                            self.ui.query.extend(value.trim().chars().take(200));
                        }
                    }
                    // A shortcut without committed text can be a dead key
                    // or text CPUI is replaying after an edit. Never append
                    // the physical key name as a second character.
                    _ if self.ui.query.len() < 200 => {
                        if let Some(text) = &e.keystroke.key_char {
                            self.ui.query.push_str(text)
                        }
                    }
                    _ => {}
                }
            } else if k == "enter" && matches!(sheet, Sheet::Message(_) | Sheet::Locked(_)) {
                self.close()
            }
            cx.notify();
            return;
        }
        if self.page == Keys && !self.cfg.bindings.is_empty() {
            let mods = e.keystroke.modifiers;
            let command = mods.platform || mods.control;
            if k == "a" && command && !mods.alt {
                self.ui.key_selection = (0..self.cfg.bindings.len()).collect();
                self.ui.selected = Some(0);
            } else if matches!(k, "up" | "down") && !self.ui.key_selection.is_empty() && !mods.alt {
                let Some(next) = move_selection(
                    self.cfg.bindings.len(),
                    &mut self.ui.key_selection,
                    &mut self.ui.selected,
                    k == "down",
                    mods.shift,
                    command,
                ) else {
                    return;
                };
                self.reveal_binding(next);
            } else if matches!(k, "delete" | "backspace") && !e.is_held {
                self.remove_selected(cx);
                cx.stop_propagation();
                return;
            } else {
                return self.preview_key(e, cx);
            }
            self.choice = Choice::default();
            if self.ui.key_selection.len() == 1
                && let Some(i) = self.ui.selected
            {
                self.choice.binding(&self.cfg.bindings[i], &self.cfg, false);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !e.is_held && matches!(k, "delete" | "backspace") && self.ui.selected.is_some() {
            self.remove_selected(cx);
            return;
        }
        self.preview_key(e, cx);
    }

    fn reveal_binding(&self, index: usize) {
        let scroll = &self.ui.key_scroll;
        let viewport = scroll.bounds();
        let Some(&center) = self.ui.key_centers.borrow().get(index) else {
            return;
        };
        let offset = scroll.offset();
        let y = center + offset.y;
        let target = y.clamp(
            viewport.top() + px(25.),
            (viewport.bottom() - px(25.)).max(viewport.top() + px(25.)),
        );
        scroll.set_offset(point(
            px(0.),
            (offset.y + target - y).clamp(-scroll.max_offset().y, px(0.)),
        ));
    }

    fn preview_key(&mut self, e: &KeyDownEvent, cx: &mut Cx) {
        if e.is_held {
            return;
        }
        let k = e.keystroke.key.as_str();
        if !self.held.iter().any(|a| a == k) {
            self.held.push(k.to_string())
        }
        if self.choice.key_press(
            &self.held,
            k,
            &self.cfg,
            self.cfg.reverse && e.keystroke.modifiers.shift,
        ) {
            cx.notify()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Config, GestureBinding, GestureEdit, GestureKind, MAX_SLOTS, Modifiers,
        WindowsTrigger, add_sector, can_remove_sector, neighbour, submit_gesture,
    };

    #[test]
    fn windows_trigger_preserves_the_physical_side_of_each_modifier() {
        for (mods, sides) in [
            (Modifiers::control(), ["left-control", "right-control"]),
            (Modifiers::alt(), ["left-alt", "right-alt"]),
            (Modifiers::shift(), ["left-shift", "right-shift"]),
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            (Modifiers::windows(), ["left-command", "right-command"]),
        ] {
            let mut recorder = WindowsTrigger::default();
            for name in sides {
                let mut selection = String::new();
                for time in [10, 20] {
                    assert!(recorder.record(&mut selection, mods, time, |k| k == name));
                    assert_eq!(selection, name);
                }
                assert!(recorder.record(&mut selection, mods, 25, |k| sides.contains(&k)));
                assert_eq!(selection.split('+').count(), 2);
                assert!(
                    sides
                        .iter()
                        .all(|side| selection.split('+').any(|k| k == *side))
                );
            }
            assert!(!recorder.record(&mut String::new(), mods, 30, |_| false));
        }
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn windows_trigger_accumulates_until_all_keys_are_released() {
        let mut recorder = WindowsTrigger::default();
        let mut selection = String::new();
        let chord = Modifiers {
            alt: true,
            ..Modifiers::windows()
        };
        let held = |key: &str| matches!(key, "left-command" | "left-alt");
        assert!(recorder.record(&mut selection, Modifiers::windows(), 10, held));
        assert!(recorder.record(&mut selection, chord, 20, held));
        assert!(recorder.record(&mut selection, Modifiers::alt(), 30, held));
        assert_eq!(selection, "left-command+left-alt");
        assert!(crate::config::valid_trigger(&selection));
        let all = Modifiers {
            shift: true,
            control: true,
            ..chord
        };
        assert!(
            recorder.record(&mut selection, all, 40, |k| k.starts_with("left-")
                || k == "right-shift")
        );
        assert_eq!(selection.split('+').count(), 5);
        assert!(crate::config::valid_trigger(&selection));
        assert!(
            !recorder.record(&mut selection, Modifiers::control(), 45, |key| key
                == "right-control")
        );
        assert!(!recorder.record(&mut selection, all, 50, |_| true));
        assert_eq!(selection.split('+').count(), 5);
    }

    #[test]
    fn windows_altgr_distinguishes_explicit_ctrl_and_preserves_other_keys() {
        let both = Modifiers {
            alt: true,
            ..Modifiers::control()
        };
        let paired = |k: &str| matches!(k, "left-control" | "right-alt");
        for (time, expected) in [(10, "right-alt"), (20, "left-control+right-alt")] {
            let mut recorder = WindowsTrigger::default();
            let mut selection = String::new();
            assert!(recorder.record(&mut selection, Modifiers::control(), 10, paired));
            assert!(recorder.record(&mut selection, both, time, paired));
            assert!(recorder.record(&mut selection, Modifiers::control(), 30, paired));
            assert_eq!(selection, expected);
        }
        let mut recorder = WindowsTrigger::default();
        let mut selection = String::new();
        assert!(recorder.record(&mut selection, Modifiers::alt(), 10, paired));
        assert!(recorder.record(&mut selection, both, 20, paired));
        assert_eq!(selection, "right-alt+left-control");
        let mut recorder = WindowsTrigger::default();
        let mut selection = "right-shift".to_owned();
        assert!(recorder.record(&mut selection, both, 10, paired));
        assert_eq!(selection, "right-shift+right-alt");
        assert!(!recorder.record(&mut selection, Modifiers::function(), 40, |_| true));
    }

    #[test]
    fn remove_only_explicitly_selected_bindings() {
        let mut rows = Config::default().bindings;
        let before: Vec<_> = rows.iter().map(|b| b.key.clone()).collect();
        super::remove_bindings(&mut rows, &Default::default());
        assert_eq!(rows.len(), before.len());
        super::remove_bindings(&mut rows, &[0, 2, usize::MAX].into());
        assert_eq!(rows.len(), before.len() - 2);
        assert_eq!(rows[0].key, before[1]);
    }

    #[test]
    fn shift_arrows_extend_contract_and_clamp_selection() {
        let mut rows = [2].into();
        let mut anchor = Some(2);
        for (down, next, count) in [(true, 3, 2), (true, 3, 2), (false, 2, 1), (false, 1, 2)] {
            assert_eq!(
                super::move_selection(4, &mut rows, &mut anchor, down, true, false),
                Some(next)
            );
            assert_eq!(rows.len(), count);
            assert_eq!(anchor, Some(2));
        }
        assert_eq!(
            super::move_selection(4, &mut rows, &mut anchor, false, false, true),
            Some(0)
        );
        assert_eq!(rows, [0].into());
        assert_eq!(
            super::move_selection(0, &mut rows, &mut anchor, true, false, false),
            None
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn local_trigger_edges_between_frames_keep_sides_and_commit_only_on_release() {
        use super::{App, Settings, Sheet};
        use crate::platform::recorded_modifier;
        use std::{cell::RefCell, rc::Rc};

        let owner = Rc::new(RefCell::new(Settings::new(Config::default(), true)));
        let executor = Rc::new(async_executor::LocalExecutor::new());
        let mut cx = App::new(&owner, &executor);
        let mut s = owner.borrow_mut();
        let old = s.cfg.trigger.clone();
        s.open(Sheet::Trigger);
        let shift = Modifiers::shift();
        let both = Modifiers {
            platform: true,
            ..shift
        };
        for (code, flags, mods) in [
            (60, 0x20004, shift),
            (55, 0x12000c, both),
            (55, 0x20004, shift),
        ] {
            let (key, down) = recorded_modifier(code, flags).unwrap();
            s.record_modifier_edge(key, down, mods, &mut cx);
            assert_eq!(s.cfg.trigger, old);
        }
        assert_eq!(s.ui.query, "right-shift+left-command");
        let (key, down) = recorded_modifier(60, 0).unwrap();
        s.record_modifier_edge(key, down, Modifiers::default(), &mut cx);
        assert_eq!(s.cfg.trigger, "right-shift+left-command");
        assert!(s.ui.sheet.is_none());
        // Navigation keys can carry Fn without any physical Fn press.
        assert_eq!(recorded_modifier(123, 0x800000), None);
        assert_eq!(recorded_modifier(63, 0x800000), Some(("fn", true)));
        assert_eq!(recorded_modifier(63, 0), Some(("fn", false)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_trigger_recording_unions_physical_keys_until_release() {
        let mut keys = String::new();
        for name in [
            "left-command",
            "fn",
            "left-command",
            "right-command",
            "left-shift",
            "right-alt",
        ] {
            assert!(super::record_trigger(&mut keys, name));
        }
        assert!(!super::record_trigger(&mut keys, "left-control"));
        assert_eq!(keys, "left-command+fn+right-command+left-shift+right-alt");
    }

    #[test]
    fn gesture_cancel_before_action_preserves_the_original_profile() {
        let mut cfg = Config::default();
        let old = cfg.clone();
        let draft = GestureBinding {
            fingers: 3,
            kind: GestureKind::Right,
            anywhere: true,
            ..Default::default()
        };
        assert_eq!(draft.action, Action::NoAction);
        for index in [None, Some(0)] {
            assert_eq!(
                submit_gesture(&mut cfg, index, draft, None),
                GestureEdit::ChooseAction
            );
            assert_eq!(cfg, old);
        }
        assert_eq!(
            submit_gesture(&mut cfg, None, draft, Some(Action::Right)),
            GestureEdit::Saved(0)
        );
        assert_eq!(cfg.gestures.len(), old.gestures.len() + 1);
        assert_eq!(cfg.gestures[0].action, Action::Right);
        assert_eq!(cfg.gestures[1], old.gestures[0]);
    }

    #[test]
    fn gesture_conflicts_exclude_self_but_not_identical_triggers_in_another_zone() {
        let mut cfg = Config::default();
        let draft = GestureBinding {
            fingers: 3,
            kind: GestureKind::Pinch,
            anywhere: true,
            action: Action::Smaller,
        };
        cfg.gestures.push(draft);
        let old = cfg.clone();
        let mut edit = draft;
        edit.anywhere = false;
        assert_eq!(
            submit_gesture(&mut cfg, None, edit, Some(Action::Larger)),
            GestureEdit::Conflict
        );
        assert_eq!(cfg, old);
        assert_eq!(
            submit_gesture(&mut cfg, Some(1), edit, None),
            GestureEdit::Saved(1)
        );
        assert_eq!(cfg.gestures[1], edit);
        edit.fingers = 2;
        edit.anywhere = true;
        assert_eq!(
            submit_gesture(&mut cfg, Some(1), edit, None),
            GestureEdit::Saved(1)
        );
        assert!(!cfg.gestures[1].anywhere);
        assert!(!cfg.conflict(1));
        edit.kind = GestureKind::Radial;
        assert_eq!(
            submit_gesture(&mut cfg, Some(1), edit, None),
            GestureEdit::Conflict
        );
        assert_eq!(cfg.gestures[1].kind, GestureKind::Pinch);
    }

    #[test]
    fn drag_reorders_rows_in_both_directions_and_ignores_stale_indices() {
        let mut rows = vec![1, 2, 3];
        let none = Default::default();
        for (from, to, result) in [(0, 2, [2, 3, 1]), (2, 0, [1, 2, 3])] {
            let (order, _) = super::move_order(rows.len(), &none, from, to).unwrap();
            super::reorder(&mut rows, &order);
            assert_eq!(rows, result);
        }
        for (from, to) in [(1, 1), (4, 0), (1, 4)] {
            assert!(super::move_order(3, &none, from, to).is_none());
        }
        let (order, selected) = super::move_order(5, &[0, 2].into(), 2, 4).unwrap();
        assert_eq!(order, [1, 3, 4, 0, 2]);
        assert_eq!(selected, 3..5);
    }

    #[test]
    fn sector_edits_include_the_center_and_respect_limits() {
        let mut cfg = Config {
            custom_radial: true,
            cycles: vec![vec![Action::Top], vec![Action::Center]],
            ..Config::default()
        };
        assert!(!can_remove_sector(&cfg, 0));
        for n in 2..MAX_SLOTS {
            assert_eq!(add_sector(&mut cfg), Some(0));
            assert_eq!(cfg.cycle(0), [Action::NoAction]);
            assert_eq!(cfg.cycle(n - 1), [Action::Top]);
            assert_eq!(cfg.cycle(n), [Action::Center]);
            assert!(can_remove_sector(&cfg, n));
            assert!(!can_remove_sector(&cfg, n + 1));
            assert_eq!(neighbour(n - 1, false, n + 1), Some(n));
            assert_eq!(neighbour(n, true, n + 1), Some(n - 1));
            assert_eq!(neighbour(n, false, n + 1), None);
            assert_eq!(neighbour(0, true, n), None);
            assert_eq!(neighbour(0, false, n), Some(1));
            assert_eq!(neighbour(1, true, n), Some(0));
            cfg.validate().unwrap();
        }
        assert_eq!(add_sector(&mut cfg), None);
        assert_eq!(cfg.slot_count(), MAX_SLOTS);
        cfg.custom_radial = false;
        assert_eq!(cfg.slot_count(), 9);
        cfg.custom_radial = true;
        assert_eq!(cfg.slot_count(), MAX_SLOTS);
    }
}
