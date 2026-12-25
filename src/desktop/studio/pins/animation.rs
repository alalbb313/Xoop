//! WinPin loops the fully composited frames, even for files with a
//! finite repeat count. Decode once, off the window thread. Only one decoder
//! runs at a time and it shares the static pins' remaining memory allowance.
use super::{AppControl, Bitmap, Duration, Instant, MAX_BYTES, Path, Payload, Pins, Ui};
use image::{
    AnimationDecoder, ImageDecoder, ImageFormat,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
};
use std::{
    fs::File,
    io::{BufRead, BufReader, Seek},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

const MAX_SIDE: u32 = 8192;
const MAX_FRAMES: usize = 600;

pub(super) struct Source {
    file: File,
    size: (u32, u32),
}

impl Source {
    // Called only after local_image and load_image have admitted the file.
    // Retain a handle rather than resolving a clipboard path on another thread.
    pub fn open(path: &Path, size: (u32, u32)) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if !matches!(ext.as_str(), "gif" | "png" | "apng" | "webp") || size.0.max(size.1) > MAX_SIDE
        {
            return None;
        }
        let file = File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        (meta.is_file() && meta.len() <= MAX_BYTES as u64).then_some(Self { file, size })
    }
}

struct Cel {
    bitmap: Bitmap,
    end: Duration,
}

fn decode<R: BufRead + Seek>(
    input: R,
    size: (u32, u32),
    allowance: &AtomicUsize,
) -> Option<Vec<Cel>> {
    let bytes = size.0 as usize * size.1 as usize * 4;
    if bytes == 0 || bytes > allowance.load(Ordering::Acquire) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(128 << 20);
    let reader = image::ImageReader::new(input).with_guessed_format().ok()?;
    let format = reader.format()?;
    let input = reader.into_inner();
    let frames = match format {
        ImageFormat::Gif => {
            let mut gif = GifDecoder::new(input).ok()?;
            gif.set_limits(limits).ok()?;
            if gif.dimensions() != size {
                return None;
            }
            gif.into_frames()
        }
        ImageFormat::Png => {
            let png = PngDecoder::with_limits(input, limits).ok()?;
            if png.dimensions() != size || !png.is_apng().ok()? {
                return None;
            }
            png.apng().ok()?.into_frames()
        }
        ImageFormat::WebP => {
            let mut webp = WebPDecoder::new(input).ok()?;
            webp.set_limits(limits).ok()?;
            if webp.dimensions() != size || !webp.has_animation() {
                return None;
            }
            webp.into_frames()
        }
        _ => return None,
    };
    let mut end = Duration::ZERO;
    let mut cache = Vec::new();
    // Frame zero replaces the existing static poster. Reject partial loops
    // and malformed files; the original poster remains available on failure.
    for frame in frames {
        if cache.len() >= MAX_FRAMES || cache.len() * bytes > allowance.load(Ordering::Acquire) {
            return None;
        }
        let frame = frame.ok()?;
        let (num, den) = frame.delay().numer_denom_ms();
        let ms = num / den.max(1);
        end += Duration::from_millis(if format == ImageFormat::Png && ms == 0 {
            100
        } else {
            ms.clamp(20, 1000) as u64
        });
        let pixels = frame.into_buffer();
        if pixels.dimensions() != size {
            return None;
        }
        cache.push(Cel {
            bitmap: super::bitmap(pixels),
            end,
        });
    }
    (cache.len() > 1).then_some(cache)
}

pub(super) struct Decoder {
    allowance: Arc<AtomicUsize>,
    output: Receiver<Option<Vec<Cel>>>,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.allowance.store(0, Ordering::Release);
    }
}

impl Pins {
    pub(super) fn available(&self) -> usize {
        MAX_BYTES.saturating_sub(self.open.iter().map(|(_, pin)| pin.bytes()).sum())
    }

    pub(super) fn load_animations(&mut self, app: &AppControl<'_>) {
        if let Some(job) = &self.decoder {
            let free = self.available();
            job.allowance.fetch_min(free, Ordering::Release);
            let frames = match job.output.try_recv() {
                Err(TryRecvError::Empty) => return,
                result => result.ok().flatten(),
            };
            // A pin can be closed and restored while its decoder is running.
            if let Some(pin) = self
                .open
                .iter_mut()
                .map(|(_, p)| p)
                .chain(self.last.iter_mut())
                .find(|pin| {
                    pin.motion
                        .loading
                        .as_ref()
                        .is_some_and(|id| Arc::ptr_eq(id, &job.allowance))
                })
                && let Payload::Image(poster) = &mut pin.payload
            {
                pin.motion.loading = None;
                if let Some(frames) = frames
                    && (frames.len() - 1) * poster.rgba().len() <= free
                {
                    pin.motion.frames = frames;
                    pin.motion.play = true;
                    *poster = pin.motion.frames[0].bitmap.clone();
                }
            }
            self.decoder = None;
        }

        let free = self.available();
        for (_, pin) in &mut self.open {
            let Some(source) = pin.motion.source.take() else {
                continue;
            };
            let allowance = Arc::new(AtomicUsize::new(free));
            let budget = allowance.clone();
            let (send, output) = mpsc::channel();
            let wake = app.waker();
            if std::thread::Builder::new()
                .name("Xoop pin animation".into())
                .spawn(move || {
                    let frames = decode(BufReader::new(source.file), source.size, &budget);
                    if send.send(frames).is_ok() {
                        wake.wake();
                    }
                })
                .is_ok()
            {
                pin.motion.loading = Some(allowance.clone());
                self.decoder = Some(Decoder { allowance, output });
                break;
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Motion {
    source: Option<Source>,
    loading: Option<Arc<AtomicUsize>>,
    frames: Vec<Cel>,
    play: bool,
    last: Option<Instant>,
    elapsed: Duration,
    index: usize,
}

impl Motion {
    pub fn new(source: Option<Source>) -> Self {
        Self {
            source,
            ..Self::default()
        }
    }

    pub fn extra_bytes(&self) -> usize {
        self.frames
            .first()
            .map_or(0, |f| (self.frames.len() - 1) * f.bitmap.rgba().len())
    }

    pub fn playing(&self) -> Option<bool> {
        (!self.frames.is_empty()).then_some(self.play)
    }

    pub fn loading(&self) -> bool {
        self.source.is_some() || self.loading.is_some()
    }

    pub fn suspend(&mut self) {
        self.last = None;
    }

    pub fn toggle(&mut self) {
        self.suspend();
        self.play = !self.play;
    }

    // WinPin::applyImageTransform edits the displayed frame as a still.
    // Cancel an outstanding decoder too, so it cannot overwrite that edit.
    pub fn stop(&mut self) {
        if let Some(budget) = self.loading.take() {
            budget.store(0, Ordering::Release);
        }
        *self = Self::default();
    }

    // Index by elapsed time, not repaint count. Missed presentation slots
    // skip directly to the correct frame without decoding or catch-up draws.
    fn tick(&mut self, now: Instant, active: bool) -> Option<Duration> {
        if !active || !self.play {
            self.suspend();
            return None;
        }
        let cycle = self.frames.last()?.end;
        if let Some(last) = self.last.replace(now) {
            let total = self.elapsed + now.saturating_duration_since(last);
            self.elapsed = Duration::from_nanos((total.as_nanos() % cycle.as_nanos()) as u64);
        }
        self.index = self.frames.partition_point(|f| f.end <= self.elapsed);
        Some(self.frames[self.index].end - self.elapsed)
    }

    pub fn advance(&mut self, ui: &mut Ui<'_>, current: &mut Bitmap, active: bool) {
        let previous = self.index;
        if let Some(delay) = self.tick(Instant::now(), active) {
            if previous != self.index {
                *current = self.frames[self.index].bitmap.clone();
            }
            ui.request_repaint_after(delay);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};
    use std::io::Cursor;

    fn gif(delays: &[u32]) -> Vec<u8> {
        let mut bytes = vec![];
        {
            let mut writer = GifEncoder::new(&mut bytes);
            for (i, &ms) in delays.iter().enumerate() {
                let canvas = RgbaImage::from_pixel(2, 1, Rgba([i as u8, 40, 100, 255]));
                writer
                    .encode_frame(Frame::from_parts(
                        canvas,
                        0,
                        0,
                        Delay::from_numer_denom_ms(ms, 1),
                    ))
                    .unwrap();
            }
        }
        bytes
    }

    #[test]
    fn full_animation_must_fit_the_remaining_pin_budget() {
        let read = |file, budget| decode(Cursor::new(file), (2, 1), &AtomicUsize::new(budget));
        assert!(read(gif(&[20]), MAX_BYTES).is_none());
        assert!(read(gif(&[20, 30, 40]), 15).is_none());
        let frames = read(gif(&[10, 30, 2000]), 16).unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].end, Duration::from_millis(20));
        assert_eq!(frames[2].end, Duration::from_millis(1050));
        assert_ne!(frames[0].bitmap.rgba(), frames[1].bitmap.rgba());
        assert!(read(gif(&[20; MAX_FRAMES + 1]), MAX_BYTES).is_none());
    }

    #[test]
    fn timeline_skips_late_frames_and_preserves_a_manual_pause() {
        let mut motion = Motion {
            frames: decode(
                Cursor::new(gif(&[20, 30, 40])),
                (2, 1),
                &AtomicUsize::new(MAX_BYTES),
            )
            .unwrap(),
            play: true,
            ..Motion::default()
        };
        assert_eq!(motion.extra_bytes(), 16);
        let now = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(motion.tick(now, true), Some(ms(20)));
        assert_eq!(motion.tick(now + ms(151), true), Some(ms(29)));
        assert_eq!(motion.index, 2);
        assert_eq!(motion.tick(now + ms(160), false), None);
        assert_eq!(motion.tick(now + ms(600), true), Some(ms(29)));
        motion.toggle();
        assert_eq!(motion.tick(now + ms(800), false), None);
        assert_eq!(motion.tick(now + ms(900), true), None);
        motion.toggle();
        assert_eq!(motion.tick(now + ms(1000), true), Some(ms(29)));
        assert_eq!(motion.tick(now + ms(1029), true), Some(ms(20)));
        assert_eq!(motion.index, 0);
        motion.stop();
        assert_eq!(motion.playing(), None);
        assert_eq!(motion.extra_bytes(), 0);
    }

    #[test]
    fn transforming_the_poster_cancels_pending_animation() {
        let budget = Arc::new(AtomicUsize::new(MAX_BYTES));
        let mut motion = Motion {
            loading: Some(budget.clone()),
            ..Motion::default()
        };
        motion.stop();
        assert_eq!(budget.load(Ordering::Acquire), 0);
        assert!(motion.loading.is_none());
    }
}
