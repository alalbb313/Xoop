//! Opt-in end-to-end smoke tests. Run these alone, with an absolute, empty
//! XOOP_TEST_DEPENDENCY_ROOT. Repeat with XOOP_TEST_NO_FETCH=1 to require
//! offline use of exactly that cache. All inputs are synthetic or fixtures.
use super::*;
use crate::desktop::artifact;
#[cfg(unix)]
use crate::desktop::runtime::ffmpeg;
use anyhow::Context;
use std::path::PathBuf;
#[cfg(unix)]
use std::{fs, time::Instant};

fn sandbox() -> Result<PathBuf> {
    let root = PathBuf::from(
        std::env::var_os("XOOP_TEST_DEPENDENCY_ROOT").context("test cache required")?,
    );
    ensure!(root.is_absolute() && root.is_dir());
    ensure!(artifact::directory("runtime")? == root.join("runtime"));
    ensure!(artifact::directory("ocr-models")? == root.join("ocr-models"));
    Ok(root)
}

fn source() -> RgbaImage {
    let image = image::load_from_memory(include_bytes!("../../../docs/windows-ocr.png"))
        .unwrap()
        .to_rgba8();
    image::imageops::crop_imm(&image, 216, 145, 530, 205).to_image()
}

const TESSERACT: u8 = if cfg!(target_os = "linux") { 1 } else { 4 };

#[test]
#[ignore = "Requires an isolated empty test cache"]
fn passive() -> Result<()> {
    let root = sandbox()?;
    ensure!(!root.join("runtime").exists() && !root.join("ocr-models").exists());
    let image = source();
    for pref in [2, 3, TESSERACT] {
        set_ocr_preference(pref);
        let clipboard = clipboard_ocr(&image);
        let pin = mapped_ocr(&image, true);
        if pref == TESSERACT {
            ensure!(
                clipboard.is_err() && pin.is_err(),
                "unexpected engine fallback"
            );
        }
    }
    #[cfg(unix)]
    {
        assert!(ffmpeg::command().is_err());
        assert!(ffmpeg::supports_hevc());
    }
    ensure!(!root.join("runtime").exists() && !root.join("ocr-models").exists());
    Ok(())
}

#[test]
#[ignore = "Downloads verified recognition models and portable engine into the test cache"]
fn recognition() -> Result<()> {
    sandbox()?;
    let image = source();
    for pref in [TESSERACT, 2, 3] {
        if pref != TESSERACT && !tiny::supported() {
            continue;
        }
        set_ocr_preference(pref);
        let (text, regions) = ocr_regions(
            &image,
            OcrOptions {
                preference: pref,
                locale: "zh",
            },
        )?;
        let compact = text.split_whitespace().collect::<String>().to_lowercase();
        let count = regions.iter().flatten().count();
        println!(
            "{}: {count} boxes, {text:?}",
            OCR_ENGINES[ocr_engine_index(pref)].1
        );
        ensure!(compact.contains("originalcapture") && compact.contains("选择文字") && count >= 2);
        ensure!(regions.iter().flatten().all(|r| {
            let [l, t, r, b] = r.bounds;
            0. <= l && l < r && r <= 1. && 0. <= t && t < b && b <= 1.
        }));
    }
    Ok(())
}

#[cfg(unix)]
#[test]
#[ignore = "Downloads FFmpeg and encodes synthetic video into the test cache"]
fn recording() -> Result<()> {
    let root = sandbox()?;
    let pending =
        ffmpeg::Pending::begin(cpui::Waker::new(|| {}))?.context("expected portable FFmpeg")?;
    let start = Instant::now();
    loop {
        if let Some(done) = pending.poll() {
            done?;
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(340),
            "preparation timeout"
        );
        thread::sleep(Duration::from_millis(50));
    }
    let tool = ffmpeg::command()?;
    ensure!(Path::new(tool.get_program()).starts_with(root.join("runtime")));
    for hevc in [false, true] {
        let mut quality = Quality::video(0, 0);
        quality.codec = Some(if hevc {
            quality::Codec::Hevc
        } else {
            quality::Codec::Avc
        });
        quality.hardware = false;
        let path = root.join(if hevc { "hevc.mp4" } else { "avc.mp4" });
        let writer = mp4::Encoder::with_sources(&path, 161, 91, false, false, quality)?;
        for n in 0..12u8 {
            let frame = [n * 10, 120, 190, 255].repeat(161 * 91);
            writer.write(&frame, i64::from(n) * 10_000_000 / 24)?;
        }
        writer.finish()?;
        let decoded = ffmpeg::command()?
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(&path)
            .args(["-pix_fmt", "gray", "-f", "rawvideo", "pipe:1"])
            .output()?;
        let frame_size = 162 * 92;
        let frames = decoded.stdout.chunks_exact(frame_size);
        println!(
            "{}: {} bytes, {} decoded frames",
            path.display(),
            fs::metadata(&path)?.len(),
            frames.len()
        );
        ensure!(decoded.status.success() && frames.len() >= 10 && frames.remainder().is_empty());
        ensure!(frames.clone().next() != frames.last());
    }
    Ok(())
}
