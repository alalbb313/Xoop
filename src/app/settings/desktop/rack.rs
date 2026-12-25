//! The rack uses one-based screen labels. A saved index of -1 follows the pointer.
use super::*;

// Keep the swatches in the same order as the rack artwork.
pub(super) const THEMES: [(&str, u32); 4] = [
    ("银灰", 0xdce3ec),
    ("奶白", 0xf3f0e8),
    ("木棉", 0xdfc5a3),
    ("深沉", 0x575e66),
];

thread_local! {
    static PREVIEWS: std::cell::RefCell<Option<[Arc<Image>;4]>> = const {std::cell::RefCell::new(None)};
}

pub(in crate::app::settings) fn release_previews() {
    drop(PREVIEWS.take());
}

impl Settings {
    pub(super) fn rack_settings(&self, cx: &mut Cx) -> Div {
        let r = self.cfg.tools.rack;
        let mut page = column().child(
            stack()
                .gap(px(5.))
                .child(self.group().child(self.toggle(
                    tr("晾衣架"),
                    r.enabled,
                    |c| c.tools.rack.enabled ^= true,
                    cx,
                )))
                .child(
                    self.caption(tr(
                        "自动上绳后，截图和便签会保存在本机。剪切板历史默认开启。",
                    ))
                    .mx(px(8.)),
                ),
        );
        if !r.enabled {
            return page;
        }
        let mut themes = div().flex().gap(px(5.)).w_full();
        let images = PREVIEWS.with_borrow_mut(|cell| {
            cell.get_or_insert_with(|| {
                crate::desktop::RackConfig::previews()
                    .map(|data| Arc::new(Image::from_bytes(ImageFormat::Png, data.to_vec())))
            })
            .clone()
        });
        for (i, picture) in images.into_iter().enumerate() {
            let chosen = i as i32 == r.theme;
            themes = themes.child(
                stack()
                    .id(("rack-preview", i))
                    .min_w_0()
                    .flex_1()
                    .cursor_pointer()
                    .gap(px(3.))
                    .items_center()
                    .p(px(3.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if chosen { self.accent() } else { self.line() })
                    .child(
                        img(picture)
                            .w_full()
                            .h(px(43.))
                            .rounded(px(4.))
                            .overflow_hidden(),
                    )
                    .child(self.caption(tr(THEMES[i].0)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.cfg.tools.rack.theme = i as i32;
                        s.save(cx)
                    })),
            );
        }
        let collection = self.rows([
            self.toggle(
                tr("截图自动上绳"),
                r.auto_capture,
                |c| c.tools.rack.auto_capture ^= true,
                cx,
            ),
            self.toggle(
                tr("快速贴屏上绳"),
                r.quick_pin,
                |c| c.tools.rack.quick_pin ^= true,
                cx,
            ),
            self.toggle(
                tr("隐藏信封"),
                r.hide_envelope,
                |c| c.tools.rack.hide_envelope ^= true,
                cx,
            ),
            self.toggle(
                tr("隐藏置物篮"),
                r.hide_basket,
                |c| c.tools.rack.hide_basket ^= true,
                cx,
            ),
        ]);
        if self.cfg.tools.capture_enabled {
            page = page.child(
                self.group().p(px(4.)).child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .child(self.button("rack-hang", tr("快速上绳"), cx, |s, cx| {
                            s.tool_action(ToolAction::RackHang, cx)
                        }))
                        .child(self.button(
                            "rack-toggle",
                            tr("显示或隐藏晾衣架"),
                            cx,
                            |s, cx| s.tool_action(ToolAction::RackToggle, cx),
                        )),
                ),
            );
        }
        page.child(themes)
            .child(self.rows([
                self.tool_choice(OptionRow::RackTheme, cx),
                self.tool_choice(OptionRow::RackMode, cx),
                self.tool_choice(OptionRow::RackSize, cx),
                self.tool_choice(OptionRow::RackPosition, cx),
                self.tool_choice(OptionRow::RackLimit, cx),
            ]))
            .child(collection)
    }
}
