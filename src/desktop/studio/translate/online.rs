//! Online requests run inside the translation job. Only automatic mode may
//! forward the same input to a different provider on failure.
use super::{LANGUAGES, Route, credentials, http};
use anyhow::{Context, Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering};

mod dictionary;
mod providers;
use providers::Provider;
#[cfg(test)]
mod tests;

pub(super) struct Outcome {
    pub text: String,
    pub partial: bool,
}

#[derive(Clone, Default)]
pub(super) struct Dictionary {
    pub word: String,
    pub uk: String,
    pub us: String,
    pub tags: Vec<String>,
    pub meanings: Vec<String>,
    pub forms: Vec<String>,
    pub examples: Vec<(String, String)>,
}

fn active(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "translation cancelled");
    Ok(())
}

pub(super) fn missing_credentials(provider: u8) -> bool {
    matches!(provider, 1 | 2 | 4 | 5 | 7 | 8) && Provider::load(provider).is_none()
}

pub(super) fn dictionary(word: &str, stop: &AtomicBool) -> Result<Dictionary> {
    active(stop)?;
    let word = word.trim();
    ensure!(
        word.len() <= 96
            && word.chars().any(|c| c.is_ascii_alphabetic())
            && word
                .chars()
                .all(|c| c.is_ascii_alphabetic() || matches!(c, '-' | '\'' | '’')),
        "invalid dictionary word"
    );
    let youdao = Provider::load(1).context("missing dictionary configuration")?;
    let Provider::Youdao(id, _) = &youdao else {
        anyhow::bail!("missing dictionary configuration")
    };
    dictionary::cached(id, word, || look_up(&youdao, word, stop))
}

fn look_up(youdao: &Provider, word: &str, stop: &AtomicBool) -> Result<Dictionary> {
    // The full dictionary is a separate entitlement. The text translation
    // service can still return a gloss with an ordinary translation key.
    if let Ok(full) = youdao.look_up(word, true, stop)
        && let Some(entry) = dictionary::parse(word, &full)
    {
        return Ok(entry);
    }
    active(stop)?;
    let gloss = youdao.look_up(word, false, stop)?;
    dictionary::parse(word, &gloss).context("no dictionary entry")
}

pub(super) fn translate(
    provider: u8,
    route: Route,
    text: &str,
    stop: &AtomicBool,
) -> Result<Outcome> {
    active(stop)?;
    ensure!(text.chars().count() <= 5000, "translation input too long");
    let from = LANGUAGES
        .get(route.0)
        .context("invalid source")?
        .code
        .as_str();
    let to = LANGUAGES
        .get(route.1)
        .context("invalid target")?
        .code
        .as_str();
    let ids = if provider == 6 {
        &[1, 2, 3, 4, 5][..]
    } else {
        std::slice::from_ref(&provider)
    };
    let mut chain: Vec<_> = ids.iter().copied().filter_map(Provider::load).collect();
    ensure!(!chain.is_empty(), "missing translation configuration");
    // Index accepts short segments. Baidu has a UTF-8 byte limit. Use a
    // common size when falling back so each provider sees the same rows.
    let limit = match provider {
        3 | 6 => 500,
        2 => 1500,
        _ => 4000,
    };
    let chinese = matches!(to, "zh" | "zh_hant");
    batches(text, limit, chinese, stop, |batch| {
        let mut malformed = false;
        for i in 0..chain.len() {
            active(stop)?;
            if let Ok(result) = chain[i].translate(from, to, batch, stop) {
                if !valid(batch, &result, chinese) {
                    malformed = true;
                    continue;
                }
                // Prefer the working provider on later batches of this job.
                chain[..=i].rotate_right(1);
                return Ok(result);
            }
        }
        ensure!(malformed, "no translation available");
        Ok(String::new())
    })
}

fn valid(input: &str, output: &str, chinese: bool) -> bool {
    !output.trim().is_empty()
        && (!chinese
            || !input.chars().any(char::is_alphabetic)
            || output
                .chars()
                .any(|c| matches!(c as u32, 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)))
}

// Keep boundaries in the original UTF-8 string so a long line can be joined
// again without creating a new OCR box or losing inter-sentence spaces.
fn split_at_limit(line: &str, limit: usize) -> (&str, &str) {
    let Some((end, _)) = line.char_indices().nth(limit) else {
        return (line, "");
    };
    let prefix = &line[..end];
    let last = |test: fn(char) -> bool| {
        prefix
            .char_indices()
            .rev()
            .find_map(|(i, c)| (i >= end / 4 && test(c)).then_some(i + c.len_utf8()))
    };
    let cut = last(|c| matches!(c, '.' | '!' | '?' | ';' | '。' | '！' | '？' | '；'))
        .or_else(|| last(char::is_whitespace))
        .unwrap_or(end);
    line.split_at(cut)
}

struct Part<'a> {
    offset: usize,
    raw: &'a str,
    translated: Option<String>,
}

fn batches(
    text: &str,
    limit: usize,
    chinese: bool,
    stop: &AtomicBool,
    mut send: impl FnMut(&str) -> Result<String>,
) -> Result<Outcome> {
    let mut parts = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let mut rest = line.trim();
        let end = start + line.trim_end().len();
        while !rest.is_empty() {
            let (raw, next) = split_at_limit(rest, limit);
            parts.push(Part {
                offset: end - rest.len(),
                raw: raw.trim_end(),
                translated: None,
            });
            rest = next.trim_start();
        }
        start += line.len();
    }
    let mut remaining = parts.as_mut_slice();
    while !remaining.is_empty() {
        active(stop)?;
        let mut batch = String::new();
        let mut count = 0;
        let mut size = 0;
        for part in remaining.iter().take(20) {
            let row = part.raw;
            size += row.chars().count() + usize::from(count > 0);
            if size > limit {
                break;
            }
            if count > 0 {
                batch.push('\n');
            }
            batch.push_str(row);
            count += 1;
        }
        let (group, next) = remaining.split_at_mut(count);
        remaining = next;
        // Never fan out a failed network or authentication request into
        // individual requests. A valid reply with lost row boundaries is
        // different: retry those rows separately, as the reference does.
        let Ok(reply) = send(&batch) else { break };
        let lines: Vec<_> = reply.trim().lines().collect();
        if lines.len() == count
            && group
                .iter()
                .zip(&lines)
                .all(|(p, l)| valid(p.raw, l, chinese))
        {
            for (p, l) in group.iter_mut().zip(lines) {
                p.translated = Some(l.trim().to_owned());
            }
        } else if count == 1 {
            if valid(&batch, &reply, chinese) {
                group[0].translated = Some(lines.join(" "));
            }
        } else {
            for part in group {
                active(stop)?;
                if let Ok(row) = send(part.raw)
                    && valid(part.raw, &row, chinese)
                {
                    part.translated = Some(row.trim().lines().collect::<Vec<_>>().join(" "));
                }
            }
        }
    }
    active(stop)?;
    ensure!(
        parts.is_empty() || parts.iter().any(|p| p.translated.is_some()),
        "translation failed"
    );
    let mut output = String::new();
    let mut cursor = 0;
    let mut partial = false;
    for p in parts {
        if let Some(value) = p.translated {
            output.push_str(&text[cursor..p.offset]);
            output.push_str(&value);
            cursor = p.offset + p.raw.len();
        } else {
            partial = true;
        }
    }
    output.push_str(&text[cursor..]);
    Ok(Outcome {
        text: output,
        partial,
    })
}
