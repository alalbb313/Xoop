//! Search is shared between Quick Translate and the capture toolbar.
use super::{IconName, LANGUAGES, Ui, tr};
use cpui::Font;

// Language labels come from the fixed pack catalog. Don't shape the whole
// catalog again on every pointer movement or every translated frame.
#[derive(Default)]
pub(super) struct LabelWidth(Option<(u64, f32, f32)>);

impl LabelWidth {
    pub(super) fn widest(&mut self, ui: &Ui<'_>, size: f32) -> f32 {
        let fonts = ui.font_system();
        let revision = fonts.revision();
        if let Some((id, px, width)) = self.0
            && id == revision
            && px == size
        {
            return width;
        }
        let font = Font::ui(size);
        let width = LANGUAGES
            .iter()
            .map(|language| fonts.measure(font, &language.label))
            .fold(0., f32::max)
            .ceil();
        self.0 = Some((revision, size, width));
        width
    }
}

fn aliases(code: &str) -> &'static str {
    match code {
        "en" => "英语 英文 英語 english yingyu yingwen yy",
        "zh" => {
            "中文 简体中文 簡體中文 汉语 chinese simplified hans zh-cn zhongwen jiantizhongwen jtzw"
        }
        "zh_hant" => "繁体中文 繁體中文 chinese traditional zh-tw hant fantizhongwen ftzw",
        "ja" => "日语 日文 日語 japanese riyu riwen ry",
        "ko" => "韩语 韩文 韓語 korean hanyu hy",
        "fr" => "法语 法文 法語 french fayu fy",
        "ru" => "俄语 俄語 russian eyu ey",
        "es" => "西班牙语 西班牙語 spanish xibanyayu xbyy",
        "de" => "德语 德語 german deyu dy",
        "pt" => "葡萄牙语 葡萄牙語 portuguese putaoyayu ptyy",
        "it" => "意大利语 義大利語 italian yidaliyu ydly",
        "nl" => "荷兰语 荷蘭語 dutch helanyu hly",
        "pl" => "波兰语 波蘭語 polish bolanyu bly",
        "uk" => "乌克兰语 烏克蘭語 ukrainian wukelanyu wkly",
        "tr" => "土耳其语 土耳其語 turkish tuerqiyu teqy",
        "ar" => "阿拉伯语 阿拉伯語 arabic alaboyu alby",
        "vi" => "越南语 越南語 vietnamese yuenanyu yny",
        "th" => "泰语 泰語 thai taiyu ty",
        "id" => "印度尼西亚语 印尼语 印尼語 indonesian yinniyu yny",
        "ms" => "马来语 馬來語 malay malaiyu mly",
        "fa" => "波斯语 波斯語 persian farsi bosiyu bsy",
        "hi" => "印地语 印地語 hindi yindiyu ydy",
        "cs" => "捷克语 捷克語 czech jiekeyu jky",
        "sv" => "瑞典语 瑞典語 swedish ruidianyu rdy",
        "da" => "丹麦语 丹麥語 danish danmaiyu dmy",
        "fi" => "芬兰语 芬蘭語 finnish fenlanyu fly",
        "no" => "挪威语 挪威語 norwegian nuoweiyu nwy nb",
        "el" => "希腊语 希臘語 greek xilayu xly",
        "he" => "希伯来语 希伯來語 hebrew xibolaiyu xbly",
        "hu" => "匈牙利语 匈牙利語 hungarian xiongyaliyu xyly",
        "ro" => "罗马尼亚语 羅馬尼亞語 romanian luomaniyayu lmnyy",
        _ => "",
    }
}
pub(super) fn find(query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    let mut rows: Vec<_> = LANGUAGES
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            (q.is_empty()
                || l.label.to_lowercase().contains(&q)
                || l.code.contains(&q)
                || aliases(&l.code).contains(&q))
            .then_some(i)
        })
        .collect();
    if let Some(pos) = rows.iter().position(|&i| LANGUAGES[i].code == q) {
        rows[..=pos].rotate_right(1);
    }
    rows
}
pub(super) fn choose(
    ui: &mut Ui<'_>,
    value: &mut usize,
    query: &mut String,
    label: &str,
    width: f32,
) -> bool {
    let trigger = ui
        .button(&LANGUAGES[*value].label)
        .small()
        .outline()
        .icon_end(IconName::ChevronDown)
        .tooltip(tr(label))
        .response();
    let row_height = ui.theme().row_height;
    let open = ui
        .popover(&trigger)
        .w(width)
        .children(|ui| {
            let input = ui
                .text_input(query)
                .w_fill()
                .small()
                .clearable()
                .max_length(60)
                .placeholder(tr("搜索语言"))
                .response();
            ui.focus_on_open(&input);
            let rows = find(query);
            if rows.is_empty() {
                ui.text(tr("未找到语言")).muted().text_sm();
                return;
            }
            if input.focused() && ui.input().preedit.is_empty() && ui.take_key(cpui::Key::Enter) {
                *value = rows[0];
                ui.close_popover();
                return;
            }
            let height = (rows.len().min(6) as f32 * row_height)
                .min((ui.window_size().1 - 158.).max(row_height));
            ui.scroll().w_fill().h(height).gap(0).children(|ui| {
                for i in rows {
                    ui.key(i, |ui| {
                        ui.row().h(row_height).w_fill().children(|ui| {
                            if ui
                                .menu_item(&LANGUAGES[i].label)
                                .checked(i == *value)
                                .clicked()
                            {
                                *value = i;
                                ui.close_popover();
                            }
                        });
                    });
                }
            });
        })
        .is_some();
    if !open {
        query.clear();
    }
    open
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_native_code_english_and_pinyin() {
        for query in ["JA", "Japanese", "日本語", "日语", "riyu", "ry"] {
            assert_eq!(super::find(query).first(), Some(&5));
        }
        assert_eq!(super::find("zh-TW"), [2]);
    }
}
