//! Optional, local-only Bergamot host. The downloader accepts only the pinned
//! package and manifest, never the source text or an arbitrary model URL.
use super::packs::{Asset, Route};
use crate::desktop::artifact::{locked, verify};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
#[cfg(windows)]
use std::{io::Seek, os::windows::ffi::OsStrExt};
use tempfile::NamedTempFile;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::{
        Com::CoTaskMemFree,
        LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
};

#[cfg(any(unix, all(windows, not(target_arch = "x86_64"))))]
mod compat;

const PACKAGE: &str = "https://api.nuget.org/v3-flatcontainer/bergamottranslatorsharp/0.5.1/bergamottranslatorsharp.0.5.1.nupkg";
const PACKAGE_BYTES: u64 = 35_737_769;
const PACKAGE_HASH: &str = "c4a814ac48ccd998b057e19cf640d1bc40881d378d4232b3ab20a824ad53d5da";
// The pinned archive has no Windows ARM64 or 32-bit native modules.
// Use the existing verified WebAssembly backend on those targets.
enum Backend {
    Native(&'static str, &'static str, u64, &'static str),
    #[cfg(any(unix, all(windows, not(target_arch = "x86_64"))))]
    Portable,
}

// A compatible glibc version does not guarantee that the host provides
// libstdc++ or that the dynamic loader will accept the verified library.
#[cfg(unix)]
static NATIVE_UNAVAILABLE: AtomicBool = AtomicBool::new(false);

fn backend() -> Backend {
    #[cfg(unix)]
    if NATIVE_UNAVAILABLE.load(Ordering::Acquire) {
        return Backend::Portable;
    }
    #[cfg(target_os = "linux")]
    if compat::required() {
        return Backend::Portable;
    }
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Backend::Native(
            "bergamot.dll",
            "runtimes/win-x64/native/bergamot.dll",
            22_460_928,
            "c8210424785f762c91a530c741f68035f44eced4bd10ff88923cf16c42427a1e",
        ),
        ("macos", "aarch64") => Backend::Native(
            "bergamot-arm64.dylib",
            "runtimes/osx-arm64/native/libbergamot.dylib",
            9_310_224,
            "3bf532b36ae0d8e51d3fefe97febed4bcacb09caebcf10d146b08ef5ae4831f4",
        ),
        ("macos", "x86_64") => Backend::Native(
            "bergamot-x64.dylib",
            "runtimes/osx-x64/native/libbergamot.dylib",
            10_154_112,
            "104cacce63db4425e8b63e8260264982185aab82e37c46ffb9e635e357c4c32b",
        ),
        ("linux", "x86_64") => Backend::Native(
            "bergamot-x64.so",
            "runtimes/linux-x64/native/libbergamot.so",
            47_573_272,
            "8763f2dd808342adfe2906ff50225ba77d74758e0d31b6e262e6925a4939bfd9",
        ),
        ("linux", "aarch64") => Backend::Native(
            "bergamot-arm64.so",
            "runtimes/linux-arm64/native/libbergamot.so",
            12_702_600,
            "a0619f6193d4db42c5b01da728ed8216b5faf040671d6f39bdcc533376bca4b4",
        ),
        #[cfg(any(unix, all(windows, not(target_arch = "x86_64"))))]
        _ => Backend::Portable,
        #[cfg(all(windows, target_arch = "x86_64"))]
        _ => unreachable!("unsupported translation target"),
    }
}

const GCS: &str =
    "https://storage.googleapis.com/moz-fx-translations-data--303e-prod-translations-data";
const CONFIG: &str = "config.intgemm8bitalpha.yml";

fn root() -> Result<PathBuf> {
    #[cfg(unix)]
    let dir = crate::desktop::artifact::directory("translation")?;
    #[cfg(windows)]
    let dir = crate::config::Config::path()?.with_file_name("translation");
    Ok(dir.join("0.5.1"))
}

// A UI hint only. The worker verifies every actual input, including assets
// already present in the portable folder, before invoking any native code.
pub(super) fn missing(route: Route) -> u64 {
    let dir = root().unwrap_or_default();
    let size = |path: PathBuf| {
        path.metadata()
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
    };
    let mut total = match backend() {
        Backend::Native(name, _, bytes, _) => {
            if size(dir.join(name)) == Some(bytes) {
                0
            } else {
                PACKAGE_BYTES
            }
        }
        #[cfg(any(unix, all(windows, not(target_arch = "x86_64"))))]
        Backend::Portable => compat::missing(&dir),
    };
    for pair in route.pairs() {
        for asset in &pair.assets {
            let bytes = size(dir.join(pair.id()).join(&asset.name));
            if bytes != Some(asset.bytes)
                && !asset
                    .previous
                    .as_ref()
                    .is_some_and(|p| bytes == Some(p.bytes))
            {
                total += asset.compressed;
            }
        }
    }
    total
}

// Keep existing installations completely offline. The old zh-en model
// shares the same SentencePiece vocabulary with its smaller replacement.
fn verified_previous(path: &Path, model: &Asset) -> Option<File> {
    let previous = model.previous.as_ref()?;
    verify(locked(path).ok()?, previous.bytes, &previous.sha256).ok()
}

#[cfg(unix)]
fn download(dir: &Path, url: &str, bytes: u64, stop: &AtomicBool) -> Result<File> {
    crate::desktop::runtime::download_with_cancel(dir, url, bytes, Some(stop))
}

#[cfg(windows)]
fn download(dir: &Path, url: &str, bytes: u64, stop: &AtomicBool) -> Result<File> {
    ensure!(!stop.load(Ordering::Relaxed));
    let mut file = tempfile::tempfile_in(dir)?;
    let mut child = crate::update::curl()
        .args(["--fail", "--max-time", "300", "--max-filesize"])
        .arg(bytes.to_string())
        .arg(url)
        .stdout(Stdio::from(file.try_clone()?))
        .spawn()?;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("cancelled")
        }
        if let Some(status) = child.try_wait()? {
            ensure!(status.success() && file.metadata()?.len() == bytes);
            file.rewind()?;
            return Ok(file);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[derive(Debug)]
pub(super) struct NeedsRepair;
impl std::fmt::Display for NeedsRepair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("translation assets missing or damaged")
    }
}
impl std::error::Error for NeedsRepair {}

#[derive(Debug)]
pub(super) struct NeedsNode;
impl std::fmt::Display for NeedsNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Node.js ≥ 18")
    }
}
impl std::error::Error for NeedsNode {}

// Keep read-only handles open for the entire native call. No unverified data
// is published under a final filename, even on cancellation or a short write.
fn asset(
    path: &Path,
    bytes: u64,
    hash: &str,
    install: bool,
    fetch: impl FnOnce(&mut File) -> Result<()>,
) -> Result<File> {
    if let Ok(file) = locked(path).and_then(|f| verify(f, bytes, hash)) {
        return Ok(file);
    }
    if !install {
        return Err(NeedsRepair.into());
    }
    let mut tmp = NamedTempFile::new_in(path.parent().unwrap())?;
    fetch(tmp.as_file_mut())?;
    verify(tmp.reopen()?, bytes, hash)?;
    drop(tmp.persist(path)?);
    verify(locked(path)?, bytes, hash)
}

pub(super) fn run(route: Route, text: &str, install: bool, stop: &AtomicBool) -> Result<String> {
    // Closing a panel drops its receiver while a native call can still be
    // running. Do not initialize a second engine or publish the same file.
    static WORKER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    ensure!(route.0 != route.1 && !stop.load(Ordering::Relaxed));
    let dir = root()?;
    fs::create_dir_all(&dir)?;
    let backend = backend();
    let module = match backend {
        Backend::Native(name, entry, bytes, hash) => {
            asset(&dir.join(name), bytes, hash, install, |out| {
                let package = download(&dir, PACKAGE, PACKAGE_BYTES, stop)?;
                let mut zip = zip::ZipArchive::new(verify(package, PACKAGE_BYTES, PACKAGE_HASH)?)?;
                let dll = zip.by_name(entry)?;
                io::copy(&mut dll.take(bytes + 1), out)?;
                Ok(())
            })?
        }
        #[cfg(any(unix, all(windows, not(target_arch = "x86_64"))))]
        Backend::Portable => compat::prepare(&dir, install, stop)?,
    };
    let mut held = Vec::new();
    let mut configs = Vec::new();
    for pair in route.pairs() {
        let folder = dir.join(pair.id());
        fs::create_dir_all(&folder)?;
        for model in &pair.assets {
            ensure!(!stop.load(Ordering::Relaxed));
            let path = folder.join(&model.name);
            if let Some(file) = verified_previous(&path, model) {
                held.push(file);
                continue;
            }
            held.push(asset(&path, model.bytes, &model.sha256, install, |out| {
                let url = format!("{GCS}/{}/{}.gz", pair.dir, model.name);
                let compressed = download(&dir, &url, model.compressed, stop)?;
                io::copy(&mut GzDecoder::new(compressed).take(model.bytes + 1), out)?;
                Ok(())
            })?);
        }
        let path = folder.join(CONFIG);
        let yml = pair.config();
        held.push(asset(
            &path,
            yml.len() as u64,
            &hex::encode(Sha256::digest(yml.as_bytes())),
            true,
            |out| {
                out.write_all(yml.as_bytes())?;
                Ok(())
            },
        )?);
        configs.push(CString::new(path.to_str().context("model path")?)?);
    }
    ensure!(!stop.load(Ordering::Relaxed));
    #[cfg(any(unix, all(windows, not(target_arch = "x86_64"))))]
    if matches!(backend, Backend::Portable) {
        return compat::run(&dir, route, module, text, install, stop);
    }
    #[cfg(windows)]
    let library = {
        let name = match backend {
            Backend::Native(name, ..) => name,
            #[cfg(not(target_arch = "x86_64"))]
            Backend::Portable => unreachable!("portable translation already completed"),
        };
        dir.join(name)
    };
    #[cfg(unix)]
    let library = {
        use std::os::fd::AsRawFd;
        #[cfg(target_os = "linux")]
        let base = "/proc/self/fd";
        #[cfg(target_os = "macos")]
        let base = "/dev/fd";
        // Keep the verified descriptor live through dlclose.
        PathBuf::from(base).join(module.as_raw_fd().to_string())
    };
    // Keep the verified descriptor or Windows lock through dlclose/FreeLibrary.
    let result = translate(&library, configs, text, stop);
    drop(module);
    #[cfg(unix)]
    if result.as_ref().is_err_and(|e| e.is::<libloading::Error>()) && !stop.load(Ordering::Relaxed)
    {
        NATIVE_UNAVAILABLE.store(true, Ordering::Release);
        // Reuse cached WASM immediately, but require a new confirmation for
        // any additional downloads. Never send offline input to a provider.
        let package = compat::prepare(&dir, false, stop)?;
        return compat::run(&dir, route, package, text, false, stop);
    }
    result
}

#[cfg(windows)]
struct Module(HMODULE);
#[cfg(windows)]
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

fn translate(path: &Path, configs: Vec<CString>, text: &str, stop: &AtomicBool) -> Result<String> {
    type Init = unsafe extern "C" fn(*const *const c_char, i32) -> *mut c_void;
    type Translate = unsafe extern "C" fn(*mut c_void, *const c_char, bool) -> *mut c_char;
    type Free = unsafe extern "C" fn(*mut c_void);
    #[cfg(windows)]
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let args: Vec<_> = configs.iter().map(|x| x.as_ptr()).collect();
    ensure!(path.is_absolute() && matches!(args.len(), 1 | 2) && !text.contains('\0'));
    // SAFETY: pinned native binary, exact cdecl ABI from BergamotTranslatorSharp
    // 0.5.1. The configs, native module, and locked model files outlive handle.
    unsafe {
        #[cfg(windows)]
        let (_module, init, call, free) = {
            let dll = LoadLibraryExW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            ensure!(!dll.is_null());
            let module = Module(dll);
            let load =
                |s: &CStr| GetProcAddress(module.0, s.as_ptr().cast()).context("Bergamot ABI");
            let init: Init = std::mem::transmute(load(c"translator_initialize")?);
            let call: Translate = std::mem::transmute(load(c"translator_translate")?);
            let free: Free = std::mem::transmute(load(c"translator_free")?);
            (module, init, call, free)
        };
        #[cfg(unix)]
        let module = libloading::Library::new(path)?;
        #[cfg(unix)]
        let (init, call, free) = (
            module.get::<Init>(c"translator_initialize".to_bytes_with_nul())?,
            module.get::<Translate>(c"translator_translate".to_bytes_with_nul())?,
            module.get::<Free>(c"translator_free".to_bytes_with_nul())?,
        );
        let handle = init(args.as_ptr(), args.len() as i32);
        ensure!(!handle.is_null());
        let result = text
            .split('\n')
            .map(|line| -> Result<_> {
                ensure!(!stop.load(Ordering::Relaxed));
                if line.trim().is_empty() {
                    return Ok(String::new());
                }
                let line = CString::new(line.trim())?;
                let out = call(handle, line.as_ptr(), false);
                ensure!(!out.is_null());
                let s = CStr::from_ptr(out).to_string_lossy().into_owned();
                #[cfg(windows)]
                CoTaskMemFree(out.cast());
                // The Unix implementation returns a malloc-backed UTF-8 string.
                #[cfg(unix)]
                libc::free(out.cast());
                // Keep one output row per OCR box even if the decoder emits
                // internal line breaks. Explicit input newlines are rejoined below.
                Ok(s.replace(['\n', '\r'], " "))
            })
            .collect::<Result<Vec<_>>>();
        free(handle);
        let result = result?.join("\n");
        ensure!(!result.trim().is_empty());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(any(target_arch = "x86", all(windows, target_arch = "aarch64")))]
    #[test]
    fn avoids_incompatible_native_libraries() {
        assert!(matches!(super::backend(), super::Backend::Portable));
    }

    use super::*;
    #[cfg(unix)]
    #[test]
    fn only_a_loader_failure_can_trigger_the_portable_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let attempt = |text| {
            translate(
                &dir.path().join("unavailable"),
                vec![CString::new("config").unwrap()],
                text,
                &AtomicBool::new(false),
            )
            .unwrap_err()
        };
        assert!(attempt("test").is::<libloading::Error>());
        assert!(!attempt("bad\0text").is::<libloading::Error>());
        assert!(compat::prepare(dir.path(), false, &AtomicBool::new(false)).is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
    #[test]
    fn previous_model_is_verified_even_if_the_size_matches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model");
        let model: Asset = serde_json::from_value(serde_json::json!({
            "name":"model",
            "bytes": 3,
            "compressed": 2,
            "sha256":hex::encode(Sha256::digest(b"new")),
            "previous":{"bytes":4,"sha256":hex::encode(Sha256::digest(b"prev"))}
        }))
        .unwrap();
        assert!(verified_previous(&path, &model).is_none());
        fs::write(&path, "prev").unwrap();
        assert!(verified_previous(&path, &model).is_some());
        fs::write(&path, "oops").unwrap();
        assert!(verified_previous(&path, &model).is_none());
    }

    #[test]
    fn rejects_damaged_or_oversized_downloads_before_publishing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model");
        let hash = hex::encode(Sha256::digest(b"test"));
        for bad in ["fail", "too big", ""] {
            assert!(
                asset(&path, 4, &hash, true, |out| Ok(
                    out.write_all(bad.as_bytes())?
                ))
                .is_err()
            );
            assert!(!path.exists());
        }
        drop(asset(&path, 4, &hash, true, |out| Ok(out.write_all(b"test")?)).unwrap());
        drop(
            asset(&path, 4, &hash, false, |_| {
                panic!("local must not download")
            })
            .unwrap(),
        );
        fs::write(&path, "oops").unwrap();
        assert!(asset(&path, 4, &hash, false, |_| panic!("requires consent")).is_err());
    }
}
