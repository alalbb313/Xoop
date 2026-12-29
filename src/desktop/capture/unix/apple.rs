//! The selection spans the Quartz coordinate space, including monitors left
//! of the primary display. Native capture and OCR stay off the UI thread.
use super::*;
#[path = "system_audio.rs"]
pub(in crate::desktop::capture) mod system_audio;
use objc2::{
    class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject},
};
use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption};
use objc2_foundation::{NSArray, NSData, NSString};
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetActiveDisplayList(max: u32, list: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(id: u32) -> CGRect;
    fn CGRectMakeWithDictionaryRepresentation(dict: *const c_void, rect: *mut CGRect) -> bool;
    static kCGWindowNumber: &'static NSString;
    static kCGWindowOwnerPID: &'static NSString;
    static kCGWindowLayer: &'static NSString;
    static kCGWindowAlpha: &'static NSString;
    static kCGWindowBounds: &'static NSString;
    static kCGColorSpaceSRGB: &'static NSString;
    fn CGColorSpaceCreateWithName(name: &NSString) -> *mut CFType;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits: usize,
        stride: usize,
        space: &CFType,
        format: u32,
    ) -> *mut CFType;
    fn CGContextDrawImage(context: &CFType, rect: CGRect, image: &CFType);
}

// Keep an explicit class reference for each framework so the release
// linker cannot dead-strip a framework only used via dynamic messages.
#[link(name = "Vision", kind = "framework")]
unsafe extern "C" {
    #[link_name = "OBJC_CLASS_$_VNImageRequestHandler"]
    static VISION_HANDLER: AnyClass;
}
#[link(name = "ScreenCaptureKit", kind = "framework")]
unsafe extern "C" {
    #[link_name = "OBJC_CLASS_$_SCShareableContent"]
    static SHAREABLE_CONTENT: AnyClass;
}

fn rect(r: CGRect) -> [i32; 4] {
    [r.origin.x, r.origin.y, r.size.width, r.size.height].map(|n| n.round() as i32)
}

fn cgrect([x, y, w, h]: [i32; 4]) -> CGRect {
    CGRect::new(
        CGPoint::new(x.into(), y.into()),
        CGSize::new(w.into(), h.into()),
    )
}

pub(super) fn monitors() -> Vec<[i32; 4]> {
    let mut ids = [0; 64];
    let mut count = 0;
    // SAFETY: the display list is bounded by the supplied capacity.
    unsafe {
        if CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) != 0 {
            return vec![];
        }
        ids.iter()
            .take(count as usize)
            .map(|&id| rect(CGDisplayBounds(id)))
            .collect()
    }
}

pub(in crate::desktop::capture) fn top_level_frames() -> Vec<WindowHit> {
    let Some(list) = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    ) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for index in 0..list.count() {
        // SAFETY: CoreGraphics returns an owned array of dictionaries.
        // Entries and their NSNumber / CGRect values live as long as list.
        unsafe {
            let Some(dict) = list.value_at_index(index).cast::<AnyObject>().as_ref() else {
                continue;
            };
            let number = |key: &NSString| -> Option<u32> {
                let n: *mut AnyObject = msg_send![dict,objectForKey:key];
                let value = n.as_ref()?;
                Some(msg_send![value, unsignedIntValue])
            };
            let (Some(0), Some(id), Some(pid)) = (
                number(kCGWindowLayer),
                number(kCGWindowNumber),
                number(kCGWindowOwnerPID),
            ) else {
                continue;
            };
            // On-screen lists can include fully transparent animation or
            // tracking windows above the actual client. Keep translucent ones.
            let alpha: *mut AnyObject = msg_send![dict,objectForKey:kCGWindowAlpha];
            if let Some(alpha) = alpha.as_ref() {
                let opacity: f64 = msg_send![alpha, doubleValue];
                if opacity <= 0. {
                    continue;
                }
            }
            let bounds: *mut AnyObject = msg_send![dict,objectForKey:kCGWindowBounds];
            let mut r = CGRect::default();
            if bounds.is_null() || !CGRectMakeWithDictionaryRepresentation(bounds.cast(), &mut r) {
                continue;
            }
            let [x, y, w, h] = rect(r);
            if w > 0 && h > 0 {
                result.push(WindowHit {
                    frame: (x, y, x + w, y + h),
                    hwnd: id as usize,
                    pid,
                });
            }
        }
    }
    result
}

pub(super) fn focused() -> Option<[i32; 4]> {
    let active = objc2_app_kit::NSWorkspace::sharedWorkspace()
        .frontmostApplication()?
        .processIdentifier() as u32;
    let own = std::process::id();
    let settings = (active == own)
        .then(crate::platform::focused_settings_number)
        .flatten();
    if active == own
        && settings.is_none()
        && let Some(mtm) = objc2::MainThreadMarker::new()
        && objc2_app_kit::NSApplication::sharedApplication(mtm)
            .keyWindow()
            .is_some_and(|window| window.isVisible() && !window.isMiniaturized())
    {
        return None;
    }
    let (x, y, r, b) = top_level_frames()
        .into_iter()
        .find(|f| {
            if active != own {
                f.pid == active
            } else if let Some(number) = settings {
                f.pid == own && f.hwnd == number
            } else {
                // AppKit can leave the application active after ordering out MAIN.
                f.pid != own
            }
        })?
        .frame;
    Some([x, y, r - x, b - y])
}

fn control_at(r: CGRect, x: f32, y: f32) -> Option<WindowFrame> {
    let (left, top, width, height) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
    // Outward rounding can make two adjacent controls cover the same pixel.
    // Test the actual hit point first, then enclose the entire chosen control.
    if !(left..left + width).contains(&f64::from(x)) || !(top..top + height).contains(&f64::from(y))
    {
        return None;
    }
    element_bounds(left, top, width, height)
}

#[test]
fn adjacent_fractional_controls_share_pixels_but_not_hit_points() {
    let left = CGRect::new(CGPoint::new(-20., 2.), CGSize::new(10.25, 16.));
    let right = CGRect::new(CGPoint::new(-9.75, 2.), CGSize::new(9.75, 16.));
    assert_eq!(control_at(left, -10.5, 6.5), Some((-20, 2, -9, 18)));
    assert_eq!(control_at(left, -9.5, 6.5), None);
    assert_eq!(control_at(right, -9.5, 6.5), Some((-10, 2, 0, 18)));
    assert_eq!(control_at(right, -9.5, 18.), None);
}

pub(in crate::desktop::capture) fn element_frames(
    hit: WindowHit,
    at: (i32, i32),
    current: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(&[WindowFrame]),
) -> (Vec<WindowFrame>, bool) {
    use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
    use objc2_core_foundation::{CFString, ConcreteType};
    fn attr<T: ConcreteType>(n: &AXUIElement, k: &str, retry: &mut bool) -> Option<CFRetained<T>> {
        let mut p = ptr::null();
        // SAFETY: Copy methods return retained objects. Verify exact type.
        unsafe {
            let status = n.copy_attribute_value(&CFString::from_str(k), NonNull::from(&mut p));
            if status != AXError::Success {
                // Unsupported properties are common on layout containers.
                // Only a temporarily unresponsive provider merits another pass.
                *retry = status == AXError::CannotComplete;
                return None;
            }
            CFRetained::from_raw(NonNull::new(p.cast_mut())?)
                .downcast::<T>()
                .ok()
        }
    }
    fn bounds(node: &AXUIElement, current: &dyn Fn() -> bool, retry: &mut bool) -> Option<CGRect> {
        let mut frame = CGRect::default();
        // SAFETY: AXValue checks the tag before decoding into the matching
        // CoreGraphics output type. No attribute value escapes this worker.
        unsafe {
            if let Some(origin) = attr::<AXValue>(node, "AXPosition", retry)
                && origin.value(
                    AXValueType::CGPoint,
                    NonNull::from(&mut frame.origin).cast(),
                )
                && current()
                && let Some(size) = attr::<AXValue>(node, "AXSize", retry)
                && size.value(AXValueType::CGSize, NonNull::from(&mut frame.size).cast())
            {
                return Some(frame);
            }
            // Some accessibility proxies supply only a combined frame.
            if !*retry
                && current()
                && let Some(rect) = attr::<AXValue>(node, "AXFrame", retry)
                && rect.value(AXValueType::CGRect, NonNull::from(&mut frame).cast())
            {
                return Some(frame);
            }
        }
        None
    }
    if hit.pid == 0 || hit.pid == std::process::id() || !current() {
        return (vec![], false);
    }
    let mut frames = vec![];
    let mut retry = false;
    // Query the owner of the frozen window directly, never the selector.
    unsafe {
        let app = AXUIElement::new_application(hit.pid as i32);
        app.set_messaging_timeout(0.08);
        let mut item = ptr::null();
        // Resolve fractional edges at the centre of the captured pixel, not
        // its upper-left corner which may still belong to an adjacent control.
        let (x, y) = (at.0 as f32 + 0.5, at.1 as f32 + 0.5);
        let status = app.copy_element_at_position(x, y, NonNull::from(&mut item));
        if status != AXError::Success {
            return (vec![], status == AXError::CannotComplete && current());
        }
        let Some(p) = NonNull::new(item.cast_mut()) else {
            return (vec![], false);
        };
        let mut node = CFRetained::from_raw(p);
        for _ in 0..16 {
            if !current() {
                return (vec![], false);
            }
            node.set_messaging_timeout(0.08);
            if let Some(rect) = bounds(&node, current, &mut retry)
                && let Some(frame) = control_at(rect, x, y)
                && current()
                && frames.first() != Some(&frame)
            {
                // AX starts at the leaf. Publish it before asking the app
                // for its parents, keeping every partial path outermost first.
                frames.insert(0, frame);
                progress(&frames);
            }
            if retry || !current() {
                break;
            }
            let Some(parent) = attr::<AXUIElement>(&node, "AXParent", &mut retry) else {
                break;
            };
            node = parent;
        }
    }
    (frames, retry && current())
}

static EXCLUDED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static EXCLUSION_REVISION: AtomicUsize = AtomicUsize::new(0);
pub(in crate::desktop) fn exclude_overlay(handle: usize) -> bool {
    if handle == 0 || objc2::MainThreadMarker::new().is_none() {
        return false;
    }
    // SAFETY: the app supplies a live NSWindow from the current CPUI frame.
    let id: isize = unsafe { msg_send![&*(handle as *const AnyObject), windowNumber] };
    let Ok(id) = u32::try_from(id) else {
        return false;
    };
    if id == 0 {
        return false;
    }
    let mut list = EXCLUDED.lock().unwrap_or_else(|e| e.into_inner());
    if !list.contains(&id) {
        if list.len() >= 256 {
            list.remove(0);
        }
        list.push(id);
        EXCLUSION_REVISION.fetch_add(1, Ordering::Release);
    }
    true
}

fn render(image: &CFType, [w, h]: [i32; 2]) -> Result<RgbaImage> {
    let mut buffer = RgbaImage::new(w as u32, h as u32);
    // SAFETY: context and its color space are dropped before the backing
    // vec is returned. Premultiplied RGBA in big-endian component order.
    unsafe {
        let cs = CFRetained::from_raw(
            NonNull::new(CGColorSpaceCreateWithName(kCGColorSpaceSRGB)).context("截图格式无效")?,
        );
        let context = CFRetained::from_raw(
            NonNull::new(CGBitmapContextCreate(
                buffer.as_mut_ptr().cast(),
                w as usize,
                h as usize,
                8,
                w as usize * 4,
                &cs,
                0x4001,
            ))
            .context("截图尺寸无效")?,
        );
        CGContextDrawImage(&context, cgrect([0, 0, w, h]), image);
    }
    Ok(buffer)
}

pub(in crate::desktop) fn cursor_image() -> Option<(i32, i32, RgbaImage)> {
    use objc2_core_graphics::CGEvent;
    let event = CGEvent::new(None)?;
    let pos = CGEvent::location(Some(&event));
    autoreleasepool(|_| unsafe {
        // NSCursor exposes the system-wide pointer independently of which
        // process owns the frontmost window. NSImage returns a borrowed image.
        let cursor: Option<Retained<AnyObject>> = msg_send![class!(NSCursor), currentSystemCursor];
        let cursor = cursor?;
        let hot: CGPoint = msg_send![&*cursor, hotSpot];
        let image: Retained<AnyObject> = msg_send![&*cursor, image];
        let size: CGSize = msg_send![&*image, size];
        let [w, h] = [size.width.round() as i32, size.height.round() as i32];
        if !(1..=1024).contains(&w) || !(1..=1024).contains(&h) {
            return None;
        }
        let src: *const c_void = msg_send![&*image,CGImageForProposedRect:ptr::null_mut::<CGRect>(), context:ptr::null::<AnyObject>(), hints:ptr::null::<AnyObject>()];
        let mut pixels = render(src.cast::<CFType>().as_ref()?, [w, h]).ok()?;
        for p in pixels.pixels_mut() {
            let alpha = u32::from(p[3]);
            if alpha != 0 && alpha != 255 {
                for c in &mut p.0[..3] {
                    *c = (u32::from(*c) * 255 / alpha).min(255) as u8;
                }
            }
        }
        Some((
            (pos.x - hot.x).round() as i32,
            (pos.y - hot.y).round() as i32,
            pixels,
        ))
    })
}

// SCShareableContent is an immutable snapshot that Apple explicitly allows
// transferring across queues. Ownership moves once, from completion to worker.
struct Content(Retained<AnyObject>);
unsafe impl Send for Content {}
struct Part {
    rect: [i32; 4],
    filter: Retained<AnyObject>,
    config: Retained<AnyObject>,
}

fn parts(area: [i32; 4]) -> Result<Vec<Part>> {
    use block2::RcBlock;
    use objc2::rc::Allocated;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let callback = RcBlock::new(move |content: *mut AnyObject, _err: *mut AnyObject| {
        // The block may outlive the caller on timeout. Retain the snapshot
        // before ScreenCaptureKit releases its borrowed callback parameters.
        let _ = tx.send(unsafe { Retained::retain(content) }.map(Content));
    });
    unsafe {
        // A newly registered HUD may not have been ordered on screen yet.
        let _: () = msg_send![&SHAREABLE_CONTENT,getShareableContentExcludingDesktopWindows:false, onScreenWindowsOnly:false, completionHandler:&*callback];
    }
    let source = rx
        .recv_timeout(std::time::Duration::from_secs(5))?
        .context("请在系统设置中允许 Xoop 录制屏幕")?
        .0;
    let ids = EXCLUDED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut pieces = vec![];
    // SAFETY: below objects are the documented SCShareableContent arrays.
    // The filter retains the display and windows after the snapshot drops.
    unsafe {
        let windows: Retained<NSArray<AnyObject>> = msg_send![&*source, windows];
        let omit: Vec<_> = windows
            .to_vec()
            .into_iter()
            .filter(|w| {
                let id: u32 = msg_send![&**w, windowID];
                if !ids.contains(&id) {
                    return false;
                }
                let owner: Option<Retained<AnyObject>> = msg_send![&**w, owningApplication];
                owner.is_some_and(|p| {
                    let pid: i32 = msg_send![&*p, processID];
                    pid as u32 == std::process::id()
                })
            })
            .collect();
        let omitted = NSArray::from_retained_slice(&omit);
        let displays: Retained<NSArray<AnyObject>> = msg_send![&*source, displays];
        for display in displays.to_vec() {
            let frame: CGRect = msg_send![&*display, frame];
            let bounds = rect(frame);
            let Some(rect @ [x, y, w, h]) = intersect_rect(area, bounds) else {
                continue;
            };
            let alloc: Allocated<AnyObject> = msg_send![class!(SCContentFilter), alloc];
            let filter: Retained<AnyObject> =
                msg_send![alloc,initWithDisplay:&*display, excludingWindows:&*omitted];
            let config: Retained<AnyObject> = msg_send![class!(SCStreamConfiguration), new];
            let _: () = msg_send![&*config,setSourceRect:cgrect([x-bounds[0],y-bounds[1],w,h])];
            let _: () = msg_send![&*config,setWidth:w as usize];
            let _: () = msg_send![&*config,setHeight:h as usize];
            let _: () = msg_send![&*config,setShowsCursor:false];
            pieces.push(Part {
                rect,
                filter,
                config,
            });
        }
    }
    ensure!(!pieces.is_empty(), "截图区域大小无效");
    Ok(pieces)
}

pub(super) struct Reader {
    area: [i32; 4],
    parts: Vec<Part>,
    revision: usize,
}
impl Reader {
    pub(super) fn new(area: [i32; 4]) -> Result<Self> {
        ensure!(
            crate::platform::request_screen_capture(),
            "请在系统设置中允许 Xoop 录制屏幕"
        );
        let revision = EXCLUSION_REVISION.load(Ordering::Acquire);
        let parts = if AnyClass::get(c"SCScreenshotManager").is_some() {
            autoreleasepool(|_| parts(area))?
        } else {
            vec![]
        };
        Ok(Self {
            area,
            parts,
            revision,
        })
    }
    pub(super) fn frame(&mut self) -> Result<RgbaImage> {
        let frame = self.read_frame()?;
        // Do not mix the pre-HUD filter with a frame taken while a new
        // controller was being registered. Bound retries to one per frame.
        if self.revision != EXCLUSION_REVISION.load(Ordering::Acquire) {
            return self.read_frame();
        }
        Ok(frame)
    }

    fn read_frame(&mut self) -> Result<RgbaImage> {
        let revision = EXCLUSION_REVISION.load(Ordering::Acquire);
        if self.revision != revision {
            if !self.parts.is_empty() {
                self.parts = autoreleasepool(|_| parts(self.area))?;
            }
            self.revision = revision;
        }
        let [left, top, w, h] = self.area;
        let Some(manager) = AnyClass::get(c"SCScreenshotManager") else {
            // macOS 13 predates SCScreenshotManager. Resolve the legacy API
            // only on that OS, avoiding a required import on newer releases.
            use objc2_core_foundation::CFArray;
            use objc2_core_graphics::{CGWindowImageOption, CGWindowListCreate};
            type Capture =
                unsafe extern "C" fn(CGRect, &CFArray, CGWindowImageOption) -> *mut CFType;
            let list = CGWindowListCreate(CGWindowListOption::OptionOnScreenOnly, 0)
                .context("无法读取屏幕上的窗口")?;
            let excluded = EXCLUDED.lock().unwrap_or_else(|e| e.into_inner()).clone();
            // SAFETY: CGWindowListCreate stores the window numbers in
            // pointer-sized slots. Null callbacks preserve these raw IDs
            // without treating the entries as reference-counted objects.
            unsafe {
                let mut ids: Vec<_> = (0..list.count())
                    .map(|index| list.value_at_index(index))
                    .filter(|&id| !excluded.contains(&(id as usize as u32)))
                    .collect();
                let visible = CFArray::new(None, ids.as_mut_ptr(), ids.len() as isize, ptr::null())
                    .context("无法读取屏幕上的窗口")?;
                let ptr = libc::dlsym(
                    libc::RTLD_DEFAULT,
                    c"CGWindowListCreateImageFromArray".as_ptr(),
                );
                ensure!(!ptr.is_null(), "无法启动屏幕捕捉");
                let capture: Capture = std::mem::transmute(ptr);
                let image = CFRetained::from_raw(
                    NonNull::new(capture(
                        cgrect(self.area),
                        &visible,
                        CGWindowImageOption::NominalResolution,
                    ))
                    .context("截图失败")?,
                );
                return render(&image, [w, h]);
            }
        };
        autoreleasepool(|_| {
            let (send, recv) = std::sync::mpsc::channel();
            for part in &self.parts {
                let tx = send.clone();
                let [x, y, cw, ch] = part.rect;
                let done =
                    block2::RcBlock::new(move |image: *const c_void, _error: *mut AnyObject| {
                        // Render within the callback while the CGImage is valid.
                        let pixels = unsafe { image.cast::<CFType>().as_ref() }
                            .context("截图失败")
                            .and_then(|i| render(i, [cw, ch]));
                        let _ = tx.send((x, y, pixels));
                    });
                unsafe {
                    let _: () = msg_send![manager,captureImageWithFilter:&*part.filter, configuration:&*part.config, completionHandler:&*done];
                }
            }
            drop(send);
            let mut image = None;
            for _ in &self.parts {
                let (x, y, data) = recv.recv_timeout(std::time::Duration::from_secs(4))?;
                let data = data?;
                if self.parts.len() == 1 && data.dimensions() == (w as u32, h as u32) {
                    return Ok(data);
                }
                let canvas = image.get_or_insert_with(|| RgbaImage::new(w as u32, h as u32));
                image::imageops::replace(canvas, &data, (x - left).into(), (y - top).into());
            }
            image.context("截图失败")
        })
    }
}

fn vision_language<'a>(locale: &str, supported: &'a [String]) -> Option<&'a str> {
    let tag = match locale {
        "zh" => "zh-Hans",
        "zh_hant" => "zh-Hant",
        "no" => "nb",
        other => other,
    };
    supported.iter().map(String::as_str).find(|s| {
        s.eq_ignore_ascii_case(tag)
            || s.get(..tag.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(tag))
                && s.as_bytes().get(tag.len()) == Some(&b'-')
    })
}

fn vision_languages() -> &'static [String] {
    static LANGUAGES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    LANGUAGES.get_or_init(|| {
        autoreleasepool(|_| unsafe {
            // Ask Vision for this OS and request revision. Its language list
            // varies by system version and recognition level.
            let request: Retained<AnyObject> = msg_send![class!(VNRecognizeTextRequest), new];
            let list: Option<Retained<NSArray<NSString>>> = msg_send![&*request,
            supportedRecognitionLanguagesAndReturnError:ptr::null_mut::<*mut AnyObject>()];
            list.map(|items| items.to_vec().into_iter().map(|s| s.to_string()).collect())
                .unwrap_or_default()
        })
    })
}

pub(super) fn supports_language(locale: &str) -> bool {
    let supported = vision_languages();
    supported.is_empty() || vision_language(locale, supported).is_some()
}

#[test]
fn match_vision_source_languages_without_confusing_chinese_scripts() {
    let langs = ["zh-Hant", "zh-Hans", "en-US", "ja-JP"].map(String::from);
    assert_eq!(vision_language("zh", &langs), Some("zh-Hans"));
    assert_eq!(vision_language("zh_hant", &langs), Some("zh-Hant"));
    assert_eq!(vision_language("ja", &langs), Some("ja-JP"));
    assert_eq!(vision_language("he", &langs), None);
}

pub(super) fn recognize(gray: &image::GrayImage, locale: &str) -> Result<Vec<(String, [f32; 4])>> {
    use image::ImageEncoder;
    use objc2::rc::Allocated;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(
        gray.as_raw(),
        gray.width(),
        gray.height(),
        image::ExtendedColorType::L8,
    )?;
    // SAFETY: Vision requests are synchronous and all Objective-C objects
    // are retained until the text and normalized bounds are copied.
    autoreleasepool(|_| unsafe {
        let data = NSData::with_bytes(&png);
        let config: Retained<AnyObject> = msg_send![class!(NSDictionary), new];
        let alloc: Allocated<AnyObject> = msg_send![&VISION_HANDLER, alloc];
        let handler: Retained<AnyObject> = msg_send![alloc,initWithData:&*data, options:&*config];
        let request: Retained<AnyObject> = msg_send![class!(VNRecognizeTextRequest), new];
        let languages = vision_languages();
        if let Some(first) = vision_language(locale, languages) {
            let mut tags = vec![NSString::from_str(first)];
            if let Some(english) = vision_language("en", languages)
                && first != english
            {
                tags.push(NSString::from_str(english));
            }
            let tags = NSArray::from_retained_slice(&tags);
            let _: () = msg_send![&*request,setRecognitionLanguages:&*tags];
        }
        let _: () = msg_send![&*request,setAutomaticallyDetectsLanguage:true];
        let _: () = msg_send![&*request,setUsesLanguageCorrection:true];
        let requests = NSArray::from_slice(&[&*request]);
        let ok: bool = msg_send![&*handler,performRequests:&*requests, error:ptr::null_mut::<*mut AnyObject>()];
        ensure!(ok, "文字识别失败");
        let mut lines = Vec::new();
        let found: Option<Retained<NSArray<AnyObject>>> = msg_send![&*request, results];
        if let Some(found) = found {
            for obs in found.to_vec() {
                let top: Retained<NSArray<AnyObject>> = msg_send![&*obs,topCandidates:1usize];
                let Some(candidate) = top.firstObject() else {
                    continue;
                };
                let text: Retained<NSString> = msg_send![&*candidate, string];
                let frame: CGRect = msg_send![&*obs, boundingBox];
                let (w, h) = (gray.width() as f64, gray.height() as f64);
                let [l, t, r, b] = [
                    frame.origin.x * w,
                    (1. - frame.origin.y - frame.size.height) * h,
                    (frame.origin.x + frame.size.width) * w,
                    (1. - frame.origin.y) * h,
                ]
                .map(|v| v as f32);
                lines.push((text.to_string(), [l, t, r, b]));
            }
        }
        Ok(lines)
    })
}
