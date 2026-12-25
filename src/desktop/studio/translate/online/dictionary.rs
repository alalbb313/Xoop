//! Extract text fields only. The official dictionary and standard text
//! translation endpoints have different response layouts.
use super::{Dictionary, providers::succeeded};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, sync::Mutex};

// Keep recent successful lookups in memory only. Like the reference, a repeated
// click with a different case reuses the same entry. Scope hits to the
// configured application without retaining any API credentials.
pub(super) fn cached(
    app: &str,
    word: &str,
    fetch: impl FnOnce() -> anyhow::Result<Dictionary>,
) -> anyhow::Result<Dictionary> {
    static RECENT: Mutex<VecDeque<([u8; 32], Dictionary)>> = Mutex::new(VecDeque::new());
    let account: [u8; 32] = Sha256::digest(app.as_bytes()).into();
    if let Ok(cache) = RECENT.lock()
        && let Some((_, entry)) = cache
            .iter()
            .find(|(id, entry)| *id == account && entry.word.eq_ignore_ascii_case(word))
    {
        return Ok(Dictionary {
            word: word.to_owned(),
            ..entry.clone()
        });
    }
    let entry = fetch()?;
    if let Ok(mut cache) = RECENT.lock() {
        if cache.len() >= 64 {
            cache.pop_front();
        }
        cache.push_back((account, entry.clone()));
    }
    Ok(entry)
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(values) => values,
        Value::Null => &[],
        _ => std::slice::from_ref(value),
    }
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    items(value)
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn field<'a>(value: &'a Value, names: &[&str]) -> &'a str {
    names
        .iter()
        .find_map(|&name| strings(&value[name]).next())
        .unwrap_or_default()
}

fn add(values: &mut Vec<String>, text: &str) {
    let text = text.trim();
    if !text.is_empty() && values.len() < 12 && !values.iter().any(|v| v == text) {
        values.push(text.to_owned());
    }
}

impl Dictionary {
    fn basic(&mut self, data: &Value) {
        if self.uk.is_empty() {
            self.uk = field(data, &["ukPhonetic", "uk-phonetic", "phonetic"]).to_owned();
        }
        if self.us.is_empty() {
            self.us = field(data, &["usPhonetic", "us-phonetic"]).to_owned();
        }
        for item in items(&data["explains"])
            .iter()
            .chain(items(&data["explain"]))
        {
            if let Some(text) = item.as_str() {
                add(&mut self.meanings, text);
            } else {
                for sense in strings(&item["explain"]) {
                    let pos = field(item, &["pos", "text"]);
                    if pos.is_empty() || pos.eq_ignore_ascii_case(&self.word) {
                        add(&mut self.meanings, sense);
                    } else {
                        add(&mut self.meanings, &format!("{pos} {sense}"));
                    }
                }
            }
        }
        for item in items(&data["wordFormats"])
            .iter()
            .chain(items(&data["wfs"]))
        {
            let item = item.get("wf").unwrap_or(item);
            let name = field(item, &["name"]);
            for text in strings(&item["value"])
                .chain(strings(&item["text"]))
                .chain(strings(item))
            {
                add(&mut self.forms, &format!("{name} {text}"));
            }
        }
        for tag in strings(&data["exam_type"]).chain(strings(&data["examType"])) {
            add(&mut self.tags, tag);
        }
    }

    fn read(&mut self, data: &Value) {
        self.basic(&data["basic"]);
        self.basic(data);
        for text in strings(&data["translation"]) {
            add(&mut self.meanings, text);
        }
        for item in items(&data["web"])
            .iter()
            .chain(items(&data["sentenceSample"]))
        {
            if self.examples.len() == 8 {
                break;
            }
            let source = field(item, &["phrase", "sentence", "key"]);
            let target = ["meaning", "translation", "value"]
                .iter()
                .flat_map(|&k| strings(&item[k]))
                .collect::<Vec<_>>()
                .join("；");
            if source.is_empty() || target.is_empty() {
                continue;
            }
            let pair = (source.to_owned(), target);
            if !self.examples.contains(&pair) {
                self.examples.push(pair);
            }
        }
    }
}

pub(super) fn parse(word: &str, value: &Value) -> Option<Dictionary> {
    if !succeeded(value) {
        return None;
    }
    let mut entry = Dictionary {
        word: word.to_owned(),
        ..Default::default()
    };
    for result in items(&value["result"]) {
        for ec in items(result.get("ec").unwrap_or(result)) {
            entry.read(ec);
        }
    }
    entry.read(value);
    (!entry.meanings.is_empty() || !entry.examples.is_empty()).then_some(entry)
}
