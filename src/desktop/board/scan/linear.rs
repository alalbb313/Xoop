//! QR-first for automatic discovery. A manual pass includes the seven
//! one-dimensional formats supported by the reference, in either orientation.
use super::*;
use rxing::{
    BarcodeFormat as Format, DecodeHints,
    multi::{GenericMultipleBarcodeReader, MultipleBarcodeReader},
    oned::MultiFormatOneDReader,
};

pub(super) fn detect(bytes: &[u8], pitch: u32, region: [u32; 4], manual: bool) -> Vec<Code> {
    let Some(image) = qr::ScanImage::new(bytes, pitch, region) else {
        return Vec::new();
    };
    let mut hits = image.qrs(manual);
    if hits.is_empty() || manual && hits.len() < qr::MAX_CODES {
        let formats = [
            Format::EAN_13,
            Format::EAN_8,
            Format::UPC_A,
            Format::UPC_E,
            Format::CODE_128,
            Format::CODE_39,
            Format::ITF,
        ];
        let hints = DecodeHints {
            PossibleFormats: Some(formats.into()),
            TryHarder: Some(manual),
            ..Default::default()
        };
        let mut reader = GenericMultipleBarcodeReader::new(MultiFormatOneDReader::new(&hints));
        if let Ok(found) = reader.decode_multiple_with_hints(&mut image.bitmap(), &hints) {
            for result in found {
                let box_ = qr::bounds(result.getPoints().iter().map(|p| (p.x, p.y)));
                if let Some(rect) = bar_extent(&image, box_)
                    && let Some(code) = image.code(result.getText(), rect)
                {
                    hits.push(code);
                    if hits.len() == qr::MAX_CODES {
                        break;
                    }
                }
            }
        }
    }
    hits.sort_by(|a, b| {
        a.bounds[1]
            .total_cmp(&b.bounds[1])
            .then_with(|| a.bounds[0].total_cmp(&b.bounds[0]))
    });
    hits
}

// A 1D decoder returns a scanline, not a rectangle. Trace its bar pattern to
// both edges so the badge and result card anchor at the actual symbol, and a
// large barcode competes fairly with QR codes for manual selection.
fn bar_extent(image: &qr::ScanImage, [x0, y0, x1, y1]: [f32; 4]) -> Option<[f32; 4]> {
    let horizontal = x1 - x0 >= y1 - y0;
    let (a, b, mid, length, rows) = if horizontal {
        (x0, x1, y0, image.width, image.height)
    } else {
        (y0, y1, x0, image.height, image.width)
    };
    let first = a.max(0.) as u32;
    let last = (b.ceil() as u32).min(length);
    let mid = mid.round() as u32;
    if mid >= rows || last.saturating_sub(first) < 8 {
        return None;
    }
    let at = |i: u32, j: u32| {
        let (x, y) = if horizontal { (i, j) } else { (j, i) };
        image.luma[(y * image.width + x) as usize]
    };
    let stride = ((last - first) / 160).max(1) as usize;
    let pattern: Vec<_> = (first..last)
        .step_by(stride)
        .map(|i| (i, at(i, mid)))
        .collect();
    let matches = |j| {
        let mut mismatches = 0;
        for &(i, value) in &pattern {
            if at(i, j).abs_diff(value) > 48 {
                mismatches += 1;
                if mismatches * 5 > pattern.len() {
                    return false;
                }
            }
        }
        true
    };
    let mut start = mid;
    let mut end = mid;
    while start > 0 && matches(start - 1) {
        start -= 1;
    }
    while end + 1 < rows && matches(end + 1) {
        end += 1;
    }
    if start == end {
        return None;
    }
    Some(if horizontal {
        [a, start as f32, b, end as f32]
    } else {
        [start as f32, a, end as f32, b]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ean8() -> RgbaImage {
        // EAN-8 96385074, including the checksum and quiet zones.
        let modules = "1010001011010111101111010110111010101001110111001010001001011100101";
        RgbaImage::from_fn(540, 180, |x, y| {
            let dark = (40..140).contains(&y)
                && (120..388).contains(&x)
                && modules.as_bytes()[((x - 120) / 4) as usize] == b'1';
            let c = if dark { 0 } else { 255 };
            Rgba([c, c, c, 255])
        })
    }

    #[test]
    fn ean8_from_a_subregion_is_returned_in_desktop_coordinates() {
        let image = ean8();
        let hits = detect(image.as_raw(), 540, [40, 20, 430, 140], true);
        assert!(hits.iter().any(|c| c.text == "96385074"
            && (c.center.0 - 254.).abs() < 10.
            && (c.center.1 - 90.).abs() < 1.
            && c.bounds[3] >= 98.));
    }

    #[test]
    fn manual_rotation_returns_the_full_vertical_barcode_in_source_coordinates() {
        let image = image::imageops::rotate90(&ean8());
        let hits = detect(&image, 180, [20, 40, 140, 430], true);
        let hit = hits.iter().find(|h| h.text == "96385074").unwrap();
        assert!((hit.center.0 - 90.).abs() < 1. && (hit.center.1 - 254.).abs() < 10.);
        assert!(hit.bounds[2] >= 98. && hit.bounds[3] > 230.);
    }

    #[test]
    fn automatic_qr_first_and_manual_mixed_symbols_keep_separate_anchors() {
        use qrcodegen::{QrCode, QrCodeEcc};
        let qr = QrCode::encode_text("xoop", QrCodeEcc::Medium).unwrap();
        let mut image = ean8();
        for y in 0..qr.size() as u32 * 4 {
            for x in 0..qr.size() as u32 * 4 {
                if qr.get_module((x / 4) as i32, (y / 4) as i32) {
                    image.put_pixel(430 + x, 18 + y, Rgba([0, 0, 0, 255]));
                }
            }
        }
        let auto = detect(&image, 540, [0, 0, 540, 180], false);
        assert_eq!(auto.len(), 1);
        assert_eq!(auto[0].text, "xoop");
        let manual = detect(&image, 540, [0, 0, 540, 180], true);
        assert_eq!(
            manual
                .iter()
                .map(|hit| hit.text.as_str())
                .collect::<Vec<_>>(),
            ["xoop", "96385074"]
        );
        assert!(
            manual[0].bounds[2] * manual[0].bounds[3] < manual[1].bounds[2] * manual[1].bounds[3]
        );
    }
}
