//! The original quick-float layout, using the same switches, menus and cards as
//! the other Xoop settings. Clipboard persistence requires explicit consent.
use super::*;

pub(super) const POSITIONS: [u8; 5] = [0, 2, 1, 3, 4];
pub(super) const DAYS: [i32; 5] = [7, 30, 60, -2, -1];
pub(super) const PAGE_SIZES: [i32; 4] = [10, 50, 100, -1];

pub(super) fn count(n: i32) -> String {
    tr("{n} 条").replace("{n}", &n.to_string())
}

pub(super) fn duration(days: i32) -> String {
    tr("{n} 天").replace("{n}", &days.to_string())
}

pub(super) enum Prompt {
    Storage(bool, bool),
    Threads(String, bool),
    Days(String, bool),
    PageSize(String, bool),
}

impl Settings {
    pub(super) fn clipboard_prompt_key(&mut self, key: &str, cx: &mut Cx) {
        match key {
            "escape" => self.ui.tools.close_menu(),
            "enter" => {
                let Some(prompt) = self.ui.tools.clip_prompt.take() else {
                    return;
                };
                let cfg = &mut self.cfg.tools.clipboard;
                match prompt {
                    Prompt::Storage(persist, encrypt) => {
                        cfg.persist = persist;
                        cfg.encrypt = encrypt;
                    }
                    Prompt::Threads(ref text, _) => {
                        let Some(n) = text.parse::<u16>().ok().filter(|n| *n > 0) else {
                            self.ui.tools.clip_prompt = Some(prompt);
                            cx.notify();
                            return;
                        };
                        self.cfg.tools.video_threads = if n > 64 { 0 } else { n as u8 };
                    }
                    Prompt::PageSize(ref text, _) => {
                        let Some(n) = text.parse::<i32>().ok().filter(|n| *n >= 10) else {
                            self.ui.tools.clip_prompt = Some(prompt);
                            cx.notify();
                            return;
                        };
                        cfg.page_size = if n > 3333 { -1 } else { n };
                    }
                    Prompt::Days(ref text, _) => {
                        let Ok(n) = text.parse::<i32>() else {
                            self.ui.tools.clip_prompt = Some(prompt);
                            return;
                        };
                        cfg.days = if (1..=3333).contains(&n) { n } else { -1 };
                    }
                }
                self.save(cx);
            }
            _ => {
                let (text, replace, max) = match self.ui.tools.clip_prompt.as_mut() {
                    Some(Prompt::Days(text, replace) | Prompt::PageSize(text, replace)) => {
                        (text, replace, 3333)
                    }
                    Some(Prompt::Threads(text, replace)) => (text, replace, 64),
                    _ => return,
                };
                match key {
                    "backspace" | "delete" => {
                        if *replace {
                            text.clear();
                        } else {
                            text.pop();
                        }
                    }
                    "up" | "down" => {
                        let delta = if key == "up" { 1 } else { -1 };
                        *text = (text.parse::<i32>().unwrap_or(0) + delta)
                            .clamp(0, max)
                            .to_string();
                    }
                    "select-all" => {
                        *replace = true;
                        cx.notify();
                        return;
                    }
                    digits if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
                        let len = if *replace { 0 } else { text.len() };
                        if len + digits.len() > 4 {
                            return;
                        }
                        if *replace {
                            text.clear();
                        }
                        text.push_str(digits);
                    }
                    _ => return,
                }
                *replace = false;
            }
        }
        cx.notify();
    }

    pub(super) fn clipboard_prompt(&self, prompt: &Prompt, cx: &mut Cx) -> Div {
        let (title, help) = match prompt {
            Prompt::Threads(..) => ("编码线程", "输入 1–64，超过上限表示不限制。"),
            Prompt::PageSize(..) => ("每页加载条数", "输入 10–3333，超过上限则一次加载全部记录。"),
            Prompt::Days(..) => (
                "保留时长",
                "输入 1–3333 天。0 或超过上限表示永久保留，收藏不受影响。",
            ),
            Prompt::Storage(false, _) => ("保存到本机", "停止保存后，已有的本机记录将保留。"),
            Prompt::Storage(true, true) => (
                "内容加密",
                if cfg!(windows) {
                    "在本机保存历史记录，并使用当前 Windows 帐户加密。"
                } else {
                    "仅在本机加密保存。"
                },
            ),
            Prompt::Storage(true, false) => ("保存到本机", "剪切板历史将以未加密形式保存在本机。"),
        };
        let mut body = stack()
            .p(px(12.))
            .gap(px(12.))
            .child(self.caption(tr(help)));
        if let Prompt::Days(text, replace)
        | Prompt::PageSize(text, replace)
        | Prompt::Threads(text, replace) = prompt
        {
            let step = |label, key, cx: &mut Cx| {
                self.button(key, label, cx, move |s, cx| s.clipboard_prompt_key(key, cx))
                    .w(px(32.))
                    .bg(self.fill())
            };
            body = body.child(
                div()
                    .flex()
                    .gap(px(6.))
                    .items_center()
                    .child(step("−", "down", cx))
                    .child(
                        center()
                            .flex_1()
                            .h(px(30.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(self.control_accent())
                            .child(
                                div()
                                    .when(*replace, |d| d.bg(self.control_accent().alpha(0.25)))
                                    .child(if *replace && !text.is_empty() {
                                        text.clone()
                                    } else {
                                        format!("{text}│")
                                    }),
                            ),
                    )
                    .child(step("+", "up", cx)),
            );
        }
        body = body.child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(
                    self.button("clipboard-cancel", tr("取消"), cx, |s, cx| {
                        s.clipboard_prompt_key("escape", cx)
                    })
                    .bg(self.fill())
                    .px(px(12.)),
                )
                .child(
                    self.primary_button("clipboard-confirm", tr("确认"), cx, |s, cx| {
                        s.clipboard_prompt_key("enter", cx)
                    })
                    .px(px(12.)),
                ),
        );
        column().child(self.section(tr(title), self.group().child(body)))
    }

    fn storage_switch(&self, encrypt: bool, cx: &mut Cx) -> Div {
        let cfg = self.cfg.tools.clipboard;
        let (label, on) = if encrypt {
            (tr("内容加密"), cfg.encrypt)
        } else {
            (tr("保存到本机"), cfg.persist)
        };
        let hover = self.fill();
        div().child(
            self.row()
                .id(label)
                .min_h(px(38.))
                .h_auto()
                .py(px(8.))
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .child(div().min_w_0().child(label))
                .child(self.switch(on))
                .on_click(cx.listener(move |s, _, _, cx| {
                    let cfg = s.cfg.tools.clipboard;
                    s.ui.tools.clip_prompt = Some(if encrypt {
                        Prompt::Storage(true, !cfg.encrypt)
                    } else {
                        Prompt::Storage(!cfg.persist, cfg.encrypt)
                    });
                    cx.notify()
                })),
        )
    }

    pub(super) fn clipboard_settings(&self, cx: &mut Cx) -> Div {
        if let Some(prompt) = &self.ui.tools.clip_prompt {
            return self.clipboard_prompt(prompt, cx);
        }
        let tools = &self.cfg.tools;
        let cfg = tools.clipboard;
        let pair = |a: Div, b: Div| {
            if !matches!(crate::i18n::active_code(), "zh" | "zh_hant") {
                return self.rows([a, b]);
            }
            let card = |v: Div| self.group().child(v).text_size(px(12.)).min_w_0().flex_1();
            div().flex().gap(px(6.)).child(card(a)).child(card(b))
        };
        // Translation still uses the quick panel controls when monitoring is off.
        let mut switch = stack().gap(px(5.)).child(self.rows([self.toggle(
            tr("启用剪切板"),
            tools.history,
            |c| c.tools.history ^= true,
            cx,
        )]));
        if let Some(notice) = self.desktop.clipboard_notice(tools) {
            switch = switch.child(self.caption(notice).mx(px(10.)).text_color(rgb(0xe08720)));
        }
        let previews = pair(
            self.toggle(
                tr("悬停预览"),
                cfg.hover,
                |c| c.tools.clipboard.hover ^= true,
                cx,
            )
            .tooltip(tr("指向截图历史或剪切板卡片时预览内容。")),
            self.toggle(
                tr("记住浮窗尺寸"),
                cfg.remember_size,
                |c| {
                    c.tools.clipboard.remember_size ^= true;
                    c.tools.clipboard.sizes = Default::default();
                },
                cx,
            )
            .tooltip(tr("分别记住剪切板和快捷翻译的窗口大小。")),
        );
        let quick = stack().gap(px(6.)).child(previews).child(
            self.rows([
                self.tool_choice(OptionRow::Position, cx),
                self.tool_choice(OptionRow::PageSize, cx)
                    .tooltip(tr("每次加载的记录越少，剪切板浮窗打开越快。")),
            ]),
        );
        let clipboard = stack()
            .gap(px(6.))
            .child(pair(
                self.storage_switch(false, cx),
                self.storage_switch(true, cx).tooltip(tr(if cfg!(windows) {
                    "在本机保存历史记录，并使用当前 Windows 帐户加密。"
                } else {
                    "仅在本机加密保存。"
                })),
            ))
            .child(pair(
                self.toggle(
                    tr("双击输出"),
                    cfg.double_click,
                    |c| c.tools.clipboard.double_click ^= true,
                    cx,
                )
                .tooltip(tr("单击预览，双击粘贴到原窗口。")),
                self.tool_choice(OptionRow::Output, cx)
                    .tooltip(tr("可逐条粘贴，或合并后一次粘贴。部分应用不支持合并。")),
            ))
            .child(pair(
                self.tool_choice(OptionRow::Retention, cx).tooltip(tr(
                    "输入 1–3333 天。0 或超过上限表示永久保留，收藏不受影响。",
                )),
                self.toggle(
                    tr("图片自动识别"),
                    cfg.auto_ocr,
                    |c| c.tools.clipboard.auto_ocr ^= true,
                    cx,
                )
                .tooltip(tr("在本机识别图片中的文字，供搜索使用。")),
            ))
            .when(!cfg.persist, |d| {
                d.child(
                    self.caption(tr("仅在内存中保留历史记录，关闭后清空。"))
                        .mx(px(10.)),
                )
            });
        let mut body = column()
            .child(switch)
            .child(self.section(tr("快捷浮窗"), quick))
            .child(self.section(tr("剪切板"), clipboard));
        if let Some(message) = self.desktop.clipboard_error() {
            body = body.child(
                self.caption(tr(message))
                    .mx(px(10.))
                    .text_color(rgb(0xef5350)),
            );
        }
        body
    }
}
