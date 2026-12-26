//! Local WebAssembly host shared by portable OCR and offline translation.
//! Only the verified executable is extracted. No npm, shell or package install.
#[cfg(unix)]
use super::Source;
use super::{Asset, installed, tool_command};
use anyhow::{Context, Result};
use std::{fs::File, path::Path, process::Command, sync::atomic::AtomicBool};

// Official standalone executables, pinned to the same release as Unix.
// https://nodejs.org/dist/v22.24.0/SHASUMS256.txt
#[cfg(windows)]
fn package() -> Option<Asset> {
    match std::env::consts::ARCH {
        "x86_64" => Some(Asset::raw(
            "node-22.24.0-x64.exe",
            "https://nodejs.org/dist/v22.24.0/win-x64/node.exe",
            87_428_936,
            "f691be7921d1e32d13307f3ed4ef16958d2ea36b69586c5a51043cbd220ca825",
            true,
        )),
        "aarch64" => Some(Asset::raw(
            "node-22.24.0-arm64.exe",
            "https://nodejs.org/dist/v22.24.0/win-arm64/node.exe",
            77_331_272,
            "9f698fb1ce34f5441dda74f36bc1cc3a8ccc0b602117db17fc6c96544d6ed0ac",
            true,
        )),
        "x86" => Some(Asset::raw(
            "node-22.24.0-x86.exe",
            "https://nodejs.org/dist/v22.24.0/win-x86/node.exe",
            77_027_656,
            "028b5b7034737b404997f65a9f594100d8cd39e0f138e0aaa56f2c991d16909d",
            true,
        )),
        _ => None,
    }
}

#[cfg(unix)]
fn package() -> Option<Asset> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some(Asset {
            name: "node",
            url: "https://nodejs.org/dist/v22.24.0/node-v22.24.0-darwin-arm64.tar.gz",
            bytes: 50_034_294,
            sha256: "3c50870c74752340f1413be9b5005f1b1d71dbbe8e1a890a9425568614a75b5b",
            source: Source::TarGz("node-v22.24.0-darwin-arm64/bin/node"),
            output_bytes: 113_129_696,
            output_sha256: "4f84c06153e97c218e58201e9730761b0b7490aabc7eb176b3c358eca045ea92",
            executable: true,
        }),
        ("macos", "x86_64") => Some(Asset {
            name: "node",
            url: "https://nodejs.org/dist/v22.24.0/node-v22.24.0-darwin-x64.tar.gz",
            bytes: 51_311_203,
            sha256: "c31d8e8e0312aa534472f9bbc08745cc00df11ec32038a29a52c34a486478741",
            source: Source::TarGz("node-v22.24.0-darwin-x64/bin/node"),
            output_bytes: 115_935_328,
            output_sha256: "87ba859040228b40d4c9ed4d909a7eab498480c1eb731b4f2eb8f1576221469e",
            executable: true,
        }),
        ("linux", "x86_64") => Some(Asset {
            name: "node",
            url: "https://nodejs.org/dist/v22.24.0/node-v22.24.0-linux-x64.tar.gz",
            bytes: 56_917_695,
            sha256: "041b90ba23e6cdf953295aa9eb437e4eba1e161eb492d52b63c1860ae428a463",
            source: Source::TarGz("node-v22.24.0-linux-x64/bin/node"),
            output_bytes: 124_721_368,
            output_sha256: "72e21d4997cdf1d1b4046a02d2d8556a5efae6d1d734d077674bc6b1e83a117e",
            executable: true,
        }),
        ("linux", "aarch64") => Some(Asset {
            name: "node",
            url: "https://nodejs.org/dist/v22.24.0/node-v22.24.0-linux-arm64.tar.gz",
            bytes: 56_725_471,
            sha256: "c43161714546e5d65752727747aa2cec49248b03429bc26d406a8c1b097cee85",
            source: Source::TarGz("node-v22.24.0-linux-arm64/bin/node"),
            output_bytes: 122_187_976,
            output_sha256: "1c6d564647e74cc38562d7d7b163a7bd81261a67a2adbe2b535129f0b560a7a4",
            executable: true,
        }),
        _ => None,
    }
}

fn command(path: &Path) -> Command {
    let mut cmd = tool_command(path);
    for key in [
        "NODE_OPTIONS",
        "NODE_PATH",
        "NODE_DEBUG",
        "NODE_V8_COVERAGE",
        "NODE_REPL_HISTORY",
        "NODE_COMPILE_CACHE",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

fn supported(version: &[u8]) -> bool {
    std::str::from_utf8(version)
        .ok()
        .and_then(|v| v.trim().strip_prefix('v'))
        .and_then(|v| v.split('.').next()?.parse::<u32>().ok())
        .is_some_and(|v| v >= 18)
}

// Older ARM64 and x86 releases downloaded Node beside the translator.
#[cfg(all(windows, not(target_arch = "x86_64")))]
fn previous(pkg: &Asset) -> Option<std::path::PathBuf> {
    Some(
        crate::desktop::artifact::directory("translation")
            .ok()?
            .join("0.5.1")
            .join(pkg.name),
    )
}

pub(crate) fn node(
    allow_download: bool,
    cancel: Option<&AtomicBool>,
) -> Result<(Command, Option<File>)> {
    if let Some(path) = installed("node")
        && command(&path)
            .arg("--version")
            .output()
            .is_ok_and(|r| r.status.success() && supported(&r.stdout))
    {
        return Ok((command(&path), None));
    }
    let pkg = package().context("unsupported runtime target")?;
    #[cfg(all(windows, not(target_arch = "x86_64")))]
    if let Some(path) = previous(&pkg)
        && let Ok(held) = pkg.cached(&path)
    {
        return Ok((command(&path), Some(held)));
    }
    let (path, held) = pkg
        .obtain_locked(allow_download, cancel)
        .context("下载失败")?;
    Ok((command(&path), Some(held)))
}

// The settings UI only estimates bytes. Version and integrity checks belong
// to the worker, which can still request repair for a stale installation.
#[cfg(any(unix, all(windows, not(target_arch = "x86_64"))))]
pub(crate) fn missing_bytes() -> u64 {
    let Some(pkg) = package() else {
        return 0;
    };
    let present = |p: std::path::PathBuf| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.len() == pkg.output_bytes)
    };
    #[cfg(all(windows, not(target_arch = "x86_64")))]
    if previous(&pkg).is_some_and(present) {
        return 0;
    }
    if installed("node").is_some() || pkg.destination().is_ok_and(present) {
        0
    } else {
        pkg.bytes
    }
}

#[cfg(test)]
#[test]
fn accepts_modern_node_releases_only() {
    assert!(supported(b"v18.0.0\n"));
    assert!(supported(b"v22.24.0"));
    assert!(!supported(b"v16.20.2"));
    assert!(!supported(b"unknown"));
}
