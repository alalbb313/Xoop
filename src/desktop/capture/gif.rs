//! Record only the selected rectangle. No frame queue or intermediate images.
use super::{MAX_BYTES, MAX_DURATION, animation::Encoder, animation_delay};
use anyhow::{Context, Result, anyhow, ensure};
use image::RgbaImage;
use std::{
    io::{BufWriter, Write},
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

pub(super) fn record(
    path: &Path,
    stop: Receiver<()>,
    started: SyncSender<()>,
    interval: Duration,
    mut capture: impl FnMut() -> Result<RgbaImage>,
) -> Result<()> {
    let file = NamedTempFile::new_in(path.parent().context("录屏目录无效")?)?;
    let mut frame = capture()?;
    let mut writer = BufWriter::new(file.as_file());
    let dimensions = frame.dimensions();
    let mut encoder = Encoder::new(&mut writer, path, dimensions)?;
    started.send(())?;
    let start = Instant::now();
    let mut since = start;
    let mut sampled = start;
    let result = loop {
        let wait = interval.saturating_sub(sampled.elapsed());
        let next = match stop.recv_timeout(wait) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => Ok(None),
            Err(RecvTimeoutError::Timeout)
                if start.elapsed() >= MAX_DURATION
                    || file.as_file().metadata()?.len() >= MAX_BYTES =>
            {
                Err(anyhow!("已达到录屏上限，已保存录制部分"))
            }
            Err(RecvTimeoutError::Timeout) => {
                sampled = Instant::now();
                capture().and_then(|frame| {
                    ensure!(frame.dimensions() == dimensions, "截图区域大小无效");
                    Ok(Some(frame))
                })
            }
        };
        // Preserve actual presentation time when frames take longer to encode
        // or the desktop is stationary. GIF timestamps are centiseconds.
        if matches!(&next, Ok(Some(new)) if *new == frame) {
            continue;
        }
        let now = Instant::now();
        let ms = animation_delay(
            since.duration_since(start),
            now.duration_since(start),
            path.extension().is_some_and(|s| s == "gif"),
        );
        encoder.frame(frame, ms)?;
        match next {
            Ok(Some(new)) => {
                frame = new;
                since = now;
            }
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    // Finalize the animation before publishing a complete file. Keep the
    // valid prefix even if the display vanished or the recording hit a limit.
    encoder.finish(file.as_file())?;
    writer.flush()?;
    drop(writer);
    file.persist_noclobber(path)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        AnimationDecoder, Frame, Rgba,
        codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
        metadata::LoopCount,
    };
    use std::{fs::File, io::BufReader, sync::mpsc};

    fn decode(path: &Path) -> Result<Vec<Frame>> {
        let reader = BufReader::new(File::open(path)?);
        let frames = if path.extension().unwrap() == "gif" {
            GifDecoder::new(reader)?.into_frames()
        } else if path.extension().unwrap() == "webp" {
            let decoder = WebPDecoder::new(reader)?;
            assert!(decoder.has_animation());
            assert!(matches!(decoder.loop_count(), LoopCount::Infinite));
            decoder.into_frames()
        } else {
            let decoder = PngDecoder::new(reader)?;
            assert!(decoder.is_apng()?);
            let animation = decoder.apng()?;
            assert!(matches!(animation.loop_count(), LoopCount::Infinite));
            animation.into_frames()
        };
        Ok(frames.collect_frames()?)
    }

    #[test]
    fn lossless_animations_loop_with_odd_dimensions_and_long_frame_delays() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let a = RgbaImage::from_fn(29, 13, |x, y| Rgba([x as u8 * 8, y as u8 * 9, 36, 255]));
        let mut b = a.clone();
        b[(28, 12)] = Rgba([255, 7, 0, 255]);
        for name in ["capture.png", "capture.webp"] {
            let path = temp.path().join(name);
            let file = NamedTempFile::new_in(temp.path())?;
            let mut writer = BufWriter::new(file.as_file());
            let mut encoder = Encoder::new(&mut writer, &path, a.dimensions())?;
            encoder.frame(a.clone(), 137)?;
            encoder.frame(b.clone(), 600_000)?;
            encoder.finish(file.as_file())?;
            writer.flush()?;
            drop(writer);
            file.persist_noclobber(&path)?;
            let frames = decode(&path)?;
            assert_eq!(frames.len(), 2);
            for (frame, (image, ms)) in frames.iter().zip([(&a, 137), (&b, 600_000)]) {
                assert_eq!(frame.buffer(), image);
                let (n, d) = frame.delay().numer_denom_ms();
                assert_eq!(n / d, ms);
            }
        }
        Ok(())
    }

    fn record_frames(
        path: &Path,
        stop: Receiver<()>,
        frame: RgbaImage,
        mut next: impl FnMut() -> Result<RgbaImage>,
    ) -> Result<()> {
        let (started, ready) = mpsc::sync_channel(1);
        let mut first = Some(frame);
        let result = record(path, stop, started, Duration::from_millis(100), || {
            first.take().map(Ok).unwrap_or_else(&mut next)
        });
        assert!(ready.try_recv().is_ok());
        result
    }

    #[test]
    fn failed_encoder_does_not_signal_ready() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("unsupported.bin");
        let (_done, stop) = mpsc::channel();
        let (started, ready) = mpsc::sync_channel(1);
        assert!(
            record(&path, stop, started, Duration::from_millis(100), || Ok(
                RgbaImage::new(4, 4)
            ))
            .is_err()
        );
        assert_eq!(ready.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn lossless_recordings_keep_a_readable_prefix_after_display_removal() -> Result<()> {
        let temp = tempfile::tempdir()?;
        for name in ["partial.png", "partial.webp"] {
            let path = temp.path().join(name);
            let (_done, stop) = mpsc::channel();
            let frame = RgbaImage::from_pixel(15, 9, Rgba([64, 250, 76, 255]));
            let result = record_frames(&path, stop, frame.clone(), || {
                anyhow::bail!("simulated display removal")
            });
            assert!(result.is_err());
            let frames = decode(&path)?;
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0].buffer(), &frame);
        }
        Ok(())
    }

    #[test]
    fn animation_streams_coalesce_idle_frames_and_finalize_on_stop() -> Result<()> {
        let temp = tempfile::tempdir()?;
        for name in ["test.gif", "test.png", "test.webp"] {
            let path = temp.path().join(name);
            let red = RgbaImage::from_pixel(20, 10, Rgba([255, 0, 0, 255]));
            let blue = RgbaImage::from_pixel(20, 10, Rgba([0, 0, 255, 255]));
            let (done, stop) = mpsc::channel();
            let mut calls = 0;
            record_frames(&path, stop, red.clone(), || {
                calls += 1;
                if calls == 1 {
                    return Ok(red.clone());
                }
                done.send(())?;
                Ok(blue.clone())
            })?;
            let frames = decode(&path)?;
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0].buffer(), &red);
            assert_eq!(frames[1].buffer(), &blue);
            let (n, d) = frames[0].delay().numer_denom_ms();
            assert!(n / d >= 180);
        }
        Ok(())
    }

    #[test]
    fn recording_never_overwrites_a_concurrently_created_file() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("busy.gif");
        let (done, stop) = mpsc::channel();
        std::fs::write(&path, b"initial")?;
        done.send(())?;
        let result = record_frames(&path, stop, RgbaImage::new(4, 4), || unreachable!());
        assert!(result.is_err());
        assert_eq!(std::fs::read(path)?, b"initial");
        Ok(())
    }

    #[test]
    fn capture_failure_preserves_a_readable_gif() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("partial.gif");
        let (_done, stop) = mpsc::channel();
        let frame = RgbaImage::from_pixel(12, 14, Rgba([15, 23, 42, 255]));
        let result = record_frames(&path, stop, frame.clone(), || {
            anyhow::bail!("simulated display removal")
        });
        assert!(result.is_err());
        assert_eq!(image::open(path)?.to_rgba8(), frame);
        Ok(())
    }
}
