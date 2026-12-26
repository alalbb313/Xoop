//! The update helper is the running Xoop executable, with a private socket
//! from the parent instance. It swaps only Contents, preserving the enclosing
//! bundle's FinderInfo, Icon\r resource fork and the adjacent profile.
use super::asset_name;
use crate::app::APP_ID;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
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
const SIGNING_ERROR: &str = "Xoop 应用签名验证失败";
const RELEASE_LEAF: &str = include_str!("../../assets/signing/macos-leaf.sha1");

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

fn check_listing(asset: &Path) -> Result<()> {
    // Preserve duplicate-entry detection. zip::ZipArchive indexes by name
    // and may otherwise collapse repeated records.
    let mut listing = Vec::new();
    let limit = 4096;
    let mut child = Command::new("/usr/bin/unzip")
        .env_clear()
        .env("LC_ALL", "C")
        .args(["-Z", "-1"])
        .arg(asset)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("无法启动系统解压工具")?;
    let size = io::copy(
        &mut child.stdout.take().unwrap().take(limit + 1),
        &mut listing,
    );
    if !matches!(size, Ok(n) if n <= limit) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    ensure!(
        (1..=limit).contains(&size?) && status.success(),
        "更新包损坏或超过解压大小限制"
    );
    validate_listing(std::str::from_utf8(&listing)?)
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

fn unpack(asset: &Path, app: &Path, sha256: &str) -> Result<()> {
    // Extract the same bytes whose digest was verified, even if the archive
    // path changes between verification and extraction.
    let mut bytes = Vec::new();
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(asset)?
        .take(super::MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= super::MAX_BYTES && hex::encode(Sha256::digest(&bytes)) == sha256,
        "安装包 SHA-256 校验失败，已停止更新。"
    );
    check_listing(asset)?;
    let mut zip = zip::ZipArchive::new(io::Cursor::new(bytes))?;
    validate_listing(&zip.file_names().collect::<Vec<_>>().join("\n"))?;
    fs::create_dir(app)?;
    for (name, limit) in FILES {
        let path = app.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut file = File::options()
            .create_new(true)
            .write(true)
            .mode(if name == EXE { 0o755 } else { 0o644 })
            .open(path)?;
        let entry = zip.by_name(&format!("{APP}/{name}"))?;
        let size = entry.size();
        ensure!(
            entry.is_file()
                && (1..=limit).contains(&size)
                && io::copy(&mut entry.take(limit + 1), &mut file)? == size,
            "更新包损坏或超过解压大小限制"
        );
        file.sync_all()?;
    }
    Ok(())
}

// macOS identifies a certificate in a code requirement by its SHA-1
// fingerprint. The release archive itself is checked separately with SHA-256.
fn release_requirement() -> Result<String> {
    let leaf = RELEASE_LEAF.trim();
    ensure!(
        leaf.len() == 40
            && leaf
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        SIGNING_ERROR
    );
    Ok(format!(
        r#"identifier "{APP_ID}" and certificate leaf = H"{leaf}""#
    ))
}

fn check_designated_requirement(output: &[u8], requirement: &str) -> Result<()> {
    let expected = format!("designated => {requirement}");
    ensure!(
        std::str::from_utf8(output)?.lines().eq([expected.as_str()]),
        SIGNING_ERROR
    );
    Ok(())
}

fn verified_hash(app: &Path, strict: bool) -> Result<String> {
    let requirement = release_requirement()?;
    let mut check = Command::new("/usr/bin/codesign");
    check
        .args(["--verify", "--deep", "--all-architectures"])
        .arg(format!("-R={requirement}"));
    // The existing Finder icon gives the installed bundle a resource fork
    // that --strict rejects. Always apply strict validation before swapping.
    if strict {
        check.arg("--strict");
    }
    ensure!(check.arg(app).output()?.status.success(), SIGNING_ERROR);

    // Also require the embedded rule macOS will use on later launches.
    // A correctly signed binary can still declare a different rule.
    let info = Command::new("/usr/bin/codesign")
        .args(["--display", "--verbose=4", "-r-"])
        .arg(app)
        .output()?;
    ensure!(info.status.success(), "无法读取应用签名");
    check_designated_requirement(&info.stdout, &requirement)?;
    let hash = std::str::from_utf8(&info.stderr)?
        .lines()
        .find_map(|s| s.strip_prefix("CDHash="))
        .context("应用签名信息缺失")?;
    ensure!(
        hash.len() == 40 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
        "签名摘要异常"
    );
    Ok(hash.to_owned())
}

fn check_package(app: &Path, version: &str) -> Result<()> {
    let info = Command::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()?;
    ensure!(info.status.success(), "无法读取更新包的 Info.plist");
    let plist: serde_json::Value = serde_json::from_slice(&info.stdout)?;
    for (key, value) in [
        ("CFBundleIdentifier", APP_ID),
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
    check_architecture(&header)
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
    verified_hash(&app, false)?;
    Ok(app.metadata()?.uid() == 0)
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

pub(super) fn install(asset: &Path, version: &str, sha256: &str) -> Result<()> {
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
    let old_hash = verified_hash(&app, false)?;
    let candidate = work.join(APP);
    unpack(asset, &candidate, sha256)?;
    let new_hash = verified_hash(&candidate, true)?;
    check_package(&candidate, version)?;
    super::verify_version(&candidate.join(EXE), version)?;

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
        write!(channel, "{name}\n{old_hash}\n{new_hash}")?;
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

enum Launch {
    Running,
    // A pending Launch Services request cannot be cancelled. Swapping the
    // executable again could put a live process on the wrong Contents.
    Unconfirmed,
}

fn launch(app: &Path) -> Result<Launch> {
    use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
    use objc2_foundation::{NSError, NSURL};
    use std::sync::mpsc;

    // The helper is still executing the old image after the swap. Have
    // Launch Services start an independent app at this exact bundle URL.
    let (tx, rx) = mpsc::channel();
    objc2::rc::autoreleasepool(|_| -> Result<()> {
        let url = NSURL::from_directory_path(app).context("无法定位更新后的应用")?;
        let config = NSWorkspaceOpenConfiguration::configuration();
        config.setCreatesNewApplicationInstance(true);
        config.setPromptsUserIfNeeded(false);
        let done =
            block2::RcBlock::new(move |running: *mut NSRunningApplication, _: *mut NSError| {
                // SAFETY: AppKit keeps the nullable result alive during this callback.
                let pid = unsafe { running.as_ref() }.map(|app| app.processIdentifier());
                let _ = tx.send(pid);
            });
        NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(
            &url,
            &config,
            Some(&done),
        );
        Ok(())
    })?;
    // AppKit delivers completion on a concurrent queue, even in this
    // short-lived helper without an application event loop.
    let Ok(result) = rx.recv_timeout(TIMEOUT) else {
        return Ok(Launch::Unconfirmed);
    };
    let pid = result.context("无法重新启动 Xoop")?;
    ensure!(
        pid > 0 && pid != std::process::id() as libc::pid_t,
        "启动进程无效"
    );
    let expected = app.join(EXE);
    for _ in 0..30 {
        sleep(Duration::from_millis(100));
        match executable_path(pid) {
            Ok(path) if path == expected => {}
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {
                anyhow::bail!("Xoop 启动后意外退出")
            }
            _ => return Ok(Launch::Unconfirmed),
        }
    }
    Ok(Launch::Running)
}

fn replace(app: &Path, work: &Path, old_hash: &str, new_hash: &str, work_ino: u64) -> Result<()> {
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
                && verified_hash(&staged, true)? == new_hash
                && verified_hash(app, false)? == old_hash,
            "待安装文件已变化"
        );
        swap(app, &staged)
    })();
    if update.is_ok() {
        let restarted = (|| -> Result<Launch> {
            ensure!(verified_hash(app, false)? == new_hash, "安装后的签名不匹配");
            launch(app)
        })();
        match restarted {
            Ok(Launch::Running) => return cleanup(),
            Ok(Launch::Unconfirmed) => {
                anyhow::bail!("无法确认新版启动状态，旧版本保留在更新目录中")
            }
            Err(_) => {}
        }
        // Keep the previous Contents intact in the staging area if recovery
        // itself fails. Never delete the only usable copy.
        swap(app, &staged).context("回滚失败，旧版本保留在更新目录中")?;
    }
    ensure!(verified_hash(app, false)? == old_hash, "安装后的签名不匹配");
    ensure!(
        matches!(launch(app)?, Launch::Running),
        "无法确认旧版本启动状态"
    );
    cleanup()?;
    update?;
    anyhow::bail!("新版本未正常启动，已回滚")
}

fn executable_path(pid: libc::pid_t) -> io::Result<PathBuf> {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: The buffer is writable up to PROC_PIDPATHINFO_MAXSIZE.
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if length <= 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(
        &path[..length as usize],
    )))
}

pub(crate) fn installer_helper() -> Result<bool> {
    if std::env::args_os().nth(1).as_deref() != Some(HELPER.as_ref()) {
        return Ok(false);
    }
    let app = installed()?;
    let parent = unsafe { libc::getppid() };
    let executable = executable_path(parent).context("仅允许同一 Xoop 实例发起更新")?;
    ensure!(executable == app.join(EXE), "仅允许同一 Xoop 实例发起更新");
    let mut channel = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    channel.set_read_timeout(Some(TIMEOUT))?;
    let mut request = String::new();
    (&mut channel).take(512).read_to_string(&mut request)?;
    let (name, hashes) = request.split_once('\n').context("安装助手握手数据无效")?;
    let (old_hash, new_hash) = hashes.split_once('\n').context("安装助手握手数据无效")?;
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
    replace(&app, &work, old_hash, new_hash, work_ino)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_checks_the_actual_executable_and_detects_exit() -> Result<()> {
        assert_eq!(
            executable_path(std::process::id() as libc::pid_t)?,
            std::env::current_exe()?.canonicalize()?
        );
        let mut child = Command::new("/usr/bin/true").spawn()?;
        let pid = child.id() as libc::pid_t;
        child.wait()?;
        assert_eq!(
            executable_path(pid).unwrap_err().raw_os_error(),
            Some(libc::ESRCH)
        );
        Ok(())
    }

    #[test]
    fn requires_exact_release_identity() -> Result<()> {
        let requirement = release_requirement()?;
        let line = format!("designated => {requirement}\n");
        check_designated_requirement(line.as_bytes(), &requirement)?;
        for invalid in [
            format!("designated => identifier \"{APP_ID}\""),
            line.replace(APP_ID, "another.app"),
            line.replace(RELEASE_LEAF.trim(), "wrong"),
            format!("# {line}"),
            format!("{line}designated => true"),
            format!("{} or true", line.trim_end()),
        ] {
            assert!(check_designated_requirement(invalid.as_bytes(), &requirement).is_err());
        }
        Ok(())
    }

    #[test]
    fn zip_must_still_match_the_release_before_staging() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let archive = dir.path().join(asset_name()?);
        let app = dir.path().join(APP);
        let mut zip = zip::ZipWriter::new(File::create(&archive)?);
        for (name, _) in FILES {
            zip.start_file(
                format!("{APP}/{name}"),
                zip::write::SimpleFileOptions::default(),
            )?;
            zip.write_all(name.as_bytes())?;
        }
        zip.finish()?;
        assert!(unpack(&archive, &app, &"0".repeat(64)).is_err());
        assert!(!app.exists());
        let digest = hex::encode(Sha256::digest(fs::read(&archive)?));
        unpack(&archive, &app, &digest)?;
        for (name, _) in FILES {
            assert_eq!(fs::read_to_string(app.join(name))?, name);
        }
        Ok(())
    }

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
