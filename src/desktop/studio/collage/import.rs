//! Render user-selected PDF pages in memory with Windows.Data.Pdf. Do not
//! launch a document viewer or create intermediate image files.
use super::{Budget, Part};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use std::path::Path;
use windows::{
    Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions},
    Graphics::Imaging::BitmapEncoder,
    Storage::{
        StorageFile,
        Streams::{DataReader, InMemoryRandomAccessStream},
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::HSTRING,
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

fn page_image(page: &PdfPage) -> Result<RgbaImage> {
    let size = page.Size()?;
    let (w, h) = (size.Width as f64, size.Height as f64);
    ensure!(
        w.is_finite() && h.is_finite() && w > 0. && h > 0.,
        "无法打开 PDF"
    );
    // Native 96 dpi where possible. Reserve room for all 16 pages without
    // allowing a PDF's page box to trigger an unbounded allocation.
    let scale = (2_000_000. / (w * h)).sqrt().min(4096. / w.max(h)).min(1.);
    let (w, h) = (
        (w * scale).floor().max(1.) as u32,
        (h * scale).floor().max(1.) as u32,
    );
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(w)?;
    options.SetDestinationHeight(h)?;
    options.SetBitmapEncoderId(BitmapEncoder::PngEncoderId()?)?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&stream, &options)?
        .join()?;
    let len = stream.Size()?;
    ensure!((1..=12_000_000).contains(&len), "文件过大");
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    ensure!(
        reader.LoadAsync(len as u32)?.join()? as u64 == len,
        "无法打开 PDF"
    );
    let mut bytes = vec![0; len as usize];
    reader.ReadBytes(&mut bytes)?;
    let _ = reader.Close();
    let _ = stream.Close();
    let mut input =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(32 << 20);
    input.limits(limits);
    let image = input.decode()?.into_rgba8();
    ensure!(image.dimensions() == (w, h), "无法打开 PDF");
    Ok(image)
}

pub(super) fn load(
    path: &Path,
    label: &str,
    parts: &mut Vec<Part>,
    budget: &mut Budget,
) -> Result<()> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.context("无法打开 PDF")?;
    let _apartment = Apartment;
    let open = || -> Result<PdfDocument> {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(
            std::path::absolute(path)?.as_path(),
        ))?
        .join()?;
        Ok(PdfDocument::LoadFromFileAsync(&file)?.join()?)
    };
    let doc = open().context("无法打开 PDF")?;
    let count = doc.PageCount().context("无法打开 PDF")?;
    ensure!(count > 0, "无法打开 PDF");
    budget.check(count as usize, 0)?;
    for index in 0..count {
        let page = doc.GetPage(index).context("无法打开 PDF")?;
        let result = page_image(&page);
        let _ = page.Close();
        let image = result.context("无法打开 PDF")?;
        budget.add(&image)?;
        parts.push(Part::new(format!("{label} · {}/{count}", index + 1), image));
    }
    Ok(())
}
