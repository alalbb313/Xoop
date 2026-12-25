//! Decode selected pixels locally. Decoding alone never opens URLs.
#[cfg(test)]
use anyhow::{Result, ensure};
use image::Pixel;
#[cfg(test)]
use image::RgbaImage;
use rxing::{
    BarcodeFormat, BinaryBitmap, DecodeHints, Luma8Source, common::HybridBinarizer,
    multi::MultipleBarcodeReader, qrcode::cpp_port::QrReader,
};

pub(super) const MAX_CODES: usize = 16;

#[derive(Clone, Debug)]
pub(super) struct Code {
    pub text: String,
    pub center: (f32, f32),
    pub bounds: [f32; 4],
}

// One luminance plane for both passes. Always map detections through the
// actual rounded dimensions of the plane rather than a fixed integer stride.
pub(super) struct ScanImage {
    region: [u32; 4],
    pub width: u32,
    pub height: u32,
    pub luma: Vec<u8>,
}

fn luma(pixel: &[u8]) -> u8 {
    let [l, a] = image::Rgba::from_slice(pixel).to_luma_alpha().0;
    (255 - (255 - u16::from(l)) * u16::from(a) / 255) as u8
}

// Util::scaleBGRA uses four Catmull-Rom taps per axis at pixel
// centers. Precompute columns and never read beyond the selected rectangle.
fn taps(i: u32, from: u32, to: u32) -> [(usize, f32); 4] {
    let x = (i as f32 + 0.5) * from as f32 / to as f32 - 0.5;
    let base = x.floor() as i32;
    let t = x - x.floor();
    let t2 = t * t;
    let t3 = t2 * t;
    let weights = [
        -0.5 * t + t2 - 0.5 * t3,
        1. - 2.5 * t2 + 1.5 * t3,
        0.5 * t + 2. * t2 - 1.5 * t3,
        -0.5 * t2 + 0.5 * t3,
    ];
    std::array::from_fn(|j| {
        (
            (base + j as i32 - 1).clamp(0, from as i32 - 1) as usize,
            weights[j],
        )
    })
}

impl ScanImage {
    pub fn new(bytes: &[u8], pitch: u32, region: [u32; 4]) -> Option<Self> {
        let [left, top, w, h] = region;
        if w < 8
            || h < 8
            || left.checked_add(w)? > pitch
            || u64::from(top.checked_add(h)?) * u64::from(pitch) > (bytes.len() / 4) as u64
        {
            return None;
        }
        let scale = (1920. * 1080. / (w as f64 * h as f64)).sqrt().min(1.);
        let width = ((w as f64 * scale) as u32).max(1);
        let height = ((h as f64 * scale) as u32).max(1);
        let row = |y: usize| {
            let at = ((top as usize + y) * pitch as usize + left as usize) * 4;
            &bytes[at..at + w as usize * 4]
        };
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        if (width, height) == (w, h) {
            for y in 0..height {
                pixels.extend(row(y as usize).chunks_exact(4).map(luma));
            }
        } else {
            let columns: Vec<_> = (0..width).map(|x| taps(x, w, width)).collect();
            for y in 0..height {
                let rows = taps(y, h, height).map(|(i, weight)| (row(i), weight));
                for column in &columns {
                    let mut sum = 0.;
                    for (line, weight) in rows {
                        let mut value = 0.;
                        for &(i, c) in column {
                            value += c * luma(&line[4 * i..4 * i + 4]) as f32;
                        }
                        sum += value * weight;
                    }
                    pixels.push(sum.round() as u8);
                }
            }
        }
        Some(Self {
            region,
            width,
            height,
            luma: pixels,
        })
    }

    pub fn bitmap(&self) -> BinaryBitmap<HybridBinarizer<Luma8Source<'_>>> {
        let source = Luma8Source::new_with_slice(&self.luma, self.width, self.height)
            .expect("validated luminance plane");
        BinaryBitmap::new(HybridBinarizer::new(source))
    }

    pub fn code(&self, text: &str, [x0, y0, x1, y1]: [f32; 4]) -> Option<Code> {
        let [left, top, w, h] = self.region;
        let sx = w as f32 / self.width as f32;
        let sy = h as f32 / self.height as f32;
        let x = (x0 * sx).floor().max(0.);
        let y = (y0 * sy).floor().max(0.);
        let width = (x1 * sx).ceil().min((w - 1) as f32) - x;
        let height = (y1 * sy).ceil().min((h - 1) as f32) - y;
        if text.is_empty() || width <= 0. || height <= 0. {
            return None;
        }
        let x = left as f32 + x;
        let y = top as f32 + y;
        Some(Code {
            text: text.to_owned(),
            center: (x + width * 0.5, y + height * 0.5),
            bounds: [x, y, width, height],
        })
    }

    pub fn qrs(&self, manual: bool) -> Vec<Code> {
        if self.width < 21 || self.height < 21 {
            return Vec::new();
        }
        let hints = DecodeHints {
            PossibleFormats: Some([BarcodeFormat::QR_CODE].into()),
            TryHarder: Some(manual),
            ..Default::default()
        };
        let mut bitmap = self.bitmap();
        let mut hits = Vec::new();
        // The ZXing C++ port reports the four outer corners for every
        // symbol, unlike the generic reader's finder-pattern centers.
        for inverted in [false, true] {
            if inverted {
                if !manual && !hits.is_empty() {
                    break;
                }
                bitmap.invert();
            }
            if let Ok(found) = QrReader.decode_multiple_with_hints(&mut bitmap, &hints) {
                for result in found {
                    if let Some(code) = self.code(
                        result.getText(),
                        bounds(result.getPoints().iter().map(|p| (p.x, p.y))),
                    ) {
                        hits.push(code);
                        if hits.len() == MAX_CODES {
                            return hits;
                        }
                    }
                }
            }
        }
        if hits.is_empty() {
            // Recover low-contrast or damaged finder patterns using the
            // alternative local thresholding implementation.
            let mut image = rqrr::PreparedImage::prepare_from_greyscale(
                self.width as usize,
                self.height as usize,
                |x, y| self.luma[y * self.width as usize + x],
            );
            for grid in image.detect_grids() {
                if let Ok((_, text)) = grid.decode()
                    && let Some(code) = self.code(
                        &text,
                        bounds(grid.bounds.iter().map(|p| (p.x as f32, p.y as f32))),
                    )
                {
                    hits.push(code);
                    if hits.len() == MAX_CODES {
                        break;
                    }
                }
            }
        }
        hits
    }
}

pub(super) fn bounds(points: impl Iterator<Item = (f32, f32)>) -> [f32; 4] {
    points.fold(
        [f32::INFINITY, f32::INFINITY, 0., 0.],
        |[x0, y0, x1, y1], (x, y)| [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
    )
}

#[cfg(test)]
fn scan(bytes: &[u8], width: u32, region: [u32; 4]) -> Vec<Code> {
    ScanImage::new(bytes, width, region).map_or_else(Vec::new, |image| image.qrs(false))
}

#[cfg(test)]
pub(super) fn decode(pixels: &RgbaImage) -> Result<String> {
    let (w, h) = pixels.dimensions();
    let mut found = Vec::new();
    for code in scan(pixels.as_raw(), w, [0, 0, w, h]) {
        if !found.contains(&code.text) {
            found.push(code.text)
        }
    }
    ensure!(!found.is_empty(), "未找到二维码");
    Ok(found.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrcodegen::{QrCode, QrCodeEcc};
    #[test]
    fn only_returns_decoded_text_from_the_selected_image() {
        let text = "https://example.org/#xoop";
        let qr = QrCode::encode_text(text, QrCodeEcc::Medium).unwrap();
        let size = (qr.size() as u32 + 8) * 5;
        let image = RgbaImage::from_fn(size, size, |x, y| {
            let c = if qr.get_module((x / 5) as i32 - 4, (y / 5) as i32 - 4) {
                0
            } else {
                255
            };
            image::Rgba([c, c, c, 255])
        });
        assert_eq!(decode(&image).unwrap(), text);
        let mut desktop = RgbaImage::from_pixel(size * 2, size + 40, image::Rgba([255; 4]));
        image::imageops::overlay(&mut desktop, &image, size.into(), 20);
        let codes = scan(&desktop, size * 2, [size, 20, size, size]);
        assert_eq!(codes.len(), 1);
        assert_eq!(codes[0].text, text);
        assert!((codes[0].center.0 - size as f32 * 1.5).abs() < 4.);
        assert!((codes[0].center.1 - size as f32 * 0.5 - 20.).abs() < 4.);
        assert!(scan(&desktop, size * 2, [0, 0, size, size]).is_empty());
        assert!(decode(&RgbaImage::new(1, 1)).is_err());
        assert!(decode(&RgbaImage::new(320, 220)).is_err());
    }

    #[test]
    fn repeated_payloads_retain_distinct_rectangles_and_inverted_manual_reads() {
        let qr = QrCode::encode_text("same", QrCodeEcc::Medium).unwrap();
        let symbol = |unit: u32| {
            let n = (qr.size() as u32 + 8) * unit;
            RgbaImage::from_fn(n, n, |x, y| {
                let color = if qr.get_module((x / unit) as i32 - 4, (y / unit) as i32 - 4) {
                    0
                } else {
                    255
                };
                image::Rgba([color, color, color, 255])
            })
        };
        let mut scene = RgbaImage::from_pixel(600, 280, image::Rgba([255; 4]));
        let small = symbol(4);
        let mut large = symbol(8);
        image::imageops::overlay(&mut scene, &small, 27, 65);
        image::imageops::overlay(&mut scene, &large, 246, 14);
        let codes = ScanImage::new(&scene, 600, [0, 0, 600, 280])
            .unwrap()
            .qrs(true);
        assert_eq!(codes.len(), 2);
        assert!(codes.iter().all(|c| c.text == "same"));
        assert!(
            codes
                .iter()
                .any(|c| c.bounds[2] < 100. && c.center.0 < 140.)
        );
        assert!(
            codes
                .iter()
                .any(|c| c.bounds[2] > 150. && c.center.0 > 320.)
        );
        image::imageops::invert(&mut large);
        let hits = ScanImage::new(&large, large.width(), [0, 0, large.width(), large.height()])
            .unwrap()
            .qrs(true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].text, "same");
    }

    #[test]
    fn large_subregion_uses_area_limit_and_projects_clipped_bounds_to_original() {
        let mut pixels = RgbaImage::from_pixel(2210, 1210, image::Rgba([255; 4]));
        let qr = QrCode::encode_text("移动", QrCodeEcc::Medium).unwrap();
        for y in 0..qr.size() as u32 * 8 {
            for x in 0..qr.size() as u32 * 8 {
                if qr.get_module((x / 8) as i32, (y / 8) as i32) {
                    pixels.put_pixel(1900 + x, 720 + y, image::Rgba([0, 0, 0, 255]));
                }
            }
        }
        let image = ScanImage::new(&pixels, 2210, [21, 63, 2180, 1100]).unwrap();
        assert!(image.width * image.height <= 1920 * 1080);
        let code = image.code("clip", [-2., -3., 5000., 7000.]).unwrap();
        assert_eq!(code.bounds, [21., 63., 2179., 1099.]);
        let hits = image.qrs(false);
        assert_eq!(hits.len(), 1);
        let delta = qr.size() as f32 * 4.;
        assert!((hits[0].center.0 - 1900. - delta).abs() < 6.);
        assert!((hits[0].center.1 - 720. - delta).abs() < 6.);
        assert_eq!(hits[0].text, "移动");
    }

    #[test]
    fn transparent_pixels_and_invalid_coordinates_do_not_sample_outside_crop() {
        let pixels = RgbaImage::new(15, 14);
        assert!(ScanImage::new(&pixels, 15, [u32::MAX, 0, 8, 8]).is_none());
        assert!(ScanImage::new(&pixels, 15, [0, u32::MAX, 8, 8]).is_none());
        assert!(ScanImage::new(&pixels, 15, [8, 0, 8, 8]).is_none());
        assert!(ScanImage::new(&pixels, 15, [0, 7, 8, 8]).is_none());
        let image = ScanImage::new(&pixels, 15, [7, 6, 8, 8]).unwrap();
        assert_eq!(image.luma, [255; 64]);
    }
}
