//! AppKit material behind the preview only. The transparent overlay itself
//! remains click-through and never becomes the key window.
use crate::{layout::Rect, platform::Target};
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSView, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
};
use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSNumber};
use raw_window_handle::RawWindowHandle;
use std::{
    ffi::{c_char, c_void},
    ptr::NonNull,
};

pub struct Material {
    view: Retained<NSVisualEffectView>,
    frame: Option<(Rect, f32, f32)>,
}
impl Material {
    pub fn new(handle: RawWindowHandle) -> Option<Self> {
        let RawWindowHandle::AppKit(raw) = handle else {
            return None;
        };
        let mtm = MainThreadMarker::new()?;
        // SAFETY: GPUI owns a live view for the duration of this call.
        let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
        let content = view.window()?.contentView()?;
        let fx =
            NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), CGRect::default());
        fx.setMaterial(NSVisualEffectMaterial::HUDWindow);
        fx.setState(NSVisualEffectState::Active);
        fx.setWantsLayer(true);
        fx.layer()?.setMasksToBounds(true);
        content.addSubview_positioned_relativeTo(&fx, NSWindowOrderingMode::Below, None);
        fx.setHidden(true);
        Some(Self {
            view: fx,
            frame: None,
        })
    }
    pub fn update(&mut self, r: Option<Rect>, radius: f32, height: f32) {
        // Ring-only rotation must not relayout the native backdrop each tick.
        let frame = r.map(|rect| (rect, radius, height));
        if self.frame == frame {
            return;
        }
        if self.frame.is_some() != frame.is_some() {
            self.view.setHidden(frame.is_none());
        }
        let radius_changed = self.frame.is_none_or(|(_, old, _)| old != radius);
        self.frame = frame;
        if let Some(r) = r {
            self.view.setFrame(CGRect::new(
                CGPoint::new(r.x.into(), (height - r.y - r.h).into()),
                CGSize::new(r.w.into(), r.h.into()),
            ));
            if radius_changed && let Some(layer) = self.view.layer() {
                layer.setCornerRadius(radius.into());
            }
        }
    }
}

/// SkyLight is already loaded by AppKit. A missing symbol, inaccessible
/// window or unsupported return format falls back to the configured radius.
pub fn radius(t: &Target) -> Option<f32> {
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    type Opaque = *mut CFType;
    let wid = t.window_id().ok()?;
    let ids = NSArray::from_retained_slice(&[NSNumber::numberWithUnsignedInt(wid)]);
    // SAFETY: macOS RTLD_DEFAULT is -2. Each function has the C signature
    // of the corresponding SkyLightSymbolLoader entry. Never call null.
    unsafe {
        macro_rules! symbol {
            ($name:literal,$ty:ty) => {{
                let p = NonNull::new(dlsym(
                    (-2isize) as *mut _,
                    concat!($name, "\0").as_ptr().cast(),
                ))?;
                std::mem::transmute::<*mut c_void, $ty>(p.as_ptr())
            }};
        }
        let main = symbol!("SLSMainConnectionID", unsafe extern "C" fn() -> u32);
        let query = symbol!(
            "SLSWindowQueryWindows",
            unsafe extern "C" fn(u32, *const NSArray<NSNumber>, u32) -> Opaque
        );
        let results = symbol!(
            "SLSWindowQueryResultCopyWindows",
            unsafe extern "C" fn(Opaque) -> Opaque
        );
        let advance = symbol!(
            "SLSWindowIteratorAdvance",
            unsafe extern "C" fn(Opaque) -> bool
        );
        let window_id = symbol!(
            "SLSWindowIteratorGetWindowID",
            unsafe extern "C" fn(Opaque) -> u32
        );
        let get = symbol!(
            "SLSWindowIteratorGetResolvedCornerRadii",
            unsafe extern "C" fn(Opaque, u32) -> *mut NSArray
        );
        let q = CFRetained::from_raw(NonNull::new(query(main(), &*ids, 0))?);
        let iter = CFRetained::from_raw(NonNull::new(results(CFRetained::as_ptr(&q).as_ptr()))?);
        let it = CFRetained::as_ptr(&iter).as_ptr();
        if !advance(it) || window_id(it) != wid {
            return None;
        }
        let radii = Retained::from_raw(get(it, wid))?;
        if radii.count() != 4 {
            return None;
        }
        let value = radii
            .objectAtIndex(0)
            .downcast::<NSNumber>()
            .ok()?
            .doubleValue() as f32;
        (0.0..=100.0).contains(&value).then_some(value)
    }
}
