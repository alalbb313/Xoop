use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ},
    System::Threading::CREATE_NO_WINDOW,
};

fn check_pe(mut file: impl Read + Seek) -> Result<()> {
    let mut dos = [0; 64];
    file.read_exact(&mut dos)
        .context("Windows 程序文件头不完整")?;
    let offset = u32::from_le_bytes(dos[60..].try_into().unwrap());
    ensure!(&dos[..2] == b"MZ" && offset >= 64, "无效的 Windows 程序");
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut pe = [0; 26];
    file.read_exact(&mut pe).context("PE 文件头不完整")?;
    let (machine, magic) = match std::env::consts::ARCH {
        "x86" => (0x014c, 0x10b),
        "x86_64" => (0x8664, 0x20b),
        "aarch64" => (0xaa64, 0x20b),
        _ => bail!("不支持当前 Windows 架构的自动更新"),
    };
    ensure!(
        &pe[..4] == b"PE\0\0"
            && u16::from_le_bytes([pe[4], pe[5]]) == machine
            && u16::from_le_bytes([pe[22], pe[23]]) & 0x2002 == 2 // executable, not DLL
            && u16::from_le_bytes([pe[24], pe[25]]) == magic,
        "更新包不是适用于当前处理器的 Windows 程序"
    );
    Ok(())
}

// Rust canonical paths use the extended prefix. Windows PowerShell uses
// .NET Framework, whose file APIs expect ordinary drive or UNC paths.
fn shell_path(path: &Path) -> Result<String> {
    let s = path.to_str().context("Windows 程序路径含有无效字符")?;
    let plain = if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        s.strip_prefix(r"\\?\").unwrap_or(s).to_owned()
    };
    ensure!(Path::new(&plain).is_absolute(), "无法定位 Windows 程序");
    Ok(plain)
}

// No paths or release strings are interpolated into this script. The marker
// confirms the helper has opened the exact process it needs to wait for.
const INSTALL: &str = r#"
$ErrorActionPreference = 'Stop'
$owner = [Diagnostics.Process]::GetProcessById([int]$env:XOOP_UPDATE_PID)
$null = $owner.Handle
$target = $env:XOOP_UPDATE_EXE
$source = $env:XOOP_UPDATE_SOURCE
$verified = $env:XOOP_UPDATE_SHA256
$stage = [IO.Path]::GetDirectoryName($source)
$ready = [IO.Path]::Combine($stage,'ready')
$backup = [IO.Path]::Combine($stage,'previous.exe')
$env:XOOP_UPDATE_PID = $env:XOOP_UPDATE_EXE = $env:XOOP_UPDATE_SOURCE = $env:XOOP_UPDATE_SHA256 = $null

function Retry($action) {
    for ($i=0; ; $i++) {
        try { & $action; return }
        catch {
            if ($i -ge 30) { throw }
            [Threading.Thread]::Sleep(200)
        }
    }
}

function Digest($path) {
    $stream = [IO.File]::OpenRead($path)
    $hash = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($hash.ComputeHash($stream)).Replace('-', '').ToLowerInvariant() }
    finally { $stream.Dispose(); $hash.Dispose() }
}

function Launch {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $target
    $info.UseShellExecute = $false
    $info.WorkingDirectory = [IO.Path]::GetDirectoryName($target)
    $app = [Diagnostics.Process]::Start($info)
    try {
        if ($app.WaitForExit(3000) -and $app.ExitCode -ne 0) { throw 'Xoop startup failed' }
    } finally { $app.Dispose() }
}

try {
    $original = Digest $target
    if ((Digest $source) -cne $verified) { throw 'Staged update digest mismatch' }
    [IO.File]::WriteAllText($ready,'ready')
    if (-not $owner.WaitForExit(30000)) { return }
    if ((Retry { Digest $target }) -cne $original) { return }
    try {
        if ((Digest $source) -cne $verified) { throw 'Staged update changed' }
        Retry { [IO.File]::Replace($source,$target,$backup) }
        if ((Digest $target) -cne $verified) { throw 'Installed update digest mismatch' }
        Launch
    } catch {
        if ([IO.File]::Exists($backup)) {
            Retry {
                if ([IO.File]::Exists($target)) { [IO.File]::Replace($backup,$target,$source) }
                else { [IO.File]::Move($backup,$target) }
            }
        }
        Launch
        return
    }
    Retry { [IO.File]::Delete($backup) }
} finally {
    $owner.Dispose()
    [IO.File]::Delete($ready)
    Retry { [IO.File]::Delete($source) }
    if (-not [IO.File]::Exists($backup)) { [IO.Directory]::Delete($stage) }
}
"#;

pub(super) fn install(asset: &Path, version: &str, sha256: &str) -> Result<()> {
    let target = std::env::current_exe()?.canonicalize()?;
    let stage = asset.parent().context("缺少更新暂存目录")?;
    let dir = fs::symlink_metadata(stage)?;
    let new = fs::symlink_metadata(asset)?;
    ensure!(
        dir.is_dir()
            && new.is_file()
            && (dir.file_attributes() | new.file_attributes()) & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && stage.parent() == target.parent()
            && !target.metadata()?.permissions().readonly(),
        "更新文件或程序目录不支持原位替换"
    );
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(asset)?;
    super::release::verify_file(&file, sha256)?;
    check_pe(&file)?;
    super::verify_version(asset, version)?;

    let ready = stage.join("ready");
    ensure!(
        !ready.try_exists()? && !stage.join("previous.exe").try_exists()?,
        "更新目录已被使用"
    );
    let root = std::env::var_os("SystemRoot").context("未找到 Windows 系统目录")?;
    let powershell = PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    ensure!(powershell.is_absolute(), "无效的 Windows 系统目录");
    let mut helper = Command::new(powershell)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            INSTALL,
        ])
        .env("XOOP_UPDATE_PID", std::process::id().to_string())
        .env("XOOP_UPDATE_EXE", shell_path(&target)?)
        .env("XOOP_UPDATE_SOURCE", shell_path(asset)?)
        .env("XOOP_UPDATE_SHA256", sha256)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("无法启动 Windows 更新辅助进程")?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if helper.try_wait()?.is_some() {
            bail!("Windows 更新辅助进程初始化失败");
        }
        if ready.is_file() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = helper.kill();
            let _ = helper.wait();
            bail!("等待 Windows 更新辅助进程超时");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn checks_pe_executable_machine_and_rejects_dlls() {
        let mut bytes = [0; 90];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 64;
        bytes[64..68].copy_from_slice(b"PE\0\0");
        let (machine, magic): (u16, u16) = match std::env::consts::ARCH {
            "aarch64" => (0xaa64, 0x20b),
            "x86" => (0x014c, 0x10b),
            _ => (0x8664, 0x20b),
        };
        bytes[68..70].copy_from_slice(&machine.to_le_bytes());
        bytes[86] = 2;
        bytes[88..].copy_from_slice(&magic.to_le_bytes());
        assert!(check_pe(Cursor::new(bytes)).is_ok());
        for offset in [0, 60, 64, 68, 86, 88, 89] {
            let mut invalid = bytes;
            invalid[offset] = 0;
            assert!(check_pe(Cursor::new(invalid)).is_err());
        }
        bytes[87] = 0x20;
        assert!(check_pe(Cursor::new(bytes)).is_err());
    }

    #[test]
    fn extended_paths_use_literal_drive_and_unc_names() {
        assert_eq!(
            shell_path(Path::new(r"\\?\C:\Xoop [a]&b.exe")).unwrap(),
            r"C:\Xoop [a]&b.exe"
        );
        assert_eq!(
            shell_path(Path::new(r"\\?\UNC\host\x\xoop.exe")).unwrap(),
            r"\\host\x\xoop.exe"
        );
    }
}
