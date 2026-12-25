//! One raster page per item, in user order. Both document writers stream
//! the encoded image directly into a temporary file and publish only a
//! complete, successfully flushed document.
use super::{Part, preview_scale};
use anyhow::{Context, Result, ensure};
use image::{Rgb, RgbImage, RgbaImage};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    #[default]
    Pdf,
    Pptx,
}
impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Pptx => "pptx",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Pptx => "PPTX",
        }
    }
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Paper {
    #[default]
    Original,
    A4,
    Wide,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Settings {
    pub format: Format,
    pub paper: Paper,
    pub margin: u32,
    pub dark: bool,
    pub quality: u8,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            format: Default::default(),
            paper: Default::default(),
            margin: 0,
            dark: false,
            quality: 100,
        }
    }
}

impl Settings {
    pub fn dimensions(self, part: &Part) -> (u32, u32) {
        match self.paper {
            Paper::Original => {
                let (w, h) = part.size();
                let scale = (10000. / w.max(h) as f64).min(1.);
                (
                    (w as f64 * scale).round().max(1.) as u32,
                    (h as f64 * scale).round().max(1.) as u32,
                )
            }
            Paper::A4 => (794, 1123), // 210 × 297 mm at 96 dpi
            Paper::Wide => (1920, 1080),
        }
    }

    fn raster(self, part: &Part, preview: bool) -> RgbImage {
        let (w, h) = self.dimensions(part);
        let (iw, ih) = part.size();
        let pad = self.margin.min((w.min(h) - 1) / 2) * 2;
        let mut fit = ((w - pad) as f64 / iw as f64).min((h - pad) as f64 / ih as f64);
        if self.paper == Paper::Original {
            fit = fit.min(1.);
        }
        let scale = if preview { preview_scale(w, h) } else { 1. };
        let pixels = |n: f64| (n * scale).round().max(1.) as u32;
        let (w, h) = (pixels(w as f64), pixels(h as f64));
        let (dw, dh) = (
            pixels(iw as f64 * fit).min(w),
            pixels(ih as f64 * fit).min(h),
        );
        let (x, y) = ((w - dw) / 2, (h - dh) / 2);
        let base = if self.dark { 0 } else { 255 };
        let mut out = RgbImage::from_pixel(w, h, Rgb([base; 3]));
        for row in 0..dh {
            for col in 0..dw {
                let [r, g, b, a] = part.sample(col, row, dw, dh).0;
                let rgb = [r, g, b].map(|n| {
                    ((n as u32 * a as u32 + base as u32 * (255 - a) as u32 + 127) / 255) as u8
                });
                out.put_pixel(x + col, y + row, Rgb(rgb));
            }
        }
        out
    }

    pub fn preview(self, part: &Part) -> RgbaImage {
        image::DynamicImage::ImageRgb8(self.raster(part, true)).into_rgba8()
    }
    pub fn jpeg(self, part: &Part, writer: &mut impl Write) -> Result<()> {
        let page = self.raster(part, false);
        image::codecs::jpeg::JpegEncoder::new_with_quality(writer, self.quality.clamp(1, 100))
            .encode(
                page.as_raw(),
                page.width(),
                page.height(),
                image::ExtendedColorType::Rgb8,
            )?;
        Ok(())
    }

    pub fn save(self, parts: &[Part], path: &Path) -> Result<PathBuf> {
        ensure!(!parts.is_empty(), "图片或 PDF，最多 16 页");
        let parent = path.parent().context("未找到保存目录")?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        {
            let mut writer = std::io::BufWriter::with_capacity(64 << 10, temp.as_file_mut());
            match self.format {
                Format::Pdf => super::pdf::write(&mut writer, parts, self)?,
                Format::Pptx => super::pptx::write(&mut writer, parts, self)?,
            }
            writer.flush()?;
        }
        temp.as_file().sync_all()?;
        let ext = self.format.extension();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            // The save dialog confirmed this exact path.
            temp.persist(path)?;
            Ok(path.to_owned())
        } else {
            let mut filename = path.as_os_str().to_os_string();
            filename.push(".");
            filename.push(ext);
            let final_path = PathBuf::from(filename);
            temp.persist_noclobber(&final_path)?;
            Ok(final_path)
        }
    }
}
