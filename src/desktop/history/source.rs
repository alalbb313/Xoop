//! Small clipboard-owner icons. Paths stay in the watcher and are never
//! added to history entries, settings or the clipboard itself.
use cpui::Bitmap;
use std::collections::VecDeque;
#[cfg(windows)]
use std::ptr::null_mut;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{CloseHandle, MAX_PATH},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
        GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
    },
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::{Shell::ExtractIconExW, WindowsAndMessaging::DestroyIcon},
};

#[cfg(windows)]
const LIMIT: usize = 16;
#[cfg(windows)]
const SIDE: i32 = 16;

#[cfg(windows)]
#[derive(Default)]
pub(super) struct Icons(VecDeque<(String, Bitmap)>);

#[cfg(windows)]
impl Icons {
    pub(super) fn lookup(&mut self, pid: u32) -> Option<Bitmap> {
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        // Resolve every time. Windows may reuse a PID after a process exits.
        let path = executable(pid)?;
        let entry = if let Some(i) = self.0.iter().position(|(key, _)| key == &path) {
            self.0.remove(i)?
        } else {
            let image = extract(&path)?;
            (path, image)
        };
        self.0.truncate(LIMIT - 1);
        self.0.push_front(entry);
        Some(self.0.front()?.1.clone())
    }
}

#[cfg(windows)]
fn executable(pid: u32) -> Option<String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    // Shell icon extraction uses a conventional, MAX_PATH-sized file name.
    let mut path = [0u16; MAX_PATH as usize];
    let mut len = path.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(process) };
    if ok == 0 {
        return None;
    }
    String::from_utf16(path.get(..len as usize)?).ok()
}

#[cfg(windows)]
fn local_name(path: &str) -> bool {
    let bytes = path.as_bytes();
    if !matches!(bytes, [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\', ..]) {
        return false;
    }
    let relative = &path[3..];
    if relative.contains([':', '/', '\0', '%', '"'])
        || relative
            .split('\\')
            .any(|part| part.is_empty() || part.ends_with(['.', ' ']))
    {
        return false;
    }
    true
}

#[cfg(windows)]
fn candidate(path: &str) -> bool {
    if !local_name(path) {
        return false;
    }
    let relative = &path[3..];
    let name = relative
        .rsplit('\\')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    name.len() > 4 && name.ends_with(".exe") && !name.starts_with("xoop")
}

#[cfg(windows)]
fn local_file(path: &str) -> Option<Vec<u16>> {
    if !local_name(path) {
        return None;
    }
    let mut wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let root = [wide[0], wide[1], wide[2], 0];
    const DRIVE_FIXED: u32 = 3;
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return None;
    }
    // Check each component before descending. A local drive can contain
    // junctions to shares or cloud placeholders that fetch files on access.
    for i in 3..wide.len() {
        if wide[i] != b'\\' as u16 && wide[i] != 0 {
            continue;
        }
        let end = std::mem::replace(&mut wide[i], 0);
        let flags = unsafe { GetFileAttributesW(wide.as_ptr()) };
        wide[i] = end;
        let excluded = FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
        if flags == INVALID_FILE_ATTRIBUTES
            || flags & excluded != 0
            || (flags & FILE_ATTRIBUTE_DIRECTORY != 0) != (end != 0)
        {
            return None;
        }
    }
    Some(wide)
}

#[cfg(windows)]
fn extract(path: &str) -> Option<Bitmap> {
    if !candidate(path) {
        return None;
    }
    let wide = local_file(path)?;
    // Ask only for the executable's first small icon. Never resolve a
    // shortcut, a clipboard file or a shell handler for an unknown format.
    let mut icon = null_mut();
    let count = unsafe { ExtractIconExW(wide.as_ptr(), 0, null_mut(), &mut icon, 1) };
    if count != 1 || icon.is_null() {
        return None;
    }
    let pixels = crate::desktop::capture::icon_rgba(icon, SIDE, SIDE);
    unsafe { DestroyIcon(icon) };
    let pixels = pixels?;
    if !pixels.pixels().any(|pixel| pixel[3] != 0) {
        return None;
    }
    Bitmap::from_rgba(SIDE as u32, SIDE as u32, pixels.into_raw())
}

// Artwork is owned by the open panel, never by the clipboard archive. A
// single bounded worker serves its rows and exits when the popup closes.
use super::{CF_HDROP, Item, Source};
use std::sync::{Arc, OnceLock, Weak, mpsc};

pub(super) type FileImage = OnceLock<Option<Bitmap>>;
const PREVIEW_QUEUE: usize = 32;

struct Request {
    image: Weak<FileImage>,
    paths: Arc<[u8]>,
    recording: bool,
}

struct Artwork {
    worker: mpsc::SyncSender<Request>,
    visible: Vec<Arc<FileImage>>,
}

#[cfg(windows)]
fn artwork(req: &Request) -> Option<Bitmap> {
    use windows_sys::Win32::{
        Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
        UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW},
    };
    let paths = super::decode_files(&req.paths)?;
    let first = paths.first()?;
    let path = std::path::Path::new(first);
    let ext = path.extension().and_then(|v| v.to_str()).unwrap_or("");
    if req.recording {
        if paths.len() != 1
            || !matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4" | "webm" | "gif" | "webp" | "apng" | "png"
            )
        {
            return None;
        }
        local_file(first)?;
        return crate::desktop::rack::cover(path, 160);
    }

    // Use only an extension and synthetic filename. Explorer must never
    // resolve a copied shortcut, remote path, executable or cloud file.
    let ext = if ext.len() <= 16 && ext.bytes().all(|c| c.is_ascii_alphanumeric()) {
        ext
    } else {
        ""
    };
    let name: Vec<u16> = format!("item.{ext}").encode_utf16().chain([0]).collect();
    let mut info = SHFILEINFOW::default();
    let result = unsafe {
        SHGetFileInfoW(
            name.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_USEFILEATTRIBUTES,
        )
    };
    if result == 0 || info.hIcon.is_null() {
        return None;
    }
    let image = crate::desktop::capture::icon_rgba(info.hIcon, 32, 32);
    unsafe { DestroyIcon(info.hIcon) };
    Bitmap::from_rgba(32, 32, image?.into_raw())
}

#[cfg(unix)]
fn artwork(req: &Request) -> Option<Bitmap> {
    // Do not open arbitrary file references from the passive clipboard.
    if !req.recording {
        return None;
    }
    let paths = super::decode_files(&req.paths)?;
    let path = std::path::Path::new(paths.first()?);
    if paths.len() != 1 || !path.is_absolute() || !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    crate::desktop::rack::cover(path, 160)
}

impl Artwork {
    fn new(waker: cpui::Waker) -> Option<Self> {
        let (worker, requests) = mpsc::sync_channel::<Request>(PREVIEW_QUEUE);
        std::thread::Builder::new()
            .name("Xoop file previews".into())
            .spawn(move || {
                #[cfg(windows)]
                use windows_sys::Win32::System::Com::{
                    COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
                };
                #[cfg(windows)]
                if unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) } < 0 {
                    return;
                }
                for request in requests {
                    if let Some(slot) = request.image.upgrade() {
                        let bitmap = artwork(&request);
                        let repaint = bitmap.is_some();
                        let _ = slot.set(bitmap);
                        if repaint {
                            waker.wake();
                        }
                    }
                }
                #[cfg(windows)]
                unsafe {
                    CoUninitialize()
                };
            })
            .ok()?;
        Some(Self {
            worker,
            visible: vec![],
        })
    }

    // Each popup owns only its viewport plus overscan. Upgrade before
    // replacing the old set so overlapping rows and open popups share work.
    fn refresh(&mut self, items: &mut VecDeque<Item>, rows: &[usize]) -> bool {
        if rows.len() == self.visible.len()
            && self
                .visible
                .iter()
                .zip(rows)
                .all(|(slot, &i)| Arc::as_ptr(slot) == items[i].file_art.as_ptr())
        {
            return false;
        }
        let mut next = Vec::with_capacity(rows.len());
        let mut retry = false;
        for &i in rows {
            let item = &mut items[i];
            if item.format != CF_HDROP {
                continue;
            }
            if let Some(image) = item.file_art.upgrade() {
                next.push(image);
                continue;
            }
            if retry {
                continue;
            }
            let image = Arc::new(FileImage::new());
            let request = Request {
                image: Arc::downgrade(&image),
                paths: item.data.clone(),
                recording: item.source == Source::Recording,
            };
            match self.worker.try_send(request) {
                Ok(()) => {
                    item.file_art = Arc::downgrade(&image);
                    next.push(image);
                }
                Err(mpsc::TrySendError::Full(_)) => retry = true,
                Err(mpsc::TrySendError::Disconnected(_)) => {}
            }
        }
        self.visible = next;
        retry
    }
}

pub(super) fn file_artwork(ui: &mut cpui::Ui<'_>, items: &mut VecDeque<Item>, rows: &[usize]) {
    let waker = ui.waker();
    let retry = ui.local_mut("xoop-file-images", Option::<Artwork>::default, |state| {
        if state.is_none() && !rows.is_empty() {
            *state = Artwork::new(waker);
        }
        state
            .as_mut()
            .is_some_and(|cache| cache.refresh(items, rows))
    });
    if retry {
        ui.request_repaint_after(std::time::Duration::from_millis(80));
    }
}

pub(super) fn file_image(item: &Item) -> Option<Bitmap> {
    item.file_art.upgrade()?.get()?.clone()
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use crate::desktop::history::Content;

    fn files(count: u32) -> VecDeque<Item> {
        (0..count)
            .map(|id| Item::from_content(id, &Content::Files(vec![format!("file-{id}")])))
            .collect()
    }

    #[test]
    fn filtered_popups_share_previews_and_release_scrolled_rows() {
        let mut items = files(200);
        let (worker, queue) = mpsc::sync_channel(PREVIEW_QUEUE);
        let mut panel = Artwork {
            worker: worker.clone(),
            visible: vec![],
        };
        let mut envelope = Artwork {
            worker,
            visible: vec![],
        };
        assert!(!panel.refresh(&mut items, &[199, 25]));
        assert!(!envelope.refresh(&mut items, &[199]));
        assert_eq!(queue.try_iter().count(), 2);
        assert!(!panel.refresh(&mut items, &[42]));
        assert!(items[25].file_art.upgrade().is_none());
        assert!(items[199].file_art.upgrade().is_some());
        assert!(!envelope.refresh(&mut items, &[]));
        assert!(items[199].file_art.upgrade().is_none());
        assert!(items[42].file_art.upgrade().is_some());
    }

    #[test]
    fn backpressure_retries_missing_previews_without_dropping_existing_rows() {
        let mut items = files(3);
        let (worker, queue) = mpsc::sync_channel(1);
        let mut panel = Artwork {
            worker,
            visible: vec![],
        };
        assert!(!panel.refresh(&mut items, &[2]));
        assert!(panel.refresh(&mut items, &[1, 2]));
        assert!(items[1].file_art.upgrade().is_none());
        let original = queue.try_recv().unwrap().image;
        assert!(original.upgrade().is_some());
        assert!(!panel.refresh(&mut items, &[1, 2]));
        assert!(original.ptr_eq(&items[2].file_art));
        assert_eq!(queue.try_iter().count(), 1);
    }
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;

    #[test]
    fn skips_unknown_and_self_owned_clipboards() {
        let mut icons = Icons::default();
        assert!(icons.lookup(0).is_none());
        assert!(icons.lookup(std::process::id()).is_none());
        assert!(icons.0.is_empty());
    }

    #[test]
    fn only_considers_local_executable_names() {
        assert!(candidate(r"C:\Program Files\示例\Editor.EXE"));
        for path in [
            "",
            r"\\server\apps\editor.exe",
            r"\\?\C:\editor.exe",
            r"C:editor.exe",
            r"C:\folder\..\editor.exe",
            r"C:\%TEMP%\editor.exe",
            r"C:\file:editor.exe",
            r"C:\editor.lnk",
            r"C:\Xoop.exe",
            r"C:\Xoop-Rack.exe",
        ] {
            assert!(!candidate(path), "{path}");
        }
    }
}
