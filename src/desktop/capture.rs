//! Local desktop tools. GDI handles stay on the creating thread. Each DXGI
//! output serializes access to its reusable device and immediate context.
pub(super) mod animation;
mod gif;
#[cfg(windows)]
mod hdr;
#[cfg(windows)]
pub(super) use hdr::discard_pending_frames;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(super) use unix::{
    Capture, clip_to_desktop, cursor_image, desktop_rect, exclude_overlay, focused,
};
#[cfg(unix)]
use unix::{system_read, top_level_frames};
pub(super) mod ink;
#[cfg_attr(unix, path = "capture/ffmpeg.rs")]
pub(super) mod mp4;
mod ocr_geometry;
#[cfg(all(test, xoop_ppocr))]
mod ondemand;
pub(super) use ocr_geometry::{OcrRegion, Quad};
mod picker;
mod quality;
pub(super) use quality::{Quality, animation_delay};
mod stitch;
pub(super) use picker::Picker;
pub(super) use stitch::{Page, Patch};

#[cfg(any(windows, test))]
use anyhow::Context;
use anyhow::{Result, ensure};
use image::RgbaImage;
#[cfg(windows)]
use std::{ffi::c_void, ptr::null_mut, slice};
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    thread::{self, JoinHandle},
    time::Duration,
};
#[cfg(windows)]
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
#[cfg(windows)]
use windows_sys::Win32::Graphics::Gdi::*;

pub(super) struct Shot {
    pub x: i32,
    pub y: i32,
    pub rgba: RgbaImage,
}

type WindowFrame = (i32, i32, i32, i32);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WindowHit {
    pub(super) frame: WindowFrame,
    pub(super) hwnd: usize,
    pub(super) pid: u32,
}

thread_local! {
    // The pixels stay frozen while the selector is open. Freeze the same
    // top-level geometry once instead of crossing into DWM on every move.
    static FRAMES: std::cell::RefCell<Option<Vec<WindowHit>>> = const {
        std::cell::RefCell::new(None)
    };
}

fn hit_frame(frames: &[WindowHit], x: i32, y: i32) -> Option<WindowHit> {
    frames.iter().copied().find(|window| {
        let (l, t, r, b) = window.frame;
        l <= x && x < r && t <= y && y < b
    })
}

#[cfg(windows)]
fn top_level_frames() -> Vec<WindowHit> {
    use crate::platform::{class_name, cloaked, visible, window_pid};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GWL_EXSTYLE, GetLayeredWindowAttributes, GetWindowLongW, LWA_ALPHA,
            WS_EX_LAYERED, WS_EX_TRANSPARENT,
        },
    };

    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
        if !visible(hwnd) {
            return 1;
        }
        let pid = window_pid(hwnd);
        // The overlay does not exist when the snapshot is taken. Visible
        // settings, editor and pin windows are valid capture targets too.
        if pid == 0 {
            return 1;
        }
        // EnumWindows calls synchronously, in top-level Z order. Query only
        // metadata; never send hit-test messages to potentially hung apps.
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if style & WS_EX_TRANSPARENT != 0
                || matches!(
                    class_name(hwnd).as_str(),
                    "Progman"
                        | "WorkerW"
                        | "Shell_TrayWnd"
                        | "Shell_SecondaryTrayWnd"
                        | "SysShadow"
                        | "tooltips_class32"
                )
                || cloaked(hwnd)
            {
                return 1;
            }
            if style & WS_EX_LAYERED != 0 {
                let (mut alpha, mut flags) = (0u8, 0u32);
                if GetLayeredWindowAttributes(hwnd, null_mut(), &mut alpha, &mut flags) != 0
                    && flags & LWA_ALPHA != 0
                    && alpha == 0
                {
                    return 1;
                }
            }
            if let Some(frame) = frame_of(hwnd) {
                let frames = &mut *(data as *mut Vec<WindowHit>);
                frames.push(WindowHit {
                    frame,
                    hwnd: hwnd as usize,
                    pid,
                });
            }
        }
        1
    }
    let mut frames = Vec::new();
    unsafe {
        EnumWindows(Some(collect), (&raw mut frames) as LPARAM);
    }
    frames
}

// Read on the owner thread. Keep the full DWM frame and identity even when
// the picker displays just the visible fragment on one of several monitors.
pub(super) fn window_hit(x: i32, y: i32) -> Option<WindowHit> {
    FRAMES.with_borrow(|frames| hit_frame(frames.as_deref().unwrap_or_default(), x, y))
}

#[cfg(target_os = "macos")]
pub(crate) fn recording_client_at(x: i32, y: i32, recorder: usize) -> Option<(i32, u32)> {
    client_below_recorder(&top_level_frames(), x, y, recorder)
}

#[cfg(any(test, target_os = "macos"))]
fn client_below_recorder(
    frames: &[WindowHit],
    x: i32,
    y: i32,
    recorder: usize,
) -> Option<(i32, u32)> {
    let hit = frames.iter().find(|win| {
        let (l, t, r, b) = win.frame;
        win.hwnd != recorder && l <= x && x < r && t <= y && y < b
    })?;
    // Never tunnel through another Xoop surface (settings, pin, dialog).
    (hit.pid > 0 && hit.pid != std::process::id()).then_some((hit.pid as i32, hit.hwnd as u32))
}

#[test]
fn recording_skips_only_the_board_and_never_tunnels_through_settings() {
    let own = std::process::id();
    let client = if own == 21 { 22 } else { 21 };
    let board = WindowHit {
        frame: (-700, 0, 500, 300),
        hwnd: 3,
        pid: own,
    };
    let settings = WindowHit {
        frame: (-400, 0, 100, 200),
        hwnd: 5,
        pid: own,
    };
    let document = WindowHit {
        hwnd: 7,
        pid: client,
        ..board
    };
    let frames = [board, settings, document];
    assert_eq!(
        client_below_recorder(&frames, -650, 88, 3),
        Some((client as i32, 7))
    );
    assert_eq!(client_below_recorder(&frames, -380, 88, 3), None);
    assert_eq!(client_below_recorder(&frames, -650, 88, 9), None);
    assert_eq!(client_below_recorder(&frames, 500, 12, 3), None);
}

#[cfg(target_os = "linux")]
pub(super) use unix::live_hit;

#[cfg(target_os = "macos")]
pub(super) fn live_hit(x: i32, y: i32) -> Option<WindowHit> {
    top_level_frames().into_iter().find(|win| {
        let (l, t, r, b) = win.frame;
        win.pid != std::process::id() && l <= x && x < r && t <= y && y < b
    })
}

// Draw on black and white to recover unpremultiplied RGBA for both
// alpha icons and the AND/XOR masks used by monochrome system cursors.
#[cfg(any(windows, test))]
fn cursor_pixel(dark: &[u8], light: &[u8]) -> image::Rgba<u8> {
    let transmission = (0..3)
        .map(|i| u32::from(light[i].saturating_sub(dark[i])))
        .sum::<u32>();
    let alpha = 255 - (transmission + 1) / 3;
    if alpha == 0 {
        return image::Rgba([0; 4]);
    }
    let channel = |value: u8| ((u32::from(value) * 255 + alpha / 2) / alpha).min(255) as u8;
    image::Rgba([
        channel(dark[2]),
        channel(dark[1]),
        channel(dark[0]),
        alpha as u8,
    ])
}

#[cfg(windows)]
pub(super) fn cursor_image() -> Option<(i32, i32, RgbaImage)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSOR_SUPPRESSED, CURSORINFO, GetCursorInfo, GetIconInfo, ICONINFO,
    };
    // GetCursorInfo lends the cursor; GetIconInfo transfers both bitmap copies.
    struct Icon(ICONINFO);
    impl Drop for Icon {
        fn drop(&mut self) {
            for bitmap in [self.0.hbmColor, self.0.hbmMask] {
                if !bitmap.is_null() {
                    unsafe {
                        DeleteObject(bitmap);
                    }
                }
            }
        }
    }
    let mut cursor = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetCursorInfo(&mut cursor) == 0
            || cursor.hCursor.is_null()
            || cursor.flags & (CURSOR_SHOWING | CURSOR_SUPPRESSED) != CURSOR_SHOWING
        {
            return None;
        }
        let mut icon = Icon(ICONINFO::default());
        if GetIconInfo(cursor.hCursor, &mut icon.0) == 0 {
            return None;
        }
        let mono = icon.0.hbmColor.is_null();
        let bitmap = if mono {
            icon.0.hbmMask
        } else {
            icon.0.hbmColor
        };
        let mut meta = BITMAP::default();
        if bitmap.is_null()
            || GetObjectW(bitmap, size_of::<BITMAP>() as i32, (&raw mut meta).cast()) == 0
        {
            return None;
        }
        let w = meta.bmWidth;
        // Monochrome mask bitmaps stack the AND mask atop the XOR mask.
        let h = if mono {
            meta.bmHeight / 2
        } else {
            meta.bmHeight
        };
        let x = cursor
            .ptScreenPos
            .x
            .checked_sub(i32::try_from(icon.0.xHotspot).ok()?)?;
        let y = cursor
            .ptScreenPos
            .y
            .checked_sub(i32::try_from(icon.0.yHotspot).ok()?)?;
        Some((x, y, icon_rgba(cursor.hCursor, w, h)?))
    }
}

/// Render a borrowed cursor or application icon, preserving its mask and alpha.
#[cfg(windows)]
pub(super) fn icon_rgba(
    icon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    w: i32,
    h: i32,
) -> Option<RgbaImage> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{DI_NOMIRROR, DI_NORMAL, DrawIconEx};
    if icon.is_null() || !(1..=1024).contains(&w) || !(1..=1024).contains(&h) {
        return None;
    }
    unsafe {
        // Use the DIB as a private drawing surface only. No desktop blit.
        let canvas = Gdi::new([0, 0, w, h * 2], [w, h * 2]).ok()?;
        for (row, background) in [(0, BLACKNESS), (h, WHITENESS)] {
            if PatBlt(canvas.dc, 0, row, w, h, background) == 0
                || DrawIconEx(
                    canvas.dc,
                    0,
                    row,
                    icon,
                    w,
                    h,
                    0,
                    null_mut(),
                    DI_NORMAL | DI_NOMIRROR,
                ) == 0
            {
                return None;
            }
        }
        if GdiFlush() == 0 {
            return None;
        }
        let bytes = (w * h * 4) as usize;
        let (dark, light) =
            slice::from_raw_parts(canvas.pixels.cast::<u8>(), bytes * 2).split_at(bytes);
        let image = RgbaImage::from_fn(w as u32, h as u32, |col, row| {
            let at = (col + row * w as u32) as usize * 4;
            cursor_pixel(&dark[at..at + 4], &light[at..at + 4])
        });
        Some(image)
    }
}

// The last screen rectangle is in physical desktop pixels. Displays can
// move or disappear between captures, and signed coordinates can be negative.
fn intersect_rect(a: [i32; 4], b: [i32; 4]) -> Option<[i32; 4]> {
    let [x, y, w, h] = a.map(i64::from);
    let [l, t, bw, bh] = b.map(i64::from);
    let (left, top) = (x.max(l), y.max(t));
    let (right, bottom) = ((x + w).min(l + bw), (y + h).min(t + bh));
    (right > left && bottom > top).then_some([
        left as i32,
        top as i32,
        (right - left) as i32,
        (bottom - top) as i32,
    ])
}

#[cfg(windows)]
pub(super) fn desktop_rect() -> [i32; 4] {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    [
        SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
        SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN,
    ]
    .map(|index| unsafe { GetSystemMetrics(index) })
}

#[cfg(windows)]
pub(super) fn clip_to_desktop(rect: [i32; 4]) -> Option<[i32; 4]> {
    let rect = intersect_rect(rect, desktop_rect())?;
    // The virtual bounding rectangle can contain gaps between displays.
    let [x, y, w, h] = rect;
    let r = windows_sys::Win32::Foundation::RECT {
        left: x,
        top: y,
        right: x.checked_add(w)?,
        bottom: y.checked_add(h)?,
    };
    (!unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) }.is_null()).then_some(rect)
}

#[cfg(windows)]
pub(super) fn frame_of(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<WindowFrame> {
    use windows_sys::Win32::{
        Foundation::RECT,
        Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        UI::WindowsAndMessaging::GetWindowRect,
    };
    // DWM excludes invisible resize margins and uses physical pixels.
    let mut r = RECT::default();
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut r).cast(),
            size_of::<RECT>() as u32,
        )
    };
    if (hr < 0 || r.right <= r.left || r.bottom <= r.top)
        && unsafe { GetWindowRect(hwnd, &mut r) } == 0
    {
        return None;
    }
    (r.right > r.left && r.bottom > r.top).then_some((r.left, r.top, r.right, r.bottom))
}

#[cfg(windows)]
pub(super) fn focused(owner: usize) -> Option<[i32; 4]> {
    use crate::platform::{class_name, cloaked, visible, window_pid};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let hwnd = unsafe { GetForegroundWindow() };
    let pid = window_pid(hwnd);
    if pid == 0
        || (pid == std::process::id() && hwnd as usize != owner)
        || !visible(hwnd)
        || cloaked(hwnd)
        || matches!(
            class_name(hwnd).as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        )
    {
        return None;
    }
    let (l, t, r, b) = frame_of(hwnd)?;
    clip_to_desktop([l, t, r.checked_sub(l)?, b.checked_sub(t)?])
}

// The whole desktop is read once per interactive capture. Only owned bytes
// and geometry cross threads. No live GDI resources escape the worker.
pub(super) struct Frozen {
    shot: Shot,
    frames: Vec<WindowHit>,
    cursor: Option<(i32, i32, RgbaImage)>,
}

impl Frozen {
    pub(super) fn activate(self) -> (Shot, Option<(i32, i32, RgbaImage)>) {
        FRAMES.with_borrow_mut(|current| *current = Some(self.frames));
        (self.shot, self.cursor)
    }
}

pub(super) fn freeze(whiteboard: bool, include_cursor: bool, black: bool) -> Result<Frozen> {
    let rect = desktop_rect();
    let [x, y, _, _] = rect;
    let cursor = if include_cursor { cursor_image() } else { None };
    let rgba = if whiteboard {
        let [w, h] = output_size(rect, None)?;
        RgbaImage::from_pixel(
            w as u32,
            h as u32,
            image::Rgba(if black { [0, 0, 0, 255] } else { [255; 4] }),
        )
    } else {
        region(rect)?
    };
    let frames = if whiteboard {
        Vec::new()
    } else {
        top_level_frames()
    };
    Ok(Frozen {
        shot: Shot { x, y, rgba },
        frames,
        cursor,
    })
}

// Before Windows 10 2004 WDA_EXCLUDEFROMCAPTURE can succeed while
// painting a black rectangle. An unsupported live canvas uses the whiteboard.
#[cfg(windows)]
pub(super) fn exclude_overlay(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::{
        System::SystemInformation::OSVERSIONINFOW,
        UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE},
    };
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
    }
    static SUPPORTED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let mut version = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as _,
            ..Default::default()
        };
        (unsafe { RtlGetVersion(&mut version) } == 0) && version.dwBuildNumber >= 19041
    });
    *SUPPORTED && (unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } != 0)
}

pub(super) fn region(rect: [i32; 4]) -> Result<RgbaImage> {
    Capture::new(rect, None)?.frame()
}

const MAX_DURATION: Duration = Duration::from_secs(600);
const MAX_BYTES: u64 = 256 << 20;

pub(super) struct Recorder {
    cancel: Sender<()>,
    worker: Option<JoinHandle<Result<()>>>,
}

impl Recorder {
    pub(super) fn start_with_options(
        rect: [i32; 4],
        path: &Path,
        cfg: super::ToolsConfig,
    ) -> Result<Self> {
        let video = path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("mp4"));
        let (name, quality) = if video {
            ("Xoop MP4", Quality::configured(&cfg))
        } else {
            (
                "Xoop animation",
                Quality::animation(cfg.gif_quality, cfg.gif_fps),
            )
        };
        let path = path.to_owned();
        Self::spawn(name, move |stop, started| {
            let mut capture = Capture::new(rect, Some(quality))?;
            ensure!(!path.try_exists()?, "录屏文件已存在");
            if video {
                mp4::run(&mut capture, &path, quality, stop, started)
            } else {
                gif::record(&path, stop, started, quality.interval(), || capture.frame())
            }
        })
    }

    // Both encoders acknowledge startup only after accepting the first
    // frame. On failure, join the worker to return its original error.
    fn spawn(
        name: &str,
        run: impl FnOnce(Receiver<()>, SyncSender<()>) -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        let (cancel, stop) = mpsc::channel();
        let (started, ready) = mpsc::sync_channel(0);
        let worker = thread::Builder::new()
            .name(name.into())
            .spawn(move || run(stop, started))?;
        let mut recording = Self {
            cancel,
            worker: Some(worker),
        };
        if ready.recv().is_err() {
            recording.finish()?;
            anyhow::bail!("录屏启动失败");
        }
        Ok(recording)
    }

    pub(super) fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            let _ = self.cancel.send(());
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("录屏线程意外退出"))??;
        }
        Ok(())
    }

    pub(super) fn stop(mut self) -> Result<()> {
        self.finish()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(windows)]
pub(super) struct Capture {
    rect: [i32; 4],
    output: [i32; 2],
    hdr: hdr::Reader,
    gdi: Option<Gdi>,
}

#[cfg(windows)]
impl Capture {
    pub(super) fn new(rect: [i32; 4], recording: Option<Quality>) -> Result<Self> {
        Ok(Self {
            rect,
            output: output_size(rect, recording)?,
            hdr: Default::default(),
            gdi: None,
        })
    }

    fn bgra(&mut self) -> Result<&[u8]> {
        if self.hdr.read(self.rect, self.output) {
            return Ok(&self.hdr.pixels);
        }
        let gdi = match &mut self.gdi {
            Some(gdi) => gdi,
            slot => slot.insert(Gdi::new(self.rect, self.output)?),
        };
        gdi.bgra()
    }

    pub(super) fn frame(&mut self) -> Result<RgbaImage> {
        let [w, h] = self.output;
        opaque_frame(w as u32, h as u32, self.bgra()?)
    }
}

// Reuse the same DIB and device contexts for every frame of a recording.
#[cfg(windows)]
struct Gdi {
    desktop: HDC,
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pixels: *mut c_void,
    rect: [i32; 4],
    output: [i32; 2],
}

#[cfg(windows)]
impl Drop for Gdi {
    fn drop(&mut self) {
        // The memory DC must release the selected bitmap before deletion.
        // This also handles partially initialized captures on every error path.
        unsafe {
            if !self.old.is_null() && self.old as isize != -1 {
                SelectObject(self.dc, self.old);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.desktop.is_null() {
                ReleaseDC(null_mut(), self.desktop);
            }
        }
    }
}

fn output_size([x, y, w, h]: [i32; 4], recording: Option<Quality>) -> Result<[i32; 2]> {
    ensure!(
        w > 0
            && h > 0
            && i64::from(w) * i64::from(h) <= 64_000_000
            && x.checked_add(w).is_some()
            && y.checked_add(h).is_some(),
        "截图区域大小无效"
    );
    Ok(recording.map_or([w, h], |q| q.dimensions([w, h])))
}

#[cfg(windows)]
impl Gdi {
    fn new(rect: [i32; 4], [w, h]: [i32; 2]) -> Result<Self> {
        let mut this = Self {
            desktop: null_mut(),
            dc: null_mut(),
            bitmap: null_mut(),
            old: null_mut(),
            pixels: null_mut(),
            rect,
            output: [w, h],
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // Negative biHeight produces top-down rows. The 32-bit DIB has no
        // extra row padding; GDI owns the buffer until DeleteObject.
        unsafe {
            this.desktop = GetDC(null_mut());
            ensure!(!this.desktop.is_null(), "无法访问屏幕");
            this.dc = CreateCompatibleDC(this.desktop);
            ensure!(!this.dc.is_null(), "无法创建截图上下文");
            this.bitmap = CreateDIBSection(
                this.desktop,
                &info,
                DIB_RGB_COLORS,
                &mut this.pixels,
                null_mut(),
                0,
            );
            ensure!(
                !this.bitmap.is_null() && !this.pixels.is_null(),
                "无法分配截图内存"
            );
            this.old = SelectObject(this.dc, this.bitmap);
            ensure!(
                !this.old.is_null() && this.old as isize != -1,
                "无法创建截图位图"
            );
            if [w, h] != rect[2..] {
                ensure!(SetStretchBltMode(this.dc, HALFTONE) != 0, "无法缩放画面");
                SetBrushOrgEx(this.dc, 0, 0, null_mut());
            }
        }
        Ok(this)
    }

    fn blit(&mut self, operation: ROP_CODE) -> bool {
        let [x, y, src_w, src_h] = self.rect;
        let [w, h] = self.output;
        unsafe {
            let copied = if [w, h] == [src_w, src_h] {
                BitBlt(self.dc, 0, 0, w, h, self.desktop, x, y, operation)
            } else {
                StretchBlt(
                    self.dc,
                    0,
                    0,
                    w,
                    h,
                    self.desktop,
                    x,
                    y,
                    src_w,
                    src_h,
                    operation,
                )
            };
            let flushed = GdiFlush();
            copied != 0 && flushed != 0
        }
    }

    fn bgra(&mut self) -> Result<&[u8]> {
        let [w, h] = self.output;
        // Some display drivers reject the layered-window flag. Retry with
        // the basic raster operation only when the first copy actually fails.
        ensure!(
            self.blit(SRCCOPY | CAPTUREBLT) || self.blit(SRCCOPY),
            "无法读取屏幕画面"
        );
        // The DIB has exactly w*h 4-byte pixels. Both paths flush GDI before
        // reading. The returned borrow cannot span the next mutable blit.
        unsafe {
            Ok(slice::from_raw_parts(
                self.pixels.cast::<u8>(),
                w as usize * h as usize * 4,
            ))
        }
    }
}

#[cfg(any(windows, test))]
fn opaque_frame(w: u32, h: u32, bgra: &[u8]) -> Result<RgbaImage> {
    // BI_RGB does not define the high byte. Treating it as alpha would
    // make valid captured pixels invisible in PNG-aware applications.
    let mut bytes = bgra.to_vec();
    for pixel in bytes.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    RgbaImage::from_raw(w, h, bytes).context("截图尺寸无效")
}

mod orientation;
#[cfg(xoop_ppocr)]
mod tiny;

static OCR_PREFERENCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static OCR_REVISION: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// Passive recognition never downloads assets. Its cached misses become
// stale when a foreground recognition installs a previously missing model.
pub(super) fn ocr_revision() -> usize {
    OCR_REVISION.load(std::sync::atomic::Ordering::Acquire)
}

pub(super) fn ocr_assets_updated() {
    OCR_REVISION.fetch_add(1, std::sync::atomic::Ordering::Release);
}

// Saved IDs must not shift when the build omits the PP models.
pub(crate) const OCR_ENGINES: &[(u8, &str)] = &[
    (0, "自动"),
    #[cfg(windows)]
    (1, "Windows OCR"),
    #[cfg(target_os = "macos")]
    (1, "Apple Vision"),
    #[cfg(target_os = "linux")]
    (1, "Tesseract"),
    #[cfg(xoop_ppocr)]
    (2, "PP-OCRv6 轻量（首次下载）"),
    #[cfg(xoop_ppocr)]
    (3, "PP-OCRv6 标准（首次下载）"),
    #[cfg(any(windows, target_os = "macos"))]
    (4, "Tesseract"),
];

pub(crate) fn ocr_engine_index(value: u8) -> usize {
    // On Linux Tesseract is already the platform engine.
    #[cfg(target_os = "linux")]
    let value = if value == 4 { 1 } else { value };
    OCR_ENGINES
        .iter()
        .position(|&(id, _)| id == value)
        .unwrap_or(0)
}

#[cfg(test)]
#[test]
fn ocr_menu_matches_the_saved_engine_ids() {
    for (index, &(id, _)) in OCR_ENGINES.iter().enumerate() {
        assert_eq!(ocr_engine_index(id), index);
    }
    assert_eq!(ocr_engine_index(255), 0);
    assert_eq!(OCR_ENGINES[ocr_engine_index(4)].1, "Tesseract");
    assert_eq!(
        OCR_ENGINES
            .iter()
            .filter(|&&(_, name)| name == "Tesseract")
            .count(),
        1
    );
    #[cfg(windows)]
    assert_eq!(OCR_ENGINES[1], (1, "Windows OCR"));
    #[cfg(target_os = "macos")]
    assert_eq!(OCR_ENGINES[1], (1, "Apple Vision"));
    #[cfg(target_os = "linux")]
    assert_eq!(ocr_engine_index(4), 1);
    #[cfg(xoop_ppocr)]
    assert_eq!(
        &OCR_ENGINES[2..4],
        &[
            (2, "PP-OCRv6 轻量（首次下载）"),
            (3, "PP-OCRv6 标准（首次下载）")
        ]
    );
    #[cfg(not(xoop_ppocr))]
    assert_eq!((ocr_engine_index(2), ocr_engine_index(3)), (0, 0));
}

pub(super) fn set_ocr_preference(value: u8) {
    // Unknown values follow the same automatic selection shown in settings.
    OCR_PREFERENCE.store(
        OCR_ENGINES[ocr_engine_index(value)].0,
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub(super) fn ocr_preference() -> u8 {
    OCR_PREFERENCE.load(std::sync::atomic::Ordering::Relaxed)
}

pub(super) fn downloading_ocr(preference: u8) -> Option<&'static str> {
    if (preference == 4 || (cfg!(unix) && matches!(preference, 0 | 1)))
        && crate::desktop::runtime::tesseract::downloading()
    {
        return Some("下载中…");
    }
    #[cfg(xoop_ppocr)]
    {
        tiny::models::downloading(preference)
    }
    #[cfg(not(xoop_ppocr))]
    {
        None
    }
}

// Snapshot the engine and recognition language before starting the worker.
// The same crop must be recognized again after either setting changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct OcrOptions {
    pub preference: u8,
    pub locale: &'static str,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            preference: ocr_preference(),
            locale: crate::i18n::active_code(),
        }
    }
}

pub(super) fn ocr(image: &RgbaImage, options: OcrOptions) -> Result<String> {
    ocr_regions(image, options).map(|(text, _)| text)
}

pub(super) fn clipboard_ocr(image: &RgbaImage) -> Result<String> {
    recognize(
        image,
        orientation::Mode::Clipboard,
        None,
        OcrOptions::default(),
    )
}

/// Use the winning candidate's inverse mapping before sampling text and
/// background colors. A reflowed vertical row maps back to its source column.
pub(super) fn ocr_regions(
    image: &RgbaImage,
    options: OcrOptions,
) -> Result<(String, Vec<Option<OcrRegion>>)> {
    mapped_ocr_with(image, false, options)
}

pub(super) fn mapped_ocr(
    image: &RgbaImage,
    automatic: bool,
) -> Result<(String, Vec<Option<OcrRegion>>)> {
    mapped_ocr_with(image, automatic, OcrOptions::default())
}

fn mapped_ocr_with(
    image: &RgbaImage,
    automatic: bool,
    options: OcrOptions,
) -> Result<(String, Vec<Option<OcrRegion>>)> {
    let mut bounds = Vec::new();
    let mode = if automatic {
        orientation::Mode::AutoPin
    } else {
        orientation::Mode::Capture
    };
    let text = recognize(image, mode, Some(&mut bounds), options)?;
    ocr_geometry::clamp_lines(&mut bounds, image.height());
    Ok(ocr_geometry::merge_fragments(
        text,
        bounds,
        image.dimensions(),
    ))
}

#[cfg(any(xoop_ppocr, test))]
fn allow_ppocr(preference: u8, interactive: bool, supported: bool) -> Result<bool> {
    // A manually selected native engine must never pick up a cached model.
    // On unsupported CPUs, explicit foreground requests surface the failure.
    if matches!(preference, 2 | 3) && interactive {
        ensure!(supported, "本机不可用");
    }
    Ok(supported && !matches!(preference, 1 | 4))
}

#[test]
fn explicit_native_ocr_does_not_depend_on_cached_models() {
    for interactive in [true, false] {
        for preference in [1, 4] {
            assert!(!allow_ppocr(preference, interactive, true).unwrap());
        }
        assert!(allow_ppocr(0, interactive, true).unwrap());
        assert!(!allow_ppocr(0, interactive, false).unwrap());
    }
    for preference in [2, 3] {
        assert!(allow_ppocr(preference, true, true).unwrap());
        assert!(allow_ppocr(preference, true, false).is_err());
        assert!(!allow_ppocr(preference, false, false).unwrap());
    }
}

fn recognize(
    image: &RgbaImage,
    mode: orientation::Mode,
    regions: Option<&mut Vec<Option<OcrRegion>>>,
    options: OcrOptions,
) -> Result<String> {
    ensure!(!image.is_empty(), "请先选择文字区域");
    #[cfg(xoop_ppocr)]
    let preference = options.preference;
    #[cfg(xoop_ppocr)]
    let interactive = mode == orientation::Mode::Capture;
    #[cfg(xoop_ppocr)]
    if allow_ppocr(preference, interactive, tiny::supported())? {
        let prefer_system = preference == 0
            && matches!(
                options.locale,
                "ja" | "ko" | "ru" | "th" | "ar" | "uk" | "hi" | "he" | "fa" | "el"
            );
        let system = || {
            let mut mapped = Vec::new();
            let text = system_read(
                image,
                mode,
                regions.is_some().then_some(&mut mapped),
                options,
            )?;
            Ok::<_, anyhow::Error>((text, mapped))
        };
        // A successful yet empty result is conclusive. For system-first
        // languages defer even checking the PP-OCR cache until needed.
        let (text, boxes) = if prefer_system {
            system().or_else(
                |first| match tiny::models::acquire(preference, interactive) {
                    Ok(Some(pack)) => tiny::read(image, &pack).map_err(|_| first),
                    _ => Err(first),
                },
            )?
        } else {
            match tiny::models::acquire(preference, interactive) {
                // Manual recognition honors the selected engine. Automatic
                // requests never install models; see models::acquire.
                Ok(Some(pack)) if preference != 0 => tiny::read(image, &pack)?,
                Ok(Some(pack)) => {
                    tiny::read(image, &pack).or_else(|first| system().map_err(|_| first))?
                }
                Ok(None) => system()?,
                // A portable installation can be offline or read-only. Auto
                // still works with a local system engine. Explicit model choices report
                // their download error so the user can retry or switch.
                Err(first) if preference == 0 => system().map_err(|_| first)?,
                Err(error) => return Err(error),
            }
        };
        ensure!(!text.trim().is_empty(), "未识别到文字");
        if let Some(bounds) = regions {
            *bounds = boxes;
        }
        return Ok(text);
    }
    let text = system_read(image, mode, regions, options)?;
    ensure!(!text.trim().is_empty(), "未识别到文字");
    Ok(text)
}

// Local engines report pixel rectangles in the rotated or scaled input.
// Map them back through the same projection on all three platforms.
fn read_local_lines(
    image: &RgbaImage,
    mode: orientation::Mode,
    regions: Option<&mut Vec<Option<OcrRegion>>>,
    read: impl Fn(&image::GrayImage) -> Result<Vec<(String, [f32; 4])>>,
) -> Result<String> {
    let (text, mapped) = orientation::read_mapped(image, 6144, mode, |gray, projection| {
        let mut lines = Vec::new();
        let mut boxes = Vec::new();
        for (text, rect) in read(gray)? {
            let part = text.trim();
            if part.is_empty() {
                continue;
            }
            lines.push(orientation::tidy(part));
            if regions.is_some() {
                let quad = projection.map(rect, gray.dimensions(), None, image.dimensions());
                boxes.push(OcrRegion::from_quad(quad, image.dimensions()));
            }
        }
        Ok((lines.join("\n"), None, boxes))
    })?;
    if let Some(bounds) = regions {
        *bounds = mapped;
    }
    Ok(text)
}

// Match SystemOcr::tryCreateEngine. Each installed language can
// fail to instantiate independently. Always try the Windows profile last.
#[cfg(windows)]
fn system_engine() -> Result<OcrEngine> {
    use windows::{Globalization::Language, core::HSTRING};
    for tag in ["zh-Hans-CN", "zh-CN", "en-US", "en"] {
        if let Ok(language) = Language::CreateLanguage(&HSTRING::from(tag))
            && OcrEngine::IsLanguageSupported(&language).unwrap_or(false)
            && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&language)
        {
            return Ok(engine);
        }
    }
    OcrEngine::TryCreateFromUserProfileLanguages()
        .context("请在 Windows 语言设置中安装文字识别语言包")
}

#[cfg(windows)]
fn system_read(
    image: &RgbaImage,
    mode: orientation::Mode,
    regions: Option<&mut Vec<Option<OcrRegion>>>,
    options: OcrOptions,
) -> Result<String> {
    if options.preference == 4 {
        let read = crate::desktop::runtime::tesseract::reader(
            mode == orientation::Mode::Capture,
            options.locale,
        );
        return read_local_lines(image, mode, regions, read);
    }
    // All WinRT objects are destroyed before the matching RoUninitialize.
    // Recognition uses the user's installed language packs, never a service.
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.context("无法启动 Windows 文字识别")?;
    let _apartment = Apartment;
    let engine = system_engine()?;
    let (text, mapped) = orientation::read_mapped(
        image,
        OcrEngine::MaxImageDimension()?,
        mode,
        |gray, projection| {
            let mut bounds = Vec::new();
            let writer = DataWriter::new()?;
            writer.WriteBytes(gray.as_raw())?;
            let buffer = writer.DetachBuffer()?;
            let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
                &buffer,
                BitmapPixelFormat::Gray8,
                gray.width() as i32,
                gray.height() as i32,
            )?;
            let result = engine.RecognizeAsync(&bitmap)?.join()?;
            let angle = result.TextAngle().and_then(|value| value.Value()).ok();
            if mode != orientation::Mode::Clipboard
                && let Ok(lines) = result.Lines()
            {
                let mut text = String::new();
                for line in lines {
                    let part = line.Text()?.to_string_lossy();
                    if part.trim().is_empty() {
                        continue;
                    }
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    if regions.is_some() {
                        let mut l = gray.width() as f32;
                        let mut t = gray.height() as f32;
                        let (mut r, mut b) = (0_f32, 0_f32);
                        if let Ok(words) = line.Words() {
                            for word in words {
                                if let Ok(rect) = word.BoundingRect() {
                                    l = l.min(rect.X);
                                    t = t.min(rect.Y);
                                    r = r.max(rect.X + rect.Width);
                                    b = b.max(rect.Y + rect.Height);
                                }
                            }
                        }
                        bounds.push(if l < r && t < b {
                            let quad = projection.map(
                                [l, t, r, b],
                                gray.dimensions(),
                                angle,
                                image.dimensions(),
                            );
                            OcrRegion::from_quad(quad, image.dimensions())
                        } else {
                            None
                        });
                    }
                    text.push_str(part.trim());
                }
                if !text.is_empty() {
                    return Ok((text, angle, bounds));
                }
            }
            Ok((result.Text()?.to_string_lossy(), angle, Vec::new()))
        },
    )?;
    if let Some(bounds) = regions {
        *bounds = mapped;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeat_region_is_clipped_to_current_desktop_after_monitor_changes() {
        assert_eq!(
            intersect_rect([-100, -50, 300, 200], [0, 0, 800, 600]),
            Some([0, 0, 200, 150])
        );
        assert_eq!(
            intersect_rect([-100, -50, 300, 200], [-200, -100, 800, 600]),
            Some([-100, -50, 300, 200])
        );
        assert!(intersect_rect([-900, 0, 700, 400], [0, 0, 800, 600]).is_none());
        assert!(intersect_rect([i32::MAX, 0, 20, 20], [0, 0, 800, 600]).is_none());
    }

    #[test]
    fn cursor_compositing_preserves_transparent_mask_and_antialiasing() {
        let dark = [0, 0, 0, 0];
        let white = [255, 255, 255, 0];
        assert_eq!(cursor_pixel(&dark, &white).0, [0; 4]);
        assert_eq!(cursor_pixel(&dark, &dark).0, [0, 0, 0, 255]);
        assert_eq!(cursor_pixel(&white, &white).0, [255; 4]);
        assert_eq!(
            cursor_pixel(&[0, 0, 128, 0], &[127, 127, 255, 0]).0,
            [255, 0, 0, 128]
        );
    }
    #[test]
    fn window_hit_testing_uses_z_order_and_exclusive_bounds_on_left_monitor() {
        let popup = WindowHit {
            frame: (-900, -20, -300, 240),
            hwnd: 2,
            pid: 3,
        };
        let behind = WindowHit {
            frame: (-1200, -100, 10, 800),
            hwnd: 1,
            pid: 1,
        };
        let frames = [popup, behind];
        assert_eq!(hit_frame(&frames, -900, -20), Some(popup));
        assert_eq!(hit_frame(&frames, -301, 239), Some(popup));
        assert_eq!(hit_frame(&frames, -300, 80), Some(behind));
        assert_eq!(hit_frame(&frames, -420, 240), Some(behind));
        assert_eq!(hit_frame(&frames, 10, 200), None);
        assert_eq!(hit_frame(&[], 0, 0), None);
    }
    #[test]
    fn captured_dib_is_top_down_and_opaque_even_with_zero_alpha() {
        let bgra = [0, 0, 255, 0, 255, 0, 0, 9];
        let image = opaque_frame(1, 2, &bgra).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(0, 1).0, [0, 0, 255, 255]);
        assert!(opaque_frame(1, 2, &bgra[..7]).is_err());
    }

    #[test]
    fn recorder_propagates_worker_errors_and_joins_on_drop() {
        let failed = Recorder::spawn("startup", |_, _| anyhow::bail!("first frame"));
        assert_eq!(failed.err().unwrap().to_string(), "first frame");
        let active = Recorder::spawn("active", |stop, started| {
            started.send(())?;
            stop.recv()?;
            anyhow::bail!("final frame")
        })
        .unwrap();
        assert!(!active.finished());
        assert_eq!(active.stop().unwrap_err().to_string(), "final frame");
        let (done, ended) = mpsc::channel();
        let active = Recorder::spawn("drop", move |stop, started| {
            started.send(())?;
            stop.recv()?;
            done.send(())?;
            Ok(())
        })
        .unwrap();
        drop(active);
        assert!(ended.try_recv().is_ok());
    }

    #[test]
    fn screen_coordinates_and_recording_scale_preserve_aspect_ratio() {
        let left = [-3840, -120, 3840, 2160];
        assert_eq!(output_size(left, None).unwrap(), [3840, 2160]);
        assert_eq!(
            output_size(left, Some(Quality::video(2, 0))).unwrap(),
            [1920, 1080]
        );
        assert_eq!(
            output_size([0, 0, 800, 400], Some(Quality::animation(1, 1))).unwrap(),
            [800, 400]
        );
        assert_eq!(
            output_size([0, 0, 1, 8192], Some(Quality::video(4, 0))).unwrap(),
            [1, 2160]
        );
        for rect in [
            [0, 0, 0, 20],
            [0, 0, -1, 50],
            [0, 0, 90000, 90000],
            [i32::MAX, 0, 1, 1],
        ] {
            assert!(output_size(rect, None).is_err());
        }
    }

    #[test]
    fn empty_ocr_input_never_starts_an_engine() {
        assert!(ocr(&RgbaImage::new(0, 0), OcrOptions::default()).is_err());
    }
}
