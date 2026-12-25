//! Read-only cFosSpeed Web API transport, confined to the sampling worker.
//! https://atlas-cfosspeed.com/web-api/
use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{Networking::WinHttp::*, System::WindowsProgramming::GetPrivateProfileIntW},
    core::PCWSTR,
    w,
};

const LIMIT: usize = 256 * 1024;
const DEADLINE: Duration = Duration::from_millis(200);

fn directory() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("ProgramData")?)
        .join("cfos")
        .join("cfosspeed");
    (path.is_absolute() && path.is_dir()).then_some(path)
}

pub(super) fn installed() -> bool {
    directory().is_some()
}

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Option<Self> {
        (!raw.is_null()).then(|| Self(raw))
    }

    fn option(&self, key: u32, value: u32) -> Option<()> {
        let ok = unsafe {
            WinHttpSetOption(
                self.0,
                key,
                (&raw const value).cast(),
                size_of::<u32>() as u32,
            )
        };
        (ok != 0).then_some(())
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub(super) struct Client {
    // Rust drops fields in declaration order. Close the child handle first.
    connection: Handle,
    _session: Handle,
    body: Vec<u8>,
}

impl Client {
    pub(super) fn connect() -> Option<Self> {
        let ini: Vec<u16> = directory()?
            .join("global.ini")
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        // Only the port is configurable. Never read or send server credentials.
        let port =
            unsafe { GetPrivateProfileIntW(w!("All"), w!("server_port"), 1487, ini.as_ptr()) };
        let port = u16::try_from(port).ok().filter(|&p| p != 0)?;
        let session = Handle::new(unsafe {
            WinHttpOpen(w!("Xoop"), WINHTTP_ACCESS_TYPE_NO_PROXY, null(), null(), 0)
        })?;
        if unsafe { WinHttpSetTimeouts(session.0, 50, 50, 50, 100) } == 0 {
            return None;
        }
        let connection =
            Handle::new(unsafe { WinHttpConnect(session.0, w!("127.0.0.1"), port, 0) })?;
        Some(Self {
            connection,
            _session: session,
            body: Vec::new(),
        })
    }

    pub(super) fn stats(&mut self) -> Option<&[u8]> {
        self.get(w!("/cfosspeed/util?f=stat_infos"))
    }

    pub(super) fn entries(&mut self) -> Option<&[u8]> {
        self.get(w!("/cfosspeed/util?f=get_network_entries"))
    }

    fn get(&mut self, path: PCWSTR) -> Option<&[u8]> {
        let start = Instant::now();
        // Both callers supply static NUL-terminated paths. Synchronous WinHTTP
        // calls finish using the stack buffers before returning.
        let request = Handle::new(unsafe {
            WinHttpOpenRequest(
                self.connection.0,
                w!("GET"),
                path,
                null(),
                null(),
                null(),
                0,
            )
        })?;
        request.option(
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES,
        )?;
        request.option(
            WINHTTP_OPTION_AUTOLOGON_POLICY,
            WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
        )?;
        // WinHttpSetTimeouts only limits individual receives. Bound a header
        // delivered in many small fragments as well.
        request.option(WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, 100)?;
        if unsafe { WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) } == 0
            || start.elapsed() >= DEADLINE
            || unsafe { WinHttpReceiveResponse(request.0, null_mut()) } == 0
        {
            return None;
        }
        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        let ok = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut status).cast(),
                &mut len,
                null_mut(),
            )
        };
        if ok == 0 || status != 200 {
            return None;
        }
        // The API serves JSON as text/javascript. Check the bytes in the
        // caller, including for responses without a Content-Length header.
        self.body.clear();
        let mut block = [0u8; 8192];
        while start.elapsed() < DEADLINE {
            let mut n = 0;
            let ok = unsafe {
                WinHttpReadData(
                    request.0,
                    block.as_mut_ptr().cast(),
                    block.len() as u32,
                    &mut n,
                )
            };
            if ok == 0 || start.elapsed() >= DEADLINE || self.body.len() + n as usize > LIMIT {
                return None;
            }
            if n == 0 {
                return (!self.body.is_empty()).then_some(self.body.as_slice());
            }
            self.body.extend_from_slice(&block[..n as usize]);
        }
        None
    }
}
