use cpui::Bitmap;
use std::cell::RefCell;
use std::collections::{VecDeque, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Hash)]
pub enum ImageFormat {
    Svg,
    Png,
    #[cfg(target_os = "macos")]
    Tiff,
}

pub struct Image(pub(in crate::app) Option<Bitmap>);

thread_local! {
    static CACHE: RefCell<VecDeque<(u64, Bitmap)>> = const { RefCell::new(VecDeque::new()) };
    static SIZES: RefCell<VecDeque<(Bitmap, Bitmap)>> = const { RefCell::new(VecDeque::new()) };
}

pub(in crate::app) fn release_image_cache() {
    // Scaled symbols keep the source bitmap alive too.
    drop(SIZES.take());
    drop(CACHE.take());
}

impl Image {
    /// Cache decoded pixels across immediate-mode frames. Images returned
    /// from the operating system may be large, so limit both bytes and count.
    pub fn from_bytes(format: ImageFormat, bytes: Vec<u8>) -> Self {
        let mut hasher = DefaultHasher::new();
        (format, &bytes).hash(&mut hasher);
        let key = hasher.finish();
        CACHE.with_borrow_mut(|cache| {
            if let Some(idx) = cache.iter().position(|(id, _)| *id == key) {
                cache.swap(0, idx);
                return Self(Some(cache[0].1.clone()));
            }
            let Some(image) = decode(format, &bytes) else {
                return Self(None);
            };
            let mut used =
                image.rgba().len() + cache.iter().map(|(_, b)| b.rgba().len()).sum::<usize>();
            while cache.len() >= 128 || used > 24 * 1024 * 1024 {
                let Some((_, b)) = cache.pop_back() else {
                    break;
                };
                used -= b.rgba().len();
            }
            cache.push_front((key, image.clone()));
            Self(Some(image))
        })
    }
}

fn decode(format: ImageFormat, bytes: &[u8]) -> Option<Bitmap> {
    match format {
        ImageFormat::Png => Bitmap::from_png(bytes).ok(),
        #[cfg(target_os = "macos")]
        ImageFormat::Tiff => {
            let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Tiff)
                .ok()?
                .into_rgba8();
            Bitmap::from_rgba(image.width(), image.height(), image.into_raw())
        }
        ImageFormat::Svg => {
            let tree = resvg::usvg::Tree::from_data(bytes, &Default::default()).ok()?;
            // The original symbol atlas rasterizes the SVG at twice its
            // nominal size before sampling it at the display resolution.
            let dim = tree.size().scale_by(2.)?.to_int_size();
            let mut pixmap = resvg::tiny_skia::Pixmap::new(dim.width(), dim.height())?;
            let transform = resvg::tiny_skia::Transform::from_scale(2., 2.);
            resvg::render(&tree, transform, &mut pixmap.as_mut());
            Bitmap::from_rgba(dim.width(), dim.height(), pixmap.take_demultiplied())
        }
    }
}

/// Sample the symbol atlas at physical pixel centers. CPUI's default
/// area downsampling blurs narrow strokes, while upscaling picks the nearest
/// pixel. The original renderer filtered straight RGBA in a single pass.
pub(in crate::app) fn sample_symbol(bitmap: &Bitmap, w: u32, h: u32) -> Bitmap {
    if bitmap.size() == (w, h) {
        return bitmap.clone();
    }
    SIZES.with_borrow_mut(|sizes| {
        // Bitmap clones share storage. Keep the source alive so its address
        // cannot be reused by an icon of a different color or appearance.
        if let Some(i) = sizes.iter().position(|(source, scaled)| {
            source.rgba().as_ptr() == bitmap.rgba().as_ptr() && scaled.size() == (w, h)
        }) {
            sizes.swap(0, i);
            return sizes[0].1.clone();
        }
        let (width, height) = bitmap.size();
        let source =
            image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(width, height, bitmap.rgba())
                .expect("CPUI bitmap contains RGBA pixels");
        let scaled = image::RgbaImage::from_fn(w, h, |x, y| {
            let u = (x as f32 + 0.5) / w as f32;
            let v = (y as f32 + 0.5) / h as f32;
            image::imageops::sample_bilinear(&source, u, v).expect("pixel center inside symbol")
        });
        let result = Bitmap::from_rgba(w, h, scaled.into_raw()).expect("nonempty symbol");
        sizes.truncate(127);
        sizes.push_front((bitmap.clone(), result.clone()));
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn hiding_settings_releases_images_and_scaled_copies_without_invalidating_live_handles() {
        let icon = crate::icons::icon(0).png(32).unwrap();
        let image = Image::from_bytes(ImageFormat::Png, icon.into_owned())
            .0
            .unwrap();
        let scaled = sample_symbol(&image, 16, 16);
        release_image_cache();
        assert!(CACHE.with_borrow(VecDeque::is_empty));
        assert!(SIZES.with_borrow(VecDeque::is_empty));
        assert_eq!(sample_symbol(&image, 16, 16).rgba(), scaled.rgba());
        release_image_cache();
    }

    #[test]
    fn symbol_sampling_keeps_thin_strokes_and_distinct_sizes_and_colors() {
        let mut rgba = vec![0; 3 * 3 * 4];
        rgba[16..20].copy_from_slice(&[255, 0, 0, 255]);
        let source = Bitmap::from_rgba(3, 3, rgba).unwrap();
        let dot = sample_symbol(&source, 1, 1);
        assert_eq!(dot.rgba(), &[255, 0, 0, 255]);
        let row = sample_symbol(&source, 2, 1);
        assert_eq!(row.rgba(), &[64, 0, 0, 64, 64, 0, 0, 64]);
        let white = Bitmap::from_rgba(3, 3, vec![255; 36]).unwrap();
        assert_eq!(sample_symbol(&white, 1, 1).rgba(), &[255; 4]);
        let again = sample_symbol(&source.clone(), 1, 1);
        assert_eq!(dot.rgba().as_ptr(), again.rgba().as_ptr());
    }
}
