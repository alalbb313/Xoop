//! CoreText selects the system UI font and its exact tracking. The same
//! shaped line supplies both the measurement and the mask to the CPUI box.
use super::*;
use cpui::Bitmap;
use objc2::{AnyThread, runtime::AnyObject};
use objc2_app_kit::{
    NSFont, NSFontAttributeName, NSFontWeightBold, NSFontWeightRegular, NSFontWeightSemibold,
};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGBitmapContextCreate, CGContext, CGImageAlphaInfo};
use objc2_core_text::{CTLine, CTTypesetter};
use objc2_foundation::{NSAttributedString, NSDictionary, NSString, NSUserDefaults};
use std::{cell::RefCell, ptr, sync::LazyLock};

static SMOOTH: LazyLock<bool> = LazyLock::new(|| {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str("AppleFontSmoothing");
    defaults.objectForKey(&key).is_none() || defaults.integerForKey(&key) != 0
});

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct Face {
    size: u32,
    weight: u16,
    mono: bool,
}

struct Line {
    line: CFRetained<CTLine>,
    typesetter: CFRetained<CTTypesetter>,
    width: f32,
    offset: f32,
    raster: Option<(f32, f32, Rgba, Bitmap)>,
}

impl Line {
    fn new(text: &str, face: Face) -> Self {
        let size = f64::from(f32::from_bits(face.size));
        // SAFETY: AppKit constants, available on all supported macOS versions.
        let weight = unsafe {
            match face.weight {
                // The old system-family matcher selected Regular for
                // Medium, and Semibold for explicitly emphasized text.
                0..=549 => NSFontWeightRegular,
                550..=649 => NSFontWeightSemibold,
                _ => NSFontWeightBold,
            }
        };
        let font = face
            .mono
            .then(|| NSFont::fontWithName_size(&NSString::from_str("Menlo"), size))
            .flatten()
            .unwrap_or_else(|| NSFont::systemFontOfSize_weight(size, weight));
        // SAFETY: NSFontAttributeName takes an NSFont. The attributed
        // string retains the font and the line retains the string.
        let typesetter = unsafe {
            let attrs =
                NSDictionary::<_, AnyObject>::from_slices(&[NSFontAttributeName], &[font.as_ref()]);
            let value = NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(text),
                Some(&attrs),
            );
            CTTypesetter::with_attributed_string((*value).as_ref())
        };
        // SAFETY: a zero-length range from index zero spans the full string.
        let line = unsafe {
            typesetter.line(objc2_core_foundation::CFRange {
                location: 0,
                length: 0,
            })
        };
        // SAFETY: all three metrics out-parameters are optional.
        let width =
            unsafe { line.typographic_bounds(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
        let offset = (font.ascender() + font.descender()) * 0.5;
        Self {
            line,
            typesetter,
            width: width as f32,
            offset: offset as f32,
            raster: None,
        }
    }

    fn bitmap(&mut self, scale: f32, height: f32, color: Rgba) -> Option<Bitmap> {
        if let Some((dpi, h, c, bitmap)) = &self.raster
            && (*dpi, *h, *c) == (scale, height, color)
        {
            return Some(bitmap.clone());
        }
        let w = (self.width * scale).ceil() as usize + 4;
        let h = (height * scale).ceil() as usize + 4;
        if w > 8192 || h > 512 || w * h > 256 * 1024 {
            return None;
        }
        let mut mask = vec![0u8; w * h];
        // SAFETY: the alpha-only bitmap has h rows of w bytes each. The
        // context is released before the buffer is read, resized or moved.
        let ctx = unsafe {
            CGBitmapContextCreate(
                mask.as_mut_ptr().cast(),
                w,
                h,
                8,
                w,
                None,
                CGImageAlphaInfo::Only.0,
            )
        }?;
        let c = Some(&*ctx);
        CGContext::set_allows_antialiasing(c, true);
        CGContext::set_should_antialias(c, true);
        CGContext::set_allows_font_subpixel_positioning(c, true);
        CGContext::set_should_subpixel_position_fonts(c, true);
        CGContext::set_allows_font_subpixel_quantization(c, false);
        CGContext::set_should_subpixel_quantize_fonts(c, false);
        let lum = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
        let level = if *SMOOTH { (4. * lum).round() / 4. } else { 0. };
        CGContext::set_should_smooth_fonts(c, level > 0.);
        CGContext::set_gray_fill_color(c, f64::from(level), 1.);
        let baseline = ((height * 0.5 + self.offset) * scale - 0.5).ceil();
        CGContext::translate_ctm(c, 2., h as f64 - 2. - f64::from(baseline));
        CGContext::scale_ctm(c, f64::from(scale), f64::from(scale));
        // SAFETY: CTLineGetGlyphRuns returns a CFArray of CTRun objects. Each
        // run retains its font and matches the number of slots in both buffers.
        unsafe {
            use objc2_core_foundation::{
                CFArray, CFDictionary, CFRange, CFString, CFType, CGPoint,
            };
            use objc2_core_text::{CTFont, CTRun, kCTFontAttributeName};
            use std::ptr::NonNull;
            let runs = CFRetained::cast_unchecked::<CFArray<CTRun>>(self.line.glyph_runs());
            for run in runs.iter() {
                let attrs =
                    CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(run.attributes());
                let font = attrs.get(kCTFontAttributeName)?.downcast::<CTFont>().ok()?;
                let count = run.glyph_count() as usize;
                if count == 0 {
                    continue;
                }
                let mut glyphs = vec![0; count];
                let mut positions = vec![CGPoint::ZERO; count];
                let range = CFRange {
                    location: 0,
                    length: count as isize,
                };
                run.glyphs(range, NonNull::from(&mut glyphs[0]));
                run.positions(range, NonNull::from(&mut positions[0]));
                let q = 4. * f64::from(scale);
                for p in &mut positions {
                    p.x = (p.x * q - 0.5).ceil() / q;
                }

                font.draw_glyphs(
                    NonNull::from(&mut glyphs[0]),
                    NonNull::from(&mut positions[0]),
                    count,
                    &ctx,
                );
            }
        }
        drop(ctx);
        let [r, g, b] = [color.r, color.g, color.b].map(|v| (v * 255.).round() as u8);
        let rgba: Vec<u8> = mask
            .into_iter()
            .flat_map(|v| [r, g, b, (f32::from(v) * color.a).round() as u8])
            .collect();
        let image = Bitmap::from_rgba(w as u32, h as u32, rgba)?;
        self.raster = Some((scale, height, color, image.clone()));
        Some(image)
    }
}

fn with_line<T>(style: TextStyle, text: &str, use_line: impl FnOnce(&mut Line) -> T) -> Option<T> {
    // Use the ordinary CPUI path for color emoji, multiline and very long text.
    if text.is_empty()
        || text.len() > 1024
        || text.contains(['\n', '\r', '\t'])
        || text
            .chars()
            .any(|c| matches!(c, '\u{fe0f}' | '\u{1f000}'..='\u{1faff}'))
    {
        return None;
    }
    let font = style.font();
    let face = Face {
        size: font.size.to_bits(),
        weight: font.weight.0,
        mono: style.mono,
    };
    thread_local! { static CACHE:RefCell<Cache>=RefCell::default(); }
    Some(CACHE.with_borrow_mut(|cache| {
        if cache.bytes >= 16 * 1024 * 1024 || cache.entries >= 512 {
            *cache = Cache::default();
        }
        let labels = cache.lines.entry(face).or_default();
        let entry = match labels.get_mut(text) {
            Some(line) => line,
            None => {
                cache.entries += 1;
                labels
                    .entry(text.to_owned())
                    .or_insert_with(|| Line::new(text, face))
            }
        };
        let bytes = |line: &Line| {
            line.raster
                .as_ref()
                .map_or(0, |(_, _, _, b)| b.rgba().len())
        };
        cache.bytes -= bytes(entry);
        let result = use_line(entry);
        cache.bytes += bytes(entry);
        result
    }))
}

#[derive(Default)]
struct Cache {
    lines: HashMap<Face, HashMap<String, Line>>,
    entries: usize,
    bytes: usize,
}

pub(super) fn measure(style: TextStyle, text: &str) -> Option<f32> {
    with_line(style, text, |line| line.width)
}

// Keep measurement and presentation on the same Unicode line boundaries.
// CoreText counts UTF-16 code units, Rust string slices use UTF-8 bytes.
pub(super) fn wrap(style: TextStyle, text: &str, width: f32) -> Option<Vec<&str>> {
    if !width.is_finite() || width < style.font().size || style.truncate {
        return None;
    }
    with_line(style, text, |line| {
        let mut rest = text;
        let mut start = 0;
        let mut parts = Vec::new();
        while !rest.is_empty() {
            // SAFETY: start advances only by verified complete characters
            // of the same string that was used to create the typesetter.
            let count = unsafe { line.typesetter.suggest_line_break(start, f64::from(width)) };
            if count <= 0 {
                return None;
            }
            let mut units = 0;
            let mut bytes = 0;
            for c in rest.chars() {
                units += c.len_utf16() as isize;
                bytes += c.len_utf8();
                if units >= count {
                    break;
                }
            }
            if units != count {
                return None;
            }
            let (part, suffix) = rest.split_at(bytes);
            parts.push(part);
            rest = suffix;
            start += count;
        }
        Some(parts)
    })?
}

pub(super) fn present(ui: &mut cpui::Ui<'_>, style: TextStyle, text: &str, b: Bounds) -> bool {
    let dpi = ui.scale_factor();
    let height = style.height();
    let color = style.color.unwrap_or_else(black);
    let render = |s: &str| {
        with_line(style, s, |line| {
            let remaining = b.size.width - line.width;
            if remaining < -0.5 / dpi {
                return None;
            }
            Some((line.bitmap(dpi, height, color)?, remaining))
        })
        .flatten()
    };

    if let Some((bitmap, remaining)) = render(text) {
        draw_line(ui, style, text, bitmap, remaining, 0.);
        return true;
    }
    if style.truncate || text.len() > 1024 {
        return false;
    }
    // Stage all lines first. A color emoji or an unrenderable run must
    // fall back to CPUI for the whole label, without double painting.
    let mut lines = Vec::new();
    let mut y = 0.;
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            y += height;
            continue;
        }
        let Some(parts) = wrap(style, paragraph, b.size.width) else {
            return false;
        };
        for part in parts {
            let value = part.trim_end();
            if !value.is_empty() {
                let Some((bitmap, remaining)) = render(value) else {
                    return false;
                };
                lines.push((value, bitmap, remaining, y));
            }
            y += height;
        }
    }
    if y > b.size.height + 0.5 / dpi {
        return false;
    }
    for (value, bitmap, remaining, top) in lines {
        draw_line(ui, style, value, bitmap, remaining, top);
    }
    true
}

fn draw_line(
    ui: &mut cpui::Ui<'_>,
    style: TextStyle,
    text: &str,
    bitmap: Bitmap,
    remaining: f32,
    top: f32,
) {
    let dpi = ui.scale_factor();
    let dx = match style.align {
        Some(cpui::Align::Center) => remaining / 2.,
        Some(cpui::Align::End) => remaining,
        _ if cpui::TextDirection::of(text).is_rtl() => remaining,
        _ => 0.,
    };
    let (w, h) = bitmap.size();
    let (w, h) = (w as f32 / dpi, h as f32 / dpi);
    let box_style = cpui::Style::row()
        .absolute()
        .left(((dx * dpi - 0.5).ceil() - 2.) / dpi)
        .top(((top * dpi - 0.5).ceil() - 2.) / dpi)
        .size(w, h);
    ui.container(box_style).children(|ui| {
        ui.image(&bitmap).alt(text).size(w, h);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_wrapping_preserves_utf16_boundaries_and_spaces() {
        let style = TextStyle::default();
        for sample in [
            "点击「捐赠」可前往项目主页。",
            "Xoop 𠀀 文字 𠀀 Run",
            "Cafe\u{301} next word",
            "نافذة جديدة للاختبار",
        ] {
            let parts = wrap(style, sample, 56.).unwrap();
            assert!(parts.len() > 1);
            assert_eq!(parts.concat(), sample);
            assert!(parts.iter().all(|l| !l.starts_with('\u{301}')));
        }
        assert!(
            wrap(
                TextStyle {
                    truncate: true,
                    ..style
                },
                "hello world",
                20.
            )
            .is_none()
        );
        assert!(wrap(style, "hello world", 0.).is_none());
    }

    #[test]
    fn shape_and_draw_share_the_font_and_respect_scale_and_ink() {
        let sample = "在程序坞中显示 Xoop";
        let style = TextStyle {
            weight: Some(FontWeight::MEDIUM),
            ..Default::default()
        };
        let face = |scale, color| {
            with_line(style, sample, |line| {
                line.bitmap(scale, 16., color).unwrap()
            })
            .unwrap()
        };
        let width = measure(style, sample).unwrap();
        assert_eq!(width, measure(TextStyle::default(), sample).unwrap());
        for scale in [1., 1.25, 1.5, 2., 3.] {
            let bitmap = face(scale, white());
            assert_eq!(bitmap.size().0, (width * scale).ceil() as u32 + 4);
            assert_eq!(bitmap.rgba().as_ptr(), face(scale, white()).rgba().as_ptr());
            assert!(
                bitmap
                    .rgba()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[3] > 0 && p[3] < 255)
            );
            let faded = face(scale, black().alpha(0.5));
            assert!(
                faded
                    .rgba()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[3] <= 128 && p[0] == 0)
            );
        }
    }

    #[test]
    fn fallback_fonts_are_drawn_and_color_emoji_stay_in_cpui() {
        for text in [
            "窗口管理",
            "التطبيقات",
            "खिड़की",
            "화면 중앙",
            "Триггер",
            "⌘ + ⇧",
        ] {
            let image = with_line(TextStyle::default(), text, |l| l.bitmap(2., 16., white()))
                .flatten()
                .unwrap();
            assert!(
                image.rgba().as_chunks::<4>().0.iter().any(|px| px[3] > 0),
                "{text}"
            );
        }
        for text in ["😊", "Xoop\nLoop", "✂️"] {
            assert!(measure(TextStyle::default(), text).is_none());
        }
    }
}
