use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::{Command, Stdio},
};

fn check_elf(mut file: impl Read) -> Result<()> {
    let mut header = [0; 20];
    file.read_exact(&mut header).context("ELF 文件头不完整")?;
    let (class, machine) = match std::env::consts::ARCH {
        "x86" => (1, 3),
        "x86_64" => (2, 62),
        "aarch64" => (2, 183),
        _ => anyhow::bail!("不支持当前 Linux 架构的自动更新"),
    };
    ensure!(
        &header[..4] == b"\x7fELF"
            && header[4..7] == [class, 1, 1]
            && matches!(u16::from_le_bytes([header[16], header[17]]), 2 | 3)
            && u16::from_le_bytes([header[18], header[19]]) == machine,
        "更新包不是适用于当前处理器的 Linux 程序"
    );
    Ok(())
}

// The shell receives positional parameters, never interpolated shell source.
// Wait for the old IPC listener and passive keyboard grabs to go away. mv -T
// on the same filesystem replaces the executable with a single rename.
const INSTALL: &str = r#"
owner=$1
target=$2
candidate=$3
backup=$4
stage=$5
expected=$6
cleanup() {
    /bin/rm -f -- "$candidate" "$backup"
    /bin/rmdir -- "$stage"
}

remaining=300
while kill -0 "$owner" 2>/dev/null; do
    # A parent process may leave an exited Xoop unreaped.
    if read -r stat < "/proc/$owner/stat"; then
        case "${stat##*) }" in 'Z '*) break;; esac
    fi
    if [ "$remaining" -eq 0 ]; then cleanup; exit 1; fi
    remaining=$((remaining - 1))
    /bin/sleep 0.1
done

# If another updater won the race, do not overwrite or launch it again.
if [ ! "$target" -ef "$backup" ]; then cleanup; exit 1; fi
if [ ! -f "$candidate" ] || [ -L "$candidate" ] ||
   [ "$(/usr/bin/sha256sum < "$candidate")" != "$expected  -" ] ||
   ! /bin/mv -fT -- "$candidate" "$target"; then
    cleanup
    exec "$target"
fi

"$target" &
child=$!
/bin/sleep 3
if kill -0 "$child" 2>/dev/null || wait "$child"; then
    cleanup
    exit 0
fi
# Keep the backup for manual recovery if restoration itself fails.
/bin/mv -fT -- "$backup" "$target" || exit 1
cleanup
exec "$target"
"#;

pub(super) fn install(asset: &Path, version: &str, sha256: &str) -> Result<()> {
    let target = std::env::current_exe()?;
    let asset = std::path::absolute(asset)?;
    let stage = asset.parent().context("缺少更新暂存目录")?;
    let parent = target.parent().context("缺少程序目录")?;
    let dir = fs::symlink_metadata(stage)?;
    let old = fs::symlink_metadata(&target)?;
    let running = fs::metadata("/proc/self/exe")?;
    let new = fs::symlink_metadata(&asset)?;
    ensure!(
        dir.is_dir()
            && stage.parent() == Some(parent)
            && old.is_file()
            && new.is_file()
            && new.nlink() == 1
            && (old.dev(), old.ino()) == (running.dev(), running.ino())
            && old.ino() != new.ino()
            && old.dev() == new.dev(),
        "程序已被替换，或更新文件不在独立的同盘目录中"
    );
    fs::set_permissions(stage, fs::Permissions::from_mode(0o700))?;
    for tool in [
        "/bin/mv",
        "/bin/rm",
        "/bin/rmdir",
        "/bin/sleep",
        "/usr/bin/sha256sum",
    ] {
        ensure!(
            Path::new(tool).is_file(),
            crate::i18n::tr("更新需要系统工具 {tool}").replace("{tool}", tool)
        );
    }
    let file = File::open(&asset)?;
    super::release::verify_file(&file, sha256)?;
    check_elf(&file)?;
    // Preserve ordinary permissions without copying setuid or setgid bits.
    file.set_permissions(fs::Permissions::from_mode(old.mode() & 0o777))?;
    file.sync_all()?;
    super::verify_version(&asset, version)?;

    let backup = stage.join("xoop.previous");
    fs::hard_link(&target, &backup).context("无法创建原程序备份")?;
    File::open(stage)?.sync_all()?;
    let _helper = Command::new("/bin/sh")
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .args(["-c", INSTALL, "xoop-update"])
        .arg(std::process::id().to_string())
        .arg(&target)
        .arg(&asset)
        .arg(&backup)
        .arg(stage)
        .arg(sha256)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("无法启动更新辅助进程")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_elf_machine_class_and_type_without_executing_downloads() {
        let mut header = [0; 20];
        header[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        header[16] = 3;
        header[18] = match std::env::consts::ARCH {
            "x86" => {
                header[4] = 1;
                3
            }
            "aarch64" => 183,
            _ => 62,
        };
        assert!(check_elf(&header[..]).is_ok());
        assert!(check_elf(&header[..19]).is_err());
        let mut wrong_width = header;
        wrong_width[4] = 3 - header[4];
        assert!(check_elf(&wrong_width[..]).is_err());
        for offset in [0, 4, 5, 16, 18] {
            let mut invalid = header;
            invalid[offset] = 0;
            assert!(check_elf(&invalid[..]).is_err());
        }
    }
}
