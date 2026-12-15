//! Exercise the real binary. These commands do not connect to a display.
use std::process::{Command, Output};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xoop"))
        .arg("--standalone")
        .args(args)
        .output()
        .expect("Xoop failed to launch")
}

#[test]
fn action_ids_are_unique_and_listed() {
    let output = cli(&["list", "actions"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let ids: std::collections::BTreeSet<_> = text
        .lines()
        .map(|r| r.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(ids.len(), text.lines().count());
    assert!(ids.contains("left-half"));
    assert!(ids.contains("next-screen"));
    assert!(ids.contains("macos-center"));
}

#[test]
fn rejects_unknown_actions_and_options_before_window_capture() {
    for args in [
        &["run", "bogus"][..],
        &["run", "left-half", "--typo"],
        &["list", "bogus"],
    ] {
        assert!(!cli(args).status.success(), "{args:?}");
    }
}

#[test]
fn standalone_cli_never_stashes_a_window_without_a_restore_service() {
    let output = cli(&["run", "stash"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("常驻窗口历史"));
}

#[test]
fn product_name_version_and_legacy_urls() {
    let output = Command::new(env!("CARGO_BIN_EXE_xoop"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        concat!("Xoop ", env!("CARGO_PKG_VERSION"))
    );
    let current = cli(&["xoop://list/actions"]);
    let legacy = cli(&["loop://list/actions"]);
    assert!(current.status.success() && legacy.status.success());
    assert_eq!(current.stdout, legacy.stdout);
}

#[cfg(windows)]
#[test]
fn windows_exe_uses_gui_subsystem() {
    let exe = std::fs::read(env!("CARGO_BIN_EXE_xoop")).unwrap();
    let pe = u32::from_le_bytes(exe[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&exe[pe..pe + 4], b"PE\0\0");
    // Both PE32 and PE32+ store Subsystem at offset 68 of the optional header.
    let offset = pe + 4 + 20 + 68;
    let subsystem = u16::from_le_bytes(exe[offset..offset + 2].try_into().unwrap());
    assert_eq!(subsystem, 2, "Xoop must launch without a console window");
}

#[cfg(windows)]
#[test]
fn windows_updater_can_read_version_without_a_console() {
    use std::{os::windows::process::CommandExt, process::Stdio};
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    let output = Command::new(env!("CARGO_BIN_EXE_xoop"))
        .arg("--version")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        concat!("Xoop ", env!("CARGO_PKG_VERSION"))
    );
}
