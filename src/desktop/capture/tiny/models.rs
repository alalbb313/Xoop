//! Both PP-OCRv6 variants use the linked native runtime. Install only
//! verified weights and the matching dictionary, never code from the ZIP.
use crate::desktop::artifact::{locked, verify};
use anyhow::{Context, Result, ensure};
#[cfg(windows)]
use std::process::Stdio;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
};
use tempfile::NamedTempFile;

type Entry = (&'static str, u64, &'static str);
struct Package {
    preference: u8,
    cache: &'static str,
    prefix: &'static str,
    url: &'static str,
    bytes: u64,
    checksum: &'static str,
    files: [Entry; 4],
    error: &'static str,
}

const CLASSIFIER: Entry = (
    "cls.lwm",
    989_824,
    "d426c23f4758c9f21c5cbd0550ea9b90f1e7c0dd0289e1541e9754dee2e6ed61",
);

const TINY: Package = Package {
    preference: 2,
    cache: "ppocr-v6-tiny",
    prefix: "ppocrv6-tiny",
    url: "https://github.com/lxw112190/lw.PPOCR.C/releases/download/v1.3.0/lw.PPOCR.C-1.3.0-ppocrv6-tiny-runtime.zip",
    bytes: 7_243_339,
    checksum: "e2dcc235e6f593ae1e4597730fc81e1ff0d227edcc30c32ff5a93a7b961b1c9c",
    files: [
        (
            "det.lwm",
            1_770_448,
            "ba9164d371ac7003f90710c3106a344aeb906df2b0f1e7617fcf4608fa8cd66c",
        ),
        CLASSIFIER,
        (
            "rec.lwm",
            4_453_936,
            "59440146ae64068b70441f9c16b5878ccba21e75b41cb27220c8d9cc2d61e0ae",
        ),
        (
            "ppocr_keys.txt",
            27_153,
            "46e1b34ef45684cb46d75ac76d355341fe7f0a2c38d6ee02e63ae6b3878019fc",
        ),
    ],
    error: "PP-OCRv6 轻量模型下载或校验失败",
};

const STANDARD: Package = Package {
    preference: 3,
    // Preserve the installed Small model across the upgrade.
    cache: "ppocr-v6",
    prefix: "ppocrv6-small",
    url: "https://github.com/lxw112190/lw.PPOCR.C/releases/download/v1.3.0/lw.PPOCR.C-1.3.0-ppocrv6-small-runtime.zip",
    bytes: 32_083_699,
    checksum: "aa94ad214a9e9126005ea5b8449824b03ae6efb5e42a2ea2218c36f3ca67bd50",
    files: [
        (
            "det.lwm",
            9_870_240,
            "92a96c2c4f3316089b7486f8d2f809605f5a260ef71d1961106bb76a0537c9d0",
        ),
        CLASSIFIER,
        (
            "rec.lwm",
            21_146_696,
            "e104c4b41b11b252f030b2f44b6bf859682086728960a1f444581e942a9c2ddd",
        ),
        (
            "ppocr_keys.txt",
            74_944,
            "118d0f0714ad2a37668c23d6541f2c3feb65b8214041265b567f7fd5b3365d8e",
        ),
    ],
    error: "PP-OCRv6 标准模型下载或校验失败",
};

static DOWNLOADING: AtomicU8 = AtomicU8::new(0);

pub(in crate::desktop::capture) fn downloading(preference: u8) -> Option<&'static str> {
    match (preference, DOWNLOADING.load(Ordering::Relaxed)) {
        (0 | 2, 2) => Some("正在下载 PP-OCRv6 轻量模型…"),
        (3, 3) => Some("正在下载 PP-OCRv6 标准模型…"),
        _ => None,
    }
}

// Keep verified models read-only until the native loader has consumed them.
pub(in crate::desktop::capture) struct Verified {
    pub(super) dir: PathBuf,
    _held: Vec<File>,
}

impl Package {
    fn installed(&self, dir: &Path) -> Result<Verified> {
        let mut held = Vec::with_capacity(self.files.len());
        for (name, bytes, hash) in self.files {
            let path = dir.join(name);
            let file = locked(&path)?;
            held.push(verify(file, bytes, hash)?);
        }
        Ok(Verified {
            dir: dir.to_owned(),
            _held: held,
        })
    }

    fn install(&self, dir: &Path) -> Result<Verified> {
        struct Download;
        impl Drop for Download {
            fn drop(&mut self) {
                DOWNLOADING.store(0, Ordering::Relaxed);
            }
        }
        DOWNLOADING.store(self.preference, Ordering::Relaxed);
        let _busy = Download;
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        let temp = crate::desktop::runtime::download(dir, self.url, self.bytes)?;
        #[cfg(windows)]
        let temp = {
            let temp = tempfile::tempfile_in(dir)?;
            let status = crate::update::curl()
                .args(["--fail", "--max-time", "180", "--max-filesize"])
                .arg(self.bytes.to_string())
                .arg(self.url)
                .stdout(Stdio::from(temp.try_clone()?))
                .status()?;
            ensure!(status.success());
            temp
        };
        let model = self.unpack(temp, dir)?;
        crate::desktop::capture::ocr_assets_updated();
        Ok(model)
    }

    fn unpack(&self, archive: File, dir: &Path) -> Result<Verified> {
        let mut zip = zip::ZipArchive::new(verify(archive, self.bytes, self.checksum)?)?;
        let mut staged = Vec::new();
        for (name, bytes, hash) in self.files {
            let member = zip.by_name(&format!("{}/{name}", self.prefix))?;
            ensure!(member.size() == bytes);
            let mut out = NamedTempFile::new_in(dir)?;
            io::copy(&mut member.take(bytes + 1), out.as_file_mut())?;
            verify(out.reopen()?, bytes, hash)?;
            staged.push((out, dir.join(name)));
        }
        for (file, path) in staged {
            file.persist(path)?;
        }
        self.installed(dir)
    }
}

// A manual request may install its selected model. Clipboard indexing,
// automatic pin OCR and the system engine only read existing caches.
fn resolve(
    root: &Path,
    preference: u8,
    interactive: bool,
    install: impl FnOnce(&Package, &Path) -> Result<Verified>,
) -> Result<Option<Verified>> {
    let pack = if preference == 3 { &STANDARD } else { &TINY };
    let dir = root.join(pack.cache);
    if let Ok(model) = pack.installed(&dir) {
        return Ok(Some(model));
    }
    // Auto may already have a fully verified Standard installation. Reuse
    // that for foreground and passive recognition before fetching Tiny.
    if preference == 0
        && let Ok(model) = STANDARD.installed(&root.join(STANDARD.cache))
    {
        return Ok(Some(model));
    }
    if !interactive || !matches!(preference, 0 | 2 | 3) {
        // Small used to fall back to bundled Tiny for automatic requests.
        return Ok(if preference == 3 {
            TINY.installed(&root.join(TINY.cache)).ok()
        } else {
            None
        });
    }
    // Serialize installs only. Recheck after a concurrent request completes.
    static INSTALL: Mutex<()> = Mutex::new(());
    let _lock = INSTALL.lock().unwrap_or_else(|e| e.into_inner());
    pack.installed(&dir)
        .or_else(|_| install(pack, &dir))
        .map(Some)
        .context(pack.error)
}

pub(in crate::desktop::capture) fn acquire(
    preference: u8,
    interactive: bool,
) -> Result<Option<Verified>> {
    let root = crate::desktop::artifact::directory("ocr-models")?;
    resolve(&root, preference, interactive, Package::install)
}

#[cfg(test)]
pub(super) fn fixture() -> Verified {
    TINY.installed(&Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/windows/ppocr-tiny"))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn scratch() -> tempfile::TempDir {
        tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap()
    }

    #[test]
    fn passive_and_system_requests_never_install_a_package() {
        let root = scratch();
        for preference in 0..=4 {
            let model = resolve(root.path(), preference, false, |_, _| {
                panic!("passive download")
            })
            .unwrap();
            assert!(model.is_none());
        }
        for pref in [1, 4] {
            let system = resolve(root.path(), pref, true, |_, _| {
                panic!("unrequested PP-OCR download")
            })
            .unwrap();
            assert!(system.is_none());
        }
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn manual_downloads_keep_separate_caches_and_localized_errors() {
        let root = scratch();
        for (choice, id, cache) in [
            (0, 2, "ppocr-v6-tiny"),
            (2, 2, "ppocr-v6-tiny"),
            (3, 3, "ppocr-v6"),
        ] {
            let result = resolve(root.path(), choice, true, |pack, dir| {
                assert_eq!(pack.preference, id);
                assert_eq!(dir, root.path().join(cache));
                anyhow::bail!("offline")
            });
            assert_eq!(
                result.err().unwrap().to_string(),
                if id == 2 { TINY.error } else { STANDARD.error }
            );
        }
    }

    #[test]
    fn tiny_cache_is_reused_and_invalid_weights_are_not_loaded() {
        let root = scratch();
        let install = |pack: &Package, dir: &Path| {
            fs::create_dir_all(dir)?;
            let source = fixture();
            for (name, _, _) in pack.files {
                fs::copy(source.dir.join(name), dir.join(name))?;
            }
            pack.installed(dir)
        };
        let dir = root.path().join(TINY.cache);
        drop(resolve(root.path(), 0, true, install).unwrap().unwrap());
        for (pref, manual) in [(0, true), (2, true), (3, false), (1, false)] {
            let cached = resolve(root.path(), pref, manual, |_, _| {
                panic!("redundant download")
            })
            .unwrap()
            .unwrap();
            assert_eq!(cached.dir, dir);
        }
        assert!(STANDARD.installed(&dir).is_err());
        let keys = dir.join("ppocr_keys.txt");
        let mut data = fs::read(&keys).unwrap();
        data[0] ^= 1;
        fs::write(&keys, data).unwrap();
        assert!(
            resolve(root.path(), 2, false, |_, _| panic!("passive repair"))
                .unwrap()
                .is_none()
        );
        assert!(resolve(root.path(), 2, true, install).unwrap().is_some());
    }

    #[test]
    fn reject_invalid_archive_before_creating_model_files() {
        let root = scratch();
        let mut archive = tempfile::tempfile_in(root.path()).unwrap();
        archive.write_all(b"broken").unwrap();
        let invalid = Package { bytes: 6, ..TINY };
        assert!(invalid.unpack(archive, root.path()).is_err());
        for (name, _, _) in TINY.files {
            assert!(!root.path().join(name).exists());
        }
    }
}
