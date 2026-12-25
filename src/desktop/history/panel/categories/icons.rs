//! The six Unicode groups follow ClipEmojiData.h.
use super::*;
use std::sync::OnceLock;
const GROUPS: &[(&str, &str)] = &[
    (
        "表情",
        "🙂 🙃 😉 😊 😇 🥰 😍 🤩 😘 😋 😛 😜 🤪 😝 🤑 🤗 🤭 🤫 🤔 🤐 🤨 😐 😑 😶 😏 😒 🙄 😬 🤥 😌 😔 😪 🤤 😴 😷 🤒 🤕 🤢 🤮 🤧 🥵 🥶 🥴 😵 🤯 🤠 🥳 😎 🤓 🧐 😕 😟 🙁 😮 😯 😲 😳 🥺 😨 😰 😥 😢 😭 😱 😖 😣 😞 😓 😩 😫 🥱 😤 😡 😠 🤬 😈 👿 💀 💩 🤡 👻 👽 🤖",
    ),
    (
        "人物",
        "👋 🤚 🖐️ ✋ 🖖 👌 🤌 🤏 ✌️ 🤞 🤟 🤘 🤙 👈 👉 👆 👇 ☝️ 👍 👎 ✊ 👊 🤛 🤜 👏 🙌 👐 🤲 🤝 🙏 ✍️ 💅 🤳 💪 👀 👁️ 👄 👶 👦 👧 🧑 👨 👩 🧓 👴 👵 🙈 🙉 🙊",
    ),
    (
        "自然",
        "🐶 🐱 🐭 🐹 🐰 🦊 🐻 🐼 🐨 🐯 🦁 🐮 🐷 🐸 🐵 🐔 🐧 🐦 🐤 🦆 🦅 🦉 🐺 🐗 🐴 🦄 🐝 🐛 🦋 🐌 🐞 🐢 🐍 🦎 🐙 🦑 🦐 🦀 🐡 🐠 🐟 🐬 🐳 🐋 🦈 🌵 🎄 🌲 🌳 🌴 🌱 🌿 🍀 🌷 🌹 🥀 🌺 🌸 🌼 🌻 🌞 🌙 ⭐ 🌟 ✨ ⚡ 🔥 🌈 ☁️ ⛅ ☀️ 🌧️ ⛈️ ❄️ ☃️ 🌊",
    ),
    (
        "食物",
        "🍎 🍐 🍊 🍋 🍌 🍉 🍇 🍓 🍈 🍒 🍑 🥭 🍍 🥥 🥝 🍅 🥑 🍆 🥔 🥕 🌽 🌶️ 🥒 🥬 🥦 🍄 🥜 🍞 🥐 🥖 🥨 🧀 🥚 🍳 🥞 🧇 🥓 🍔 🍟 🍕 🌭 🥪 🌮 🌯 🥙 🍜 🍝 🍣 🍱 🍤 🍚 🍙 🍘 🍥 🥠 🍢 🍡 🍧 🍨 🍦 🍰 🎂 🍮 🍭 🍬 🍫 🍿 🍩 🍪 ☕ 🍵 🧃 🥤 🍶 🍺 🍻 🥂 🍷 🥃 🍸 🍹",
    ),
    (
        "物品",
        "📱 💻 ⌨️ 🖥️ 🖨️ 🖱️ 💾 💿 📀 🎥 📷 📸 📹 📼 🔍 🔎 💡 🔦 🏮 📔 📕 📗 📘 📙 📚 📖 🔖 🧷 📌 📍 ✂️ 🗑️ 🔒 🔓 🔑 🔨 🔧 🔩 ⚙️ 🧲 💣 🧨 🛡️ 🔮 📦 📫 📮 📝 ✏️ 🖊️ 🖌️ 🖍️ 📎 📏 📐 🗂️ 📁 📂 🗓️ 📅 📆 🗒️ 📊 📈 📉",
    ),
    (
        "符号",
        "❤️ 🧡 💛 💚 💙 💜 🖤 🤍 🤎 💔 ❣️ 💕 💞 💓 💗 💖 💘 💝 💟 ☮️ ✝️ ☪️ 🕉️ ☸️ ✡️ 🔯 🕎 ☯️ ☦️ 🛐 ⛎ ♈ ♉ ♊ ♋ ♌ ♍ ♎ ♏ ♐ ♑ ♒ ♓ ⚛️ ✅ ❌ ❎ ✔️ ☑️ 🔘 🔴 🟠 🟡 🟢 🔵 🟣 ⚫ ⚪ 🟤 🔺 🔻 🔸 🔹 🔶 🔷 🔳 🔲 ▪️ ▫️ ◾ ◽ ◼️ ◻️ 🟥 🟧 🟨 🟩 🟦 🟪 ⬛ ⬜ 🟫 🔔 🔕 📢 📣 💬 💭 ♠️ ♥️ ♦️ ♣️ 🃏 🀄 🎴",
    ),
];

fn groups() -> &'static [(&'static str, Vec<&'static str>)] {
    static ICONS: OnceLock<Vec<(&str, Vec<&str>)>> = OnceLock::new();
    ICONS.get_or_init(|| {
        // Filter unsupported glyphs on older Windows releases. The font
        // bytes are needed only while building this small availability list.
        let data = std::env::var_os("WINDIR").and_then(|root| {
            std::fs::read(std::path::Path::new(&root).join("Fonts/seguiemj.ttf")).ok()
        });
        let face = data
            .as_deref()
            .and_then(|data| ttf_parser::Face::parse(data, 0).ok());
        GROUPS
            .iter()
            .map(|&(name, symbols)| {
                let icons = symbols
                    .split_whitespace()
                    .filter(|icon| {
                        face.as_ref().is_none_or(|font| {
                            icon.chars().all(|c| {
                                matches!(c, '\u{FE0E}' | '\u{FE0F}' | '\u{200D}')
                                    || font.glyph_index(c).is_some()
                            })
                        })
                    })
                    .collect();
                (name, icons)
            })
            .collect()
    })
}

fn cell(ui: &mut Ui<'_>, symbol: &str, active: bool, side: f32) -> bool {
    let t = ui.theme();
    let (_, response) = ui
        .row()
        .size(side, side)
        .rounded(8)
        .center()
        .bg(if active { GREEN.alpha(0.17) } else { t.muted })
        .hover(|s| s.bg(t.border))
        .children_with_response(|ui| {
            ui.text(if symbol.is_empty() { "⊘" } else { symbol })
                .text_size(20.);
        });
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    response.clicked()
}

pub(super) fn field(ui: &mut Ui<'_>, dialog: &mut Dialog, width: f32, h: f32) -> bool {
    let mut submit = false;
    ui.row()
        .h(32)
        .w_fill()
        .gap(8)
        .items_center()
        .children(|ui| {
            if cell(ui, &dialog.style.icon, dialog.picker, 32.) {
                dialog.picker = !dialog.picker;
                ui.request_repaint();
            }
            let input = ui
                .text_input(&mut dialog.draft)
                .w_fill()
                .h(32)
                .max_length(80)
                .placeholder(tr("分类名称"))
                .response();
            if std::mem::take(&mut dialog.focus) {
                ui.focus(&input);
            }
            if input.pressed() {
                dialog.picker = false;
            }
            submit = input.submitted() && ui.input().preedit.is_empty();
        });
    if dialog.picker {
        let t = ui.theme();
        let side = ((width - 52.) / 7.).min(38.);
        let mut selected = None;
        enum Row {
            Title(&'static str),
            Symbols(&'static [&'static str]),
        }
        static ROWS: OnceLock<Vec<Row>> = OnceLock::new();
        let rows = ROWS.get_or_init(|| {
            let mut rows = vec![Row::Symbols(&[""])];
            for &(title, ref icons) in groups() {
                rows.push(Row::Title(title));
                rows.extend(icons.chunks(7).map(Row::Symbols));
            }
            rows
        });
        ui.column()
            .w_fill()
            .h((h - 190.).clamp(56., 158.))
            .py(4)
            .bg(t.muted)
            .rounded(8)
            .children(|ui| {
                ui.list(rows.len())
                    .fill()
                    .estimated_row_height(side + 2.)
                    .show(|ui, i| {
                        ui.row().w_fill().center().children(|ui| match &rows[i] {
                            Row::Title(title) => ui
                                .row()
                                .w(side * 7. + 12.)
                                .h(22)
                                .items_center()
                                .children(|ui| {
                                    ui.text(tr(title)).text_size(12).muted();
                                }),
                            Row::Symbols(symbols) => ui
                                .row()
                                .w(side * 7. + 12.)
                                .h(side + 2.)
                                .gap(2)
                                .children(|ui| {
                                    for &symbol in symbols.iter() {
                                        if cell(ui, symbol, dialog.style.icon == symbol, side) {
                                            selected = Some(symbol);
                                        }
                                    }
                                }),
                        });
                    });
            });
        if let Some(icon) = selected {
            dialog.style.icon = icon.to_owned();
            if icon.is_empty() {
                dialog.style.hide = false;
            }
            dialog.picker = false;
            dialog.focus = true;
            ui.request_repaint();
        }
    }
    submit
}
