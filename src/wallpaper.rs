//! Read a file-backed macOS wallpaper without taking screenshots or asking for
//! screen recording permission. Only the palette and cache key survive a draw.
use objc2::MainThreadMarker;
use objc2_app_kit::{NSScreen, NSWorkspace};
use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGRect, CGSize};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::time::{Duration, Instant, SystemTime};

type Palette = (u32, u32);
#[derive(Default)]
struct Cache {
    checked: Option<Instant>,
    source: Option<(String, SystemTime)>,
    palette: Option<Palette>,
}
thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

pub fn colors() -> Option<Palette> {
    let cached = CACHE.with_borrow(|cache| {
        cache
            .checked
            .filter(|t| t.elapsed() < Duration::from_secs(5))
            .map(|_| cache.palette)
    });
    cached.unwrap_or_else(|| read(false))
}

/// Force a resample even if the desktop file has the same modification date.
pub fn refresh() -> Option<Palette> {
    read(true)
}

fn read(force: bool) -> Option<Palette> {
    let main = MainThreadMarker::new()?;
    let previous = CACHE.with_borrow_mut(|cache| {
        cache.checked = Some(Instant::now());
        cache.palette
    });
    let screen = NSScreen::mainScreen(main).or_else(|| NSScreen::screens(main).firstObject())?;
    let Some(url) = NSWorkspace::sharedWorkspace()
        .desktopImageURLForScreen(&screen)
        .filter(|url| url.isFileURL())
    else {
        return previous;
    };
    let source = url.path().and_then(|path| {
        let path = path.to_string();
        let info = std::fs::metadata(&path).ok()?;
        Some((path, info.modified().ok()?))
    });
    if !force && source.is_some() && CACHE.with_borrow(|cache| cache.source == source) {
        return previous;
    }
    let palette = thumbnail(&url).or(previous);
    CACHE.with_borrow_mut(|cache| {
        cache.source = source;
        cache.palette = palette;
    });
    palette
}

type Options = NSDictionary<NSString, NSNumber>;
#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImageSourceCreateThumbnailFromImageAlways: &'static NSString;
    static kCGImageSourceThumbnailMaxPixelSize: &'static NSString;
    static kCGImageSourceShouldCache: &'static NSString;
    fn CGImageSourceCreateWithURL(url: &NSURL, options: *const Options) -> *mut CFType;
    fn CGImageSourceCreateThumbnailAtIndex(
        src: &CFType,
        index: usize,
        options: &Options,
    ) -> *mut CFType;
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: &'static NSString;
    fn CGColorSpaceCreateWithName(name: &NSString) -> *mut CFType;
    fn CGImageGetWidth(image: &CFType) -> usize;
    fn CGImageGetHeight(image: &CFType) -> usize;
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

fn thumbnail(url: &NSURL) -> Option<Palette> {
    const LIMIT: usize = 192;
    // SAFETY: ImageIO accepts bridged Foundation objects. Each Create returns
    // one retained CF object. The context drops before its pixel backing store.
    unsafe {
        let options = Options::from_retained_objects(
            &[
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceThumbnailMaxPixelSize,
                kCGImageSourceShouldCache,
            ],
            &[
                NSNumber::numberWithBool(true),
                NSNumber::numberWithUnsignedInt(LIMIT as u32),
                NSNumber::numberWithBool(false),
            ],
        );
        let source =
            CFRetained::from_raw(NonNull::new(CGImageSourceCreateWithURL(url, ptr::null()))?);
        let image = CFRetained::from_raw(NonNull::new(CGImageSourceCreateThumbnailAtIndex(
            &source, 0, &options,
        ))?);
        let (w, h) = (CGImageGetWidth(&image), CGImageGetHeight(&image));
        if !(1..=LIMIT).contains(&w) || !(1..=LIMIT).contains(&h) {
            return None;
        }
        let space =
            CFRetained::from_raw(NonNull::new(CGColorSpaceCreateWithName(kCGColorSpaceSRGB))?);
        let mut pixels = vec![[0u8; 4]; w * h];
        // Big-endian component order + premultiplied alpha last gives RGBA bytes.
        let context = CFRetained::from_raw(NonNull::new(CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            &space,
            0x4001,
        ))?);
        CGContextDrawImage(
            &context,
            CGRect::new(CGPoint::default(), CGSize::new(w as f64, h as f64)),
            &image,
        );
        drop(context);
        dominant(&pixels, w)
    }
}

#[derive(Clone, Copy)]
struct Swatch {
    rgb: u32,
    hue: f32,
    saturation: f32,
    value: f32,
    luma: f32,
    count: usize,
}

impl Swatch {
    fn new([r, g, b]: [u32; 3]) -> Self {
        let rgb = r << 16 | g << 8 | b;
        let [r, g, b] = [r, g, b].map(|v| v as f32 / 255.);
        let value = r.max(g).max(b);
        let range = value - r.min(g).min(b);
        let hue = if range == 0. {
            0.
        } else if value == r {
            ((g - b) / range).rem_euclid(6.)
        } else if value == g {
            (b - r) / range + 2.
        } else {
            (r - g) / range + 4.
        } / 6.;
        Self {
            rgb,
            hue,
            saturation: if value > 0. { range / value } else { 0. },
            value,
            luma: 0.299 * r + 0.587 * g + 0.114 * b,
            count: 0,
        }
    }
    fn score(self) -> f32 {
        self.count as f32 * self.saturation * (1. - (self.luma - 0.5).abs() * 1.5)
    }
    fn similar(self, other: Self) -> bool {
        let hue = (self.hue - other.hue).abs();
        hue.min(1. - hue) < 0.15 * (2. - self.saturation.min(other.saturation))
            && (self.saturation - other.saturation).abs() < 0.225
            && (self.value - other.value).abs() < 0.225
    }
}

fn dominant(pixels: &[[u8; 4]], width: usize) -> Option<Palette> {
    let mut bins = HashMap::new();
    for row in pixels.chunks_exact(width).step_by(2) {
        for &[r, g, b, a] in row.iter().step_by(2) {
            if a < 26 {
                continue;
            }
            let rgb = [r, g, b].map(|v| (v as u32 * 255 / a as u32).min(255));
            let key = rgb.map(|v| ((v * 32 + 127) / 255) as u8);
            bins.entry(key).or_insert_with(|| Swatch::new(rgb)).count += 1;
        }
    }
    let mut samples: Vec<_> = bins.into_values().collect();
    samples.sort_unstable_by(|a, b| {
        b.score()
            .total_cmp(&a.score())
            .then_with(|| a.rgb.cmp(&b.rgb))
    });
    let mut top = samples
        .iter()
        .copied()
        .filter(|s| (0.15..=0.95).contains(&s.luma))
        .take(10);
    let distinct = top
        .next()
        .and_then(|first| top.find(|s| !s.similar(first)).map(|s| (first, s)));
    let (a, b) = distinct.or_else(|| {
        samples.sort_unstable_by_key(|s| (std::cmp::Reverse(s.count), s.rgb));
        let first = *samples.first()?;
        Some((first, samples.get(1).copied().unwrap_or(first)))
    })?;
    Some(if a.luma >= b.luma {
        (a.rgb, b.rgb)
    } else {
        (b.rgb, a.rgb)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imageio_samples_an_existing_image_without_screen_capture() {
        objc2::rc::autoreleasepool(|_| {
            let path = NSString::from_str(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/loop.png"));
            let (primary, secondary) = thumbnail(&NSURL::fileURLWithPath(&path)).unwrap();
            assert!(primary <= 0xffffff && secondary <= 0xffffff && primary != secondary);
        });
    }
    #[test]
    fn transparent_pixels_and_monochrome_wallpapers() {
        assert_eq!(dominant(&[[0; 4]; 4], 2), None);
        assert_eq!(
            dominant(&[[24, 48, 96, 255]; 4], 2),
            Some((0x183060, 0x183060))
        );
    }
    #[test]
    fn distinct_accents_are_ordered_by_luminance() {
        let mut pixels = vec![[220, 25, 40, 255]; 64];
        pixels[0] = [75, 205, 20, 255];
        pixels[2] = [255; 4];
        assert_eq!(dominant(&pixels, 8), Some((0x4bcd14, 0xdc1928)));
    }
}
