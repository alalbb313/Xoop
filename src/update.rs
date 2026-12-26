//! Stable GitHub HTTPS releases only. The signed release manifest must
//! independently authorize the version, filename and digest before download.
use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod release;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "macos")]
pub(crate) use macos::installer_helper;

pub(crate) const CHECK_FOR_UPDATES: &str = "检查更新…";
#[cfg(windows)]
pub(crate) const CHECK_UPDATES_ARG: &str = "--check-updates";

const API: &str = "https://api.github.com/repos/alalbb313/Xoop/releases/latest";
const DOWNLOADS: &str = "https://github.com/alalbb313/Xoop/releases/download";
const MAX_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    browser_download_url: String,
    digest: Option<String>,
}

#[derive(Debug)]
pub(crate) enum Check {
    NoRelease,
    Current,
    Available(Update),
}

#[derive(Debug, Clone)]
pub(crate) struct Update {
    pub version: String,
    pub size: u64,
    name: &'static str,
    url: String,
    sha256: String,
}

fn asset_name() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok("Xoop-macos-arm64.zip"),
        ("macos", "x86_64") => Ok("Xoop-macos-x86_64.zip"),
        ("windows", "aarch64") => Ok("xoop-windows-arm64.exe"),
        ("windows", "x86") => Ok("xoop-windows-x86.exe"),
        ("windows", "x86_64") => Ok("xoop-windows-x86_64.exe"),
        ("linux", "aarch64") => Ok("xoop-linux-arm64"),
        ("linux", "x86") => Ok("xoop-linux-x86"),
        ("linux", "x86_64") => Ok("xoop-linux-x86_64"),
        _ => bail!("此系统架构暂不支持应用内更新。"),
    }
}

// Keep the single-file/ZIP updater for portable copies. Only the system
// installer may update files owned by the package manager.
#[cfg(unix)]
fn installer_name(payload: &'static str) -> Result<&'static str> {
    match payload {
        "Xoop-macos-arm64.zip" => Ok("Xoop-macos-arm64.pkg"),
        "Xoop-macos-x86_64.zip" => Ok("Xoop-macos-x86_64.pkg"),
        "xoop-linux-arm64" => Ok("xoop-linux-arm64.deb"),
        "xoop-linux-x86" => Ok("xoop-linux-x86.deb"),
        "xoop-linux-x86_64" => Ok("xoop-linux-x86_64.deb"),
        _ => bail!("此系统架构暂不支持应用内更新。"),
    }
}

fn update_asset() -> Result<&'static str> {
    let name = asset_name()?;
    #[cfg(unix)]
    if crate::config::system_location(&std::env::current_exe()?) {
        #[cfg(target_os = "macos")]
        if !macos::system_package()? {
            return Ok(name);
        }
        return installer_name(name);
    }
    Ok(name)
}

fn select(bytes: &[u8], current: &str, name: &'static str) -> Result<Check> {
    let release: Release = serde_json::from_slice(bytes).context("无法读取 GitHub 的版本信息。")?;
    if release.draft || release.prerelease {
        return Ok(Check::NoRelease);
    }
    let tag = release.tag_name;
    let version = tag.strip_prefix('v').unwrap_or(&tag);
    let parsed = Version::parse(version).context("正式版标签应使用 v1.2.3 或 1.2.3 格式。")?;
    if !parsed.pre.is_empty() {
        return Ok(Check::NoRelease);
    }
    if !parsed.cmp_precedence(&Version::parse(current)?).is_gt() {
        return Ok(Check::Current);
    }
    let asset = release
        .assets
        .into_iter()
        .find(|a| a.name == name && a.state == "uploaded")
        .with_context(|| {
            crate::i18n::tr("已发布 {version}，暂未提供适用于本机的安装包 {name}。")
                .replace("{version}", version)
                .replace("{name}", name)
        })?;
    let url = format!("{DOWNLOADS}/{tag}/{name}");
    ensure!(
        url == asset.browser_download_url,
        "安装包地址与 Xoop 正式版不符。"
    );
    ensure!((1..=MAX_BYTES).contains(&asset.size), "安装包大小无效。");
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .context("GitHub 未提供有效的 SHA-256 校验值，已停止更新。")?
        .to_ascii_lowercase();
    Ok(Check::Available(Update {
        version: version.to_owned(),
        size: asset.size,
        name,
        url,
        sha256,
    }))
}

// Use the system trust store. Disable curlrc, shell expansion and HTTP downgrades.
pub(crate) fn curl() -> Command {
    #[cfg(target_os = "windows")]
    let mut cmd = Command::new(
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32/curl.exe"),
    );
    #[cfg(not(target_os = "windows"))]
    let mut cmd = Command::new("/usr/bin/curl");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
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
        "10",
        "--user-agent",
        concat!("Xoop/", env!("CARGO_PKG_VERSION")),
    ])
    .stdin(Stdio::null())
    .stderr(Stdio::null());
    cmd
}

pub(crate) fn check() -> Result<Check> {
    let output = curl()
        .args([
            "--max-time",
            "25",
            "--max-filesize",
            "2097152",
            "--header",
            "Accept: application/vnd.github+json",
            "--write-out",
            "\n%{http_code}",
            API,
        ])
        .output()
        .context("无法启动系统 curl，请检查安装。")?;
    ensure!(
        output.status.success(),
        "无法连接 GitHub，请检查网络后重试。"
    );
    let (body, status) = output
        .stdout
        .split_last_chunk::<3>()
        .context("GitHub 响应无效。")?;
    match status {
        b"200" => select(body, env!("CARGO_PKG_VERSION"), update_asset()?),
        b"404" => Ok(Check::NoRelease),
        b"403" | b"429" => bail!("GitHub 暂时限制了请求，请稍后重试。"),
        _ => bail!(
            crate::i18n::tr("GitHub 返回 HTTP {}，请稍后重试。")
                .replace("{}", &String::from_utf8_lossy(status))
        ),
    }
}

pub(crate) struct Package {
    dir: tempfile::TempDir,
    file: PathBuf,
    version: String,
    sha256: String,
}

impl Update {
    pub(crate) fn system_package(&self) -> bool {
        self.name.ends_with(".pkg") || self.name.ends_with(".deb")
    }

    fn receive(
        &self,
        mut source: impl Read,
        mut file: impl Write,
        progress: &Weak<AtomicU64>,
    ) -> Result<()> {
        let mut buf = [0; 64 * 1024];
        let mut hash = Sha256::new();
        let mut total = 0;
        loop {
            let count = source.read(&mut buf).context("读取下载数据失败。")?;
            if count == 0 {
                break;
            }
            let progress = progress.upgrade().context("已取消下载。")?;
            total += count as u64;
            ensure!(total <= self.size, "下载内容超出安装包大小，已停止更新。");
            file.write_all(&buf[..count])
                .context("无法写入更新文件，请检查磁盘空间。")?;
            hash.update(&buf[..count]);
            progress.store(total, Ordering::Relaxed);
        }
        ensure!(total == self.size, "安装包下载不完整，请重试。");
        ensure!(
            hex::encode(hash.finalize()) == self.sha256,
            "安装包 SHA-256 校验失败，已停止更新。"
        );
        Ok(())
    }

    pub(crate) fn download(self, progress: Weak<AtomicU64>) -> Result<Package> {
        release::authorize(&self)?;
        ensure!(progress.strong_count() > 0, "已取消下载。");
        let exe = std::env::current_exe()?.canonicalize()?;
        #[cfg(target_os = "macos")]
        let base = exe
            .ancestors()
            .nth(3)
            .filter(|p| p.extension().is_some_and(|e| e == "app"))
            .context("请从 Xoop.app 启动后再安装更新。")?;
        #[cfg(not(target_os = "macos"))]
        let base = exe.as_path();
        let root = if self.system_package() {
            let updates = crate::config::Config::path()?.with_file_name("updates");
            std::fs::create_dir_all(&updates)?;
            updates
        } else {
            base.parent().context("无法定位 Xoop 目录。")?.to_owned()
        };
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let dir = builder
            .prefix(".xoop-update-")
            .tempdir_in(root)
            .context("无法创建更新目录，请确认 Xoop 所在文件夹可写。")?;
        let path = dir.path().join(self.name);
        let mut file = File::create_new(&path)?;
        let mut child = curl()
            .args([
                "--fail",
                "--max-time",
                "600",
                "--speed-time",
                "30",
                "--speed-limit",
                "1024",
                "--max-filesize",
                &self.size.to_string(),
                &self.url,
            ])
            .stdout(Stdio::piped())
            .spawn()
            .context("无法启动下载。")?;
        let received = self.receive(child.stdout.take().unwrap(), &mut file, &progress);
        if received.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        received?;
        ensure!(status.success(), "下载失败，请稍后重试。");
        file.sync_all().context("无法保存安装包。")?;
        Ok(Package {
            dir,
            file: path,
            version: self.version,
            sha256: self.sha256,
        })
    }
}

impl Package {
    pub(crate) fn install(self) -> Result<()> {
        #[cfg(unix)]
        if self.file.file_name() == Some(std::ffi::OsStr::new(installer_name(asset_name()?)?)) {
            // The desktop installer reads the package after Xoop exits. Keep
            // one verified download per architecture in the user's profile.
            let name = update_asset()?;
            ensure!(
                name == installer_name(asset_name()?)?,
                "安装包地址与 Xoop 正式版不符。"
            );
            let path = crate::config::Config::path()?
                .with_file_name("updates")
                .join(name);
            use std::os::unix::fs::OpenOptionsExt;
            let file = File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&self.file)?;
            release::verify_file(&file, &self.sha256)?;
            std::fs::rename(&self.file, &path)?;
            #[cfg(target_os = "macos")]
            let mut open = Command::new("/usr/bin/open");
            #[cfg(target_os = "linux")]
            let mut open = Command::new("/usr/bin/xdg-open");
            let status = open.arg(&path).status().context("无法打开安装包。")?;
            ensure!(status.success(), "无法打开安装包。");
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        macos::install(&self.file, &self.version, &self.sha256)?;
        #[cfg(target_os = "linux")]
        linux::install(&self.file, &self.version, &self.sha256)?;
        #[cfg(target_os = "windows")]
        windows::install(&self.file, &self.version, &self.sha256)?;
        // The helper now owns the staged files, including cleanup and rollback.
        let _ = self.dir.keep();
        Ok(())
    }
}

fn verify_version(asset: &Path, version: &str) -> Result<()> {
    let mut cmd = Command::new(asset);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("新版 Xoop 无法在本机运行。")?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = child.try_wait()? {
            let mut answer = String::new();
            child
                .stdout
                .take()
                .unwrap()
                .take(128)
                .read_to_string(&mut answer)?;
            ensure!(
                status.success() && answer.trim() == format!("Xoop {version}"),
                "新版 Xoop 的版本号与发布信息不符。"
            );
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("验证新版本超时。");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::Arc;

    const NAME: &str = "Xoop-macos-arm64.zip";
    const SAMPLE: &[u8] = b"abc";

    #[cfg(unix)]
    #[test]
    fn system_installers_match_the_portable_architecture() {
        for arch in ["xoop-linux-arm64", "xoop-linux-x86", "xoop-linux-x86_64"] {
            assert_eq!(installer_name(arch).unwrap(), format!("{arch}.deb"));
        }
        assert_eq!(
            installer_name("Xoop-macos-arm64.zip").unwrap(),
            "Xoop-macos-arm64.pkg"
        );
        assert_eq!(
            installer_name("Xoop-macos-x86_64.zip").unwrap(),
            "Xoop-macos-x86_64.pkg"
        );
        assert!(installer_name("unknown").is_err());
    }
    fn release(tag: &str) -> Value {
        json!({
            "tag_name": tag, "prerelease": false, "draft": false,
            "assets":[
                {"state":"uploaded","size":9,"name":"xoop-source.zip","browser_download_url":"unused"},
                {"state":"uploaded","size":3,"name": NAME,
                "digest":"sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "browser_download_url":format!("{DOWNLOADS}/{tag}/{NAME}")}
            ]
        })
    }

    fn from(value: Value) -> Result<Check> {
        select(&serde_json::to_vec(&value)?, "0.0.9", NAME)
    }

    #[test]
    fn stable_update_compares_versions_numerically_and_never_downgrades() {
        for tag in ["v0.0.9", "0.0.8", "0.0.9+build"] {
            assert!(matches!(from(release(tag)).unwrap(), Check::Current));
        }
        for tag in ["0.0.10", "v0.1.0"] {
            let Check::Available(u) = from(release(tag)).unwrap() else {
                panic!()
            };
            assert_eq!(u.version, tag.trim_start_matches('v'));
            assert_eq!(u.name, NAME);
        }
        for tag in ["v9.0.0-rc.2", "1.0.0-alpha"] {
            assert!(matches!(from(release(tag)).unwrap(), Check::NoRelease));
        }
        for key in ["draft", "prerelease"] {
            let mut r = release("v1.0.0");
            r[key] = json!(true);
            assert!(matches!(from(r).unwrap(), Check::NoRelease));
        }
    }

    #[test]
    fn rejects_bad_metadata_or_wrong_artifact_before_download() {
        for (key, value) in [
            ("size", json!(0)),
            ("size", json!(MAX_BYTES + 1)),
            ("state", json!("starter")),
            ("digest", json!(null)),
            ("digest", json!("sha256:1234")),
            ("name", json!("xoop-windows-x86_64.exe")),
            (
                "browser_download_url",
                json!("https://example.org/Xoop-macos-arm64.zip"),
            ),
        ] {
            let mut r = release("v1.0.0");
            r["assets"][1][key] = value;
            assert!(from(r).is_err(), "{key}");
        }
        assert!(from(release("v1.2.3/../test")).is_err());
        assert!(select(b"{}", "0.0.1", NAME).is_err());
    }

    #[test]
    fn validates_download_and_discards_cancelled_or_corrupt_data() {
        let Check::Available(u) = from(release("v0.0.10")).unwrap() else {
            panic!()
        };
        let progress = Arc::new(AtomicU64::new(0));
        let weak = Arc::downgrade(&progress);
        let mut out = vec![];
        u.receive(SAMPLE, &mut out, &weak).unwrap();
        assert_eq!(out, SAMPLE);
        assert_eq!(progress.load(Ordering::Relaxed), 3);
        for bad in [b"ab".as_slice(), b"abcd", b"abd"] {
            assert!(u.receive(bad, std::io::sink(), &weak).is_err());
        }
        drop(progress);
        assert!(u.receive(SAMPLE, std::io::sink(), &weak).is_err());
    }
}
