//! One unlock order for the Dock, taskbar, and settings. Sizes here are
//! physical pixels. Prefer the original small artwork over shrinking a 256px tile.
use image::{ImageFormat, ImageResult, RgbaImage, imageops};
use std::borrow::Cow;

pub struct Icon {
    pub name: &'static str,
    pub sizes: &'static [(u32, &'static [u8])],
}

macro_rules! icon {
    ($name:literal) => {
        Icon {
            name: concat!("AppIcon-", $name),
            sizes: &[
                (
                    16,
                    include_bytes!(concat!("../assets/icons/16/", $name, ".png")),
                ),
                (
                    32,
                    include_bytes!(concat!("../assets/icons/32/", $name, ".png")),
                ),
                (
                    64,
                    include_bytes!(concat!("../assets/icons/64/", $name, ".png")),
                ),
                (
                    128,
                    include_bytes!(concat!("../assets/icons/128/", $name, ".png")),
                ),
                (
                    256,
                    include_bytes!(concat!("../assets/icons/", $name, ".png")),
                ),
            ],
        }
    };
}

static ICONS: [Icon; crate::config::ICON_UNLOCKS.len()] = [
    icon!("Classic"),
    icon!("Holo"),
    icon!("Rose Pine"),
    icon!("Meta Loop"),
    icon!("Keycap"),
    icon!("White"),
    icon!("Black"),
    icon!("Daylight"),
    icon!("Neon"),
    icon!("Synthwave Sunset"),
    icon!("Black Hole"),
    icon!("Summer"),
    icon!("Loop Master"),
];

pub fn icon(index: usize) -> &'static Icon {
    ICONS.get(index).unwrap_or(&ICONS[0])
}

impl Icon {
    // The Dock downsamples the 128pt tile again, even when it occupies only a
    // few dozen pixels. Restore a little local contrast in the opaque artwork.
    // Leave the silhouette, translucent shadows and catalog files untouched.
    pub fn taskbar_rgba(&self, size: u32) -> ImageResult<RgbaImage> {
        let mut tile = self.rgba(size)?;
        let low = imageops::blur(&tile, (size as f32 / 64.).clamp(0.7, 3.));
        for (pixel, blurred) in tile.pixels_mut().zip(low.pixels()) {
            if pixel[3] != 255 || blurred[3] != 255 {
                continue;
            }
            let luma = |p: &image::Rgba<u8>| {
                (54 * p[0] as i32 + 183 * p[1] as i32 + 19 * p[2] as i32) / 256
            };
            let detail = ((luma(pixel) - luma(blurred)) / 2).clamp(-16, 16);
            for channel in &mut pixel.0[..3] {
                *channel = channel.saturating_add_signed(detail as i8);
            }
        }
        Ok(tile)
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub fn taskbar_png(&self, size: u32) -> ImageResult<Vec<u8>> {
        let mut png = std::io::Cursor::new(Vec::new());
        self.taskbar_rgba(size)?
            .write_to(&mut png, ImageFormat::Png)?;
        Ok(png.into_inner())
    }

    fn source(&self, size: u32) -> (u32, &'static [u8]) {
        self.sizes
            .iter()
            .copied()
            .find(|&(n, _)| n >= size)
            .unwrap_or_else(|| *self.sizes.last().unwrap())
    }

    pub fn png(&self, size: u32) -> ImageResult<Cow<'static, [u8]>> {
        let (width, bytes) = self.source(size);
        if width == size {
            return Ok(Cow::Borrowed(bytes));
        }
        let mut png = std::io::Cursor::new(Vec::new());
        self.rgba(size)?.write_to(&mut png, ImageFormat::Png)?;
        Ok(Cow::Owned(png.into_inner()))
    }

    pub fn rgba(&self, size: u32) -> ImageResult<RgbaImage> {
        let (width, bytes) = self.source(size);
        let source = image::load_from_memory_with_format(bytes, ImageFormat::Png)?;
        if width == size {
            return Ok(source.into_rgba8());
        }
        // Lanczos expects premultiplied samples. Keep fractional coverage until
        // the final conversion so transparent corners don't bleed into the rim.
        let mut source = source.into_rgba32f();
        for pixel in source.pixels_mut() {
            let alpha = pixel[3];
            for channel in &mut pixel.0[..3] {
                *channel *= alpha;
            }
        }
        let mut scaled = imageops::resize(&source, size, size, imageops::FilterType::Lanczos3);
        for pixel in scaled.pixels_mut() {
            let alpha = pixel[3];
            for channel in &mut pixel.0[..3] {
                *channel = if alpha > 0. { *channel / alpha } else { 0. };
            }
        }
        Ok(image::DynamicImage::ImageRgba32F(scaled).into_rgba8())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_tiles_keep_their_pixels_and_fractional_dpi_is_exact() {
        for tile in &ICONS {
            for &(size, original) in tile.sizes {
                let png = tile.png(size).unwrap();
                assert!(matches!(png, Cow::Borrowed(_)));
                assert_eq!(&*png, original);
                assert_eq!(
                    tile.rgba(size).unwrap().dimensions(),
                    (size, size),
                    "{}",
                    tile.name
                );
            }
            for size in [20, 24, 40, 48, 60, 99] {
                let png = tile.png(size).unwrap();
                let image = image::load_from_memory(&png).unwrap().into_rgba8();
                assert_eq!(image.dimensions(), (size, size));
                assert_eq!(image[(0, 0)][3], 0);
                assert!(image.pixels().any(|pixel| pixel[3] == 255));
            }
        }
        assert_eq!(icon(usize::MAX).name, "AppIcon-Classic");
    }

    #[test]
    fn dock_contrast_preserves_the_original_silhouette_and_shadows() {
        for tile in &ICONS {
            let original = tile.rgba(128).unwrap();
            let dock = tile.taskbar_rgba(128).unwrap();
            assert_ne!(original.as_raw(), dock.as_raw(), "{}", tile.name);
            for (p, q) in original.pixels().zip(dock.pixels()) {
                assert_eq!(p[3], q[3]);
                if p[3] < 255 {
                    assert_eq!(p, q);
                }
                assert!(p.0.iter().zip(q.0).all(|(&x, y)| x.abs_diff(y) <= 16));
            }
        }
    }
}
