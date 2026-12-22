//! Linear-light sRGB lookup tables for text blending.
//!
//! Blending glyph coverage in linear light avoids the luminance dip and color fringing caused by
//! interpolating gamma-encoded sRGB values directly: dark-on-light and light-on-dark strokes stay
//! optically balanced, and colored or LCD subpixel edges do not darken into muddy halos.

use std::sync::OnceLock;

use super::div255;
use crate::color::{linear_to_srgb, srgb_to_linear};

/// 12-bit linear scale: `4095 * 255` fits in `u32` and round-trips every 8-bit sRGB value
/// losslessly (`from_linear[to_linear[c]] == c` for all `c`).
const SCALE: usize = 4095;

/// Precomputed sRGB ↔ 12-bit linear-light tables (~4.5 KiB, resident in L1 cache).
pub(super) struct SrgbLut {
    to_linear: [u16; 256],
    from_linear: [u8; SCALE + 1],
}

static LUT: OnceLock<SrgbLut> = OnceLock::new();

/// Returns the shared sRGB lookup tables, initializing them on first use.
#[inline]
pub(super) fn lut() -> &'static SrgbLut {
    LUT.get_or_init(SrgbLut::new)
}

impl SrgbLut {
    fn new() -> Self {
        let to_linear = std::array::from_fn(|i| {
            (srgb_to_linear(i as f32 / 255.0) * SCALE as f32).round() as u16
        });
        let from_linear = std::array::from_fn(|i| {
            (linear_to_srgb(i as f32 / SCALE as f32) * 255.0).round() as u8
        });
        Self {
            to_linear,
            from_linear,
        }
    }

    /// Converts an `0xAARRGGBB` color's RGB channels to 12-bit linear values.
    #[inline(always)]
    pub(super) fn rgb(&self, color: u32) -> [u32; 3] {
        [
            u32::from(self.to_linear[((color >> 16) & 0xff) as usize]),
            u32::from(self.to_linear[((color >> 8) & 0xff) as usize]),
            u32::from(self.to_linear[(color & 0xff) as usize]),
        ]
    }

    /// Blends linear `src` over sRGB `dst` with coverage `sa` (`0..=255`) in linear light.
    #[inline(always)]
    pub(super) fn mix(&self, dst: u32, src: [u32; 3], sa: u32) -> u32 {
        self.mix_channels(dst, src, [sa; 3])
    }

    /// Blends linear `src` over sRGB `dst` with per-channel coverage `[ar, ag, ab]` (`0..=255`) in
    /// linear light.
    #[inline(always)]
    pub(super) fn mix_channels(
        &self,
        dst: u32,
        [sr, sg, sb]: [u32; 3],
        [ar, ag, ab]: [u32; 3],
    ) -> u32 {
        let dr = u32::from(self.to_linear[((dst >> 16) & 0xff) as usize]);
        let dg = u32::from(self.to_linear[((dst >> 8) & 0xff) as usize]);
        let db = u32::from(self.to_linear[(dst & 0xff) as usize]);
        let r = u32::from(self.from_linear[div255(sr * ar + dr * (255 - ar)) as usize]);
        let g = u32::from(self.from_linear[div255(sg * ag + dg * (255 - ag)) as usize]);
        let b = u32::from(self.from_linear[div255(sb * ab + db * (255 - ab)) as usize]);
        0xff00_0000 | (r << 16) | (g << 8) | b
    }
}

#[cfg(test)]
mod tests {
    use super::lut;

    #[test]
    fn srgb_lut_round_trips_all_u8_values_and_preserves_linear_midpoint() {
        let lut = lut();
        for c in 0..=255u8 {
            let lin = lut.to_linear[usize::from(c)];
            assert_eq!(lut.from_linear[usize::from(lin)], c);
        }
        // 50% linear blend of black and white is ~188 in sRGB (0.5 physical luminance), not 128.
        let white = lut.rgb(0xffff_ffff);
        let mid = lut.mix(0xff00_0000, white, 128);
        let channel = mid & 0xff;
        assert!(
            (186..=190).contains(&channel),
            "expected ~188, got {channel}"
        );
    }
}
