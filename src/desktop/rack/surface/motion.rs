//! CPUI lays a card out once. Reuse its premultiplied surface while the
//! card rotates around the clip, including its note, frame and text.
use super::*;
use frame::{Frame, Place};
use resvg::tiny_skia::{FilterQuality, IntSize, Pixmap, PixmapMut, PixmapPaint, Transform};

const PAD: f32 = 8.;
const RASTER: f32 = 2.;
thread_local! {
    static TARGET: std::cell::RefCell<Option<(cpui::Offscreen,cpui::Context)>> =
        const { std::cell::RefCell::new(None) };
}

pub(super) fn release_target() {
    drop(TARGET.take());
}

struct Face {
    card: Card,
    place: Place,
    theme: i32,
    image: Option<Bitmap>,
    offset: usize,
}
impl cpui::App for Face {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.container(Style::stack().fill()).children(|ui| {
            view::card(
                ui,
                &self.place,
                &self.card,
                self.theme,
                self.image.as_ref(),
                self.offset,
            );
        });
    }
}
#[derive(Clone, Copy, PartialEq)]
struct Key {
    theme: i32,
    offset: usize,
    image: usize,
    aspect: f32,
}
struct Draw {
    angle: f32,
    bitmap: Bitmap,
    delta: (f32, f32),
}
struct Sprite {
    key: Key,
    source: Pixmap,
    w: f32,
    h: f32,
    draw: Option<Draw>,
    place: Place,
}

impl Sprite {
    fn make(key: Key, p: Place, c: &Card, image: Option<&Bitmap>) -> Option<Self> {
        let (w, h) = frame::dimensions(c, 1.);
        let mut place = p;
        place.rect = Rect::new(PAD, PAD, w, h);
        place.layer = 1.;
        let mut face = Face {
            card: c.clone(),
            place,
            theme: key.theme,
            image: image.cloned(),
            offset: key.offset,
        };
        // A single offscreen renderer owns the fonts and reusable pixel
        // buffers. Each immutable slot takes just the rectangle it needs.
        let source = TARGET.with_borrow_mut(|t| {
            if t.is_none() {
                let target = cpui::Offscreen::new_transparent(168., 202., RASTER).ok()?;
                *t = Some((
                    target.with_threads(1),
                    cpui::Context::new(cpui::Theme::light()),
                ));
            }
            let (target, ctx) = t.as_mut()?;
            target.invalidate();
            ctx.frame(target, &mut face);
            let shot = target.snapshot();
            let width = ((w + PAD * 2.) * RASTER).ceil() as usize;
            let height = ((h
                + PAD * 2.
                + if !c.text_like() && !c.note.is_empty() {
                    28.
                } else {
                    0.
                })
                * RASTER)
                .ceil() as usize;
            if width > shot.width as usize || height > shot.height as usize {
                return None;
            }
            let mut raw = Vec::with_capacity(width * height * 4);
            for row in shot.pixels.chunks_exact(shot.width as usize).take(height) {
                for px in &row[..width] {
                    let [a, r, g, b] = px.to_be_bytes();
                    raw.extend_from_slice(&[r, g, b, a]);
                }
            }
            Pixmap::from_vec(raw, IntSize::from_wh(width as u32, height as u32)?)
        })?;
        Some(Self {
            key,
            source,
            w,
            h,
            draw: None,
            place: p,
        })
    }

    // Draw straight into CPUI's backing bytes. Keeping the fade separate
    // leaves most photo pixels opaque, avoiding three divisions per pixel.
    fn raster(&self, width: u32, height: u32, transform: Transform) -> Option<Bitmap> {
        let mut bytes: Arc<[u8]> =
            std::iter::repeat_n(0u8, (width * height * 4) as usize).collect();
        let pixels = Arc::get_mut(&mut bytes)?;
        PixmapMut::from_bytes(pixels, width, height)?.draw_pixmap(
            0,
            0,
            self.source.as_ref(),
            &PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..Default::default()
            },
            transform,
            None,
        );
        for pixel in pixels.chunks_exact_mut(4) {
            let a = pixel[3] as u32;
            if a != 255 && a != 0 {
                for c in &mut pixel[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Bitmap::from_rgba(width, height, bytes)
    }

    fn orient(&self, angle: f32) -> Option<Draw> {
        let (sn, cs) = angle.to_radians().sin_cos();
        let (w, h) = (self.source.width() as f32, self.source.height() as f32);
        let pivot = ((self.w / 2. + PAD) * RASTER, PAD * RASTER);
        let width = (w * cs.abs() + h * sn.abs()).ceil() + 2.;
        let height = (h * cs.abs() + w * sn.abs()).ceil() + 2.;
        let (x, y) = (width / 2., height / 2.);
        let transform = Transform::from_row(
            cs,
            sn,
            -sn,
            cs,
            x - cs * w / 2. + sn * h / 2.,
            y - sn * w / 2. - cs * h / 2.,
        );
        let dx = x + (pivot.0 - w / 2.) * cs - (pivot.1 - h / 2.) * sn;
        let dy = y + (pivot.0 - w / 2.) * sn + (pivot.1 - h / 2.) * cs;
        let bitmap = self.raster(width as u32, height as u32, transform)?;
        Some(Draw {
            angle,
            bitmap,
            delta: (dx, dy),
        })
    }

    // A rotating card changes its bounding box on nearly every frame.
    // Anchor that box to the physical pixel grid and keep the fractional
    // motion in the sampling transform, including at the slow start of a fall.
    fn flight(&self, p: Place, dpi: f32) -> Option<(Rect, Bitmap)> {
        let (sn, cs) = p.angle.to_radians().sin_cos();
        let sx = p.rect.w * dpi / (self.w * RASTER);
        let sy = p.rect.h * dpi / (self.h * RASTER);
        let (w, h) = (self.source.width() as f32, self.source.height() as f32);
        let (xx, xy, yx, yy) = (cs * sx, -sn * sx, sn * sy, cs * sy);
        let width = (xx.abs() * w + xy.abs() * h + 3.).ceil() as u32;
        let height = (yx.abs() * w + yy.abs() * h + 3.).ceil() as u32;
        // An arrival interrupted by removal can still be desktop-sized.
        // Keep its bounded texture path until it fits the rack again.
        if width > 1024 || height > 1024 {
            return None;
        }
        let (px, py) = ((self.w * 0.5 + PAD) * RASTER, PAD * RASTER);
        let tx = p.rect.center().0 * dpi - xx * px - xy * py;
        let ty = p.rect.y * dpi - yx * px - yy * py;
        let x = (tx + (xx * w).min(0.) + (xy * h).min(0.)).floor() - 1.;
        let y = (ty + (yx * w).min(0.) + (yy * h).min(0.)).floor() - 1.;
        let transform = Transform::from_row(xx, yx, xy, yy, tx - x, ty - y);
        let bitmap = self.raster(width, height, transform)?;
        Some((
            Rect::new(x / dpi, y / dpi, width as f32 / dpi, height as f32 / dpi),
            bitmap,
        ))
    }

    fn show(&mut self, ui: &mut Ui<'_>, p: Place, exiting: bool) -> bool {
        self.place = p;
        if p.opacity <= 0. {
            return true;
        }
        if (exiting || p.opacity < 1.)
            && let Some((r, bitmap)) = self.flight(p, ui.scale_factor())
        {
            ui.container(view::at(r).opacity(p.opacity)).children(|ui| {
                ui.image(&bitmap).size(r.w, r.h);
            });
            return true;
        }
        if self.draw.as_ref().is_none_or(|a| a.angle != p.angle) {
            self.draw = self.orient(p.angle);
        }
        let Some(draw) = self.draw.as_ref() else {
            return false;
        };
        let (w, h) = draw.bitmap.size();
        let sx = p.rect.w / (self.w * RASTER);
        let sy = p.rect.h / (self.h * RASTER);
        let r = Rect::new(
            p.rect.center().0 - draw.delta.0 * sx,
            p.rect.y - draw.delta.1 * sy,
            w as f32 * sx,
            h as f32 * sy,
        );
        ui.container(view::at(r).opacity(p.opacity)).children(|ui| {
            ui.image(&draw.bitmap).size(r.w, r.h);
        });
        true
    }
}

struct Exit {
    sprite: Sprite,
    from: Place,
    at: Instant,
    basket: Option<(f32, f32)>,
}
impl Exit {
    fn draw(&mut self, ui: &mut Ui<'_>, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.at);
        let mut p = self.from;
        if let Some((x, y)) = self.basket {
            p.detached = true;
            let elapsed = elapsed.as_secs_f32();
            if elapsed >= 0.64 {
                return false;
            }
            let t = elapsed / 0.64;
            let k = t * t * t * (10. + t * (-15. + 6. * t));
            let (cx, cy) = p.rect.center();
            let width = p.rect.w + ((p.rect.w * 0.15).clamp(10., 22.) - p.rect.w) * k;
            let height = width * p.rect.h / p.rect.w.max(1.);
            let lift = (cy - 10.).clamp(10., 38.);
            let arc = (std::f32::consts::PI * k).sin();
            p.rect = Rect::new(
                cx + (x - cx) * k - width / 2.,
                cy + (y - cy) * k - lift * arc - height / 2.,
                width,
                height,
            );
            p.angle = p.angle * (1. - k) + (x - cx).signum() * 10. * arc;
            p.opacity = 1. - 0.8 * ((t - 0.82) / 0.18).clamp(0., 1.);
        } else {
            if elapsed >= FALL_TIME {
                return false;
            }
            p.drop_by(fall_progress(elapsed));
        }
        self.sprite.show(ui, p, true)
    }
}

#[derive(Default)]
pub(super) struct Sprites {
    live: HashMap<i32, Sprite>,
    exits: Vec<Exit>,
    pub basket: std::collections::HashSet<i32>,
}

impl Sprites {
    pub fn discard(&mut self, id: i32) {
        self.live.remove(&id);
    }
    pub fn animated(&self) -> bool {
        !self.exits.is_empty()
    }
    pub fn falling(&self) -> bool {
        self.exits.iter().any(|e| e.basket.is_none())
    }
    pub fn sync(&mut self, f: &Frame, deck: &Deck, now: Instant) {
        let absent = self
            .live
            .keys()
            .filter(|&&id| deck.get(id).is_none())
            .copied()
            .collect::<Vec<_>>();
        for id in absent {
            let Some(sprite) = self.live.remove(&id) else {
                continue;
            };
            let basket = if self.basket.remove(&id) {
                f.basket.map(|r| (r.center().0, r.y + 8. * f.line.s))
            } else {
                None
            };
            self.exits.push(Exit {
                from: sprite.place,
                at: now,
                basket,
                sprite,
            });
        }
        self.live
            .retain(|id, _| f.places.iter().any(|p| p.id == *id));
    }
    pub fn draw_exits(&mut self, ui: &mut Ui<'_>, now: Instant) {
        self.exits.retain_mut(|e| e.draw(ui, now));
    }
    pub fn draw(
        &mut self,
        ui: &mut Ui<'_>,
        p: Place,
        c: &Card,
        theme: i32,
        image: Option<&Bitmap>,
        offset: usize,
    ) {
        let key = Key {
            theme,
            offset,
            aspect: c.aspect,
            image: image.map_or(0, |b| b.rgba().as_ptr() as usize),
        };
        if self.live.get(&p.id).is_none_or(|sprite| sprite.key != key) {
            self.live.remove(&p.id);
            if let Some(sprite) = Sprite::make(key, p, c, image) {
                self.live.insert(p.id, sprite);
            }
        }
        if !self
            .live
            .get_mut(&p.id)
            .is_some_and(|sprite| sprite.show(ui, p, false))
        {
            view::card(ui, &p, c, theme, image, offset)
        }
        if !p.detached {
            art::clip(ui, theme, p.rect.center().0, p.pin, p.layer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falling_card_samples_subpixels_and_leaves_fade_to_cpui() {
        let mut source = Pixmap::new(72, 72).unwrap();
        for row in source.data_mut().chunks_exact_mut(72 * 4).skip(16).take(40) {
            row[16 * 4..56 * 4].fill(255);
        }
        let mut place = Place {
            id: 1,
            angle: 0.,
            opacity: 0.4,
            detached: true,
            rect: Rect::new(100., 50., 20., 20.),
            pin: 34.,
            stack: None,
            layer: 1.,
        };
        let sprite = Sprite {
            key: Key {
                theme: 0,
                offset: 0,
                image: 0,
                aspect: 1.,
            },
            source,
            w: 20.,
            h: 20.,
            draw: None,
            place,
        };
        let (before, a) = sprite.flight(place, 1.).unwrap();
        place.rect.y += 0.375;
        let (after, b) = sprite.flight(place, 1.).unwrap();
        assert_eq!(before, after);
        assert_ne!(a.rgba(), b.rgba());
        assert_eq!(b.rgba().chunks_exact(4).map(|p| p[3]).max(), Some(255));
        place.angle = 12.5;
        for dpi in [1., 1.25, 1.5, 2.] {
            let (r, bitmap) = sprite.flight(place, dpi).unwrap();
            assert_eq!(
                bitmap.size(),
                ((r.w * dpi).round() as u32, (r.h * dpi).round() as u32)
            );
            for pos in [r.x * dpi, r.y * dpi] {
                assert!((pos - pos.round()).abs() < 0.001);
            }
        }
    }
}
