use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

pub(super) fn login_item(exe: &Path, change: Option<bool>) -> Result<bool> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|dir| dir.join(".config")))
        .filter(|path| path.is_absolute())
        .context("找不到用户配置目录")?;
    register(&config.join("autostart"), exe, change)
}

fn desktop_entry(exe: &Path) -> Result<String> {
    let path = exe.to_str().context("登录启动需要 UTF-8 程序路径")?;
    ensure!(
        !path.contains('=') && !path.chars().any(char::is_control),
        "登录启动不支持路径中的等号或控制字符"
    );
    // The desktop parser unescapes the value before parsing the quoted
    // Exec argument, then expands field codes. No shell is involved.
    let mut quoted = String::new();
    for ch in path.chars() {
        match ch {
            '"' | '$' | '\\' | '`' => quoted.push('\\'),
            '%' => quoted.push('%'),
            _ => {}
        }
        quoted.push(ch);
    }
    let path = quoted.replace('\\', "\\\\");
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Xoop\nExec=\"{path}\" --login\nTerminal=false\n"
    ))
}

fn register(dir: &Path, exe: &Path, change: Option<bool>) -> Result<bool> {
    let entry = dir.join("app.xoop.gpui.desktop");
    let expected = desktop_entry(exe)?;
    let existing = match fs::symlink_metadata(&entry) {
        Ok(meta) if meta.is_file() && meta.len() == expected.len() as u64 => {
            Some(fs::read(&entry).context("无法读取 Xoop 启动项")?)
        }
        Ok(_) => Some(Vec::new()), // A symlink or a different desktop entry.
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e).context("无法检查 Xoop 启动项"),
    };
    super::update(existing.as_deref(), expected.as_bytes(), change, |enable| {
        if enable {
            fs::create_dir_all(dir).context("无法创建用户启动目录")?;
            let mut file = tempfile::NamedTempFile::new_in(dir).context("无法创建 Xoop 启动项")?;
            file.write_all(expected.as_bytes())
                .context("无法写入 Xoop 启动项")?;
            file.persist_noclobber(&entry)
                .context("无法保存 Xoop 启动项")?;
        } else {
            fs::remove_file(&entry).context("无法移除 Xoop 启动项")?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_quotes_exec_and_escapes_field_codes() {
        let text = desktop_entry(Path::new(r#"/测试 100%/"$HOME"\Xoop"#)).unwrap();
        assert!(
            text.lines()
                .any(|line| line == r#"Exec="/测试 100%%/\\"\\$HOME\\"\\\\Xoop" --login"#)
        );
        assert!(desktop_entry(Path::new("/bad\nExec=another")).is_err());
    }

    #[test]
    fn toggle_only_changes_the_matching_entry() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("autostart");
        let exe = Path::new("/my copy/Xoop");
        assert!(!register(&dir, exe, None)?);
        assert!(!dir.exists());
        assert!(register(&dir, exe, Some(true))?);
        assert!(register(&dir, exe, None)?);
        assert!(register(&dir, Path::new("/other/Xoop"), Some(true)).is_err());
        assert!(!register(&dir, exe, Some(false))?);
        assert!(!register(&dir, exe, None)?);
        Ok(())
    }
}
