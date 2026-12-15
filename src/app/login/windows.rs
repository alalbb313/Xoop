use anyhow::{Context, Result, ensure};
use std::{io, os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
use windows_sys::{
    Win32::{Foundation::*, System::Registry::*},
    core::{PCWSTR, w},
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("Xoop");
const MAX_COMMAND: usize = 260;

fn command(exe: &Path) -> Result<Vec<u16>> {
    let value: Vec<_> = "\""
        .encode_utf16()
        .chain(exe.as_os_str().encode_wide())
        .chain("\" --login\0".encode_utf16())
        .collect();
    ensure!(
        value.len() <= MAX_COMMAND + 1,
        "启动命令过长，请将 Xoop 放在较短的路径下"
    );
    Ok(value)
}

pub(super) fn login_item(exe: &Path, change: Option<bool>) -> Result<bool> {
    let expected = command(exe)?;
    let mut buffer = [0u16; MAX_COMMAND + 1];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: Run and name are static UTF-16 strings. RegGetValueW takes
    // the buffer size in bytes and returns the length including the NUL.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ | RRF_NOEXPAND,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let existing = match status {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => None,
        ERROR_SUCCESS => Some(&buffer[..bytes as usize / size_of::<u16>()]),
        code => {
            return Err(io::Error::from_raw_os_error(code as i32)).context("无法读取 Xoop 启动项");
        }
    };
    super::update(existing, expected.as_slice(), change, |enable| {
        // SAFETY: The quoted command is NUL-terminated and lives through
        // this call. Only the current user's Xoop value is changed.
        let code = unsafe {
            if enable {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN,
                    NAME,
                    REG_SZ,
                    expected.as_ptr().cast(),
                    size_of_val(expected.as_slice()) as u32,
                )
            } else {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME)
            }
        };
        if code != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(code as i32)).context("无法更改 Xoop 启动项");
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_uses_a_quoted_unicode_command_without_a_shell() {
        let cmd = command(Path::new(r"C:\程序 文件\Xoop & Test.exe")).unwrap();
        assert_eq!(
            String::from_utf16(&cmd).unwrap(),
            "\"C:\\程序 文件\\Xoop & Test.exe\" --login\0"
        );
        assert!(command(Path::new(&"a".repeat(MAX_COMMAND))).is_err());
    }
}
