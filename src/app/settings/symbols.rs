// Render system symbols with AppKit on macOS, with a vector fallback on older
// systems and other platforms. Only keep rasterized images in process memory.
use super::*;

pub(crate) fn symbol(name: &'static str, path: &str, color: u32, d: f32) -> Img {
    #[cfg(target_os = "macos")]
    if !name.is_empty()
        && let Some(bitmap) = bitmap(name, color)
    {
        // AppKit includes optical padding at the sides of each glyph.
        return img(bitmap)
            .size(px((d * 1.25).round()))
            .flex_none()
            .object_fit(ObjectFit::Contain);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = name;
    glyph(path, color, d)
}

#[cfg(target_os = "macos")]
fn bitmap(name: &'static str, color: u32) -> Option<Arc<Image>> {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSCompositingOperation as Op, NSImage,
        NSRectFillUsingOperation,
    };
    use objc2_core_foundation::{CGRect, CGSize};
    use objc2_foundation::{NSDictionary, NSString};
    use std::{cell::RefCell, collections::HashMap};
    type Cache = HashMap<(&'static str, u32), Arc<Image>>;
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
    let image = Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()));
    CACHE.with_borrow_mut(|cache| {
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(key, image.clone());
    });
    Some(image)
}
