//! Content in the compact rack cards. The CPUI text layout owns wrapping
//! and the virtual list reads the resulting height from the visible row.
use super::*;

pub(super) fn type_title(item: &Item) -> &'static str {
    if item.source == Source::Recording {
        "屏幕录制"
    } else {
        cards::category(item).0
    }
}

pub(super) fn tags_for<'a>(ui: &mut Ui<'_>, item: &'a Item) -> Vec<(&'a str, bool)> {
    // Reserve room for adding labels and for the pin, even when hidden.
    let mut available = (ui.window_size().0 - 44. - 44.).max(0.);
    let mut shown = Vec::new();
    let mixed = item.format == CF_UNICODETEXT
        && item.rich.as_ref().is_some_and(|doc| {
            doc.parts
                .iter()
                .any(|p| matches!(p, rich::Segment::Image(_)))
        });
    tags::measure(ui, |p| {
        let media: Option<&'a str> = mixed.then_some("图片");
        let primary: &'a str = type_title(item);
        let types = media
            .into_iter()
            .chain([primary])
            .map(|name| (tr(name), false));
        for (name, custom) in types.chain(item.labels().map(|(name, _)| (name, true))) {
            if available < 8. {
                break;
            }
            let width = p.measure(Font::ui(11.), name).ceil() + 8.;
            if width <= available {
                shown.push((name, custom));
                available -= width + 6.;
            }
        }
    });
    shown
}

fn text_preview(data: &[u8]) -> String {
    // The title used by the independent panel drops newlines. Decode only
    // the visible prefix here, even if an entry holds a large document.
    let units = data
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&unit| unit != 0)
        .take(240);
    char::decode_utf16(units)
        .filter_map(|ch| ch.ok())
        .filter(|&ch| ch != '\r')
        .collect::<String>()
}

fn text(ui: &mut Ui<'_>, item: &Item, value: &str, lines: u32) {
    let t = ui.theme();
    let ink = if item.text_kind == TextKind::Link {
        Color::hex(if t.is_dark() { 0x70aeff } else { 0x2563c9 })
    } else {
        t.foreground
    };
    ui.text(value)
        .w_fill()
        .text_size(12.5)
        .text_color(ink)
        .line_height(17)
        .line_clamp(lines);
}

fn thumb_size(width: u32, height: u32, limit: f32) -> (f32, f32) {
    let edge = limit.clamp(1., 80.);
    let scale = edge / width.max(height).max(1) as f32;
    (
        (width as f32 * scale).max(edge.min(28.)),
        (height as f32 * scale).max(edge.min(28.)),
    )
}

fn mixed(ui: &mut Ui<'_>, item: &Item, doc: &rich::Document) -> Option<usize> {
    use rich::Segment;
    let limit = (ui.window_size().0 - 44.) * 0.48;
    let mut hovered = None;
    let images = doc.parts.iter().enumerate().filter_map(|(i, part)| {
        if let Segment::Image(b) = part {
            Some((i, b))
        } else {
            None
        }
    });
    let t = ui.theme();
    if images.clone().next().is_some() {
        ui.column().gap(6).children(|ui| {
            for (i, b) in images {
                let (w, h) = b.size();
                let (tw, th) = thumb_size(w, h, limit);
                let scale = (tw / w as f32).min(th / h as f32);
                let (_, r) = ui
                    .row()
                    .size(tw, th)
                    .center()
                    .rounded(6)
                    .hover(|s| s.bg(t.background))
                    .children_with_response(|ui| {
                        ui.image(b)
                            .size((w as f32 * scale).max(1.), (h as f32 * scale).max(1.));
                    });
                if r.hovered() {
                    hovered = Some(i);
                }
            }
        });
    }
    let snippets = doc
        .parts
        .iter()
        .enumerate()
        .filter_map(|(i, part)| {
            if let Segment::Text(s) = part {
                Some((i, s))
            } else {
                None
            }
        })
        .take(3);
    let count = snippets.clone().count();
    if count > 0 {
        ui.column().w_fill().min_w(0).children(|ui| {
            for (n, (i, s)) in snippets.enumerate() {
                let (_, r) = ui
                    .row()
                    .w_fill()
                    .rounded(4)
                    .hover(|s| s.bg(t.background))
                    .children_with_response(|ui| {
                        let lines = if n + 1 == count {
                            (4 - count) as u32
                        } else {
                            1
                        };
                        text(ui, item, &s.chars().take(240).collect::<String>(), lines);
                    });
                if r.hovered() {
                    hovered = Some(i);
                }
            }
        });
    }
    hovered
}

fn color(ui: &mut Ui<'_>, rgb: u32, lines: [String; 2]) -> Option<String> {
    let mut clicked = None;
    let t = ui.theme();
    ui.row()
        .size(36, 36)
        .rounded(6)
        .bg(Color::hex(rgb))
        .border(1, t.border)
        .children(|_| {});
    ui.column().w_fill().min_w(0).children(|ui| {
        for (i, line) in lines.into_iter().enumerate() {
            let (_, r) = ui
                .row()
                .w_fill()
                .h(if i == 0 { 18 } else { 15 })
                .items_center()
                .rounded(4)
                .hover(|s| s.bg(t.background))
                .children_with_response(|ui| {
                    ui.text(&line)
                        .w_fill()
                        .truncate()
                        .text_size(if i == 0 { 12.5 } else { 10. })
                        .text_color(if i == 0 {
                            t.foreground
                        } else {
                            t.muted_foreground
                        });
                });
            if r.clicked() {
                clicked = Some(line);
            }
        }
    });
    clicked
}

fn media(ui: &mut Ui<'_>, item: &Item) {
    let (label, glyph) = cards::category(item);
    let muted = ui.theme().muted_foreground;
    let video = item.source == Source::Recording
        || (item.format == CF_HDROP
            && std::path::Path::new(&item.title)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "mp4" | "webm" | "mkv" | "avi" | "mov" | "wmv" | "m4v"
                    )
                }));
    let height = if item.preview.is_some() || video {
        48.
    } else {
        40.
    };
    let width = ((ui.window_size().0 - 54.) * 0.5).clamp(1., 96.);
    let file_image = source::file_image(item);
    let recording = file_image
        .as_ref()
        .filter(|_| item.source == Source::Recording);
    if let Some(b) = item.preview.as_ref().or(recording) {
        let (w, h) = b.size();
        let k = (width / w as f32).max(height / h as f32);
        ui.container(Style::row().size(width, height).overflow_hidden())
            .center()
            .rounded(6)
            .children(|ui| {
                ui.image(b)
                    .alt(&item.title)
                    .size(w as f32 * k, h as f32 * k);
            });
    } else if let Some(icon) = file_image {
        ui.image(&icon).size(32., 32.);
    } else if video {
        ui.row()
            .size(width, height)
            .center()
            .rounded(6)
            .bg_muted()
            .children(|ui| {
                ui.icon(glyph).size(22).text_color(muted);
            });
    }
    let (name, sub) = if item.format == CF_HDROP {
        let path = std::path::Path::new(&item.title);
        (
            path.file_name()
                .and_then(|f| f.to_str())
                .unwrap_or(&item.title),
            path.parent().and_then(|p| p.to_str()).unwrap_or(""),
        )
    } else {
        (tr(label), item.title.as_str())
    };
    ui.column()
        .w_fill()
        .min_w(0)
        .h(height)
        .justify_center()
        .gap(3)
        .children(|ui| {
            ui.text(name)
                .w_fill()
                .truncate()
                .text_size(12.5)
                .line_height(17);
            if !sub.is_empty() {
                ui.text(sub)
                    .w_fill()
                    .truncate()
                    .text_size(10)
                    .line_height(14)
                    .muted();
            }
        });
}

pub(super) fn body(ui: &mut Ui<'_>, item: &Item) -> (Option<String>, Option<usize>, Response) {
    let mut part = None;
    let gap = if item.rich.is_some() {
        6
    } else if item.format == CF_UNICODETEXT {
        8
    } else {
        10
    };
    let row = ui.row().w_fill().gap(gap);
    let row = if item.rich.is_some() {
        row
    } else {
        row.items_center()
    };
    let (copy, r) = row.children_with_response(|ui| {
        if let Some(doc) = &item.rich {
            part = mixed(ui, item, doc);
        } else if let Some((rgb, lines)) = item.text_kind.color_lines() {
            return color(ui, rgb, lines);
        } else if item.preview.is_some() || item.format == CF_HDROP {
            media(ui, item);
        } else {
            text(ui, item, text_preview(&item.data).trim(), 3);
        }
        None
    });
    (copy, part, r)
}

#[test]
fn preview_preserves_line_breaks_limits_bytes_and_fits_narrow_cards() {
    assert_eq!(text_preview(&wide("a\r\nb\r\nc")), "a\nb\nc");
    assert_eq!(text_preview(&wide(&"x".repeat(4096))).len(), 240);
    assert_eq!(thumb_size(512, 32, 300.), (80., 28.));
    assert_eq!(thumb_size(32, 512, 300.), (28., 80.));
    assert_eq!(thumb_size(10, 10, 20.), (20., 20.));
}
