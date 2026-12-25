//! Read existing rack data and persist edits made by the CPUI shelf.
//! A card is a reference. Unhanging it must not delete its source file or a
//! clipboard/history row. Only explicit edits reach the on-disk state.
use super::{Body, Record, Store, Value};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swatch(pub u32, pub u8);
impl Swatch {
    pub fn hex(self) -> String {
        if self.1 < 255 {
            format!("#{:06X}{:02X}", self.0, self.1)
        } else {
            format!("#{:06X}", self.0)
        }
    }
    pub fn rgb(self) -> String {
        format!(
            "rgb({},{},{})",
            self.0 >> 16,
            self.0 >> 8 & 255,
            self.0 & 255
        )
    }
    pub fn drag_text(self) -> String {
        if self.1 == 255 {
            return self.hex();
        }
        let a = format!("{:.2}", self.1 as f32 / 255.);
        format!(
            "rgba({},{},{},{})",
            self.0 >> 16,
            self.0 >> 8 & 255,
            self.0 & 255,
            a.trim_end_matches('0').trim_end_matches('.')
        )
    }
}

// A lone unprefixed 3-digit number is ordinary text. The same token is a
// shorthand color in a palette. Reject partial matches, including prose.
fn palette(mut text: &str) -> Option<Vec<Swatch>> {
    text = text.trim_ascii();
    if text.is_empty() || (text.len() == 3 && !text.starts_with('#')) {
        return None;
    }
    let mut out = Vec::new();
    while !text.is_empty() {
        let rgba = text
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("rgba("));
        if rgba
            || text
                .get(..4)
                .is_some_and(|p| p.eq_ignore_ascii_case("rgb("))
        {
            let (body, rest) = text[if rgba { 5 } else { 4 }..].split_once(')')?;
            let mut values = body.split(',');
            let mut channel = || {
                let n = values.next()?.trim_ascii().parse::<f64>().ok()?;
                (0.0..=255.).contains(&n).then_some(n)
            };
            let rgb = (channel()?.round() as u32) << 16
                | (channel()?.round() as u32) << 8
                | channel()?.round() as u32;
            let a = if rgba {
                let n = channel()?;
                (if n <= 1. { n * 255. } else { n }).round() as u8
            } else {
                255
            };
            if values.next().is_some() {
                return None;
            }
            out.push(Swatch(rgb, a));
            text = rest;
        } else {
            text = text.strip_prefix('#').unwrap_or(text);
            let n = text.bytes().take_while(u8::is_ascii_hexdigit).count();
            let digits = &text[..n];
            let v = u32::from_str_radix(digits, 16).ok()?;
            out.push(match n {
                3 => Swatch(((v >> 8) << 16 | (v & 0xf0) << 4 | v & 15) * 17, 255),
                6 => Swatch(v, 255),
                8 => Swatch(v >> 8, v as u8),
                _ => return None,
            });
            text = &text[n..];
        }
        text = text.trim_ascii_start();
    }
    Some(out)
}

fn link(text: &str) -> bool {
    let v = text.trim_ascii();
    !v.contains(char::is_whitespace)
        && ["http://", "https://"].iter().any(|prefix| {
            v.len() > prefix.len()
                && v.get(..prefix.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
        })
}

// Distinct files on Linux and case-sensitive APFS volumes can differ only
// in letter case. Keep their cards and attached notes independent.
fn same_path(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn file_type(files: &[String]) -> u8 {
    fn kind(path: &str) -> u8 {
        match Path::new(path)
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
            .as_str()
        {
            "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "wma" | "ape" | "opus" | "aiff"
            | "mid" | "midi" => 9,
            "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "mpg" | "mpeg"
            | "ts" | "3gp" => 8,
            _ => 7,
        }
    }
    files
        .first()
        .map(|p| kind(p))
        .filter(|&k| files.iter().all(|p| kind(p) == k))
        .unwrap_or(7)
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Card {
    pub id: i32,
    pub kind: u8,
    pub card_type: u8,
    pub path: String,
    pub source_path: String,
    pub thumb_path: String,
    pub paths: Vec<String>,
    pub label: String,
    pub created_at: i64,
    pub note: String,
    pub note_id: String,
    pub note_color: i32,
    pub accent: u32,
    pub accent_set: bool,
    pub custom: bool,
    pub custom_x: f32,
    pub offset_x: f32,
    pub aspect: f32,
    pub locked: bool,
    pub svg_id: String,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
    #[serde(skip)]
    pub palette: Vec<Swatch>,
    #[serde(skip)]
    pub svg: String,
}

impl Card {
    pub fn text(text: String, is_note: bool) -> Self {
        let mut card = Self {
            kind: 1,
            aspect: 1.1,
            note: text,
            card_type: if is_note { 3 } else { 4 },
            ..Self::default()
        };
        card.classify();
        card
    }
    pub fn files(paths: Vec<String>, recording: bool) -> Result<Self> {
        let path = paths
            .first()
            .filter(|s| !s.is_empty())
            .context("rack file")?
            .clone();
        let animated = !recording
            && paths.len() == 1
            && Path::new(&path)
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| {
                    ["gif", "apng", "webp"]
                        .iter()
                        .any(|e| ext.eq_ignore_ascii_case(e))
                });
        let card_type = if animated { 0 } else { file_type(&paths) };
        let label = Path::new(&path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            path: path.clone(),
            source_path: path,
            paths,
            label,
            card_type,
            aspect: 1.,
            kind: if recording {
                2
            } else if animated {
                0
            } else {
                3
            },
            ..Self::default()
        })
    }
    pub fn image(path: &Path, w: u32, h: u32) -> Result<Self> {
        let mut card = Self::files(vec![path.to_string_lossy().into_owned()], false)?;
        card.kind = 0;
        card.card_type = 0;
        card.aspect = w as f32 / h.max(1) as f32;
        Ok(card)
    }
    pub fn image_path(&self) -> Option<&str> {
        if !self.thumb_path.is_empty() {
            Some(&self.thumb_path)
        } else if self.card_type < 2 && !self.path.is_empty() {
            Some(&self.path)
        } else {
            None
        }
    }
    pub fn text_like(&self) -> bool {
        (3..=6).contains(&self.card_type)
    }
    pub fn is_link(&self) -> bool {
        self.card_type == 5 && link(&self.note)
    }
    pub fn classify(&mut self) {
        if self.text_like() && self.card_type != 3 {
            self.palette = palette(&self.note).unwrap_or_default();
            self.card_type = if !self.palette.is_empty() {
                6
            } else if link(&self.note) {
                5
            } else {
                4
            };
        }
    }
    pub fn title(&self) -> &'static str {
        [
            "图片", "SVG", "录屏", "便签", "文本", "链接", "颜色", "文件", "视频", "音乐",
        ]
        .get(self.card_type as usize)
        .copied()
        .unwrap_or("文件")
    }
    pub fn color(&self) -> u32 {
        if self.accent_set {
            return self.accent & 0xFFFFFF;
        }
        match self.card_type {
            3 => 0xF3CD5F,
            4 => 0xAC7F5E,
            5 => 0x1677FF,
            6 => 0x34C759,
            7 => 0xFF8D28,
            8 => 0xFF383C,
            9 => 0xCB30E0,
            _ => 0xAC7F5E,
        }
    }
    fn same(&self, other: &Self) -> bool {
        if self.text_like() {
            if !other.text_like() {
                return false;
            }
            if self.card_type == 6 && other.card_type == 6 {
                let key = |s: &str| {
                    s.replace('#', "")
                        .split_ascii_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_ascii_lowercase()
                };
                return key(&self.note) == key(&other.note);
            }
            return self.note == other.note;
        }
        self.kind == other.kind
            && self.svg == other.svg
            && !self.paths.is_empty()
            && self.paths.len() == other.paths.len()
            && self
                .paths
                .iter()
                .zip(&other.paths)
                .all(|(a, b)| same_path(a, b))
    }
    pub fn copy(&self) -> super::Content {
        if !self.svg.is_empty() {
            super::Content::Text(self.svg.clone())
        } else if self.text_like() {
            super::Content::Text(if let [c] = self.palette.as_slice() {
                c.hex()
            } else {
                self.note.clone()
            })
        } else {
            super::Content::Files(self.paths.clone())
        }
    }
}

pub struct Deck {
    store: Store,
    pub cards: Vec<Card>,
    next: i32,
}

fn stamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn portable(dir: &Path, path: &mut String) {
    // Relocate only Xoop's own cached card files. Never rewrite a source
    // path merely because a file with the same basename is nearby.
    let p = Path::new(path);
    let Some(parent) = p.parent() else { return };
    if parent.ends_with("cards")
        && parent.parent().is_some_and(super::super::rack_name)
        && super::super::cache_file(p)
        && let Some(file) = p.file_name()
    {
        let target = dir.join("cards").join(file);
        if p != target
            && matches!(super::super::plain(&target), Ok(Some(m)) if m.is_file())
            && matches!(super::super::plain(p), Ok(None))
        {
            *path = target.to_string_lossy().into_owned()
        }
    }
}

impl Deck {
    pub fn load(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(dir.join("data"))?;
        fs::create_dir_all(dir.join("cards"))?;
        let mut store = Store::load(dir)?;
        for row in &mut store.saved.records {
            if let Body::Image(path, ..) = &mut row.body {
                portable(&store.dir, path)
            }
        }
        for (key, file) in [
            ("rack.items", "rack_items.json"),
            ("rack.notes", "rack.json"),
        ] {
            if !store.saved.local.contains_key(key) {
                let p = store.dir.join("data").join(file);
                if p.try_exists()? {
                    let bytes = fs::read(p)?;
                    let value = serde_json::from_slice(
                        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
                    )?;
                    store.saved.local.insert(key.into(), value);
                }
            }
        }
        let mut cards = Vec::new();
        let mut next = 1;
        let mut used = HashSet::new();
        if let Some(data) = store.saved.local.get("rack.items") {
            for raw in data["items"].as_array().context("rack.items")? {
                let mut c: Card = serde_json::from_value(raw.clone())?;
                if c.id <= 0 || used.contains(&c.id) {
                    c.id = next;
                }
                used.insert(c.id);
                next = next.max(c.id.checked_add(1).context("rack card id")?);
                if c.paths.is_empty() && !c.path.is_empty() {
                    c.paths.push(c.path.clone())
                }
                if c.path.is_empty()
                    && let Some(p) = c.paths.first()
                {
                    c.path = p.clone()
                }
                if c.source_path.is_empty() {
                    c.source_path = c.path.clone()
                }
                for p in [&mut c.path, &mut c.source_path, &mut c.thumb_path]
                    .into_iter()
                    .chain(&mut c.paths)
                {
                    portable(&store.dir, p)
                }
                if raw.get("cardType").is_none() {
                    c.card_type = match c.kind {
                        1 => 3,
                        2 if !c.thumb_path.is_empty() => 2,
                        2 => 8,
                        3 => file_type(&c.paths),
                        _ if !c.svg_id.is_empty() => 1,
                        _ if c.path.is_empty() => 3,
                        _ => 0,
                    };
                }
                if c.text_like() {
                    if let Some(Record {
                        body: Body::Text(body),
                        ..
                    }) = store.find(&c.note_id)
                    {
                        c.note.clone_from(body);
                    }
                    if c.card_type == 6 {
                        c.palette = palette(&c.note).unwrap_or_default()
                    }
                } else {
                    if let Some(Record {
                        body: Body::Text(body),
                        ..
                    }) = store.find(&c.svg_id)
                    {
                        c.svg.clone_from(body);
                    }
                    if let Some(row) = store
                        .saved
                        .local
                        .get("rack.notes")
                        .and_then(|v| v["notes"].as_array())
                        .and_then(|rows| {
                            rows.iter().find(|r| {
                                r["path"]
                                    .as_str()
                                    .is_some_and(|p| same_path(p, &c.source_path))
                            })
                        })
                    {
                        if let Some(body) = row["text"].as_str() {
                            c.note = body.into()
                        }
                        c.note_color = row["color"].as_i64().unwrap_or_default().clamp(0, 2) as i32;
                    }
                }
                cards.push(c);
            }
        }
        cards.sort_by_key(|card| card.custom);
        Ok(Self { store, cards, next })
    }

    pub fn get(&self, id: i32) -> Option<&Card> {
        self.cards.iter().find(|c| c.id == id)
    }

    pub fn add(&mut self, mut c: Card, capacity: usize) -> Result<i32> {
        if let Some(old) = self.cards.iter().find(|old| old.same(&c)) {
            return Ok(old.id);
        }
        ensure!(
            !c.text_like() || !c.note.trim().is_empty(),
            "empty rack card"
        );
        c.id = self.next;
        self.next = self.next.checked_add(1).context("rack id")?;
        c.created_at = stamp();
        let id = c.id;
        self.edit(|cards| {
            let end = cards.partition_point(|x| !x.custom);
            cards.insert(end, c);
            while cards.len() > capacity.max(1) {
                let Some(i) = cards.iter().position(|v| !v.locked && v.id != id) else {
                    break;
                };
                cards.remove(i);
            }
        })?;
        Ok(id)
    }

    pub fn edit(&mut self, change: impl FnOnce(&mut Vec<Card>)) -> Result<()> {
        let original = self.cards.clone();
        let saved = self.store.saved.clone();
        change(&mut self.cards);
        if let Err(e) = self.persist(&original) {
            self.cards = original;
            self.store.saved = saved;
            return Err(e);
        }
        Ok(())
    }
    fn persist(&mut self, original: &[Card]) -> Result<()> {
        let saved = &mut self.store.saved;
        let mut items = Vec::with_capacity(self.cards.len());
        let mut notes = saved
            .local
            .get("rack.notes")
            .cloned()
            .unwrap_or_else(|| json!({"version":1,"notes":[]}));
        let rows = notes["notes"].as_array_mut().context("rack.notes")?;
        rows.retain(|row| {
            !original.iter().any(|c| {
                !c.source_path.is_empty()
                    && row["path"]
                        .as_str()
                        .is_some_and(|p| same_path(p, &c.source_path))
            })
        });
        for card in &mut self.cards {
            if !card.svg.is_empty() && card.svg_id.is_empty() {
                let record = Record::new(Body::Text(card.svg.clone()), String::new());
                card.svg_id = record.id.clone();
                saved.records.push(record);
            }
            if card.text_like() && !card.note.is_empty() {
                if let Some(Record {
                    body: Body::Text(text),
                    ..
                }) = saved.records.iter_mut().find(|r| r.id == card.note_id)
                {
                    if *text != card.note {
                        text.clone_from(&card.note);
                    }
                } else {
                    let record = Record::new(Body::Text(card.note.clone()), String::new());
                    card.note_id = record.id.clone();
                    saved.records.push(record);
                }
            } else if !card.path.is_empty() {
                if !card.note.is_empty() {
                    rows.push(
                        json!({"path":card.source_path,"text":card.note,"color":card.note_color}),
                    );
                }
                if !saved.records.iter().any(|r| r.path() == card.path) {
                    let body = match card.kind {
                        0 => image::image_dimensions(&card.path)
                            .ok()
                            .map(|(w, h)| Body::Image(card.path.clone(), w, h)),
                        2 => Some(Body::Recording(card.path.clone())),
                        _ => None,
                    };
                    if let Some(body) = body {
                        saved.records.push(Record::new(body, String::new()));
                    }
                }
            }
            let mut row = serde_json::to_value(&*card)?;
            if card.text_like() && !card.note_id.is_empty() {
                row["note"] = Value::String(String::new())
            }
            items.push(row);
        }
        let data = saved
            .local
            .entry("rack.items".into())
            .or_insert_with(|| json!({"version":1}));
        data["items"] = Value::Array(items);
        saved.local.insert("rack.notes".into(), notes);
        self.store.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_rack_cache_paths_follow_a_move() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join(".loop-data");
        let dir = base.join("Xoop-Rack");
        let file = format!("cards/{}.png", "b".repeat(64));
        fs::create_dir_all(dir.join("cards")).unwrap();
        fs::write(dir.join(&file), b"pixels").unwrap();
        let mut old = base
            .join("Previous-Rack")
            .join(&file)
            .to_string_lossy()
            .into_owned();
        portable(&dir, &mut old);
        assert_eq!(Path::new(&old), dir.join(&file));
        let other = tmp.path().join("Previous-Rack").join(&file);
        let mut outside = other.to_string_lossy().into_owned();
        portable(&dir, &mut outside);
        assert_eq!(Path::new(&outside), other);
    }

    #[test]
    fn legacy_note_ids_and_unknown_fields_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut deck = Deck::load(dir.path().into()).unwrap();
        let id = deck.add(Card::text("hello".into(), false), 3).unwrap();
        deck.edit(|cards| {
            cards[0].extra.insert("future".into(), json!(42));
            cards[0].locked = true;
        })
        .unwrap();
        let mut next = Deck::load(dir.path().into()).unwrap();
        let original = next.get(id).unwrap();
        assert_eq!(original.note, "hello");
        assert_eq!(original.extra["future"], json!(42));
        assert_eq!(
            next.store.saved.local["rack.items"]["items"][0]["note"],
            json!("")
        );
        assert_eq!(next.add(Card::text("hello".into(), false), 1).unwrap(), id);
        next.add(Card::text("two".into(), false), 1).unwrap();
        assert!(next.get(id).unwrap().locked);
    }
    #[test]
    fn file_cards_follow_the_native_path_comparison() {
        let a = Card::files(vec!["/tmp/Image.png".into()], false).unwrap();
        let b = Card::files(vec!["/tmp/image.png".into()], false).unwrap();
        assert_eq!(a.same(&b), cfg!(windows));
        assert!(a.same(&a));
    }

    #[test]
    fn mixed_palettes_keep_alpha_and_file_groups_use_all_extensions() {
        let p = palette("#abc#1020307F rgba(1,2,3,0.5) 111").unwrap();
        assert_eq!(p[1].hex(), "#1020307F");
        let green = Card::text("#34C759".into(), false);
        assert!(green.same(&Card::text("34c759".into(), false)));
        assert!(!green.same(&Card::text("rgb(52,199,89)".into(), false)));
        assert_eq!(p[2].hex(), "#01020380");
        assert!(palette("abc").is_none() && palette("abc test").is_none());
        assert_eq!(file_type(&["A.MP3".into(), "B.ogg".into()]), 9);
        assert_eq!(file_type(&["A.MP3".into(), "B.avi".into()]), 7);
    }
}
