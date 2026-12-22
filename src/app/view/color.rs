pub use cpui::Color as Rgba;

pub const fn rgb(color: u32) -> Rgba {
    Rgba::hex(color)
}
pub const fn rgba(color: u32) -> Rgba {
    rgb(color >> 8).alpha((color & 255) as f32 / 255.)
}
pub const fn transparent_black() -> Rgba {
    rgba(0)
}
pub const fn black() -> Rgba {
    rgb(0)
}
pub const fn white() -> Rgba {
    rgb(0xffffff)
}

pub trait Blend {
    fn blend(self, fg: Self) -> Self;
}
impl Blend for Rgba {
    fn blend(self, fg: Self) -> Self {
        let a = fg.a + self.a * (1. - fg.a);
        if a == 0. {
            transparent_black()
        } else {
            self.mix(fg, fg.a / a).alpha(a)
        }
    }
}

pub struct Hsla {
    pub h: f32,
    s: f32,
    l: f32,
    a: f32,
}
pub fn hsla(h: f32, s: f32, l: f32, a: f32) -> Hsla {
    Hsla { h, s, l, a }
}
impl From<Rgba> for Hsla {
    fn from(c: Rgba) -> Self {
        let max = c.r.max(c.g).max(c.b);
        let min = c.r.min(c.g).min(c.b);
        let span = max - min;
        let l = (max + min) / 2.;
        if span == 0. {
            return hsla(0., 0., l, c.a);
        }
        let sector = if max == c.r {
            (c.g - c.b) / span
        } else if max == c.g {
            2. + (c.b - c.r) / span
        } else {
            4. + (c.r - c.g) / span
        };
        hsla(
            sector.rem_euclid(6.) / 6.,
            span / (1. - (2. * l - 1.).abs()),
            l,
            c.a,
        )
    }
}
impl From<Hsla> for Rgba {
    fn from(c: Hsla) -> Self {
        let amp = c.s * c.l.min(1. - c.l);
        let channel = |offset: f32| {
            let k = (offset + c.h * 12.).rem_euclid(12.);
            c.l - amp * (k - 3.).min(9. - k).clamp(-1., 1.)
        };
        Self {
            r: channel(0.),
            g: channel(8.),
            b: channel(4.),
            a: c.a,
        }
    }
}
#[derive(Clone, Copy)]
pub enum Background {
    Solid(Rgba),
    Gradient(cpui::Gradient),
}
impl From<Rgba> for Background {
    fn from(c: Rgba) -> Self {
        Self::Solid(c)
    }
}

pub fn linear_color_stop(c: impl Into<Rgba>, t: f32) -> (Rgba, f32) {
    (c.into(), t)
}
pub fn linear_gradient(angle: f32, from: (Rgba, f32), to: (Rgba, f32)) -> Background {
    // Keep the original sRGB midpoint on CPUI's linear-light color ramp.
    Background::Gradient(
        cpui::Gradient::linear(angle, from.0, to.0)
            .via(from.0.mix(to.0, 0.5))
            .via_at((from.1 + to.1) / 2.)
            .from_at(from.1)
            .to_at(to.1),
    )
}
