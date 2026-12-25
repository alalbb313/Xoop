//! Coordinate transforms and scRGB conversion for mapped desktop surfaces.
//! Desktop coordinates are signed; texture coordinates are always local.
use super::super::intersect_rect;

pub(super) type Rect = [i32; 4];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Patch {
    pub source: Rect,
    pub dest: [usize; 4],
}

impl Patch {
    pub fn new(request: Rect, output: [i32; 2], monitor: Rect) -> Option<Self> {
        let source @ [x, y, w, h] = intersect_rect(request, monitor)?;
        // Round shared edges, never individual widths: a seam must map to
        // exactly one column even if an MP4/GIF is scaled down.
        let edge = |value: i32, i: usize| {
            let n = i64::from(request[i + 2]);
            (((i64::from(value) - i64::from(request[i])) * i64::from(output[i]) + n / 2) / n)
                as usize
        };
        let (left, top) = (edge(x, 0), edge(y, 1));
        let (right, bottom) = (edge(x.checked_add(w)?, 0), edge(y.checked_add(h)?, 1));
        (right > left && bottom > top).then_some(Self {
            source,
            dest: [left, top, right - left, bottom - top],
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rotation {
    Normal,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Rotation {
    pub fn resolve(self, [sw, sh]: [usize; 2], [dw, dh]: [usize; 2]) -> Option<Self> {
        if sw == 0 || sh == 0 {
            return None;
        }
        if (sw, sh) == (dw, dh) {
            // Some drivers return a portrait texture already rotated.
            return Some(if self == Self::Half {
                Self::Half
            } else {
                Self::Normal
            });
        }
        (matches!(self, Self::Quarter | Self::ThreeQuarters) && (sw, sh) == (dh, dw))
            .then_some(self)
    }

    fn source(self, x: usize, y: usize, w: usize, h: usize) -> (usize, usize) {
        match self {
            Self::Normal => (x, y),
            Self::Quarter => (y, h - 1 - x),
            Self::Half => (w - 1 - x, h - 1 - y),
            Self::ThreeQuarters => (w - 1 - y, x),
        }
    }
}

// Decode binary16 without an F16C requirement. Only this table construction
// uses floating-point exponentiation; each 4K frame uses byte lookups.
fn linear(h: u16) -> f32 {
    let exp = (h >> 10) & 31;
    let mantissa = u32::from(h & 1023);
    if h & 0x8000 != 0 {
        return 0.;
    }
    match exp {
        0 => mantissa as f32 / 16_777_216.,
        31 if mantissa != 0 => 0.,
        31 => f32::INFINITY,
        _ => f32::from_bits(((u32::from(exp) + 112) << 23) | (mantissa << 13)),
    }
}
pub(super) fn lut(white_level: u32) -> Box<[u8]> {
    // Windows SDRWhiteLevel is in thousandths of the scRGB 80-nit reference.
    let inv = if white_level > 12 {
        1000. / white_level as f32
    } else {
        1.
    };
    (0..=u16::MAX)
        .map(|h| {
            let v = (linear(h) * inv).min(1.);
            let encoded = if v <= 0.0031308 {
                12.92 * v
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            };
            (encoded * 255.).round() as u8
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) enum Encoding<'a> {
    Bgra8,
    ScRgb(&'a [u8]),
}
impl Encoding<'_> {
    pub fn bytes(self) -> usize {
        match self {
            Self::Bgra8 => 4,
            Self::ScRgb(_) => 8,
        }
    }
    #[inline]
    fn bgra(self, p: &[u8]) -> [u8; 4] {
        match self {
            Self::Bgra8 => [p[0], p[1], p[2], 255],
            Self::ScRgb(lut) => {
                let c = |i: usize| lut[u16::from_le_bytes([p[i], p[i + 1]]) as usize];
                [c(4), c(2), c(0), 255]
            }
        }
    }
    fn visible(self, p: &[u8]) -> bool {
        match self {
            Self::Bgra8 => p[..3].iter().any(|&v| v > 8),
            Self::ScRgb(_) => p[..6]
                .chunks_exact(2)
                .any(|v| linear(u16::from_le_bytes([v[0], v[1]])) > 0.001),
        }
    }
}

pub(super) struct Surface<'a> {
    pub rows: Vec<&'a [u8]>,
    pub width: usize,
    pub encoding: Encoding<'a>,
    pub rotation: Rotation,
}

impl Surface<'_> {
    // Check the whole output, not the selected rectangle. A black crop can
    // be valid while a new DXGI session's first all-black frame is not.
    pub fn blank(&self) -> bool {
        let col = (self.width / 128).max(1);
        let row = (self.rows.len() / 64).max(1);
        self.rows.iter().step_by(row).all(|line| {
            !line
                .chunks_exact(self.encoding.bytes())
                .step_by(col)
                .any(|p| self.encoding.visible(p))
        })
    }

    pub fn copy(&self, monitor: Rect, patch: Patch, target: &mut [u8], pitch: usize) -> Option<()> {
        let encoding = self.encoding;
        let bytes = encoding.bytes();
        let [left, top, w, h] = patch.dest;
        let [x, y, sw, sh] = patch.source;
        let (sw, sh) = (sw as usize, sh as usize);
        let x = usize::try_from(x.checked_sub(monitor[0])?).ok()?;
        let y = usize::try_from(y.checked_sub(monitor[1])?).ok()?;
        let (mw, mh) = (monitor[2] as usize, monitor[3] as usize);
        let rotation = self
            .rotation
            .resolve([self.width, self.rows.len()], [mw, mh])?;
        if x + sw > mw
            || y + sh > mh
            || self.rows.iter().any(|r| r.len() < self.width * bytes)
            || (left + w) * 4 > pitch
            || (top + h) * pitch > target.len()
        {
            return None;
        }
        // No resampling for screenshots. Only copy the requested scanlines.
        if rotation == Rotation::Normal && (sw, sh) == (w, h) {
            for (row, src) in self.rows[y..y + h].iter().enumerate() {
                let offset = (top + row) * pitch + left * 4;
                let dst = &mut target[offset..offset + w * 4];
                let src = &src[x * bytes..(x + w) * bytes];
                match encoding {
                    Encoding::Bgra8 => {
                        dst.copy_from_slice(src);
                        for px in dst.chunks_exact_mut(4) {
                            px[3] = 255;
                        }
                    }
                    Encoding::ScRgb(_) => {
                        for (dst, src) in dst.chunks_exact_mut(4).zip(src.chunks_exact(8)) {
                            dst.copy_from_slice(&encoding.bgra(src));
                        }
                    }
                }
            }
            return Some(());
        }
        // Select pixel centers directly in the mapped surface; recording a
        // large desktop never requires a full-size intermediate CPU image.
        let sample = |i: usize, from: usize, to: usize| ((2 * i + 1) * from) / (2 * to);
        let columns: Vec<_> = (0..w).map(|i| x + sample(i, sw, w)).collect();
        for row in 0..h {
            let offset = (top + row) * pitch + left * 4;
            let ty = y + sample(row, sh, h);
            for (&tx, dst) in columns
                .iter()
                .zip(target[offset..offset + w * 4].chunks_exact_mut(4))
            {
                let (sx, sy) = rotation.source(tx, ty, self.width, self.rows.len());
                dst.copy_from_slice(&encoding.bgra(&self.rows[sy][sx * bytes..]));
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fp16_uses_windows_white_and_clamps_out_of_range_values() {
        let standard = lut(1000);
        let bright = lut(2500); // SDR reference on a 200-nit desktop
        assert_eq!(standard[0x3c00], 255);
        assert_eq!(standard[0x3800], 188);
        assert_eq!(bright[0x3c00], 170);
        assert_eq!(bright[0x4100], 255);
        assert_eq!(bright[0x7c00], 255);
        assert_eq!(bright[0x7fff], 0);
        assert_eq!(bright[0xfc00], 0);
        assert_eq!(bright[0xbc00], 0);
        assert_eq!(linear(1), 2f32.powi(-24));
        assert_eq!(linear(0x0400), 2f32.powi(-14));
        assert_eq!(standard, lut(0));
    }
    #[test]
    fn landscape_portrait_and_inverted_bgra_honor_pitch_and_opaque_alpha() {
        let row1 = [1, 0, 9, 0, 2, 0, 9, 0, 3, 0, 9, 0, 201, 201, 201, 201];
        let row2 = [4, 0, 9, 0, 5, 0, 9, 0, 6, 0, 9, 0, 202, 202, 202, 202];
        for (rotation, w, h, expected) in [
            (Rotation::Normal, 3, 2, [1, 2, 3, 4, 5, 6]),
            (Rotation::Quarter, 2, 3, [4, 1, 5, 2, 6, 3]),
            (Rotation::Half, 3, 2, [6, 5, 4, 3, 2, 1]),
            (Rotation::ThreeQuarters, 2, 3, [3, 6, 2, 5, 1, 4]),
            (Rotation::Quarter, 3, 2, [1, 2, 3, 4, 5, 6]),
        ] {
            let frame = Surface {
                rows: vec![&row1[..12], &row2[..12]],
                width: 3,
                encoding: Encoding::Bgra8,
                rotation,
            };
            let rect = [-200, 90, w, h];
            let mut out = [0; 24];
            let patch = Patch::new(rect, [w, h], rect).unwrap();
            frame.copy(rect, patch, &mut out, w as usize * 4).unwrap();
            for (p, e) in out.chunks_exact(4).zip(expected) {
                assert_eq!(p, [e, 0, 9, 255]);
            }
            assert!(!frame.blank());
        }
    }
    #[test]
    fn portrait_fp16_selection_has_eight_byte_stride_and_keeps_real_black_areas() {
        let table = lut(2000);
        let row1 = [0u16, 0, 0, 0x3c00, 0x3c00, 0x3800, 0, 0x3c00, 0, 0, 0, 0];
        let row2 = [0u16, 0, 0, 0x3c00, 0, 0, 0x4000, 0x3c00, 0, 0, 0, 0];
        let bytes = |row: [u16; 12]| {
            row.into_iter()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let (row1, row2) = (bytes(row1), bytes(row2));
        let surface = Surface {
            rows: vec![&row1, &row2],
            width: 3,
            encoding: Encoding::ScRgb(&table),
            rotation: Rotation::Quarter,
        };
        let monitor = [-2, -1, 2, 3];
        let crop = [-2, 0, 2, 2];
        let mut out = [1; 16];
        surface
            .copy(
                monitor,
                Patch::new(crop, [2, 2], monitor).unwrap(),
                &mut out,
                8,
            )
            .unwrap();
        assert_eq!(
            out,
            [255, 0, 0, 255, 0, 137, 188, 255, 0, 0, 0, 255, 0, 0, 0, 255]
        );
        assert!(!surface.blank());
        let dark = [0; 24];
        assert!(
            Surface {
                rows: vec![&dark],
                width: 3,
                encoding: Encoding::ScRgb(&table),
                rotation: Rotation::Normal
            }
            .blank()
        );
        assert!(
            Surface {
                rows: vec![&[8, 7, 0, 255]],
                width: 1,
                encoding: Encoding::Bgra8,
                rotation: Rotation::Normal
            }
            .blank()
        );
    }

    #[test]
    fn a_scaled_recording_straddling_negative_desktop_coordinates_has_one_shared_edge() {
        let request = [-2577, 22, 4500, 1600];
        let output = [1600, 569];
        let a = Patch::new(request, output, [-3000, 0, 3000, 1800]).unwrap();
        let b = Patch::new(request, output, [0, 0, 2000, 1800]).unwrap();
        assert_eq!(a.source, [-2577, 22, 2577, 1600]);
        assert_eq!(b.source, [0, 22, 1923, 1600]);
        assert_eq!(a.dest[0] + a.dest[2], b.dest[0]);
        assert_eq!(b.dest[0] + b.dest[2], 1600);
        assert_eq!(a.dest[3], 569);
        assert!(Patch::new(request, output, [2000, 0, 100, 100]).is_none());
        assert!(
            Rotation::Quarter
                .resolve([800, 600], [1920, 1080])
                .is_none()
        );
    }
}
