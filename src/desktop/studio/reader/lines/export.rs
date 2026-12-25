//! WinCap::captureTranslatedView copies just the selected viewport. Render
//! the same scroll position offscreen without picking up other windows.
use super::*;

struct Strip {
    source: Bitmap,
    document: Document,
    top: f32,
}

impl cpui::App for Strip {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let (w, h) = ui.window_size();
        let crop = self.source.size().1 as f32;
        let top = self.top;
        ui.container(Style::stack().fill()).children(|ui| {
            ui.container(Style::row().absolute().left(0.).top(-top).size(w, crop))
                .children(|ui| {
                    ui.image(&self.source).size(w, crop);
                });
            ui.container(Style::row().absolute().left(0.).top(0.).size(w, h))
                .children(|ui| {
                    ui.canvas(w, h)
                        .paint(|p| self.document.draw_slice(p, 1000., "", (w, crop), top, 1.));
                });
        });
    }
}

fn rgba(pixel: u32) -> [u8; 4] {
    // Offscreen snapshots are premultiplied; image buffers use straight alpha.
    let [a, r, g, b] = pixel.to_be_bytes();
    if a == 255 || a == 0 {
        return [r, g, b, a];
    }
    let alpha = u32::from(a);
    let channel = |c: u8| ((u32::from(c) * 255 + alpha / 2) / alpha).min(255) as u8;
    [channel(r), channel(g), channel(b), a]
}

impl Document {
    pub(in crate::desktop::studio::reader) fn composite(
        &self,
        source: &Bitmap,
    ) -> Option<RgbaImage> {
        let (w, h) = source.size();
        if !(1..=64_000_000).contains(&(u64::from(w) * u64::from(h))) {
            return None;
        }
        let mut document = self.clone();
        document.marquee = None;
        document.caret = None;
        for row in &mut document.rows {
            row.selection = None;
            // Screen font measurements may have been taken at another DPI.
            row.stops.clear();
        }
        let mut strip = Strip {
            source: source.clone(),
            document,
            top: 0.,
        };
        // A single, reusable CPUI target bounds working memory on long crops.
        // Text uses global coordinates across strip edges, including baselines
        // that straddle two frames.
        let rows = h.min(2048).min((2_000_000 / w).max(1));
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(w as usize * h as usize * 4).ok()?;
        let mut frame =
            cpui::Offscreen::with_fonts(w as f32, rows as f32, 1., &crate::desktop::ocr_fonts())
                .ok()?
                .transparent(true);
        let mut context = cpui::Context::new(cpui::Theme::light());
        for top in (0..h).step_by(rows as usize) {
            strip.top = top as f32;
            frame.invalidate();
            context.frame(&mut frame, &mut strip);
            let snap = frame.snapshot();
            if (w, rows) != (snap.width, snap.height) {
                return None;
            }
            let n = (h - top).min(rows) as usize * w as usize;
            pixels.extend(snap.pixels[..n].iter().copied().flat_map(rgba));
        }
        RgbaImage::from_raw(w, h, pixels)
    }
}
