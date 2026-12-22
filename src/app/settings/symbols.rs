// Render system symbols with AppKit on macOS, with a vector fallback on older
// systems and other platforms. Only keep rasterized images in process memory.
use super::*;
use cpui::Bitmap;

pub(crate) enum Symbol {
    #[cfg(target_os = "macos")]
    Native(Bitmap),
    Vector(Bitmap),
}

impl Symbol {
    pub(crate) fn new(name: &'static str, path: &str, color: u32) -> Option<Self> {
        #[cfg(target_os = "macos")]
        if !name.is_empty()
            && let Some(bitmap) = bitmap(name, color)
        {
            return Some(Self::Native(bitmap));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = name;
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="72" height="72" viewBox="0 0 24 24"><path d="{path}" fill="none" stroke="#{color:06x}" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
        );
        Image::from_bytes(ImageFormat::Svg, svg.into_bytes())
            .0
            .map(Self::Vector)
    }

    pub(crate) fn size(&self, d: f32) -> f32 {
        match self {
            // AppKit includes optical padding at the sides of each glyph.
            #[cfg(target_os = "macos")]
            Self::Native(_) => (d * 1.25).round(),
            Self::Vector(_) => d,
        }
    }

    pub(crate) fn show(&self, ui: &mut cpui::Ui<'_>, area: cpui::Rect) {
        let bitmap = match self {
            #[cfg(target_os = "macos")]
            Self::Native(bitmap) => bitmap,
            Self::Vector(bitmap) => bitmap,
        };
        let (w, h) = bitmap.size();
        let dpi = ui.scale_factor();
        // Snap the layout box before fitting, then the image edges. An odd
        // 19pt box centered at 25pt starts at 15px at 1x, even when its
        // shorter non-square image is centered inside that box.
        let snap = |p: f32| (p.abs() - 0.5).ceil().copysign(p);
        let x = snap(area.x * dpi);
        let y = snap(area.y * dpi);
        let width = snap(area.right() * dpi) - x;
        let height = snap(area.bottom() * dpi) - y;
        let fit = (width / w as f32).min(height / h as f32);
        let axis = |start: f32, extent: f32, image: u32| {
            let length = image as f32 * fit;
            let near = start + (extent - length) / 2.;
            let first = snap(near);
            (first / dpi, (snap(near + length) - first) as u32)
        };
        let (left, width) = axis(x, width, w);
        let (top, height) = axis(y, height, h);
        if width == 0 || height == 0 {
            return;
        }
        let image = sample_symbol(bitmap, width, height);
        let (w, h) = (width as f32 / dpi, height as f32 / dpi);
        let style = cpui::Style::row()
            .absolute()
            .left(left - area.x)
            .top(top - area.y)
            .size(w, h);
        ui.container(style).children(|ui| {
            ui.image(&image).size(w, h);
        });
    }
}

pub(crate) fn symbol(name: &'static str, path: &str, color: u32, d: f32) -> Img {
    let Some(symbol) = Symbol::new(name, path, color) else {
        return div().size(px(d));
    };
    let size = symbol.size(d);
    widget(move |ui, b| {
        symbol.show(
            ui,
            cpui::Rect::new(b.left(), b.top(), b.size.width, b.size.height),
        );
    })
    .size(px(size))
    .flex_none()
}

#[cfg(target_os = "macos")]
fn bitmap(name: &'static str, color: u32) -> Option<Bitmap> {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSCompositingOperation as Op, NSImage,
        NSRectFillUsingOperation,
    };
    use objc2_core_foundation::{CGRect, CGSize};
    use objc2_foundation::{NSDictionary, NSString};
    use std::{cell::RefCell, collections::HashMap};
    type Cache = HashMap<(&'static str, u32), Bitmap>;
    thread_local! { static CACHE: RefCell<Cache> = RefCell::default(); }
    let key = (name, color);
    if let Some(image) = CACHE.with_borrow(|cache| cache.get(&key).cloned()) {
        return Some(image);
    }
    let symbol = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        None,
    )?;
    let size = symbol.size();
    let scale = 48. / size.width.max(size.height).max(1.);
    let draw = RcBlock::new(move |rect: CGRect| {
        symbol.drawInRect_fromRect_operation_fraction(rect, CGRect::ZERO, Op::SourceOver, 1.);
        let channel = |shift: usize| f64::from((color >> shift) & 255) / 255.;
        NSColor::colorWithSRGBRed_green_blue_alpha(channel(16), channel(8), channel(0), 1.)
            .setFill();
        NSRectFillUsingOperation(rect, Op::SourceIn);
        Bool::YES
    });
    let target = NSImage::imageWithSize_flipped_drawingHandler(
        CGSize::new(size.width * scale, size.height * scale),
        false,
        &draw,
    );
    let rep = NSBitmapImageRep::imageRepWithData(target.TIFFRepresentation()?.as_ref())?;
    // SAFETY: An empty dictionary has no mismatched property key/value types.
    let bytes = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())?
    };
    let image = Bitmap::from_png(&bytes.to_vec()).ok()?;
    CACHE.with_borrow_mut(|cache| {
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(key, image.clone());
    });
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_uses_the_snapped_box_at_each_display_scale() {
        struct Test(Symbol);
        impl cpui::App for Test {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                let area = cpui::Rect::new(15.5, 15.5, 19., 19.);
                let style = cpui::Style::row()
                    .absolute()
                    .left(area.x)
                    .top(area.y)
                    .size(area.w, area.h);
                ui.container(style).children(|ui| self.0.show(ui, area));
            }
        }
        let mut app = Test(Symbol::Vector(
            Bitmap::from_rgba(4, 2, vec![255; 32]).unwrap(),
        ));
        for (scale, x, y) in [
            (1., 15..34, 20..29),
            (1.25, 19..43, 25..37),
            (1.5, 23..52, 30..45),
            (2., 31..69, 40..59),
            (3., 46..103, 60..89),
        ] {
            let mut out = cpui::Offscreen::new_transparent(50., 50., scale).unwrap();
            cpui::Context::new(cpui::Theme::dark()).frame(&mut out, &mut app);
            let frame = out.snapshot();
            for (i, &pixel) in frame.pixels.iter().enumerate() {
                let col = i as u32 % frame.width;
                let row = i as u32 / frame.width;
                assert_eq!(
                    pixel != 0,
                    x.contains(&col) && y.contains(&row),
                    "{scale}x at {col},{row}"
                );
            }
        }
    }

    #[test]
    fn vector_fallback_renders_without_appkit() {
        let symbol = Symbol::new("", "M3 3L21 21", 0x8899aa).unwrap();
        #[cfg(not(target_os = "macos"))]
        let Symbol::Vector(pixels) = &symbol;
        #[cfg(target_os = "macos")]
        let pixels = match &symbol {
            Symbol::Vector(pixels) => pixels,
            Symbol::Native(_) => panic!("missing symbols require the fallback path"),
        };
        assert_eq!(pixels.size(), (144, 144));
        let scaled = sample_symbol(pixels, 19, 19);
        let alpha = || scaled.rgba().as_chunks::<4>().0.iter().map(|p| p[3]);
        assert!(alpha().any(|a| a == 255));
        assert!(alpha().any(|a| a > 0 && a < 255));
    }
}
