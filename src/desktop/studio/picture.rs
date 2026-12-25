//! Standalone shell dialogs, with the current capture or pin as their owner.
//! Shell COM and disk I/O run on an STA, even when Xoop started in the tray.
use super::{Origin, file_stem};
use crate::desktop::StillFormat;
use anyhow::{Context, Result};
use image::RgbaImage;
#[cfg(windows)]
use std::{ffi::OsString, os::windows::ffi::OsStringExt};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};
#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{Common::COMDLG_FILTERSPEC, *},
    },
    core::{GUID, HRESULT, HSTRING, w},
};

pub(super) struct Save {
    pub image: RgbaImage,
    pub origin: Origin,
    pub close_editor: bool,
    pub desktop: bool,
    pub format: StillFormat,
}

pub(super) enum Outcome {
    Open(PathBuf),
    Saved(Save),
    Cancelled,
}

pub(super) struct Picker {
    #[cfg(windows)]
    owner: usize,
    rx: Receiver<Result<Outcome>>,
}

pub(super) fn owner(ui: &cpui::Ui<'_>) -> usize {
    crate::desktop::window_hwnd(ui).map_or(0, |hwnd| hwnd as usize)
}

#[cfg(windows)]
fn existing(owner: usize) -> Option<HWND> {
    (owner != 0
        && crate::platform::window_pid(owner as _) == std::process::id()
        && crate::platform::visible(owner as _))
    .then_some(HWND(owner as _))
}

fn launch<T: Send + 'static>(
    wake: cpui::Waker,
    run: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<Receiver<Result<T>>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("Xoop file dialog".into())
        .spawn(move || {
            let _ = tx.send(run());
            wake.wake();
        })?;
    Ok(rx)
}

pub(in crate::desktop) type Album = Receiver<Result<Option<(PathBuf, StillFormat)>>>;

pub(in crate::desktop) fn choose_album(ui: &cpui::Ui<'_>, format: StillFormat) -> Result<Album> {
    let owner = owner(ui);
    launch(ui.waker(), move || {
        choose(owner, Some((format, false)))?
            .map(|(path, index)| Ok((path, selected_format(index)?)))
            .transpose()
    })
}

impl Picker {
    pub fn start(owner: usize, save: Option<Save>, wake: cpui::Waker) -> Result<Self> {
        let rx = launch(wake, move || {
            let options = save.as_ref().map(|s| (s.format, s.desktop));
            finish(save, choose(owner, options)?)
        })?;
        Ok(Self {
            #[cfg(windows)]
            owner,
            rx,
        })
    }

    pub fn focus(&self) {
        #[cfg(windows)]
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetLastActivePopup, SetForegroundWindow,
        };
        #[cfg(windows)]
        if let Some(owner) = existing(self.owner) {
            let popup = unsafe { GetLastActivePopup(owner.0) };
            if popup != owner.0 && existing(popup as usize).is_some() {
                unsafe {
                    SetForegroundWindow(popup);
                }
            }
        }
    }

    pub fn poll(&self) -> Option<Result<Outcome>> {
        match self.rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("操作失败"))),
        }
    }
}

fn selected_format(index: u32) -> Result<StillFormat> {
    StillFormat::ALL
        .get(index.wrapping_sub(1) as usize)
        .copied()
        .context("导出失败")
}

pub(super) fn finish(save: Option<Save>, choice: Option<(PathBuf, u32)>) -> Result<Outcome> {
    let Some((path, index)) = choice else {
        return Ok(Outcome::Cancelled);
    };
    let Some(save) = save else {
        return Ok(Outcome::Open(path));
    };
    selected_format(index)?.save_as(&path, &save.image)?;
    Ok(Outcome::Saved(save))
}

#[cfg(windows)]
struct Apartment;
#[cfg(windows)]
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

// Separate Explorer history for manually saved screenshots. A newly installed
// profile starts on the desktop, independent of automatic capture storage.
#[cfg(windows)]
const SHOT: GUID = GUID::from_u128(0x331ccc5b_65d2_4044_8a56_4572c7dc8a49);
#[cfg(windows)]
const OTHER: GUID = GUID::from_u128(0x9b872741_03ab_413f_8b4d_9319e57647bc);

#[cfg(windows)]
fn choose(owner: usize, save: Option<(StillFormat, bool)>) -> Result<Option<(PathBuf, u32)>> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
    let _apartment = Apartment;
    // The shell copies file specs. Keep backing strings alive through Show.
    let names = StillFormat::ALL.map(|f| HSTRING::from(f.label()));
    let patterns = StillFormat::ALL.map(|f| HSTRING::from(format!("*.{}", f.extension())));
    unsafe {
        let class = if save.is_some() {
            FileSaveDialog
        } else {
            FileOpenDialog
        };
        let dialog: IFileDialog = CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER)?;
        let flags =
            dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
        if let Some((format, desktop)) = save {
            dialog.SetClientGuid(if desktop { &OTHER } else { &SHOT })?;
            dialog.SetOptions(flags | FOS_OVERWRITEPROMPT | FOS_STRICTFILETYPES)?;
            let filters = std::array::from_fn::<_, 4, _>(|i| COMDLG_FILTERSPEC {
                pszName: windows::core::PCWSTR(names[i].as_ptr()),
                pszSpec: windows::core::PCWSTR(patterns[i].as_ptr()),
            });
            dialog.SetFileTypes(&filters)?;
            let index = StillFormat::ALL
                .iter()
                .position(|f| *f == format)
                .unwrap_or_default();
            dialog.SetFileTypeIndex(index as u32 + 1)?;
            dialog.SetDefaultExtension(&HSTRING::from(format.extension()))?;
            dialog.SetFileName(&HSTRING::from(file_stem()))?;
            if let Ok(folder) =
                SHGetKnownFolderItem::<IShellItem>(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)
            {
                if desktop {
                    let _ = dialog.SetFolder(&folder);
                } else {
                    let _ = dialog.SetDefaultFolder(&folder);
                }
            }
        } else {
            dialog.SetOptions(flags | FOS_FILEMUSTEXIST)?;
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("PNG / JPEG / WebP / BMP / GIF / TIFF"),
                pszSpec: w!("*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif;*.tif;*.tiff"),
            }])?;
        }
        if let Err(e) = dialog.Show(existing(owner)) {
            if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(None);
            }
            return Err(e.into());
        }
        let index = dialog.GetFileTypeIndex()?;
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let value = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some((PathBuf::from(value), index)))
    }
}

#[cfg(target_os = "macos")]
fn dialog(filename: Option<&str>, desktop: bool) -> Result<Option<PathBuf>> {
    // Standard Additions presents the real system file chooser from a helper
    // process so CPUI continues to redraw. Keep arguments out of script text.
    let script = r#"on run argv
    try
        activate
        if (count of argv) = 0 then
            return POSIX path of (choose file of type {"public.image"})
        else if item 2 of argv is "desktop" then
            return POSIX path of (choose file name default name (item 1 of argv) default location (path to desktop))
        else
            return POSIX path of (choose file name default name (item 1 of argv))
        end if
    on error number -128
        return ""
    end try
end run"#;
    let mut cmd = crate::desktop::command("osascript");
    cmd.args(["-e", script, "--"]);
    if let Some(name) = filename {
        cmd.args([name, if desktop { "desktop" } else { "previous" }]);
    }
    let result = cmd.output()?;
    anyhow::ensure!(result.status.success(), "操作失败");
    let value = String::from_utf8(result.stdout)?;
    let value = value.strip_suffix('\n').unwrap_or(&value);
    Ok((!value.is_empty()).then(|| PathBuf::from(value)))
}

#[cfg(target_os = "linux")]
fn desktop_directory() -> Option<PathBuf> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    // A localized or relocated desktop need not be ~/Desktop. Pass the
    // path as one native argument, including for non-UTF-8 home directories.
    if let Some(program) = crate::desktop::unix::installed("xdg-user-dir")
        && let Ok(output) = std::process::Command::new(program).arg("DESKTOP").output()
        && output.status.success()
    {
        let mut bytes = output.stdout;
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        let dir = PathBuf::from(OsString::from_vec(bytes));
        if dir.is_absolute() && dir.is_dir() {
            return Some(dir);
        }
    }
    let dir = PathBuf::from(std::env::var_os("HOME")?).join("Desktop");
    (dir.is_absolute() && dir.is_dir()).then_some(dir)
}

#[cfg(target_os = "linux")]
fn dialog(filename: Option<&str>, desktop: bool) -> Result<Option<PathBuf>> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let mut name = desktop
        .then(desktop_directory)
        .flatten()
        .unwrap_or_default();
    if let Some(file) = filename {
        name.push(file)
    }
    for program in ["zenity", "kdialog"] {
        let mut cmd = crate::desktop::command(program);
        if program == "zenity" {
            cmd.args(["--file-selection", "--title=Xoop"]);
            if filename.is_some() {
                cmd.args(["--save", "--confirm-overwrite", "--filename"])
                    .arg(&name);
            }
        } else {
            cmd.arg(if filename.is_some() {
                "--getsavefilename"
            } else {
                "--getopenfilename"
            })
            .arg(&name);
        }
        let output = match cmd.output() {
            Ok(result) => result,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        if output.status.code() == Some(1) {
            return Ok(None);
        }
        anyhow::ensure!(output.status.success(), "操作失败");
        let mut value = output.stdout;
        if value.last() == Some(&b'\n') {
            value.pop();
        }
        return Ok((!value.is_empty()).then(|| PathBuf::from(OsString::from_vec(value))));
    }
    anyhow::bail!("Xoop: zenity / kdialog")
}

#[cfg(unix)]
fn choose(_owner: usize, save: Option<(StillFormat, bool)>) -> Result<Option<(PathBuf, u32)>> {
    let name = save.map(|(fmt, _)| format!("{}.{}", file_stem(), fmt.extension()));
    let Some(path) = dialog(name.as_deref(), save.is_some_and(|(_, d)| d))? else {
        return Ok(None);
    };
    anyhow::ensure!(path.is_absolute(), "操作失败");
    let Some((format, _)) = save else {
        return Ok(Some((path, 1)));
    };
    let index = match path.extension() {
        Some(ext) => StillFormat::ALL.iter().position(|f| {
            ext.eq_ignore_ascii_case(f.extension())
                || (*f == StillFormat::Jpeg && ext.eq_ignore_ascii_case("jpeg"))
        }),
        None => StillFormat::ALL.iter().position(|f| *f == format),
    }
    .context("导出失败")?;
    Ok(Some((path, index as u32 + 1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_type_index_controls_encoding_and_cancel_never_writes() {
        let dir = tempfile::tempdir().unwrap();
        let save = || Save {
            image: RgbaImage::new(9, 7),
            origin: Origin::Edited,
            close_editor: true,
            desktop: false,
            format: StillFormat::Png,
        };
        let path = dir.path().join("截图 01.png");
        assert!(matches!(finish(Some(save()), None), Ok(Outcome::Cancelled)));
        assert!(matches!(finish(None, Some((path.clone(), 1))), Ok(Outcome::Open(p)) if p == path));
        for index in [0, 5] {
            assert!(finish(Some(save()), Some((path.clone(), index))).is_err());
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        for (i, format) in StillFormat::ALL.into_iter().enumerate() {
            let result = finish(Some(save()), Some((path.clone(), i as u32 + 1))).unwrap();
            assert!(matches!(result, Outcome::Saved(_)));
            let file = path.with_extension(format.extension());
            assert_eq!(
                image::guess_format(&std::fs::read(&file).unwrap()).unwrap(),
                image::ImageFormat::from_path(&file).unwrap()
            );
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 4);
    }
}
