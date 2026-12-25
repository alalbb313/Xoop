//! Public APIs only. Client keys stay in the local credential store. No API
//! keys in URLs and no service responses in errors, history or diagnostics.
use super::{active, credentials, http};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

mod signed;

const INDEX: &str = "https://index-translate.bilibili.com/v1/chat/completions";
const AZURE: &str =
    "https://api.cognitive.microsofttranslator.com/translate?api-version=2026-06-06";
const GOOGLE: &str = "https://translation.googleapis.com/language/translate/v2";
const JSON: (&str, &str) = ("Content-Type", "application/json");

pub(super) enum Provider {
    Youdao(String, String),
    Baidu(String, String),
    Index,
    Azure {
        key: String,
        region: String,
        tone: Option<(&'static str, String)>,
    },
    Google(String),
}

impl Provider {
    pub(super) fn load(id: u8) -> Option<Self> {
        let config = match id {
            1 | 2 | 4 | 5 => credentials::get(id)?,
            7 | 8 => credentials::get(4)?,
            3 => return Some(Self::Index),
            _ => return None,
        };
        Self::configured(id, config.0, config.1)
    }

    fn configured(id: u8, key: String, extra: String) -> Option<Self> {
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_graphic()) {
            return None;
        }
        match id {
            1 if !extra.trim().is_empty() => Some(Self::Youdao(key, extra)),
            2 if !extra.trim().is_empty() => Some(Self::Baidu(key, extra)),
            5 => Some(Self::Google(key)),
            4 | 7 | 8 => {
                let (region, name) = extra.split_once('|').unwrap_or((&extra, ""));
                let region = region.trim();
                if !region
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                {
                    return None;
                }
                let tone = if id == 4 {
                    None
                } else {
                    let name = name.trim();
                    if name.is_empty() || name.eq_ignore_ascii_case("general") || name.contains('|')
                    {
                        return None;
                    }
                    Some((if id == 7 { "informal" } else { "formal" }, name.to_owned()))
                };
                Some(Self::Azure {
                    key,
                    region: region.to_owned(),
                    tone,
                })
            }
            _ => None,
        }
    }

    pub(super) fn look_up(&self, word: &str, full: bool, stop: &AtomicBool) -> Result<Value> {
        let Self::Youdao(id, secret) = self else {
            anyhow::bail!("missing dictionary credentials")
        };
        signed::youdao(id, secret, word, (!full).then_some(("en", "zh")), stop)
    }

    pub(super) fn translate(
        &self,
        from: &str,
        to: &str,
        text: &str,
        stop: &AtomicBool,
    ) -> Result<String> {
        let result = match self {
            Self::Youdao(id, secret) => signed::youdao(id, secret, text, Some((from, to)), stop)?,
            Self::Baidu(id, secret) => signed::baidu(id, secret, from, to, text, stop)?,
            Self::Index => post(
                INDEX,
                &[JSON],
                &serde_json::to_vec(&index_input(from, to, text))?,
                stop,
            )?,
            Self::Azure { key, region, tone } => {
                let mut headers = vec![JSON, ("Ocp-Apim-Subscription-Key", key.as_str())];
                if !region.is_empty() && !region.eq_ignore_ascii_case("global") {
                    headers.push(("Ocp-Apim-Subscription-Region", region.as_str()));
                }
                let data = azure_input(from, to, text, tone.as_ref());
                post(AZURE, &headers, &serde_json::to_vec(&data)?, stop)?
            }
            Self::Google(key) => {
                let data = google_input(from, to, text);
                post(
                    GOOGLE,
                    &[JSON, ("X-Goog-Api-Key", key)],
                    &serde_json::to_vec(&data)?,
                    stop,
                )?
            }
        };
        self.extract(&result)
    }

    fn extract(&self, v: &Value) -> Result<String> {
        match self {
            Self::Youdao(..) => {
                ensure!(succeeded(v), "Youdao rejected translation");
                rows(&v["translation"], |item| item)
            }
            Self::Baidu(..) => {
                ensure!(v["error_code"].is_null(), "Baidu rejected translation");
                rows(&v["trans_result"], |item| &item["dst"])
            }
            Self::Index => {
                let choice = &v["choices"][0];
                ensure!(
                    choice["finish_reason"].is_null() || choice["finish_reason"] == "stop",
                    "incomplete translation"
                );
                let reply = choice["message"]["content"]
                    .as_str()
                    .context("missing translation")?
                    .trim();
                let result = reply
                    .split_once("</think>")
                    .map_or(reply, |(_, tail)| tail.trim());
                ensure!(
                    !result.is_empty() && !result.starts_with("<think>"),
                    "empty translation"
                );
                Ok(result.to_owned())
            }
            Self::Azure { .. } => rows(&v["value"], |item| &item["translations"][0]["text"]),
            Self::Google(_) => rows(&v["data"]["translations"], |item| &item["translatedText"]),
        }
    }
}

fn post(url: &str, headers: &[(&str, &str)], data: &[u8], stop: &AtomicBool) -> Result<Value> {
    active(stop)?;
    let bytes = http::post(url, headers, data, stop)?;
    active(stop)?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid service response"))?;
    ensure!(
        value.is_object() && value["error"].is_null(),
        "service error"
    );
    Ok(value)
}

pub(super) fn succeeded(v: &Value) -> bool {
    v["errorCode"] == "0" || v["errorCode"] == 0
}

fn rows(array: &Value, field: fn(&Value) -> &Value) -> Result<String> {
    let list = array.as_array().context("missing translation")?;
    ensure!(!list.is_empty(), "empty translation");
    let mut result = Vec::with_capacity(list.len());
    for row in list {
        result.push(field(row).as_str().context("invalid translation")?);
    }
    Ok(result.join("\n"))
}

fn google_input(from: &str, to: &str, text: &str) -> Value {
    fn lang(code: &str) -> &str {
        match code {
            "zh" => "zh-CN",
            "zh_hant" => "zh-TW",
            _ => code,
        }
    }
    json!({"source":lang(from),"target":lang(to),"q":text.lines().collect::<Vec<_>>(),"format":"text"})
}

// Azure Translator 2026-06-06. Only an explicitly selected LLM deployment
// handles tone. Do not silently downgrade an explicit tone request to NMT.
fn azure_input(from: &str, to: &str, text: &str, tone: Option<&(&str, String)>) -> Value {
    fn lang(code: &str) -> &str {
        match code {
            "zh" => "zh-Hans",
            "zh_hant" => "zh-Hant",
            "no" => "nb",
            _ => code,
        }
    }
    let mut target = json!({"language":lang(to)});
    if let Some((style, deployment)) = tone {
        target["deploymentName"] = json!(deployment);
        target["tone"] = json!(style);
        target["allowFallback"] = json!(false);
    }
    let inputs: Vec<_> = text
        .lines()
        .map(|line| json!({"text":line, "language":lang(from), "targets":[target]}))
        .collect();
    json!({"inputs":inputs})
}

fn index_input(from: &str, to: &str, text: &str) -> Value {
    let prompt = format!(
        "把以下{}文本翻译成{}，保留原文的行数及顺序，只输出译文。\n\n{text}",
        language_name(from),
        language_name(to)
    );
    json!({
        "model":"Index-Translate-2B",
        "messages":[{"role":"user","content":prompt}],
        "temperature":0,
        "max_tokens":(text.chars().count()*3 + 128).min(4096),
        "stream":false,
        "chat_template_kwargs":{"enable_thinking":false}
    })
}

fn language_name(code: &str) -> &str {
    match code {
        "en" => "英语",
        "zh" => "简体中文",
        "zh_hant" => "繁体中文",
        "ru" => "俄语",
        "ko" => "韩语",
        "ja" => "日语",
        "fr" => "法语",
        "es" => "西班牙语",
        "de" => "德语",
        "pt" => "葡萄牙语",
        "it" => "意大利语",
        "nl" => "荷兰语",
        "pl" => "波兰语",
        "uk" => "乌克兰语",
        "tr" => "土耳其语",
        "ar" => "阿拉伯语",
        "vi" => "越南语",
        "th" => "泰语",
        "id" => "印尼语",
        "ms" => "马来语",
        "fa" => "波斯语",
        "hi" => "印地语",
        "cs" => "捷克语",
        "sv" => "瑞典语",
        "da" => "丹麦语",
        "fi" => "芬兰语",
        "no" => "挪威语",
        "el" => "希腊语",
        "he" => "希伯来语",
        "hu" => "匈牙利语",
        "ro" => "罗马尼亚语",
        _ => code,
    }
}

#[cfg(test)]
mod tests;
