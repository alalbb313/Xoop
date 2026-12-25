//! Clipboard previews are separate, non-activating CPUI windows. They keep
//! the physical-pixel gap to their owner constant across all content types.
//! The recent-captures list uses the same sizing rules with an 8 DIP gap.
use super::*;
use cpui::{Font, Rect};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindowVisible},
};

#[derive(Default)]
pub(in crate::desktop::history) struct Flyout {
    key: Option<PreviewKey>,
    bounds: Option<Rect>,
    card: Option<Card>,
}

#[derive(PartialEq, Eq)]
struct PreviewKey {
    id: usize,
    created_ms: u64,
    part: Option<usize>,
    width: i32,
    height: i32,
    dpi: u32,
}

enum SourceRef<'a> {
    Clipboard(&'a Item, Option<usize>),
    Capture(&'a Bitmap),
}

enum MixedRow {
    Bitmap(Bitmap, f32, f32),
    Line(String, u32),
}

fn mixed_preview(
    ui: &mut Ui<'_>,
    doc: &rich::Document,
    target: Option<usize>,
    max_width: f32,
    max_height: f32,
    dpi: f32,
) -> (Card, (f32, f32)) {
    use rich::Segment;
    // The single-part view uses the very same sizing as a standalone
    // image or text entry. The combined view respects original part order.
    if let Some(part) = target.and_then(|i| doc.parts.get(i)) {
        return match part {
            Segment::Image(image) => {
                let (w, h) = image.size();
                let k = (max_width * dpi / w as f32).min(1.) / dpi;
                let height = (h as f32 * k).max(1. / dpi);
                (
                    Card::Capture(image.clone(), height),
                    ((w as f32 * k).max(1. / dpi), height.min(max_height)),
                )
            }
            Segment::Text(s) => {
                let text = s.chars().take(4000).collect::<String>();
                let mut lines = Vec::new();
                tags::measure(ui, |p| {
                    lines.extend(text.lines().map(|line| p.measure(Font::ui(14.), line)))
                });
                let size = text_size(&lines, max_width, (max_height - 16.).max(100.), false);
                (Card::Text(text, None), size)
            }
        };
    }
    let mut natural = 120_f32;
    let mut widths = Vec::new();
    let max_h = (max_height - 16.).max(100.);
    let limit = max_width.min(800.);
    tags::measure(ui, |p| {
        for part in &doc.parts {
            let mut measures = Vec::new();
            match part {
                Segment::Image(b) => natural = natural.max(b.size().0 as f32),
                Segment::Text(s) => {
                    for line in s.chars().take(4000).collect::<String>().lines() {
                        let n = p.measure(Font::ui(14.), line);
                        natural = natural.max(n);
                        measures.push(n);
                    }
                }
            }
            widths.push(measures);
        }
    });
    let w = (natural + 26.).max(180.).min(limit);
    let inner = (w - 24.).max(1.);
    let mut height = 16.;
    let mut rows = Vec::new();
    for (part, lines) in doc.parts.iter().zip(widths) {
        let gap = if rows.is_empty() { 0. } else { 8. };
        let room = max_h - height - gap;
        if room < 8. {
            break;
        }
        match part {
            Segment::Text(s) => {
                let n = lines
                    .into_iter()
                    .map(|len| (len / inner).ceil().max(1.) as u32)
                    .sum::<u32>()
                    .max(1)
                    .min((room / 20.).ceil() as u32);
                rows.push(MixedRow::Line(s.chars().take(4000).collect(), n));
                height += gap + 20. * n as f32;
            }
            Segment::Image(image) => {
                let (iw, ih) = image.size();
                let scale = (inner / iw as f32).min(room / ih as f32).min(1. / dpi);
                let (dw, dh) = (
                    (iw as f32 * scale).max(1. / dpi),
                    (ih as f32 * scale).max(1. / dpi),
                );
                rows.push(MixedRow::Bitmap(image.clone(), dw, dh));
                height += gap + dh;
            }
        }
    }
    (Card::Mixed(rows), (w, height.clamp(100., max_h)))
}

enum Card {
    Mixed(Vec<MixedRow>),
    Image(Bitmap),
    Capture(Bitmap, f32),
    Files(Vec<String>),
    Text(String, Option<u32>),
}

fn file_rows(ui: &mut Ui<'_>, paths: &[String]) {
    let single = paths.len() == 1;
    let visible = ((ui.window_size().1 - 16.) / 30.).ceil() as usize;
    for path in paths.iter().take(visible) {
        let path = std::path::Path::new(path);
        let title = path
            .file_name()
            .unwrap_or_else(|| path.as_os_str())
            .to_string_lossy();
        ui.row()
            .h(if single { 46. } else { 30. })
            .w_fill()
            .items_center()
            .gap(10)
            .children(|ui| {
                ui.icon(IconName::Files)
                    .size(if single { 32. } else { 20. });
                ui.column().w_fill().min_w(0).gap(2).children(|ui| {
                    ui.text(&*title).text_size(14).w_fill().truncate();
                    if single && let Some(folder) = path.parent() {
                        ui.text(&*folder.to_string_lossy())
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate();
                    }
                });
            });
    }
}

impl Card {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let (w, h) = ui.window_size();
        if let Self::Image(bitmap) = self {
            ui.image(bitmap).size(w, h);
            return;
        }
        if let Self::Capture(bitmap, height) = self {
            // Keep the full logical height and let the window clip long captures.
            ui.container(
                cpui::Style::row()
                    .absolute()
                    .left(0.)
                    .top(0.)
                    .size(w, *height),
            )
            .children(|ui| {
                ui.image(bitmap).size(w, *height);
            });
            return;
        }
        let t = ui.theme();
        ui.column()
            .fill()
            .px(11)
            .py(7)
            .bg(t.surface)
            .border(1, t.border)
            .rounded(10)
            .overflow_hidden()
            .children(|ui| match self {
                Self::Files(paths) => file_rows(ui, paths),
                Self::Mixed(rows) => ui.column().fill().gap(8).children(|ui| {
                    for row in rows {
                        match row {
                            MixedRow::Bitmap(b, w, h) => {
                                ui.image(b).size(*w, *h);
                            }
                            MixedRow::Line(text, n) => {
                                ui.text(text.as_str())
                                    .text_size(14)
                                    .line_height(20)
                                    .w_fill()
                                    .line_clamp(*n);
                            }
                        }
                    }
                }),
                Self::Text(text, color) => {
                    let mut lines = (h - 16.) / 20.;
                    if let Some(rgb) = color {
                        ui.row()
                            .w_fill()
                            .h(76)
                            .bg(Color::hex(*rgb))
                            .rounded(6)
                            .children(|_| {});
                        lines -= 4.;
                    }
                    ui.text(text.as_str())
                        .text_size(14)
                        .line_height(20)
                        .w_fill()
                        .line_clamp(lines.max(1.) as u32);
                }
                Self::Image(_) | Self::Capture(..) => unreachable!(),
            });
    }
}

impl Flyout {
    pub(super) fn bounds(&self) -> Option<Rect> {
        self.bounds
    }
    pub(super) fn ui(&mut self, ui: &mut Ui<'_>) {
        if let (Some(bounds), Some(card)) = (self.bounds, self.card.as_mut()) {
            popups::place(ui, bounds);
            card.ui(ui);
        }
    }

    pub(super) fn update(
        &mut self,
        ui: &mut Ui<'_>,
        owner: usize,
        item: Option<(&Item, f32)>,
        part: Option<usize>,
    ) {
        self.set(
            ui,
            owner,
            24.,
            item.map(|(entry, y)| (SourceRef::Clipboard(entry, part), y)),
        );
    }
    pub(super) fn capture(&mut self, ui: &mut Ui<'_>, item: Option<(&Bitmap, f32)>) {
        let owner = native_owner(ui).unwrap_or_default();
        self.set(
            ui,
            owner,
            8.,
            item.map(|(image, y)| (SourceRef::Capture(image), y)),
        );
    }
    fn set(&mut self, ui: &mut Ui<'_>, owner: usize, gap: f32, item: Option<(SourceRef<'_>, f32)>) {
        let before = self.bounds;
        let scale = ui.scale_factor().max(0.1);
        let gap = (gap * scale).round() as i32;
        let placement = item.filter(|_| owner != 0).and_then(|(entry, anchor)| {
            let (panel, work) = geometry(ui, owner).ok()?;
            let (right, space) = placement(work, panel, gap)?;
            Some((entry, anchor, panel, work, right, space))
        });
        let Some((entry, anchor, panel, work, right, width)) = placement else {
            if self.bounds.take().is_some() {
                *self = Self::default();
                ui.waker().wake();
            }
            return;
        };
        let height = work.bottom - work.top;
        let (id, created_ms, part) = match &entry {
            SourceRef::Clipboard(item, part) => (item.id as usize, item.created_ms, *part),
            SourceRef::Capture(image) => (image.rgba().as_ptr() as usize, 0, None),
        };
        let key = PreviewKey {
            id,
            created_ms,
            part,
            width,
            height,
            dpi: scale.to_bits(),
        };
        let changed = self.key.as_ref() != Some(&key);
        let (w, h) = if let Some(previous) = before.filter(|_| !changed) {
            (previous.w, previous.h)
        } else {
            let (card, size) = match entry {
                SourceRef::Clipboard(item, part) => {
                    if let Some(doc) = &item.rich {
                        mixed_preview(
                            ui,
                            doc,
                            part,
                            width as f32 / scale,
                            height as f32 / scale,
                            scale,
                        )
                    } else {
                        make(ui, item, width, height, scale)
                    }
                }
                SourceRef::Capture(image) => {
                    let (w, h) = image.size();
                    let k = (width as f32 / w as f32).min(1.);
                    let full = (h as f32 * k).round().max(1.);
                    (
                        Card::Capture(image.clone(), full / scale),
                        (
                            (w as f32 * k).round().max(1.) / scale,
                            full.min(height as f32) / scale,
                        ),
                    )
                }
            };
            self.card = Some(card);
            self.key = Some(key);
            size
        };
        let w = (w * scale).round().max(1.) as i32;
        let h = (h * scale).round().max(1.) as i32;
        let anchor = panel.top + (anchor * scale).round() as i32;
        let x = if right {
            panel.right + gap
        } else {
            panel.left - gap - w
        };
        let y = (anchor - h / 2).clamp(work.top, (work.bottom - h).max(work.top));
        let next = Rect::new(
            x as f32 / scale,
            y as f32 / scale,
            w as f32 / scale,
            h as f32 / scale,
        );
        self.bounds = Some(next);
        if changed || before != self.bounds {
            ui.waker().wake();
        }
    }
}

fn make(ui: &mut Ui<'_>, entry: &Item, width: i32, height: i32, scale: f32) -> (Card, (f32, f32)) {
    if entry.format == CF_DIBV5
        && let Some(b) = sampled(&entry.data, [width as u32, height as u32])
    {
        let (w, h) = b.size();
        return (Card::Image(b), (w as f32 / scale, h as f32 / scale));
    }
    let width = width as f32 / scale;
    let max_h = (height as f32 / scale - 16.).max(100.);
    if entry.format == CF_HDROP
        && let Some(paths) = decode_files(&entry.data)
    {
        let rows = if paths.len() == 1 {
            46.
        } else {
            30. * paths.len() as f32
        };
        return (
            Card::Files(paths),
            (350_f32.min(width), (rows + 16.).clamp(100., max_h)),
        );
    }
    let text = display_text(entry);
    let color = entry.text_kind.color_lines().map(|(v, _)| v);
    let mut lines = Vec::new();
    tags::measure(ui, |p| {
        for line in text.lines() {
            lines.push(p.measure(Font::ui(14.), line));
        }
    });
    let size = text_size(&lines, width, max_h, color.is_some());
    (Card::Text(text, color), size)
}

fn text_size(lines: &[f32], width: f32, max_h: f32, has_color: bool) -> (f32, f32) {
    let longest = lines.iter().copied().fold(0., f32::max);
    let min = if has_color { 212. } else { 120. };
    let mut w = (longest + 26.).max(min).min(500.).min(width);
    let height = |w: f32| {
        let rows = lines
            .iter()
            .map(|&line| (line / (w - 24.).max(1.)).ceil().max(1.))
            .sum::<f32>();
        16. + 20. * rows + if has_color { 80. } else { 0. }
    };
    let limit = 800_f32.min(width);
    while height(w) > max_h && w < limit {
        w = (w + 50.).min(limit);
    }
    (w, height(w).clamp(100., max_h))
}

// History always canonicalizes images to a top-down V5 DIB. Limit scratch
// memory to the preview size even for a long or high-resolution screenshot.
fn sampled(bytes: &[u8], bounds: [u32; 2]) -> Option<Bitmap> {
    let w = number(bytes, 4)?;
    let h = (number(bytes, 8)? as i32).checked_neg()? as u32;
    if number(bytes, 0)? != 124 || !valid_size(w, h) || number(bytes, 12)? != 32 << 16 | 1 {
        return None;
    }
    let data = bytes.get(124..124 + w as usize * h as usize * 4)?;
    // A long screenshot starts at the top at native scale. Only decode
    // the visible prefix instead of shrinking the entire image to a strip.
    let scale = (bounds[0] as f32 / w as f32).min(1.);
    let [tw, th] = [w, h].map(|n| ((n as f32 * scale).round() as u32).max(1));
    let th_visible = th.min(bounds[1].max(1));
    let image = RgbaImage::from_fn(tw, th_visible, |x, y| {
        let row = (y as u64 * h as u64 / th as u64) as usize;
        let col = (x as u64 * w as u64 / tw as u64) as usize;
        let p = (row * w as usize + col) * 4;
        image::Rgba([data[p + 2], data[p + 1], data[p], data[p + 3]])
    });
    Bitmap::from_rgba(tw, th_visible, image.into_raw())
}

fn display_text(item: &Item) -> String {
    if let Some((_, lines)) = item.text_kind.color_lines() {
        return lines.join("\n");
    }
    if item.format == CF_UNICODETEXT {
        let bytes = &item.data[..item.data.len().min(6000)];
        return String::from_utf16_lossy(&words(bytes))
            .trim_end_matches('\0')
            .to_owned();
    }
    if item.format == CF_HDROP
        && let Some(paths) = decode_files(&item.data)
    {
        return paths.join("\n").chars().take(3000).collect();
    }
    item.title.clone()
}

#[cfg(unix)]
#[derive(Clone, Copy, Default)]
#[allow(clippy::upper_case_acronyms)]
pub(super) struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[cfg(unix)]
pub(super) fn geometry(ui: &Ui<'_>, _: usize) -> Result<(RECT, RECT)> {
    // Both the panel and work area must use CPUI's logical monitor origin.
    // Querying X11 on each hover also stalls previews on remote displays.
    let (x, y) = ui.window_position().context("clipboard panel")?;
    let (w, h) = ui.window_size();
    let screen = ui.window_monitor().context("clipboard display")?;
    let dpi = ui.scale_factor().max(0.1);
    let pixels = |r: Rect| RECT {
        left: (r.x * dpi).round() as i32,
        top: (r.y * dpi).round() as i32,
        right: ((r.x + r.w) * dpi).round() as i32,
        bottom: ((r.y + r.h) * dpi).round() as i32,
    };
    Ok((pixels(Rect::new(x, y, w, h)), pixels(screen.work_area)))
}

fn placement(work: RECT, panel: RECT, gap: i32) -> Option<(bool, i32)> {
    let a = panel.left - work.left - gap;
    let b = work.right - panel.right - gap;
    (a.max(b) > 120).then_some((b >= a, a.max(b)))
}

#[cfg(windows)]
pub(super) fn geometry(_: &Ui<'_>, owner: usize) -> Result<(RECT, RECT)> {
    let hwnd = owner as HWND;
    let mut panel = RECT::default();
    let mut mon = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        ensure!(
            GetWindowRect(hwnd, &mut panel) != 0
                && IsWindowVisible(hwnd) != 0
                && IsIconic(hwnd) == 0
        );
        ensure!(GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mon) != 0);
    }
    Ok((panel, mon.rcWork))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_uses_more_spacious_side_on_negative_monitors() {
        let work = RECT {
            left: -1600,
            right: 0,
            ..Default::default()
        };
        assert_eq!(
            placement(
                work,
                RECT {
                    left: -1550,
                    right: -1190,
                    ..Default::default()
                },
                24
            ),
            Some((true, 1166))
        );
        assert_eq!(
            placement(
                work,
                RECT {
                    left: -390,
                    right: -30,
                    ..Default::default()
                },
                24
            ),
            Some((false, 1186))
        );
    }
    #[test]
    fn tall_screenshots_clip_at_the_bottom_and_text_adapts_to_the_work_area() {
        let image = RgbaImage::from_fn(160, 512, |x, y| image::Rgba([x as u8, y as u8, 93, 255]));
        let cropped = sampled(&encode_dib(&image), [200, 120]).unwrap();
        assert_eq!(cropped.size(), (160, 120));
        assert_eq!(
            &cropped.rgba()[160 * 118 * 4..160 * 118 * 4 + 4],
            &[0, 118, 93, 255]
        );
        assert_eq!(text_size(&[54.], 350., 430., false), (120., 100.));
        assert_eq!(text_size(&[15000.], 850., 250., false), (800., 250.));
    }
    #[test]
    fn thumbnail_preserves_bgra_order_and_caps_large_items() {
        let bytes = encode_dib(&RgbaImage::from_pixel(
            1000,
            200,
            image::Rgba([1, 2, 3, 200]),
        ));
        let bmp = sampled(&bytes, [100, 100]).unwrap();
        assert_eq!(bmp.size(), (100, 20));
        assert_eq!(&bmp.rgba()[..4], &[1, 2, 3, 200]);
        assert!(sampled(&bytes[..125], [100, 100]).is_none());
    }
}
