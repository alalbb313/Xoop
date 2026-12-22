//! Native CPUI input owns the caret, clipboard, and IME composition. Only
//! committed text is shared with the action editor and search filter.
use super::*;
use cpui::{Key, KeyCode};

#[derive(Default)]
pub(super) struct TextField {
    pub(super) text: String,
    generation: u64,
}

// In the original single-line fields the primary modifier extends editing
// to the start or end of the field. CPUI normally deletes one character and
// moves Ctrl+Arrow by one word on Windows and Linux.
fn take_field_command(ui: &mut cpui::Ui<'_>) -> Option<(Key, bool)> {
    let input = ui.input();
    if !input.preedit.is_empty() {
        return None;
    }
    let shortcut = *input.shortcuts.last()?;
    let primary = if cfg!(target_os = "macos") {
        shortcut.mods.cmd
    } else {
        shortcut.mods.ctrl
    };
    if !primary {
        return None;
    }
    let KeyCode::Named(key) = shortcut.key else {
        return None;
    };
    let editing = match key {
        Key::Backspace | Key::Delete => key,
        Key::Left if !cfg!(target_os = "macos") => Key::WordLeft,
        Key::Right if !cfg!(target_os = "macos") => Key::WordRight,
        _ => return None,
    };
    ui.take_key(editing).then_some((key, shortcut.mods.shift))
}

impl Settings {
    pub(super) fn begin_field(&mut self, text: String) {
        self.ui.field = TextField {
            text,
            generation: self.ui.field.generation.wrapping_add(1),
        };
    }
    fn field_changed(&mut self, cx: &mut Cx) {
        if let Some(picker) = &mut self.ui.picker {
            picker.cursor = None;
            picker.scroll.set_offset(Point::default());
        } else if self.ui.editing_cycle_name {
            self.cycle_name_changed(cx);
        } else if self.ui.sheet == Some(Sheet::Custom) && self.custom_name_focused() {
            self.custom_name_changed(cx);
        }
        cx.notify();
    }
    pub(super) fn field_key(&mut self, e: &KeyDownEvent, _: &mut Window, _: &mut Cx) -> bool {
        !matches!(
            e.keystroke.key.as_str(),
            "enter" | "escape" | "up" | "down" | "tab"
        )
    }
    pub(super) fn field_view(&self, placeholder: &'static str, cx: &mut Cx) -> Div {
        let owner = cx.weak_entity();
        let mut cx = cx.clone();
        let mut text = self.ui.field.text.clone();
        let generation = self.ui.field.generation;
        let accent = self.accent();
        let hint = self.muted();
        let ink = self.tone(0x202026, 0xe7e7e8);
        widget(move |ui, _| {
            // The enclosing row already provides its own background, focus
            // border and insets. Keep text aligned when the label becomes editable.
            let mut theme = ui.theme().with_font_size(13.);
            theme.foreground = ink;
            theme.muted_foreground = hint;
            theme.accent = accent;
            theme.selection = accent.alpha(0.45);
            let command = take_field_command(ui);
            let field = ui.with_theme(theme, |ui| {
                ui.key(("editor", generation), |ui| {
                    ui.text_input(&mut text)
                        .placeholder(placeholder)
                        .w_fill()
                        .unframed()
                        .response()
                })
            });
            // Search and rename have always selected the entire field on a
            // double click. CPUI's default selection stops at a word boundary.
            if field.double_clicked() {
                ui.select_text(&field, 0..text.len());
            } else if let Some((key, shift)) = command
                && let Some(selection) = ui.text_selection(&field)
            {
                if matches!(key, Key::Left | Key::Right) {
                    let end = if key == Key::Left { 0 } else { text.len() };
                    let anchor = if shift { selection.anchor } else { end };
                    ui.select_text(&field, anchor..end);
                } else {
                    let range = selection.range();
                    let range = if range.is_empty() {
                        0..selection.caret
                    } else {
                        range
                    };
                    if !range.is_empty() {
                        ui.replace_text(&field, range, "");
                    }
                }
            }
            let _ = owner.update(&mut cx, |s, cx| {
                // A pointer event may already have swapped editors.
                if generation != s.ui.field.generation {
                    return;
                }
                // Only one editor is active at a time. CPUI clears its focus
                // on a click in blank space, but search and rename remain
                // active until the enclosing picker or editor closes.
                if !field.focused() {
                    ui.focus(&field);
                }
                if s.ui.field.text != text {
                    s.ui.field.text = text;
                    s.field_changed(cx);
                }
            });
        })
        .flex_1()
        .min_w_0()
        .h(px(16.))
        .cursor_text()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::visual_tests::TestView;
    use async_executor::LocalExecutor;
    use cpui::{Context, Offscreen, Theme};
    use std::{cell::RefCell, rc::Rc};

    struct Editor {
        owner: Rc<RefCell<Settings>>,
        cx: App,
        view: Surface,
    }

    impl cpui::App for Editor {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            let mut window = Window::new(ui);
            let field = self.owner.borrow().field_view("Search", &mut self.cx);
            let root = div()
                .flex()
                .size_full()
                .on_key_down(self.cx.listener(Settings::key_down))
                .child(field);
            surface(root, ui, &mut self.view, &mut window, &mut self.cx);
        }
    }

    fn picker() -> (Rc<RefCell<Settings>>, Editor, Context, Offscreen) {
        let owner = Rc::new(RefCell::new(Settings::new(Config::default(), true)));
        owner.borrow_mut().open_picker(Target::Binding(0), None);
        let executor = Rc::new(LocalExecutor::new());
        let mut editor = Editor {
            owner: owner.clone(),
            cx: App::new(&owner, &executor),
            view: Surface::default(),
        };
        let mut ctx = Context::new(Theme::light());
        let mut output = Offscreen::new(280., 40., 1.).unwrap();
        ctx.frame(&mut output, &mut editor);
        (owner, editor, ctx, output)
    }

    fn exclusions() -> (Rc<RefCell<Settings>>, TestView, Context, Offscreen) {
        let owner = Rc::new(RefCell::new(Settings::new(Config::default(), true)));
        owner.borrow_mut().page = Page::Exclusions;
        owner.borrow_mut().open(Sheet::Apps);
        let executor = Rc::new(LocalExecutor::new());
        let mut editor = TestView {
            owner: owner.clone(),
            cx: App::new(&owner, &executor),
            view: Surface::default(),
        };
        let mut ctx = Context::new(Theme::light());
        let mut output = Offscreen::new(632., 652., 1.).unwrap();
        ctx.frame(&mut output, &mut editor);
        (owner, editor, ctx, output)
    }

    #[test]
    fn picker_retains_text_focus_after_clicking_in_empty_space() {
        let (owner, mut editor, mut ctx, mut output) = picker();
        ctx.input.text = "a".into();
        ctx.frame(&mut output, &mut editor);
        ctx.input.pointer = Some((100., 38.));
        ctx.input.pressed = true;
        ctx.input.released = true;
        ctx.frame(&mut output, &mut editor);
        ctx.input.text = "b".into();
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "ab");
    }

    #[test]
    fn double_click_selects_the_whole_search_not_just_one_word() {
        let (owner, mut editor, mut ctx, mut output) = picker();
        ctx.input.text = "Move to 左上角".into();
        ctx.frame(&mut output, &mut editor);
        ctx.input.pointer = Some((10., 8.));
        let start = std::time::Instant::now();
        for ms in [0, 100] {
            ctx.input.time = Some(start + Duration::from_millis(ms));
            ctx.input.pressed = true;
            ctx.input.released = true;
            ctx.frame(&mut output, &mut editor);
        }
        ctx.input.text = "Center".into();
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "Center");
    }

    #[test]
    fn picker_navigation_follows_search_input_from_the_same_frame() {
        let (owner, mut editor, mut ctx, mut output) = picker();
        ctx.input.push_shortcut(cpui::Shortcut::new('a'));
        ctx.input.text.push('a');
        ctx.input
            .push_shortcut(cpui::Shortcut::new(cpui::Key::Down));
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "a");
        assert_eq!(owner.borrow().ui.picker.as_ref().unwrap().cursor, Some(0));
    }

    #[test]
    fn rename_places_caret_at_end_then_command_arrows_reach_field_edges() {
        use cpui::Shortcut;
        let (owner, mut editor, mut ctx, mut output) = picker();
        owner.borrow_mut().begin_field("Left half".into());
        ctx.frame(&mut output, &mut editor);
        ctx.input.text = " 1".into();
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "Left half 1");
        ctx.input.push_shortcut(Shortcut::command(Key::Left));
        ctx.frame(&mut output, &mut editor);
        ctx.input.shift = true;
        ctx.input
            .push_shortcut(Shortcut::command(Key::Right).shift());
        ctx.frame(&mut output, &mut editor);
        ctx.input.shift = false;
        ctx.input.text = "Right half".into();
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "Right half");
    }

    #[test]
    fn cycle_name_includes_final_character_typed_in_the_enter_frame() {
        let (owner, mut editor, mut ctx, mut output) = picker();
        {
            let mut s = owner.borrow_mut();
            s.page = Page::Keys;
            s.open(Sheet::Cycle);
            s.ui.selected = Some(0);
            s.ui.editing_cycle_name = true;
            s.begin_field(String::new());
        }
        ctx.frame(&mut output, &mut editor);
        ctx.input.text = "First".into();
        ctx.input.push_shortcut(cpui::Shortcut::new(Key::Enter));
        ctx.frame(&mut output, &mut editor);
        assert_eq!(
            owner.borrow().cfg.bindings[0].name.as_deref(),
            Some("First")
        );
        assert!(!owner.borrow().ui.editing_cycle_name);
    }

    #[test]
    fn command_delete_removes_prefix_or_selected_text() {
        use cpui::Shortcut;
        let (owner, mut editor, mut ctx, mut output) = picker();
        ctx.input.text = "Move to 左上角".into();
        ctx.frame(&mut output, &mut editor);
        ctx.input.push_shortcut(Shortcut::new(Key::Left));
        ctx.frame(&mut output, &mut editor);
        ctx.input.push_shortcut(Shortcut::command(Key::Backspace));
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "角");
        ctx.input.push_shortcut(Shortcut::command('z'));
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "Move to 左上角");
        ctx.input.shift = true;
        ctx.input.push_shortcut(Shortcut::new(Key::Left).shift());
        ctx.frame(&mut output, &mut editor);
        ctx.input.shift = false;
        ctx.input.push_shortcut(Shortcut::command(Key::Delete));
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "Move to 左角");
    }

    #[test]
    fn editor_only_shares_committed_ime_text() {
        let (owner, mut editor, mut ctx, mut output) = picker();
        ctx.input.preedit = "shanghai".into();
        ctx.input.push_key(cpui::Key::Down);
        ctx.input.push_key(cpui::Key::Escape);
        ctx.frame(&mut output, &mut editor);
        assert!(owner.borrow().ui.field.text.is_empty());
        assert!(owner.borrow().ui.picker.as_ref().unwrap().cursor.is_none());
        ctx.input.preedit.clear();
        ctx.input.text = "上海⌘".into();
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "上海⌘");
        for key in ['a', 'c'] {
            ctx.input.push_shortcut(cpui::Shortcut::command(key));
            let frame = ctx.frame(&mut output, &mut editor);
            if key == 'c' {
                assert_eq!(frame.clipboard.as_deref(), Some("上海⌘"));
            }
        }
        ctx.input.push_shortcut(cpui::Shortcut::command('x'));
        let cut = ctx.frame(&mut output, &mut editor);
        assert!(owner.borrow().ui.field.text.is_empty());
        ctx.input.push_shortcut(cpui::Shortcut::command('v'));
        ctx.input.text = cut.clipboard.unwrap();
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "上海⌘");
        owner.borrow_mut().begin_field("新动作".into());
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.field.text, "新动作");
    }

    #[test]
    fn exclusion_replacement_text_is_committed_once_after_backspace() {
        let (owner, mut editor, mut ctx, mut output) = exclusions();
        owner.borrow_mut().ui.query = "app1".into();
        ctx.input.push_shortcut(cpui::Shortcut::new(Key::Backspace));
        ctx.input.push_shortcut(cpui::Shortcut::new('2'));
        ctx.input.text.push('2');
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.query, "app2");
    }

    #[test]
    fn exclusion_commit_precedes_editing_key_in_the_same_frame() {
        let (owner, mut editor, mut ctx, mut output) = exclusions();
        ctx.input.text = "示例应用".into();
        ctx.input.push_shortcut(cpui::Shortcut::new(Key::Backspace));
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.query, "示例应");
        ctx.input.text = "用".into();
        ctx.input.push_shortcut(cpui::Shortcut::new(Key::Space));
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.query, "示例应用 ");
    }

    #[test]
    fn app_exclusion_pastes_the_text_of_the_shortcut_frame_once() {
        let (owner, mut editor, mut ctx, mut output) = exclusions();
        ctx.input.push_shortcut(cpui::Shortcut::command('v'));
        ctx.input.text = " org.example.TestApp ".into();
        ctx.frame(&mut output, &mut editor);
        assert_eq!(owner.borrow().ui.query, "org.example.TestApp");
        assert!(editor.cx.paste.is_none());
    }
}
