//! CPUI rack, with a bounded queue for asynchronous card preparation.
mod art;
mod entries;
mod prepare;
mod pump;
mod surface;
use pump::{Mailbox, Work};
pub(in crate::desktop) use surface::cover;
pub(super) use surface::surface_open;

use super::{
    ToolsConfig,
    history::{self, Content},
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

fn plain(path: &Path) -> io::Result<Option<fs::Metadata>> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    #[cfg(windows)]
    let link = std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0;
    #[cfg(not(windows))]
    let link = meta.is_symlink();
    if link {
        return Err(io::Error::other("rack path is a link"));
    }
    Ok(Some(meta))
}

fn rack_name(p: &Path) -> bool {
    p.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.ends_with("-Rack") && s.len() > 5)
        && p.parent().is_some_and(|base| base.ends_with(".loop-data"))
}

// Only adopt a self-contained rack with recognized settings. Never move
// another application's directory based on a similar name alone.
fn legacy_rack(dir: &Path) -> io::Result<bool> {
    if !rack_name(dir) || !plain(dir)?.is_some_and(|m| m.is_dir()) {
        return Ok(false);
    }
    let mut matched = false;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if !path.ends_with("data") && !path.ends_with("cards") {
            return Ok(false);
        }
    }
    for sub in ["cards", "data"] {
        let folder = dir.join(sub);
        if !plain(&folder)?.is_some_and(|m| m.is_dir()) {
            return Ok(false);
        }
        for entry in fs::read_dir(folder)? {
            let file = entry?.path();
            if !plain(&file)?.is_some_and(|m| m.is_file()) {
                return Ok(false);
            }
            if sub == "cards" {
                if !cache_file(&file) {
                    return Ok(false);
                }
                continue;
            }
            let name = file.file_name().and_then(|name| name.to_str());
            if !matches!(name, Some("state.json" | "rack_items.json" | "rack.json")) {
                return Ok(false);
            }
            let bytes = fs::read(&file)?;
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(
                bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
            ) else {
                return Ok(false);
            };
            let known = match name {
                Some("state.json") => {
                    value["records"].is_array()
                        && (value["local"]["rack.items"]["items"].is_array()
                            || value["local"]["rack.notes"]["notes"].is_array())
                }
                Some("rack_items.json") => value["items"].is_array(),
                Some("rack.json") => value["notes"].is_array(),
                _ => false,
            };
            if !known {
                return Ok(false);
            }
            matched = true;
        }
    }
    Ok(matched)
}

fn cache_file(path: &Path) -> bool {
    path.extension().is_some_and(|s| s == "png")
        && path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

// The destination may appear between discovery and rename. Never replace it.
fn move_rack(old: &Path, new: &Path) -> io::Result<()> {
    #[cfg(unix)]
    let result = {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let old = CString::new(old.as_os_str().as_bytes())?;
        let new = CString::new(new.as_os_str().as_bytes())?;
        #[cfg(target_os = "linux")]
        unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                old.as_ptr(),
                libc::AT_FDCWD,
                new.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        }
        #[cfg(target_os = "macos")]
        unsafe {
            libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_EXCL)
        }
    };
    #[cfg(windows)]
    let result = {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileW;
        let old: Vec<_> = old.as_os_str().encode_wide().chain([0]).collect();
        let new: Vec<_> = new.as_os_str().encode_wide().chain([0]).collect();
        (unsafe { MoveFileW(old.as_ptr(), new.as_ptr()) }) == 0
    };
    #[cfg(unix)]
    let result = result != 0;
    if result {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn rack_dir(base: &Path, migrate: bool) -> io::Result<PathBuf> {
    if !base.ends_with(".loop-data") {
        return Err(io::Error::other("invalid profile directory"));
    }
    let new = base.join("Xoop-Rack");
    if plain(base)?.is_none() {
        return Ok(new);
    }
    if plain(&new)?.is_some() {
        for sub in [
            "cards",
            "data",
            "data/state.json",
            "data/rack_items.json",
            "data/rack.json",
        ] {
            plain(&new.join(sub))?;
        }
        return Ok(new);
    }
    let mut candidate = None;
    for entry in fs::read_dir(base)? {
        let path = entry?.path();
        if legacy_rack(&path).unwrap_or(false) {
            if candidate.is_some() {
                return Err(io::Error::other("ambiguous rack directories"));
            }
            candidate = Some(path);
        }
    }
    if let Some(old) = candidate {
        if !migrate {
            return Ok(old);
        }
        move_rack(&old, &new)?;
    }
    Ok(new)
}

pub(super) fn directory(migrate: bool) -> anyhow::Result<PathBuf> {
    let path = crate::config::Config::path()?;
    let base = path
        .parent()
        .ok_or_else(|| io::Error::other("missing profile directory"))?;
    Ok(rack_dir(base, migrate)?)
}

#[cfg(test)]
mod directory_tests {
    use super::*;

    fn fixture(base: &Path, name: &str) -> PathBuf {
        let path = base.join(name);
        fs::create_dir_all(path.join("data")).unwrap();
        fs::create_dir(path.join("cards")).unwrap();
        fs::write(
            path.join("data/state.json"),
            br#"{"records":[],"local":{"rack.items":{"items":[]}}}"#,
        )
        .unwrap();
        path
    }

    #[test]
    fn read_only_lookup_and_single_migration_keep_card_data() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join(".loop-data");
        let old = fixture(&base, "Previous-Rack");
        let image = format!("cards/{}.png", "a".repeat(64));
        fs::write(old.join(&image), b"pixels").unwrap();
        assert_eq!(rack_dir(&base, false).unwrap(), old);
        assert!(old.is_dir());
        let new = rack_dir(&base, true).unwrap();
        assert_eq!(new, base.join("Xoop-Rack"));
        assert_eq!(fs::read(new.join(image)).unwrap(), b"pixels");
        assert_eq!(rack_dir(&base, true).unwrap(), new);
    }

    #[test]
    fn unrelated_ambiguous_and_existing_directories_are_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join(".loop-data");
        let other = fixture(&base, "Other-Rack");
        fs::write(other.join("unrelated"), b"mine").unwrap();
        assert_eq!(rack_dir(&base, true).unwrap(), base.join("Xoop-Rack"));
        let first = fixture(&base, "One-Rack");
        let second = fixture(&base, "Two-Rack");
        assert!(rack_dir(&base, true).is_err());
        let new = base.join("Xoop-Rack");
        fs::create_dir(&new).unwrap();
        assert!(move_rack(&first, &new).is_err());
        assert_eq!(rack_dir(&base, true).unwrap(), new);
        assert!(first.is_dir() && second.is_dir() && other.is_dir());
        assert!(!new.join("data").exists());
    }

    #[cfg(unix)]
    #[test]
    fn links_cannot_be_adopted_or_used_as_a_destination() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join(".loop-data");
        let old = fixture(&base, "Previous-Rack");
        symlink(tmp.path(), old.join("cards/link")).unwrap();
        assert!(legacy_rack(&old).is_err());
        assert_eq!(rack_dir(&base, true).unwrap(), base.join("Xoop-Rack"));
        assert!(old.join("cards/link").is_symlink());
        assert!(!base.join("Xoop-Rack").exists());
        symlink(&old, base.join("Xoop-Rack")).unwrap();
        assert!(rack_dir(&base, true).is_err());
        assert!(old.is_dir());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct RackConfig {
    pub enabled: bool,
    pub auto_capture: bool,
    pub quick_pin: bool,
    pub hide_envelope: bool,
    pub hide_basket: bool,
    pub theme: i32,
    pub display_mode: i32,
    pub size: i32,
    pub display_screen: i32,
    pub max_mode: i32,
}
impl Default for RackConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_capture: true,
            quick_pin: false,
            hide_envelope: false,
            hide_basket: false,
            theme: 0,
            display_mode: 0,
            size: 1,
            display_screen: -1,
            max_mode: 0,
        }
    }
}

pub(super) enum Event {
    Settings,
    History((i32, i32)),
    Clipboard((i32, i32)),
    Edit(PathBuf),
    Pin(Content, Option<(i32, i32)>),
    PinAck(Content, Option<(i32, i32)>, i32),
    HangFailed,
}
thread_local! {
    static CLIENT: RefCell<Option<(RackConfig, Arc<Mailbox>)>> = const { RefCell::new(None) };
}

fn client<T: Default>(f: impl FnOnce(&RackConfig, &Mailbox) -> T) -> T {
    CLIENT.with_borrow(|slot| {
        slot.as_ref()
            .map(|(cfg, pipe)| f(cfg, pipe))
            .unwrap_or_default()
    })
}

pub(super) fn events() -> Vec<Event> {
    client(|_, pipe| pipe.take_events())
}

#[derive(Default)]
pub(super) struct Rack {
    surface: Option<surface::Shelf>,
    previewing: bool,
    failed: bool,
}

impl Rack {
    pub fn pin_confirmed(&mut self, id: i32) {
        if let Some(s) = &mut self.surface {
            s.pin_confirmed(id);
        }
    }
    pub fn counts(&mut self, counts: (usize, usize)) {
        if let Some(s) = &mut self.surface {
            s.counts = counts;
        }
    }

    pub fn preview(&mut self, pinned: bool) {
        self.previewing = pinned;
        if let Some(s) = &mut self.surface {
            s.preview = pinned;
        }
    }

    pub fn suspend(&mut self, suspended: bool) {
        if let Some(s) = &mut self.surface {
            s.suspended = suspended;
        }
    }

    pub fn sync(&mut self, app: &mut cpui::AppControl<'_>) -> bool {
        surface::sync(self.surface.as_mut(), app)
    }

    pub fn ui(&mut self, ui: &mut cpui::Ui<'_>, envelope_editing: bool) -> bool {
        surface::ui(self.surface.as_mut(), ui, envelope_editing)
    }

    pub fn update(&mut self, cfg: ToolsConfig, wake: cpui::Waker, retry: bool) {
        if !cfg.capture_enabled || !cfg.rack.enabled {
            self.stop();
            return;
        }
        let config = cfg.rack;
        if self.surface.is_none() && (!self.failed || retry) {
            match surface::Shelf::new(config, wake) {
                Ok(shelf) => {
                    CLIENT.set(Some((config, shelf.pipe.clone())));
                    self.surface = Some(shelf);
                    self.failed = false;
                }
                Err(error) => {
                    eprintln!("Xoop rack · {error:#}");
                    self.failed = true;
                }
            }
        }
        if let Some(s) = &mut self.surface {
            s.preview = self.previewing;
            s.configure(config, cfg.clipboard.hover);
            CLIENT.with_borrow_mut(|entry| {
                if let Some((before, _)) = entry {
                    *before = config;
                }
            });
        }
    }

    pub fn toggle(&self) {
        client(|_, pipe| pipe.send(Work::Toggle));
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn stop(&mut self) {
        if self.surface.is_some() {
            let _ = CLIENT.try_with(|slot| slot.take());
            self.surface = None;
        }
        self.failed = false;
    }
}

impl Drop for Rack {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) fn enabled() -> bool {
    client(|_, pipe| pipe.ready.load(Ordering::Acquire))
}

pub(super) fn capture(image: &cpui::Bitmap, rect: Option<[i32; 4]>) {
    client(|cfg, pipe| {
        if cfg.auto_capture && !pipe.send(Work::Capture(image.clone(), rect)) {
            pipe.emit(Event::HangFailed);
        }
    })
}

pub(super) fn recording(path: &Path) {
    client(|cfg, pipe| {
        if cfg.auto_capture && !pipe.send(Work::Recording(path.into())) {
            pipe.emit(Event::HangFailed);
        }
    })
}

pub(super) fn hang(content: &Content) -> bool {
    send_hang(content, false)
}

pub(super) fn quick_pin(content: &Content) -> bool {
    send_hang(content, true)
}

fn send_hang(content: &Content, fallback: bool) -> bool {
    client(|_, pipe| {
        pipe.ready.load(Ordering::Acquire)
            && content.bytes() <= 256 << 20
            && pipe.send(Work::Hang(content.clone(), fallback))
    })
}

#[test]
fn old_backend_choice_is_ignored_without_losing_rack_preferences() {
    let settings: RackConfig = serde_json::from_str(
        r#"{"enabled":true,"legacy":true,"theme":3,"hide_basket":true,"display_screen":2}"#,
    )
    .unwrap();
    assert!(settings.enabled && settings.hide_basket);
    assert_eq!((settings.theme, settings.display_screen), (3, 2));
    let json = serde_json::to_value(settings).unwrap();
    assert!(json.get("legacy").is_none());
    assert_eq!(
        serde_json::from_value::<RackConfig>(json).unwrap(),
        settings
    );
}
