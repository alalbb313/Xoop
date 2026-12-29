//! Clipboard history. Reads and optional storage run on separate
//! background workers. Explicit copying never requires enabling history.
mod background;
mod ocr;
mod panel;
mod rich;
mod source;
#[cfg(target_os = "linux")]
mod xdnd;
#[cfg(not(target_os = "linux"))]
pub(super) use cpui::DragOut;
#[cfg(target_os = "linux")]
pub(super) use xdnd::DragOut;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix::copy_unicode;
#[cfg(unix)]
pub(super) use unix::{captured_file, copy_content, copy_pixels, current, pasted_picture};

// On X11 the public window identity includes both the PID and the XID.
// Reuse both handle slots even on 32-bit hosts, where a usize loses the PID.
#[cfg(unix)]
fn split_target(id: u64) -> (usize, usize) {
    (id as u32 as usize, (id >> 32) as usize)
}

#[cfg(unix)]
fn join_target(window: usize, pid: usize) -> u64 {
    ((pid as u64) << 32) | window as u64
}

// Keep the app's original AX window (or the PID-checked XID). Enumerating
// every process again on each paste stalls the UI and omits editor dialogs.
#[cfg(unix)]
thread_local! {
    static PASTE_TARGET: std::cell::RefCell<Option<std::rc::Rc<crate::platform::Target>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(unix)]
pub(super) fn capture_target() -> (usize, usize) {
    let target = crate::platform::foreground_target().ok();
    let id = target.as_ref().map_or(0, crate::platform::public_id);
    PASTE_TARGET.replace(target.map(std::rc::Rc::new));
    split_target(id)
}

#[cfg(unix)]
pub(super) fn double_click_interval() -> Duration {
    #[cfg(target_os = "macos")]
    {
        let seconds = objc2_app_kit::NSEvent::doubleClickInterval();
        if (0.01..=5.).contains(&seconds) {
            return Duration::from_secs_f64(seconds);
        }
    }
    Duration::from_millis(500)
}

#[cfg(all(test, unix))]
#[test]
fn paste_target_retains_the_process_identity_on_32_bit_hosts() {
    for id in [0, 0x1234, 0x0123_4567_fedc_ba98, u64::MAX] {
        let (window, pid) = split_target(id);
        assert_eq!(join_target(window, pid), id);
    }
}

// The portable archive encodes these entries using the same DIB and UTF-16
// tags on all platforms, independent of the native clipboard formats.
#[cfg(unix)]
const CF_UNICODETEXT: u16 = 13;
#[cfg(unix)]
const CF_DIBV5: u16 = 17;
#[cfg(unix)]
const CF_HDROP: u16 = 15;
pub(in crate::desktop) mod store;

// CPUI detects the drag threshold everywhere but implements dragging to
// another application only on macOS and Windows.
pub(super) fn drag_out(
    ui: &mut Ui<'_>,
    response: &cpui::Response,
    payload: impl FnOnce() -> DragOut,
) {
    #[cfg(target_os = "linux")]
    let owner = crate::desktop::window_hwnd(ui).unwrap_or_default() as u32;
    let _ = ui.drag_out(response, || {
        #[cfg(target_os = "linux")]
        {
            payload().start(owner);
            cpui::DragOut::default()
        }
        #[cfg(not(target_os = "linux"))]
        {
            payload()
        }
    });
}

use anyhow::{Context, Result, ensure};
use cpui::{Bitmap, Ui};
use image::{
    ExtendedColorType, ImageEncoder, RgbaImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use image::{ImageFormat, ImageReader};
use std::io::Cursor;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, Weak,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use std::{ptr::null_mut, slice};
#[cfg(windows)]
use windows_sys::{
    Win32::{
        Foundation::{GlobalFree, HGLOBAL, HWND},
        System::{
            DataExchange::*,
            Memory::{
                GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
            },
            Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT},
        },
    },
    w,
};

const POLL: Duration = Duration::from_millis(100);
const WATCH_RETRY: Duration = Duration::from_secs(2);
// Keep the archive bounded independently of how much the popup renders.
const MAX_ITEMS: usize = 4096;
const MAX_LABELS: usize = 48;
const MAX_HISTORY: usize = 48 << 20;
const MAX_IMAGE_BYTES: usize = 34 << 20;
const MAX_TEXT_BYTES: usize = 1 << 20;

#[cfg(windows)]
struct Open;
#[cfg(windows)]
impl Open {
    fn new(hwnd: HWND) -> Option<Self> {
        (unsafe { OpenClipboard(hwnd) } != 0).then(|| Self)
    }

    fn bytes(&self, format: u32, limit: usize) -> Option<Vec<u8>> {
        // Only HGLOBAL-backed formats are requested. Copy while the clipboard
        // is open; the system owns these handles, so never free them.
        unsafe {
            let handle = GetClipboardData(format);
            if handle.is_null() {
                return None;
            }
            let len = GlobalSize(handle);
            if !(1..=limit).contains(&len) {
                return None;
            }
            let data = GlobalLock(handle);
            if data.is_null() {
                return None;
            }
            let bytes = slice::from_raw_parts(data.cast::<u8>(), len).to_vec();
            GlobalUnlock(handle);
            Some(bytes)
        }
    }
}

#[cfg(windows)]
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

#[cfg(windows)]
fn available(format: u32) -> bool {
    format != 0 && unsafe { IsClipboardFormatAvailable(format) != 0 }
}

#[cfg(any(windows, test))]
struct Formats {
    exclude: [u32; 5],
    flags: [u32; 2],
    #[cfg(windows)]
    png: u32,
}

#[cfg(any(windows, test))]
impl Formats {
    #[cfg(windows)]
    fn register() -> Self {
        unsafe {
            Self {
                exclude: [
                    RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
                    RegisterClipboardFormatW(w!("Clipboard Viewer Ignore")),
                    RegisterClipboardFormatW(w!("org.nspasteboard.ConcealedType")),
                    RegisterClipboardFormatW(w!("application/x-kde-passwordManagerHint")),
                    RegisterClipboardFormatW(w!("com.agilebits.onepassword")),
                ],
                flags: [
                    RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
                    RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")),
                ],
                png: RegisterClipboardFormatW(w!("PNG")),
            }
        }
    }

    fn privacy_registered(&self) -> bool {
        !self.exclude.contains(&0) && !self.flags.contains(&0)
    }

    fn allowed(&self, present: impl Fn(u32) -> bool, value: impl Fn(u32) -> Option<u32>) -> bool {
        // Fail closed on unreadable privacy flags. Even local-only content is
        // excluded if the publisher marked it as unsuitable for cloud sync.
        self.privacy_registered()
            && self.exclude.iter().all(|&id| !present(id))
            && self
                .flags
                .iter()
                .all(|&id| !present(id) || value(id) == Some(1))
    }

    #[cfg(windows)]
    fn read(&self, clip: &Open) -> Option<Raw> {
        if !self.allowed(available, |id| number(&clip.bytes(id, 64)?, 0)) {
            return None;
        }
        if available(CF_HDROP.into()) {
            return Some(Raw::Files(clip.bytes(CF_HDROP.into(), MAX_TEXT_BYTES)?));
        }
        if available(self.png)
            && let Some(data) = clip.bytes(self.png, MAX_IMAGE_BYTES)
        {
            return Some(Raw::Png(data));
        }
        // Windows synthesizes CF_DIB from CF_BITMAP. Do not copy GDI handles.
        for format in [CF_DIBV5, CF_DIB] {
            if available(format.into())
                && let Some(data) = clip.bytes(format.into(), MAX_IMAGE_BYTES)
            {
                return Some(Raw::Dib(data));
            }
        }
        available(CF_UNICODETEXT.into())
            .then(|| clip.bytes(CF_UNICODETEXT.into(), MAX_TEXT_BYTES))
            .flatten()
            .map(Raw::Text)
    }
}

enum Raw {
    Text(Vec<u8>),
    Files(Vec<u8>),
    #[cfg(any(windows, test))]
    Png(Vec<u8>),
    Dib(Vec<u8>),
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn words(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect()
}

fn decode_files(block: &[u8]) -> Option<Vec<String>> {
    // Normalize a Unicode DROPFILES block instead of keeping arbitrary shell
    // data, cut flags or handles. Never open or resolve any of these paths.
    let offset = number(block, 0)? as usize;
    if number(block, 16)? == 0 || offset < 20 || !offset.is_multiple_of(2) {
        return None;
    }
    let names = words(block.get(offset..)?);
    if !names.windows(2).any(|pair| pair == [0, 0]) {
        return None;
    }
    let mut paths = Vec::new();
    for path in names.split(|&v| v == 0) {
        if path.is_empty() {
            break;
        }
        if paths.len() >= 256 || path.len() > 32767 {
            return None;
        }
        paths.push(String::from_utf16(path).ok()?);
    }
    (!paths.is_empty()).then_some(paths)
}

fn encode_files(paths: &[String]) -> Vec<u8> {
    let mut block = vec![0; 20];
    block[0] = 20;
    block[16] = 1;
    for name in paths {
        block.extend(wide(name));
    }
    block.extend([0, 0]);
    block
}

fn valid_size(w: u32, h: u32) -> bool {
    w > 0
        && h > 0
        && w <= 32_768
        && h <= super::board::MAX_CAPTURE_HEIGHT
        && u64::from(w) * u64::from(h) * 4 <= MAX_IMAGE_BYTES as u64
}

fn decode_dib(bytes: &[u8]) -> Option<RgbaImage> {
    let header = number(bytes, 0)? as usize;
    let width = number(bytes, 4)?;
    let height = number(bytes, 8)? as i32;
    if !matches!(header, 40 | 108 | 124) || !valid_size(width, height.unsigned_abs()) {
        return None;
    }
    let planes_bpp = number(bytes, 12)?;
    let bpp = planes_bpp >> 16;
    if planes_bpp & 0xffff != 1 || !matches!(bpp, 24 | 32) || number(bytes, 32)? != 0 {
        return None;
    }
    let mut start = header;
    match number(bytes, 16)? {
        0 => {}
        3 if bpp == 32
            && number(bytes, 40)? == 0xff0000
            && number(bytes, 44)? == 0xff00
            && number(bytes, 48)? == 0xff =>
        {
            start = start.max(52);
        }
        _ => return None,
    }
    let alpha = header >= 108 && number(bytes, 52)? == 0xff000000;
    let stride = (width as usize * bpp as usize).div_ceil(32) * 4;
    let h = height.unsigned_abs();
    let data = bytes.get(start..start + stride * h as usize)?;
    Some(RgbaImage::from_fn(width, h, |x, y| {
        let row = if height > 0 { h - 1 - y } else { y };
        let off = row as usize * stride + x as usize * (bpp / 8) as usize;
        image::Rgba([
            data[off + 2],
            data[off + 1],
            data[off],
            if alpha && bpp == 32 {
                data[off + 3]
            } else {
                255
            },
        ])
    }))
}

fn encode_dib(image: &RgbaImage) -> Arc<[u8]> {
    // A standard top-down V5 DIB with explicit BGRA masks and sRGB space.
    // Fill the final shared allocation directly. Converting a completed Vec
    // to Arc<[u8]> would briefly require another full image on every copy.
    let len = image.as_raw().len();
    let mut bytes = Arc::<[u8]>::from_iter(std::iter::repeat_n(0, 124 + len));
    let (header, pixels) = Arc::get_mut(&mut bytes)
        .expect("fresh DIB has one owner")
        .split_at_mut(124);
    for (field, v) in header.chunks_exact_mut(4).zip([
        124,
        image.width(),
        (-(image.height() as i32)) as u32,
        32 << 16 | 1,
        3,
        len as u32,
        0,
        0,
        0,
        0,
        0xff0000,
        0xff00,
        0xff,
        0xff000000,
        0x73524742,
    ]) {
        field.copy_from_slice(&v.to_le_bytes());
    }
    header[108] = 4; // bV5Intent = LCS_GM_IMAGES
    for (dst, pixel) in pixels.chunks_exact_mut(4).zip(image.pixels()) {
        let [r, g, b, a] = pixel.0;
        dst.copy_from_slice(&[b, g, r, a]);
    }
    bytes
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Source {
    #[default]
    Clipboard,
    Capture,
    Recording,
}

struct Item {
    source: Source,
    // Source artwork is transient and never stored in the history archive.
    origin_icon: Option<Bitmap>,
    file_art: Weak<source::FileImage>,
    text_bytes: usize,
    id: u32,
    created_ms: u64,
    format: u16,
    // The local OCR worker borrows one immutable clipboard payload without
    // copying a multi-megabyte DIB on the UI thread.
    data: Arc<[u8]>,
    title: String,
    search: String,
    preview: Option<Bitmap>,
    rich: Option<Arc<rich::Document>>,
    text_kind: TextKind,
    favorite: bool,
    pinned: bool,
    tag: String,
}

// The clipboard's text category includes both links and individual color
// values. Never infer a type from a truncated title or fetch a URL preview.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TextKind {
    Plain,
    Link,
    Color { rgb: u32, rgb_first: bool },
}

impl TextKind {
    fn classify(text: &str) -> Self {
        let token = text.trim_ascii();
        if token.len() <= 64
            && let Some(rgb) = Self::color(token)
        {
            return Self::Color {
                rgb,
                rgb_first: token.starts_with(['r', 'R']),
            };
        }
        if ["http://", "https://", "ftp://", "file://"]
            .iter()
            .any(|s| {
                token
                    .get(..s.len())
                    .is_some_and(|p| p.eq_ignore_ascii_case(s))
            })
            && !token.contains(char::is_whitespace)
        {
            return Self::Link;
        }
        Self::Plain
    }

    // ColorText::ParseToken uses #RGB, [#]RRGGBB[AA] or rgb[a](...).
    // Alpha must be valid but the two output lines are always opaque RGB.
    // The ordinary copy button continues to publish the original text.
    fn color(token: &str) -> Option<u32> {
        if let Some((function, values)) = token.split_once('(') {
            let alpha = function.eq_ignore_ascii_case("rgba");
            if !alpha && !function.eq_ignore_ascii_case("rgb") {
                return None;
            }
            let mut values = values.strip_suffix(')')?.split(',');
            let mut channel = || {
                let n = values.next()?.trim_ascii().parse::<f64>().ok()?;
                (0.0..=255.0).contains(&n).then(|| n.round() as u32)
            };
            let rgb = channel()? << 16 | channel()? << 8 | channel()?;
            if alpha {
                channel()?;
            }
            return values.next().is_none().then_some(rgb);
        }
        let digits = token.strip_prefix('#').unwrap_or(token);
        if !matches!(digits.len(), 3 | 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        match digits.len() {
            3 if token.starts_with('#') => {
                Some(((value >> 8) << 16 | (value & 0xf0) << 4 | (value & 0xf)) * 17)
            }
            6 => Some(value),
            8 => Some(value >> 8),
            _ => None,
        }
    }

    fn color_lines(self) -> Option<(u32, [String; 2])> {
        let Self::Color { rgb, rgb_first } = self else {
            return None;
        };
        let hex = format!("#{rgb:06X}");
        let func = format!("rgb({}, {}, {})", rgb >> 16, rgb >> 8 & 255, rgb & 255);
        Some((rgb, if rgb_first { [func, hex] } else { [hex, func] }))
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Capture,
    Recording,
    Text,
    Images,
    Files,
    Colors,
    Links,
    Favorites,
}

impl Filter {
    fn includes(self, item: &Item) -> bool {
        match self {
            Self::All => true,
            Self::Capture => item.source == Source::Capture,
            Self::Recording => item.source == Source::Recording,
            Self::Text => item.format == CF_UNICODETEXT,
            Self::Images => item.format == CF_DIBV5,
            Self::Files => item.format == CF_HDROP,
            Self::Colors => matches!(item.text_kind, TextKind::Color { .. }),
            Self::Links => item.text_kind == TextKind::Link,
            Self::Favorites => item.favorite,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Content {
    Text(String),
    Image(RgbaImage),
    Files(Vec<String>),
}

impl Content {
    fn decode(raw: Raw) -> Option<Self> {
        match raw {
            Raw::Text(block) => {
                let utf16 = words(&block);
                let text =
                    String::from_utf16(&utf16[..utf16.iter().position(|&w| w == 0)?]).ok()?;
                (!text.trim().is_empty()).then_some(Self::Text(text))
            }
            Raw::Files(block) => decode_files(&block).map(Self::Files),
            Raw::Dib(block) => decode_dib(&block).map(Self::Image),
            #[cfg(any(windows, test))]
            Raw::Png(block) => {
                let reader = ImageReader::with_format(Cursor::new(&block), ImageFormat::Png);
                let (w, h) = reader.into_dimensions().ok()?;
                if !valid_size(w, h) {
                    return None;
                }
                let mut limits = image::Limits::default();
                limits.max_alloc = Some(2 * MAX_IMAGE_BYTES as u64);
                let mut reader = ImageReader::with_format(Cursor::new(&block), ImageFormat::Png);
                reader.limits(limits);
                Some(Self::Image(reader.decode().ok()?.into_rgba8()))
            }
        }
    }

    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Image(image) => image.as_raw().len(),
            Self::Files(paths) => paths.iter().map(String::len).sum(),
        }
    }
}

// Explicit Quick Pin / Rack actions are allowed to read the current selection
// without turning on the passive watcher. The same privacy filter applies.
#[cfg(windows)]
pub(super) fn current() -> Option<Content> {
    let formats = Formats::register();
    let open = retry_open(|| Open::new(null_mut()), thread::sleep)?;
    let raw = formats.read(&open)?;
    drop(open);
    Content::decode(raw)
}

// An explicit image paste never reads the clipboard's text payload.
#[cfg(windows)]
pub(super) fn pasted_picture() -> Option<Content> {
    let formats = Formats::register();
    let open = retry_open(|| Open::new(null_mut()), thread::sleep)?;
    if ![CF_HDROP.into(), formats.png, CF_DIBV5.into(), CF_DIB.into()]
        .into_iter()
        .any(available)
    {
        return None;
    }
    let raw = formats.read(&open)?;
    drop(open);
    Content::decode(raw)
}

impl Item {
    fn content(&self) -> Option<Content> {
        match self.format {
            CF_DIBV5 => decode_dib(&self.data).map(Content::Image),
            CF_HDROP => decode_files(&self.data).map(Content::Files),
            CF_UNICODETEXT => Content::decode(Raw::Text(self.data.to_vec())),
            _ => None,
        }
    }
    #[cfg(test)]
    fn decode(id: u32, raw: Raw) -> Option<Self> {
        Some(Self::from_content(id, &Content::decode(raw)?))
    }

    fn from_content(id: u32, content: &Content) -> Self {
        let (format, data, name, preview) = match content {
            Content::Text(text) => (CF_UNICODETEXT, wide(text).into(), text.clone(), None),
            Content::Files(paths) => (
                CF_HDROP,
                encode_files(paths).into(),
                paths.join("  ·  "),
                None,
            ),
            Content::Image(rgba) => {
                let (w, h) = rgba.dimensions();
                let [tw, th] = [w, h].map(|n| (320 * n / w.max(h)).clamp(1, n));
                let thumb = image::imageops::thumbnail(rgba, tw, th);
                (
                    CF_DIBV5,
                    encode_dib(rgba),
                    format!("{w} × {h}"),
                    Bitmap::from_rgba(tw, th, thumb.into_raw()),
                )
            }
        };
        let title = name
            .trim()
            .chars()
            .take(180)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let text_kind = if format == CF_UNICODETEXT {
            TextKind::classify(&name)
        } else {
            TextKind::Plain
        };
        let mut search = name.to_lowercase();
        if let Some((_, lines)) = text_kind.color_lines() {
            for line in lines {
                search.push('\n');
                search.push_str(&line.to_ascii_lowercase());
            }
        }
        Self {
            source: Source::Clipboard,
            origin_icon: None,
            file_art: Weak::new(),
            text_bytes: if format == CF_UNICODETEXT {
                name.len()
            } else {
                0
            },
            id,
            created_ms: store::now(),
            format,
            data,
            title,
            search,
            preview,
            rich: None,
            text_kind,
            favorite: false,
            pinned: false,
            tag: String::new(),
        }
    }
    fn bytes(&self) -> usize {
        self.data.len()
            + self.title.capacity()
            + self.search.capacity()
            + self.tag.capacity()
            + self.rich.as_ref().map_or(0, |r| r.bytes())
            + self.preview.as_ref().map_or(0, |p| p.rgba().len())
            + self.origin_icon.as_ref().map_or(0, |p| p.rgba().len())
    }
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.search.contains(query)
            || self
                .labels()
                .any(|(name, _)| name.to_lowercase().contains(query))
    }
}

#[cfg(windows)]
struct Block(HGLOBAL);
#[cfg(windows)]
impl Block {
    fn new(len: usize, fill: impl FnOnce(&mut [u8])) -> Result<Self> {
        ensure!(len != 0, "Empty clipboard data");
        // Prepare the data before opening the clipboard. Failed allocations
        // and a busy clipboard leave the user's current data untouched.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len);
            ensure!(!handle.is_null(), "GlobalAlloc");
            let block = Block(handle);
            let dest = GlobalLock(handle);
            ensure!(!dest.is_null(), "GlobalLock");
            fill(slice::from_raw_parts_mut(dest.cast::<u8>(), len));
            GlobalUnlock(handle);
            Ok(block)
        }
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Self::new(bytes.len(), |dest| dest.copy_from_slice(bytes))
    }
}
#[cfg(windows)]
impl Drop for Block {
    fn drop(&mut self) {
        unsafe {
            GlobalFree(self.0);
        }
    }
}

#[cfg(any(windows, test))]
fn retry_open<T>(mut open: impl FnMut() -> Option<T>, mut wait: impl FnMut(Duration)) -> Option<T> {
    for ms in [2, 4, 8, 12, 16, 24, 32] {
        if let Some(value) = open() {
            return Some(value);
        }
        wait(Duration::from_millis(ms));
    }
    open()
}

fn native_owner(ui: &Ui<'_>) -> Result<usize> {
    super::window_hwnd(ui)
        .map(|hwnd| hwnd as usize)
        .context("Clipboard window")
}

#[cfg(windows)]
pub(super) fn copy_content(hwnd: usize, content: &Content) -> Result<()> {
    match content {
        Content::Image(image) => copy_pixels(hwnd, image.width(), image.height(), image.as_raw()),
        Content::Text(text) => copy_unicode(hwnd, text),
        Content::Files(paths) => {
            ensure!(
                !paths.is_empty()
                    && paths.len() <= 256
                    && paths.iter().all(|p| !p.is_empty() && !p.contains('\0')),
                "Invalid clipboard paths"
            );
            let block = Block::from_bytes(&encode_files(paths))?;
            publish(hwnd, [(CF_HDROP.into(), block)])
        }
    }
}

// A file cut only marks the newly exported capture for moving. The shell
// performs the move if the user later chooses Paste.
#[cfg(windows)]
pub(super) fn captured_file(hwnd: usize, path: &std::path::Path, cut: bool) -> Result<()> {
    let path = path.to_str().context("Invalid clipboard path")?.to_owned();
    let files = Block::from_bytes(&encode_files(&[path]))?;
    let effect = unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) };
    ensure!(effect != 0, "RegisterClipboardFormatW");
    let data = Block::from_bytes(&if cut { 2u32 } else { 1u32 }.to_le_bytes())?;
    publish(hwnd, [(CF_HDROP.into(), files), (effect, data)])
}

#[cfg(windows)]
fn publish(hwnd: usize, formats: impl IntoIterator<Item = (u32, Block)>) -> Result<()> {
    // OpenClipboard(NULL) is fine for our reader. For writes, EmptyClipboard
    // would leave a NULL owner, which can make SetClipboardData fail.
    ensure!(
        hwnd != 0 && crate::platform::window_pid(hwnd as HWND) == std::process::id(),
        "Clipboard window"
    );
    let _open = retry_open(|| Open::new(hwnd as HWND), thread::sleep).context("OpenClipboard")?;
    ensure!(unsafe { EmptyClipboard() } != 0, "EmptyClipboard");
    let mut accepted = false;
    for (format, block) in formats {
        if !unsafe { SetClipboardData(format, block.0) }.is_null() {
            // Only successful writes transfer ownership to the OS.
            std::mem::forget(block);
            accepted = true;
        }
    }
    ensure!(accepted, "SetClipboardData");
    Ok(())
}

pub(super) fn copy_text(ui: &Ui<'_>, text: &str) -> Result<()> {
    copy_unicode(native_owner(ui)?, text)
}

#[cfg(windows)]
fn copy_unicode(hwnd: usize, text: &str) -> Result<()> {
    ensure!(
        !text.is_empty() && !text.contains('\0'),
        "Invalid clipboard text"
    );
    let block = Block::from_bytes(&wide(text))?;
    publish(hwnd, [(CF_UNICODETEXT.into(), block)])
}

fn png_bytes(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Sub).write_image(
        rgba,
        width,
        height,
        ExtendedColorType::Rgba8,
    )?;
    Ok(bytes)
}

// Old Win32 consumers expect a 40-byte BITMAPINFOHEADER, bottom-up BGR
// scan lines with DWORD padding, and no BMP file header. PNG retains alpha.
#[cfg(any(windows, test))]
fn fill_dib(width: u32, height: u32, rgba: &[u8], out: &mut [u8]) {
    let stride = (width as usize * 3).next_multiple_of(4);
    let (header, pixels) = out.split_at_mut(40);
    header[..4].copy_from_slice(&40u32.to_le_bytes());
    header[4..8].copy_from_slice(&width.to_le_bytes());
    header[8..12].copy_from_slice(&height.to_le_bytes());
    header[12] = 1;
    header[14] = 24;
    header[20..24].copy_from_slice(&(pixels.len() as u32).to_le_bytes());
    for (row, dst) in rgba
        .chunks_exact(width as usize * 4)
        .rev()
        .zip(pixels.chunks_exact_mut(stride))
    {
        for (src, bgr) in row.chunks_exact(4).zip(dst.chunks_exact_mut(3)) {
            let a = u32::from(src[3]);
            if a == 255 {
                bgr.copy_from_slice(&[src[2], src[1], src[0]]);
            } else {
                // Composite translucent edits onto white for alpha-less apps.
                for (dest, ch) in bgr.iter_mut().zip([src[2], src[1], src[0]]) {
                    *dest = (255 - ((255 - u32::from(ch)) * a + 127) / 255) as u8;
                }
            }
        }
    }
}

pub(super) fn copy_image(ui: &Ui<'_>, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    copy_pixels(native_owner(ui)?, width, height, rgba)
}

#[cfg(windows)]
pub(super) fn copy_pixels(hwnd: usize, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let pixels = u64::from(width) * u64::from(height);
    ensure!(
        (1..=64_000_000).contains(&pixels) && rgba.len() == pixels as usize * 4,
        "截图尺寸无效"
    );
    let stride = (width as usize * 3).next_multiple_of(4);
    let dib = Block::new(40 + stride * height as usize, |out| {
        fill_dib(width, height, rgba, out)
    })?;
    let png = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    let rich = (png != 0)
        .then(|| png_bytes(width, height, rgba).and_then(|bytes| Block::from_bytes(&bytes)))
        .and_then(Result::ok)
        .map(|block| (png, block));
    publish(hwnd, rich.into_iter().chain([(CF_DIB.into(), dib)]))
}

impl Item {
    fn from_clipboard(id: u32, content: Content, doc: Option<rich::Document>) -> Self {
        let mut item = Self::from_content(id, &content);
        // The envelope reads History directly. Release the original content
        // before a possibly blocking send and queue only the canonical item.
        drop(content);
        if let Some(doc) = doc
            && item.bytes() + doc.bytes() <= MAX_HISTORY
        {
            item.rich = Some(Arc::new(doc));
            item.text_kind = TextKind::Plain;
        }
        item
    }
}

struct Watch {
    // Dropping both endpoints immediately discards queued content and wakes
    // the reader from its timer or a pending send, even if polling stops.
    _cancel: Sender<()>,
    items: Receiver<Item>,
}

#[cfg(windows)]
impl Watch {
    fn new() -> std::io::Result<Self> {
        let (cancel, stop) = mpsc::channel::<()>();
        let (tx, items) = mpsc::sync_channel(1);
        let mut last = unsafe { GetClipboardSequenceNumber() };
        thread::Builder::new()
            .name("Xoop clipboard".into())
            .spawn(move || {
                let formats = Formats::register();
                if !formats.privacy_registered() {
                    // Fail closed. The disconnected receiver schedules a new
                    // registration instead of silently ignoring every copy.
                    return;
                }
                let html = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };
                let mut icons = source::Icons::default();
                while let Err(RecvTimeoutError::Timeout) = stop.recv_timeout(POLL) {
                    let id = unsafe { GetClipboardSequenceNumber() };
                    if id == 0 || id == last {
                        continue;
                    }
                    let Some(open) = Open::new(null_mut()) else {
                        continue;
                    };
                    if unsafe { GetClipboardSequenceNumber() } != id {
                        continue;
                    }
                    let raw = formats.read(&open);
                    let markup = if available(html)
                        && !matches!(&raw, Some(Raw::Files(_)))
                        && (raw.is_some()
                            || formats.allowed(available, |fmt| number(&open.bytes(fmt, 64)?, 0)))
                    {
                        open.bytes(html, rich::MAX_HTML)
                    } else {
                        None
                    };
                    // Resolve the icon only after checking privacy and releasing the clipboard.
                    let pid = if raw.is_some() || markup.is_some() {
                        crate::platform::window_pid(unsafe { GetClipboardOwner() })
                    } else {
                        0
                    };
                    drop(open);
                    if unsafe { GetClipboardSequenceNumber() } != id {
                        continue;
                    }
                    last = id;
                    let fallback = raw.and_then(Content::decode);
                    let doc = markup
                        .as_deref()
                        .and_then(|bytes| rich::Document::parse(bytes, fallback.as_ref()));
                    drop(markup);
                    let Some(content) = doc.as_ref().and_then(rich::Document::plain).or(fallback)
                    else {
                        continue;
                    };
                    let mut item = Item::from_clipboard(id, content, doc);
                    if let Some(icon) = icons.lookup(pid)
                        && item.bytes().saturating_add(icon.rgba().len()) <= MAX_HISTORY
                    {
                        item.origin_icon = Some(icon);
                    }
                    if tx.send(item).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            _cancel: cancel,
            items,
        })
    }
}

#[derive(Default)]
pub(super) struct History {
    envelope: Option<panel::envelope::Envelope>,
    envelope_marks: Vec<panel::envelope::Mark>,
    windows: panel::popups::Windows,
    recent_preview: panel::preview::Flyout,
    catalog: panel::categories::catalog::Catalog,
    worker: Option<Watch>,
    retry_watch_at: Option<Instant>,
    options: super::ClipboardConfig,
    configured: bool,
    storage: store::Store,
    next_prune: Option<Instant>,
    pub(super) layout: Option<(bool, [usize; 9], u16)>,
    pub(super) paste_target: usize,
    pub(super) paste_focus: usize,
    index_cache: Option<Arc<Mutex<ocr::Index>>>,
    captured: VecDeque<u32>,
    entries: VecDeque<Item>,
    search: String,
    filter: Filter,
    failed: bool,
    // With automatic recognition on the session owns the index. Otherwise
    // CPUI owns it for just the lifetime of the open panel.
    index: Option<Weak<Mutex<ocr::Index>>>,
    pin: Option<Content>,
}

impl History {
    pub(super) fn watch_failed(&self) -> bool {
        self.retry_watch_at.is_some()
    }

    pub(super) fn watch_enabled(&self) -> bool {
        self.worker.is_some() || self.watch_failed()
    }

    // The watcher may restart independently of the session. Never reopen
    // the archive, reset categories, or discard a good row during a retry.
    fn replace_watch(&mut self, worker: Option<Watch>, now: Instant) {
        self.worker = worker;
        self.retry_watch_at = self.worker.is_none().then_some(now + WATCH_RETRY);
    }

    fn poll_watch(
        &mut self,
        now: Instant,
        restart: impl FnOnce() -> std::io::Result<Watch>,
    ) -> Option<Item> {
        if self.retry_watch_at.is_some_and(|at| now >= at) {
            self.replace_watch(restart().ok(), now);
        }
        match self.worker.as_ref()?.items.try_recv() {
            Ok(row) => Some(row),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.replace_watch(None, now);
                None
            }
        }
    }

    pub(super) fn rack_counts(&self) -> (usize, usize) {
        (
            self.entries
                .iter()
                .filter(|item| item.source != Source::Clipboard)
                .count(),
            self.entries.len(),
        )
    }

    pub(super) fn configure(&mut self, cfg: super::ClipboardConfig) {
        let previous = std::mem::replace(&mut self.options, cfg);
        let configured = std::mem::replace(&mut self.configured, true);
        let storage_changed = previous.persist != cfg.persist || previous.encrypt != cfg.encrypt;
        if !self.watch_enabled() {
            // A confirmed change to an existing archive is meaningful even
            // when monitoring is off. Never start a watcher or restore any
            // rows into the UI for this operation.
            if configured && cfg.persist && (storage_changed || previous.days != cfg.days) {
                self.storage.update_existing(cfg, storage_changed);
            }
            return;
        }
        if storage_changed {
            self.storage.close();
            if cfg.persist {
                self.storage.open(cfg, configured);
            }
        }
        if previous.days != cfg.days {
            self.next_prune = None;
        }
        self.maintain();
    }

    pub(super) fn storage_error(&self) -> Option<&'static str> {
        self.storage.error()
    }

    fn reset(&mut self) {
        self.worker = None;
        self.retry_watch_at = None;
        self.envelope = None;
        self.envelope_marks.clear();
        self.windows = Default::default();
        self.catalog = Default::default();
        self.release_index();
        self.index_cache = None;
        self.entries.clear();
        self.captured.clear();
        self.search.clear();
        self.filter = Filter::default();
        self.pin = None;
        self.failed = false;
        self.next_prune = None;
    }

    pub(super) fn clear(&mut self) {
        // A pre-clear read may still be queued. Restart from the current
        // sequence number so it cannot reinsert the just-deleted row.
        let enabled = self.watch_enabled();
        self.reset();
        // The memory-only panel must not delete an archive it never loaded.
        if self.options.persist {
            self.storage.clear(enabled);
        }
        if enabled {
            self.replace_watch(Watch::new().ok(), Instant::now());
        }
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) {
        if !enabled {
            if self.watch_enabled()
                || !self.entries.is_empty()
                || self.failed
                || self.index_cache.is_some()
                || self.index.is_some()
            {
                self.storage.close();
                self.reset();
            }
            self.paste_target = 0;
            self.paste_focus = 0;
        } else if !self.watch_enabled() {
            self.replace_watch(Watch::new().ok(), Instant::now());
            if self.options.persist {
                self.storage.open(self.options, false);
            }
        }
    }

    fn add(&mut self, mut item: Item) {
        if item.bytes() > MAX_HISTORY {
            return;
        }
        self.entries.retain(|entry| {
            let same = rich::same(entry, &item);
            if same {
                if item.source == Source::Clipboard {
                    item.source = entry.source;
                }
                item.favorite |= entry.favorite;
                item.pinned |= entry.pinned;
                item.tag.clone_from(&entry.tag);
                if item.format == CF_DIBV5
                    && let Some(index) = self.index.as_ref().and_then(Weak::upgrade)
                {
                    index
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .rekey(entry.id, item.id);
                }
            }
            !same
        });
        // A recording reference gets a local ID. Keep it distinct from the
        // system sequence numbers, including after wraparound.
        while self.entries.iter().any(|e| e.id == item.id) {
            item.id = item.id.wrapping_sub(1);
        }
        self.entries.push_front(item);
        self.trim();
        self.storage
            .observe(&self.entries, &self.catalog, self.options);
    }

    fn trim(&mut self) {
        let mut used = self.entries.iter().map(Item::bytes).sum::<usize>();
        while self.entries.len() > MAX_ITEMS || used > MAX_HISTORY {
            // Prefer ordinary rows for eviction, without allowing pinned or
            // favorite items to defeat the memory cap or block new copies.
            let i = self
                .entries
                .iter()
                .rposition(|item| !item.pinned && !item.favorite)
                .filter(|&i| i > 0)
                .unwrap_or(self.entries.len() - 1);
            used -= self.entries[i].bytes();
            self.remove(i);
        }
    }

    pub(super) fn capture_copied(&mut self) {
        if self.worker.is_none() {
            return;
        }
        #[cfg(windows)]
        let seq = unsafe { GetClipboardSequenceNumber() };
        #[cfg(windows)]
        let owner = unsafe { windows_sys::Win32::System::DataExchange::GetClipboardOwner() };
        #[cfg(windows)]
        let own = seq != 0
            && !owner.is_null()
            && crate::platform::window_pid(owner) == std::process::id();
        #[cfg(unix)]
        let (seq, own) = unix::last_write();
        if own {
            self.captured.push_front(seq);
            self.captured.truncate(8);
        }
    }

    pub(super) fn recording(&mut self, path: &std::path::Path) {
        if !self.watch_enabled() {
            return;
        }
        let content = Content::Files(vec![path.to_string_lossy().into_owned()]);
        let mut item = Item::from_content(u32::MAX, &content);
        item.source = Source::Recording;
        self.add(item);
    }

    pub(super) fn poll(&mut self) {
        if self
            .index
            .as_ref()
            .is_some_and(|index| index.strong_count() == 0)
        {
            self.index = None;
            self.search.clear();
        }
        if let Some(mut item) = self.poll_watch(Instant::now(), Watch::new) {
            if let Some(i) = self.captured.iter().position(|&id| id == item.id) {
                self.captured.remove(i);
                if matches!(item.format, CF_HDROP | CF_DIBV5) {
                    item.source = Source::Capture;
                }
            }
            self.add(item);
        }
        self.maintain();
        self.index_background();
    }

    fn maintain(&mut self) {
        if let Some((previous, catalog)) = self.storage.loaded() {
            self.catalog.merge(catalog);
            store::merge(&mut self.entries, previous);
            self.trim();
            self.next_prune = None;
        }
        let now = Instant::now();
        if self.next_prune.is_none_or(|t| t <= now) {
            let cutoff = store::cutoff(store::now(), self.options.days);
            for i in (0..self.entries.len()).rev() {
                let entry = &self.entries[i];
                if !entry.favorite && entry.created_ms < cutoff {
                    self.remove(i);
                }
            }
            self.next_prune = Some(now + Duration::from_secs(3600));
        }
        self.storage
            .observe(&self.entries, &self.catalog, self.options);
    }

    pub(super) fn ui(&mut self, ui: &mut Ui<'_>) {
        let before = (self.options.pinned, self.options.order, self.options.hidden);
        panel::render(self, ui);
        let after = (self.options.pinned, self.options.order, self.options.hidden);
        if after != before {
            self.layout = Some(after);
            ui.waker().wake();
        }
        // The panel edits pinned/favorite flags and tags in place.
        self.storage
            .observe(&self.entries, &self.catalog, self.options);
    }

    pub(super) fn take_pin(&mut self) -> Option<Content> {
        self.pin.take()
    }

    fn release_index(&mut self) {
        if let Some(index) = self.index.take().and_then(|weak| weak.upgrade()) {
            *index.lock().unwrap_or_else(|e| e.into_inner()) = ocr::Index::default();
        }
    }

    fn remove(&mut self, index: usize) {
        self.entries.remove(index);
        if let Some(index) = self.index.as_ref().and_then(Weak::upgrade) {
            index
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(&self.entries);
        }
    }

    #[cfg(windows)]
    fn copy(&self, ui: &Ui<'_>, index: usize, color: Option<&str>) -> Result<()> {
        let item = &self.entries[index];
        if let Some(line) = color {
            copy_text(ui, line)
        } else if let Some(doc) = &item.rich {
            let html = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };
            ensure!(html != 0);
            let block = panel::output::html_block(&doc.fragment);
            publish(
                native_owner(ui)?,
                [
                    (html, Block::from_bytes(&block)?),
                    (item.format.into(), Block::from_bytes(&item.data)?),
                ],
            )
        } else if item.format == CF_DIBV5 {
            let image = decode_dib(&item.data).context("CF_DIBV5")?;
            copy_image(ui, image.width(), image.height(), image.as_raw())
        } else {
            publish(
                native_owner(ui)?,
                [(item.format.into(), Block::from_bytes(&item.data)?)],
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(id: u32, name: &str) -> Item {
        Item::decode(id, Raw::Text(wide(name))).unwrap()
    }

    #[test]
    fn privacy_flags_are_checked_before_content() {
        let formats = Formats {
            exclude: [1, 2, 3, 4, 5],
            flags: [6, 7],
            #[cfg(windows)]
            png: 8,
        };
        assert!(formats.privacy_registered());
        let incomplete = Formats {
            exclude: [1, 2, 3, 4, 0],
            ..formats
        };
        assert!(!incomplete.privacy_registered());
        assert!(!incomplete.allowed(|_| panic!("missing privacy format"), |_| unreachable!()));
        assert!(formats.allowed(|_| false, |_| unreachable!()));
        for id in formats.exclude {
            assert!(!formats.allowed(|v| v == id, |_| unreachable!()));
        }
        for id in formats.flags {
            assert!(!formats.allowed(|v| v == id, |_| None));
            assert!(!formats.allowed(|v| v == id, |_| Some(0)));
            assert!(formats.allowed(|v| v == id, |_| Some(1)));
        }
        assert!(
            !Formats {
                flags: [0, 7],
                ..formats
            }
            .allowed(|_| false, |_| unreachable!())
        );
    }

    #[test]
    fn unicode_and_file_lists_round_trip_without_opening_paths() {
        let input = "Hello\n中文 🦀";
        let item = text(1, input);
        assert_eq!(item.title, "Hello 中文 🦀");
        assert_eq!(item.data.as_ref(), wide(input));
        assert!(item.matches("hello") && item.matches("中文"));
        assert!(Item::decode(1, Raw::Text(vec![97, 0])).is_none());
        assert!(Item::decode(1, Raw::Text(wide(" \t"))).is_none());
        let paths = vec![r"C:\测试\一份文本.txt".to_owned(), r"D:\A B\📁".to_owned()];
        let mut block = encode_files(&paths);
        let item = Item::decode(2, Raw::Files(block.clone())).unwrap();
        assert_eq!(item.format, CF_HDROP);
        assert!(item.matches("a b"));
        assert_eq!(decode_files(&item.data).unwrap(), paths);
        block.pop();
        assert!(decode_files(&block).is_none());
    }

    #[test]
    fn png_and_dib_preserve_the_same_rgba_pixels() {
        let image = RgbaImage::from_fn(11, 6, |x, y| image::Rgba([x as u8, 77, 42, y as u8 * 50]));
        let mut png = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let a = Item::decode(1, Raw::Png(png)).unwrap();
        let b = Item::decode(2, Raw::Dib(encode_dib(&image).to_vec())).unwrap();
        assert_eq!(a.data, b.data);
        assert!(a.preview.is_some());
        assert_eq!(decode_dib(&b.data).unwrap(), image);
        assert!(!valid_size(u32::MAX, u32::MAX));
        assert!(decode_dib(&b.data[..b.data.len() - 1]).is_none());
    }

    #[test]
    fn watcher_keeps_one_item_for_images_text_and_files() {
        let rgba = RgbaImage::from_raw(1, 2, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        let item = Item::from_clipboard(1, Content::Image(rgba.clone()), None);
        assert_eq!(item.format, CF_DIBV5);
        assert!(item.preview.is_some());
        assert_eq!(item.data.len(), 124 + 8);
        assert_eq!(number(&item.data, 8), Some((-2i32) as u32));
        assert_eq!(number(&item.data, 20), Some(8));
        assert_eq!(number(&item.data, 108), Some(4));
        assert_eq!(&item.data[124..], &[3, 2, 1, 4, 7, 6, 5, 8]);
        assert!(matches!(item.content(), Some(Content::Image(data)) if data == rgba));
        let text = Item::from_clipboard(2, Content::Text("copy".into()), None);
        assert!(matches!(text.content(), Some(Content::Text(s)) if s == "copy"));
        let paths = vec![r"C:\file.png".to_owned()];
        let files = Item::from_clipboard(3, Content::Files(paths.clone()), None);
        assert!(matches!(files.content(), Some(Content::Files(f)) if f == paths));
    }

    #[test]
    fn clipboard_bitmap_round_trips_all_scanline_alignments() {
        for width in 1..=4 {
            let image = RgbaImage::from_fn(width, 3, |x, y| {
                image::Rgba([70 * x as u8, 24, 90 * y as u8, 255])
            });
            let stride = (width as usize * 3).next_multiple_of(4);
            let mut dib = vec![0; 40 + stride * 3];
            fill_dib(width, 3, &image, &mut dib);
            assert_eq!(number(&dib, 0), Some(40));
            assert_eq!(number(&dib, 12), Some((24 << 16) | 1));
            assert_eq!(&dib[40..43], &[180, 24, 0]);
            assert_eq!(decode_dib(&dib).unwrap(), image);
        }
    }

    #[test]
    fn png_retains_transparency_and_legacy_dib_has_a_white_backdrop() {
        let rgba = [51, 52, 53, 0, 0, 255, 0, 128];
        let png = png_bytes(2, 1, &rgba).unwrap();
        let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
        assert_eq!(decoded.to_rgba8().as_raw(), &rgba);
        let mut dib = vec![0; 48];
        fill_dib(2, 1, &rgba, &mut dib);
        assert_eq!(&dib[40..], &[255, 255, 255, 127, 255, 127, 0, 0]);
    }

    #[test]
    fn clipboard_retry_stops_on_success_or_times_out() {
        let mut attempts = 0;
        let mut delayed = Duration::ZERO;
        let value = retry_open(
            || {
                attempts += 1;
                (attempts == 3).then_some(42)
            },
            |pause| delayed += pause,
        );
        assert_eq!(value, Some(42));
        assert_eq!(attempts, 3);
        assert_eq!(delayed, Duration::from_millis(6));
        delayed = Duration::ZERO;
        assert!(retry_open(|| None::<()>, |pause| delayed += pause).is_none());
        assert!(delayed <= Duration::from_millis(100));
    }

    #[test]
    fn padded_bottom_up_dib_has_opaque_alpha() {
        let mut bytes = vec![0; 40];
        bytes[0] = 40;
        bytes[4] = 1;
        bytes[8] = 2;
        bytes[12] = 1;
        bytes[14] = 24;
        bytes.extend([0, 0, 255, 0, 255, 0, 0, 0]);
        let image = decode_dib(&bytes).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(image.get_pixel(0, 1).0, [255, 0, 0, 255]);
    }

    #[test]
    fn clipboard_color_cards_validate_the_entire_text_and_keep_original_data() {
        for (input, rgb) in [
            ("#Ab1", 0xaabb11),
            ("  f0F43e\r\n", 0xf0f43e),
            ("#12345678", 0x123456),
            ("010203FF", 0x010203),
            ("RGB( 0.1, 0.5, 1.5 )", 0x000102),
            ("rgba(255, 0, 40, .25)", 0xff0028),
            ("rgba(51, 102, 153, 222)", 0x336699),
        ] {
            let item = text(2, input);
            assert!(Filter::Text.includes(&item) && Filter::Colors.includes(&item));
            assert_eq!(item.text_kind.color_lines().unwrap().0, rgb);
            assert_eq!(item.data.as_ref(), wide(input));
        }
        for bad in [
            "666",
            "abc",
            "#abcd",
            "+#123456",
            "#111 #333",
            "notes #FFF",
            "rgb(0,0)",
            "rgb(42,0,256)",
            "rgba(0,0,1,-1)",
            "rgba(1,1,1,NaN)",
            "rgb(1,2,3) !",
        ] {
            assert_eq!(TextKind::classify(bad), TextKind::Plain, "{bad}");
        }
        let hex = text(3, "#f80");
        let (_, lines) = hex.text_kind.color_lines().unwrap();
        assert_eq!(lines, ["#FF8800", "rgb(255, 136, 0)"]);
        assert!(hex.matches("255, 136, 0"));
        let func = text(4, "RGBA(255,136,0,128)");
        assert_eq!(
            func.text_kind.color_lines().unwrap().1,
            ["rgb(255, 136, 0)", "#FF8800"]
        );
        assert!(func.matches("#ff8800"));
    }

    #[test]
    fn clipboard_filters_use_the_full_content_and_do_not_reclassify_files() {
        for url in [
            "\tHTTP://a.b/\n",
            "https://example.org",
            "ftp://files",
            "file:///C:/test",
        ] {
            let item = text(1, url);
            assert!(Filter::Text.includes(&item) && Filter::Links.includes(&item));
        }
        let long = format!("https://example.org/{} sentence", "a".repeat(220));
        assert!(!Filter::Links.includes(&text(1, &long)));
        let file = Item::from_content(2, &Content::Files(vec!["#abcdef".into()]));
        assert!(Filter::Files.includes(&file) && !Filter::Colors.includes(&file));
        let image = Item::from_content(3, &Content::Image(RgbaImage::new(4, 4)));
        assert!(Filter::Images.includes(&image) && !Filter::Files.includes(&image));
        assert!(Filter::All.includes(&file) && Filter::All.includes(&image));
    }

    #[test]
    fn clipboard_favorites_survive_deduplication_and_clear_with_the_panel() {
        struct TestView(History);
        impl cpui::App for TestView {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.ui(ui);
            }
        }
        let mut history = History::default();
        let mut saved = text(1, "#112233");
        saved.favorite = true;
        saved.pinned = true;
        saved.tag = "Xoop".into();
        history.add(saved);
        history.add(text(2, "#112233"));
        assert_eq!(history.entries.len(), 1);
        assert!(Filter::Favorites.includes(&history.entries[0]));
        assert!(history.entries[0].pinned && history.entries[0].matches("xoop"));
        history.filter = Filter::Favorites;
        let mut view = TestView(history);
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut out = cpui::Offscreen::new(460., 520., 1.).unwrap();
        ctx.frame(&mut out, &mut view);
        ctx.input.pointer = Some((33., 102.));
        ctx.input.pressed = true;
        ctx.input.released = true;
        ctx.frame(&mut out, &mut view);
        assert_eq!(view.0.filter, Filter::All);
        view.0.filter = Filter::Favorites;
        view.0.set_enabled(false);
        assert_eq!(view.0.filter, Filter::All);
        assert!(view.0.entries.is_empty());
    }

    #[test]
    fn disconnected_watch_retries_at_most_once_per_interval_and_preserves_rows() {
        let (cancel, stopped) = mpsc::channel();
        let (tx, items) = mpsc::channel();
        let mut history = History::default();
        let now = Instant::now();
        history.replace_watch(
            Some(Watch {
                _cancel: cancel,
                items,
            }),
            now,
        );
        history.add(text(1, "kept"));
        history.entries[0].favorite = true;
        history.search = "query".into();
        // An idle channel stays healthy until its sender actually exits.
        assert!(history.poll_watch(now, || unreachable!()).is_none());
        assert!(!history.watch_failed());
        drop(tx);
        assert!(history.poll_watch(now, || unreachable!()).is_none());
        assert_eq!(stopped.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert!(history.worker.is_none() && history.watch_failed() && history.watch_enabled());
        assert!(history.poll_watch(now + POLL, || unreachable!()).is_none());
        let due = now + WATCH_RETRY;
        assert!(
            history
                .poll_watch(due, || Err(std::io::Error::other("busy")))
                .is_none()
        );
        assert!(history.poll_watch(due + POLL, || unreachable!()).is_none());
        let (cancel, _stopped) = mpsc::channel();
        let (tx, items) = mpsc::channel();
        let later = due + WATCH_RETRY;
        assert!(
            history
                .poll_watch(later, || Ok(Watch {
                    _cancel: cancel,
                    items
                }))
                .is_none()
        );
        assert!(history.watch_enabled() && !history.watch_failed());
        tx.send(Item::from_clipboard(2, Content::Text("fresh".into()), None))
            .unwrap();
        history.poll();
        assert_eq!(history.entries.len(), 2);
        assert_eq!(history.entries[0].title, "fresh");
        assert!(history.entries[1].favorite);
        assert_eq!(history.search, "query");
    }

    #[test]
    fn disabling_during_retry_cancels_the_session_and_never_restarts_the_watcher() {
        let now = Instant::now();
        let mut history = History::default();
        history.replace_watch(None, now);
        history.add(text(1, "kept only while enabled"));
        history.search = "query".into();
        history.set_enabled(false);
        assert!(
            history
                .poll_watch(now + WATCH_RETRY, || unreachable!())
                .is_none()
        );
        assert!(!history.watch_enabled() && !history.watch_failed());
        assert!(history.entries.is_empty() && history.search.is_empty());
    }

    #[test]
    fn deduplicates_before_eviction_and_discards_pending_updates_on_disable() {
        let (cancel, stopped) = mpsc::channel();
        let (tx, items) = mpsc::sync_channel(1);
        let mut history = History {
            worker: Some(Watch {
                _cancel: cancel,
                items,
            }),
            search: "query".into(),
            ..History::default()
        };
        for id in 0..=MAX_ITEMS as u32 {
            history.add(text(id, &id.to_string()));
        }
        assert_eq!(history.entries.len(), MAX_ITEMS);
        assert_eq!(history.entries.back().unwrap().id, 1);
        let next_id = MAX_ITEMS as u32 + 1;
        tx.send(Item::from_clipboard(
            next_id,
            Content::Text("2".into()),
            None,
        ))
        .unwrap();
        history.poll();
        assert_eq!(history.entries[0].id, next_id);
        assert_eq!(history.entries.back().unwrap().id, 1);
        tx.send(Item::from_clipboard(
            101,
            Content::Text("pending".into()),
            None,
        ))
        .unwrap();
        history.set_enabled(false);
        history.poll();
        assert!(history.entries.is_empty() && history.search.is_empty());
        assert_eq!(stopped.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn capture_and_recording_filters_follow_actual_events_and_the_history_switch() {
        let path = std::path::Path::new("record.mp4");
        let mut h = History::default();
        h.recording(path);
        assert!(h.entries.is_empty());
        let (cancel, _rx) = mpsc::channel();
        let (tx, items) = mpsc::channel();
        h.worker = Some(Watch {
            _cancel: cancel,
            items,
        });
        h.recording(path);
        assert!(Filter::Recording.includes(&h.entries[0]) && Filter::Files.includes(&h.entries[0]));
        let image = Content::Image(RgbaImage::new(4, 4));
        h.captured.push_front(2);
        tx.send(Item::from_clipboard(2, image.clone(), None))
            .unwrap();
        h.poll();
        h.add(Item::from_content(3, &image));
        assert!(Filter::Capture.includes(&h.entries[0]) && Filter::Images.includes(&h.entries[0]));
        assert_eq!(h.entries.len(), 2);
        assert!(!Filter::Recording.includes(&h.entries[0]));
        h.set_enabled(false);
        assert!(h.entries.is_empty());
    }

    #[test]
    fn history_renders_search_results_in_a_small_window() {
        struct TestView(History);
        impl cpui::App for TestView {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.ui(ui);
            }
        }
        let mut history = History::default();
        history.add(text(1, "Example"));
        history.add(Item::from_content(2, &Content::Image(RgbaImage::new(8, 4))));
        let mut view = TestView(history);
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut out = cpui::Offscreen::new(460., 520., 1.).unwrap();
        ctx.frame(&mut out, &mut view);
        let all = out.snapshot().pixels.to_vec();
        view.0.search = "missing".into();
        ctx.frame(&mut out, &mut view);
        // Compare only the content below the search field.
        assert!(all[460 * 115..] != out.snapshot().pixels[460 * 115..]);
    }
}
