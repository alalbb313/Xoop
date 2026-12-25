//! Xoop's Windows 11 taskbar visual-tree extension. Windows XAML calls this
//! object on the thread owning each visual. Only taskbar backgrounds qualify.
#![allow(non_snake_case)]
mod blur;
// The host uses the encoding half of this shared wire format.
#[allow(dead_code)]
mod protocol;
mod surface;
use std::{
    ffi::c_void,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use windows::{
    core::{implement, IUnknown, Interface, Result, GUID, HRESULT, PCWSTR},
    Win32::{
        Foundation::{BOOL, CLASS_E_CLASSNOTAVAILABLE, E_FAIL, E_NOINTERFACE, E_POINTER, S_FALSE},
        System::{
            Com::{
                CoInitializeEx, CoUninitialize, IClassFactory, IClassFactory_Impl,
                COINIT_MULTITHREADED,
            },
            Ole::{IObjectWithSite, IObjectWithSite_Impl},
        },
        UI::Xaml::Diagnostics::*,
    },
};
use windows_sys::Win32::{
    System::Threading::GetCurrentProcessId,
    UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
};

fn in_shell() -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetShellWindow(), &mut pid);
        pid == GetCurrentProcessId()
    }
}

// XAML retains the subscription for the lifetime of the taskbar. Surface
// instances restore their brushes independently when Xoop stops renewing.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

#[no_mangle]
unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if class.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    *out = ptr::null_mut();
    if *class != GUID::from_u128(protocol::CLASS) || !in_shell() {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    factory.query(&*iid, out.cast())
}

#[implement(IClassFactory)]
struct Factory;
impl IClassFactory_Impl for Factory {
    fn CreateInstance(
        &self,
        outer: &Option<IUnknown>,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> Result<()> {
        if iid.is_null() || out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *out = ptr::null_mut();
        }
        if outer.is_some() {
            return Err(E_NOINTERFACE.into());
        }
        let object: IObjectWithSite = Site {
            site: Mutex::new(None),
        }
        .into();
        unsafe { object.query(&*iid, out.cast()).ok() }
    }
    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

#[implement(IObjectWithSite)]
struct Site {
    site: Mutex<Option<IUnknown>>,
}

static SUBSCRIBED: AtomicBool = AtomicBool::new(false);

// AdviseVisualTreeChange dispatches to each owning XAML thread and can
// deadlock if called from one of them. Only the diagnostic subscription
// crosses to the worker. All actual XAML objects stay on their UI threads.
struct Subscription {
    service: IVisualTreeService3,
    callback: IVisualTreeServiceCallback,
}
unsafe impl Send for Subscription {}
impl Subscription {
    fn start(self) {
        unsafe {
            let success = if CoInitializeEx(ptr::null(), COINIT_MULTITHREADED).is_ok() {
                let result = self.service.AdviseVisualTreeChange(&self.callback);
                drop(self);
                CoUninitialize();
                result.is_ok()
            } else {
                false
            };
            if !success {
                SUBSCRIBED.store(false, Ordering::Release);
            }
        }
    }
}

impl IObjectWithSite_Impl for Site {
    fn SetSite(&self, site: &Option<IUnknown>) -> Result<()> {
        *self.site.lock().unwrap_or_else(|e| e.into_inner()) = site.clone();
        let Some(site) = site else { return Ok(()) };
        let service = site.cast::<IVisualTreeService3>()?;
        let watcher: IVisualTreeServiceCallback2 = Watcher {
            diagnostics: site.cast()?,
            sources: Arc::default(),
        }
        .into();
        let subscription = Subscription {
            service,
            callback: watcher.cast()?,
        };
        if !SUBSCRIBED.swap(true, Ordering::AcqRel) {
            if std::thread::Builder::new()
                .spawn(move || subscription.start())
                .is_err()
            {
                SUBSCRIBED.store(false, Ordering::Release);
                return Err(E_FAIL.into());
            }
        }
        Ok(())
    }
    fn GetSite(&self, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if iid.is_null() || out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *out = ptr::null_mut();
        }
        let site = self
            .site
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(E_FAIL)?;
        unsafe { site.query(&*iid, out.cast()).ok() }
    }
}

#[implement(IVisualTreeServiceCallback2)]
struct Watcher {
    diagnostics: IXamlDiagnostics,
    sources: Arc<Mutex<Vec<u64>>>,
}

impl IVisualTreeServiceCallback_Impl for Watcher {
    fn OnVisualTreeChange(
        &self,
        relation: &ParentChildRelation,
        element: &VisualElement,
        change: VisualMutationType,
    ) -> Result<()> {
        // XAML transfers all four BSTRs by value. windows-rs 0.37 uses
        // ManuallyDrop<VisualElement> in this callback's ABI shim.
        let element = unsafe { ptr::read(element) };
        let handle = element.Handle;
        if change == Remove {
            self.sources
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|s| *s != handle);
            surface::remove(handle);
        } else if change == Add {
            if element.Type == "Windows.UI.Xaml.Hosting.DesktopWindowXamlSource" {
                let mut sources = self.sources.lock().unwrap_or_else(|e| e.into_inner());
                if !sources.contains(&handle) {
                    sources.push(handle);
                }
            } else if element.Type == "Windows.UI.Xaml.Shapes.Rectangle" {
                let border = element.Name == "BackgroundStroke";
                if border || element.Name == "BackgroundFill" {
                    surface::queue(
                        &self.diagnostics,
                        self.sources.clone(),
                        handle,
                        relation.Parent,
                        border,
                    );
                }
            }
        }
        Ok(())
    }
}
impl IVisualTreeServiceCallback2_Impl for Watcher {
    fn OnElementStateChanged(&self, _: u64, _: VisualElementState, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
}
