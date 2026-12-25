//! Directions follow TranslatePackTable.h at dab4924. Simplified
//! Chinese uses Mozilla's zh-Hans → en 2.1 (base-memory) and en → zh-Hans 2.2.
//! The manifest also pins the length and SHA-256 of every decompressed Mozilla
//! model. Only the direction(s) actually requested are downloaded.
use serde::Deserialize;
use std::sync::LazyLock;

pub(super) static LANGUAGES: LazyLock<Vec<Language>> = LazyLock::new(|| {
    crate::i18n::unpack(include_bytes!(concat!(env!("OUT_DIR"), "/packs.json.z")))
});
#[derive(Deserialize)]
pub(super) struct Language {
    pub code: String,
    pub label: String,
    to_en: Option<Pair>,
    from_en: Option<Pair>,
}
#[derive(Deserialize)]
pub(super) struct Pair {
    pub dir: String,
    pub assets: Vec<Asset>,
}
#[derive(Deserialize)]
pub(super) struct Asset {
    pub name: String,
    pub compressed: u64,
    pub bytes: u64,
    pub sha256: String,
    // The smaller model uses exactly the same vocabulary and file name.
    // Only the pinned old bytes may be reused, never fetched.
    pub previous: Option<Previous>,
}

#[derive(Deserialize)]
pub(super) struct Previous {
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Route(pub usize, pub usize);

impl Route {
    pub fn pairs(self) -> impl Iterator<Item = &'static Pair> {
        // English has no model of its own. Between two other languages
        // Bergamot accepts the two configs in this order for pivoting.
        LANGUAGES[self.0]
            .to_en
            .iter()
            .chain(LANGUAGES[self.1].from_en.iter())
    }
    pub fn swap(&mut self) {
        std::mem::swap(&mut self.0, &mut self.1);
    }
}

impl Pair {
    pub fn id(&self) -> &str {
        self.dir.split('/').nth(1).expect("pair directory")
    }

    pub fn config(&self) -> String {
        let model = &self.assets[0].name;
        // The lex shortlist is optional in Bergamot. Use the complete
        // vocabulary for Chinese UI fragments and mixed-script shortcuts.
        let (shortlist, vocabs) = match &self.assets[1..] {
            [lex, rest @ ..] if lex.name.starts_with("lex.") => {
                (format!("shortlist:\n- {}\n- false\n", lex.name), rest)
            }
            rest => (String::new(), rest),
        };
        let src = &vocabs[0].name;
        let dst = &vocabs.last().unwrap().name;
        format!(
            "relative-paths: true
models:
- {model}
vocabs:
- {src}
- {dst}
{shortlist}beam-size: 1
normalize: 1.0
word-penalty: 0
max-length-break: 128
mini-batch-words: 1024
workspace: 128
max-length-factor: 2.0
skip-cost: true
cpu-threads: 0
quiet: true
quiet-translation: true
gemm-precision: int8shiftAlphaAll
alignment: soft
"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    #[test]
    fn catalog_has_both_directions_and_exactly_one_pivot() {
        assert_eq!(LANGUAGES.len(), 31);
        assert_eq!(LANGUAGES[0].code, "en");
        let mut files = HashSet::new();
        for (i, lang) in LANGUAGES.iter().enumerate().skip(1) {
            for mut route in [Route(i, 0), Route(0, i)] {
                let pairs: Vec<_> = route.pairs().collect();
                assert_eq!(pairs.len(), 1);
                let p = pairs[0];
                assert_eq!(
                    p.id(),
                    format!("{}-{}", LANGUAGES[route.0].code, LANGUAGES[route.1].code)
                );
                assert!(
                    p.dir.starts_with("models/")
                        && p.dir.ends_with("/exported")
                        && !p.dir.contains("..")
                );
                let cfg = p.config();
                let full = matches!(p.id(), "zh-en" | "en-zh");
                assert_eq!(cfg.contains("shortlist:"), !full);
                assert!(matches!(p.assets.len() + usize::from(full), 3 | 4));
                assert!(p.assets[0].name.starts_with("model."));
                assert!(
                    p.assets[1 + usize::from(!full)..]
                        .iter()
                        .all(|a| a.name.ends_with(".spm"))
                );
                for a in &p.assets {
                    assert!(files.insert(&a.name));
                    assert!(
                        a.name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    );
                    assert!(a.bytes > 0 && a.compressed > 0);
                    assert_eq!(hex::decode(&a.sha256).unwrap().len(), 32);
                    if let Some(previous) = &a.previous {
                        assert_eq!(a.name, "model.zhen.intgemm.alphas.bin");
                        assert!(previous.bytes > a.bytes);
                        assert_eq!(hex::decode(&previous.sha256).unwrap().len(), 32);
                    }
                    assert!(cfg.contains(&format!("- {}\n", a.name)));
                }
                route.swap();
                assert_ne!(route.pairs().next().unwrap().id(), p.id());
            }
            if i > 1 {
                let r = Route(i, 1);
                assert_eq!(
                    r.pairs().map(Pair::id).collect::<Vec<_>>(),
                    [format!("{}-en", lang.code), "en-zh".into()]
                );
            }
        }
        assert_eq!(files.len(), 182);
    }

    #[test]
    fn chinese_packs_use_whole_vocabulary_without_requiring_new_files_offline() {
        let zh_en = Route(1, 0).pairs().next().unwrap();
        let en_zh = Route(0, 1).pairs().next().unwrap();
        let size = |p: &Pair| p.assets.iter().map(|a| a.compressed).sum::<u64>();
        assert_eq!(size(zh_en), 33_465_668);
        assert_eq!(size(en_zh), 34_209_454);
        assert_eq!(zh_en.assets[0].previous.as_ref().unwrap().bytes, 59_504_955);
        assert!(
            zh_en
                .config()
                .contains("- vocab.zhen.spm\n- vocab.zhen.spm\nbeam-size:")
        );
        assert!(
            en_zh
                .config()
                .contains("- srcvocab.enzh.spm\n- trgvocab.enzh.spm\nbeam-size:")
        );
    }
}
