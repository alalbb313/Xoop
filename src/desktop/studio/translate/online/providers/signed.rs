//! Sign the original UTF-8 input before applying form encoding. The app
//! secret participates in the signature only and is never a request field.
use super::post;
use anyhow::Result;
#[cfg(windows)]
use anyhow::ensure;
use serde_json::Value;
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::ptr::{null, null_mut};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};
use url::form_urlencoded::Serializer;
#[cfg(windows)]
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_MD5_ALGORITHM, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptCloseAlgorithmProvider,
    BCryptGenRandom, BCryptHash, BCryptOpenAlgorithmProvider,
};

const FORM: &[(&str, &str)] = &[("Content-Type", "application/x-www-form-urlencoded")];
const YOUDAO: &str = "https://openapi.youdao.com/api";
const DICT: &str = "https://openapi.youdao.com/v2/dict";
const BAIDU: &str = "https://fanyi-api.baidu.com/api/trans/vip/translate";

#[cfg(windows)]
fn nonce() -> Result<String> {
    let mut bytes = [0u8; 16];
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    ensure!(status >= 0, "could not generate request nonce");
    Ok(hex::encode(bytes))
}

#[cfg(unix)]
fn nonce() -> Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex::encode(bytes))
}

#[cfg(unix)]
fn baidu_sign(input: &[u8]) -> Result<String> {
    Ok(hex::encode(md5::Md5::digest(input)))
}

fn youdao_code(code: &str) -> &str {
    match code {
        "zh" => "zh-CHS",
        "zh_hant" => "zh-CHT",
        _ => code,
    }
}

fn youdao_input(text: &str) -> String {
    let len = text.chars().count();
    if len <= 20 {
        return text.to_owned();
    }
    let head: String = text.chars().take(10).collect();
    let tail: String = text.chars().skip(len - 10).collect();
    format!("{head}{len}{tail}")
}

fn youdao_form(
    id: &str,
    secret: &str,
    text: &str,
    pair: Option<(&str, &str)>,
    salt: &str,
    time: &str,
) -> String {
    let signed = Sha256::new()
        .chain_update(id.as_bytes())
        .chain_update(youdao_input(text).as_bytes())
        .chain_update(salt.as_bytes())
        .chain_update(time.as_bytes())
        .chain_update(secret.as_bytes())
        .finalize();
    let mut form = Serializer::new(String::new());
    form.append_pair("q", text)
        .append_pair("appKey", id)
        .append_pair("salt", salt)
        .append_pair("curtime", time)
        .append_pair("signType", "v3")
        .append_pair("sign", &hex::encode(signed));
    if let Some((from, to)) = pair {
        form.append_pair("from", youdao_code(from))
            .append_pair("to", youdao_code(to))
            .append_pair("strict", "true");
    } else {
        form.append_pair("langType", "en")
            .append_pair("dicts", "ec");
    }
    form.finish()
}

pub(super) fn youdao(
    id: &str,
    secret: &str,
    text: &str,
    pair: Option<(&str, &str)>,
    stop: &AtomicBool,
) -> Result<Value> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .to_string();
    let data = youdao_form(id, secret, text, pair, &nonce()?, &time);
    post(
        if pair.is_some() { YOUDAO } else { DICT },
        FORM,
        data.as_bytes(),
        stop,
    )
}

fn baidu_code(code: &str) -> &str {
    match code {
        "zh_hant" => "cht",
        "ja" => "jp",
        "ko" => "kor",
        "fr" => "fra",
        "es" => "spa",
        "ar" => "ara",
        "uk" => "ukr",
        "vi" => "vie",
        "ms" => "may",
        "fa" => "per",
        "sv" => "swe",
        "da" => "dan",
        "fi" => "fin",
        "no" => "nor",
        "he" => "heb",
        "ro" => "rom",
        _ => code,
    }
}

// Baidu's general translation API specifies an MD5 request signature. Use
// the OS implementation, scoped to this provider and this single request.
#[cfg(windows)]
fn baidu_sign(input: &[u8]) -> Result<String> {
    let size = u32::try_from(input.len())?;
    let mut algorithm = null_mut();
    let mut digest = [0u8; 16];
    let opened =
        unsafe { BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_MD5_ALGORITHM, null(), 0) };
    ensure!(opened >= 0, "request signing unavailable");
    let status = unsafe {
        let status = BCryptHash(
            algorithm,
            null(),
            0,
            input.as_ptr(),
            size,
            digest.as_mut_ptr(),
            digest.len() as u32,
        );
        BCryptCloseAlgorithmProvider(algorithm, 0);
        status
    };
    ensure!(status >= 0, "request signing failed");
    Ok(hex::encode(digest))
}

pub(super) fn baidu(
    id: &str,
    secret: &str,
    from: &str,
    to: &str,
    text: &str,
    stop: &AtomicBool,
) -> Result<Value> {
    let salt = nonce()?;
    let signature = baidu_sign(format!("{id}{text}{salt}{secret}").as_bytes())?;
    let data = Serializer::new(String::new())
        .append_pair("appid", id)
        .append_pair("q", text)
        .append_pair("from", baidu_code(from))
        .append_pair("to", baidu_code(to))
        .append_pair("salt", &salt)
        .append_pair("sign", &signature)
        .finish();
    post(BAIDU, FORM, data.as_bytes(), stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn youdao_v3_signs_unicode_before_form_encoding() {
        let text = "123456789日中文!&+%🔥abcdefghij";
        assert_eq!(youdao_input(text), "123456789日27abcdefghij");
        assert_eq!(youdao_input("12345678901234567890"), "12345678901234567890");
        let body = youdao_form(
            "id",
            "demo",
            text,
            Some(("zh_hant", "zh")),
            "nonce",
            "1700000000",
        );
        let fields: HashMap<_, _> = url::form_urlencoded::parse(body.as_bytes())
            .into_owned()
            .collect();
        assert_eq!(fields["q"], text);
        assert_eq!(fields["from"], "zh-CHT");
        assert_eq!(fields["to"], "zh-CHS");
        assert_eq!(fields["strict"], "true");
        let expected = Sha256::digest("id123456789日27abcdefghijnonce1700000000demo".as_bytes());
        assert_eq!(fields["sign"], hex::encode(expected));
        assert!(!body.contains("demo"));
        let dict = youdao_form("id", "demo", "road", None, "nonce", "1700000000");
        assert!(dict.contains("langType=en&dicts=ec"));
        assert!(!dict.contains("from="));
    }

    #[test]
    fn baidu_codes_and_os_signature() {
        assert_eq!(baidu_code("zh_hant"), "cht");
        assert_eq!(baidu_code("uk"), "ukr");
        assert_eq!(baidu_code("ja"), "jp");
        assert_eq!(
            baidu_sign(b"abc").unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
    }
}
