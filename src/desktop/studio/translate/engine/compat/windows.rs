//! Windows targets without a native Bergamot DLL use the matching Node.js
//! executable. Digests from https://nodejs.org/dist/v22.24.0/SHASUMS256.txt.
use super::*;
use std::{os::windows::process::CommandExt, process::Command};

pub(super) struct Runtime {
    pub file: &'static str,
    pub bytes: u64,
    url: &'static str,
    sha256: &'static str,
}

#[cfg(target_arch = "aarch64")]
pub(super) const NODE: Runtime = Runtime {
    file: "node-22.24.0-arm64.exe",
    bytes: 77_331_272,
    url: "https://nodejs.org/dist/v22.24.0/win-arm64/node.exe",
    sha256: "9f698fb1ce34f5441dda74f36bc1cc3a8ccc0b602117db17fc6c96544d6ed0ac",
};

#[cfg(target_arch = "x86")]
pub(super) const NODE: Runtime = Runtime {
    file: "node-22.24.0-x86.exe",
    bytes: 77_027_656,
    url: "https://nodejs.org/dist/v22.24.0/win-x86/node.exe",
    sha256: "028b5b7034737b404997f65a9f594100d8cd39e0f138e0aaa56f2c991d16909d",
};

pub(super) fn node(dir: &Path, install: bool, stop: &AtomicBool) -> Result<(Command, File)> {
    let path = dir.join(NODE.file);
    let executable = asset(&path, NODE.bytes, NODE.sha256, install, |out| {
        io::copy(&mut download(dir, NODE.url, NODE.bytes, stop)?, out)?;
        Ok(())
    })?;
    let mut command = Command::new(path);
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    for key in [
        "NODE_OPTIONS",
        "NODE_PATH",
        "NODE_DEBUG",
        "NODE_V8_COVERAGE",
        "NODE_COMPILE_CACHE",
    ] {
        command.env_remove(key);
    }
    Ok((command, executable))
}
