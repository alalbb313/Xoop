//! The saved preference is independent of the language currently used by
//! CPUI and the platform menus. System preferences are read outside rendering.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{
    LazyLock, OnceLock,
    atomic::{AtomicU8, Ordering},
};

mod catalog;

type Messages = Vec<String>;

static INDEX: LazyLock<HashMap<&'static str, usize>> = LazyLock::new(|| {
    catalog::ROWS
        .iter()
        .enumerate()
        .map(|(i, row)| (row.0, i))
        .collect()
});

pub(crate) fn unpack<T: serde::de::DeserializeOwned>(data: &[u8]) -> T {
    let mut json = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .read_to_end(&mut json)
        .expect("compressed Xoop catalog");
    serde_json::from_slice(&json).expect("invalid Xoop catalog")
}

// Keep each translation in the executable, including portable builds. Decode
// only the languages in use, once per process, even across native menu threads.
macro_rules! languages {
    ($($variant:ident, $tag:literal, $name:literal;)+) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[repr(u8)]
        pub enum Language {
            #[serde(rename = "zh-Hans")]
            Simplified,
            #[serde(rename = "zh-Hant")]
            Traditional,
            #[serde(rename = "en")]
            English,
            $(#[serde(rename = $tag)] $variant,)+
            #[default]
            #[serde(rename = "system", other)]
            System,
        }

        pub(crate) fn active_code() -> &'static str {
            match Language::from_active(ACTIVE.load(Ordering::Relaxed)) {
                Language::Simplified => "zh",
                Language::Traditional => "zh_hant",
                $(Language::$variant => $tag.split('-').next().unwrap(),)+
                _ => "en",
            }
        }

        impl Language {
            pub const ALL: &[Self] = &[
                Self::System, Self::Simplified, Self::Traditional, Self::English,
                $(Self::$variant,)+
            ];

            pub fn name(self) -> &'static str {
                match self {
                    Self::System => tr("跟随系统"),
                    Self::Simplified => "简体中文",
                    Self::Traditional => "繁體中文",
                    Self::English => "English",
                    $(Self::$variant => $name,)+
                }
            }

            fn from_base(base: &str) -> Option<Self> {
                $(if $tag.split('-').next() == Some(base) {
                    return Some(Self::$variant);
                })+
                None
            }

            fn messages(self) -> Option<&'static Messages> {
                match self {
                    $(Self::$variant => {
                        static TEXT: OnceLock<Messages> = OnceLock::new();
                        Some(TEXT.get_or_init(|| {
                            unpack(include_bytes!(concat!(env!("OUT_DIR"), "/", $tag, ".json.z")))
                        }))
                    },)+
                    _ => None,
                }
            }

            #[cfg(test)]
            fn original_messages(self) -> Option<HashMap<String, String>> {
                match self {
                    $(Self::$variant => Some(serde_json::from_str(
                        include_str!(concat!("i18n/", $tag, ".json"))
                    ).unwrap()),)+
                    _ => None,
                }
            }

            fn from_active(id: u8) -> Self {
                match id {
                    v if v == Self::English as u8 => Self::English,
                    v if v == Self::Traditional as u8 => Self::Traditional,
                    $(v if v == Self::$variant as u8 => Self::$variant,)+
                    _ => Self::Simplified,
                }
            }
        }
    };
}

languages! {
    Arabic, "ar", "العربية";
    German, "de", "Deutsch";
    Spanish, "es", "Español";
    French, "fr", "Français";
    Hindi, "hi", "हिन्दी";
    Indonesian, "id", "Bahasa Indonesia";
    Italian, "it", "Italiano";
    Japanese, "ja", "日本語";
    Korean, "ko", "한국어";
    Dutch, "nl", "Nederlands";
    Polish, "pl", "Polski";
    Portuguese, "pt-BR", "Português (Brasil)";
    Russian, "ru", "Русский";
    Thai, "th", "ไทย";
    Turkish, "tr", "Türkçe";
    Vietnamese, "vi", "Tiếng Việt";
}

impl Language {
    pub fn is_system(&self) -> bool {
        *self == Self::System
    }

    fn for_locale(tag: &str) -> Option<Self> {
        let tag = tag.split(['.', '@']).next()?.to_ascii_lowercase();
        let mut parts = tag.split(['-', '_']);
        match parts.next()? {
            "en" => Some(Self::English),
            "zh" | "yue" | "cmn" => {
                let mut traditional = tag.starts_with("yue");
                for part in parts {
                    match part {
                        "hans" | "chs" => return Some(Self::Simplified),
                        "hant" | "cht" => return Some(Self::Traditional),
                        "tw" | "hk" | "mo" => traditional = true,
                        _ => {}
                    }
                }
                Some(if traditional {
                    Self::Traditional
                } else {
                    Self::Simplified
                })
            }
            "in" => Some(Self::Indonesian),
            base => Self::from_base(base),
        }
    }

    fn resolve(self, locales: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        if self.is_system() {
            locales
                .into_iter()
                .find_map(|s| Self::for_locale(s.as_ref()))
                .unwrap_or(Self::English)
        } else {
            self
        }
    }
}

// One settings window per process. Native tray menus can also read this
// preference on another thread. No OS calls or locking on the render path.
static ACTIVE: AtomicU8 = AtomicU8::new(Language::Simplified as u8);

pub fn apply(preference: Language) -> bool {
    let language = if preference.is_system() {
        preference.resolve(sys_locale::get_locales())
    } else {
        preference
    };
    ACTIVE.swap(language as u8, Ordering::Relaxed) != language as u8
}

pub fn is_rtl() -> bool {
    ACTIVE.load(Ordering::Relaxed) == Language::Arabic as u8
}

fn translate(key: &str, language: Language) -> &str {
    if matches!(language, Language::System | Language::Simplified) {
        return key;
    }
    let Some(&index) = INDEX.get(key) else {
        return key;
    };
    let (_, tw, en) = catalog::ROWS[index];
    match language {
        Language::Traditional => tw,
        Language::English => en,
        other => other
            .messages()
            .and_then(|messages| messages.get(index))
            .map_or(en, String::as_str),
    }
}

pub fn tr(key: &str) -> &str {
    translate(key, Language::from_active(ACTIVE.load(Ordering::Relaxed)))
}

#[cfg(test)]
mod tests {
    use super::{Language::*, *};

    #[test]
    fn all_catalogs_cover_the_same_messages_and_preserve_placeholders() {
        assert_eq!(INDEX.len(), catalog::ROWS.len());
        for &language in Language::ALL {
            if let Some(original) = language.original_messages() {
                assert_eq!(original.len(), INDEX.len(), "{language:?}");
                assert_eq!(
                    language.messages().unwrap().len(),
                    INDEX.len(),
                    "{language:?}"
                );
                for (key, value) in original {
                    assert_eq!(translate(&key, language), value, "{language:?} {key}");
                }
            }
        }
        for (index, &(key, _, _)) in catalog::ROWS.iter().enumerate() {
            fn placeholders(text: &str) -> Vec<&str> {
                let mut fields = text
                    .split('{')
                    .skip(1)
                    .map(|part| part.split_once('}').expect("unclosed placeholder").0)
                    .collect::<Vec<_>>();
                fields.sort_unstable();
                fields
            }
            for &language in Language::ALL {
                if let Some(messages) = language.messages() {
                    let text = messages
                        .get(index)
                        .unwrap_or_else(|| panic!("{language:?} missing {key}"));
                    assert!(!text.trim().is_empty(), "{language:?} empty {key}");
                    assert_eq!(placeholders(key), placeholders(text), "{language:?} {key}");
                    assert_eq!(
                        key.matches('\n').count(),
                        text.matches('\n').count(),
                        "{language:?} {key}"
                    );
                    assert_eq!(translate(key, language), text, "{language:?} {key}");
                }
            }
            let en = translate(key, English);
            let tw = translate(key, Traditional);
            assert!(!en.trim().is_empty() && !tw.trim().is_empty(), "{key}");
            assert_eq!(placeholders(key), placeholders(en), "{key}");
            assert_eq!(placeholders(key), placeholders(tw), "{key}");
            assert!(!en.chars().any(|c| ('一'..='龥').contains(&c)), "{key}");
        }
        for &action in crate::layout::Action::ALL {
            assert!(INDEX.contains_key(action.label()), "{}", action.id());
        }
        assert_eq!(translate("隐藏菜单栏图标", Traditional), "隱藏選單列圖示");
        assert_eq!(translate("语言", English), "Language");
        assert_eq!(translate("配置…", Simplified), "配置…");
        assert_eq!(translate("Xoop", English), "Xoop");
    }

    #[test]
    fn follows_os_preference_order_script_and_region() {
        for tag in ["zh", "zh_CN.UTF-8", "zh-Hans-HK", "zh-SG", "zh-CHS"] {
            assert_eq!(System.resolve([tag, "en"]), Simplified);
        }
        for tag in ["zh_HK", "zh-TW", "zh-Hant-CN", "zh-MO", "yue-HK", "zh-CHT"] {
            assert_eq!(System.resolve([tag, "en"]), Traditional);
        }
        assert_eq!(System.resolve(["xx", "zh-Hant", "en"]), Traditional);
        assert_eq!(System.resolve(["fr-CA", "zh-Hant", "en"]), French);
        assert_eq!(System.resolve(["de_CH.UTF-8"]), German);
        assert_eq!(System.resolve(["es-419"]), Spanish);
        assert_eq!(System.resolve(["pt-PT"]), Portuguese);
        assert_eq!(System.resolve(["nl-BE"]), Dutch);
        assert_eq!(System.resolve(["in_ID"]), Indonesian);
        assert_eq!(System.resolve(["ar-EG"]), Arabic);
        assert_eq!(System.resolve(["hi-IN"]), Hindi);
        assert_eq!(System.resolve(["tr_TR.UTF-8"]), Turkish);
        assert_eq!(System.resolve(["th-TH"]), Thai);
        assert_eq!(System.resolve(["vi-VN"]), Vietnamese);
        for &language in Language::ALL {
            if !language.is_system() {
                let tag = serde_json::to_value(language).unwrap();
                assert_eq!(System.resolve([tag.as_str().unwrap()]), language);
                assert_eq!(Language::from_active(language as u8), language);
            }
        }
        assert_eq!(System.resolve(["en_GB.UTF-8", "zh"]), English);
        assert_eq!(System.resolve(["C", "POSIX"]), English);
        assert_eq!(System.resolve([] as [&str; 0]), English);
        assert_eq!(English.resolve(["zh"]), English);
        assert_eq!(Simplified.resolve(["en"]), Simplified);
    }

    #[test]
    fn preferences_round_trip_and_missing_field_follows_system() {
        let mut config: crate::config::Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.language, System);
        for &language in Language::ALL {
            config.language = language;
            let stored = serde_json::to_value(&config).unwrap();
            assert_eq!(stored.get("language").is_none(), language.is_system());
            let loaded: crate::config::Config = serde_json::from_value(stored).unwrap();
            assert_eq!(loaded.language, language);
            assert_eq!(loaded.restored_defaults().language, System);
        }
        assert_eq!(
            serde_json::from_str::<Language>("\"invalid\"").unwrap(),
            System
        );
    }
}
