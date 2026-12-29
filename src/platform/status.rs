//! Shared menu commands and artwork for the macOS menu bar and Windows/Linux tray.
use crate::{
    desktop::{ACTIONS, Action},
    i18n::tr,
};
use image::{ImageFormat, ImageResult, Rgba, RgbaImage, imageops};

pub(crate) fn version_label() -> String {
    format!("{} {}", tr("版本"), env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrayTool {
    Action(Action),
    ToggleNetwork,
}

// Keep native command IDs stable when individual capture tools are disabled.
// The network window is independent of the capture master switch.
pub(crate) fn tray_tools(mask: u32) -> impl Iterator<Item = (usize, TrayTool, &'static str)> {
    ACTIONS
        .iter()
        .enumerate()
        .filter(move |(i, _)| mask & (1 << i) != 0)
        .map(|(i, &(action, label))| (i, TrayTool::Action(action), label))
        .chain(std::iter::once((
            ACTIONS.len(),
            TrayTool::ToggleNetwork,
            "显示或隐藏网络窗口",
        )))
}

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn tray_tool(id: usize) -> Option<TrayTool> {
    tray_tools(u32::MAX).find_map(|(i, tool, _)| (i == id).then_some(tool))
}

// Loop ships 2x and 3x templates only. At 1x, downsampling spreads each
// one-pixel ring across two translucent pixels. Snap both rims to pixel
// boundaries and integrate the coverage of the original 45-degree sector.
fn small_template(shade: u8) -> RgbaImage {
    const SAMPLES: u32 = 8;
    RgbaImage::from_fn(16, 16, |x, y| {
        let mut covered = 0;
        let offset = |v, step| v as f32 - 8. + (step as f32 + 0.5) / SAMPLES as f32;
        for dy in 0..SAMPLES {
            for dx in 0..SAMPLES {
                let x = offset(x, dx);
                let y = offset(y, dy);
                let r2 = x * x + y * y;
                let sector = x.abs() <= -y * (std::f32::consts::SQRT_2 - 1.);
                if (9.0..64.0).contains(&r2) && (!(16.0..49.0).contains(&r2) || sector) {
                    covered += 1;
                }
            }
        }
        let alpha = (covered * 255 + SAMPLES * SAMPLES / 2) / (SAMPLES * SAMPLES);
        Rgba([shade, shade, shade, alpha as u8])
    })
}

pub fn status_image(size: u32, shade: u8) -> ImageResult<RgbaImage> {
    if size == 16 {
        return Ok(small_template(shade));
    }
    // Both resolutions are from Loop 1.4.2's menubarIcon.imageset. Tint the
    // alpha mask after resampling to avoid coloured fringes on dark themes.
    let template: &[u8] = if size == 32 {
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

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn status_png(size: u32, shade: u8) -> ImageResult<Vec<u8>> {
    let mut png = std::io::Cursor::new(Vec::new());
    status_image(size, shade)?.write_to(&mut png, ImageFormat::Png)?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_command_is_always_last_and_independent_of_capture() {
        let network = (ACTIONS.len(), TrayTool::ToggleNetwork, "显示或隐藏网络窗口");
        assert_eq!(tray_tools(0).collect::<Vec<_>>(), [network]);
        for mask in [1, 0xaaaa, u32::MAX] {
            assert_eq!(tray_tools(mask).last(), Some(network));
            for (id, command, _) in tray_tools(mask) {
                assert_eq!(tray_tool(id), Some(command));
            }
        }
        assert_eq!(tray_tool(ACTIONS.len() + 1), None);
    }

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

    #[test]
    fn one_pixel_strokes_have_solid_centers_at_1x() {
        let image = status_image(16, 0).unwrap();
        let row: Vec<_> = image.rows().nth(8).unwrap().map(|pixel| pixel[3]).collect();
        assert_eq!(row[7], 0);
        assert!(row[0] > 230 && row[4] > 230);
        assert!(row[1] < 30 && row[5] < 30);
        assert!(row.iter().eq(row.iter().rev()));
        assert_eq!(image[(8, 2)][3], 255);
    }
}
