//! PP-OCRv6 Tiny and Small share a local native loader.
//! Screenshot pixels and recognition results never leave process memory.
mod ffi;
mod icon;
pub(super) mod models;

use super::{OcrRegion, orientation};
use anyhow::{Result, ensure};
use image::{RgbaImage, imageops};
use std::sync::Mutex;

pub(super) fn supported() -> bool {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma")
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        // Only MSVC x64 builds may enable AVX2 for the entire C runtime.
        // Other targets use the runtime's CPU dispatch.
        true
    }
}

type Output = (String, Vec<Option<OcrRegion>>);
const PAD: u32 = 16;
const BAND: u32 = 1344;
const OVERLAP: u32 = 96;

// Upscale small labels and add a real margin, especially for tightly cropped
// one-line selections. Detection otherwise rounds very short edges to 32px.
fn prepare(src: &RgbaImage, y: u32, height: u32) -> (Vec<u8>, u32, u32) {
    let width = src.width();
    let long = width.max(height);
    // Keep ordinary windows at native resolution. Long screenshots are
    // banded below. Bound exceptional panoramas before allocating buffers.
    let scale = if long < 960 && (height >= width || width.min(height) <= 240) {
        (960. / long as f32).min(3.)
    } else {
        (8192. / long as f32).min(1.)
    };
    let w = (width as f32 * scale).round().max(1.) as u32;
    let h = (height as f32 * scale).round().max(1.) as u32;
    let resized = ((w, h) != (width, height)).then(|| {
        let part = imageops::crop_imm(src, 0, y, width, height);
        imageops::resize(&*part, w, h, imageops::FilterType::Triangle)
    });
    let (pw, ph) = (w + 2 * PAD, h + 2 * PAD);
    let mut bgr = Vec::with_capacity((pw * ph * 3) as usize);
    for row in 0..ph {
        let sy = row.saturating_sub(PAD).min(h - 1);
        for x in 0..pw {
            let sx = x.saturating_sub(PAD).min(w - 1);
            let image::Rgba([r, g, b, a]) = match resized.as_ref() {
                Some(buffer) => buffer[(sx, sy)],
                None => src[(sx, y + sy)],
            };
            if a == 255 {
                bgr.extend_from_slice(&[b, g, r]);
            } else {
                bgr.extend([b, g, r].map(|v| 255 - ((255 - v) as u16 * a as u16 / 255) as u8));
            }
        }
    }
    (bgr, pw, ph)
}

fn icon(text: &str, score: f32, w: f32, h: f32) -> bool {
    let count = text.chars().count();
    let square = (w - h).abs() / w.max(h);
    (count == 1 && square <= 0.35 && score < 0.95)
        || (count <= 2
            && w.max(h) < 48.
            && square <= 0.5
            && score < 0.9
            && !text.chars().any(orientation::cjk))
}

pub(super) fn read(image: &RgbaImage, models: &models::Verified) -> Result<Output> {
    let (width, height) = image.dimensions();
    ensure!(width > 0 && height > 0 && u64::from(width) * u64::from(height) <= 64 * 1024 * 1024);
    // OCR/translation and clipboard indexing can request simultaneous
    // reads. Bound peak workspace and release it after each complete crop.
    static SLOT: Mutex<()> = Mutex::new(());
    let _slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    let mut engine = ffi::Engine::new(models)?;
    let mut rows = Vec::new();
    let mut bounds = Vec::new();
    for start in (0..height).step_by(BAND as usize) {
        let y = start.saturating_sub(OVERLAP);
        let bottom = (start + BAND + OVERLAP).min(height);
        let (bgr, w, h) = prepare(image, y, bottom - y);
        let dx = (w - 2 * PAD) as f32;
        let dy = (h - 2 * PAD) as f32;
        engine.run(&bgr, w, h, |text, score, quad| {
            if text.is_empty()
                || !(0.5..=1.).contains(&score)
                || quad
                    .iter()
                    .flatten()
                    .any(|p| !p.is_finite() || p.abs() > 1.0e6)
            {
                return;
            }
            let [mut left, mut top, mut right, mut base] = [1., height as f32, 0., 0.];
            let points = quad.map(|[x, v]| {
                let x = ((x - PAD as f32) / dx).clamp(0., 1.);
                let v = y as f32 + ((v - PAD as f32) / dy).clamp(0., 1.) * (bottom - y) as f32;
                left = f32::min(left, x);
                right = f32::max(right, x);
                top = f32::min(top, v);
                base = f32::max(base, v);
                (x * width as f32, v)
            });
            // Ownership by line centre prevents a duplicated line in the overlap.
            let center = (top + base) * 0.5;
            if right <= left
                || base <= top
                || center < start as f32
                || center >= (start + BAND) as f32
            {
                return;
            }
            let Some(mut region) = OcrRegion::from_quad(points, (width, height)) else {
                return;
            };
            let mut start = left * width as f32;
            let end = right * width as f32;
            let mut text = text;
            if !region.vertical
                && region.quad.is_none()
                && let Some((label, x)) = icon::label(image, text, [start, top, end, base])
            {
                text = label;
                start = x;
                let pad = (end - start).min(base - top) * 0.15;
                region.bounds[0] = ((start - pad) / width as f32).clamp(0., 1.);
            }
            if icon(text, score, end - start, base - top) {
                return;
            }
            let clean = orientation::tidy(text);
            if clean.is_empty() {
                return;
            }
            rows.push(clean);
            bounds.push(Some(region));
        })?;
    }
    Ok((rows.join("\n"), bounds))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_weak_icon_glyphs_without_dropping_real_short_labels() {
        assert!(icon("T", 0.76, 16., 17.));
        assert!(icon("63", 0.8, 20., 18.));
        assert!(!icon("OK", 0.99, 17., 14.));
        assert!(!icon("设置", 0.84, 33., 16.));
        assert!(!icon("云", 0.99, 16., 16.));
    }
    #[test]
    fn native_scale_bands_read_their_source_rows() {
        let src = RgbaImage::from_fn(800, 600, |_, y| image::Rgba([y as u8, 4, 7, 255]));
        let (bgr, w, h) = prepare(&src, 170, 300);
        assert_eq!((w, h), (832, 332));
        assert_eq!(&bgr[..3], &[7, 4, 170]);
        assert_eq!(&bgr[bgr.len() - 3..], &[7, 4, 469_u32 as u8]);
    }

    #[test]
    fn short_transparent_crops_are_padded_and_converted_to_opaque_bgr() {
        let src = RgbaImage::from_pixel(120, 12, image::Rgba([9, 71, 252, 255]));
        let (bgr, w, h) = prepare(&src, 0, 12);
        assert_eq!((w, h), (392, 68));
        assert_eq!(&bgr[..3], &[252, 71, 9]);
        let (bgr, _, _) = prepare(&RgbaImage::new(1, 1), 0, 1);
        assert!(bgr.iter().all(|&b| b == 255));
    }
}

#[cfg(test)]
#[test]
fn cached_models_read_english_and_chinese_from_a_selected_area() {
    if !supported() {
        return;
    }
    let screen = image::load_from_memory(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/docs/windows-ocr.png"
    )))
    .unwrap()
    .to_rgba8();
    let crop = imageops::crop_imm(&screen, 216, 145, 530, 205).to_image();
    let (text, rects) = read(&crop, &models::fixture()).unwrap();
    assert!(text.contains("文字识别"), "{text}");
    assert!(text.contains("选择文字"), "{text}");
    assert!(
        text.to_ascii_lowercase().contains("original capture"),
        "{text}"
    );
    assert_eq!(rects.len(), text.lines().count());
    assert!(
        rects
            .iter()
            .flatten()
            .map(|r| r.bounds)
            .all(|[l, t, r, b]| 0. <= l && l < r && r <= 1. && 0. <= t && t < b && b <= 1.)
    );
}
