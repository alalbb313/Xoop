//! PatinaEffect. Work at most at 480 px on the longest side and
//! retain that result between editor frames. A gesture never recompresses
//! the last preview: rendering always starts with the unmodified selection.
use super::*;
use image::{GenericImageView, Rgb, RgbImage, codecs::jpeg::JpegEncoder};
use std::cell::RefCell;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    region: Region,
    seed: u32,
    strength: u8,
    green: bool,
    stamp: bool,
    plan: u8,
    size: u8,
    latin: bool,
    cursor: bool,
}

pub(super) struct State {
    pub(super) green: bool,
    pub(super) stamp: bool,
    pub(super) plan: u8,
    pub(super) size: u8,
    pub(super) popup: bool,
    seed: u32,
    pub(super) redo: bool,
    cache: RefCell<Option<(Key, Bitmap)>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            green: true,
            stamp: true,
            plan: 0,
            size: 20,
            popup: false,
            seed: 1,
            redo: false,
            cache: Default::default(),
        }
    }
}
impl State {
    pub(super) fn invalidate(&mut self) {
        self.redo = false;
        self.cache.get_mut().take();
    }
    pub(super) fn start(&mut self) {
        use std::time::{SystemTime, UNIX_EPOCH};
        self.invalidate();
        self.seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_string()
            .bytes()
            .fold(2166136261u32, |h, c| {
                (h ^ u32::from(c)).wrapping_mul(16777619)
            })
            .max(1);
    }
    pub(super) fn option(&mut self, tool: Tool) {
        match tool {
            Tool::PatinaGreen => self.green = !self.green,
            Tool::PatinaStamp => {
                self.popup = !(self.stamp && self.popup);
                self.stamp = self.popup;
                if self.popup {
                    self.plan = 0;
                }
            }
            Tool::PatinaPlan(id) => {
                self.plan = id.min(2);
                self.stamp = true;
            }
            _ => (),
        }
    }
}

impl Board {
    pub(super) fn undo_patina(&mut self, redo: bool) -> bool {
        if self.tool == Tool::Patina && !redo {
            self.patina.redo = true;
            self.patina.popup = false;
            self.tool = Tool::Move;
            return true;
        }
        if redo && self.patina.redo && self.selected.is_some() {
            self.patina.redo = false;
            self.tool = Tool::Patina;
            self.width = self.widths[Tool::Patina.width_index()];
            return true;
        }
        self.patina.invalidate();
        false
    }

    fn tile(&self, region: Region, preview: bool) -> Bitmap {
        let options = &self.patina;
        let key = Key {
            region,
            seed: options.seed,
            strength: self.width.round().clamp(0., 100.) as u8,
            green: options.green,
            stamp: options.stamp,
            plan: options.plan,
            size: options.size,
            latin: !matches!(tr("截图"), "截图" | "螢幕截圖" | "截圖"),
            cursor: self.show_cursor,
        };
        // The native editor also waits until mouse-up when the viewport moves.
        let moving = matches!(
            self.drag,
            Some(Drag::Resize(..) | Drag::Move(..) | Drag::Width(..) | Drag::PatinaSize(..))
        );
        if !self.live
            && let Some((old, bmp)) = &*options.cache.borrow()
            && (*old == key || (preview && moving))
        {
            return bmp.clone();
        }
        let mut canvas = if !self.show_cursor
            && self.marks().next().is_none()
            && self.watermark.style.text.is_empty()
        {
            // Sampling directly avoids copying a second full-resolution screen.
            let (w, h) = self.source.size();
            let source =
                image::ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, self.source.rgba()).unwrap();
            let cut = source.view(region.x, region.y, region.w, region.h);
            thumbnail(&*cut)
        } else {
            thumbnail(&self.render_content(region))
        };
        apply(&mut canvas, key);
        let (w, h) = canvas.dimensions();
        let pixels = image::DynamicImage::ImageRgb8(canvas).into_rgba8();
        let bitmap = Bitmap::from_rgba(w, h, pixels.into_raw()).unwrap();
        if !self.live {
            *options.cache.borrow_mut() = Some((key, bitmap.clone()));
        }
        bitmap
    }

    pub(super) fn export_patina(&self, region: Region) -> RgbaImage {
        let bitmap = self.tile(region, false);
        let (w, h) = bitmap.size();
        let view = image::ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, bitmap.rgba()).unwrap();
        image::imageops::resize(
            &view,
            region.w,
            region.h,
            image::imageops::FilterType::Triangle,
        )
    }

    pub(super) fn preview_patina(&self, ui: &mut Ui<'_>, view: View) {
        let Some(region) = self.selected else {
            return;
        };
        let area = view.rect(region);
        let tile = self.tile(region, true);
        ui.container(
            Style::row()
                .absolute()
                .left(area.x)
                .top(area.y)
                .size(area.w, area.h),
        )
        .children(|ui| {
            ui.image(&tile).size(area.w, area.h);
        });
    }
}

fn thumbnail(source: &impl GenericImageView<Pixel = Rgba<u8>>) -> RgbImage {
    let (w, h) = source.dimensions();
    let scale = (480. / w.max(h) as f32).min(1.);
    let (w, h) = (
        (w as f32 * scale).round().max(1.) as u32,
        (h as f32 * scale).round().max(1.) as u32,
    );
    RgbImage::from_fn(w, h, |x, y| {
        let [r, g, b, a] = image::imageops::sample_bilinear(
            source,
            (x as f32 + 0.5) / w as f32,
            (y as f32 + 0.5) / h as f32,
        )
        .unwrap()
        .0;
        Rgb([r, g, b].map(|v| 255 - ((255 - v) as u16 * a as u16 / 255) as u8))
    })
}

// Same integer YUV conversion, chroma offsets and partial blend as greenify.
fn greenify(canvas: &mut RgbImage) {
    for p in canvas.pixels_mut() {
        let [r, g, b] = p.0.map(i32::from);
        let y = (77 * r + 150 * g + 29 * b) >> 8;
        let u = (((-43 * r - 85 * g + 128 * b) >> 8) - 1).clamp(-128, 127);
        let v = (((128 * r - 107 * g - 21 * b) >> 8) - 1).clamp(-128, 127);
        let shifted = [
            (y << 16) + 91881 * v,
            (y << 16) - 22553 * u - 46802 * v,
            (y << 16) + 116130 * u,
        ];
        for (c, n) in p.0.iter_mut().zip(shifted) {
            let from = i32::from(*c);
            *c = (from + (((n >> 16).clamp(0, 255) - from) as f32 * 0.58) as i32) as u8;
        }
    }
}

struct Rand(u32);
impl Rand {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 % 100000) as f64 / 100000.
    }
    fn range(&mut self, a: i32, b: i32) -> i32 {
        (self.next() * f64::from(b - a) + f64::from(a)).round() as i32
    }
    fn shuffle(&mut self, deck: &mut [&str]) {
        for i in (1..deck.len()).rev() {
            deck.swap(i, (self.next() * (i + 1) as f64) as usize);
        }
    }
}

// PatinaEffect.cpp uses a fixed pool of fictional handles. Draw the fallback
// names first so that the last visible layer uses the interface language.
const ZH: [&str; 24] = [
    "蒙古上单",
    "Xoop 截图",
    "Xoop",
    "画笔小子",
    "PixelFan",
    "神奇海螺_0527",
    "梅川内库子",
    "贴吧_老哥_666",
    "momo_摸鱼选手",
    "_赛博考古家",
    "熬夜冠军_2333",
    "xswl_课代表本人",
    "打工人小张_996",
    "yyds_吃瓜路人",
    "emo_互联网青年",
    "dddd_懂王本王",
    "绷不住了_老哥asdas",
    "电子木鱼_007",
    "赛博菩萨_541",
    "退堂鼓_冠军_541",
    "互联网_嘴替v2",
    "吃瓜_第一线233",
    "热心网友_9527",
    "显眼包_本包ovo",
];
const LATIN: [&str; 24] = [
    "ScreenCapture",
    "Xoop",
    "PixelFan",
    "Based_Department",
    "TouchGrassEnjoyer",
    "certified_yapper",
    "DeluluEnjoyer",
    "MainCharacter_Energy",
    "NPC_Energy",
    "Glitch_In_The_Matrix",
    "ChronicallyOnline",
    "Professional_Overthinker",
    "MemeArchivist_2000",
    "Ctrl_Alt_Defeat",
    "xX_PixelGoblin_Xx",
    "Chaos_Gremlin",
    "LowBattery_Human",
    "EmotionalSupportNPC",
    "Doom_Scroller",
    "CopiumDealer",
    "MemeDealer_2000",
    "Definitely_Human",
    "404_NotFound",
    "SegFault_Survivor",
];

fn names(random: &mut Rand, latin: bool, count: usize) -> Vec<String> {
    let (mut native, foreign) = if latin { (LATIN, ZH) } else { (ZH, LATIN) };
    let mut more: Vec<_> = foreign
        .into_iter()
        .filter(|n| !native.contains(n))
        .collect();
    random.shuffle(&mut native);
    random.shuffle(&mut more);
    more.into_iter()
        .take(count.saturating_sub(native.len()))
        .chain(native)
        .take(count)
        .map(|s| if latin { s.to_owned() } else { format!("@{s}") })
        .collect()
}

struct Stamp {
    text: String,
    position: Point,
    size: f32,
    right: bool,
}
impl cpui::App for Stamp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let (w, h) = ui.window_size();
        ui.canvas(w, h).paint(|p| {
            let font = Font::ui(self.size);
            let x =
                self.position.0 - p.measure(font, &self.text) * if self.right { 1. } else { 0.5 };
            let y = self.position.1 - self.size * 1.22;
            p.text(font, (x, y + 1.), &self.text, Color::hex(0));
            p.text(font, (x, y), &self.text, WHITE);
        });
    }
}
struct Stamps {
    target: cpui::Offscreen,
    ctx: cpui::Context,
    deck: std::vec::IntoIter<String>,
}
impl Stamps {
    fn draw(&mut self, canvas: &mut RgbImage, key: Key, random: &mut Rand) {
        let (w, h) = (canvas.width() as f32, canvas.height() as f32);
        let size = w / (22 + random.range(0, 7)) as f32 * (key.size as f32 / 24.).max(0.4);
        let shift = size * 0.5;
        let plan = random.range(0, key.plan as i32);
        let (x, y) = match plan {
            0 => (
                w - shift * 1.2 + random.range(-5, 5) as f32,
                h - shift + random.range(-5, 5) as f32,
            ),
            1 => (
                w * 0.5 + random.range(-10, 10) as f32,
                h - shift * 1.2 + random.range(-5, 5) as f32,
            ),
            _ => (
                w * 0.5 + random.range(-10, 10) as f32,
                h * 0.5 + shift + random.range(-10, 10) as f32,
            ),
        };
        let Some(text) = self.deck.next() else { return };
        let mut stamp = Stamp {
            text,
            position: (x.trunc(), y.trunc()),
            size: size.round().max(8.),
            right: plan == 0,
        };
        self.ctx.frame(&mut self.target, &mut stamp);
        for (p, &argb) in canvas.pixels_mut().zip(&self.target.snapshot().pixels) {
            if argb == 0 {
                continue;
            }
            let [a, r, g, b] = argb.to_be_bytes();
            for (dst, src) in p.0.iter_mut().zip([r, g, b]) {
                *dst = src.saturating_add((u16::from(*dst) * u16::from(255 - a) / 255) as u8);
            }
        }
    }
}

fn apply(canvas: &mut RgbImage, key: Key) {
    let (w, h) = canvas.dimensions();
    let rounds = ((key.strength as f32 * 0.45).round() as usize).clamp(1, 40);
    let mut random = Rand(key.seed);
    let mut stamps = if key.stamp {
        cpui::Offscreen::new_transparent(w as f32, h as f32, 1.)
            .ok()
            .map(|target| Stamps {
                target,
                ctx: cpui::Context::new(cpui::Theme::dark()),
                deck: names(&mut random, key.latin, rounds + 1).into_iter(),
            })
    } else {
        None
    };
    let mut jpeg = Vec::new();
    for i in 0..=rounds {
        if let Some(draw) = &mut stamps {
            draw.draw(canvas, key, &mut random);
        }
        if key.green {
            greenify(canvas);
        }
        if i == 0 {
            continue;
        }
        jpeg.clear();
        let quality = random.range(68, 76) as u8;
        if JpegEncoder::new_with_quality(&mut jpeg, quality)
            .encode(canvas.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .is_err()
        {
            break;
        }
        let Ok(decoded) = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg)
        else {
            break;
        };
        let decoded = decoded.into_rgb8();
        let mut axis = |extent: u32| {
            let d = random.range(-2, 2) as f32;
            (0..extent)
                .map(|pos| {
                    (((pos as f32 + d * 0.5) * extent as f32 / (extent as f32 + d).max(1.)).round()
                        as u32)
                        .min(extent - 1)
                })
                .collect::<Vec<_>>()
        };
        let xs = axis(w);
        let ys = axis(h);
        for (row, &y) in canvas.rows_mut().zip(&ys) {
            for (pixel, &x) in row.zip(&xs) {
                *pixel = *decoded.get_pixel(x, y);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn patina_uses_real_jpeg_on_the_selection_and_reuses_the_render_until_release() {
        let rgba = RgbaImage::from_fn(160, 110, |x, y| {
            Rgba([(x * y) as u8, (y * 11 + x * 3) as u8, (x * 23) as u8, 255])
        });
        let mut b = Board::new(Shot { x: 0, y: 0, rgba }, Action::Long, false).unwrap();
        b.primary = Tool::Copy;
        let crop = Region {
            x: 16,
            y: 8,
            w: 120,
            h: 80,
        };
        b.select(crop);
        let source = b.render(crop);
        b.command(Tool::Patina);
        b.patina.seed = 42;
        assert_eq!(b.width, 15.);
        b.command(Tool::PatinaGreen);
        b.command(Tool::PatinaStamp);
        b.command(Tool::PatinaStamp);
        assert!(!b.patina.green && !b.patina.stamp);
        let first = b.tile(crop, true);
        let painted = b.render(crop);
        assert_eq!(painted.dimensions(), (120, 80));
        assert_ne!(painted, source);
        b.drag = Some(Drag::Width(0., None));
        let view = View::new((160., 110.), b.full(), false, 42.);
        b.motion(view, (1., 0.));
        assert_eq!(b.width, 1.);
        assert!(std::ptr::eq(first.rgba(), b.tile(crop, true).rgba()));
        b.finish(None);
        let current = b.render(crop);
        assert_ne!(painted, current);
        b.undo(false);
        assert_eq!(b.render(crop), source);
        b.undo(true);
        assert_eq!(b.render(crop), current);
        b.command(Tool::PatinaGreen);
        assert_ne!(b.render(crop), current);
        b.command(Tool::Pen);
        assert_eq!(b.render(crop), source);
    }
    #[test]
    fn localized_patina_stamp_deck_is_distinct_and_cached_at_bounded_resolution() {
        for latin in [true, false] {
            let cards = names(&mut Rand(123), latin, 41);
            assert_eq!(
                cards
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len(),
                41
            );
            assert!(cards.iter().all(|n| n.starts_with('@') != latin));
        }
        let source = RgbaImage::from_pixel(1200, 300, Rgba([40, 40, 40, 255]));
        let mut canvas = thumbnail(&source);
        assert_eq!(canvas.dimensions(), (480, 120));
        let key = Key {
            region: Region {
                x: 0,
                y: 0,
                w: 1200,
                h: 300,
            },
            seed: 112233,
            strength: 1,
            green: false,
            stamp: true,
            plan: 0,
            size: 20,
            latin: true,
            cursor: false,
        };
        apply(&mut canvas, key);
        assert!(canvas.pixels().any(|p| p[0] > 160));
        assert!(canvas.rows().take(48).flatten().all(|p| p[0] < 65));
    }
}
