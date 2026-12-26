//! GitHub supplies the asset URLs. Only the publisher can authorize a
//! version, filename and SHA-256 digest via the signed SHA256SUMS file.
use super::{MAX_BYTES, Update, curl};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek};
use std::process::Stdio;

const PUBLIC_KEY: &str = include_str!("../../assets/signing/update-ed25519.hex");
const MAX_MANIFEST: u64 = 16 * 1024;
const ERROR: &str = "无法验证更新包的发布签名，已停止更新。";

fn fetch(url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut child = curl()
        .args([
            "--fail",
            "--max-time",
            "25",
            "--max-filesize",
            &limit.to_string(),
            url,
        ])
        .stdout(Stdio::piped())
        .spawn()
        .context("无法启动下载。")?;
    // Older curl versions cannot bound responses with no Content-Length.
    let mut bytes = Vec::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(limit + 1)
        .read_to_end(&mut bytes);
    if result.is_err() || bytes.len() as u64 > limit {
        let _ = child.kill();
    }
    let status = child.wait()?;
    ensure!(
        status.success() && (1..=limit).contains(&(result? as u64)),
        ERROR
    );
    Ok(bytes)
}

fn check_signature(key: &str, manifest: &[u8], signature: &[u8]) -> Result<()> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(key.trim(), &mut bytes).context(ERROR)?;
    let key = VerifyingKey::from_bytes(&bytes).ok().context(ERROR)?;
    let signature = Signature::from_slice(signature).ok().context(ERROR)?;
    key.verify_strict(manifest, &signature).ok().context(ERROR)
}

fn check_entry(manifest: &[u8], update: &Update) -> Result<()> {
    let text = std::str::from_utf8(manifest).context(ERROR)?;
    let mut lines = text.split_terminator('\n');
    let header = format!("# Xoop release v{}", update.version);
    ensure!(
        text.ends_with('\n') && lines.next() == Some(header.as_str()),
        ERROR
    );
    let mut names = HashSet::new();
    for line in lines {
        let (hash, name) = line.split_once("  ").context(ERROR)?;
        ensure!(
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                && !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
                && names.insert(name),
            ERROR
        );
        if name == update.name {
            ensure!(hash == update.sha256, ERROR);
        }
    }
    ensure!(names.contains(update.name), ERROR);
    Ok(())
}

pub(super) fn authorize(update: &Update) -> Result<()> {
    let (base, name) = update.url.rsplit_once('/').context(ERROR)?;
    ensure!(name == update.name, ERROR);
    let signature = fetch(&format!("{base}/SHA256SUMS.sig"), 64)?;
    let manifest = fetch(&format!("{base}/SHA256SUMS"), MAX_MANIFEST)?;
    check_signature(PUBLIC_KEY, &manifest, &signature)?;
    check_entry(&manifest, update)
}

// Recheck the staged file on the same handle used by the installer, even
// when the download finished before an asynchronous UI handoff.
pub(super) fn verify_file(mut file: &File, expected: &str) -> Result<()> {
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && (1..=MAX_BYTES).contains(&meta.len()),
        ERROR
    );
    file.rewind()?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut total = 0;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        ensure!(total <= meta.len(), ERROR);
        hash.update(&buffer[..count]);
    }
    ensure!(
        total == meta.len() && hex::encode(hash.finalize()) == expected,
        "安装包 SHA-256 校验失败，已停止更新。"
    );
    file.rewind()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const NAME: &str = "Xoop-macos-arm64.zip";

    #[test]
    fn requires_exact_ed25519_signature_and_release_key() {
        // Independent, disposable test identity. No release private key is needed.
        let key = "57314a943e8ae4aba34d59ee6302c3b5ef159230e1abb5e1cec2a866ee011339";
        let signature = hex::decode(concat!(
            "213a2f880e31616aede4f368a6428db7bd7dbb33713c567cf38e22aab9e1666a",
            "74bc20a3752313f6fb05ba6b0a46603577ecb45d8365874465021f706fc37c09"
        ))
        .unwrap();
        let data = format!("# Xoop release v1.2.3\n{HASH}  {NAME}\n");
        let bytes = data.as_bytes();
        check_signature(key, bytes, &signature).unwrap();
        assert!(check_signature(PUBLIC_KEY, bytes, &signature).is_err());
        assert!(check_signature(key, &bytes[..bytes.len() - 1], &signature).is_err());
        assert!(check_signature(key, bytes, &signature[..63]).is_err());
        assert!(check_signature(key, bytes, &[]).is_err());
    }

    #[test]
    fn binds_exact_version_name_and_digest_once() {
        let update = Update {
            version: "1.2.3".into(),
            size: 3,
            name: NAME,
            url: String::new(),
            sha256: HASH.into(),
        };
        let row = format!("{HASH}  {NAME}\n");
        let data = format!("# Xoop release v1.2.3\n{row}");
        check_entry(data.as_bytes(), &update).unwrap();
        for bad in [
            format!("# Xoop main {}\n{row}", "a".repeat(40)),
            data.replace("v1.2.3", "v1.2.4"),
            data.replace("arm64", "x86_64"),
            data.replace(HASH, &"0".repeat(64)),
            data.replace("  ", " "),
            format!("{data}{row}"),
            format!("{data}invalid\n"),
            String::new(),
        ] {
            assert!(check_entry(bad.as_bytes(), &update).is_err());
        }
    }

    #[test]
    fn detects_changes_after_download() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        file.write_all(b"abc")?;
        verify_file(&file, HASH)?;
        file.write_all(b"abd")?;
        assert!(verify_file(&file, HASH).is_err());
        Ok(())
    }
}
