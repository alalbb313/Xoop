//! Xoop owns the appearance rules and the XAML extension. The distribution
//! contains one EXE. The Windows XAML service needs a file for the extension.
use super::{
    BarConfig, Effect, Report,
    protocol::{self as wire, Style, window::*},
    rules::{self, Bar},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
    ptr::null,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ},
        System::{
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            SystemInformation::{GetVersionExW, OSVERSIONINFOW},
        },
    },
    core::{GUID, PCWSTR, s, w},
};

const FAILED: &str = "无法加载任务栏背景组件";
const NOT_FOUND: &str = "未找到 Windows 11 任务栏背景";
const APPLY: &str = "无法应用任务栏背景";
const RESTORE: &str = "无法还原系统任务栏材质";
const SYSTEM_STYLE: Style = Style {
    material: wire::SYSTEM,
    line: true,
    rgba: [0; 4],
};
static COMPONENT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/xoop_taskbar.dll.z"));

pub(super) fn supported() -> bool {
    static MODERN: OnceLock<bool> = OnceLock::new();
    *MODERN.get_or_init(|| {
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // The original Windows 11 release used a mixed taskbar with
        // separate XAML islands and a classic composition background.
        // Windows 11 22H2 introduced the single XAML taskbar.
        unsafe { GetVersionExW(&mut info) != 0 && info.dwBuildNumber >= 22621 }
    })
}

fn check_path(path: &Path, directory: bool) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 && meta.is_dir() == directory,
        FAILED
    );
    Ok(())
}

struct Component {
    path: Vec<u16>,
    // Prevent replacement between verification and activation.
    _guard: File,
}
impl Component {
    fn open() -> Result<Self> {
        let settings = crate::config::Config::path()?;
        let root = settings.parent().context(FAILED)?;
        let dir = root.join("taskbar");
        for folder in [root, dir.as_path()] {
            fs::create_dir_all(folder)?;
            check_path(folder, true)?;
        }
        // Only the setup worker needs these bytes. Keep the file identity
        // and verification tied to the original DLL across compression changes.
        let mut component = Vec::new();
        flate2::read::ZlibDecoder::new(COMPONENT).read_to_end(&mut component)?;
        let hash = hex::encode(&Sha256::digest(&component)[..10]);
        let path = dir.join(format!("XoopTaskbar-{hash}.dll"));
        if !path.try_exists()? {
            let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
            tmp.write_all(&component)?;
            tmp.flush()?;
            if let Err(e) = tmp.persist_noclobber(&path) {
                if e.error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(e.error.into());
                }
            }
        }
        check_path(&path, false)?;
        let mut guard = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        ensure!(guard.metadata()?.len() == component.len() as u64, FAILED);
        let mut bytes = vec![0; component.len()];
        guard.read_exact(&mut bytes)?;
        ensure!(bytes == component, FAILED);
        Ok(Self {
            path: path.as_os_str().encode_wide().chain([0]).collect(),
            _guard: guard,
        })
    }
}

// Use the system XAML diagnostic entry point only for the verified desktop
// shell's primary taskbar. No configurable process or module names.
type Initialize = unsafe extern "system" fn(PCWSTR, u32, PCWSTR, PCWSTR, GUID, PCWSTR) -> i32;
fn xaml_api() -> Option<Initialize> {
    static API: OnceLock<Option<Initialize>> = OnceLock::new();
    *API.get_or_init(|| unsafe {
        let module = LoadLibraryExW(
            w!("Windows.UI.Xaml.dll"),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if module.is_null() {
            return None;
        }
        let entry = GetProcAddress(module, s!("InitializeXamlDiagnosticsEx"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            Initialize,
        >(entry))
    })
}

fn connect(expected_pid: u32, cancelled: Arc<AtomicBool>) -> Result<()> {
    let component = Arc::new(Component::open().context(FAILED)?);
    let init = xaml_api().context(FAILED)?;
    // Each XAML endpoint needs a fresh thread. Only retry a missing
    // endpoint, never a denied connection. Startup is bounded.
    for number in 1..=12 {
        if cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        let extension = component.clone();
        let stop = cancelled.clone();
        let status = thread::Builder::new()
            .spawn(move || {
                let endpoint: Vec<u16> = format!("VisualDiagConnection{number}")
                    .encode_utf16()
                    .chain([0])
                    .collect();
                let bar = Bar::all()
                    .into_iter()
                    .find(|b| b.primary && b.pid == expected_pid)?;
                if stop.load(Ordering::Acquire) || !bar.alive() || read(bar.hwnd, REQUEST) == 0 {
                    return None;
                }
                Some(unsafe {
                    init(
                        endpoint.as_ptr(),
                        bar.pid,
                        null(),
                        extension.path.as_ptr(),
                        GUID::from_u128(wire::CLASS),
                        null(),
                    )
                })
            })
            .context(FAILED)?
            .join()
            .map_err(|_| anyhow::anyhow!(FAILED))?
            .context(FAILED)?;
        if status >= 0 {
            return Ok(());
        }
        ensure!(
            matches!(status as u32, 0x80070490 | 0x80070002 | 0x80070003),
            FAILED
        );
        thread::sleep(Duration::from_millis(180));
    }
    anyhow::bail!(NOT_FOUND)
}

fn appearance(config: &BarConfig, effect: Effect) -> Style {
    let material = match effect {
        Effect::Normal => wire::SYSTEM,
        Effect::Clear => wire::CLEAR,
        Effect::Opaque => wire::OPAQUE,
        Effect::Blur => wire::BLUR,
        Effect::Acrylic => wire::ACRYLIC,
    };
    Style {
        material,
        line: config.show_line,
        rgba: config.color,
    }
}

struct Request {
    bar: Bar,
    style: Style,
    tag: usize,
    sent: Instant,
    observed: bool,
}

impl Request {
    fn current(&self) -> bool {
        self.tag != 0 && read(self.bar.hwnd, REQUEST) == self.tag
    }

    fn publish(&mut self, style: Style, sequence: &mut u32) -> Result<()> {
        let hwnd = self.bar.hwnd;
        // A slider edit may arrive between the shell's first reply and our
        // next poll. Remember that this bar needs an acknowledged restore.
        self.observed |= self.tag != 0 && read(hwnd, REPLY) != 0;
        *sequence = sequence.wrapping_add(1);
        let tag = style.pack(*sequence);
        write(hwnd, REPLY, 0);
        write(hwnd, UPDATED, 0);
        ensure!(write(hwnd, REQUEST, tag), APPLY);
        // Retain ownership of the old request if publishing failed.
        self.style = style;
        self.tag = tag;
        self.sent = Instant::now();
        Ok(())
    }

    fn restored(&mut self, sequence: &mut u32, first: bool) -> bool {
        if !self.current() {
            return true;
        }
        let hwnd = self.bar.hwnd;
        if first {
            self.observed |= read(hwnd, REPLY) != 0;
            if !self.observed {
                // Cancel an unclaimed request without starting an extension
                // just to undo it. Drop revokes the request and its pulse.
                return true;
            }
        }
        if (first || self.style != SYSTEM_STYLE) && self.publish(SYSTEM_STYLE, sequence).is_err() {
            return false;
        }
        if !write(hwnd, PULSE, now()) {
            return false;
        }
        wire::confirmed(self.tag, read(hwnd, REPLY), read(hwnd, UPDATED), now())
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        let hwnd = self.bar.hwnd;
        if self.bar.alive() && self.current() {
            for key in [REQUEST, PULSE, UPDATED, REPLY] {
                write(hwnd, key, 0);
            }
        }
    }
}

struct Connection {
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<()>>>,
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Engine {
    pid: u32,
    sequence: u32,
    requests: Vec<Request>,
    pending: Option<Instant>,
    connection: Option<Connection>,
}

impl Engine {
    pub(super) fn restore(&mut self) -> Result<()> {
        self.connection = None;
        self.pending = None;
        // Issue SYSTEM to all owned bars in the same pass. Wait on the worker
        // with one deadline for all monitors. Only release confirmed requests.
        let start = Instant::now();
        let mut first = true;
        let sequence = &mut self.sequence;
        loop {
            self.requests
                .retain_mut(|r| r.bar.alive() && !r.restored(sequence, first));
            if self.requests.is_empty() {
                return Ok(());
            }
            ensure!(start.elapsed() < Duration::from_secs(1), RESTORE);
            first = false;
            thread::sleep(Duration::from_millis(25));
        }
    }

    pub(super) fn refresh(&mut self, config: &BarConfig) -> Result<Option<Report>> {
        let bars = rules::styles(config);
        let Some(&(primary, effect)) = bars.iter().find(|(b, _)| b.primary) else {
            *self = Self::default();
            return Ok(None);
        };
        if self.pid != primary.pid {
            *self = Self {
                pid: primary.pid,
                sequence: now() as u32,
                ..Self::default()
            };
        }
        self.requests
            .retain(|r| bars.iter().any(|(b, _)| *b == r.bar));
        let mut ready = true;
        let mut failed = false;
        let mut timed_out = false;
        for (bar, effect) in bars {
            if !bar.alive() {
                return Ok(None);
            }
            let style = appearance(config, effect);
            let request = if let Some(current) = self.requests.iter_mut().find(|r| r.bar == bar) {
                current
            } else {
                self.requests.push(Request {
                    bar,
                    style,
                    tag: 0,
                    sent: Instant::now(),
                    observed: false,
                });
                self.requests.last_mut().unwrap()
            };
            let hwnd = bar.hwnd;
            if request.tag == 0 || request.style != style || read(hwnd, REQUEST) != request.tag {
                request.publish(style, &mut self.sequence)?;
            }
            ensure!(write(hwnd, PULSE, now()), APPLY);
            let reply = read(hwnd, REPLY);
            request.observed |= reply != 0;
            failed |= reply == (request.tag | wire::FAILURE)
                && request.sent.elapsed() >= Duration::from_secs(2);
            let confirmed = wire::confirmed(request.tag, reply, read(hwnd, UPDATED), now());
            ready &= confirmed;
            timed_out |= !confirmed && request.sent.elapsed() >= Duration::from_secs(8);
        }
        if ready {
            self.pending = None;
            return Ok(Some(Report {
                xaml: true,
                primary: effect,
            }));
        }
        let elapsed = self.pending.get_or_insert_with(Instant::now).elapsed();
        ensure!(!failed, APPLY);
        // Continuously dragging the slider can supersede each reply.
        // Time out only a request that has actually had time to settle.
        ensure!(!timed_out || elapsed < Duration::from_secs(8), NOT_FOUND);
        // Give an already active extension time to claim a renewed request.
        if self.connection.is_none() && elapsed >= Duration::from_millis(300) {
            let cancelled = Arc::new(AtomicBool::new(false));
            let stop = cancelled.clone();
            let worker = thread::Builder::new()
                .name("Xoop taskbar setup".into())
                .spawn(move || connect(primary.pid, stop))
                .context(FAILED)?;
            self.connection = Some(Connection {
                cancelled,
                worker: Some(worker),
            });
        }
        if let Some(connection) = self.connection.as_mut() {
            if connection.worker.as_ref().is_some_and(|w| w.is_finished()) {
                connection
                    .worker
                    .take()
                    .unwrap()
                    .join()
                    .map_err(|_| anyhow::anyhow!(FAILED))??;
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::SimulatedBar;
    use super::*;

    #[test]
    fn restoring_waits_for_a_fresh_system_reply_after_a_slider_edit() {
        let window = SimulatedBar::new();
        let hwnd = window.0;
        let clear = appearance(&BarConfig::default(), Effect::Clear);
        let mut sequence = 1;
        let mut request = Request {
            bar: Bar {
                hwnd,
                pid: crate::platform::window_pid(hwnd),
                primary: true,
            },
            style: clear,
            tag: 0,
            sent: Instant::now(),
            observed: false,
        };
        request.publish(clear, &mut sequence).unwrap();
        // Stopping before setup answered must not wait for a nonexistent DLL.
        assert!(request.restored(&mut sequence, true));
        let old = request.tag;
        assert!(write(hwnd, REPLY, old));
        let edited = Style {
            rgba: [0, 0, 0, 60],
            ..clear
        };
        request.publish(edited, &mut sequence).unwrap();
        assert!(!request.restored(&mut sequence, true));
        let system = request.tag;
        assert_eq!(Style::unpack(read(hwnd, REQUEST)), Some(SYSTEM_STYLE));
        assert_ne!(read(hwnd, PULSE), 0);
        for reply in [old, system | wire::FAILURE, system] {
            assert!(write(hwnd, REPLY, reply));
            assert!(write(hwnd, UPDATED, now()));
            assert_eq!(request.restored(&mut sequence, false), reply == system);
            assert_eq!(request.tag, system);
        }
        // Another owner must never receive our reset or lose its request.
        assert!(write(hwnd, REQUEST, old));
        assert!(request.restored(&mut sequence, true));
        assert_eq!(read(hwnd, REQUEST), old);
        for key in [REQUEST, PULSE, UPDATED, REPLY] {
            write(hwnd, key, 0);
        }
    }
}
