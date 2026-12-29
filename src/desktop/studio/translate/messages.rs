//! Compact quick-translation conversation. The right edge of a result
//! reserves space for the copy control even while it is hidden.
use super::*;
use cpui::{Color, CursorIcon, Rect};

const COPY_FEEDBACK: Duration = Duration::from_millis(1200);

fn source(ui: &mut Ui<'_>, text: &str, width: f32) {
    let theme = ui.theme();
    ui.row().w_fill().justify_end().children(|ui| {
        ui.column()
            .min_w(0)
            .max_w(width)
            .rounded(9)
            .bg(theme.accent)
            .px(8)
            .py(10)
            .children(|ui| {
                ui.text(text)
                    .selectable()
                    .text_color(theme.accent_foreground)
                    .text_size(13)
                    .line_height(19);
            });
    });
}

fn copy_button(ui: &mut Ui<'_>, show: bool, copied: bool) -> bool {
    let response = ui.canvas(28., 28.).aria_label(tr("复制译文")).paint(|p| {
        if !show && !p.response().hovered() {
            return;
        }
        let hover = p.response().hovered();
        let theme = *p.theme();
        let color = if copied {
            Color::hex(0x34c759)
        } else if hover {
            theme.foreground
        } else {
            theme.muted_foreground
        };
        p.rounded(Rect::new(0., 0., 28., 28.), 7., theme.border);
        p.rounded(
            Rect::new(1., 1., 26., 26.),
            6.,
            if hover {
                theme.accent.alpha(0.18)
            } else {
                theme.surface
            },
        );
        crate::desktop::board::toolbar::symbol(
            p,
            if copied { '\u{e648}' } else { '\u{e647}' },
            (14., 14.),
            15.,
            color,
        );
    });
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    response.clicked()
}

impl Panel {
    pub(super) fn output(&mut self, ui: &mut Ui<'_>, editor_width: f32) -> Result<()> {
        // Keep the copy action outside the text measure, even in a narrow
        // popup, and use the extra line length when the panel is widened.
        let width = (editor_width - 76.).clamp(80., 660.);
        if self.active().is_none() && self.bubbles.is_empty() {
            ui.row().fill().center().children(|ui| {
                if let Some(message) = self.recognition_error.as_deref() {
                    let danger = ui.theme().danger;
                    ui.text(message).text_color(danger);
                } else if let Some(message) = self.error {
                    let danger = ui.theme().danger;
                    ui.text(tr(message)).text_color(danger);
                } else if self.missing > 0
                    && self.current.as_ref().is_some_and(|e| !e.source.is_empty())
                {
                    ui.column().gap(6).items_center().children(|ui| {
                        ui.icon(IconName::Download).size(24);
                        ui.text(tr("下载语言包")).text_size(17);
                    });
                } else {
                    ui.text(tr("输入文本开始翻译吧～")).text_size(18);
                }
            });
            return Ok(());
        }
        if let Some(lookup) = &mut self.lookup {
            lookup.poll();
        }
        let mut selected = None;
        let mut dismiss = false;
        let mut hover = None;
        let mut copy = None;
        let mut cancel = None;
        ui.scroll()
            .fill()
            .pr(4)
            .gap(8)
            .stick_to_end()
            .children(|ui| {
                if let Some(entry) = self.active() {
                    let messages = entry
                        .previous
                        .iter()
                        .map(|(s, t)| (s, t))
                        .chain(std::iter::once((&entry.source, &entry.translated)));
                    for (i, (question, answer)) in messages.enumerate() {
                        source(ui, question, width);
                        let copied = self
                            .copied
                            .is_some_and(|(index, t)| index == i && t.elapsed() < COPY_FEEDBACK);
                        let (clicked, row) = ui
                            .row()
                            .w_fill()
                            .items_end()
                            .gap(8)
                            .children_with_response(|ui| {
                                ui.column()
                                    .min_w(0)
                                    .max_w(width)
                                    .rounded(9)
                                    .bg_muted()
                                    .px(8)
                                    .py(10)
                                    .children(|ui| {
                                        if self.dict_enabled {
                                            let active = self
                                                .lookup
                                                .as_ref()
                                                .filter(|l| l.row == i)
                                                .map(|l| l.index);
                                            if let Some((index, word)) =
                                                dictionary::answer(ui, answer, active)
                                            {
                                                if active == Some(index) {
                                                    dismiss = true;
                                                } else {
                                                    selected = Some((i, index, word));
                                                }
                                            }
                                        } else {
                                            ui.text(answer)
                                                .selectable()
                                                .text_size(13)
                                                .line_height(19);
                                        }
                                    });
                                ui.column().mb(2).children(|ui| {
                                    copy_button(ui, self.message_hover == Some(i), copied)
                                })
                            });
                        if let Some(lookup) = self.lookup.as_ref().filter(|l| l.row == i) {
                            dismiss |= lookup.card(ui);
                        }
                        if row.hovered() {
                            hover = Some(i);
                        }
                        if clicked {
                            copy = Some((i, answer.clone()));
                        }
                    }
                }
                for (i, bubble) in self.bubbles.iter().enumerate() {
                    ui.key(("pending-translation", i), |ui| {
                        source(ui, &bubble.entry.source, width);
                        if !bubble.entry.translated.is_empty() {
                            ui.column()
                                .min_w(0)
                                .max_w(width)
                                .rounded(9)
                                .bg_muted()
                                .px(8)
                                .py(10)
                                .children(|ui| {
                                    ui.text(&bubble.entry.translated)
                                        .selectable()
                                        .text_size(13)
                                        .line_height(19);
                                });
                            return;
                        }
                        ui.row()
                            .items_center()
                            .gap(6)
                            .rounded(9)
                            .bg_muted()
                            .px(8)
                            .py(6)
                            .children(|ui| {
                                ui.spinner().size(16);
                                let name = crate::desktop::TRANSLATORS
                                    [crate::desktop::provider_index(bubble.provider)];
                                let state = if bubble.install {
                                    "下载中…"
                                } else {
                                    "翻译中…"
                                };
                                ui.text(format!("{} · {}", tr(name), tr(state)))
                                    .text_size(13)
                                    .truncate()
                                    .w_fill();
                                if ui.button(tr("取消")).small().ghost().clicked() {
                                    cancel = Some(bubble.token.clone());
                                }
                            });
                    });
                }
                if let Some(message) = self.error {
                    let danger = ui.theme().danger;
                    ui.text(tr(message)).text_color(danger);
                }
            });
        if let Some((row, index, word)) = selected {
            self.lookup = Some(dictionary::Lookup::new(row, index, word, ui.waker()));
            ui.request_repaint();
        } else if dismiss {
            self.lookup = None;
            ui.request_repaint();
        }
        if hover != self.message_hover {
            self.message_hover = hover;
            ui.request_repaint();
        }
        if let Some(key) = cancel {
            self.cancel_bubble(key);
            ui.request_repaint();
        }
        if let Some((i, out)) = copy {
            history::copy_text(ui, &out)?;
            self.copied = Some((i, Instant::now()));
            ui.request_repaint();
            ui.request_repaint_after(COPY_FEEDBACK);
        }
        Ok(())
    }
}
