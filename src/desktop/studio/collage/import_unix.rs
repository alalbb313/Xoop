//! Decode pages in memory on the collage worker. Never open a document
//! viewer or leave copies of selected pages in the temporary directory.
use super::{Budget, Part};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use std::path::Path;

const ERROR: &str = "无法打开 PDF";

pub(super) fn load(
    path: &Path,
    label: &str,
    parts: &mut Vec<Part>,
    budget: &mut Budget,
) -> Result<()> {
    let source = Document::open(&std::path::absolute(path)?).context(ERROR)?;
    let count = source.count();
    ensure!(count > 0, ERROR);
    budget.check(count, 0)?;
    for page in 1..=count {
        let image = source.render(page).context(ERROR)?;
        budget.add(&image)?;
        parts.push(Part::new(format!("{label} · {page}/{count}"), image));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
struct Document(objc2_core_foundation::CFRetained<objc2_core_graphics::CGPDFDocument>);

#[cfg(target_os = "macos")]
impl Document {
    fn open(path: &Path) -> Result<Self> {
        use objc2_core_graphics::{CGDataProvider, CGPDFDocument};
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let name = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: name is a NUL-terminated native file name, live through the call.
        let provider = unsafe { CGDataProvider::with_filename(name.as_ptr()) }.context(ERROR)?;
        Ok(Self(
            CGPDFDocument::with_provider(Some(&provider)).context(ERROR)?,
        ))
    }

    fn count(&self) -> usize {
        objc2_core_graphics::CGPDFDocument::number_of_pages(Some(&self.0))
    }

    fn render(&self, index: usize) -> Result<RgbaImage> {
        use objc2_core_foundation::{CGPoint, CGRect, CGSize};
        use objc2_core_graphics::{
            CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGPDFBox,
            CGPDFDocument, CGPDFPage,
        };
        let page = CGPDFDocument::page(Some(&self.0), index).context(ERROR)?;
        let crop = CGPDFBox::CropBox;
        let size = CGPDFPage::box_rect(Some(&page), crop).size;
        let (w, h) = if CGPDFPage::rotation_angle(Some(&page)).rem_euclid(180) == 90 {
            (size.height, size.width)
        } else {
            (size.width, size.height)
        };
        ensure!(w.is_finite() && h.is_finite() && w > 0. && h > 0., ERROR);
        // PDF uses 72 points/inch. Match the 96 dpi Windows importer and
        // apply the same limits before allocating the backing buffer.
        let scale = (2_000_000. / (w * h))
            .sqrt()
            .min(4096. / w.max(h))
            .min(96. / 72.);
        let w = (w * scale).floor().max(1.) as u32;
        let h = (h * scale).floor().max(1.) as u32;
        let mut image = RgbaImage::from_pixel(w, h, image::Rgba([255; 4]));
        let colors = CGColorSpace::new_device_rgb().context(ERROR)?;
        // SAFETY: the exclusively borrowed RGBA8 allocation covers h rows
        // of exactly w * 4 bytes, and remains live through context release.
        let ctx = unsafe {
            CGBitmapContextCreate(
                image.as_mut_ptr().cast(),
                w as usize,
                h as usize,
                8,
                w as usize * 4,
                Some(&colors),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }
        .context(ERROR)?;
        let target = CGRect::new(CGPoint::new(0., 0.), CGSize::new(w as f64, h as f64));
        let transform = CGPDFPage::drawing_transform(Some(&page), crop, target, 0, true);
        CGContext::concat_ctm(Some(&ctx), transform);
        CGContext::draw_pdf_page(Some(&ctx), Some(&page));
        drop(ctx);
        Ok(image)
    }
}

#[cfg(target_os = "linux")]
struct Document(std::path::PathBuf, usize);

#[cfg(target_os = "linux")]
impl Document {
    fn open(path: &Path) -> Result<Self> {
        let info = crate::desktop::command("pdfinfo")
            .env("LC_ALL", "C")
            .arg(path)
            .stderr(std::process::Stdio::null())
            .output()?;
        ensure!(info.status.success(), ERROR);
        let count = String::from_utf8_lossy(&info.stdout)
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("Pages:")?.trim().parse::<usize>().ok())
            .context(ERROR)?;
        Ok(Self(path.to_owned(), count))
    }

    fn count(&self) -> usize {
        self.1
    }

    fn render(&self, index: usize) -> Result<RgbaImage> {
        let page = index.to_string();
        let data = crate::desktop::command("pdftocairo")
            .args([
                "-png",
                "-singlefile",
                "-cropbox",
                "-scale-to",
                "1400",
                "-f",
                &page,
                "-l",
                &page,
            ])
            .arg(&self.0)
            .arg("-")
            .stderr(std::process::Stdio::null())
            .output()?;
        ensure!(
            data.status.success() && data.stdout.len() <= 12_000_000,
            ERROR
        );
        let mut decoder = image::ImageReader::with_format(
            std::io::Cursor::new(data.stdout),
            image::ImageFormat::Png,
        );
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(1400);
        limits.max_image_height = Some(1400);
        limits.max_alloc = Some(32 << 20);
        decoder.limits(limits);
        Ok(decoder.decode()?.into_rgba8())
    }
}
