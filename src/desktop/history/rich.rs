//! CF_HTML is untrusted. Keep only plain text and raster pixels, in source
//! order, and regenerate clipboard HTML from those values. Never follow URLs,
//! file paths, external stylesheets or script from a clipboard fragment.
use super::*;

pub(super) const MAX_HTML: usize = 24 << 20;
const MAX_PIXELS: usize = 16 << 20;
const MAX_PARTS: usize = 64;

#[derive(Clone)]
pub(super) enum Segment {
    Text(String),
    Image(Bitmap),
}

pub(super) struct Document {
    pub parts: Vec<Segment>,
    pub fragment: String,
    decoded: usize,
}

pub(super) fn fragment(bytes: &[u8]) -> Option<&str> {
    let source = std::str::from_utf8(bytes).ok()?.trim_end_matches('\0');
    let offset = |key: &str| {
        source
            .lines()
            .take(12)
            .find_map(|line| line.strip_prefix(key)?.trim().parse::<usize>().ok())
    };
    if let (Some(a), Some(b)) = (offset("StartFragment:"), offset("EndFragment:"))
        && let Some(s) = source.get(a..b)
        && !s.is_empty()
    {
        return Some(s);
    }
    if let Some((_, body)) = source.split_once("<!--StartFragment-->") {
        return Some(body.split_once("<!--EndFragment-->")?.0);
    }
    source.trim_start().starts_with('<').then_some(source)
}

fn unescape(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some((prefix, entity)) = rest.split_once('&') {
        out.push_str(prefix);
        rest = entity;
        let Some(n) = entity.as_bytes().iter().take(14).position(|c| *c == b';') else {
            out.push('&');
            continue;
        };
        let key = &entity[..n];
        let value = match key {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => key
                .strip_prefix("#x")
                .or_else(|| key.strip_prefix("#X"))
                .and_then(|v| u32::from_str_radix(v, 16).ok())
                .or_else(|| key.strip_prefix('#')?.parse().ok())
                .and_then(char::from_u32),
        };
        if let Some(c) = value {
            out.push(c);
            rest = &entity[n + 1..];
        } else {
            out.push('&');
        }
    }
    out.push_str(rest);
    out.retain(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'));
    out
}

fn src(mut attrs: &str) -> Option<&str> {
    while !attrs.is_empty() {
        attrs = attrs.trim_start();
        let n = attrs
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(attrs.len());
        if n == 0 {
            break;
        }
        let key = &attrs[..n];
        attrs = attrs[n..].trim_start();
        let Some(value) = attrs.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let val;
        if let Some(quote @ ('"' | '\'')) = value.chars().next() {
            (val, attrs) = value[1..].split_once(quote)?;
        } else {
            let end = value.find(char::is_whitespace).unwrap_or(value.len());
            (val, attrs) = value.split_at(end);
        }
        if key.eq_ignore_ascii_case("src") {
            return Some(val);
        }
    }
    None
}

fn decode64(src: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(src.len() / 4 * 3);
    let mut bits = 0_u32;
    let mut len = 0_u8;
    for b in src.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b if b.is_ascii_whitespace() => continue,
            _ => return None,
        };
        bits = (bits << 6) | v as u32;
        len += 6;
        if len >= 8 {
            len -= 8;
            out.push((bits >> len) as u8);
        }
    }
    Some(out)
}

fn inline_image(value: &str, budget: usize) -> Option<RgbaImage> {
    let (meta, data) = value.split_once(',')?;
    if meta.len() > 64
        || !meta.get(..11)?.eq_ignore_ascii_case("data:image/")
        || !meta.to_ascii_lowercase().ends_with(";base64")
    {
        return None;
    }
    let bytes = decode64(data)?;
    let format = image::guess_format(&bytes).ok()?;
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
    ) {
        return None;
    }
    let open = || ImageReader::with_format(Cursor::new(&bytes), format);
    let (w, h) = open().into_dimensions().ok()?;
    if !valid_size(w, h) || u64::from(w) * u64::from(h) * 4 > budget as u64 {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some((2 * MAX_PIXELS) as u64);
    let mut reader = open();
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

fn flush(parts: &mut Vec<Segment>, text: &mut String) {
    if !text.trim().is_empty() {
        parts.push(Segment::Text(text.trim().to_owned()));
    }
    text.clear();
}

impl Document {
    pub fn parse(bytes: &[u8], fallback: Option<&Content>) -> Option<Self> {
        if bytes.len() > MAX_HTML || !bytes.windows(4).any(|s| s.eq_ignore_ascii_case(b"<img")) {
            return None;
        }
        let mut body = fragment(bytes)?;
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut budget = MAX_PIXELS;
        let mut ignored: Option<&str> = None;
        let mut fallback = fallback.and_then(|c| {
            if let Content::Image(b) = c {
                Some(b)
            } else {
                None
            }
        });
        let mut text_bytes = 0usize;
        while !body.is_empty() {
            let (prefix, tag) = body.split_once('<').unwrap_or((body, ""));
            if ignored.is_none() {
                text_bytes = text_bytes.checked_add(prefix.len())?;
                if text_bytes > MAX_TEXT_BYTES / 2 {
                    return None;
                }
                text.push_str(&unescape(prefix));
            }
            if tag.is_empty() {
                break;
            }
            let (inside, rest) = tag.split_once('>')?;
            body = rest;
            let name = inside
                .split(|c: char| c.is_whitespace())
                .next()?
                .trim_end_matches('/');
            if let Some(close) = ignored {
                if name.eq_ignore_ascii_case(close) {
                    ignored = None;
                }
                continue;
            }
            if name.eq_ignore_ascii_case("script") {
                ignored = Some("/script");
                continue;
            }
            if name.eq_ignore_ascii_case("style") {
                ignored = Some("/style");
                continue;
            }
            if name.eq_ignore_ascii_case("head") {
                ignored = Some("/head");
                continue;
            }
            if ["br", "/p", "/div", "/li", "/tr"]
                .iter()
                .any(|key| name.eq_ignore_ascii_case(key))
            {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                continue;
            }
            if !name.eq_ignore_ascii_case("img") {
                continue;
            }
            let bitmap = src(&inside[name.len()..])
                .and_then(|value| inline_image(value, budget))
                .or_else(|| {
                    fallback
                        .take()
                        .filter(|b| b.as_raw().len() <= budget)
                        .cloned()
                });
            let Some(image) = bitmap else { continue };
            fallback = None;
            flush(&mut parts, &mut text);
            let (w, h) = image.dimensions();
            budget = budget.checked_sub(image.as_raw().len())?;
            parts.push(Segment::Image(Bitmap::from_rgba(w, h, image.into_raw())?));
            if parts.len() >= MAX_PARTS {
                return None;
            }
        }
        flush(&mut parts, &mut text);
        if parts.len() < 2 || !parts.iter().any(|p| matches!(p, Segment::Image(_))) {
            return None;
        }
        let mut fragment = String::new();
        for part in &parts {
            match part {
                Segment::Text(s) => {
                    fragment.push_str("<div style=\"white-space:pre-wrap\">");
                    for c in s.chars() {
                        match c {
                            '&' => fragment.push_str("&amp;"),
                            '<' => fragment.push_str("&lt;"),
                            '>' => fragment.push_str("&gt;"),
                            c => fragment.push(c),
                        }
                    }
                    fragment.push_str("</div>");
                }
                Segment::Image(b) => {
                    fragment.push_str("<div>");
                    let (w, h) = b.size();
                    panel::output::image_tag(&mut fragment, &png_bytes(w, h, b.rgba()).ok()?);
                    fragment.push_str("</div>");
                }
            }
            if fragment.len() > MAX_HTML {
                return None;
            }
        }
        Some(Self {
            parts,
            fragment,
            decoded: MAX_PIXELS - budget + text_bytes,
        })
    }
    pub fn bytes(&self) -> usize {
        self.fragment.len() + self.decoded
    }
    pub fn plain(&self) -> Option<Content> {
        let text = self
            .parts
            .iter()
            .filter_map(|s| {
                if let Segment::Text(t) = s {
                    Some(t.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\r\n");
        if !text.is_empty() && wide(&text).len() <= MAX_TEXT_BYTES {
            return Some(Content::Text(text));
        }
        let Segment::Image(b) = self.parts.iter().find(|p| matches!(p, Segment::Image(_)))? else {
            return None;
        };
        let (w, h) = b.size();
        RgbaImage::from_raw(w, h, b.rgba().to_vec()).map(Content::Image)
    }
}

pub(super) fn same(a: &Item, b: &Item) -> bool {
    a.format == b.format
        && a.data == b.data
        && a.rich.as_ref().map(|d| &d.fragment) == b.rich.as_ref().map(|d| &d.fragment)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_images_preserve_order_and_drop_markup_and_external_sources() {
        let pixels = image::RgbaImage::from_pixel(8, 4, image::Rgba([1, 2, 3, 200]));
        let png = png_bytes(8, 4, pixels.as_raw()).unwrap();
        let mut html = String::from("<p>left &amp; 中文</p><script>hidden</script>");
        panel::output::image_tag(&mut html, &png);
        html.push_str("<div>right &#x1F34E;</div><img src='https://invalid.example/image.png'>");
        let doc = Document::parse(&panel::output::html_block(&html), None).unwrap();
        assert_eq!(doc.parts.len(), 3);
        assert!(matches!(&doc.parts[0],Segment::Text(t) if t=="left & 中文"));
        assert!(
            matches!(&doc.parts[1],Segment::Image(b) if b.size()==(8,4) && b.rgba()==pixels.as_raw().as_slice())
        );
        assert!(matches!(&doc.parts[2],Segment::Text(t) if t=="right 🍎"));
        assert!(!doc.fragment.contains("https:") && !doc.fragment.contains("hidden"));
        assert_eq!(
            Document::parse(doc.fragment.as_bytes(), None)
                .unwrap()
                .fragment,
            doc.fragment
        );
    }

    #[test]
    fn an_external_image_is_never_opened_and_can_use_only_the_publishers_bitmap() {
        let clip = b"<div>caption</div><img src='file:///not-an-image'>";
        assert!(Document::parse(clip, None).is_none());
        let pixels = Content::Image(RgbaImage::new(8, 4));
        let doc = Document::parse(clip, Some(&pixels)).unwrap();
        assert!(matches!(doc.plain(),Some(Content::Text(value)) if value=="caption"));
        assert!(!doc.fragment.contains("file:"));
        assert!(decode64("ab?").is_none());
    }
}
