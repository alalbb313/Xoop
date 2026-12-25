//! Use the shell's registered PowerPoint / WPS document handler. Office owns
//! Protected View, prompts, and starting or ending the show. Xoop only moves
//! its own canvas and delivers page keys to a verified slideshow window.
use super::*;
use std::{
    os::windows::ffi::OsStrExt,
    path::{Component, Prefix},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    },
    Storage::FileSystem::GetDriveTypeW,
    System::{
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::{
        Input::KeyboardAndMouse::{IsWindowEnabled, VK_NEXT, VK_PRIOR},
        Shell::{
            ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_EXECUTABLE, AssocQueryStringW, SEE_MASK_NOASYNC,
            SHELLEXECUTEINFOW, ShellExecuteExW,
        },
        WindowsAndMessaging::*,
    },
};

#[derive(Default)]
pub(super) struct Presentation {
    waiting: Option<Opening>,
    active: Option<Active>,
    lowered: bool,
    check: Option<Instant>,
}

struct Opening {
    existing: Vec<Show>,
    result: Option<mpsc::Receiver<bool>>,
    deadline: Instant,
}

struct Active {
    target: Show,
    live: bool,
    affinity: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Show {
    window: usize,
    pid: u32,
    thread: u32,
}

#[derive(PartialEq, Eq, Debug)]
enum Office {
    PowerPoint,
    Wps,
}

fn office(path: &str) -> Option<Office> {
    match path
        .rsplit(['\\', '/'])
        .next()?
        .to_ascii_lowercase()
        .as_str()
    {
        "powerpnt.exe" => Some(Office::PowerPoint),
        "wpp.exe" | "wps.exe" => Some(Office::Wps),
        _ => None,
    }
}

fn local_drive(path: &std::path::Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return false;
    };
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    path.is_absolute()
        && !path.components().any(|c| matches!(c, Component::Normal(name) if name.encode_wide().any(|v| v == 0 || v == b':' as u16)))
        && matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6)
}

fn shell_open(path: &std::path::Path) -> bool {
    // Reject shares, alternate data streams, disguised shortcuts and links
    // whose resolved target isn't a local deck of the selected type.
    if !deck(path) || !local_drive(path) {
        return false;
    }
    let Ok(real) = path.canonicalize() else {
        return false;
    };
    if !local_drive(&real) || !real.is_file() || real.extension() != path.extension() {
        return false;
    }
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    let suffix: Vec<u16> = format!(".{ext}\0").encode_utf16().collect();
    let mut verb = windows_sys::w!("show");
    let registered = |verb| {
        let mut buffer = [0u16; 2048];
        let mut len = buffer.len() as u32;
        let result = unsafe {
            AssocQueryStringW(
                ASSOCF_INIT_IGNOREUNKNOWN,
                ASSOCSTR_EXECUTABLE,
                suffix.as_ptr(),
                verb,
                buffer.as_mut_ptr(),
                &mut len,
            )
        };
        result == 0
            && office(&String::from_utf16_lossy(
                &buffer[..buffer.iter().position(|v| *v == 0).unwrap_or(0)],
            ))
            .is_some()
    };
    if !registered(verb) {
        verb = windows_sys::w!("open");
        if !registered(verb) {
            return false;
        }
    }
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: verb,
        lpFile: file.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) != 0 }
}

fn matches_show(app: Office, class: &str, untitled: bool, borderless: bool) -> bool {
    class.eq_ignore_ascii_case("screenClass")
        || (app == Office::Wps
            && untitled
            && borderless
            && (class.starts_with("Qt") || class.eq_ignore_ascii_case("QWidget")))
}

fn inspect(hwnd: HWND) -> Option<Show> {
    if hwnd.is_null()
        || unsafe {
            IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || IsWindowEnabled(hwnd) == 0
        }
    {
        return None;
    }
    let mut name = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    let class = String::from_utf16_lossy(&name[..n.max(0) as usize]);
    let untitled = unsafe { GetWindowTextLengthW(hwnd) == 0 };
    let borderless = unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION == 0 };
    if !matches_show(Office::Wps, &class, untitled, borderless) {
        return None;
    }
    let mut rect = RECT::default();
    let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut cloaked = 0u32;
    if unsafe {
        GetWindowRect(hwnd, &mut rect) == 0
            || GetMonitorInfoW(mon, &mut info) == 0
            || DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as _, (&raw mut cloaked).cast(), 4) != 0
    } || cloaked != 0
    {
        return None;
    }
    let m = info.rcMonitor;
    if rect.left > m.left + 2
        || rect.top > m.top + 2
        || rect.right < m.right - 2
        || rect.bottom < m.bottom - 2
    {
        return None;
    }
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let mut path = [0u16; 2048];
    let mut n = path.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut n) };
    unsafe { CloseHandle(process) };
    if ok == 0 {
        return None;
    }
    let app = office(&String::from_utf16_lossy(&path[..n as usize]))?;
    matches_show(app, &class, untitled, borderless).then_some(Show {
        window: hwnd as usize,
        pid,
        thread,
    })
}

fn shows() -> Vec<Show> {
    unsafe extern "system" fn collect(hwnd: HWND, data: isize) -> i32 {
        if let Some(window) = inspect(hwnd) {
            unsafe { &mut *(data as *mut Vec<Show>) }.push(window);
        }
        1
    }
    let mut all = Vec::new();
    unsafe {
        EnumWindows(Some(collect), (&raw mut all) as isize);
    }
    all
}

// Do not send keys to a still-running show hidden behind an editor or
// another application. Test a point on the show's own display, ignoring
// our always-on-top whiteboard and transparent overlays.
fn exposed(target: Show, board: usize) -> bool {
    let hwnd = target.window as HWND;
    let mut bounds = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut bounds) } == 0 {
        return false;
    }
    let x = bounds.left + (bounds.right - bounds.left) / 2;
    let y = bounds.top + (bounds.bottom - bounds.top) / 2;
    let mut top = unsafe { GetTopWindow(std::ptr::null_mut()) };
    for _ in 0..512 {
        if top.is_null() {
            return false;
        }
        if top == hwnd {
            return true;
        }
        let mut r = RECT::default();
        let mut cloaked = 0u32;
        if top as usize != board
            && unsafe {
                IsWindowVisible(top) != 0
                    && IsIconic(top) == 0
                    && GetWindowLongW(top, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT == 0
                    && GetWindowRect(top, &mut r) != 0
                    && x >= r.left
                    && x < r.right
                    && y >= r.top
                    && y < r.bottom
                    && (DwmGetWindowAttribute(
                        top,
                        DWMWA_CLOAKED as _,
                        (&raw mut cloaked).cast(),
                        4,
                    ) != 0
                        || cloaked == 0)
            }
        {
            return false;
        }
        top = unsafe { GetWindow(top, GW_HWNDNEXT) };
    }
    false
}

fn set_topmost(board: usize, top: bool) -> bool {
    board != 0
        && unsafe {
            SetWindowPos(
                board as HWND,
                if top { HWND_TOPMOST } else { HWND_NOTOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            ) != 0
        }
}

impl Board {
    pub(super) fn showing_deck(&self) -> bool {
        self.backdrop.presentation.active.is_some() || self.backdrop.presentation.waiting.is_some()
    }

    pub(in crate::desktop::board) fn stop_presentation(&mut self) {
        let state = std::mem::take(&mut self.backdrop.presentation);
        if state.lowered {
            set_topmost(self.mounted, true);
        }
        if let Some(active) = state.active {
            self.media_live();
            self.live = active.live;
            unsafe {
                SetWindowDisplayAffinity(self.mounted as HWND, active.affinity);
            }
        }
        if state.waiting.is_some() {
            self.copy_error = None;
        }
    }

    pub(super) fn open_presentation(&mut self, ui: &mut Ui<'_>, path: PathBuf) {
        self.stop_presentation();
        let existing = shows();
        if !set_topmost(self.mounted, false) {
            self.copy_error = Some(tr("无法打开演示文稿").into());
            return;
        }
        self.backdrop.presentation.lowered = true;
        let (tx, rx) = mpsc::channel();
        let wake = ui.waker();
        let started = std::thread::Builder::new()
            .name("Xoop open presentation".into())
            .spawn(move || {
                let opened =
                    unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) } >= 0 && {
                        let result = shell_open(&path);
                        unsafe { CoUninitialize() };
                        result
                    };
                if tx.send(opened).is_ok() {
                    wake.wake();
                }
            });
        if started.is_err() {
            self.stop_presentation();
            self.copy_error = Some(tr("无法打开演示文稿").into());
            return;
        }
        self.backdrop.presentation.waiting = Some(Opening {
            existing,
            result: Some(rx),
            deadline: Instant::now() + Duration::from_secs(120),
        });
        self.copy_error = Some(tr("请在 PowerPoint 或 WPS 中开始放映").into());
        ui.request_repaint_after(Duration::from_millis(300));
    }

    fn bind_presentation(&mut self, ui: &mut Ui<'_>, show: Show) {
        self.stop_presentation();
        let hwnd = self.mounted as HWND;
        // The original canvas can already be excluded (desktop mode with
        // a picture on top). A query may fail on a non-layered surface.
        let mut affinity = if self.live || self.backdrop.original.as_ref().is_some_and(|o| o.1) {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        let mut current = 0;
        if unsafe { GetWindowDisplayAffinity(hwnd, &mut current) } != 0 {
            affinity = current;
        }
        if hwnd.is_null()
            || inspect(show.window as HWND) != Some(show)
            || !exposed(show, self.mounted)
            || !capture::exclude_overlay(hwnd)
        {
            self.copy_error = Some(tr("未找到放映窗口").into());
            return;
        }
        self.media_live();
        self.backdrop.paths.clear();
        self.backdrop.page = 0;
        self.backdrop.state.new_deck(0);
        self.backdrop.presentation.active = Some(Active {
            target: show,
            live: self.live,
            affinity,
        });
        self.live = true;
        self.copy_error = None;
        ui.request_repaint_after(Duration::from_millis(500));
    }

    pub(super) fn attach_presentation(&mut self, ui: &mut Ui<'_>) {
        // Never guess if multiple shows are running on different displays.
        if let [show] = shows().as_slice() {
            self.bind_presentation(ui, *show);
        } else {
            self.copy_error = Some(tr("未找到放映窗口").into());
        }
    }

    pub(super) fn poll_presentation(&mut self, ui: &mut Ui<'_>) {
        let state = &mut self.backdrop.presentation;
        let now = Instant::now();
        if let Some(next) = state.check
            && next > now
        {
            ui.request_repaint_after(next - now);
            return;
        }
        if let Some(active) = &state.active {
            if inspect(active.target.window as HWND) != Some(active.target) {
                self.stop_presentation();
                return;
            }
        } else if let Some(opening) = &mut state.waiting {
            let failed = match opening.result.as_ref().map(mpsc::Receiver::try_recv) {
                Some(Ok(true)) => {
                    opening.result = None;
                    false
                }
                Some(Ok(false) | Err(mpsc::TryRecvError::Disconnected)) => true,
                _ => false,
            };
            if failed || now >= opening.deadline {
                state.waiting = None;
                self.copy_error = Some(
                    tr(if failed {
                        "无法打开演示文稿"
                    } else {
                        "未找到放映窗口"
                    })
                    .into(),
                );
            } else if opening.result.is_none()
                && let Some(show) = inspect(unsafe { GetForegroundWindow() })
                && !opening.existing.contains(&show)
            {
                self.bind_presentation(ui, show);
                return;
            }
        } else if state.lowered {
            // Do not cover an Office dialog merely because our timeout elapsed.
            if unsafe { GetForegroundWindow() } as usize == self.mounted {
                self.stop_presentation();
                return;
            }
        } else {
            return;
        }
        let delay = Duration::from_millis(400);
        state.check = Some(now + delay);
        ui.request_repaint_after(delay);
    }

    pub(super) fn turn_presentation(&mut self, ui: &mut Ui<'_>, next: bool) -> bool {
        if self.backdrop.presentation.waiting.is_some() {
            return true;
        }
        if self.backdrop.presentation.active.is_none() && self.live && !self.whiteboard_active() {
            if let [show] = shows().as_slice() {
                self.bind_presentation(ui, *show);
            }
        }
        let Some(active) = self.backdrop.presentation.active.as_ref() else {
            return false;
        };
        let hwnd = active.target.window as HWND;
        if inspect(hwnd) != Some(active.target) {
            self.stop_presentation();
            return true;
        }
        if unsafe { GetForegroundWindow() } as usize != self.mounted
            || !exposed(active.target, self.mounted)
        {
            return true;
        }
        let key = if next { VK_NEXT } else { VK_PRIOR };
        let scan = if next { 0x51 } else { 0x49 };
        let bits = 1 | (scan << 16) | (1 << 24);
        if unsafe {
            PostMessageW(hwnd, WM_KEYDOWN, key as usize, bits) == 0
                || PostMessageW(hwnd, WM_KEYUP, key as usize, bits | (3u32 << 30) as isize) == 0
        } {
            self.copy_error = Some(tr("操作失败").into());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_presenters_can_supply_a_show() {
        assert_eq!(office(r"C:\Office\POWERPNT.EXE"), Some(Office::PowerPoint));
        assert_eq!(office("D:/Kingsoft/wpp.exe"), Some(Office::Wps));
        assert_eq!(office("wps.exe"), Some(Office::Wps));
        for other in [
            "wscript.exe",
            "my-powerpnt.exe",
            "wps.exe.bak",
            "notepad.exe",
            "",
        ] {
            assert_eq!(office(other), None);
        }
    }

    #[test]
    fn editing_windows_and_ambiguous_classes_are_excluded() {
        use Office::*;
        assert!(matches_show(PowerPoint, "SCREENCLASS", false, false));
        assert!(!matches_show(PowerPoint, "PPTFrameClass", true, true));
        assert!(!matches_show(PowerPoint, "Qt5QWindowIcon", true, true));
        assert!(matches_show(Wps, "Qt5QWindowIcon", true, true));
        assert!(matches_show(Wps, "QWidget", true, true));
        assert!(!matches_show(Wps, "Qt5QWindowIcon", false, true));
        assert!(!matches_show(Wps, "Qt5QWindowIcon", true, false));
        assert!(!matches_show(Wps, "#32770", true, true));
    }

    #[test]
    fn nonlocal_paths_and_alternate_streams_never_go_to_the_shell() {
        for name in [
            r"\\host\share\demo.pptx",
            r"\\?\UNC\host\share\show.pps",
            r"D:\files\note.txt:deck.pptx",
            r"C:show.ppt",
            r"\show.ppt",
            r"show.pptx",
        ] {
            assert!(!local_drive(std::path::Path::new(name)));
        }
    }
}
