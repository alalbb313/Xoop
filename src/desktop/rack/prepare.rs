//! One background encoder per rack session. The owning UI keeps the order
//! of cards and all metadata. Only immutable source data enters this worker.
use anyhow::{Result, ensure};
use image::RgbaImage;
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
};

pub(super) enum Input {
    Capture(cpui::Bitmap, Option<[i32; 4]>),
    Manual(RgbaImage, bool),
    Svg(Arc<str>),
}

pub(super) struct Prepared {
    pub path: Option<PathBuf>,
    pub width: u32,
    pub height: u32,
    pub rect: Option<[i32; 4]>,
    pub fallback: Option<RgbaImage>,
}

impl Input {
    fn finish(self, path: Option<PathBuf>) -> Prepared {
        let ((width, height), rect, fallback) = match self {
            Self::Capture(bitmap, rect) => (bitmap.size(), rect, None),
            Self::Svg(_) => (
                path.as_deref()
                    .and_then(|p| image::image_dimensions(p).ok())
                    .unwrap_or_default(),
                None,
                None,
            ),
            Self::Manual(image, fallback) => (image.dimensions(), None, fallback.then_some(image)),
        };
        Prepared {
            path,
            width,
            height,
            rect,
            fallback,
        }
    }

    fn encode(&self, cards: &Path, stop: &AtomicBool) -> Result<PathBuf> {
        let ((width, height), rgba) = match self {
            Self::Capture(bitmap, _) => (bitmap.size(), bitmap.rgba()),
            Self::Svg(source) => {
                let mut options = resvg::usvg::Options::default();
                // SVG text on a clipboard must never cause implicit reads of
                // referenced files, URLs, or nested image documents.
                options.image_href_resolver.resolve_string = Box::new(|_, _| None);
                options.image_href_resolver.resolve_data = Box::new(|_, _, _| None);
                let tree = resvg::usvg::Tree::from_data(source.as_bytes(), &options)?;
                let extent = tree.size().width().max(tree.size().height());
                ensure!(extent.is_finite() && extent > 0.);
                let scale = 1024. / extent;
                let width = (tree.size().width() * scale).round().clamp(1., 1024.) as u32;
                let height = (tree.size().height() * scale).round().clamp(1., 1024.) as u32;
                let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
                    .ok_or_else(|| anyhow::anyhow!("rack SVG"))?;
                let transform = resvg::tiny_skia::Transform::from_scale(scale, scale);
                resvg::render(&tree, transform, &mut pixmap.as_mut());
                return write_png(cards, width, height, &pixmap.take_demultiplied(), stop);
            }
            Self::Manual(image, _) => (image.dimensions(), image.as_raw().as_slice()),
        };
        write_png(cards, width, height, rgba, stop)
    }
}

pub(super) struct Worker {
    complete: Arc<dyn Fn(Prepared) + Send + Sync>,
    stop: Arc<AtomicBool>,
    tx: Option<SyncSender<Input>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn new(
        cards: PathBuf,
        complete: impl Fn(Prepared) + Send + Sync + 'static,
    ) -> Result<Self> {
        let (tx, rx) = sync_channel::<Input>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let complete = Arc::new(complete);
        let output = complete.clone();
        let thread = thread::Builder::new()
            .name("Xoop rack PNG".into())
            .spawn(move || {
                while let Ok(input) = rx.recv() {
                    if cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    let path = input.encode(&cards, &cancelled).ok();
                    output(input.finish(path));
                }
            })?;
        Ok(Self {
            complete,
            stop,
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    pub fn submit(&self, input: Input) {
        // The queue only admits one outstanding image. Never wait here.
        if let Err(TrySendError::Disconnected(input) | TrySendError::Full(input)) =
            self.tx.as_ref().unwrap().try_send(input)
        {
            (self.complete)(input.finish(None));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.tx.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// Stream scanlines instead of allocating a second frame-sized PNG buffer.
// Check shutdown during both passes; dropping NamedTempFile cancels a partial write.
pub(super) fn write_png(
    cards: &Path,
    width: u32,
    height: u32,
    rgba: &[u8],
    stop: &AtomicBool,
) -> Result<PathBuf> {
    ensure!(
        (1..=32_768).contains(&width)
            && height > 0
            && u64::from(width) * u64::from(height) <= (64 << 20),
        "rack dimensions"
    );
    ensure!(
        rgba.len() == width as usize * height as usize * 4,
        "rack pixels"
    );
    let active = || -> Result<()> {
        ensure!(!stop.load(Ordering::Acquire), "rack stopped");
        Ok(())
    };
    let mut hash = Sha256::new();
    hash.update(width.to_le_bytes());
    hash.update(height.to_le_bytes());
    for chunk in rgba.chunks(256 * 1024) {
        active()?;
        hash.update(chunk);
    }
    let path = cards.join(format!("{}.png", hex::encode(hash.finalize())));
    if path.try_exists()? {
        ensure!(path.is_file(), "rack image");
        return Ok(path);
    }
    let mut temp = tempfile::NamedTempFile::new_in(cards)?;
    let mut encoder = png::Encoder::new(&mut temp, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer_with_size(64 * 1024)?;
    for chunk in rgba.chunks(256 * 1024) {
        active()?;
        stream.write_all(chunk)?;
    }
    stream.finish()?;
    writer.finish()?;
    active()?;
    temp.persist_noclobber(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_chunk_capture_preserves_every_pixel_and_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let rect = Some([-901, 40, 513, 333]);
        let pixels: Vec<u8> = (0..513 * 333 * 4).map(|i| (i % 251) as u8).collect();
        let input = Input::Capture(
            cpui::Bitmap::from_rgba(513, 333, pixels.clone()).unwrap(),
            rect,
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = Worker::new(dir.path().into(), move |result| {
            tx.send((thread::current().id(), result)).unwrap();
        })
        .unwrap();
        worker.submit(input);
        let (encoder, output) = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_ne!(encoder, thread::current().id());
        assert_eq!(output.rect, rect);
        assert!(output.fallback.is_none());
        let decoded = image::open(output.path.unwrap()).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (output.width, output.height));
        assert_eq!(decoded.as_raw(), &pixels);
        drop(worker);
        assert!(rx.recv().is_err());
    }

    #[test]
    fn only_failed_quick_pin_keeps_the_original_image_for_fallback() {
        let dir = tempfile::tempdir().unwrap();
        for fallback in [false, true] {
            let image = RgbaImage::from_raw(1, 1, vec![1, 2, 3, 4]).unwrap();
            let input = Input::Manual(image.clone(), fallback);
            let encoded = input.encode(&dir.path().join("missing"), &AtomicBool::new(false));
            let output = input.finish(encoded.ok());
            assert!(output.path.is_none());
            assert_eq!(output.fallback, fallback.then_some(image));
        }
    }

    #[test]
    fn cancellation_and_bad_input_leave_no_pending_file() {
        let dir = tempfile::tempdir().unwrap();
        let stop = AtomicBool::new(true);
        assert!(write_png(dir.path(), 1, 1, &[0; 4], &stop).is_err());
        stop.store(false, Ordering::Release);
        assert!(write_png(dir.path(), 1, 1, &[0; 3], &stop).is_err());
        assert!(write_png(dir.path(), 0, 0, &[], &stop).is_err());
        assert!(write_png(dir.path(), u32::MAX, u32::MAX, &[], &stop).is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
