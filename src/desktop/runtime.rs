//! Optional local tools. Only an explicit operation may fetch a pinned package.
//! Settings, startup and passive clipboard/pin reads never populate this cache.
pub(crate) mod ffmpeg;
mod node;
pub(crate) mod tesseract;
pub(crate) use node::missing_bytes as node_missing_bytes;
pub(crate) use node::node;

use super::artifact::{locked, verify};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;

fn installed(name: &str) -> Option<PathBuf> {
    // Exercise the clean-machine route even on developers' workstations.
    #[cfg(test)]
    if matches!(name, "ffmpeg" | "node" | "tesseract")
        && std::env::var_os("XOOP_TEST_DEPENDENCY_ROOT").is_some()
    {
        return None;
    }
    super::unix::installed(name)
}

#[derive(Clone, Copy)]
pub(crate) enum Source {
    Raw,
    Zip(&'static str),
    TarGz(&'static str),
}

#[derive(Clone, Copy)]
pub(crate) struct Asset {
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub source: Source,
    pub output_bytes: u64,
    pub output_sha256: &'static str,
    pub executable: bool,
}

fn private_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(dir)?;
    let m = fs::symlink_metadata(dir)?;
    ensure!(
        m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0,
        "unsafe tool cache"
    );
    Ok(())
}

// Bound the stream even on older curl versions that don't cap chunked bodies.
pub(super) fn download(dir: &Path, url: &str, bytes: u64) -> Result<File> {
    download_with_cancel(dir, url, bytes, None)
}

pub(super) fn download_with_cancel(
    dir: &Path,
    url: &str,
    bytes: u64,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<File> {
    let cancelled = || cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed));
    ensure!(!cancelled(), "cancelled");
    ensure!(url.starts_with("https://") && (1..=256 * 1024 * 1024).contains(&bytes));
    #[cfg(test)]
    {
        println!("Fetching {url} ({bytes} bytes)");
        ensure!(
            std::env::var_os("XOOP_TEST_NO_FETCH").is_none(),
            "unexpected network request"
        );
    }
    let mut file = tempfile::tempfile_in(dir)?;
    let mut command = if let Some(path) = installed("curl") {
        let mut cmd = Command::new(path);
        cmd.args([
            "-q",
            "--silent",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "12",
        ]);
        cmd.args(["--fail", "--globoff", "--max-time", "300", "--max-filesize"])
            .arg(bytes.to_string())
            .arg("--url");
        cmd
    } else {
        let mut cmd = Command::new(installed("wget").context("curl / wget")?);
        cmd.args([
            "--no-config",
            "--no-hsts",
            "--quiet",
            "--tries=1",
            "--https-only",
            "--max-redirect=5",
            "--timeout=30",
            "-O",
            "-",
        ]);
        cmd
    };
    let mut child = command
        .arg(url)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stream = child.stdout.take().expect("piped download").take(bytes + 1);
    // A translator can be closed while curl or wget is still waiting for a
    // server. Kill the child to release the pipe and the worker lock promptly.
    let result = if cancel.is_some() {
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| io::copy(&mut stream, &mut file));
            while !reader.is_finished() {
                if cancelled() {
                    let _ = child.kill();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            reader
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("download interrupted")))
        })
    } else {
        io::copy(&mut stream, &mut file)
    };
    drop(stream);
    if result.as_ref().ok() != Some(&bytes) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    ensure!(!cancelled(), "cancelled");
    ensure!(result? == bytes && status.success(), "download failed");
    file.rewind()?;
    Ok(file)
}

// Only regular files with short literal names are needed from the pinned
// Node tarballs. No archive paths, links or modes reach the filesystem.
fn tar_member(archive: File, name: &str, size: u64, out: &mut File) -> Result<()> {
    let mut input = flate2::read::GzDecoder::new(archive).take(512 * 1024 * 1024);
    let mut header = [0u8; 512];
    loop {
        input.read_exact(&mut header)?;
        ensure!(header[0] != 0, "missing tar entry");
        let text = std::str::from_utf8(&header[124..136])?.trim_matches(['\0', ' ']);
        let len = u64::from_str_radix(text, 8)?;
        ensure!(len <= 512 * 1024 * 1024);
        if header[..100].split(|&b| b == 0).next() == Some(name.as_bytes()) {
            ensure!(matches!(header[156], b'0' | 0) && len == size);
            ensure!(io::copy(&mut input.take(len), out)? == len);
            return Ok(());
        }
        let padded = len.div_ceil(512) * 512;
        ensure!(io::copy(&mut input.by_ref().take(padded), &mut io::sink())? == padded);
    }
}

impl Asset {
    pub const fn raw(
        name: &'static str,
        url: &'static str,
        bytes: u64,
        sha256: &'static str,
        executable: bool,
    ) -> Self {
        Self {
            name,
            url,
            bytes,
            sha256,
            source: Source::Raw,
            output_bytes: bytes,
            output_sha256: sha256,
            executable,
        }
    }

    fn destination(&self) -> Result<PathBuf> {
        ensure!(
            Path::new(self.name).file_name() == Some(std::ffi::OsStr::new(self.name))
                && self.output_sha256.len() == 64
                && self.output_sha256.bytes().all(|c| c.is_ascii_hexdigit())
        );
        Ok(super::artifact::directory("runtime")?
            .join(self.output_sha256)
            .join(self.name))
    }

    fn cached(&self, path: &Path) -> Result<()> {
        let file = locked(path)?;
        let m = file.metadata()?;
        ensure!(m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0);
        ensure!(!self.executable || m.mode() & 0o100 != 0);
        verify(file, self.output_bytes, self.output_sha256)?;
        Ok(())
    }

    fn extract(&self, archive: File, output: &mut File) -> Result<()> {
        ensure!((1..=256 * 1024 * 1024).contains(&self.output_bytes));
        match self.source {
            Source::Raw => {
                io::copy(&mut archive.take(self.output_bytes + 1), output)?;
            }
            Source::Zip(name) => {
                let mut zip = zip::ZipArchive::new(archive)?;
                let entry = zip.by_name(name)?;
                ensure!(entry.is_file() && entry.size() == self.output_bytes);
                io::copy(&mut entry.take(self.output_bytes + 1), output)?;
            }
            Source::TarGz(name) => tar_member(archive, name, self.output_bytes, output)?,
        }
        Ok(())
    }

    pub fn obtain(&self, allow_download: bool) -> Result<PathBuf> {
        let path = self.destination()?;
        self.ensure_at(&path, allow_download, |dir| {
            download(dir, self.url, self.bytes)
        })?;
        Ok(path)
    }

    fn ensure_at(
        &self,
        path: &Path,
        allow_download: bool,
        fetch: impl FnOnce(&Path) -> Result<File>,
    ) -> Result<()> {
        if self.cached(path).is_ok() {
            return Ok(());
        }
        ensure!(allow_download, "dependency not cached");
        let dir = path.parent().context("missing tool directory")?;
        private_dir(dir)?;
        // Serialize only identical payloads. Competing callers recheck after
        // the first worker publishes the file. The OS releases locks on exit.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join(".install.lock"))?;
        ensure!(lock.metadata()?.is_file());
        lock.lock()?;
        if self.cached(path).is_ok() {
            return Ok(());
        }
        let mut staged = NamedTempFile::new_in(dir)?;
        let archive = verify(fetch(dir)?, self.bytes, self.sha256)?;
        self.extract(archive, staged.as_file_mut())?;
        verify(staged.reopen()?, self.output_bytes, self.output_sha256)?;
        staged
            .as_file()
            .set_permissions(fs::Permissions::from_mode(if self.executable {
                0o700
            } else {
                0o600
            }))?;
        staged.as_file().sync_all()?;
        staged.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
