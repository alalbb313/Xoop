//! Finder can launch the copy on the disk image before it has been installed.
//! Handle this before reading a profile or starting any IPC and global hooks.
use crate::i18n::{self, Language, tr};
use std::{
    ffi::{CStr, CString, OsStr},
    mem::MaybeUninit,
    os::unix::ffi::OsStrExt,
    path::Path,
};

fn installer_copy(
    exe: &Path,
    mount: &Path,
    flags: u32,
    has_marker: impl FnOnce(&Path) -> bool,
) -> bool {
    flags & libc::MNT_RDONLY as u32 != 0
        && exe == mount.join("Xoop.app/Contents/MacOS/Xoop")
        && has_marker(&mount.join(".xoop-dmg"))
}

fn on_installer_image(exe: &Path) -> bool {
    let Ok(path) = CString::new(exe.as_os_str().as_bytes()) else {
        return false;
    };
    let mut volume = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: path is NUL-terminated and statfs initializes volume on success.
    if unsafe { libc::statfs(path.as_ptr(), volume.as_mut_ptr()) } != 0 {
        return false;
    }
    let volume = unsafe { volume.assume_init() };
    let name = volume.f_mntonname.map(|b| b as u8);
    let Ok(name) = CStr::from_bytes_until_nul(&name) else {
        return false;
    };
    let mount = Path::new(OsStr::from_bytes(name.to_bytes()));
    installer_copy(exe, mount, volume.f_flags, |marker| {
        marker.symlink_metadata().is_ok_and(|m| m.is_file())
    })
}

pub(crate) fn prompt_if_installer() -> bool {
    if !std::env::current_exe().is_ok_and(|exe| on_installer_image(&exe)) {
        return false;
    }
    i18n::apply(Language::System);
    objc2::rc::autoreleasepool(|_| {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return;
        };
        // CPUI has not started yet. Initialize AppKit just for the modal alert.
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        super::status::present(tr(
            "请将 Xoop 拖入「应用程序」文件夹，然后从那里打开 Xoop。",
        ));
    });
    true
}

#[test]
fn only_the_marked_read_only_installer_at_the_volume_root_is_intercepted() {
    let mount = Path::new("/Volumes/Xoop 1");
    let exe = mount.join("Xoop.app/Contents/MacOS/Xoop");
    let ro = libc::MNT_RDONLY as u32;
    assert!(installer_copy(&exe, mount, ro, |p| p == mount.join(".xoop-dmg")));
    assert!(!installer_copy(&exe, mount, 0, |_| true));
    assert!(!installer_copy(&exe, mount, ro, |_| false));
    for path in [
        "/Applications/Xoop.app/Contents/MacOS/Xoop",
        "/Volumes/Xoop 1/Tools/Xoop.app/Contents/MacOS/Xoop",
        "/Volumes/Xoop 1/Other.app/Contents/MacOS/Xoop",
    ] {
        assert!(!installer_copy(Path::new(path), mount, ro, |_| true));
    }
}
