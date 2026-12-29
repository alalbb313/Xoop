//! Detect the writing system first. A small local classifier disambiguates
//! Latin text without uploading it or loading a translation pack.
use super::{LANGUAGES, Route, engine};
use anyhow::{Result, ensure};

fn script(code: &str) -> &str {
    match code {
        "zh_hant" => "zh",
        "uk" => "ru",
        "fa" => "ar",
        "zh" | "ja" | "ko" | "ru" | "th" | "he" | "el" | "ar" | "hi" => code,
        _ => "en",
    }
}

fn script_index(c: char) -> Option<usize> {
    let i = match c as u32 {
        0x0041..=0x024f | 0x1e00..=0x1eff => 0,
        0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af => 1,
        0x3040..=0x30ff | 0xff66..=0xff9f => 2,
        0x1100..=0x11ff | 0xac00..=0xd7af => 3,
        0x0400..=0x052f => 4,
        0x0e00..=0x0e7f => 5,
        0x0590..=0x05ff => 6,
        0x0370..=0x03ff => 7,
        0x0600..=0x06ff | 0x0750..=0x077f => 8,
        0x0900..=0x097f => 9,
        _ => return None,
    };
    Some(i)
}
const SCRIPTS: [&str; 10] = ["en", "zh", "ja", "ko", "ru", "th", "he", "el", "ar", "hi"];

fn latin(text: &str) -> &'static str {
    use whichlang::Lang;
    // A single short UI label is poor evidence for switching language
    // packs. Keep common short greetings and ambiguous ASCII spellings.
    let sample: String = text
        .chars()
        .take(2048)
        .map(|c| {
            if c.is_alphabetic() && script_index(c) != Some(0) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let lower = sample.trim().to_lowercase();
    let first = lower
        .split(|c: char| !c.is_alphabetic())
        .find(|s| !s.is_empty())
        .unwrap_or("");
    match first {
        "hola" | "gracias" | "buenos" | "buenas" => return "es",
        "olá" | "obrigado" | "obrigada" | "ola" if first != "ola" || lower.contains("voce") => {
            return "pt";
        }
        "bonjour" | "merci" | "bonsoir" => return "fr",
        "guten" | "danke" | "hallo" | "vielen" => return "de",
        "ciao" | "grazie" => return "it",
        "hello" | "please" => return "en",
        _ => {}
    }
    if lower.chars().filter(|c| c.is_alphabetic()).take(10).count() < 10 {
        return "en";
    }
    match whichlang::detect_language(&sample) {
        Lang::Deu => "de",
        Lang::Spa => "es",
        Lang::Fra => "fr",
        Lang::Por => "pt",
        Lang::Ita => "it",
        Lang::Nld => "nl",
        Lang::Swe => "sv",
        Lang::Tur => "tr",
        Lang::Vie => "vi",
        _ => "en",
    }
}

fn detect(text: &str) -> Option<&'static str> {
    let mut scores = [0usize; 10];
    for i in text
        .chars()
        .filter(|c| c.is_alphabetic())
        .filter_map(script_index)
    {
        scores[i] += if matches!(i, 1..=3) { 2 } else { 1 };
    }
    if scores[2] > 0 {
        scores[2] += scores[1];
        scores[1] = 0;
    }
    let best = scores.iter().enumerate().max_by_key(|(_, n)| *n)?;
    match (best.0, *best.1) {
        (_, 0) => None,
        (0, _) => Some(latin(text)),
        (i, _) => Some(SCRIPTS[i]),
    }
}

fn code(index: usize) -> &'static str {
    &LANGUAGES[index].code
}

pub(super) fn initial(text: &str) -> Route {
    let ui = crate::i18n::active_code();
    let local = LANGUAGES
        .iter()
        .position(|l| l.code == ui)
        .filter(|i| *i != 0)
        .unwrap_or(1);
    if text.trim().is_empty() {
        return Route(local, 0);
    }
    let detected = detect(text).unwrap_or("en");
    if detected == "en" {
        return Route(0, local);
    }
    let from = if language_group(code(local)) == detected {
        local
    } else {
        LANGUAGES
            .iter()
            .position(|l| l.code == detected)
            .unwrap_or(1)
    };
    Route(
        from,
        if ui == "en" || from == local {
            0
        } else {
            local
        },
    )
}

fn language_group(code: &str) -> &str {
    if script(code) == "en" {
        code
    } else {
        script(code)
    }
}

pub(super) fn for_capture(text: &str, preferred: Option<(usize, usize)>) -> Route {
    let Some((from, to)) =
        preferred.filter(|&(a, b)| a != b && a < LANGUAGES.len() && b < LANGUAGES.len())
    else {
        return initial(text);
    };
    let source = language_group(code(from));
    let target = language_group(code(to));
    // Ignore target-language labels around a foreign paragraph, but never
    // reverse the user's preferred target just because labels dominate.
    let mut candidates = String::new();
    for row in text.lines() {
        if detect(row).is_some_and(|s| s != target) {
            candidates.push_str(row);
            candidates.push('\n');
        }
    }
    if let Some(s) = detect(&candidates)
        && s != source
        && s != target
        && !(s == "en" && script(source) == "en")
        && let Some(i) = LANGUAGES.iter().position(|l| l.code == s)
    {
        return Route(i, to);
    }
    Route(from, to)
}

fn chinese(route: Route) -> bool {
    script(code(route.0)) == "zh" && script(code(route.1)) == "zh"
}
fn keep(route: Route, row: &str) -> bool {
    let text = row.trim();
    if ["https://", "http://", "www."]
        .iter()
        .any(|p| text.starts_with(p))
        && !text.contains(char::is_whitespace)
    {
        return true;
    }
    let Some(s) = detect(text) else { return true };
    let (a, b) = (language_group(code(route.0)), language_group(code(route.1)));
    if script(a) == "en" && script(b) == "en" {
        // Do not drop a short source label just because both languages use
        // Latin letters. The explicitly selected pair has priority.
        return false;
    }
    if a == b || b != s {
        return false;
    }
    // Mixed rows such as "Xoop 设置" still have translatable source words.
    if b == "en" {
        return !text
            .chars()
            .filter_map(script_index)
            .any(|i| SCRIPTS[i] == script(a));
    }
    true
}

pub(super) fn missing(route: Route, text: &str) -> u64 {
    if chinese(route) || (!text.trim().is_empty() && text.lines().all(|l| keep(route, l))) {
        0
    } else {
        engine::missing(route)
    }
}

#[cfg(windows)]
fn convert(text: &str, to: usize) -> Result<String> {
    use windows_sys::{
        Win32::Globalization::{
            LCMAP_SIMPLIFIED_CHINESE, LCMAP_TRADITIONAL_CHINESE, LCMapStringEx,
        },
        w,
    };
    if text.is_empty() {
        return Ok(String::new());
    }
    let input: Vec<_> = text.encode_utf16().collect();
    let flag = if code(to) == "zh_hant" {
        LCMAP_TRADITIONAL_CHINESE
    } else {
        LCMAP_SIMPLIFIED_CHINESE
    };
    let map = |dest: &mut [u16]| unsafe {
        LCMapStringEx(
            w!("zh-CN"),
            flag,
            input.as_ptr(),
            input.len() as i32,
            if dest.is_empty() {
                std::ptr::null_mut()
            } else {
                dest.as_mut_ptr()
            },
            dest.len() as i32,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    let size = map(&mut []);
    ensure!(size > 0, "Chinese conversion unavailable");
    let mut out = vec![0; size as usize];
    ensure!(map(&mut out) == size);
    Ok(String::from_utf16(&out)?)
}

#[cfg(unix)]
fn transform(to: usize) -> &'static str {
    if code(to) == "zh_hant" {
        "Simplified-Traditional"
    } else {
        "Traditional-Simplified"
    }
}

#[cfg(target_os = "macos")]
fn convert(text: &str, to: usize) -> Result<String> {
    use objc2_foundation::NSString;
    NSString::from_str(text)
        .stringByApplyingTransform_reverse(&NSString::from_str(transform(to)), false)
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow::anyhow!("Chinese conversion unavailable"))
}

#[cfg(target_os = "linux")]
mod icu;

#[cfg(target_os = "linux")]
fn convert(text: &str, to: usize) -> Result<String> {
    if text.is_empty() {
        return Ok(String::new());
    }
    // Many distributions install the ICU runtime without its CLI tools.
    // Both paths use the same local transliterator and preserve line breaks.
    icu::convert(text, transform(to)).or_else(|_| uconv(text, to))
}

#[cfg(target_os = "linux")]
fn uconv(text: &str, to: usize) -> Result<String> {
    use std::{io::Write, process::Stdio};
    // Keep source text off the command line. Drain the output while writing
    // because a large multi-line OCR result may exceed the pipe capacity.
    let mut child = crate::desktop::command("uconv")
        .args(["-f", "UTF-8", "-t", "UTF-8", "-x", transform(to)])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().expect("piped stdin");
    let output = std::thread::scope(|scope| {
        let writer = scope.spawn(move || input.write_all(text.as_bytes()));
        let result = child.wait_with_output();
        writer.join().expect("write to uconv")?;
        result
    })?;
    ensure!(output.status.success(), "Chinese conversion unavailable");
    Ok(String::from_utf8(output.stdout)?)
}

pub(super) fn translate(
    route: Route,
    text: &str,
    run: impl FnOnce(&str) -> Result<String>,
) -> Result<String> {
    if chinese(route) {
        return convert(text, route.1);
    }
    translate_rows(route, text, run)
}

pub(super) fn translate_rows(
    route: Route,
    text: &str,
    run: impl FnOnce(&str) -> Result<String>,
) -> Result<String> {
    let mut lines: Vec<_> = text.split('\n').collect();
    let translate: Vec<_> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| (!keep(route, l)).then_some(i))
        .collect();
    if translate.is_empty() {
        return Ok(text.to_owned());
    }
    let batch = translate
        .iter()
        .map(|&i| lines[i])
        .collect::<Vec<_>>()
        .join("\n");
    let result = run(&batch)?;
    let mut out = result.split('\n');
    for i in translate {
        let row = out.next().unwrap_or_default();
        ensure!(!row.trim().is_empty(), "missing translated row");
        lines[i] = row;
    }
    ensure!(out.next().is_none(), "extra translated row");
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn english_target_stays_english_for_latin_source_languages() {
        for (text, from) in [
            ("Guten Morgen, wie geht es Ihnen?", 8),
            ("Hola, como estas?", 7),
            ("Bonjour le monde", 6),
            ("Ola, como vai voce?", 9),
        ] {
            let route = for_capture(text, Some((1, 0)));
            assert_eq!(route, Route(from, 0));
            assert!(!keep(route, text));
        }
        assert_eq!(detect("Please select an option:"), Some("en"));
    }
    #[test]
    fn short_labels_do_not_reverse_the_main_language() {
        assert_eq!(detect("请 Open the File menu to get started."), Some("en"));
        assert_eq!(detect("翻译 Xoop 中的文字"), Some("zh"));
        assert_eq!(detect("日本語を翻訳"), Some("ja"));
        assert_eq!(
            for_capture("设置\nThis is the original.", Some((5, 1))),
            Route(0, 1)
        );
        assert_eq!(for_capture("Open\n这是原文", Some((0, 6))), Route(1, 6));
        assert_eq!(for_capture("Bonjour", Some((6, 1))), Route(6, 1));
    }
    #[test]
    fn translate_only_source_rows_and_preserve_layout() {
        let text = "项目进度\nOpen settings\n\nhttps://example.org\n100%\nPreferences";
        let result = translate(Route(0, 1), text, |batch| {
            assert_eq!(batch, "Open settings\nPreferences");
            Ok("打开设置\n偏好设置".to_owned())
        })
        .unwrap();
        assert_eq!(
            result,
            "项目进度\n打开设置\n\nhttps://example.org\n100%\n偏好设置"
        );
        assert_eq!(missing(Route(1, 2), "设置"), 0);
        assert_eq!(missing(Route(0, 2), "檢查更新"), 0);
        assert!(translate(Route(0, 1), "Hello\nWorld", |_| Ok("你好".to_owned())).is_err());
    }
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn convert_chinese_locally_without_models() {
        assert_eq!(
            translate(Route(1, 2), "软件\n截图", |_| panic!()).unwrap(),
            "軟件\n截圖"
        );
        assert_eq!(convert("檢查更新", 1).unwrap(), "检查更新");
    }
}
