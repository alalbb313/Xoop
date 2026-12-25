//! Integrity checks for cached models, translators and local tools.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek},
    path::{Path, PathBuf},
};

#[cfg(any(unix, xoop_ppocr))]
pub(super) fn directory(name: &str) -> Result<PathBuf> {
    #[cfg(all(unix, test))]
    if let Some(dir) = std::env::var_os("XOOP_TEST_DEPENDENCY_ROOT") {
        let dir = PathBuf::from(dir);
        ensure!(dir.is_absolute());
        return Ok(dir.join(name));
    }
    Ok(crate::config::Config::path()?.with_file_name(name))
}

pub(super) fn locked(path: &Path) -> Result<File> {
    ensure!(fs::symlink_metadata(path)?.is_file());
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    Ok(options.open(path)?)
}

pub(super) fn verify(mut file: File, size: u64, digest: &str) -> Result<File> {
    let metadata = file.metadata()?;
    ensure!(metadata.is_file() && metadata.len() == size);
    file.rewind()?;
    let mut sha = Sha256::new();
    let mut block = [0; 65536];
    loop {
        let n = file.read(&mut block)?;
        if n == 0 {
            break;
        }
        sha.update(&block[..n]);
    }
    ensure!(
        hex::encode(sha.finalize()) == digest,
        "invalid asset digest"
    );
    file.rewind()?;
    Ok(file)
}
