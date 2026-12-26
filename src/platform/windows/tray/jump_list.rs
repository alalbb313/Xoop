//! Explorer owns the taskbar button's menu, separately from the tray popup.
use super::Tray;
use crate::{
    i18n::tr,
    update::{CHECK_FOR_UPDATES, CHECK_UPDATES_ARG},
};
use anyhow::Result;
use windows::{
    Win32::{
        Storage::EnhancedStorage::PKEY_Title,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
                StructuredStorage::{PROPVARIANT, PVCHF_DEFAULT, PropVariantChangeType},
            },
            Variant::VT_LPWSTR,
        },
        UI::Shell::{
            Common::{IObjectArray, IObjectCollection},
            DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW,
            PropertiesSystem::IPropertyStore,
            ShellLink,
        },
    },
    core::{HSTRING, Interface},
};

impl Tray {
    pub(crate) fn refresh_tasks(app_id: &'static str) {
        // Shell calls can block. Serialize changes and read the current language
        // on the worker so an earlier translation cannot overwrite a later one.
        static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let result = std::thread::Builder::new()
            .name("xoop-jump-list".into())
            .spawn(move || {
                let _guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
                if let Err(e) = publish(app_id) {
                    eprintln!("无法更新任务栏菜单 • {e:#}");
                }
            });
        if let Err(e) = result {
            eprintln!("无法启动任务栏菜单线程 • {e}");
        }
    }
}

struct Apartment;

impl Apartment {
    fn new() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn update_task(_apartment: &Apartment) -> Result<IShellLinkW> {
    let exe = HSTRING::from(std::env::current_exe()?.as_os_str());
    // Both Setup and portable builds must reopen this exact executable.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&exe)?;
        link.SetIconLocation(&exe, 0)?;
        link.SetArguments(&HSTRING::from(CHECK_UPDATES_ARG))?;
        let store: IPropertyStore = link.cast()?;
        let mut title = PROPVARIANT::default();
        PropVariantChangeType(
            &mut title,
            &PROPVARIANT::from(tr(CHECK_FOR_UPDATES)),
            PVCHF_DEFAULT,
            VT_LPWSTR,
        )?;
        store.SetValue(&PKEY_Title, &title)?;
        store.Commit()?;
        Ok(link)
    }
}

fn publish(app_id: &str) -> Result<()> {
    let apartment = Apartment::new()?;
    let link = update_task(&apartment)?;
    // Keep every interface in the worker's apartment. Only add an application
    // task, never recent documents or destinations removed by the user.
    unsafe {
        let tasks: IObjectCollection =
            CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        tasks.AddObject(&link)?;
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        list.SetAppID(&HSTRING::from(app_id))?;
        let mut slots = 0;
        let _removed: IObjectArray = list.BeginList(&mut slots)?;
        if let Err(e) = list.AddUserTasks(&tasks).and_then(|_| list.CommitList()) {
            let _ = list.AbortList();
            return Err(e.into());
        }
    }
    Ok(())
}

#[test]
fn task_has_a_localized_title_and_requests_the_gui_updater() -> Result<()> {
    // Inspect an in-memory link without modifying the user's Jump List.
    let apartment = Apartment::new()?;
    let link = update_task(&apartment)?;
    let mut args = [0; 64];
    unsafe {
        link.GetArguments(&mut args)?;
        let store: IPropertyStore = link.cast()?;
        let title = store.GetValue(&PKEY_Title)?;
        assert_eq!(
            windows::core::BSTR::try_from(&title)?.to_string(),
            tr(CHECK_FOR_UPDATES)
        );
    }
    let end = args.iter().position(|&x| x == 0).unwrap();
    assert_eq!(String::from_utf16(&args[..end])?, CHECK_UPDATES_ARG);
    Ok(())
}
