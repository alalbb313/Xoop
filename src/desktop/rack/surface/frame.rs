//! RackView dimensions in DIPs. Every layer, including the rope, clip,
//! badge and accessories, shares the same retraction displacement.
use super::*;

pub(super) fn scale(size: i32) -> f32 {
    match size {
        0 => 0.8,
        2 => 1.35,
        _ => 1.,
    }
}
pub(super) fn dimensions(card: &Card, s: f32) -> (f32, f32) {
    if card.card_type > 2 {
        return (150. * s, 150. * s);
    }
    let ratio = if card.aspect > 0.01 { card.aspect } else { 1.4 };
    let width = 136f32.min(104. * ratio);
    ((width + 8.) * s, (width / ratio + 8.) * s)
}

#[derive(Clone, Copy)]
pub(super) struct Place {
    pub id: i32,
    pub angle: f32,
    pub opacity: f32,
    pub detached: bool,
    pub rect: Rect,
    pub pin: f32,
    pub stack: Option<usize>,
    pub layer: f32,
}
impl Place {
    pub fn drop_by(&mut self, k: f32) {
        self.detached = true;
        self.rect.y += FALL_DISTANCE * k;
        self.angle += (self.angle * 7. + 20.) * k;
        self.opacity = (1. - k).clamp(0., 1.);
    }
    pub fn unrotate(&self, p: (f32, f32)) -> (f32, f32) {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let cx = self.rect.center().0;
        let y = self.rect.y;
        let (dx, dy) = (p.0 - cx, p.1 - y);
        (cx + dx * cos + dy * sin, y - dx * sin + dy * cos)
    }
    pub fn clip(&self, s: f32) -> Rect {
        Rect::new(
            self.rect.center().0 - 10. * s,
            self.pin - 9. * s,
            20. * s,
            25. * s,
        )
    }
    pub fn note(&self) -> Rect {
        Rect::new(
            self.rect.x + 4.,
            self.rect.y + self.rect.h + 4.,
            self.rect.w - 8.,
            24.,
        )
    }
    pub fn lock(&self, s: f32) -> Rect {
        Rect::new(self.rect.x - 4. * s, self.rect.y - 4. * s, 21. * s, 21. * s)
    }
    pub fn close(&self, s: f32) -> Rect {
        Rect::new(
            self.rect.x + self.rect.w - 17. * s,
            self.rect.y - 4. * s,
            21. * s,
            21. * s,
        )
    }
}

pub(super) struct Line {
    pub width: f32,
    pub s: f32,
    pub sag: f32,
    pub bottom: f32,
    pub scroll: f32,
    pub capacity: usize,
    pub left: f32,
    pub right: f32,
    pub base: f32,
    pub envelope: Option<f32>,
    pub basket: Option<f32>,
}
pub(super) struct Frame {
    pub line: Line,
    pub places: Vec<Place>,
    pub stacked: [usize; 2],
    pub y: f32,
    pub base: f32,
    pub envelope: Option<Rect>,
    pub basket: Option<Rect>,
}
impl Frame {
    pub const BADGE_HEIGHT: f32 = 18.;

    // Both counters use the taller accessory's baseline, including while
    // the envelope slides across when the basket is enabled or hidden.
    pub fn badge_top(&self) -> f32 {
        let s = self.line.s;
        let envelope_x = self.line.envelope.unwrap_or(
            self.line.width
                - 24.
                - if self.line.basket.is_some() {
                    196. * s
                } else {
                    78. * s
                },
        );
        let envelope_bottom = self.rope(envelope_x) + (8. + 70. * 376. / 340.) * s;
        self.line.basket.map_or(envelope_bottom, |cx| {
            envelope_bottom.max(self.rope(cx) + (112. - 14.) * s)
        }) + 2. * s
    }

    pub fn popup_y(&self) -> f32 {
        self.badge_top() + Self::BADGE_HEIGHT * self.line.s
    }

    pub fn rope(&self, x: f32) -> f32 {
        self.y + self.line.curve(x)
    }
    pub fn find(&self, id: i32) -> Option<Place> {
        self.places.iter().copied().find(|p| p.id == id)
    }
}

impl Line {
    pub fn new(rack: RackConfig, width: f32, s: f32, cards: &[Card]) -> Self {
        let edge = width - 24.;
        let basket = (!rack.hide_basket).then_some(edge - 78. * s);
        let envelope = (!rack.hide_envelope)
            .then_some(edge - if basket.is_some() { 196. * s } else { 78. * s });
        let right = envelope
            .map(|x| x - 35. * s - 24.)
            .or_else(|| basket.map(|x| x - 54. * s - 24.))
            .unwrap_or(edge);
        let left = if right > 24. + (8. * s + 3.) * 3. + 150. * s {
            24. + (8. * s + 3.) * 3.
        } else {
            24.
        };
        let row = (right - left).max(150. * s);
        let n = cards.partition_point(|c| !c.custom);
        let widths = cards[..n].iter().map(|c| dimensions(c, s).0).sum::<f32>();
        let gap = 24. * s;
        let length = widths + n.saturating_sub(1) as f32 * gap;
        let mean = if n > 0 { widths / n as f32 } else { 150. * s };
        let capacity = (((row + gap) / (mean + gap)).floor() as usize).max(1);
        let sag = 16. + 1.2 * n.min(6) as f32;
        let bottom = 14. + sag + 12. * s + 150. * s + 40.;
        let scroll = (length - row).max(0.);
        let base = left + (row - length).max(0.) * 0.5;
        Self {
            width,
            s,
            sag,
            bottom,
            scroll,
            capacity,
            left,
            right,
            base,
            envelope,
            basket,
        }
    }
    fn curve(&self, x: f32) -> f32 {
        let t = ((x - 24.) / (self.width - 48.).max(1.)).clamp(0., 1.);
        4. * self.sag * t * (1. - t)
    }
    pub fn frame(self, cards: &[Card], offset: f32, expand: f32, dpi: f32) -> Frame {
        let s = self.s;
        let y = 14. - (1. - expand) * (self.bottom + 12.);
        let base = self.base - offset;
        let mut next = base;
        let mut places = Vec::new();
        let mut left = Vec::new();
        let mut right = Vec::new();
        for card in cards {
            let (w, h) = dimensions(card, s);
            let x = if card.custom {
                base + card.custom_x / dpi
            } else {
                let x = next + card.offset_x / dpi;
                next += w + 24. * s;
                x
            };
            let mut slot = Place {
                id: card.id,
                angle: ((card.id.wrapping_mul(37).rem_euclid(8) - 4) as f32) * 0.6,
                opacity: 1.,
                detached: false,
                rect: Rect::new(x, 0., w, h),
                pin: 0.,
                stack: None,
                layer: s,
            };
            if !card.custom && x < self.left - 0.5 {
                left.push(slot)
            } else if !card.custom && x + w > self.right + 0.5 {
                right.push(slot)
            } else {
                if card.custom {
                    slot.rect.x = x.clamp(24., (self.width - w - 24.).max(24.));
                }
                places.push(slot);
            }
        }
        let stacked = [left.len(), right.len()];
        let mut layers = Vec::new();
        for (stack, left_edge) in [(&mut left, true), (&mut right, false)] {
            if left_edge {
                stack.reverse()
            }
            for (i, p) in stack.iter_mut().take(3).enumerate() {
                p.stack = Some(usize::from(!left_edge));
                let step = (i + 1) as f32 * (8. * s + 3.);
                p.rect.x = if left_edge {
                    (self.left - step).max(24.)
                } else {
                    self.right - p.rect.w - (3. - (i + 1) as f32) * (8. * s + 3.)
                };
                layers.push(*p);
            }
        }
        layers.reverse();
        layers.append(&mut places);
        for p in &mut layers {
            p.pin = y + self.curve(p.rect.center().0);
            p.rect.y = p.pin + 12. * s - 3.;
        }
        let envelope = self
            .envelope
            .map(|x| Rect::new(x - 35. * s, y + self.curve(x) + 8. * s, 70. * s, 103. * s));
        let basket = self
            .basket
            .map(|x| Rect::new(x - 54. * s, y + self.curve(x) + 10. * s, 108. * s, 88. * s));
        Frame {
            line: self,
            places: layers,
            stacked,
            y,
            base,
            envelope,
            basket,
        }
    }
}

#[derive(Default)]
pub(super) struct Slot {
    x: Option<f32>,
    velocity: f32,
    last: Option<Instant>,
    arrival: Option<(Instant, Option<Rect>)>,
    shake: Option<Instant>,
    hover: Spring,
    swing: Spring,
    offset: Option<f32>,
}
impl Slot {
    pub fn shake(&mut self, now: Instant) {
        self.shake = Some(now)
    }
    pub fn arrive(&mut self, now: Instant, origin: Option<[i32; 4]>, d: Display) {
        let start = origin.map(|[x, y, w, h]| {
            Rect::new(
                (x as f32 - d.rect.x) / d.dpi,
                (y as f32 - d.rect.y) / d.dpi,
                w as f32 / d.dpi,
                h as f32 / d.dpi,
            )
        });
        self.arrival = Some((
            now,
            start.or_else(|| Some(Rect::new(d.width() / 2., d.height() * 0.72, 0., 0.))),
        ));
    }
    fn step(
        &mut self,
        p: &mut Place,
        now: Instant,
        drag: Option<f32>,
        offset: f32,
        rearranging: bool,
    ) -> bool {
        let dt = self
            .last
            .replace(now)
            .map_or(0., |t| now.saturating_duration_since(t).as_secs_f32());
        // Scroll translation is already interpolated by the strip. Only
        // changes to the underlying layout get a second, per-slot spring.
        let delta = offset - self.offset.replace(offset).unwrap_or(offset);
        if !rearranging {
            let velocity = if dt > 0. && dt < 0.25 { delta / dt } else { 0. };
            p.angle += self
                .swing
                .step((-velocity / 200.).clamp(-2.5, 2.5), now, 0.7, 0.28);
        }
        let target = p.rect.x;
        let x = self.x.get_or_insert(target);
        *x -= delta;
        if drag.is_some() || dt >= 0.25 || dt <= 0. {
            *x = drag.unwrap_or(target);
            self.velocity = 0.;
        } else {
            // Closed form of the damped sliding spring in RackView.
            let k = std::f32::consts::TAU / if rearranging { 0.26 } else { 0.55 };
            let decay = k * if rearranging { 0.88 } else { 0.78 };
            let w = (k * k - decay * decay).sqrt();
            let diff = *x - target;
            let coefficient = (self.velocity + decay * diff) / w;
            let (sin, cos) = (w * dt).sin_cos();
            let e = (-decay * dt).exp();
            *x = target + e * (diff * cos + coefficient * sin);
            self.velocity = e * (self.velocity * cos - (decay * coefficient + w * diff) * sin);
            if (*x - target).abs() < 0.05 && self.velocity.abs() < 0.5 {
                *x = target;
                self.velocity = 0.;
            }
        }
        p.rect.x = *x;
        if let Some((start, Some(r))) = self.arrival {
            let raw = now.saturating_duration_since(start).as_secs_f32() / 0.65;
            if raw < 1. {
                let t = if raw < 0.5 {
                    4. * raw.powi(3)
                } else {
                    1. - (-2. * raw + 2.).powi(3) * 0.5
                };
                let (x0, y0) = r.center();
                let (x1, y1) = p.rect.center();
                let (w, h) = (
                    if r.w > 0. { r.w } else { p.rect.w * 1.35 },
                    if r.h > 0. { r.h } else { p.rect.h * 1.35 },
                );
                let width = w + (p.rect.w - w) * t;
                let height = h + (p.rect.h - h) * t;
                let x = x0 + (x1 - x0) * t;
                let y = y0 + (y1 - y0) * t - 30. * (std::f32::consts::PI * t).sin();
                p.rect = Rect::new(x - width / 2., y - height / 2., width, height);
                p.angle *= t;
                p.detached = true;
                return true;
            }
            self.arrival = None;
        }
        if let Some(start) = self.shake {
            let t = now.saturating_duration_since(start).as_secs_f32() / 0.58;
            if t < 1. {
                p.angle += 7. * (1. - t) * (t * std::f32::consts::TAU * 2.5).sin();
                return true;
            }
            self.shake = None;
        }
        *x != target || self.swing.moving
    }
}
impl Shelf {
    pub(super) fn motion(&mut self, f: &mut Frame, now: Instant) -> bool {
        let mut moving = false;
        self.images.keep(&f.places);
        self.slots.retain(|id, _| self.deck.get(*id).is_some());
        self.color_scroll
            .retain(|id, _| self.deck.get(*id).is_some());
        let drag = self.press.as_ref().and_then(|p| p.drag.map(|x| (p.id, x)));
        if let Some((id, _)) = drag {
            f.places.sort_by_key(|p| p.id == id)
        }
        for p in &mut f.places {
            let x = drag.filter(|(id, _)| *id == p.id).map(|(_, x)| x);
            let slot = self.slots.entry(p.id).or_default();
            let pin = p.pin;
            moving |= slot.step(p, now, x, self.scroll.current, drag.is_some());
            p.pin = f.y + f.line.curve(p.rect.center().0);
            if !p.detached {
                p.rect.y += p.pin - pin;
                let hover = self.hover.is_some_and(|(id, _)| id == p.id);
                let amount = slot
                    .hover
                    .step(if hover { 1. } else { 0. }, now, 0.18, 0.72)
                    .clamp(0., 1.05);
                moving |= slot.hover.moving;
                let pressed = self.press.as_ref().is_some_and(|q| q.id == p.id);
                let zoom = if pressed { 0.97 } else { 1. + 0.04 * amount };
                p.rect.x -= p.rect.w * (zoom - 1.) / 2.;
                p.rect.w *= zoom;
                p.rect.h *= zoom;
                if pressed {
                    p.rect.y += 1.;
                }
                let fall = self.pending.fall(p.id, now);
                if fall > 0. {
                    p.drop_by(fall);
                }
            }
        }
        f.places.sort_by_key(|p| p.detached);
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fall_runs_for_the_full_duration_and_stays_inside_the_strip() {
        assert_eq!(fall_progress(Duration::ZERO), 0.);
        assert_eq!(fall_progress(Duration::from_millis(275)), 0.125);
        assert_eq!(fall_progress(Duration::from_millis(550)), 1.);
        assert_eq!(fall_progress(Duration::from_millis(600)), 1.);
        for dpi in [1., 1.25, 1.5, 2.] {
            let mut display = Display {
                rect: Rect::new(-2000., 0., 1920. * dpi, 1080. * dpi),
                dpi,
            };
            assert_eq!(display.strip_pixels(false), 520. * dpi);
            // Largest card and note, tilted around its top edge while hovered.
            let radius = 83f32.hypot(186.) * scale(2) * 1.042;
            assert!(display.strip_pixels(true) >= (52. + 520. + radius) * dpi);
            display.rect.h = 720.;
            assert_eq!(display.strip_pixels(true), 720.);
        }
    }

    #[test]
    fn capture_arrives_from_physical_rect_and_settles_without_touching_the_layout() {
        let start = Instant::now();
        let d = Display {
            rect: Rect::new(-2000., 0., 2000., 1200.),
            dpi: 2.,
        };
        let mut slot = Slot::default();
        slot.arrive(start, Some([-1800, 300, 440, 280]), d);
        let target = Place {
            id: 1,
            angle: 0.6,
            opacity: 1.,
            detached: false,
            rect: Rect::new(322., 44., 144., 108.),
            pin: 34.,
            stack: None,
            layer: 1.,
        };
        let mut p = target;
        assert!(slot.step(&mut p, start, None, 0., false));
        assert!(p.detached);
        assert_eq!(p.rect, Rect::new(100., 150., 220., 140.));
        let mut p = target;
        assert!(!slot.step(&mut p, start + Duration::from_millis(700), None, 0., false));
        assert_eq!(p.rect, target.rect);
        assert!(!p.detached);
        p.drop_by(1.);
        assert!(p.detached);
        assert_eq!(p.opacity, 0.);
    }

    #[test]
    fn empty_rack_accessories_follow_only_their_own_visibility_switches() {
        for hide_basket in [false, true] {
            for hide_envelope in [false, true] {
                let cfg = RackConfig {
                    hide_basket,
                    hide_envelope,
                    ..Default::default()
                };
                let f = Line::new(cfg, 1280., 1., &[]).frame(&[], 0., 1., 1.);
                assert_eq!(f.basket.is_some(), !hide_basket);
                assert_eq!(f.envelope.is_some(), !hide_envelope);
            }
        }
    }

    #[test]
    fn retract_moves_whole_strip_even_with_oversize_cards() {
        let cfg = RackConfig::default();
        let cards = [Card::text("hello".into(), false)];
        let f = Line::new(cfg, 1366., 1.35, &cards).frame(&cards, 0., 0., 1.);
        for r in [f.places[0].rect, f.envelope.unwrap(), f.basket.unwrap()] {
            assert!(r.y + r.h < 0.)
        }
        let f = Line::new(cfg, 1366., 1.35, &cards).frame(&cards, 0., 1., 1.);
        assert!(f.places[0].rect.x > 24.);
        assert!(f.envelope.unwrap().x < f.basket.unwrap().x);
        assert!(f.popup_y() > f.basket.unwrap().y + f.basket.unwrap().h);
    }
}
