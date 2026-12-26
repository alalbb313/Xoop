use super::*;
use std::io::Write;

const TOOL: Asset = Asset::raw(
    "tool",
    "https://example.invalid/tool",
    3,
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    true,
);

fn root() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap()
}

fn payload(dir: &Path, data: &[u8]) -> Result<File> {
    let mut file = tempfile::tempfile_in(dir)?;
    file.write_all(data)?;
    file.rewind()?;
    Ok(file)
}

#[test]
fn interactive_fetch_is_atomic_and_passive_reads_never_install() -> Result<()> {
    let base = root();
    let dir = base.path().join("cache");
    let path = dir.join(TOOL.name);
    assert!(
        TOOL.ensure_at(&path, false, None, |_| panic!("startup fetch"))
            .is_err()
    );
    assert!(!dir.exists());
    TOOL.ensure_at(&path, true, None, |dir| payload(dir, b"abc"))?;
    #[cfg(unix)]
    assert_eq!(path.metadata()?.mode() & 0o777, 0o700);
    TOOL.ensure_at(&path, false, None, |_| panic!("offline fetch"))?;
    TOOL.ensure_at(&path, true, None, |_| panic!("cache miss"))?;
    fs::write(&path, b"bad")?;
    assert!(
        TOOL.ensure_at(&path, false, None, |_| panic!("passive repair"))
            .is_err()
    );
    for bytes in [b"abc!".as_slice(), b"abd", b"ab"] {
        assert!(
            TOOL.ensure_at(&path, true, None, |dir| payload(dir, bytes))
                .is_err()
        );
        assert_eq!(fs::read(&path)?, b"bad");
    }
    TOOL.ensure_at(&path, true, None, |dir| payload(dir, b"abc"))?;
    assert_eq!(fs::read(&path)?, b"abc");
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuse_symlinks_and_verify_output_before_publication() -> Result<()> {
    let dir = root();
    let path = dir.path().join(TOOL.name);
    let other = dir.path().join("another");
    fs::write(&other, b"abc")?;
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700))?;
    std::os::unix::fs::symlink(&other, &path)?;
    assert!(TOOL.cached(&path).is_err());
    let broken = Asset {
        output_sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        ..TOOL
    };
    assert!(
        broken
            .ensure_at(&path, true, None, |dir| payload(dir, b"abc"))
            .is_err()
    );
    assert!(path.is_symlink());
    TOOL.ensure_at(&path, true, None, |dir| payload(dir, b"abc"))?;
    assert!(!path.is_symlink());
    assert_eq!(fs::read(&other)?, b"abc");
    Ok(())
}

#[test]
fn multiple_clients_install_the_same_asset_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let count = AtomicUsize::new(0);
    let dir = root();
    let path = dir.path().join("weights");
    let model = Asset {
        executable: false,
        ..TOOL
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                model
                    .ensure_at(&path, true, None, |dir| {
                        count.fetch_add(1, Ordering::Relaxed);
                        payload(dir, b"abc")
                    })
                    .unwrap()
            });
        }
    });
    assert_eq!(count.load(Ordering::Relaxed), 1);
    #[cfg(unix)]
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
}

#[test]
fn cancelled_install_does_not_wait_for_another_worker() -> Result<()> {
    let dir = root();
    let lock = File::create(dir.path().join(".install.lock"))?;
    lock.lock()?;
    let path = dir.path().join(TOOL.name);
    let cancel = AtomicBool::new(true);
    let result = TOOL.ensure_at(&path, true, Some(&cancel), |_| panic!("cancelled fetch"));
    assert_eq!(result.unwrap_err().to_string(), "cancelled");
    assert!(!path.exists());
    Ok(())
}

#[cfg(windows)]
#[test]
fn verified_windows_module_is_readable_but_cannot_be_overwritten_during_use() -> Result<()> {
    let dir = root();
    let path = dir.path().join("engine.cjs");
    let held = TOOL.ensure_at(&path, true, None, |dir| payload(dir, b"abc"))?;
    assert_eq!(fs::read(&path)?, b"abc");
    assert!(fs::write(&path, b"bad").is_err());
    drop(held);
    fs::write(&path, b"bad")?;
    assert!(TOOL.cached(&path).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn tar_reader_skips_padding_and_rejects_links_and_wrong_sizes() -> Result<()> {
    let dir = root();
    for (kind, len, ok) in [(b'0', 3, true), (b'0', 4, false), (b'2', 3, false)] {
        let archive = tempfile::tempfile_in(dir.path())?;
        let mut gz = flate2::write::GzEncoder::new(archive, flate2::Compression::fast());
        for (name, tag) in [("unrelated", b'0'), ("bin/node", kind)] {
            let mut block = [0u8; 512];
            block[..name.len()].copy_from_slice(name.as_bytes());
            block[124..136].copy_from_slice(b"00000000003\0");
            block[156] = tag;
            gz.write_all(&block)?;
            gz.write_all(b"abc")?;
            gz.write_all(&[0; 509])?;
        }
        let mut archive = gz.finish()?;
        archive.rewind()?;
        let mut output = tempfile::tempfile_in(dir.path())?;
        assert_eq!(
            tar_member(archive, "bin/node", len, &mut output).is_ok(),
            ok
        );
        if ok {
            verify(output, 3, TOOL.output_sha256)?;
        }
    }
    Ok(())
}
