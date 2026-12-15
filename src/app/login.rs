//! Portable builds register the exact binary that the user opted into.
use anyhow::{Context, Result, ensure};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

pub(super) fn login_item(change: Option<bool>) -> Result<bool> {
    let exe = std::env::current_exe().context("无法定位 Xoop 可执行文件")?;
    ensure!(exe.is_absolute(), "无法确定 Xoop 的绝对路径");
    #[cfg(target_os = "windows")]
    {
        windows::login_item(&exe, change)
    }
    #[cfg(target_os = "linux")]
    linux::login_item(&exe, change)
}

// Never change an entry belonging to another copy, even if a stale profile
// says that this copy starts at login.
fn update<T: Eq + ?Sized>(
    existing: Option<&T>,
    expected: &T,
    change: Option<bool>,
    apply: impl FnOnce(bool) -> Result<()>,
) -> Result<bool> {
    let enabled = existing == Some(expected);
    if let Some(value) = change
        && value != enabled
    {
        ensure!(
            enabled || existing.is_none(),
            "已存在其他 Xoop 启动项，请先在原位置关闭或手动移除"
        );
        apply(value)?;
        return Ok(value);
    }
    Ok(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_and_unrelated_entries_are_read_only() {
        let never = |_| panic!("unexpected write");
        assert!(update(Some("ours"), "ours", None, never).unwrap());
        assert!(!update(None, "ours", None, never).unwrap());
        assert!(!update(Some("other"), "ours", Some(false), never).unwrap());
        assert!(update(Some("other"), "ours", Some(true), never).is_err());
    }

    #[test]
    fn only_explicit_changes_write_the_registration() -> Result<()> {
        let mut calls = Vec::new();
        let mut apply = |enable| {
            calls.push(enable);
            Ok(())
        };
        assert!(update(None, "ours", Some(true), &mut apply)?);
        assert!(update(Some("ours"), "ours", Some(true), &mut apply)?);
        assert!(!update(Some("ours"), "ours", Some(false), &mut apply)?);
        assert_eq!(calls, [true, false]);
        Ok(())
    }
}
