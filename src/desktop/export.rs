//! Image exports. Explicit Save may replace only a path the system dialog
//! presented for confirmation. Automatic output always creates a new file.
use anyhow::{Context, Result};
use image::{ImageEncoder, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StillFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
    Bmp,
}
impl StillFormat {
    pub const ALL: [Self; 4] = [Self::Png, Self::Jpeg, Self::Webp, Self::Bmp];
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Bmp => "bmp",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Bmp => "BMP",
        }
    }
    fn matches(self, path: &Path) -> bool {
        path.extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case(self.extension())
                || (self == Self::Jpeg && ext.eq_ignore_ascii_case("jpeg"))
        })
    }
    fn encode(self, file: &mut std::fs::File, pixels: &RgbaImage) -> Result<()> {
        use std::io::{BufWriter, Write};
        let mut writer = BufWriter::new(file);
        match self {
            Self::Jpeg => {
                // A white matte prevents transparent corners becoming black.
                let mut rgb = Vec::new();
                rgb.try_reserve_exact(pixels.len() / 4 * 3)?;
                for p in pixels.as_raw().chunks_exact(4) {
                    for &c in &p[..3] {
                        rgb.push(255 - (((255 - c) as u16 * p[3] as u16 + 127) / 255) as u8);
                    }
                }
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 94).write_image(
                    &rgb,
                    pixels.width(),
                    pixels.height(),
                    image::ExtendedColorType::Rgb8,
                )?;
            }
            Self::Png => pixels.write_to(&mut writer, ImageFormat::Png)?,
            Self::Bmp => pixels.write_to(&mut writer, ImageFormat::Bmp)?,
            Self::Webp => pixels.write_to(&mut writer, ImageFormat::WebP)?,
        }
        writer.flush()?;
        Ok(())
    }

    // A changed file type may leave a manually typed suffix intact. Honour
    // the selected encoder, but only replace the exact file confirmed by the
    // system. A corrected sibling may be an unconfirmed existing image.
    pub fn save_as(self, path: &Path, pixels: &RgbaImage) -> Result<PathBuf> {
        if self.matches(path) {
            self.save(path, pixels, true)
        } else {
            self.save(&path.with_extension(self.extension()), pixels, false)
        }
    }

    pub fn save(self, path: &Path, pixels: &RgbaImage, confirmed: bool) -> Result<PathBuf> {
        let dir = path.parent().context("未找到保存目录")?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        self.encode(tmp.as_file_mut(), pixels)?;
        let exact = self.matches(path);
        let name = if exact {
            path.to_owned()
        } else {
            let mut out = path.as_os_str().to_owned();
            out.push(".");
            out.push(self.extension());
            PathBuf::from(out)
        };
        if confirmed && exact {
            tmp.persist(&name)?;
        } else {
            tmp.persist_noclobber(&name)?;
        }
        Ok(name)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Finish {
    SaveAndCopy,
    CopyFile,
    CutFile,
    // Preserve the portable profile's previous memory-only behaviour. A user
    // must opt in before a clipboard capture starts leaving files on disk.
    #[default]
    CopyOnly,
}
impl Finish {
    pub const ALL: &'static [Self] = &[
        Self::SaveAndCopy,
        Self::CopyFile,
        #[cfg(any(windows, target_os = "linux"))]
        Self::CutFile,
        Self::CopyOnly,
    ];

    // Finder lets the user choose Move when pasting a copied file.
    pub fn supported(self) -> Self {
        match self {
            Self::CutFile if cfg!(target_os = "macos") => Self::CopyFile,
            other => other,
        }
    }

    pub fn label(self) -> &'static str {
        crate::i18n::tr(match self {
            Self::SaveAndCopy => "保存并复制图片",
            Self::CopyFile => "保存并复制文件",
            Self::CutFile => "保存并剪切文件",
            Self::CopyOnly => "仅复制图片",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finish_choices_match_clipboard_support_without_rewriting_portable_settings() {
        for &choice in Finish::ALL {
            assert_eq!(choice.supported(), choice);
        }
        assert_eq!(
            Finish::ALL.contains(&Finish::CutFile),
            !cfg!(target_os = "macos")
        );
        assert_eq!(Finish::ALL.last(), Some(&Finish::CopyOnly));
        let saved: Finish = serde_json::from_str(r#""cut_file""#).unwrap();
        assert_eq!(saved, Finish::CutFile);
        assert!(Finish::ALL.contains(&saved.supported()));
    }

    #[test]
    fn filter_change_does_not_replace_an_unconfirmed_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let typed = dir.path().join("snap.01.PNG");
        let target = dir.path().join("snap.01.jpg");
        std::fs::write(&typed, b"old png").unwrap();
        std::fs::write(&target, b"old jpg").unwrap();
        let pixels = RgbaImage::new(4, 4);
        assert!(StillFormat::Jpeg.save_as(&typed, &pixels).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"old jpg");
        assert_eq!(std::fs::read(&typed).unwrap(), b"old png");
        assert_eq!(StillFormat::Png.save_as(&typed, &pixels).unwrap(), typed);
        assert_eq!(image::open(&typed).unwrap().width(), 4);
        let jpeg = typed.with_extension("JPEG");
        assert_eq!(StillFormat::Jpeg.save_as(&jpeg, &pixels).unwrap(), jpeg);
    }

    #[test]
    fn four_still_encoders_roundtrip_and_automatic_export_never_clobbers() {
        let d = tempfile::tempdir().unwrap();
        let pixels = RgbaImage::from_pixel(19, 23, image::Rgba([90, 40, 120, 128]));
        for f in StillFormat::ALL {
            let path = f.save(&d.path().join("snap"), &pixels, false).unwrap();
            assert!(f.matches(&path));
            assert!(f.save(&path, &pixels, false).is_err());
            let decoded = image::open(&path).unwrap().to_rgba8();
            assert_eq!(decoded.dimensions(), (19, 23));
            if f == StillFormat::Jpeg {
                let rgb = decoded.get_pixel(4, 4);
                assert!(
                    rgb[0].abs_diff(172) < 5
                        && rgb[1].abs_diff(147) < 5
                        && rgb[2].abs_diff(187) < 5
                );
                assert_eq!(rgb[3], 255);
            } else {
                assert_eq!(decoded, pixels);
            }
        }
        assert_eq!(Finish::default(), Finish::CopyOnly);
    }
}
