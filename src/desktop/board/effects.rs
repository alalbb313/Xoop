//! Selection geometry and transparent export effects in source pixels.
use super::*;

impl Region {
    /// Preserve the opposite edge or corner when a handle is dragged.
    /// On side handles the perpendicular axis grows about its midpoint.
    pub(super) fn constrained(self, old: Region, full: Region, ratio: f32, dx: i8, dy: i8) -> Self {
        let span = |a: u32, n: u32, max: u32, d: i8| match d {
            -1 => a + n,
            1 => max - a,
            _ => max,
        };
        let max_w = span(old.x, old.w, full.w, dx);
        let max_h = span(old.y, old.h, full.h, dy);
        let from_width = dy == 0
            || (dx != 0 && self.w.abs_diff(old.w) as f32 >= self.h.abs_diff(old.h) as f32 * ratio);
        let preferred = if from_width {
            self.w as f32
        } else {
            self.h as f32 * ratio
        };
        let width = preferred.min(max_w as f32).min(max_h as f32 * ratio);
        let w = (width.round() as u32).clamp(1, max_w);
        let h = ((width / ratio).round() as u32).clamp(1, max_h);
        let start = |a: u32, n: u32, changed: u32, max: u32, d: i8| match d {
            -1 => a + n - changed,
            1 => a,
            _ => (a * 2 + n)
                .saturating_sub(changed)
                .div_ceil(2)
                .min(max - changed),
        };
        Self {
            x: start(old.x, old.w, w, full.w, dx),
            y: start(old.y, old.h, h, full.h, dy),
            w,
            h,
        }
    }
}
// The native color dialog selects RGB. The shadow's opacity is independent
// of that swatch, and the last settings survive turning either effect off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(crate) struct SelectionStyle {
    pub(super) radius: u32,
    last_radius: u32,
    pub(super) shadow: bool,
    pub(super) color: u32,
}

impl Default for SelectionStyle {
    fn default() -> Self {
        Self {
            radius: 0,
            last_radius: 20,
            shadow: false,
            color: 0,
        }
    }
}

impl SelectionStyle {
    pub(super) fn set_radius(&mut self, track: Rect, x: f32, max: u32) {
        let scale = track.w / 100.;
        let t = ((x - track.x) / scale - 7.) / 86.;
        self.radius = (1. + t.clamp(0., 1.) * (max - 1) as f32).round() as u32;
        self.last_radius = self.radius;
    }
    fn toggle_radius(&mut self) {
        if self.radius == 0 {
            self.radius = self.last_radius;
        } else {
            self.last_radius = self.radius;
            self.radius = 0;
        }
    }
    fn normalized(mut self) -> Self {
        self.last_radius = if self.radius != 0 {
            self.radius
        } else if self.last_radius != 0 {
            self.last_radius
        } else {
            Self::default().last_radius
        };
        self.color &= 0xff_ffff;
        self
    }
}

impl Board {
    fn radius_scale(&self, r: Region) -> f32 {
        let full = self.full();
        let size = self
            .dock
            .last_size
            .unwrap_or((full.w as f32, full.h as f32));
        let view = View::new(size, full, false, 0.);
        self.dock.screen(size, false, view.rect(r)).scale / view.scale.0
    }

    pub(super) fn radius_limit(&self, r: Region) -> u32 {
        // Round the logical maximum up. The renderer clamps the final arc
        // to the physical half-side even at fractional monitor scales.
        ((r.w.min(r.h) as f32 * 0.5 / self.radius_scale(r)).ceil() as u32).max(1)
    }

    pub(super) fn export_style(&self, r: Region) -> SelectionStyle {
        let mut style = self.selection_style;
        if style.radius > 0 {
            style.radius = ((style.radius as f32 * self.radius_scale(r)).round() as u32)
                .min(r.w.min(r.h).div_ceil(2));
        }
        style
    }

    pub(in crate::desktop) fn restore_selection_style(&mut self, style: SelectionStyle) {
        if !self.demo && !self.file && !matches!(self.primary, Tool::Long | Tool::Record) {
            self.selection_style = style.normalized();
        }
    }

    pub(in crate::desktop) fn take_selection_style(&mut self) -> Option<SelectionStyle> {
        (std::mem::take(&mut self.selection_dirty) && !self.demo && !self.file)
            .then_some(self.selection_style)
    }

    pub(super) fn info_press(&mut self, pos: Point) -> bool {
        use selection::InfoAction::*;
        let Some(action) = self.info.get().and_then(|b| b.hit(pos)) else {
            return false;
        };
        self.palette = false;
        let before = self.selection_style;
        match action {
            Number(field) => self.edit_number(field),
            Aspect => {
                self.ratio = if self.ratio.is_some() {
                    None
                } else {
                    self.selected.map(|r| r.w as f32 / r.h as f32)
                }
            }
            Shadow => self.selection_style.shadow ^= true,
            Radius => self.selection_style.toggle_radius(),
            Slider(track) => {
                let max = self.radius_limit(self.selected.unwrap_or_else(|| self.full()));
                self.selection_style.set_radius(track, pos.0, max);
                self.drag = Some(Drag::Radius(track, max));
                // Commit the slider once on pointer release.
                return true;
            }
            Swatch => {
                if let Some(rgb) = crate::desktop::pick_color(self.mounted, before.color) {
                    self.selection_style.color = rgb;
                }
            }
            Body => (),
        }
        self.selection_dirty |= self.selection_style != before;
        true
    }
    pub(super) fn styled(&self, r: Region) -> RgbaImage {
        let source = self.render(r);
        let style = self.export_style(r);
        if style.radius == 0 && !style.shadow {
            return source;
        }
        apply_style(source, style.radius, style.shadow.then_some(style.color))
    }
}
// The preview and exported pixels use the same concentric strokes as
// CutMask::paintSelShadow / applyExportEffects, in physical pixels.
pub(super) const SHADOW_DROP: f32 = 1.5;
pub(super) const SHADOW_STROKE: f32 = 1.25;

pub(super) fn rings() -> impl Iterator<Item = (f32, f32)> {
    (1..=10)
        .map(|i| {
            let d = i as f32;
            let t = 1. - d / 10.;
            (d, (64. / 255.) * 0.9 * t * t)
        })
        .take_while(|&(_, opacity)| opacity >= 0.012)
}

// The reference uses a 10 px drop shadow with 20 px of transparent padding on
// each side. Process only the perimeter. The centre remains byte-for-byte
// identical to the crop even when the source has translucent pixels.
fn apply_style(source: RgbaImage, radius: u32, shadow: Option<u32>) -> RgbaImage {
    let (w, h) = source.dimensions();
    let rad = (radius as f32).min(w.min(h) as f32 * 0.5);
    let pad = if shadow.is_some() { 20 } else { 0 };
    let mut result = if pad > 0 {
        let mut out = RgbaImage::new(w + pad * 2, h + pad * 2);
        image::GenericImage::copy_from(&mut out, &source, pad, pad).expect("padded image");
        out
    } else {
        source
    };
    let [_, red, green, blue] = shadow.unwrap_or_default().to_be_bytes();
    let (width, height) = result.dimensions();
    let band = pad + rad.ceil() as u32;
    let (a, b) = (w as f32 * 0.5, h as f32 * 0.5);
    for y in 0..height {
        let v = y as f32 + 0.5 - pad as f32 - b;
        let edge = if y < band || y >= height - band {
            width
        } else {
            band
        };
        for x in (0..edge).chain((width - band).max(edge)..width) {
            let u = (x as f32 + 0.5 - pad as f32 - a).abs();
            let distance = |v: f32, d: f32| {
                let arc = if rad > 0.5 { rad + d * 0.25 } else { 0. };
                let dx = u - a - d + arc;
                let dy = v.abs() - b - d + arc;
                dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - arc
            };
            let coverage = (0.5 - distance(v, 0.)).clamp(0., 1.);
            if coverage >= 1. {
                continue;
            }
            let out = result.get_pixel_mut(x, y);
            let mut fg = *out;
            fg[3] = (f32::from(fg[3]) * coverage).round() as u8;
            let alpha = if shadow.is_some() {
                let opacity = rings().fold(0., |total, (d, alpha)| {
                    let dist = distance(v - SHADOW_DROP, d).abs();
                    let edge = (0.5 + SHADOW_STROKE * 0.5 - dist).clamp(0., 1.);
                    total + (1. - total) * alpha * edge
                });
                (255. * opacity * (1. - coverage)).round() as u8
            } else {
                0
            };
            *out = if alpha != 0 {
                Rgba([red, green, blue, alpha])
            } else {
                Rgba([0; 4])
            };
            if fg[3] != 0 {
                out.blend(&fg);
            }
        }
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    fn board(action: Action, file: bool) -> Board {
        Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(640, 480),
            },
            action,
            file,
        )
        .unwrap()
    }

    #[test]
    fn disabled_effects_keep_last_radius_and_custom_color_across_sessions() {
        let saved: SelectionStyle =
            serde_json::from_str(r#"{"radius":73,"shadow":true,"color":1193046}"#).unwrap();
        let mut current = board(Action::Capture, false);
        current.restore_selection_style(saved);
        assert!(current.take_selection_style().is_none());
        current.selection_style.toggle_radius();
        current.selection_style.shadow = false;
        let encoded = serde_json::to_string(&current.selection_style).unwrap();
        let mut next = board(Action::Capture, false);
        next.restore_selection_style(serde_json::from_str(&encoded).unwrap());
        assert_eq!(next.selection_style.radius, 0);
        assert!(!next.selection_style.shadow);
        next.selection_style.toggle_radius();
        next.selection_style.shadow = true;
        assert_eq!(next.selection_style.radius, 73);
        assert_eq!(next.selection_style.color, 0x123456);
        let img = next.styled(next.full());
        assert_eq!(img.dimensions(), (680, 520));
        assert_eq!(&img[(340, 504)].0[..3], &[0x12, 0x34, 0x56]);
    }

    #[test]
    fn remembered_radius_is_limited_by_the_crop_instead_of_a_fixed_ceiling() {
        let saved = SelectionStyle {
            radius: 880,
            last_radius: 0,
            shadow: true,
            color: 0xff123456,
        };
        assert_eq!(
            saved.normalized(),
            SelectionStyle {
                radius: 880,
                last_radius: 880,
                shadow: true,
                color: 0x123456
            }
        );
        let mut current = board(Action::Capture, false);
        current.restore_selection_style(saved);
        assert_eq!(current.export_style(current.full()).radius, 240);
        let large = Region {
            x: 0,
            y: 0,
            w: 2200,
            h: 1700,
        };
        assert_eq!(current.radius_limit(large), 850);
        assert_eq!(current.export_style(large).radius, 850);
        assert_eq!(current.radius_limit(Region { w: 1, ..large }), 1);
        for (action, file) in [
            (Action::Long, false),
            (Action::Video, false),
            (Action::Demo, false),
            (Action::Edit, true),
        ] {
            let mut other = board(action, file);
            other.restore_selection_style(saved);
            assert_eq!(other.selection_style, SelectionStyle::default());
        }
    }

    #[test]
    fn rounded_crop_preserves_source_alpha_and_only_shadow_adds_padding() {
        let base = Rgba([42, 82, 123, 180]);
        let raw = RgbaImage::from_pixel(120, 80, base);
        let rounded = apply_style(raw.clone(), 20, None);
        assert_eq!(rounded.dimensions(), (120, 80));
        assert_eq!(rounded[(0, 0)], Rgba([0; 4]));
        assert_eq!(rounded[(20, 0)], base);
        let shaded = apply_style(raw, 20, Some(0x102040));
        assert_eq!(shaded.dimensions(), (160, 120));
        assert_eq!(shaded[(50, 50)], base);
        assert_eq!(shaded[(80, 3)][3], 0);
        assert_eq!(&shaded[(80, 104)].0[..3], &[16, 32, 64]);
        assert!(shaded[(80, 104)][3] > shaded[(80, 15)][3]);
    }
    #[test]
    fn locked_resize_preserves_the_anchor_and_stays_on_screen() {
        let old = Region {
            x: 40,
            y: 20,
            w: 100,
            h: 50,
        };
        let full = Region {
            x: 0,
            y: 0,
            w: 240,
            h: 120,
        };
        for dx in [-1, 0, 1] {
            for dy in [-1, 0, 1] {
                if (dx, dy) == (0, 0) {
                    continue;
                }
                let r = full.constrained(old, full, 2., dx, dy);
                assert_eq!(r.w, r.h * 2);
                assert!(r.x + r.w <= full.w && r.y + r.h <= full.h);
                if dx < 0 {
                    assert_eq!(r.x + r.w, 140);
                }
                if dy < 0 {
                    assert_eq!(r.y + r.h, 70);
                }
            }
        }
    }
}
