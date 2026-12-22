//! AppKit backdrop under the CPUI surface in settings and the live preview.
use crate::{layout::Rect, platform::Target};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSColor, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView, NSWindowOrderingMode,
};
use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSNumber};
use raw_window_handle::RawWindowHandle;
use std::{
    ffi::{c_char, c_void},
    ptr::NonNull,
};

define_class!(
    // SAFETY: AppKit queries hit testing on the main thread. A backdrop is
    // strictly decorative and must never intercept CPUI's pointer events.
    #[unsafe(super = NSVisualEffectView)]
    #[thread_kind=MainThreadOnly]
    struct XoopBackdrop;
    impl XoopBackdrop {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: CGPoint) -> *mut NSView {
            std::ptr::null_mut()
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            // SAFETY: this is NSVisualEffectView's no-argument drawing hook.
            unsafe { let _: () = msg_send![super(self), updateLayer]; }
            if self.material() != NSVisualEffectMaterial::UnderWindowBackground {
                return;
            }
            // The settings inspector shows the blurred desktop. Keep the
            // backdrop blur, without the extra window fill and desktop tint.
            // The live resizing preview uses its own HUD material.
            let mut layers: Vec<_> = self.layer().into_iter().collect();
            while let Some(layer) = layers.pop() {
                // SAFETY: These are retained sublayers of this effect view
                // only. A null background color leaves their content intact.
                unsafe {
                    if layer.class().name().to_bytes() == b"CAChameleonLayer" {
                        layer.setHidden(true);
                        continue;
                    }
                    let _: () = msg_send![&*layer, setBackgroundColor: std::ptr::null::<objc2_core_graphics::CGColor>()];
                    if let Some(children) = layer.sublayers() {
                        layers.extend(children.to_vec());
                    }
                }
            }
        }
    }
);

pub struct Material {
    view: Retained<XoopBackdrop>,
    flipped: bool,
    frame: Option<(Rect, f32, f32)>,
}
impl Material {
    pub fn settings(handle: RawWindowHandle) -> Option<Self> {
        let material = Self::new(handle)?;
        material
            .view
            .setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
        material
            .view
            .setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        Some(material)
    }

    pub fn new(handle: RawWindowHandle) -> Option<Self> {
        let RawWindowHandle::AppKit(raw) = handle else {
            return None;
        };
        let mtm = MainThreadMarker::new()?;
        // SAFETY: CPUI owns a live view for the duration of this call.
        let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
        let content = view.window()?.contentView()?;
        // SAFETY: XoopBackdrop has no ivars and inherits the NSView initializer.
        let fx: Retained<XoopBackdrop> =
            unsafe { msg_send![XoopBackdrop::alloc(mtm), initWithFrame: CGRect::default()] };
        fx.setMaterial(NSVisualEffectMaterial::HUDWindow);
        fx.setState(NSVisualEffectState::Active);
        fx.setWantsLayer(true);
        content.addSubview_positioned_relativeTo(&fx, NSWindowOrderingMode::Below, None);
        // CPUI draws on a CALayer, not a sibling NSView. AppKit's subview
        // order alone leaves the blur on top of the rendered pixels.
        let layer = fx.layer()?;
        layer.setZPosition(-1.);
        layer.setMasksToBounds(true);
        fx.setHidden(true);
        Some(Self {
            view: fx,
            flipped: content.isFlipped(),
            frame: None,
        })
    }

    /// The uncolored preview only needs a faint outline on its native blur.
    /// Moving this layer never invalidates the full CPUI canvas underneath it.
    pub fn outline(&self, dark: bool) {
        if let Some(layer) = self.view.layer() {
            let color = NSColor::colorWithWhite_alpha(if dark { 1. } else { 0. }, 0.05).CGColor();
            // SAFETY: CALayer's setBorderColor: retains the supplied CGColorRef.
            unsafe {
                let _: () = msg_send![&*layer, setBorderColor: &*color];
            }
            layer.setBorderWidth(1.);
        }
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
            let y = if self.flipped {
                r.y
            } else {
                height - r.y - r.h
            };
            self.view.setFrame(CGRect::new(
                CGPoint::new(r.x.into(), y.into()),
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
