//! Unix screen capture works in the same coordinate system as the CPUI
//! selector. Quartz uses desktop points and the X root reports pixels.
use super::{OcrRegion, Quality, WindowFrame, WindowHit, intersect_rect, orientation, output_size};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;

#[cfg(target_os = "linux")]
#[path = "unix/x11.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "unix/apple.rs"]
mod native;

#[cfg(target_os = "linux")]
pub(in crate::desktop) use native::live_hit;
#[cfg(target_os = "macos")]
pub(super) use native::system_audio::SystemAudio;
pub(super) use native::top_level_frames;
pub(in crate::desktop) use native::{cursor_image, exclude_overlay};

pub(in crate::desktop) fn desktop_rect() -> [i32; 4] {
    native::monitors()
        .into_iter()
        .reduce(|[x, y, w, h], [l, t, a, b]| {
            let left = x.min(l);
            let top = y.min(t);
            [
                left,
                top,
                (x + w).max(l + a) - left,
                (y + h).max(t + b) - top,
            ]
        })
        .unwrap_or_default()
}

pub(in crate::desktop) fn clip_to_desktop(rect: [i32; 4]) -> Option<[i32; 4]> {
    let rect = intersect_rect(rect, desktop_rect())?;
    native::monitors()
        .iter()
        .any(|&r| intersect_rect(rect, r).is_some())
        .then_some(rect)
}

pub(in crate::desktop) fn focused(_owner: usize) -> Option<[i32; 4]> {
    let [x, y, w, h] = native::focused()?;
    clip_to_desktop([x, y, w, h])
}

pub(in crate::desktop) struct Capture {
    reader: native::Reader,
    pub(super) output: [i32; 2],
}

impl Capture {
    pub(in crate::desktop) fn new(rect: [i32; 4], recording: Option<Quality>) -> Result<Self> {
        let output = output_size(rect, recording)?;
        Ok(Self {
            reader: native::Reader::new(rect)?,
            output,
        })
    }

    pub(in crate::desktop) fn frame(&mut self) -> Result<RgbaImage> {
        let image = self.reader.frame()?;
        let [w, h] = self.output.map(|n| n as u32);
        if image.dimensions() == (w, h) {
            Ok(image)
        } else {
            Ok(image::imageops::resize(
                &image,
                w,
                h,
                image::imageops::FilterType::Triangle,
            ))
        }
    }
}

pub(in crate::desktop::capture) fn element_frames(
    hit: WindowHit,
    at: (i32, i32),
) -> Vec<WindowFrame> {
    native::element_frames(hit, at)
}

pub(in crate::desktop::capture) fn monitors() -> Vec<[i32; 4]> {
    native::monitors()
}

pub(super) fn system_read(
    image: &RgbaImage,
    mode: orientation::Mode,
    regions: Option<&mut Vec<Option<OcrRegion>>>,
    options: super::OcrOptions,
) -> Result<String> {
    let tesseract = crate::desktop::runtime::tesseract::reader(
        mode == orientation::Mode::Capture,
        options.locale,
    );
    let (text, mapped) = orientation::read_mapped(image, 6144, mode, |gray, projection| {
        let mut lines = Vec::new();
        let mut boxes = Vec::new();
        #[cfg(target_os = "macos")]
        let recognized = if options.preference == 4 {
            tesseract(gray)?
        } else if options.preference == 0 && !native::supports_language(options.locale) {
            // Only Auto may select another engine. Passive reads never fetch.
            tesseract(gray).or_else(|_| native::recognize(gray, options.locale))?
        } else {
            native::recognize(gray, options.locale)?
        };
        #[cfg(target_os = "linux")]
        let recognized = tesseract(gray)?;
        for (text, rect) in recognized {
            let part = text.trim();
            if part.is_empty() {
                continue;
            }
            lines.push(orientation::tidy(part));
            if regions.is_some() {
                let quad = projection.map(rect, gray.dimensions(), None, image.dimensions());
                boxes.push(OcrRegion::from_quad(quad, image.dimensions()));
            }
        }
        Ok((lines.join("\n"), None, boxes))
    })?;
    if let Some(bounds) = regions {
        *bounds = mapped;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "Requires macOS Vision or Tesseract with English data"]
    fn native_ocr_recognizes_synthetic_cpui_text_and_preserves_its_location() {
        struct Label;
        impl cpui::App for Label {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                ui.container(
                    cpui::Style::stack()
                        .fill()
                        .bg(cpui::Color::hex(0xffffff))
                        .p(25.),
                )
                .children(|ui| {
                    ui.text("Hello World")
                        .text_size(48)
                        .text_color(cpui::Color::hex(0));
                });
            }
        }
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut surface = cpui::Offscreen::new_transparent(480., 140., 1.).unwrap();
        ctx.frame(&mut surface, &mut Label);
        let snap = surface.snapshot();
        let pixels = image::RgbaImage::from_fn(480, 140, |x, y| {
            let [_, r, g, b] = snap.pixels[(x + y * 480) as usize].to_be_bytes();
            image::Rgba([r, g, b, 255])
        });
        let mut regions = Vec::new();
        let text = super::system_read(
            &pixels,
            super::orientation::Mode::AutoPin,
            Some(&mut regions),
            super::super::OcrOptions {
                preference: 1,
                locale: "en",
            },
        )
        .unwrap();
        assert_eq!(
            text.to_lowercase().split_whitespace().collect::<String>(),
            "helloworld"
        );
        let bounds = regions.into_iter().flatten().next().unwrap().bounds;
        assert!(bounds[0] >= 0. && bounds[2] > bounds[0] && bounds[2] <= 1.);
        assert!(bounds[1] >= 0. && bounds[3] > bounds[1] && bounds[3] <= 1.);
    }
}
