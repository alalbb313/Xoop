//! Shared source-coordinate drawing for capture previews and exported strips.
use super::{Color, Font, Mark, Painter, Point, Rect, Region, RgbaImage, Tool, Ui, View, sk};
use std::cell::RefCell;

thread_local! {
    static TARGET: RefCell<Option<(cpui::Offscreen, cpui::Context)>> = const { RefCell::new(None) };
}

pub(super) fn release_target() {
    drop(TARGET.take());
}

fn color([r, g, b, a]: [u8; 4]) -> Color {
    Color::hex(u32::from_be_bytes([0, r, g, b])).alpha(f32::from(a) / 255.)
}

// Keep the cursor's original hotspot and clip it to the monitor. Normally a
// cursor is 32–64 pixels. Limit unusually large accessibility icons to 128
// samples per axis in the preview; export uses the original RGBA image.
pub(super) fn draw_cursor(p: &mut Painter<'_>, view: View, at: (i32, i32), bmp: &RgbaImage) {
    let (w, h) = bmp.dimensions();
    if w == 0 || h == 0 || w > 1024 || h > 1024 {
        return;
    }
    let step = w.max(h).div_ceil(128);
    let bounds = view.bounds;
    for y in (0..h).step_by(step as usize) {
        let mut x = 0;
        while x < w {
            let rgba = bmp[(x, y)].0;
            let start = x;
            x += step;
            while x < w && bmp[(x, y)].0 == rgba {
                x += step
            }
            if rgba[3] == 0 {
                continue;
            }
            let (left, top) = view.screen((at.0 as f32 + start as f32, at.1 as f32 + y as f32));
            let (right, bottom) = view.screen((
                at.0 as f32 + x.min(w) as f32,
                at.1 as f32 + (y + step).min(h) as f32,
            ));
            let (left, top) = (left.max(bounds.x), top.max(bounds.y));
            let (right, bottom) = (
                right.min(bounds.x + bounds.w),
                bottom.min(bounds.y + bounds.h),
            );
            if right > left && bottom > top {
                p.rect(
                    Rect::new(left, top, right - left, bottom - top),
                    color(rgba),
                );
            }
        }
    }
}

impl Mark {
    pub(super) fn draw_annotation(&self, view: View, p: &mut Painter<'_>) -> bool {
        match self.tool {
            Tool::Text | Tool::Number => {
                if let Some(&at) = self.points.first() {
                    self.paint_label(p, view.screen(at), self.width * view.scale.0);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn raster_annotation(&self, r: Region, top: u32, layer: &mut sk::Pixmap) -> bool {
        let strip = Region {
            x: r.x,
            y: r.y + top,
            w: layer.width(),
            h: layer.height(),
        };
        match self.tool {
            Tool::Text | Tool::Number => self.export_label(strip, layer),
            _ => return false,
        }
        true
    }

    fn paint_label(&self, p: &mut Painter<'_>, (x, y): Point, width: f32) {
        let fill = Color::hex(self.color).alpha(self.alpha() as f32 / 255.);
        if self.tool == Tool::Text {
            self.paint_lines(p, (x, y), width);
            return;
        }
        let radius = width * 4.;
        if self.emoji() {
            self.paint_badge_text(p, (x, y), Font::ui(radius), 0);
            return;
        }
        let mut path = cpui::Path::new();
        if self.style.no_tail {
            path.rounded_rect(
                Rect::new(x - radius, y - radius, radius * 2., radius * 2.),
                radius,
            );
        } else {
            // The pointer replaces the lower 20° of the circle. Use one
            // closed path to avoid seams when the badge is outlined.
            let (cx, cy) = self.center();
            let (u, v) = self.badge_tip();
            let scale = width / self.width;
            let direction = (v - cy).atan2(u - cx);
            let steps = (radius.sqrt() * 10.).clamp(36., 180.) as usize;
            path.move_to(x + (u - cx) * scale, y + (v - cy) * scale);
            for i in 0..=steps {
                let t = direction + (10. + 340. * i as f32 / steps as f32).to_radians();
                path.line_to(x + radius * t.cos(), y + radius * t.sin());
            }
            path.close();
        }
        let ink = if self.style.hollow {
            p.stroke_path(
                &path,
                cpui::StrokeStyle::new((2. * width / self.width).max(1.)),
                fill,
            );
            self.color
        } else {
            p.fill_path(&path, cpui::FillRule::NonZero, fill);
            0xffffff
        };
        let mut font = Font::ui(radius);
        let measure = p.measure(font, &self.label);
        if measure > radius * 1.62 {
            font = Font::ui(font.size * radius * 1.62 / measure);
        }
        self.paint_badge_text(p, (x, y), font, ink);
    }

    fn export_label(&self, strip: Region, layer: &mut sk::Pixmap) {
        if self.points.is_empty() {
            return;
        };
        if self.label.is_empty() {
            return;
        }
        let (left, top, right, bottom) = if self.tool == Tool::Number {
            let bounds = self.badge_extent();
            (
                bounds.x - 3.,
                bounds.y - 3.,
                bounds.right() + 3.,
                bounds.bottom() + 3.,
            )
        } else {
            let r = self.text_extent();
            let pad = self.width * 3. + 16.;
            (r.x - pad, r.y - pad, r.right() + pad, r.bottom() + pad)
        };
        let left = left.floor() as u32;
        let top = top.floor() as u32;
        let right = (right.ceil() as u32).min(strip.x + strip.w);
        let bottom = (bottom.ceil() as u32).min(strip.y + strip.h);
        if left.max(strip.x) >= right || top.max(strip.y) >= bottom {
            return;
        }
        let mut stamp = Label(self.clone());
        // Keep the tiles aligned to this label across crops and strips.
        // That gives CPUI identical glyph origins on both sides of a seam.
        const W: u32 = 512;
        const H: u32 = 128;
        let left = left + strip.x.saturating_sub(left) / W * W;
        let top = top + strip.y.saturating_sub(top) / H * H;
        TARGET.with_borrow_mut(|state| {
            if state.is_none() {
                *state = cpui::Offscreen::new_transparent(W as f32, H as f32, 1.)
                    .ok()
                    .map(|target| (target, cpui::Context::new(cpui::Theme::dark())));
            }
            let Some((canvas, context)) = state else {
                return;
            };
            for dy in (top..bottom).step_by(H as usize) {
                for dx in (left..right).step_by(W as usize) {
                    for (dst, &(sx, sy)) in stamp.0.points.iter_mut().zip(&self.points) {
                        *dst = (sx - dx as f32, sy - dy as f32);
                    }
                    context.frame(canvas, &mut stamp);
                    let snapshot = canvas.snapshot();
                    let (w, h) = (W.min(right - dx), H.min(bottom - dy));
                    let Some(mut tile) = sk::Pixmap::new(w, h) else {
                        return;
                    };
                    // CPUI transparent snapshots are premultiplied AARRGGBB.
                    // tiny-skia expects premultiplied RGBA, so change only
                    // the channel order, including for antialiased glyphs.
                    for (dst, src) in tile
                        .data_mut()
                        .chunks_exact_mut(w as usize * 4)
                        .zip(snapshot.pixels.chunks_exact(W as usize))
                    {
                        for (out, &pixel) in dst.chunks_exact_mut(4).zip(src) {
                            let [a, r, g, b] = pixel.to_be_bytes();
                            out.copy_from_slice(&[r, g, b, a]);
                        }
                    }
                    layer.draw_pixmap(
                        dx as i32 - strip.x as i32,
                        dy as i32 - strip.y as i32,
                        tile.as_ref(),
                        &sk::PixmapPaint::default(),
                        sk::Transform::identity(),
                        None,
                    );
                }
            }
        });
    }
}

struct Label(Mark);
impl cpui::App for Label {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let (w, h) = ui.window_size();
        ui.canvas(w, h)
            .paint(|p| self.0.paint_label(p, self.0.points[0], self.0.width));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const CROP: Region = Region {
        x: 7,
        y: 6,
        w: 112,
        h: 68,
    };

    fn mark(tool: Tool, label: &str) -> Mark {
        Mark {
            type_style: Default::default(),
            opacity: None,
            style: Default::default(),
            highlight: Default::default(),
            angle: 0.,
            tool,
            color: 0xd32316,
            width: 4.,
            ticks: Vec::new(),
            seed: 0,
            points: vec![(28., 32.)],
            label: label.into(),
        }
    }

    fn raster(mark: &Mark, rows: u32) -> RgbaImage {
        let mut pixels = Vec::new();
        for top in (0..CROP.h).step_by(rows as usize) {
            let mut strip = sk::Pixmap::new(CROP.w, rows.min(CROP.h - top)).unwrap();
            assert!(mark.raster_annotation(CROP, top, &mut strip));
            pixels.extend(strip.take());
        }
        RgbaImage::from_raw(CROP.w, CROP.h, pixels).unwrap()
    }

    #[test]
    fn closing_last_editor_releases_export_target_and_reopening_preserves_pixels() {
        let mut label = mark(Tool::Text, "Xoop");
        label.angle = 0.1;
        let session = crate::desktop::board::DrawingSession;
        let first = raster(&label, 9);
        assert!(TARGET.with_borrow(Option::is_some));
        drop(session);
        assert!(TARGET.with_borrow(Option::is_none));
        let _reopened = crate::desktop::board::DrawingSession;
        assert_eq!(raster(&label, 9), first);
    }

    #[test]
    fn serial_pointer_and_outline_are_exported_across_strips() {
        let mut m = mark(Tool::Number, "1");
        assert!(m.number_hit((28., 51.), 0.));
        m.points.push((90., 32.));
        assert!(m.number_hit((75., 32.), 0.));
        assert!(!m.number_hit((75., 36.), 0.));
        let with_tail = raster(&m, 9);
        assert_eq!(with_tail, raster(&m, CROP.h));
        assert!(with_tail[(60, 26)][3] > 0);
        m.style.no_tail = true;
        let round = raster(&m, 9);
        assert_eq!(round[(60, 26)][3], 0);
        assert_eq!(round[(10, 26)][3], 255);
        m.style.hollow = true;
        assert_eq!(raster(&m, 9)[(10, 26)][3], 0);
    }

    #[test]
    fn text_and_number_keep_channel_order_and_antialiasing_across_strips() {
        for mark in [mark(Tool::Text, "Xoop"), mark(Tool::Number, "12")] {
            let image = raster(&mark, CROP.h);
            assert_eq!(image, raster(&mark, 9));
            assert!(image.pixels().any(|px| px.0 == [211, 35, 22, 255]));
            assert!(image.pixels().any(|px| px[3] > 0 && px[3] < 255));
            assert_eq!(image[(0, 0)][3], 0);
            if mark.tool == Tool::Number {
                assert!(
                    image
                        .pixels()
                        .any(|px| px[0] > 230 && px[1] > 230 && px[2] > 230)
                );
            }
        }
    }

    #[test]
    fn styled_multiline_text_exports_across_rotation_and_strip_boundaries() {
        let mut m = mark(Tool::Text, "Xoop\nY");
        m.points[0] = (18., 14.);
        m.type_style.bold = true;
        m.type_style.italic = true;
        m.type_style.stroke = true;
        m.type_style.underline = true;
        m.angle = 0.25;
        assert!(m.text_rect().h >= 55.);
        let a = raster(&m, 9);
        assert_eq!(a, raster(&m, CROP.h));
        assert!(a.pixels().any(|px| px[3] > 0 && px[1] > 200));
    }
    #[test]
    fn cursor_preview_clips_partial_hotspot_and_preserves_alpha() {
        struct Preview(RgbaImage);
        impl cpui::App for Preview {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let view = View {
                    bounds: Rect::new(5., 5., 10., 10.),
                    scale: (2., 2.),
                };
                ui.canvas(20., 20.)
                    .paint(|p| draw_cursor(p, view, (-1, 0), &self.0));
            }
        }
        let mut bmp = RgbaImage::from_pixel(3, 2, Rgba([255, 0, 0, 255]));
        bmp[(1, 0)] = Rgba([0, 255, 0, 128]);
        let mut canvas = cpui::Offscreen::new_transparent(20., 20., 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::dark());
        context.frame(&mut canvas, &mut Preview(bmp));
        let pixels = &canvas.snapshot().pixels;
        assert_eq!(pixels[5 * 20 + 4], 0);
        assert_eq!(pixels[5 * 20 + 5] >> 24, 128);
        assert_eq!(pixels[5 * 20 + 8], 0xffff0000);
    }
}
