use super::*;
use crate::i18n::{Language, tr};

const VISIBLE_ROWS: usize = 9;
const ROW_HEIGHT: f32 = 29.;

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
    pub(super) fn language_row(&self, cx: &mut Cx) -> Div {
        let hover = self.fill();
        let selector = self
            .row()
            .id("language")
            .when(crate::i18n::is_rtl(), |d| d.pl(px(4.)))
            .when(!crate::i18n::is_rtl(), |d| d.pr(px(4.)))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(tr("语言"))
            .child(self.pill(format!("{}    ⌄", self.cfg.language.name())))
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
                        .when(crate::i18n::is_rtl(), |d| d.flex_row_reverse())
                        .items_center()
                        .h(px(ROW_HEIGHT))
                        .rounded(px(6.))
                        .px(px(7.))
                        .when(selected == i, |d| d.bg(self.control_accent().alpha(0.18)))
                        .hover(move |d| d.bg(highlight))
                        .child(div().w(px(20.)).child(if self.cfg.language == *language {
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
            let menu = stack()
                .absolute()
                .top(px(2.))
                .when(crate::i18n::is_rtl(), |d| d.left(px(3.)))
                .when(!crate::i18n::is_rtl(), |d| d.right(px(3.)))
                .w(px(210.))
                .p(px(5.))
                .rounded(px(11.))
                .border_1()
                .border_color(self.line())
                .shadow_lg()
                .bg(self.tone(0xfafafa, 0x393a3d))
                .occlude()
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
            .h(px(19.))
            .rounded(px(5.))
            .text_color(self.muted())
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(if down { "⌄" } else { "⌃" })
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
    use super::{Language, VISIBLE_ROWS, next_language};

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
