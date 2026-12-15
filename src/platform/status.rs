//! Windows and Linux tray icons use the macOS menu bar template.
use image::{ImageFormat, ImageResult, RgbaImage, imageops};

pub fn status_image(size: u32, shade: u8) -> ImageResult<RgbaImage> {
    // Both resolutions are from Loop 1.4.2's menubarIcon.imageset. Tint the
    // alpha mask after resampling to avoid coloured fringes on dark themes.
    let template: &[u8] = if size <= 32 {
        include_bytes!("../../assets/status.png")
    } else {
        include_bytes!("../../assets/status@3x.png")
    };
    let source = image::load_from_memory_with_format(template, ImageFormat::Png)?.into_rgba8();
    let mut image = imageops::resize(&source, size, size, imageops::FilterType::Lanczos3);
    for pixel in image.pixels_mut() {
        pixel.0[..3].fill(shade);
    }
    Ok(image)
}

#[cfg(target_os = "windows")]
pub fn status_png(size: u32, shade: u8) -> ImageResult<Vec<u8>> {
    let mut png = std::io::Cursor::new(Vec::new());
    status_image(size, shade)?.write_to(&mut png, ImageFormat::Png)?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_tray_themes_preserve_the_menu_bar_mask() {
        for size in [16, 20, 24, 32, 40, 48, 50, 64] {
            let mask = |shade| {
                let image = status_image(size, shade).unwrap();
                assert_eq!(image.dimensions(), (size, size));
                assert!(image.pixels().all(|pixel| pixel.0[..3] == [shade; 3]));
                image.pixels().map(|pixel| pixel[3]).collect::<Vec<_>>()
            };
            let alpha = mask(0);
            assert_eq!(alpha, mask(255));
            assert!(alpha.contains(&0) && alpha.contains(&255));
            if matches!(size, 32 | 50) {
                let template: &[u8] = if size == 32 {
                    include_bytes!("../../assets/status.png")
                } else {
                    include_bytes!("../../assets/status@3x.png")
                };
                let source = image::load_from_memory(template).unwrap().into_rgba8();
                assert!(
                    alpha
                        .iter()
                        .copied()
                        .eq(source.pixels().map(|pixel| pixel[3]))
                );
            }
        }
    }
}
