//! Official tessdata_fast LSTM models. Keep language tags, immutable model
//! revisions, byte counts and SHA-256 digests together.
use super::{Asset, PathBuf, Result};
pub(super) struct Model {
    locale: &'static str,
    pub(super) tag: &'static str,
    pub(super) name: &'static str,
    url: &'static str,
    bytes: u64,
    sha: &'static str,
}
impl Model {
    pub(super) fn obtain(&self, allow_download: bool) -> Result<PathBuf> {
        Asset::raw(self.name, self.url, self.bytes, self.sha, false).obtain(allow_download)
    }
}
macro_rules! models {
    ($($locale:literal, $tag:literal, $bytes:literal, $sha:literal;)+) => {
        static ALL:&[Model]=&[$(
            Model {
                locale:$locale,tag:$tag,name:concat!($tag,".traineddata"),
                url:concat!("https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/87416418657359cb625c412a48b6e1d6d41c29bd/",$tag,".traineddata"),
                bytes:$bytes,sha:$sha
            },
        )+];
    }
}
models! {
    "en", "eng", 4113088, "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2";
    "zh", "chi_sim", 2469156, "a5fcb6f0db1e1d6d8522f39db4e848f05984669172e584e8d76b6b3141e1f730";
    "zh_hant", "chi_tra", 2366642, "529c5b5797d64b126065cd55f2bb4c7fd7b15790798091b1ff259941a829330b";
    "ar", "ara", 1432056, "e3206d3dc87fd50c24a0fb9f01838615911d25168f4e64415244b67d2bb3e729";
    "de", "deu", 1525436, "19d219bbb6672c869d20a9636c6816a81eb9a71796cb93ebe0cb1530e2cdb22d";
    "es", "spa", 2294433, "6f2e04d02774a18f01bed44b1111f2cd7f3ba7ac9dc4373cd3f898a40ea6b464";
    "fr", "fra", 1130365, "ced037562e8c80c13122dece28dd477d399af80911a28791a66a63ac1e3445ca";
    "hi", "hin", 1122751, "4c73ffc59d497c186b19d1e90f5d721d678ea6b2e277b719bee4e2af12271825";
    "id", "ind", 1122661, "69786901da87ab8766c1ea7fbb10b28f2110c14da3f6c8f2735df131fba95d88";
    "it", "ita", 2701314, "b8f89e1e785118dac4d51ae042c029a64edb5c3ee42ef73027a6d412748d8827";
    "ja", "jpn", 2471260, "1f5de9236d2e85f5fdf4b3c500f2d4926f8d9449f28f5394472d9e8d83b91b4d";
    "ko", "kor", 1677415, "6b85e11d9bbf07863b97b3523b1b112844c43e713df8b66418a081fd1060b3b2";
    "nl", "nld", 6050296, "ced0e5e046a84c908a6aa7accbef9a232c4a5d9a8276691b81c6ee64d02963f6";
    "pl", "pol", 4765518, "c4476cdbc0e33d898d32345122b7be1cbf85ace15f920f06c7714756e1ef79b2";
    "pt", "por", 1982756, "c4932b937207a9514b7514d518b931a99938c02a28a5a5a553f8599ed58b7deb";
    "ru", "rus", 3861738, "e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225";
    "th", "tha", 1072600, "294227cc2d1292b0acb28d61d4115c88252b96d466ca90b417cf4cf0c67bf07c";
    "tr", "tur", 4550554, "7393381111e1152420fc4092cb44eef4237580d21b92bf30d7d221aad192c6b7";
    "vi", "vie", 531275, "79df64caf7bcfb2a27df5042ecb6121e196eada34da774956995747636d5bfa1";
}
pub(super) fn for_locale(locale: &str) -> Vec<&'static Model> {
    let english = &ALL[0];
    match ALL.iter().find(|m| m.locale == locale) {
        Some(local) if local.tag != english.tag => vec![local, english],
        _ => vec![english],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_model_per_ui_language_with_english_backup() {
        assert_eq!(ALL.len() + 1, crate::i18n::Language::ALL.len());
        let mut tags = std::collections::BTreeSet::new();
        for entry in ALL {
            assert!(tags.insert(entry.tag));
            let models = for_locale(entry.locale);
            assert_eq!(models[0].tag, entry.tag);
            assert_eq!(models.last().unwrap().tag, "eng");
            assert_eq!(entry.sha.len(), 64);
            assert!(entry.sha.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(entry.url.ends_with(entry.name));
        }
        assert_eq!(for_locale("en").len(), 1);
        assert_eq!(for_locale("zh_hant")[0].tag, "chi_tra");
        assert_eq!(for_locale("zh")[0].tag, "chi_sim");
        assert_eq!(for_locale("unknown")[0].tag, "eng");
    }
}
