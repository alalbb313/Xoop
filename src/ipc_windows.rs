//! Private, local, one-request-at-a-time channel between the CLI and the UI.
use crate::config::Config;
use anyhow::{Context, Result, ensure};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{IO::*, Pipes::*, Threading::*},
};

const LIMIT: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(6);

fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

// The security APIs allocate their results with LocalAlloc.
struct Local(HLOCAL);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn sid_text(sid: PSID) -> Result<String> {
    ensure!(!sid.is_null(), "管道缺少所有者");
    let mut ptr = null_mut();
    checked(unsafe { ConvertSidToStringSidW(sid, &mut ptr) })?;
    let _memory = Local(ptr.cast());
    // ConvertSidToStringSidW returns a null-terminated string on success.
    unsafe {
        let mut n = 0;
        while *ptr.add(n) != 0 {
            n += 1;
        }
        Ok(String::from_utf16(std::slice::from_raw_parts(ptr, n))?)
    }
}

struct Endpoint {
    name: Vec<u16>,
    user: String,
    session: u32,
}

impl Endpoint {
    fn new(profile: &Path) -> Result<Self> {
        let mut token = null_mut();
        checked(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut session = 0u32;
        let mut size = 0;
        // The variable-length SID lives directly after the aligned TOKEN_USER.
        const BYTES: usize = size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize;
        let mut storage = [0usize; BYTES.div_ceil(size_of::<usize>())];
        let user = unsafe {
            checked(GetTokenInformation(
                token.as_raw_handle(),
                TokenSessionId,
                (&raw mut session).cast(),
                size_of::<u32>() as u32,
                &mut size,
            ))?;
            checked(GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                storage.as_mut_ptr().cast(),
                BYTES as u32,
                &mut size,
            ))?;
            sid_text((*storage.as_ptr().cast::<TOKEN_USER>()).User.Sid)?
        };
        // This is a namespace discriminator only. Authentication uses the
        // access check on the server and the owner SID on the client.
        let mut hash = DefaultHasher::new();
        profile.hash(&mut hash);
        let name = wide(&format!(
            r"\\.\pipe\Loop.GPUI.v1.{session}.{user}.{:016x}",
            hash.finish()
        ));
        Ok(Self {
            name,
            user,
            session,
        })
    }

    fn server(&self) -> Result<OwnedHandle> {
        // Set the owner explicitly even for elevated tokens. The protected
        // DACL contains exactly one ACE, for this user's SID.
        let sddl = wide(&format!("O:{0}D:P(A;;GA;;;{0})", self.user));
        let mut descriptor = null_mut();
        checked(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        })?;
        let _memory = Local(descriptor);
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let pipe = unsafe {
            CreateNamedPipeW(
                self.name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_REJECT_REMOTE_CLIENTS | PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                LIMIT as u32,
                LIMIT as u32,
                TIMEOUT.as_millis() as u32,
                &attrs,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error()).context("无法创建 Xoop 用户管道");
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
    }

    fn verify_server(&self, pipe: HANDLE) -> Result<()> {
        // A pipe name can be guessed. Verify the actual opened handle before
        // sending any CLI arguments, including when another user got here first.
        let mut owner = null_mut();
        let mut descriptor = null_mut();
        let mut session = 0;
        checked(unsafe { GetNamedPipeServerSessionId(pipe, &mut session) })?;
        let status = unsafe {
            GetSecurityInfo(
                pipe,
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32).into());
        }
        let _memory = Local(descriptor);
        ensure!(
            session == self.session && sid_text(owner)? == self.user,
            "管道不属于当前用户会话"
        );
        Ok(())
    }

    fn exchange(&self, input: &[u8]) -> Result<Option<Vec<u8>>> {
        check_length(input.len())?;
        let deadline = Instant::now() + TIMEOUT;
        let handle = loop {
            let pipe = unsafe {
                CreateFileW(
                    self.name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED
                        | SECURITY_SQOS_PRESENT
                        | SECURITY_IDENTIFICATION
                        | SECURITY_EFFECTIVE_ONLY,
                    null_mut(),
                )
            };
            if pipe != INVALID_HANDLE_VALUE {
                break unsafe { OwnedHandle::from_raw_handle(pipe) };
            }
            match unsafe { GetLastError() } {
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
                ERROR_PIPE_BUSY => {
                    let wait = remaining(deadline)?;
                    if unsafe { WaitNamedPipeW(self.name.as_ptr(), wait) } == 0 {
                        let error = io::Error::last_os_error();
                        if error.kind() == io::ErrorKind::NotFound {
                            return Ok(None);
                        }
                        return Err(error.into());
                    }
                }
                code => return Err(io::Error::from_raw_os_error(code as i32).into()),
            }
        };
        let pipe = handle.as_raw_handle();
        self.verify_server(pipe)?;
        send(pipe, deadline, input)?;
        // The resident application may already have executed this request.
        // Never retry it locally after a response error.
        receive(pipe, deadline)
            .context("常驻 Xoop 未回复")
            .map(Some)
    }
}

fn remaining(deadline: Instant) -> io::Result<u32> {
    let ms = deadline
        .saturating_duration_since(Instant::now())
        .as_millis();
    if ms == 0 {
        Err(io::ErrorKind::TimedOut.into())
    } else {
        Ok(ms as u32)
    }
}

// Each request shares one deadline across all partial reads/writes. No I/O may
// outlive its OVERLAPPED storage, event, or the caller's borrowed buffer.
fn operation(
    pipe: HANDLE,
    deadline: Option<Instant>,
    issue: impl FnOnce(*mut OVERLAPPED) -> i32,
) -> io::Result<usize> {
    let wait = deadline.map(remaining).transpose()?.unwrap_or(INFINITE);
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let mut state = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..Default::default()
    };
    let ptr = &raw mut state;
    if issue(ptr) == 0 {
        let code = unsafe { GetLastError() };
        if code != ERROR_IO_PENDING {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
    }
    let mut bytes = 0;
    if unsafe { GetOverlappedResultEx(pipe, ptr, &mut bytes, wait, 0) } == 0 {
        let code = unsafe { GetLastError() };
        unsafe {
            CancelIoEx(pipe, ptr);
            GetOverlappedResult(pipe, ptr, &mut bytes, 1);
        }
        return Err(if code == WAIT_TIMEOUT {
            io::ErrorKind::TimedOut.into()
        } else {
            io::Error::from_raw_os_error(code as i32)
        });
    }
    Ok(bytes as usize)
}

fn check_length(len: usize) -> Result<()> {
    ensure!((1..=LIMIT).contains(&len), "无效的消息长度");
    Ok(())
}

fn send(pipe: HANDLE, deadline: Instant, input: &[u8]) -> Result<()> {
    check_length(input.len())?;
    let header = (input.len() as u32).to_be_bytes();
    for mut buf in [&header[..], input] {
        while !buf.is_empty() {
            let count = operation(pipe, Some(deadline), |state| unsafe {
                WriteFile(pipe, buf.as_ptr(), buf.len() as u32, null_mut(), state)
            })?;
            ensure!(count > 0, "管道写入中断");
            buf = &buf[count..];
        }
    }
    Ok(())
}

fn receive(pipe: HANDLE, deadline: Instant) -> Result<Vec<u8>> {
    let read = |mut buf: &mut [u8]| -> Result<()> {
        while !buf.is_empty() {
            let count = operation(pipe, Some(deadline), |state| unsafe {
                ReadFile(pipe, buf.as_mut_ptr(), buf.len() as u32, null_mut(), state)
            })?;
            ensure!(count > 0, "管道读取中断");
            buf = &mut buf[count..];
        }
        Ok(())
    };
    let mut header = [0u8; 4];
    read(&mut header)?;
    let len = u32::from_be_bytes(header) as usize;
    check_length(len)?;
    let mut payload = vec![0; len];
    read(&mut payload)?;
    Ok(payload)
}

fn serve(pipe: HANDLE, session: u32, handler: &impl Fn(Vec<u8>) -> Vec<u8>) -> Result<()> {
    let mut peer = 0;
    checked(unsafe { GetNamedPipeClientSessionId(pipe, &mut peer) })?;
    ensure!(session == peer, "管道会话不匹配");
    let deadline = Instant::now() + TIMEOUT;
    let input = receive(pipe, deadline)?;
    send(pipe, deadline, &handler(input))?;
    // DisconnectNamedPipe discards unread bytes. Wait for the client to
    // close after reading its response, avoiding an unbounded FlushFileBuffers.
    let mut byte = 0;
    let _ = operation(pipe, Some(deadline), |state| unsafe {
        ReadFile(pipe, &mut byte, 1, null_mut(), state)
    });
    Ok(())
}

fn connect(pipe: HANDLE) -> io::Result<()> {
    match operation(pipe, None, |state| unsafe { ConnectNamedPipe(pipe, state) }) {
        Ok(_) => Ok(()),
        // A client may connect between pipe creation and ConnectNamedPipe.
        Err(err) if err.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => Ok(()),
        Err(err) => Err(err),
    }
}

pub fn request(input: &[u8]) -> Result<Option<Vec<u8>>> {
    Endpoint::new(&Config::path()?)?.exchange(input)
}

pub fn listen(handler: impl Fn(Vec<u8>) -> Vec<u8> + Send + 'static) -> Result<()> {
    let endpoint = Endpoint::new(&Config::path()?)?;
    let server = endpoint.server()?;
    thread::Builder::new()
        .name("Xoop IPC".into())
        .spawn(move || {
            let pipe = server.as_raw_handle();
            loop {
                match connect(pipe) {
                    Ok(()) => {
                        let _ = serve(pipe, endpoint.session, &handler);
                    }
                    Err(e)
                        if matches!(
                            e.raw_os_error().map(|n| n as u32),
                            Some(ERROR_NO_DATA | ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED)
                        ) => {}
                    Err(_) => break,
                }
                unsafe {
                    DisconnectNamedPipe(pipe);
                }
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_pipe_operations_can_time_out() -> Result<()> {
        let path = Config::path()?.with_extension(format!("timeout.{}", std::process::id()));
        let server = Endpoint::new(&path)?.server()?;
        let pipe = server.as_raw_handle();
        let err = operation(
            pipe,
            Some(Instant::now() + Duration::from_millis(40)),
            |state| unsafe { ConnectNamedPipe(pipe, state) },
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        Ok(())
    }

    #[test]
    fn private_pipe_round_trip_and_bounds() -> Result<()> {
        let profile = Config::path()?.with_extension(format!("test.{}", std::process::id()));
        let endpoint = Endpoint::new(&profile)?;
        assert_ne!(endpoint.name, Endpoint::new(&Config::path()?)?.name);
        assert!(endpoint.exchange(b"probe")?.is_none());
        assert!(endpoint.exchange(&[]).is_err());
        assert!(endpoint.exchange(&vec![0; LIMIT + 1]).is_err());
        let server = endpoint.server()?;
        assert!(endpoint.server().is_err());
        let worker = thread::spawn(move || -> Result<()> {
            let pipe = server.as_raw_handle();
            connect(pipe)?;
            serve(pipe, endpoint.session, &|payload| payload)
        });
        let input = vec![0x5a; LIMIT];
        assert_eq!(endpoint.exchange(&input)?, Some(input));
        worker.join().unwrap()
    }
}
