use super::*;
use crate::i18n::{Language, tr};

const VISIBLE_ROWS: usize = 9;
const ROW_HEIGHT: f32 = 22.;

fn next_language(index: usize, key: &str) -> Option<usize> {
    let count = Language::ALL.len();
    Some(match key {
        "up" => (index + count - 1) % count,
        "down" => (index + 1) % count,
        "pageup" => index.saturating_sub(VISIBLE_ROWS),
        "pagedown" => (index + VISIBLE_ROWS).min(count - 1),
        "home" => 0,
        "end" => count - 1,
        _ => return None,
    })
}

impl Settings {
    pub(super) fn language_chevron(&self, down: bool) -> Div {
        let (name, path) = if down {
            ("chevron.down", "M3 8l9 9 9-9")
        } else {
            ("chevron.up", "M3 16l9-9 9 9")
        };
        symbol(
            name,
            path,
            if self.cfg.dark { 0xb6b6b7 } else { 0x65656a },
            9.,
        )
    }

    pub(super) fn selector_pill(&self, label: impl Into<SharedString>) -> Div {
        self.pill(label)
            .when(crate::i18n::is_rtl(), |d| d.flex_row_reverse())
            .min_h(px(24.))
            .px(px(6.))
            .gap(px(5.))
            .rounded(px(7.))
    }

    pub(super) fn selector_popup(&self) -> Div {
        let rtl = crate::i18n::is_rtl();
        div()
            .flex()
            .flex_col()
            .absolute()
            .top(px(4.))
            .when(rtl, |d| d.left(px(4.)))
            .when(!rtl, |d| d.right(px(4.)))
            .p(px(4.))
            .rounded(px(9.))
            .border_1()
            .border_color(self.line())
            .shadow_lg()
            .bg(self.tone(0xfafafa, 0x393a3d))
            .occlude()
    }

    pub(super) fn language_row(&self, cx: &mut Cx) -> Div {
        let hover = self.fill();
        let rtl = crate::i18n::is_rtl();
        let selector = self
            .row()
            .id("language")
            .when(rtl, |d| d.pl(px(4.)))
            .when(!rtl, |d| d.pr(px(4.)))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(tr("语言"))
            .child(
                self.selector_pill(self.cfg.language.name())
                    .child(self.language_chevron(true)),
            )
            .on_click(cx.listener(|s, _, _, cx| {
                if s.ui.typing.take().is_some() {
                    s.ui.query.clear();
                }
                let index = Language::ALL
                    .iter()
                    .position(|l| *l == s.cfg.language)
                    .unwrap_or(0);
                s.ui.language_menu = Some(index);
                s.ui.language_scroll.scroll_to_item(index);
                cx.notify();
            }));
        let mut row = div().relative().child(selector);
        if let Some(selected) = self.ui.language_menu {
            let list = div()
                .id("languages")
                .h(px(ROW_HEIGHT * VISIBLE_ROWS as f32))
                .overflow_y_scroll()
                .track_scroll(&self.ui.language_scroll)
                .children(Language::ALL.iter().enumerate().map(|(i, language)| {
                    let highlight = self.selection();
                    div()
                        .id(("language-option", i))
                        .cursor_pointer()
                        .flex()
                        .when(rtl, |d| d.flex_row_reverse())
                        .items_center()
                        .h(px(ROW_HEIGHT))
                        .rounded(px(5.))
                        .px(px(5.))
                        .when(selected == i, |d| d.bg(self.control_accent().alpha(0.18)))
                        .hover(move |d| d.bg(highlight))
                        .child(div().w(px(16.)).child(if self.cfg.language == *language {
                            "✓"
                        } else {
                            ""
                        }))
                        .child(language.name())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            cx.stop_propagation();
                            s.select_language(i, cx);
                        }))
                }));
            // Let the widest localized row set the width, even when it is
            // outside the scroll viewport. Anchor only the trailing edge.
            let menu = self
                .selector_popup()
                .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                    s.ui.language_menu = None;
                    cx.notify();
                }))
                .child(self.language_scroll_button(false, cx))
                .child(list)
                .child(self.language_scroll_button(true, cx));
            row = row.child(deferred(menu).with_priority(2));
        }
        row
    }

    fn language_scroll_button(&self, down: bool, cx: &mut Cx) -> Stateful<Div> {
        let hover = self.selection();
        center()
            .id(if down {
                "languages-next"
            } else {
                "languages-prev"
            })
            .h(px(16.))
            .rounded(px(5.))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(self.language_chevron(down))
            .on_click(cx.listener(move |s, _, _, cx| {
                cx.stop_propagation();
                let scroll = &s.ui.language_scroll;
                let top = scroll.top_item();
                let next = if down {
                    (top + VISIBLE_ROWS - 1).min(Language::ALL.len() - VISIBLE_ROWS)
                } else {
                    top.saturating_sub(VISIBLE_ROWS - 1)
                };
                scroll.scroll_to_top_of_item(next);
                cx.notify();
            }))
    }

    fn select_language(&mut self, index: usize, cx: &mut Cx) {
        self.ui.language_menu = None;
        self.cfg.language = Language::ALL[index];
        self.save(cx);
    }

    pub(super) fn language_key(&mut self, e: &KeyDownEvent, cx: &mut Cx) -> bool {
        let Some(i) = self.ui.language_menu else {
            return false;
        };
        match e.keystroke.key.as_str() {
            "enter" | "space" => self.select_language(i, cx),
            "escape" | "tab" => self.ui.language_menu = None,
            key => {
                if let Some(next) = next_language(i, key) {
                    self.ui.language_menu = Some(next);
                    self.ui.language_scroll.scroll_to_item(next);
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_uses_the_widest_label_at_the_current_font_size() {
        use crate::app::visual_tests::TestView;
        use async_executor::LocalExecutor;
        use std::rc::Rc;

        struct Menu(TestView, f32);
        impl cpui::App for Menu {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                let view = &mut self.0;
                let mut window = Window::new(ui);
                let row = view
                    .owner
                    .borrow()
                    .language_row(&mut view.cx)
                    .w_full()
                    .text_size(self.1);
                surface(row, ui, &mut view.view, &mut window, &mut view.cx);
            }
        }

        let owner = Settings::test_window(Config::default());
        owner.borrow_mut().ui.language_menu = Some(1);
        let scroll = owner.borrow().ui.language_scroll.clone();
        let executor = Rc::new(LocalExecutor::new());
        let mut menu = Menu(
            TestView {
                owner: owner.clone(),
                cx: App::new(&owner, &executor),
                view: Surface::default(),
            },
            12.,
        );
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut output = cpui::Offscreen::new(360., 320., 1.25).unwrap();
        ctx.frame(&mut output, &mut menu);
        let compact = scroll.bounds();
        assert_eq!(compact.size.height, VISIBLE_ROWS as f32 * ROW_HEIGHT);
        scroll.scroll_to_item(Language::ALL.len() - 1);
        ctx.frame(&mut output, &mut menu);
        assert_eq!(scroll.top_item(), Language::ALL.len() - VISIBLE_ROWS);
        assert_eq!(scroll.bounds(), compact);
        menu.1 = 16.;
        ctx.frame(&mut output, &mut menu);
        assert!(scroll.bounds().size.width > compact.size.width);
        assert_eq!(scroll.bounds().right(), compact.right());
        scroll.scroll_to_top_of_item(0);
        ctx.frame(&mut output, &mut menu);
        let selected = scroll.bounds_for_item(1).unwrap().center();
        ctx.input.pointer = Some((selected.x, selected.y));
        ctx.input.pressed = true;
        ctx.input.released = true;
        ctx.frame(&mut output, &mut menu);
        let settings = owner.borrow();
        assert_eq!(settings.cfg.language, Language::Simplified);
        assert!(settings.ui.language_menu.is_none());
    }

    #[test]
    fn keyboard_reaches_languages_beyond_first_page() {
        let last = Language::ALL.len() - 1;
        assert_eq!(next_language(0, "up"), Some(last));
        assert_eq!(next_language(last, "down"), Some(0));
        assert_eq!(next_language(0, "pagedown"), Some(VISIBLE_ROWS));
        assert_eq!(next_language(last, "pagedown"), Some(last));
        assert_eq!(next_language(last, "home"), Some(0));
        assert_eq!(next_language(0, "end"), Some(last));
    }
}
