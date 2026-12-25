//! CPUI uses a font stack per surface. Cache the selected family for both
//! measurement and offscreen labels so a different family never changes
//! the toolbar's own UI font.
use super::*;
use std::cell::RefCell;

thread_local! {
    static METRICS: RefCell<Vec<(Option<usize>, cpui::FontSystem)>> = const { RefCell::new(Vec::new()) };
    static TILES: RefCell<Vec<(Line, String, sk::Pixmap)>> = const { RefCell::new(Vec::new()) };
}

pub(in crate::desktop::board) fn release_glyphs() {
    drop(TILES.take());
    drop(METRICS.take());
}

fn fonts(id: Option<usize>) -> cpui::FontSet {
    let mut set = crate::desktop::ocr_fonts();
    if let Some(name) = id.and_then(family) {
        set.ui.push(cpui::FontSpec::Name(name.to_owned()))
    }
    set
}
fn metrics(id: Option<usize>) -> Option<cpui::FontSystem> {
    METRICS.with_borrow_mut(|systems| {
        if let Some((_, f)) = systems.iter().find(|(i, _)| *i == id) {
            return Some(f.clone());
        }
        let f = cpui::FontSystem::new(&fonts(id)).ok()?;
        if systems.len() >= 4 {
            systems.remove(0);
        }
        systems.push((id, f.clone()));
        Some(f)
    })
}
pub(super) fn measure(id: Option<usize>, font: Font, text: &str) -> f32 {
    metrics(id).map_or_else(
        || font.size * text.chars().count() as f32,
        |f| f.measure(font, text),
    )
}
pub(super) fn index_at(mark: &Mark, line: &str, x: f32) -> usize {
    let font = mark.type_style.font(mark.width * 6.);
    metrics(mark.type_style.font).map_or(0, |f| {
        f.index_at(font, line, cpui::TextDirection::of(line), x)
    })
}
pub(in crate::desktop::board) fn center(r: Rect) -> Point {
    (r.x + r.w * 0.5, r.y + r.h * 0.5)
}
impl Mark {
    pub(in crate::desktop::board) fn line_width(&self, line: &str) -> f32 {
        measure(
            self.type_style.font,
            self.type_style.font(self.width * 6.),
            line,
        )
    }
    pub(in crate::desktop::board) fn text_rect(&self) -> Rect {
        let (x, y) = self.points[0];
        let mut lines = 0;
        let mut w = 0f32;
        for line in self.label.split('\n') {
            lines += 1;
            w = w.max(self.line_width(line));
        }
        Rect::new(x, y, w.max(1.), lines as f32 * self.width * 7.5)
    }
    pub(in crate::desktop::board) fn text_hit(&self, p: Point, t: f32) -> bool {
        let r = self.text_rect();
        inside(r.inset(-t, -t), editing::rotate(p, center(r), -self.angle))
    }
    pub(in crate::desktop::board) fn text_extent(&self) -> Rect {
        let r = self.text_rect();
        let (x, y) = center(r);
        let (s, c) = self.angle.sin_cos();
        let w = r.w * c.abs() + r.h * s.abs();
        let h = r.w * s.abs() + r.h * c.abs();
        Rect::new(x - w * 0.5, y - h * 0.5, w, h)
    }
    pub(in crate::desktop::board) fn paint_lines(
        &self,
        p: &mut Painter<'_>,
        at: Point,
        width: f32,
    ) {
        let s = self.type_style;
        let scale = width / self.width;
        let size = width * 6.;
        let r = self.text_rect();
        let origin = (at.0 + r.w * scale / 2., at.1 + r.h * scale / 2.);
        let format = Line {
            font: s.font(size),
            id: s.font,
            ink: self.color,
            alpha: self.alpha(),
            underline: s.underline,
            stroke: s.stroke.then_some((
                s.stroke_rgb,
                s.stroke_opacity,
                s.stroke_width as f32 * scale,
            )),
            angle: self.angle,
            density: 1.,
        };
        for (i, t) in self.label.split('\n').enumerate() {
            if t.is_empty() {
                continue;
            }
            let x = at.0 + self.line_width(t) * scale * 0.5;
            let y = at.1 + (i as f32 + 0.5) * size * 1.25;
            format.draw(p, t, editing::rotate((x, y), origin, self.angle));
        }
    }
    pub(in crate::desktop::board) fn paint_badge_text(
        &self,
        p: &mut Painter<'_>,
        at: Point,
        font: Font,
        ink: u32,
    ) {
        Line {
            font,
            id: None,
            ink,
            alpha: self.alpha(),
            underline: false,
            stroke: None,
            angle: self.angle,
            density: 1.,
        }
        .draw(p, &self.label, at);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Line {
    font: Font,
    id: Option<usize>,
    ink: u32,
    alpha: u8,
    underline: bool,
    stroke: Option<(u32, u8, f32)>,
    angle: f32,
    density: f32,
}
// A tilted OCR row uses the same CPUI glyph rasterizer as rotated
// annotations. Tint at submission so the reveal animation and selection
// don't invalidate glyph tiles on every frame.
pub(in crate::desktop) fn draw_ocr_run(
    p: &mut Painter<'_>,
    font: Font,
    text: &str,
    center: Point,
    (angle, density): (f32, f32),
    ink: Color,
    opacity: f32,
) {
    if text.is_empty() {
        return;
    }
    // A very long diagonal row can exceed the tile allocation limit even
    // with a small font. Split before allocating, preserving the baseline.
    let width = p.measure(font, text);
    if width * density > 1600. {
        let middle = text.len() / 2;
        if let Some((split, _)) = text.char_indices().skip(1).find(|(i, _)| *i >= middle) {
            let (s, c) = angle.sin_cos();
            let origin = |offset: f32| (center.0 + c * offset, center.1 + s * offset);
            let (first, last) = text.split_at(split);
            let left = origin((p.measure(font, first) - width) * 0.5);
            let right = origin((width - p.measure(font, last)) * 0.5);
            let transform = (angle, density);
            draw_ocr_run(p, font, first, left, transform, ink, opacity);
            draw_ocr_run(p, font, last, right, transform, ink, opacity);
            return;
        }
    }
    Line {
        font,
        id: None,
        ink: 0xffffff,
        alpha: 255,
        underline: false,
        stroke: None,
        angle,
        density,
    }
    .draw_tile(p, text, center, Some((ink, opacity)));
}

impl Line {
    fn paint(self, p: &mut Painter<'_>, text: &str, (x, y): Point) {
        let color = Color::hex(self.ink).alpha(self.alpha as f32 / 255.);
        let width = p.measure(self.font, text);
        let (left, top) = (x - width * 0.5, y - self.font.size * 0.625);
        p.text(self.font, (left, top), text, color);
        if self.underline {
            let y = top + self.font.size * 1.08;
            p.line(
                (left, y),
                (left + width, y),
                (self.font.size / 16.).max(1.),
                color,
            );
        }
    }
    fn draw(&self, p: &mut Painter<'_>, text: &str, (x, y): Point) {
        if self.angle == 0. && self.id.is_none() && self.stroke.is_none() {
            self.paint(p, text, (x, y));
            return;
        }
        self.draw_tile(p, text, (x, y), None);
    }
    fn draw_tile(
        &self,
        p: &mut Painter<'_>,
        text: &str,
        (x, y): Point,
        tint: Option<(Color, f32)>,
    ) {
        TILES.with_borrow_mut(|tiles| {
            let index = if let Some(i) = tiles.iter().position(|(f, t, _)| f == self && t == text) {
                i
            } else {
                let Some(tile) = self.render(text) else {
                    if let Some((ink, opacity)) = tint {
                        let width = p.measure(self.font, text);
                        p.text(
                            self.font,
                            (x - width * 0.5, y - self.font.size * 0.625),
                            text,
                            ink.alpha(opacity),
                        );
                    } else {
                        self.paint(p, text, (x, y));
                    }
                    return;
                };
                while !tiles.is_empty()
                    && (tiles.len() >= 128
                        || tiles.iter().map(|(_, _, t)| t.data().len()).sum::<usize>()
                            + tile.data().len()
                            > 16 * 1024 * 1024)
                {
                    tiles.remove(0);
                }
                tiles.push((*self, text.to_owned(), tile));
                tiles.len() - 1
            };
            // Painter has no bitmap primitive. Collapse each constant-colour
            // span before submission and clip the runs to the current tile.
            let tile = &tiles[index].2;
            let w = tile.width() as usize;
            let d = self.density;
            let x = (x * d - w as f32 / 2.).round();
            let y = (y * d - tile.height() as f32 / 2.).round();
            let (cw, ch) = p.size();
            let (cw, ch) = (cw * d, ch * d);
            if x + w as f32 <= 0. || x >= cw {
                return;
            }
            for (j, row) in tile.pixels().chunks_exact(w).enumerate() {
                let v = y + j as f32;
                if v < 0. || v >= ch {
                    continue;
                }
                let mut i = (-x) as usize;
                while i < w && x + (i as f32) < cw {
                    let start = i;
                    let px = row[i];
                    i += 1;
                    while i < w && row[i] == px {
                        i += 1
                    }
                    if px.alpha() == 0 {
                        continue;
                    }
                    let color = if let Some((ink, opacity)) = tint {
                        ink.alpha(opacity * px.alpha() as f32 / 255.)
                    } else {
                        let rgba = px.demultiply();
                        let rgb = u32::from_be_bytes([0, rgba.red(), rgba.green(), rgba.blue()]);
                        Color::hex(rgb).alpha(rgba.alpha() as f32 / 255.)
                    };
                    p.rect(
                        Rect::new(
                            (x + start as f32) / d,
                            v / d,
                            (i - start) as f32 / d,
                            1. / d,
                        ),
                        color,
                    );
                }
            }
        });
    }
    fn render(self, text: &str) -> Option<sk::Pixmap> {
        struct Stamp(Line, String);
        impl cpui::App for Stamp {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let (w, h) = ui.window_size();
                ui.canvas(w, h)
                    .paint(|p| self.0.paint(p, &self.1, (w * 0.5, h * 0.5)));
            }
        }
        // Keep the same logical font and advances as the main surface.
        // Only the offscreen rasterizer converts them to physical pixels.
        let pad = self.font.size * 0.5 + 16.;
        let w = (measure(self.id, self.font, text) + 2. * pad).ceil();
        let h = (self.font.size * 1.25 + 2. * pad).ceil();
        if (w * self.density).ceil() * (h * self.density).ceil() > 8_388_608. {
            return None;
        }
        let mut target = cpui::Offscreen::with_fonts(w, h, self.density, &fonts(self.id))
            .ok()?
            .transparent(true);
        let mut context = cpui::Context::new(cpui::Theme::dark());
        let mut stamp = Stamp(Line { alpha: 255, ..self }, text.to_owned());
        context.frame(&mut target, &mut stamp);
        let snap = target.snapshot();
        let (w, h) = (snap.width, snap.height);
        let mut src = sk::Pixmap::new(w, h)?;
        for (dst, px) in src.data_mut().chunks_exact_mut(4).zip(&snap.pixels) {
            let [a, r, g, b] = px.to_be_bytes();
            dst.copy_from_slice(&[r, g, b, a]);
        }
        if let Some((color, opacity, size)) = self.stroke {
            let [_, red, green, blue] = color.to_be_bytes();
            let mut outline = sk::Pixmap::new(w, h)?;
            // Dilate the coverage mask once. Repeated translucent copies
            // of a glyph would turn low-opacity outlines opaque.
            let radius = size.round().clamp(1., 16.) as i32;
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let idx = y as usize * w as usize + x as usize;
                    if src.pixels()[idx].alpha() == 255 {
                        continue;
                    }
                    let mut alpha = 0;
                    for dy in (-radius).max(-y)..=radius.min(h as i32 - 1 - y) {
                        let dx = ((radius * radius - dy * dy) as f32).sqrt() as i32;
                        let start = (y + dy) as usize * w as usize;
                        for c in &src.pixels()[start + (x - dx).max(0) as usize
                            ..=start + (x + dx).min(w as i32 - 1) as usize]
                        {
                            alpha = alpha.max(c.alpha());
                        }
                        if alpha == 255 {
                            break;
                        }
                    }
                    if alpha > 0 {
                        let a = (u16::from(alpha) * u16::from(opacity) / 100) as u8;
                        outline.pixels_mut()[idx] =
                            sk::ColorU8::from_rgba(red, green, blue, a).premultiply();
                    }
                }
            }
            outline.draw_pixmap(
                0,
                0,
                src.as_ref(),
                &sk::PixmapPaint::default(),
                sk::Transform::identity(),
                None,
            );
            src = outline;
        }
        if self.angle == 0. && self.alpha == 255 {
            return Some(src);
        }
        let (s, c) = self.angle.sin_cos();
        let (w, h) = (w as f32, h as f32);
        let dw = (w * c.abs() + h * s.abs()).ceil();
        let dh = (w * s.abs() + h * c.abs()).ceil();
        if dw * dh > 8_388_608. {
            return None;
        }
        let mut out = sk::Pixmap::new(dw as u32, dh as u32)?;
        let transform = sk::Transform::from_translate(-w / 2., -h / 2.)
            .post_rotate(self.angle.to_degrees())
            .post_translate(dw / 2., dh / 2.);
        let paint = sk::PixmapPaint {
            quality: sk::FilterQuality::Bilinear,
            opacity: self.alpha as f32 / 255.,
            ..Default::default()
        };
        out.draw_pixmap(0, 0, src.as_ref(), &paint, transform, None);
        Some(out)
    }
}
