//! rack 0.1.16 artwork in logical pixels.
use cpui::{Bitmap, Color, ColorStop, GradientShape, Rect, Style, Ui};
use std::cell::RefCell;
use std::collections::HashMap;

type Png = &'static [u8];

macro_rules! png {
    ($name:literal) => {
        include_bytes!(concat!("../../../assets/windows/rack/art/", $name, ".png"))
    };
}

const LETTER: Png = png!("letter");
const BASKET: [Png; 4] = [
    png!("basket_3"),
    png!("basket_0"),
    png!("basket_2"),
    png!("basket_1"),
];
// The first two themes have byte-identical envelope layers. The test below
// checks both original files against the single copy embedded in Xoop.
const SHARED_BACK: Png = png!("envelope_0_back");
const SHARED_FRONT: Png = png!("envelope_0_front");
const BACK: [Png; 4] = [
    SHARED_BACK,
    SHARED_BACK,
    png!("envelope_2_back"),
    png!("envelope_3_back"),
];
const FRONT: [Png; 4] = [
    SHARED_FRONT,
    SHARED_FRONT,
    png!("envelope_2_front"),
    png!("envelope_3_front"),
];

impl super::RackConfig {
    pub(crate) fn previews() -> [&'static [u8]; 4] {
        [
            png!("theme_0"),
            png!("theme_1"),
            png!("theme_2"),
            png!("theme_3"),
        ]
    }
}

#[test]
fn shared_art_preserves_each_theme_and_layer() {
    let check = |bytes: &[u8], name: &str| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let file = root
            .join("assets/windows/rack/art")
            .join(format!("{name}.png"));
        assert!(bytes == std::fs::read(file).unwrap().as_slice(), "{name}");
    };
    check(LETTER, "letter");
    for (i, preview) in super::RackConfig::previews().into_iter().enumerate() {
        let basket = [3, 0, 2, 1][i];
        let envelope = [1, 0, 2, 3][i];
        check(preview, &format!("theme_{i}"));
        check(BASKET[i], &format!("basket_{basket}"));
        check(BACK[i], &format!("envelope_{envelope}_back"));
        check(FRONT[i], &format!("envelope_{envelope}_front"));
    }
}

thread_local! {
    static DECODED: RefCell<HashMap<usize,Bitmap>> = RefCell::default();
    static FRAMES: RefCell<(usize,HashMap<i32,Bitmap>)> = RefCell::default();
}

pub(super) fn release_images() {
    drop(FRAMES.take());
    drop(DECODED.take());
}

fn bitmap(png: Png) -> Bitmap {
    DECODED.with_borrow_mut(|cache| {
        // All textures are immutable static slices. Their addresses are
        // stable cache keys without hashing an entire PNG on each frame.
        cache
            .entry(png.as_ptr().addr())
            .or_insert_with(|| {
                let img = image::load_from_memory(png)
                    .expect("bundled rack texture")
                    .into_rgba8();
                Bitmap::from_rgba(img.width(), img.height(), img.into_raw()).unwrap()
            })
            .clone()
    })
}
fn layer(x: f32, y: f32, w: f32, h: f32) -> Style {
    Style::stack().absolute().left(x).top(y).size(w, h)
}
fn sprite(ui: &mut Ui<'_>, img: &Bitmap, cx: f32, top: f32, w: f32, h: f32) {
    ui.container(layer(cx - w * 0.5, top, w, h)).children(|ui| {
        ui.image(img).size(w, h);
    });
}
pub(super) fn rope(
    ui: &mut Ui<'_>,
    theme: i32,
    left: f32,
    right: f32,
    y: f32,
    sag: f32,
    scale: f32,
) {
    let (main, shine, width) = match theme {
        1 => (0xadb0b0, 0xf2f0e8, 1.9),
        2 => (0xbaa68a, 0xebdeca, 2.3),
        3 => (0x575c63, 0x949ca3, 1.65),
        _ => (0x8a96a6, 0xc7cfd9, 1.6),
    };
    let w = right - left;
    if w <= 0. {
        return;
    }
    let h = sag.abs() + 8. * scale;
    ui.container(layer(left, y - 4. * scale + sag.min(0.), w, h))
        .children(|ui| {
            ui.canvas(w, h).pointer_events_none().paint(|p| {
                let point = |t: f32, dy: f32| {
                    (
                        w * t,
                        4. * scale - sag.min(0.) + 4. * sag * t * (1. - t) + dy * scale,
                    )
                };
                let steps = (w / 10.).ceil().clamp(64., 320.) as usize;
                for (shift, diameter, c, alpha) in [
                    (1.2, width + 1., 0, 0.12),
                    (0., width, main, 1.),
                    (-0.45, 0.65, shine, 0.86),
                ] {
                    for i in 0..steps {
                        let t = i as f32 / steps as f32;
                        let end = (i + 1) as f32 / steps as f32;
                        let mid = (t + end) * 0.5;
                        let fade = (mid.min(1. - mid) / 0.08).min(1.);
                        p.line(
                            point(t, shift),
                            point(end, shift),
                            diameter * scale,
                            Color::hex(c).alpha(alpha * fade),
                        );
                    }
                }
            });
        });
}
pub(super) fn clip(ui: &mut Ui<'_>, theme: i32, cx: f32, rope_y: f32, s: f32) {
    let [a, b, c, edge] = match theme {
        1 => [0xfaf7f2, 0xf2f0e8, 0xe8e3d9, 0xc2bfb5],
        2 => [0xebd6bd, 0xdec4a3, 0xccb08a, 0xad8f69],
        3 => [0x6e757d, 0x575e66, 0x454c52, 0x424a4f],
        _ => [0xe6ebf2, 0xdbe3ed, 0xc2ccd9, 0x8a99ab],
    };
    let (w, h) = (12. * s, 26. * s);
    let wood = theme == 2;
    let r = if wood { 2.4 * s } else { 3. * s };
    ui.container(layer(cx - 5. * s, rope_y - 8.68 * s, w, h))
        .children(|ui| {
            ui.canvas(w, h).pointer_events_none().paint(|p| {
                let rect = |x: f32, y: f32, w: f32, h: f32| Rect::new(x * s, y * s, w * s, h * s);
                if wood {
                    p.rounded(rect(2.6, 1., 8., 24.), r, Color::hex(0xc7a882));
                }
                p.rounded(rect(0.7, 0.7, 8.6, 24.6), r, Color::hex(edge));
                p.fill_gradient(
                    rect(1.3, 1.3, 7.4, 23.4),
                    r - 0.3 * s,
                    GradientShape::Linear(90.),
                    &[
                        ColorStop::new(Color::hex(a), 0.),
                        ColorStop::new(Color::hex(b), 0.5),
                        ColorStop::new(Color::hex(c), 1.),
                    ],
                );
                if wood {
                    let grain = Color::hex(0x8a6338).alpha(0.26);
                    p.line((4. * s, 5. * s), (4.4 * s, 20. * s), 0.45 * s, grain);
                    p.rounded(rect(7.1, 11.9, 2.8, 3.2), 1.4 * s, grain);
                } else {
                    p.line(
                        (3. * s, 4. * s),
                        (3. * s, 22. * s),
                        0.7 * s,
                        Color::hex(0xffffff).alpha(if theme == 3 { 0.18 } else { 0.5 }),
                    );
                }
                p.rounded(
                    rect(2.5, 7.98, 5., 1.4),
                    0.7 * s,
                    Color::hex(edge).alpha(0.72),
                );
            });
        });
}

pub(super) fn envelope(ui: &mut Ui<'_>, theme: i32, cx: f32, rope_y: f32, s: f32, open: f32) {
    let idx = theme.clamp(0, 3) as usize;
    let w = 70. * s;
    let h = w * 376. / 340.;
    let y = rope_y + 8. * s;
    sprite(ui, &bitmap(BACK[idx]), cx, y, w, h);
    clip(ui, theme, cx, rope_y, s);
    let paper = w * 65. / 85.;
    sprite(
        ui,
        &bitmap(LETTER),
        cx,
        y + 0.18 * (1. - open.clamp(0., 1.05)) * h,
        paper,
        paper * 312. / 288.,
    );
    sprite(ui, &bitmap(FRONT[idx]), cx, y, w, h);
}
// Keep the hook fixed. Filter in premultiplied alpha to avoid a dark
// fringe at fractional offsets, then return straight RGBA.
fn swing(theme: usize, angle: f32) -> Bitmap {
    FRAMES.with_borrow_mut(|(current, frames)| {
        if *current != theme {
            frames.clear();
            *current = theme;
        }
        let key = (angle.clamp(-4., 4.) * 24.).round() as i32;
        // Keep nearby poses for the return swing without accumulating every
        // angle visited by a permanently visible rack. Preserve sub-degree steps.
        if frames.len() >= 24 && !frames.contains_key(&key) {
            frames.retain(|angle, _| angle.abs_diff(key) <= 11);
        }
        frames
            .entry(key)
            .or_insert_with(|| {
                let src = bitmap(BASKET[theme]);
                let (w, h) = src.size();
                let (sin, cos) = (key as f32 / 24.).to_radians().sin_cos();
                let mut out = vec![0u8; (w * h * 4) as usize];
                let pivot = (w as f32 * 0.5 - 0.5, h as f32 * 0.125 - 0.5);
                for (i, pixel) in out.chunks_exact_mut(4).enumerate() {
                    let x = (i as u32 % w) as f32 - pivot.0;
                    let y = (i as u32 / w) as f32 - pivot.1;
                    let u = cos * x + sin * y + pivot.0;
                    let v = cos * y - sin * x + pivot.1;
                    if u < 0. || v < 0. || u >= (w - 1) as f32 || v >= (h - 1) as f32 {
                        continue;
                    }
                    let (fx, fy) = (u.fract(), v.fract());
                    let pos = v as usize * w as usize + u as usize;
                    let mut sum = [0.; 4];
                    for (offset, weight) in [
                        (0, (1. - fx) * (1. - fy)),
                        (1, fx * (1. - fy)),
                        (w as usize, (1. - fx) * fy),
                        (w as usize + 1, fx * fy),
                    ] {
                        let sample = &src.rgba()[(pos + offset) * 4..];
                        let a = weight * sample[3] as f32;
                        sum[3] += a;
                        for k in 0..3 {
                            sum[k] += sample[k] as f32 * a;
                        }
                    }
                    if sum[3] > 0. {
                        for k in 0..3 {
                            pixel[k] = (sum[k] / sum[3]).round() as u8;
                        }
                        pixel[3] = sum[3].round() as u8;
                    }
                }
                Bitmap::from_rgba(w, h, out).unwrap()
            })
            .clone()
    })
}
#[test]
fn basket_frames_are_bounded_and_can_be_rebuilt_after_idle() {
    release_images();
    let first = swing(0, -1.);
    for angle in -24..=2 {
        swing(0, angle as f32 / 24.);
    }
    FRAMES.with_borrow(|(_, frames)| assert!(frames.len() <= 24));
    release_images();
    FRAMES.with_borrow(|(_, frames)| assert!(frames.is_empty()));
    DECODED.with_borrow(|images| assert!(images.is_empty()));
    assert_eq!(first.rgba(), swing(0, -1.).rgba());
    release_images();
}

pub(super) fn basket(ui: &mut Ui<'_>, theme: i32, cx: f32, rope_y: f32, s: f32, angle: f32) {
    let idx = theme.clamp(0, 3) as usize;
    let size = 112. * s * if idx == 2 { 1.05 } else { 1. };
    let img = if angle.abs() < 0.001 {
        bitmap(BASKET[idx])
    } else {
        swing(idx, angle)
    };
    sprite(
        ui,
        &img,
        cx,
        rope_y - size * 0.125 + if idx == 1 { 2. * s } else { 0. },
        size,
        size,
    );
}
pub(super) fn note(ui: &mut Ui<'_>, theme: i32, x: f32, y: f32, w: f32, h: f32, color: i32) {
    let (base, edge, fold) = match (theme == 3, color.rem_euclid(3)) {
        (true, 1) => (0x5c8570, 0x456b59, 0x476e5c),
        (true, 2) => (0x786e9e, 0x5c5280, 0x615785),
        (true, 0) => (0x9e8c57, 0x7a6b3d, 0x807042),
        (false, 1) => (0xcff2de, 0xa8dec2, 0xb3e3cc),
        (false, 2) => (0xe3dbfa, 0xc9bfed, 0xd1c7f0),
        _ => (0xfbf0cf, 0xe8d67a, 0xeddc87),
    };
    if w < 2. || h < 2. {
        return;
    }
    ui.container(layer(x, y, w, h)).children(|ui| {
        ui.canvas(w, h).pointer_events_none().paint(|p| {
            p.rounded(Rect::new(0., 0., w, h), 5., Color::hex(edge));
            p.rounded(Rect::new(0.7, 0.7, w - 1.4, h - 1.4), 4.3, Color::hex(base));
            let side = w.min(h).min(14.);
            for i in 1..side as usize {
                let t = i as f32;
                p.line(
                    (w - side, h - t),
                    (w - side + t, h - side),
                    1.,
                    Color::hex(fold),
                );
            }
        });
    });
}
