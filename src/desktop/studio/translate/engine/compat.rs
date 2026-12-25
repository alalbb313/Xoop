//! The official Linux native package requires glibc 2.38 and GCC 13's
//! libstdc++. Older distributions and architectures without a native module
//! use BrowserMT's WebAssembly runtime with the same verified local models.
use super::*;
use std::time::Instant;

#[cfg(windows)]
mod windows;

const URL: &str =
    "https://registry.npmjs.org/@browsermt/bergamot-translator/-/bergamot-translator-0.4.9.tgz";
const HASH: &str = "9011be93222d839d7448ffdf00549d53ce8f541fd782ffc79779d1756397c41f";
pub(super) const FILE: &str = "bergamot-0.4.9.tgz";
pub(super) const BYTES: u64 = 1_852_075;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn older(version: &str) -> bool {
    let mut parts = version.split('.').map(|s| s.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) < (2, 38)
}

#[cfg(target_os = "linux")]
pub(super) fn required() -> bool {
    #[cfg(target_env = "gnu")]
    {
        // SAFETY: glibc returns a process-lifetime, NUL-terminated constant.
        let version = unsafe { CStr::from_ptr(libc::gnu_get_libc_version()) };
        older(version.to_str().unwrap_or(""))
    }
    #[cfg(not(target_env = "gnu"))]
    true
}

pub(super) fn missing(dir: &Path) -> u64 {
    let needed = |file: &str, bytes: u64| {
        if dir
            .join(file)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == bytes)
        {
            0
        } else {
            bytes
        }
    };
    #[cfg(target_os = "linux")]
    let runtime = crate::desktop::runtime::node_missing_bytes();
    #[cfg(windows)]
    let runtime = needed(windows::NODE.file, windows::NODE.bytes);
    needed(FILE, BYTES) + runtime
}

pub(super) fn prepare(dir: &Path, install: bool, stop: &AtomicBool) -> Result<File> {
    #[cfg(all(target_os = "linux", target_arch = "x86"))]
    crate::desktop::runtime::node(install).map_err(|_| NeedsNode)?;
    asset(&dir.join(FILE), BYTES, HASH, install, |out| {
        io::copy(&mut download(dir, URL, BYTES, stop)?, out)?;
        Ok(())
    })
}

pub(super) fn run(
    dir: &Path,
    route: Route,
    mut package: File,
    text: &str,
    install: bool,
    stop: &AtomicBool,
) -> Result<String> {
    let mut models = Vec::new();
    for pair in route.pairs() {
        let (from, to) = pair.id().split_once('-').context("language pair")?;
        let mut files = Vec::new();
        for model in &pair.assets {
            let path = dir.join(pair.id()).join(&model.name);
            let len = path.metadata()?.len();
            let hash = model
                .previous
                .as_ref()
                .filter(|old| old.bytes == len)
                .map_or(&model.sha256, |old| &old.sha256);
            files.push(serde_json::json!({"path": path, "hash": hash, "lex": model.name.starts_with("lex.")}));
        }
        models.push(serde_json::json!({"from":from,"to":to,"files":files}));
    }
    let request = serde_json::to_vec(&serde_json::json!({"models":models,"text":text}))?;
    // Send verified bytes, not a path that Node could resolve to a different
    // file. The child checks the referenced model digests after reading.
    let mut blob = Vec::with_capacity(BYTES as usize);
    package.read_to_end(&mut blob)?;
    ensure!(blob.len() == BYTES as usize && hex::encode(Sha256::digest(&blob)) == HASH);
    #[cfg(target_os = "linux")]
    let mut node = crate::desktop::runtime::node(install)
        .map_err(|error| if install { error } else { NeedsRepair.into() })?;
    #[cfg(windows)]
    let (mut node, _verified_executable) = windows::node(dir, install, stop)?;
    ensure!(!stop.load(Ordering::Relaxed));
    let mut child = node
        .args(["-e", include_str!("compat.cjs")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().context("missing stdin")?;
    let output = child.stdout.take().context("missing stdout")?;
    let start = Instant::now();
    thread::scope(|scope| {
        let tx = scope.spawn(move || {
            input
                .write_all(&blob)
                .and_then(|_| input.write_all(&request))
        });
        let rx = scope.spawn(move || {
            let mut answer = String::new();
            output
                .take((2 << 20) + 1)
                .read_to_string(&mut answer)
                .map(|_| answer)
        });
        loop {
            if stop.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(120) {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("translation cancelled");
            }
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "offline translator failed");
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        tx.join()
            .map_err(|_| anyhow::anyhow!("translator input failed"))??;
        let answer = rx
            .join()
            .map_err(|_| anyhow::anyhow!("translator output failed"))??;
        ensure!(!answer.trim().is_empty() && answer.len() <= (2 << 20));
        Ok(answer)
    })
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
#[test]
fn uses_portable_runtime_before_glibc_238() {
    assert!(older("2.35"));
    assert!(older("2.37"));
    assert!(!older("2.38"));
    assert!(!older("2.40"));
}
