//! Liquid Crystal by Ingo Guenther, (C) Atlas Tech Solutions SM PC.
//! Only the visual layers of the supplied skin are used. Coordinates,
//! frame counts and glyph advances follow skin/liquid_crystal_skin/net.ini.
use super::{
    Reading,
    motion::{Cadence, Motion},
};
use cpui::{Bitmap, Style, Ui};
use image::RgbaImage;
use std::{cell::RefCell, rc::Rc, sync::Arc, time::Instant};

pub(super) const WIDTH: f32 = 117.;
pub(super) const HEIGHT: f32 = 61.;
const CHARS: &[u8] = b"0 123456789KMGT.";

macro_rules! art {
    ($name:literal) => {
        include_bytes!(concat!("../../../skin/liquid_crystal_skin/", $name, ".png"))
    };
}

fn decode(bytes: &[u8]) -> RgbaImage {
    let mut image = image::load_from_memory(bytes)
        .expect("bundled Liquid Crystal texture")
        .into_rgba8();
    // In addition to partial alpha along the edges, net.ini specifies
    // opaque red as its color key, including blank frames in the sheets.
    for pixel in image.pixels_mut() {
        if pixel.0[..3] == [255, 0, 0] || pixel.0[3] == 0 {
            pixel.0 = [0; 4];
        }
    }
    image
}

fn face() -> Bitmap {
    let mut base = decode(art!("back"));
    let mask = decode(art!("backmask"));
    image::imageops::overlay(&mut base, &decode(art!("glass")), 0, 0);
    for (pixel, mask) in base.pixels_mut().zip(mask.pixels()) {
        pixel.0[3] = ((u16::from(pixel.0[3]) * u16::from(mask.0[3]) + 127) / 255) as u8;
    }
    Bitmap::from_rgba(base.width(), base.height(), base.into_raw()).unwrap()
}

fn frames<const N: usize>(bytes: &[u8], w: u32, h: u32) -> [Bitmap; N] {
    let image = decode(bytes);
    assert_eq!(image.dimensions(), (w, h * N as u32));
    let stride = (w * h * 4) as usize;
    std::array::from_fn(|i| {
        let rgba = &image.as_raw()[i * stride..(i + 1) * stride];
        Bitmap::from_rgba(w, h, rgba).unwrap()
    })
}

// The supplied strip runs from rest to seven pixels up, then back down
// through the same positions. Prefix one compressed pose for contact.
fn light_frames(bytes: &[u8]) -> Vec<Bitmap> {
    let poses = frames::<14>(bytes, 11, 18);
    let rest = poses[0].rgba();
    let mut compressed = rest.to_vec();
    // Slide the top edge of the 11px sprite down by one pixel, reducing
    // the shift to zero at the bottom so its base stays planted.
    for y in 7..17 {
        let shift = (17 - y) as f32 / 10.;
        for x in 0..11 {
            let i = (y * 11 + x) * 4;
            mix(
                &rest[i..],
                &rest[i - 11 * 4..],
                shift,
                &mut compressed[i..i + 4],
            );
        }
    }
    let contact = Bitmap::from_rgba(11, 18, compressed).unwrap();
    std::iter::once(contact)
        .chain(poses.into_iter().take(8))
        .collect()
}

struct Lane {
    bar: [Bitmap; 26],
    light: Vec<Bitmap>,
    level: [Bitmap; 13],
    cached: RefCell<[Strip; 2]>,
}

impl Lane {
    fn draw(&self, ui: &mut Ui<'_>, x: f32, y: f32, phase: f32, light: f32, gain: u8) {
        let mut cached = self.cached.borrow_mut();
        sprite(ui, &cached[0].frame(&self.light, 1. + light), 4., y);
        sprite(ui, &cached[1].frame(&self.bar, phase), 15., y);
        // disp19/20 use 13 discrete frames of shaping gain, independent
        // of the transfer-rate bars. Frame zero is entirely transparent.
        let frame = (usize::from(gain.min(100)) * (self.level.len() - 1) + 50) / 100;
        if frame > 0 {
            sprite(ui, &self.level[frame], x, 6.);
        }
    }
}

struct Skin {
    face: Bitmap,
    digits: [Bitmap; 16],
    down: Lane,
    up: Lane,
    arrows: [Bitmap; 2],
    ms: Bitmap,
    connections: [Bitmap; 4],
}

impl Skin {
    fn load() -> Self {
        Self {
            face: face(),
            digits: frames(art!("num_chars"), 13, 13),
            down: Lane {
                bar: frames(art!("rx_bar"), 54, 18),
                light: light_frames(art!("rx_bullet")),
                level: frames(art!("rx_shape_level"), 5, 12),
                cached: RefCell::default(),
            },
            up: Lane {
                bar: frames(art!("tx_bar"), 54, 18),
                light: light_frames(art!("tx_bullet")),
                level: frames(art!("tx_shape_level"), 5, 12),
                cached: RefCell::default(),
            },
            arrows: frames(art!("ping"), 15, 16),
            ms: frames::<2>(art!("ms"), 20, 11)[1].clone(),
            // These motion strips have a blank first frame and idleframe=1.
            connections: [
                art!("tcp0").as_slice(),
                art!("tcp1").as_slice(),
                art!("tcp2").as_slice(),
                art!("tcp3").as_slice(),
            ]
            .map(|bytes| frames::<2>(bytes, 16, 17)[1].clone()),
        }
    }

    fn digit(&self, ch: u8) -> &Bitmap {
        &self.digits[CHARS.iter().position(|&c| c == ch).unwrap_or(1)]
    }

    fn number(&self, ui: &mut Ui<'_>, right: f32, top: f32, text: &str) {
        let mut x = number_left(right, text);
        for ch in text.bytes() {
            if ch != b' ' {
                sprite(ui, self.digit(ch), x, top);
            }
            x += advance(ch);
        }
    }

    fn draw(&self, ui: &mut Ui<'_>, motion: &Motion, shaping: super::shaping::Status) {
        sprite(ui, &self.face, 0., 0.);
        // disp10 maps ping_val 0 to grey and 1..3 to the same colored pair.
        // Without cFosSpeed, even a zero-ms reply is a known Ping.
        let has_latency = motion.ping.value.is_some();
        let arrows = usize::from(shaping.ping_known.unwrap_or(has_latency));
        sprite(ui, &self.arrows[arrows], 4., 5.);
        if has_latency {
            self.number(ui, 56., 7., &motion.ping.text);
            sprite(ui, &self.ms, 53., 9.);
        }
        let index = match motion.connections.value.unwrap_or_default() {
            0 => 0,
            1..=5 => 1,
            6..=50 => 2,
            _ => 3,
        };
        sprite(ui, &self.connections[index], 73., 4.);
        self.number(ui, 112., 7., &motion.connections.text);
        for (lane, y, x, flow, gain) in [
            (&self.down, 22., 11., &motion.down, shaping.rx),
            (&self.up, 41., 5., &motion.up, shaping.tx),
        ] {
            lane.draw(ui, x, y, flow.bar_frame(), flow.light(), gain);
            self.number(ui, 112., y + 3., &flow.number.text);
        }
    }
}

// CPUI consumes straight RGBA. Weight colors by coverage while filtering
// so the transparent part of a sprite cannot introduce a dark fringe.
fn mix(a: &[u8], b: &[u8], t: f32, out: &mut [u8]) {
    let left = a[3] as f32 * (1. - t);
    let right = b[3] as f32 * t;
    let alpha = left + right;
    if alpha < 0.5 {
        out.fill(0);
        return;
    }
    for i in 0..3 {
        out[i] = ((a[i] as f32 * left + b[i] as f32 * right) / alpha).round() as u8;
    }
    out[3] = alpha.round() as u8;
}

// One buffer per animated strip. The renderer may still hold the previous
// frame. Only reuse pixels when no one else owns or borrows them.
#[derive(Default)]
struct Strip {
    cached: Option<(f32, Bitmap)>,
    pixels: Option<Arc<[u8]>>,
}

impl Strip {
    fn frame(&mut self, frames: &[Bitmap], phase: f32) -> Bitmap {
        let phase = phase.clamp(0., (frames.len() - 1) as f32);
        if let Some((last, image)) = &self.cached
            && *last == phase
        {
            return image.clone();
        }
        self.cached = None;
        let a = &frames[phase.floor() as usize];
        let t = phase.fract();
        if t == 0. {
            self.pixels = None;
            return a.clone();
        }
        let b = &frames[phase.ceil() as usize];
        let (w, h) = a.size();
        let len = a.rgba().len();
        if self
            .pixels
            .as_mut()
            .and_then(Arc::get_mut)
            .is_none_or(|p| p.len() != len)
        {
            self.pixels = Some(Arc::from_iter(std::iter::repeat_n(0, len)));
        }
        let pixels = self.pixels.as_mut().unwrap();
        let out = Arc::get_mut(pixels).expect("exclusive animation buffer");
        let pairs = a.rgba().chunks_exact(4).zip(b.rgba().chunks_exact(4));
        for ((a, b), dst) in pairs.zip(out.chunks_exact_mut(4)) {
            mix(a, b, t, dst);
        }
        // A fresh CPUI bitmap key is required even if its storage was reused.
        let image = Bitmap::from_rgba(w, h, Arc::clone(pixels)).unwrap();
        self.cached = Some((phase, image.clone()));
        image
    }
}

fn sprite(ui: &mut Ui<'_>, image: &Bitmap, x: f32, y: f32) {
    let (w, h) = image.size();
    let layer = Style::stack()
        .absolute()
        .left(x)
        .top(y)
        .size(w as f32, h as f32);
    ui.container(layer).children(|ui| {
        ui.image(image).size(w as f32, h as f32);
    });
}

// format=r. The 13px bitmaps include 3px of right overhang.
fn number_left(right: f32, text: &str) -> f32 {
    right - 3. - text.bytes().map(advance).sum::<f32>()
}

fn advance(ch: u8) -> f32 {
    match ch {
        b'2' | b'3' | b'5' | b'7' => 7.,
        b'M' => 10.,
        b'G' => 9.,
        b'.' => 6.,
        _ => 8.,
    }
}

pub(super) fn draw(ui: &mut Ui<'_>, reading: Reading, now: Instant) -> Cadence {
    let panel = ui.local("liquid-crystal", || {
        Rc::new((Skin::load(), RefCell::new(Motion::default())))
    });
    let mut motion = panel.1.borrow_mut();
    let cadence = motion.advance(reading, now);
    ui.container(Style::stack().size(WIDTH, HEIGHT))
        .children(|ui| panel.0.draw(ui, &motion, reading.shaping));
    cadence
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_cps_fields_match_the_text_sections_and_reference_positions() {
        let ini = include_str!("../../../skin/liquid_crystal_skin/net.ini");
        for (section, value, rect) in [
            ("[disp8]", "value=rx_cps", "rect=47,25,112,38"),
            ("[disp9]", "value=tx_cps", "rect=47,44,112,57"),
        ] {
            let fields = ini
                .split_once(section)
                .unwrap()
                .1
                .split('[')
                .next()
                .unwrap();
            for entry in [
                value,
                "method=text",
                rect,
                "font=num_chars",
                "digits=5",
                "style=d",
                "decimals=1",
                "flags=b",
                "format=r",
            ] {
                assert!(
                    fields.lines().any(|line| line == entry),
                    "{section} {entry}"
                );
            }
            assert!(!fields.contains("updatetime="));
        }
        // In the publisher's liquid_crystal_shot_sm.png the skin origin is
        // (9,10), the labels start at (82,35) and (89,54), and both K frames
        // start at x=110. Compare in skin coordinates at native resolution.
        for (text, expected) in [("35.1K", 73.), ("4.7K", 80.)] {
            assert_eq!(number_left(112., text), expected);
            assert_eq!(
                expected + text.bytes().take(text.len() - 1).map(advance).sum::<f32>(),
                101.
            );
        }
    }

    #[test]
    fn supplied_skin_matches_layout_and_masks_the_red_color_key() {
        let ini = include_str!("../../../skin/liquid_crystal_skin/net.ini");
        for entry in [
            "transparentcolor=255,0,0",
            "fontbitmapchars=0 123456789KMGT.",
            "rect=15,22,69,40",
            "rect=15,41,69,59",
            "rect=17,7,56,20",
        ] {
            assert!(ini.lines().any(|line| line == entry));
        }
        let skin = Skin::load();
        assert_eq!(skin.face.size(), (117, 61));
        assert_eq!(skin.digits.len(), CHARS.len());
        let img = decode(art!("rx_bar"));
        assert!(img.rows().take(18).flatten().all(|p| p.0[3] == 0));
        assert!(img.rows().skip(18).flatten().any(|p| p.0[3] == 255));
    }

    #[test]
    fn lights_keep_the_original_travel_and_a_fixed_base_on_contact() {
        for bytes in [art!("rx_bullet").as_slice(), art!("tx_bullet").as_slice()] {
            let original = frames::<14>(bytes, 11, 18);
            let poses = light_frames(bytes);
            assert_eq!(poses.len(), 9);
            for (pose, source) in poses[1..].iter().zip(&original) {
                assert_eq!(pose.rgba(), source.rgba());
            }
            let contact = Strip::default().frame(&poses, 0.5);
            assert_ne!(contact.rgba(), original[0].rgba());
            let bottom = 17 * 11 * 4;
            assert_eq!(&contact.rgba()[bottom..], &original[0].rgba()[bottom..]);
        }
    }

    #[test]
    fn fading_transparent_pixels_preserves_the_lit_color() {
        let mut out = [0; 4];
        mix(&[240, 80, 8, 255], &[0; 4], 0.5, &mut out);
        assert_eq!(out, [240, 80, 8, 128]);
        let skin = Skin::load();
        let frames = &skin.down.bar;
        let mut strip = Strip::default();
        assert_eq!(strip.frame(frames, 25.).rgba(), frames[25].rgba());
        assert_ne!(strip.frame(frames, 0.25).rgba(), frames[0].rgba());
        assert_ne!(strip.frame(frames, 0.25).rgba(), frames[1].rgba());
    }

    #[test]
    fn animation_reuses_released_pixels_and_preserves_in_flight_frames() {
        let skin = Skin::load();
        let frames = &skin.down.bar;
        let mut strip = Strip::default();
        let first = strip.frame(frames, 0.25);
        let ptr = first.rgba().as_ptr();
        drop(first);
        let live = strip.frame(frames, 0.5);
        assert_eq!(live.rgba().as_ptr(), ptr);
        let before = live.rgba().to_vec();
        let next = strip.frame(frames, 0.75);
        assert_ne!(next.rgba().as_ptr(), ptr);
        assert_eq!(live.rgba(), before.as_slice());
        assert_ne!(next.rgba(), live.rgba());
        assert_eq!(
            next.rgba().as_ptr(),
            strip.frame(frames, 0.75).rgba().as_ptr()
        );
        let idle = strip.frame(frames, 0.);
        assert_eq!(idle.rgba().as_ptr(), frames[0].rgba().as_ptr());
        assert!(strip.pixels.is_none());
    }

    struct Preview(Reading, Instant);
    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            draw(ui, self.0, self.1);
        }
    }

    #[test]
    fn arrow_colors_follow_ping_status_and_highlights_follow_only_shaping() {
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut view = cpui::Offscreen::new_transparent(WIDTH, HEIGHT, 1.).unwrap();
        let mut data = Preview(Reading::default(), Instant::now());
        let mut arrows = |ping_known, ping_ms, tx, rx, rates| {
            data.0.selected = Some(1);
            data.0.rates = rates;
            data.0.ping_ms = ping_ms;
            data.0.shaping = super::super::shaping::Status { ping_known, tx, rx };
            data.1 += std::time::Duration::from_secs(1);
            ctx.frame(&mut view, &mut data);
            // Sample an opaque pixel in each arrow at native resolution.
            [7, 12].map(|x| view.snapshot().pixels[11 * WIDTH as usize + x].to_be_bytes())
        };
        let busy = Some((100_000_000, 100_000_000));
        let grey = arrows(None, None, 0, 0, None);
        let colored = arrows(None, Some(0), 0, 0, None);
        let [[_, r, g, b], [_, red, green, blue]] = colored;
        assert!(g > r && g > b);
        assert!(red > green && green > blue);
        assert_ne!(colored, grey);
        assert_eq!(arrows(None, None, 0, 0, busy), grey);
        assert_eq!(arrows(None, Some(208), 0, 0, busy), colored);
        assert_eq!(arrows(Some(false), Some(15), 0, 0, busy), grey);
        assert_eq!(arrows(Some(true), None, 0, 0, None), colored);
        let upload = arrows(Some(true), None, 100, 0, None);
        let download = arrows(Some(true), None, 0, 100, None);
        assert!(upload[0][2] > g);
        assert_eq!(upload[1], colored[1]);
        assert_eq!(download[0], colored[0]);
        assert!(download[1][1] > red);
        assert_eq!(arrows(None, Some(15), 0, 0, busy), colored);
    }

    #[test]
    fn missing_ping_clears_the_entire_field_and_zero_is_a_valid_reply() {
        struct Background(Bitmap);
        impl cpui::App for Background {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.container(Style::stack().size(WIDTH, HEIGHT))
                    .children(|ui| sprite(ui, &self.0, 0., 0.));
            }
        }
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut view = cpui::Offscreen::new_transparent(WIDTH, HEIGHT, 1.).unwrap();
        let mut data = Preview(
            Reading {
                selected: Some(1),
                ping_ms: Some(208),
                connections: Some(61),
                rates: Some((36557, 4874)),
                ..Reading::default()
            },
            Instant::now(),
        );
        ctx.frame(&mut view, &mut data);
        let live = view.snapshot().pixels.to_vec();
        data.0.ping_ms = Some(0);
        data.1 += std::time::Duration::from_secs(1);
        ctx.frame(&mut view, &mut data);
        let local = view.snapshot().pixels.to_vec();
        data.0.ping_ms = None;
        data.1 += std::time::Duration::from_secs(1);
        ctx.frame(&mut view, &mut data);
        let timeout = view.snapshot().pixels.to_vec();
        data.0.ping_ms = Some(208);
        data.1 += std::time::Duration::from_secs(1);
        ctx.frame(&mut view, &mut data);
        let recovered = view.snapshot().pixels.to_vec();
        ctx.frame(&mut view, &mut Background(face()));
        let background = view.snapshot();
        // Between the arrow and connection sprites, both digits and unit disappear.
        for y in 7..20 {
            let row = y * WIDTH as usize;
            let field = row + 19..row + 73;
            assert_eq!(timeout[field.clone()], background.pixels[field.clone()]);
            assert_eq!(live[field.clone()], recovered[field]);
        }
        for x in [7, 12] {
            let pixel = 11 * WIDTH as usize + x;
            assert_eq!(live[pixel], local[pixel]);
            assert_ne!(live[pixel], timeout[pixel]);
        }
        let split = 22 * WIDTH as usize;
        assert_ne!(&local[..split], &timeout[..split]);
        assert_ne!(&live[..split], &local[..split]);
        assert_eq!(&local[split..], &timeout[split..]);
        assert_ne!(&live[..split], &timeout[..split]);
        assert_eq!(&live[split..], &timeout[split..]);
        assert!(!live.contains(&0xffff0000));
    }

    #[test]
    fn numeric_fields_fit_the_supplied_font() {
        use super::super::digits;
        for value in (0..64).map(|i| 1u64 << i).chain([u64::MAX]) {
            for (label, slots) in [(digits::rate(value), 5), (digits::compact(value), 3)] {
                assert!(label.len() <= slots && label.bytes().all(|b| CHARS.contains(&b)));
                assert!(label.bytes().map(advance).sum::<f32>() + 3. <= slots as f32 * 13.);
            }
        }
    }
}
