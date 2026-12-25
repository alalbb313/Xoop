//! Explorer targets of a CPUI file drag. The shell can request CF_HDROP
//! before mouse-up. Never relocate an icon during such a probe.
use super::{Display, POINT, Path, PathBuf};
use std::io::{self, Read};
use windows::{
    Win32::{
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, IServiceProvider},
            Variant::VARIANT,
        },
        UI::Shell::{
            FOLDERID_Desktop, IFolderView2, IPersistFolder2, IShellBrowser, IShellFolder,
            IShellView, IShellWindows, KF_FLAG_DEFAULT, SHGetKnownFolderPath, SHGetNameFromIDList,
            SID_STopLevelBrowser, SIGDN_FILESYSPATH, SVSI_POSITIONITEM, SVSI_SELECT, SWC_BROWSER,
            SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
        },
    },
    core::{HSTRING, Interface},
};
use windows_sys::Win32::{
    Graphics::Gdi::ScreenToClient,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
        WindowsAndMessaging::{GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, WindowFromPoint},
    },
};

fn files_equal(a: &Path, b: &Path) -> io::Result<bool> {
    let dst = b.metadata()?;
    let src = a.metadata()?;
    if !dst.is_file() || !src.is_file() || src.len() != dst.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    let mut remaining = src.len();
    let mut left = vec![0; 65536];
    let mut right = vec![0; 65536];
    while remaining > 0 {
        let n = remaining.min(left.len() as u64) as usize;
        a.read_exact(&mut left[..n])?;
        b.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Ok(false);
        }
        remaining -= n as u64;
    }
    Ok(true)
}

struct Folder {
    path: PathBuf,
    desktop: bool,
    view: IShellView,
    items: IFolderView2,
    folder: IShellFolder,
}

impl Folder {
    fn target(pt: POINT) -> Option<Self> {
        unsafe {
            let root = GetAncestor(WindowFromPoint(pt), GA_ROOT);
            let mut name = [0u16; 64];
            let n = GetClassNameW(root, name.as_mut_ptr(), name.len() as i32);
            let desktop = match String::from_utf16_lossy(&name[..n.max(0) as usize]).as_str() {
                "Progman" | "WorkerW" => true,
                "CabinetWClass" | "ExploreWClass" => false,
                _ => return None,
            };
            let shell: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
            let location = if desktop {
                VARIANT::default()
            } else {
                VARIANT::from(root as isize as i32)
            };
            let mut window = 0;
            let dispatch = shell
                .FindWindowSW(
                    &location,
                    &location,
                    if desktop { SWC_DESKTOP } else { SWC_BROWSER },
                    &mut window,
                    SWFO_NEEDDISPATCH,
                )
                .ok()?;
            if !desktop && window != root as isize as i32 {
                return None;
            }
            let provider = dispatch.cast::<IServiceProvider>().ok()?;
            let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser).ok()?;
            let view = browser.QueryActiveShellView().ok()?;
            let items = view.cast::<IFolderView2>().ok()?;
            let folder = items.GetFolder::<IShellFolder>().ok()?;
            let raw = if desktop {
                SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?
            } else {
                let current = folder.cast::<IPersistFolder2>().ok()?.GetCurFolder().ok()?;
                if current.is_null() {
                    return None;
                }
                let name = SHGetNameFromIDList(current, SIGDN_FILESYSPATH);
                CoTaskMemFree(Some(current.cast()));
                name.ok()?
            };
            if raw.is_null() {
                return None;
            }
            let path = raw.to_string().ok();
            CoTaskMemFree(Some(raw.0.cast()));
            let path = PathBuf::from(path?);
            path.is_absolute().then_some(Self {
                path,
                desktop,
                view,
                items,
                folder,
            })
        }
    }

    fn reposition(&self, file: &Path, mut at: POINT) -> Option<()> {
        let name = HSTRING::from(file.file_name()?);
        unsafe {
            let window = self.view.GetWindow().ok()?;
            if ScreenToClient(window.0, &mut at) == 0 {
                return None;
            }
            let mut child = std::ptr::null_mut();
            self.folder
                .ParseDisplayName(window, None, &name, None, &mut child, std::ptr::null_mut())
                .ok()?;
            if child.is_null() {
                return None;
            }
            let point = windows::Win32::Foundation::POINT { x: at.x, y: at.y };
            let result = self.items.SelectAndPositionItems(
                1,
                &child.cast_const(),
                Some(&point),
                (SVSI_POSITIONITEM.0 | SVSI_SELECT.0) as u32,
            );
            CoTaskMemFree(Some(child.cast()));
            result.ok()
        }
    }
}

pub(super) fn drag(paths: &[String], display: Display, bottom: f32) -> cpui::DragOut {
    let files: Vec<_> = paths.iter().map(PathBuf::from).collect();
    cpui::DragOut::files_later(files.len(), move || {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) == 0 || GetAsyncKeyState(VK_LBUTTON as i32) < 0 } {
            return files;
        }
        let (left, top) = display.physical(0., 0.);
        let (right, low) = display.physical(display.width(), bottom);
        if (left..right).contains(&pt.x) && (top..low).contains(&pt.y) {
            return vec![];
        }
        let Some(folder) = Folder::target(pt) else {
            return files;
        };
        let single = files.len() == 1;
        files
            .into_iter()
            .filter(|file| {
                let Some(name) = file.file_name() else {
                    return true;
                };
                let target = folder.path.join(name);
                let same = target
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&file.to_string_lossy());
                if !same && !files_equal(file, &target).unwrap_or(false) {
                    return true;
                }
                if folder.desktop && single {
                    let _ = folder.reposition(&target, pt);
                }
                false
            })
            .collect()
    })
}
