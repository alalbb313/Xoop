//! Translation worker transport via WinHTTP or the system curl executable.
//! A fresh session for each request keeps the providers isolated.
use anyhow::{Context, Result, ensure};
#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows_sys::{Win32::Networking::WinHttp::*, w};

#[cfg(windows)]
struct Handle(*mut c_void);

#[cfg(windows)]
impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        ensure!(!raw.is_null(), "could not open HTTP handle");
        Ok(Self(raw))
    }

    fn option(&self, key: u32, value: u32) -> Result<()> {
        let ok = unsafe {
            WinHttpSetOption(
                self.0,
                key,
                (&raw const value).cast(),
                size_of::<u32>() as u32,
            )
        };
        ensure!(ok != 0, "could not set HTTP option");
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

// Only exact, fixed service paths are accepted. In particular no user info,
// ports, user-defined query strings or alternate hosts can carry a key.
fn destination(url: &str) -> Result<(&str, &str)> {
    let https = url.strip_prefix("https://").context("HTTPS required")?;
    let (host, path) = https.split_at(https.find('/').context("missing service path")?);
    ensure!(
        matches!(
            (host, path),
            ("openapi.youdao.com", "/api" | "/v2/dict")
                | ("fanyi-api.baidu.com", "/api/trans/vip/translate")
                | ("index-translate.bilibili.com", "/v1/chat/completions")
                | (
                    "api.cognitive.microsofttranslator.com",
                    "/translate?api-version=2026-06-06"
                )
                | ("translation.googleapis.com", "/language/translate/v2")
        ),
        "unknown translation endpoint"
    );
    Ok((host, path))
}

fn header_block(host: &str, headers: &[(&str, &str)]) -> Result<Vec<u16>> {
    let mut out = String::new();
    for &(key, value) in headers {
        let allowed = match key {
            "Content-Type" => matches!(
                value,
                "application/json" | "application/x-www-form-urlencoded"
            ),
            "Ocp-Apim-Subscription-Key" | "Ocp-Apim-Subscription-Region" => {
                host == "api.cognitive.microsofttranslator.com"
            }
            "X-Goog-Api-Key" => host == "translation.googleapis.com",
            _ => false,
        };
        ensure!(
            allowed
                && !value.is_empty()
                && value.len() <= 4096
                && value.bytes().all(|c| c.is_ascii_graphic()),
            "invalid translation header"
        );
        out.push_str(key);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    }
    Ok(wide(&out))
}

#[cfg(windows)]
pub(super) fn post(
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    stop: &AtomicBool,
) -> Result<Vec<u8>> {
    let start = Instant::now();
    let active = || -> Result<()> {
        ensure!(!stop.load(Ordering::Relaxed), "translation cancelled");
        ensure!(
            start.elapsed() < Duration::from_secs(30),
            "translation request timed out"
        );
        Ok(())
    };
    active()?;
    ensure!(
        !body.is_empty() && body.len() <= 128 * 1024,
        "invalid translation request size"
    );
    let (host, path) = destination(url)?;
    let fields = header_block(host, headers)?;
    let host = wide(host);
    let path = wide(path);

    // All buffers outlive the synchronous WinHTTP operations. Handles drop
    // in reverse order, including when a timeout or cancellation occurs.
    let session = Handle::new(unsafe {
        WinHttpOpen(
            w!("Xoop"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        )
    })?;
    ensure!(
        unsafe { WinHttpSetTimeouts(session.0, 4000, 5000, 8000, 16000) } != 0,
        "could not set HTTP timeouts"
    );
    let connection = Handle::new(unsafe { WinHttpConnect(session.0, host.as_ptr(), 443, 0) })?;
    let request = Handle::new(unsafe {
        WinHttpOpenRequest(
            connection.0,
            w!("POST"),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        )
    })?;
    request.option(
        WINHTTP_OPTION_DISABLE_FEATURE,
        WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS,
    )?;
    request.option(
        WINHTTP_OPTION_AUTOLOGON_POLICY,
        WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
    )?;

    active()?;
    let size = body.len() as u32;
    let sent = unsafe {
        WinHttpSendRequest(
            request.0,
            fields.as_ptr(),
            (fields.len() - 1) as u32,
            body.as_ptr().cast(),
            size,
            size,
            0,
        )
    };
    ensure!(sent != 0, "translation request failed");
    active()?;
    ensure!(
        unsafe { WinHttpReceiveResponse(request.0, null_mut()) } != 0,
        "missing translation response"
    );
    active()?;
    let mut status = 0u32;
    let mut len = size_of::<u32>() as u32;
    let queried = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast(),
            &mut len,
            null_mut(),
        )
    };
    ensure!(
        queried != 0 && (200..300).contains(&status),
        "translation HTTP error {status}"
    );

    let mut result = Vec::new();
    let mut block = [0u8; 16 * 1024];
    loop {
        active()?;
        let mut read = 0u32;
        let ok = unsafe {
            WinHttpReadData(
                request.0,
                block.as_mut_ptr().cast(),
                block.len() as u32,
                &mut read,
            )
        };
        ensure!(ok != 0, "translation response interrupted");
        active()?;
        if read == 0 {
            return Ok(result);
        }
        ensure!(
            result.len() + read as usize <= 2 * 1024 * 1024,
            "translation response too large"
        );
        result.extend_from_slice(&block[..read as usize]);
    }
}

#[cfg(unix)]
fn quoted(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

// Do not expose keys or content in argv, the environment or temporary files.
// Use curl's stdin-only config, no .curlrc, no redirects and no globbing.
#[cfg(unix)]
pub(super) fn post(
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    stop: &AtomicBool,
) -> Result<Vec<u8>> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::thread;
    const MAX: usize = 2 * 1024 * 1024;
    ensure!(
        !stop.load(Ordering::Relaxed)
            && !body.is_empty()
            && body.len() <= 128 * 1024
            && !body.contains(&0)
    );
    let (host, _) = destination(url)?;
    let fields = header_block(host, headers)?;
    let mut config = String::new();
    for field in String::from_utf16(&fields[..fields.len() - 1])?.lines() {
        config.push_str(&format!("header = \"{}\"\n", quoted(field)));
    }
    config.push_str(&format!(
        "data-raw = \"{}\"\n",
        quoted(std::str::from_utf8(body)?)
    ));
    let executable = crate::desktop::unix::installed("curl").context("curl")?;
    let mut child = std::process::Command::new(executable)
        .args([
            "-q",
            "--silent",
            "--globoff",
            "--proto",
            "=https",
            "--max-filesize",
            "2097152",
            "--max-time",
            "30",
            "--connect-timeout",
            "5",
            "--write-out",
            "\n%{http_code}",
            "--config",
            "-",
            "--url",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().context("missing curl input")?;
    let output = child.stdout.take().context("missing curl output")?;
    let start = Instant::now();
    thread::scope(|scope| {
        let sender = scope.spawn(move || input.write_all(config.as_bytes()));
        let reader = scope.spawn(move || {
            let mut answer = Vec::new();
            output
                .take(MAX as u64 + 5)
                .read_to_end(&mut answer)
                .map(|_| answer)
        });
        let status = loop {
            if stop.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(31) {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("translation cancelled");
            }
            if let Some(s) = child.try_wait()? {
                break s;
            }
            thread::sleep(Duration::from_millis(20));
        };
        ensure!(status.success(), "translation HTTP request failed");
        sender
            .join()
            .map_err(|_| anyhow::anyhow!("translation send failed"))??;
        let mut answer = reader
            .join()
            .map_err(|_| anyhow::anyhow!("translation read failed"))??;
        ensure!((4..=MAX + 4).contains(&answer.len()));
        let offset = answer.len() - 4;
        let status = std::str::from_utf8(&answer[offset + 1..])?.parse::<u16>()?;
        ensure!(answer[offset] == b'\n' && (200..300).contains(&status));
        answer.truncate(offset);
        Ok(answer)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn curl_config_keeps_quoted_text_on_one_line() {
        let q = quoted("a\"\\\r\n\tb");
        assert_eq!(q, "a\\\"\\\\\\r\\n\\tb");
        assert!(!q.contains(['\r', '\n']));
    }

    #[test]
    fn restrict_destinations_and_key_headers() {
        assert!(destination("https://openapi.youdao.com/v2/dict").is_ok());
        assert!(
            destination(
                "https://api.cognitive.microsofttranslator.com/translate?api-version=2026-06-06"
            )
            .is_ok()
        );
        for url in [
            "http://openapi.youdao.com/api",
            "https://openapi.youdao.com@other.example/api",
            "https://openapi.youdao.com/api?key=value",
            "https://openapi.youdao.com:8080/api",
        ] {
            assert!(destination(url).is_err());
        }
        let host = "translation.googleapis.com";
        let key = [("X-Goog-Api-Key", "demo")];
        assert!(header_block(host, &key).is_ok());
        assert!(header_block("openapi.youdao.com", &key).is_err());
        assert!(header_block(host, &[("X-Goog-Api-Key", "demo\r\nCookie: abc")]).is_err());
    }
}
