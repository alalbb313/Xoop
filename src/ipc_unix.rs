//! One socket per writable profile, restricted to its owner. No /tmp fallback.
use crate::config::Config;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, DirBuilder, Permissions},
    io::{ErrorKind, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

const LIMIT: usize = 65536;
fn path() -> Result<PathBuf> {
    Ok(Config::path()?.with_file_name("loop.sock"))
}

fn owned(p: &Path, directory: bool) -> Result<bool> {
    let m = match p.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    // SAFETY: geteuid has no preconditions or side effects.
    ensure!(
        m.uid() == unsafe { libc::geteuid() }
            && if directory {
                m.is_dir() && m.mode() & 0o022 == 0
            } else {
                m.file_type().is_socket() && m.mode() & 0o077 == 0
            },
        "Xoop 通信路径权限异常 {}",
        p.display()
    );
    Ok(true)
}

fn configure(stream: &UnixStream) -> Result<()> {
    let timeout = Some(Duration::from_secs(6));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    Ok(())
}

fn read(s: &mut UnixStream) -> Result<Vec<u8>> {
    let mut header = [0; 4];
    s.read_exact(&mut header)?;
    let len = u32::from_be_bytes(header) as usize;
    ensure!((1..=LIMIT).contains(&len), "无效的消息长度");
    let mut data = vec![0; len];
    s.read_exact(&mut data)?;
    Ok(data)
}
fn write(s: &mut UnixStream, data: &[u8]) -> Result<()> {
    ensure!((1..=LIMIT).contains(&data.len()), "无效的消息长度");
    s.write_all(&(data.len() as u32).to_be_bytes())?;
    s.write_all(data)?;
    Ok(())
}

pub fn request(input: &[u8]) -> Result<Option<Vec<u8>>> {
    let p = path()?;
    if !owned(&p, false)? {
        return Ok(None);
    }
    owned(p.parent().unwrap(), true)?;
    let mut stream = match UnixStream::connect(&p) {
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            return Ok(None);
        }
        result => result?,
    };
    configure(&stream)?;
    write(&mut stream, input)?;
    // Never replay locally if the host executed the request but disconnected.
    Ok(Some(read(&mut stream).context("常驻 Xoop 未回复")?))
}

fn bind(path: &Path) -> Result<UnixListener> {
    let dir = path.parent().context("缺少配置目录")?;
    if !owned(dir, true)? {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        ensure!(owned(dir, true)?, "缺少配置目录");
    }
    // Serialize stale-socket cleanup and bind across simultaneous launches.
    let lock = fs::File::open(dir)?;
    lock.lock()?;
    if owned(path, false)? {
        match UnixStream::connect(path) {
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => fs::remove_file(path)?,
            Err(e) => return Err(e.into()),
            Ok(_) => anyhow::bail!("这个配置已有常驻 Xoop"),
        }
    }
    let socket = UnixListener::bind(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(socket)
}

pub fn listen(handler: impl Fn(Vec<u8>) -> Vec<u8> + Send + 'static) -> Result<()> {
    let socket = bind(&path()?)?;
    std::thread::Builder::new()
        .name("xoop-cli".into())
        .spawn(move || {
            for mut stream in socket.incoming().flatten() {
                if configure(&stream).is_ok()
                    && let Ok(data) = read(&mut stream)
                {
                    let _ = write(&mut stream, &handler(data));
                }
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_works_and_rejects_an_oversized_header() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        write(&mut client, b"loop").unwrap();
        assert_eq!(read(&mut server).unwrap(), b"loop");
        client.write_all(&u32::MAX.to_be_bytes()).unwrap();
        assert!(read(&mut server).is_err());
    }
}
