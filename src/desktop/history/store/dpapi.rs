//! Windows Data Protection API with user scope and no interactive prompts.
use anyhow::Result;

#[cfg(windows)]
pub(in crate::desktop) fn transform(input: &[u8], protect: bool) -> Result<Vec<u8>> {
    use anyhow::ensure;
    use std::{
        ptr::{null, null_mut},
        slice,
    };
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };

    struct Output(CRYPT_INTEGER_BLOB);
    impl Drop for Output {
        fn drop(&mut self) {
            if !self.0.pbData.is_null() {
                unsafe {
                    LocalFree(self.0.pbData.cast());
                }
            }
        }
    }

    let data = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into()?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut out = Output(Default::default());
    // Both calls consume the input synchronously and leave the returned
    // allocation to the caller. Never set CRYPTPROTECT_LOCAL_MACHINE.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &data,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out.0,
            )
        } else {
            CryptUnprotectData(
                &data,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out.0,
            )
        }
    };
    ensure!(ok != 0 && !out.0.pbData.is_null(), "DPAPI");
    let size = out.0.cbData as usize;
    ensure!(size <= super::archive::FILE_LIMIT, "DPAPI");
    Ok(unsafe { slice::from_raw_parts(out.0.pbData, size) }.to_vec())
}

#[cfg(unix)]
pub(in crate::desktop) fn transform(input: &[u8], protect: bool) -> Result<Vec<u8>> {
    let path = crate::config::Config::path()?.with_file_name("clipboard.key");
    unix::transform(&path, input, protect)
}

#[cfg(unix)]
mod unix {
    use anyhow::{Context, Result, ensure};
    use chacha20poly1305::{
        XChaCha20Poly1305, XNonce,
        aead::{Aead, KeyInit},
    };
    use std::{
        fs::{self, OpenOptions},
        io::{ErrorKind, Read, Write},
        os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        path::Path,
    };

    const VERSION: &[u8] = b"Xoop\x01";
    fn random(bytes: &mut [u8]) -> Result<()> {
        getrandom::fill(bytes).map_err(|_| anyhow::anyhow!("random source unavailable"))
    }
    fn read(path: &Path) -> Result<[u8; 32]> {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file()
                && metadata.len() == 32
                && metadata.mode() & 0o077 == 0
                && metadata.uid() == unsafe { libc::geteuid() },
            "invalid clipboard key permissions"
        );
        let mut key = [0u8; 32];
        file.read_exact(&mut key)?;
        Ok(key)
    }
    fn key(path: &Path, create: bool) -> Result<[u8; 32]> {
        if create && !path.try_exists()? {
            let parent = path.parent().context("missing key directory")?;
            fs::create_dir_all(parent)?;
            let mut secret = [0u8; 32];
            random(&mut secret)?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            temp.as_file()
                .set_permissions(fs::Permissions::from_mode(0o600))?;
            temp.write_all(&secret)?;
            temp.as_file().sync_all()?;
            // Readers always see a whole key. A concurrent writer may already
            // have created one, in which case both archives use the same file.
            if let Err(e) = temp.persist_noclobber(path)
                && e.error.kind() != ErrorKind::AlreadyExists
            {
                return Err(e.error.into());
            }
        }
        read(path)
    }
    pub(super) fn transform(path: &Path, input: &[u8], protect: bool) -> Result<Vec<u8>> {
        ensure!(
            input.len() <= super::super::archive::FILE_LIMIT,
            "clipboard archive too large"
        );
        let cipher = XChaCha20Poly1305::new(&key(path, protect)?.into());
        if protect {
            let mut nonce = [0u8; 24];
            random(&mut nonce)?;
            let encrypted = cipher
                .encrypt(XNonce::from_slice(&nonce), input)
                .map_err(|_| anyhow::anyhow!("clipboard encryption failed"))?;
            Ok([VERSION, &nonce, &encrypted].concat())
        } else {
            let (nonce, data) = input
                .strip_prefix(VERSION)
                .and_then(|b| b.split_at_checked(24))
                .context("invalid clipboard archive")?;
            cipher
                .decrypt(XNonce::from_slice(nonce), data)
                .map_err(|_| anyhow::anyhow!("invalid clipboard archive"))
        }
    }

    #[test]
    fn encrypted_history_requires_matching_private_key() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("test.key");
        let text = b"clipboard";
        let a = transform(&path, text, true)?;
        let b = transform(&path, text, true)?;
        assert_ne!(a, b);
        assert_eq!(transform(&path, &a, false)?, text);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(transform(&path, &a, false).is_err());
        fs::remove_file(&path)?;
        assert!(transform(&path, &a, false).is_err());
        assert!(!path.exists());
        Ok(())
    }
}
