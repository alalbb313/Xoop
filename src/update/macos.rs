//! The update helper is the running Xoop executable, with a private socket
//! from the parent instance. It swaps only Contents, preserving the enclosing
//! bundle's FinderInfo, Icon\r resource fork and the adjacent profile.
use super::asset_name;
use anyhow::{Context, Result, ensure};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const HELPER: &str = "--xoop-install-helper";
const APP: &str = "Xoop.app";
const EXE: &str = "Contents/MacOS/Xoop";
const TIMEOUT: Duration = Duration::from_secs(30);
const MB: u64 = 1024 * 1024;

// These are the six files produced by scripts/package-macos.sh. Never let
// an archive name, symlink, permission bit, or extended attribute choose an
// installation path. Stream fixed entries to newly created regular files.
const FILES: [(&str, u64); 6] = [
    ("Contents/Info.plist", MB),
    ("Contents/_CodeSignature/CodeResources", 4 * MB),
    ("Contents/Resources/LICENSE", MB),
    ("Contents/Resources/AppIcon-Classic.icns", 8 * MB),
    ("Contents/Resources/Assets.car", 128 * MB),
    (EXE, 192 * MB),
];

fn unzip(asset: &Path, entry: Option<&str>, limit: u64, out: &mut impl Write) -> Result<()> {
    let mut command = Command::new("/usr/bin/unzip");
    command.env_clear().env("LC_ALL", "C");
    if let Some(name) = entry {
        command.arg("-p").arg(asset).arg(name);
    } else {
        command.args(["-Z", "-1"]).arg(asset);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("无法启动系统解压工具")?;
    let size = io::copy(&mut child.stdout.take().unwrap().take(limit + 1), out);
    if !matches!(size, Ok(n) if n <= limit) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    ensure!(
        (1..=limit).contains(&size?) && status.success(),
        "更新包损坏或超过解压大小限制"
    );
    Ok(())
}

fn validate_listing(listing: &str) -> Result<()> {
    let mut entries = std::collections::HashSet::new();
    for line in listing.lines() {
        let name = line
            .strip_prefix("Xoop.app/")
            .context("更新包包含未知文件")?;
        ensure!(entries.insert(name), "更新包包含重复条目");
        ensure!(
            FILES.iter().any(|(path, _)| path == &name
                || (name.is_empty() || name.ends_with('/')) && path.starts_with(name)),
            "更新包与 Xoop.app 的目录结构不符"
        );
    }
    for (name, _) in FILES {
        ensure!(
            entries.contains(name),
            crate::i18n::tr("更新包缺少 {name}").replace("{name}", name)
        );
    }
    Ok(())
}

fn unpack(asset: &Path, app: &Path) -> Result<()> {
    let mut listing = Vec::new();
    unzip(asset, None, 4096, &mut listing)?;
    validate_listing(std::str::from_utf8(&listing)?)?;
    fs::create_dir(app)?;
    for (name, limit) in FILES {
        let path = app.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut file = File::options()
            .create_new(true)
            .write(true)
            .mode(if name == EXE { 0o755 } else { 0o644 })
            .open(path)?;
        unzip(asset, Some(&format!("{APP}/{name}")), limit, &mut file)?;
        file.sync_all()?;
    }
    Ok(())
}

struct Signature {
    team: String,
    hash: String,
}

fn signature(app: &Path, strict: bool) -> Result<Signature> {
    let mut check = Command::new("/usr/bin/codesign");
    check.args([
        "--verify",
        "--deep",
        "--all-architectures",
        "-R=identifier \"app.loop.gpui\"",
    ]);
    // The existing Finder icon gives the installed bundle a resource fork
    // that --strict rejects. Always apply strict validation before swapping.
    if strict {
        check.arg("--strict");
    }
    ensure!(
        check.arg(app).output()?.status.success(),
        "Xoop 应用签名验证失败"
    );
    let info = Command::new("/usr/bin/codesign")
        .args(["--display", "--verbose=4"])
        .arg(app)
        .output()?;
    ensure!(info.status.success(), "无法读取应用签名");
    let text = std::str::from_utf8(&info.stderr)?;
    let field = |key| {
        text.lines()
            .find_map(|s| s.strip_prefix(key))
            .context("应用签名信息缺失")
    };
    let hash = field("CDHash=")?;
    let team = field("TeamIdentifier=")?;
    ensure!(
        hash.len() == 40 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
        "签名摘要异常"
    );
    if team == "not set" {
        // Today's distribution is ad-hoc signed. This checks integrity, not
        // publisher authenticity; the parent verifies the release SHA-256.
        ensure!(field("Signature=")? == "adhoc", "无法确认应用签名类型");
    } else {
        ensure!(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "-R=anchor apple generic"])
                .arg(app)
                .output()?
                .status
                .success(),
            "应用证书不受信任"
        );
    }
    Ok(Signature {
        team: team.into(),
        hash: hash.into(),
    })
}

fn check_package(app: &Path, version: &str) -> Result<()> {
    let info = Command::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()?;
    ensure!(info.status.success(), "无法读取更新包的 Info.plist");
    let plist: serde_json::Value = serde_json::from_slice(&info.stdout)?;
    for (key, value) in [
        ("CFBundleIdentifier", "app.loop.gpui"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleName", "Xoop"),
        ("CFBundleExecutable", "Xoop"),
        ("CFBundleShortVersionString", version),
    ] {
        ensure!(
            plist[key] == value,
            crate::i18n::tr("更新包中的 {key} 不匹配").replace("{key}", key)
        );
    }
    let mut header = [0; 16];
    File::open(app.join(EXE))?.read_exact(&mut header)?;
    check_architecture(&header)?;
    super::verify_version(&app.join(EXE), version)
}

fn check_architecture(header: &[u8; 16]) -> Result<()> {
    // Match the running binary, including Intel builds under Rosetta. Each
    // release ships a thin MH_EXECUTE with the generic CPU subtype.
    let cpu = match std::env::consts::ARCH {
        "aarch64" => [12, 0, 0, 1, 0, 0, 0, 0],
        "x86_64" => [7, 0, 0, 1, 3, 0, 0, 0],
        _ => anyhow::bail!("此 macOS 架构暂不支持应用内更新"),
    };
    ensure!(
        header[..4] == [0xcf, 0xfa, 0xed, 0xfe]
            && header[4..12] == cpu
            && header[12..] == [2, 0, 0, 0],
        "更新包不是适用于当前架构的 macOS 可执行文件"
    );
    Ok(())
}

fn installed() -> Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let app = exe.ancestors().nth(3).context("请从 Xoop.app 启动更新")?;
    ensure!(
        app.extension().is_some_and(|ext| ext == "app") && app.join(EXE) == exe,
        "请从 Xoop.app 启动更新"
    );
    Ok(app.to_owned())
}

pub(super) fn system_package() -> Result<bool> {
    let app = installed()?;
    // Keep the team-matching updater for developer-signed copies.
    Ok(app.metadata()?.uid() == 0 && signature(&app, false)?.team == "not set")
}

fn directory(app: &Path, name: &str) -> Result<PathBuf> {
    let suffix = name
        .strip_prefix(".xoop-update-")
        .context("无效的更新目录")?;
    ensure!(
        !suffix.is_empty()
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "无效的更新目录名"
    );
    let work = app.parent().context("无法获取应用所在目录")?.join(name);
    let metadata = work.symlink_metadata()?;
    ensure!(
        metadata.is_dir()
            && metadata.dev() == app.metadata()?.dev()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o022 == 0,
        "更新目录必须在应用所在磁盘上且仅当前用户可写"
    );
    Ok(work)
}

pub(super) fn install(asset: &Path, version: &str) -> Result<()> {
    let app = installed()?;
    let name = asset
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .context("无法获取更新目录名")?;
    let work = directory(&app, name)?;
    let file = asset.symlink_metadata()?;
    ensure!(
        asset == work.join(asset_name()?)
            && file.is_file()
            && file.nlink() == 1
            && fs::read_dir(&work)?.count() == 1,
        "无效的更新包路径"
    );
    let bundle = CString::new(app.as_os_str().as_bytes())?;
    // SAFETY: The path remains valid and NUL-terminated throughout access().
    ensure!(
        unsafe { libc::access(bundle.as_ptr(), libc::W_OK | libc::X_OK) } == 0,
        "应用包不可写，请手动更新"
    );
    fs::set_permissions(&work, fs::Permissions::from_mode(0o700))?;
    let old = signature(&app, false)?;
    let candidate = work.join(APP);
    unpack(asset, &candidate)?;
    let new = signature(&candidate, true)?;
    ensure!(new.team == old.team, "更新包的签名团队与已安装的应用不同");
    check_package(&candidate, version)?;

    // No target path comes from argv, a shared file, or an environment
    // variable. The parent stays alive until the exact child acknowledges.
    let (mut channel, child_end) = UnixStream::pair()?;
    channel.set_read_timeout(Some(TIMEOUT))?;
    let mut helper = Command::new(app.join(EXE))
        .arg(HELPER)
        .stdin(Stdio::from(OwnedFd::from(child_end)))
        .stdout(Stdio::null())
        .process_group(0)
        .spawn()
        .context("无法启动安装助手")?;
    let ready = (|| -> Result<()> {
        write!(channel, "{name}\n{}", new.hash)?;
        channel.shutdown(Shutdown::Write)?;
        let mut ack = [0];
        channel.read_exact(&mut ack)?;
        ensure!(ack == [1], "安装助手握手失败");
        Ok(())
    })();
    if ready.is_err() {
        let _ = helper.kill();
        let _ = helper.wait();
    }
    ready.context("安装助手未能准备就绪")
}

fn swap(app: &Path, staged: &Path) -> Result<()> {
    let from = CString::new(app.join("Contents").as_os_str().as_bytes())?;
    let to = CString::new(staged.join("Contents").as_os_str().as_bytes())?;
    // SAFETY: Both NUL-terminated paths remain live across this syscall.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(io::Error::last_os_error()).context("无法原子替换 Xoop.app");
    }
    Ok(())
}

fn launch(app: &Path) -> Result<()> {
    // Direct launch inherits the original profile environment. Launch
    // Services could instead pick another installation with this bundle ID.
    let mut child = Command::new(app.join(EXE))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    for _ in 0..30 {
        sleep(Duration::from_millis(100));
        ensure!(child.try_wait()?.is_none(), "Xoop 启动后意外退出");
    }
    Ok(())
}

fn replace(app: &Path, work: &Path, hash: &str, work_ino: u64) -> Result<()> {
    let staged = work.join(APP);
    let cleanup = || -> Result<()> {
        ensure!(work.symlink_metadata()?.ino() == work_ino, "更新目录已变化");
        fs::remove_dir_all(&staged)?;
        fs::remove_file(work.join(asset_name()?))?;
        fs::remove_dir(work)?;
        Ok(())
    };
    let update = (|| -> Result<()> {
        ensure!(
            staged.symlink_metadata()?.is_dir()
                && staged.join("Contents").symlink_metadata()?.is_dir()
                && signature(&staged, true)?.hash == hash,
            "待安装文件已变化"
        );
        swap(app, &staged)
    })();
    if update.is_ok() {
        let restarted = (|| -> Result<()> {
            ensure!(signature(app, false)?.hash == hash, "安装后的签名不匹配");
            launch(app)
        })();
        if restarted.is_ok() {
            return cleanup();
        }
        // Keep the previous Contents intact in the staging area if recovery
        // itself fails. Never delete the only usable copy.
        swap(app, &staged).context("回滚失败，旧版本保留在更新目录中")?;
    }
    launch(app).context("无法重新启动旧版本")?;
    cleanup()?;
    update?;
    anyhow::bail!("新版本未正常启动，已回滚")
}

pub(crate) fn installer_helper() -> Result<bool> {
    if std::env::args_os().nth(1).as_deref() != Some(HELPER.as_ref()) {
        return Ok(false);
    }
    let app = installed()?;
    let parent = unsafe { libc::getppid() };
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: The buffer is writable up to PROC_PIDPATHINFO_MAXSIZE.
    let length = unsafe { libc::proc_pidpath(parent, path.as_mut_ptr().cast(), path.len() as u32) };
    ensure!(
        length > 0 && &path[..length as usize] == app.join(EXE).as_os_str().as_bytes(),
        "仅允许同一 Xoop 实例发起更新"
    );
    let mut channel = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    channel.set_read_timeout(Some(TIMEOUT))?;
    let mut request = String::new();
    (&mut channel).take(512).read_to_string(&mut request)?;
    let (name, hash) = request.split_once('\n').context("安装助手握手数据无效")?;
    let work = directory(&app, name)?;
    let work_ino = work.metadata()?.ino();
    let original = app.join("Contents").symlink_metadata()?;
    channel.write_all(&[1])?;
    drop(channel);
    let until = Instant::now() + TIMEOUT;
    while unsafe { libc::getppid() } == parent {
        ensure!(Instant::now() < until, "等待原程序退出超时");
        sleep(Duration::from_millis(100));
    }
    ensure!(
        directory(&app, name)?.metadata()?.ino() == work_ino
            && app.join("Contents").symlink_metadata()?.ino() == original.ino(),
        "安装路径已变化"
    );
    replace(&app, &work, hash, work_ino)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_zip_and_mach_o_headers_match_the_running_architecture() {
        let arm = [0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1, 0, 0, 0, 0, 2, 0, 0, 0];
        let intel = [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1, 3, 0, 0, 0, 2, 0, 0, 0];
        let (name, mut expected, wrong) = if cfg!(target_arch = "aarch64") {
            ("Xoop-macos-arm64.zip", arm, intel)
        } else {
            ("Xoop-macos-x86_64.zip", intel, arm)
        };
        assert_eq!(asset_name().unwrap(), name);
        assert!(check_architecture(&expected).is_ok());
        assert!(check_architecture(&wrong).is_err());
        expected[12] = 6; // MH_DYLIB
        assert!(check_architecture(&expected).is_err());
    }

    #[test]
    fn zip_only_allows_the_signed_distribution_layout() {
        let listing = FILES.map(|(name, _)| format!("{APP}/{name}")).join("\n");
        validate_listing(&listing).unwrap();
        validate_listing(&format!("{APP}/\n{APP}/Contents/\n{listing}")).unwrap();
        for path in [
            "../Xoop.app/",
            "Xoop.app/../settings.json",
            "/tmp/file",
            "Xoop.app/Contents/MacOS/Xoop",
            "Xoop.app/Contents/Resources/unexpected",
            "Xoop.app/Contents/../Contents/Info.plist",
        ] {
            assert!(validate_listing(&format!("{listing}\n{path}")).is_err());
        }
        assert!(validate_listing(&listing.replace(&format!("{APP}/{EXE}"), "")).is_err());
    }
}
