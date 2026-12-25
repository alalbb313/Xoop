use super::*;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
};

#[cfg(windows)]
fn local_time(ms: u64) -> Option<SYSTEMTIME> {
    let ticks = ms
        .checked_mul(10_000)
        .and_then(|v| v.checked_add(116444736000000000))?;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    if ms == 0
        || unsafe {
            FileTimeToSystemTime(&ft, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
        }
    {
        return None;
    }
    Some(local)
}

#[cfg(unix)]
#[allow(non_snake_case, clippy::upper_case_acronyms)]
struct SYSTEMTIME {
    wYear: i32,
    wMonth: i32,
    wDay: i32,
    wHour: i32,
    wMinute: i32,
}

#[cfg(unix)]
fn local_time(ms: u64) -> Option<SYSTEMTIME> {
    if ms == 0 {
        return None;
    }
    let time: libc::time_t = (ms / 1000).try_into().ok()?;
    let mut tm = std::mem::MaybeUninit::uninit();
    let t = unsafe { libc::localtime_r(&time, tm.as_mut_ptr()).as_ref() }?;
    Some(SYSTEMTIME {
        wYear: t.tm_year + 1900,
        wMonth: t.tm_mon + 1,
        wDay: t.tm_mday,
        wHour: t.tm_hour,
        wMinute: t.tm_min,
    })
}

fn date(local: &SYSTEMTIME) -> String {
    format!("{:04}-{:02}-{:02}", local.wYear, local.wMonth, local.wDay)
}

pub(super) fn timestamp(ms: u64) -> String {
    let (Some(local), Some(today)) = (local_time(ms), local_time(store::now())) else {
        return String::new();
    };
    if local.wYear != today.wYear {
        return date(&local);
    }
    let time = format!("{:02}:{:02}", local.wHour, local.wMinute);
    if local.wMonth == today.wMonth && local.wDay == today.wDay {
        time
    } else {
        format!("{:02}-{:02} {time}", local.wMonth, local.wDay)
    }
}

pub(super) fn envelope_timestamp(ms: u64) -> String {
    let Some(local) = local_time(ms) else {
        return String::new();
    };
    let date = date(&local);
    if store::now().saturating_sub(ms) < 365 * 86_400_000 {
        format!("{date} {:02}:{:02}", local.wHour, local.wMinute)
    } else {
        date
    }
}

fn details(item: &Item) -> String {
    match item.format {
        CF_DIBV5 => item.title.replace(' ', ""),
        CF_UNICODETEXT => {
            let bytes = item.text_bytes;
            match bytes {
                0..1024 => format!("{bytes} B"),
                1024..1048576 => format!("{:.1} KB", bytes as f32 / 1024.),
                _ => format!("{:.1} MB", bytes as f32 / 1048576.),
            }
        }
        _ => String::new(),
    }
}

pub(super) fn category(item: &Item) -> (&'static str, IconName) {
    match item.source {
        Source::Capture => ("截图", IconName::Scissors),
        Source::Recording => ("录屏", IconName::Video),
        Source::Clipboard => match item.format {
            CF_DIBV5 => ("图片", IconName::Image),
            CF_HDROP => ("文件", IconName::Files),
            _ => match item.text_kind {
                TextKind::Link => ("链接", IconName::Link),
                TextKind::Color { .. } => ("色值", IconName::Palette),
                _ => ("文字", IconName::FileText),
            },
        },
    }
}

fn mixed_body(ui: &mut Ui<'_>, doc: &rich::Document, height: f32, available: f32) -> Option<usize> {
    use rich::Segment;
    let mut target = None;
    let total_images = doc
        .parts
        .iter()
        .filter(|s| matches!(s, Segment::Image(_)))
        .count();
    let images = total_images.min(3);
    let texts = (doc.parts.len() - total_images).min(3);
    let t = ui.theme();
    let width = if texts > 0 { 86. } else { available };
    ui.column().w(width).h(height).gap(3).children(|ui| {
        let side = (height + 3.) / images.max(1) as f32 - 3.;
        for (i, b) in doc
            .parts
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                if let Segment::Image(b) = p {
                    Some((i, b))
                } else {
                    None
                }
            })
            .take(images)
        {
            let (w, h) = b.size();
            let scale = (width / w as f32).min(side / h as f32);
            let (_, thumb) = ui
                .row()
                .w_fill()
                .h(side)
                .center()
                .rounded(4)
                .hover(|s| s.bg(t.background))
                .children_with_response(|ui| {
                    ui.image(b)
                        .size((w as f32 * scale).max(1.), (h as f32 * scale).max(1.));
                });
            if thumb.hovered() {
                target = Some(i);
            }
        }
    });
    if texts > 0 {
        ui.column()
            .w_fill()
            .min_w(0)
            .h(height)
            .gap(2)
            .children(|ui| {
                let side = (height + 2.) / texts as f32 - 2.;
                for (i, text) in doc
                    .parts
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| {
                        if let Segment::Text(t) = p {
                            Some((i, t))
                        } else {
                            None
                        }
                    })
                    .take(texts)
                {
                    let (_, line) = ui
                        .row()
                        .w_fill()
                        .h(side)
                        .rounded(4)
                        .hover(|s| s.bg(t.background))
                        .children_with_response(|ui| {
                            ui.text(text.chars().take(320).collect::<String>())
                                .text_size(13)
                                .w_fill()
                                .line_height(18)
                                .line_clamp((side / 18.).max(1.) as u32);
                        });
                    if line.hovered() {
                        target = Some(i);
                    }
                }
            });
    }
    target
}

pub(super) fn body(ui: &mut Ui<'_>, item: &Item, height: f32) -> Option<String> {
    if let Some((rgb, lines)) = item.text_kind.color_lines() {
        let t = ui.theme();
        let edge = if t.is_dark() {
            Color::hex(0xffffff).alpha(0.20)
        } else {
            Color::hex(0).alpha(0.15)
        };
        ui.row()
            .size(36, 36)
            .bg(Color::hex(rgb))
            .rounded(6)
            .border(1, edge)
            .children(|_| {});
        let mut clicked = None;
        ui.column().w_fill().gap(0).children(|ui| {
            for (i, line) in lines.into_iter().enumerate() {
                let (size, h) = if i == 0 { (13., 18.) } else { (11., 15.) };
                let mut w = 0.;
                tags::measure(ui, |p| {
                    w = p.measure(cpui::Font::ui(size), &line).ceil() + 8.
                });
                let (_, r) = ui
                    .row()
                    .size(w, h)
                    .px(2)
                    .items_center()
                    .rounded(4)
                    .hover(|s| s.bg(t.background))
                    .children_with_response(|ui| {
                        ui.text(&line)
                            .w_fill()
                            .truncate()
                            .text_size(size)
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
        return clicked;
    }
    if let Some(b) = &item.preview {
        let (w, h) = b.size();
        let k = (height / h as f32).min(220. / w as f32).min(1.);
        let width = (w as f32 * k).max(1.);
        let height = (h as f32 * k).max(1.);
        ui.row()
            .size(width, height)
            .rounded(5)
            .overflow_hidden()
            .children(|ui| {
                ui.image(b).alt(&item.title).size(width, height);
            });
    } else if item.format == CF_HDROP {
        let t = ui.theme();
        // Keep only the two display strings. Never stat paths on the UI thread.
        let (file, sub) = ui.local(("file-caption", item.id, item.created_ms), || {
            let paths = decode_files(&item.data).unwrap_or_default();
            let first = paths.first().unwrap_or(&item.title);
            let path = std::path::Path::new(first);
            let file = path
                .file_name()
                .and_then(|v| v.to_str())
                .unwrap_or(first)
                .to_owned();
            let sub = if paths.len() > 1 {
                format!("{} · {}", tr("文件"), paths.len())
            } else {
                path.parent()
                    .and_then(|p| {
                        p.file_name()
                            .and_then(|s| s.to_str())
                            .or_else(|| p.to_str())
                    })
                    .unwrap_or_default()
                    .to_owned()
            };
            (file, sub)
        });
        ui.row().size(36, 36).center().children(|ui| {
            if let Some(icon) = source::file_image(item) {
                let (w, h) = icon.size();
                let scale = 36. / w.max(h) as f32;
                ui.image(&icon).size(w as f32 * scale, h as f32 * scale);
            } else {
                ui.icon(IconName::Files)
                    .size(24)
                    .text_color(t.muted_foreground);
            }
        });
        ui.column().w_fill().gap(0).pl(4).children(|ui| {
            ui.text(file)
                .text_size(13)
                .w_fill()
                .line_height(18)
                .truncate();
            ui.text(sub)
                .text_size(11)
                .w_fill()
                .line_height(15)
                .truncate()
                .muted();
        });
    } else {
        let t = ui.theme();
        let color = if item.text_kind == TextKind::Link {
            if t.is_dark() {
                Color::hex(0x70aeff)
            } else {
                Color::hex(0x2563c9)
            }
        } else {
            t.foreground
        };
        ui.text(&item.title)
            .text_size(13)
            .text_color(color)
            .line_height(18)
            .w_fill()
            .line_clamp((height / 18.) as u32);
    }
    None
}

// WinClipboard::EstimatePreviewLines bounds the scan at three lines, even for
// very large clipboard entries. The content width is per column.
fn height_for(width: f32, item: &Item) -> f32 {
    if item.rich.is_some() {
        return 78.;
    }
    if let Some(img) = &item.preview {
        let (w, h) = img.size();
        return (h as f32)
            .min(width.min(220.) * h as f32 / w as f32)
            .clamp(24., 200.);
    }
    if item.format == CF_HDROP || matches!(item.text_kind, TextKind::Color { .. }) {
        return 44.;
    }
    let mut total = 0.;
    let mut lines = 1;
    for ch in item.title.encode_utf16() {
        if ch == 13 {
            continue;
        }
        total += if (0x2e80..=0xffef).contains(&ch) {
            13.
        } else {
            6.5
        };
        if total >= width * lines as f32 {
            lines += 1;
        }
        if lines == 3 {
            break;
        }
    }
    lines as f32 * 18.
}

fn flash(remaining_ms: f32) -> f32 {
    let x = (remaining_ms / 100.)
        .min((300. - remaining_ms) / 50.)
        .clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn footer(
    ui: &mut Ui<'_>,
    item: &Item,
    i: usize,
    rack: bool,
    hot: bool,
    width: f32,
) -> (Option<Action>, bool) {
    let mut action = None;
    let mut labels = Vec::new();
    let mut remaining = width - 42. - if rack { 21. } else { 0. };
    let label = tr(category(item).0);
    tags::measure(ui, |p| {
        for (text, filter) in
            std::iter::once((label, false)).chain(item.labels().map(|(name, _)| (name, true)))
        {
            let w = p.measure(cpui::Font::ui(11.), text).ceil() + 10.;
            if w <= remaining {
                labels.push((text, w, filter));
                remaining -= w + 5.;
            }
        }
    });
    let bg = chrome::tag(ui);
    let hover = chrome::chip_hover(ui);
    let (_, bar) = ui
        .row()
        .w_fill()
        .h(16)
        .gap(5)
        .items_center()
        .children_with_response(|ui| {
            for (text, w, filter) in labels {
                let (_, chip) = ui
                    .row()
                    .size(w, 16.)
                    .rounded(4)
                    .center()
                    .bg(bg)
                    .hover(|s| s.bg(if filter { hover } else { bg }))
                    .children_with_response(|ui| {
                        ui.text(text).text_size(11).muted();
                    });
                if filter {
                    if chip.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if chip.clicked() {
                        action = Some(Action::FilterTag(text.to_owned()));
                    }
                }
            }
            if chrome::button(ui, "编辑标签", '\u{e652}', 16., None, false) {
                action = Some(Action::Tag(i));
            }
            ui.spacer();
            if hot {
                if rack {
                    let (_, r) = ui
                        .row()
                        .size(16, 16)
                        .rounded(4)
                        .center()
                        .bg(bg)
                        .hover(|s| s.bg(hover))
                        .children_with_response(|ui| {
                            let t = ui.theme();
                            ui.icon(IconName::Paperclip)
                                .size(12)
                                .text_color(t.muted_foreground);
                        });
                    ui.tooltip(&r, tr("快速上绳"));
                    if r.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if r.clicked() {
                        action = Some(Action::Hang(i));
                    }
                }
                if chrome::button(
                    ui,
                    if item.pinned {
                        "取消置顶"
                    } else {
                        "置顶"
                    },
                    '\u{e69c}',
                    16.,
                    None,
                    item.pinned,
                ) {
                    action = Some(Action::Top(i));
                }
            }
        });
    (action, bar.hovered())
}

pub(super) fn card(
    ui: &mut Ui<'_>,
    nav: &Navigation,
    item: &Item,
    i: usize,
    rack: bool,
    width: f32,
    now: Instant,
) -> (Option<Action>, cpui::Response, Option<usize>, bool) {
    let mut part = None;
    let mut action = None;
    let mut tag_hot = false;
    let checked = nav.marked.iter().position(|&id| id == item.id);
    let copied = nav
        .copied
        .filter(|(id, _)| *id == item.id)
        .map_or(0., |(_, until)| {
            flash(until.saturating_duration_since(now).as_secs_f32() * 1000.)
        });
    let bg = chrome::tone(ui, 0xf6f5f5, 0x1e1e1e);
    let edge = if checked.is_some() {
        chrome::ACCENT
    } else if item.pinned {
        bg.mix(chrome::ACCENT, 0.3)
    } else if nav.selected == Some(item.id) && nav.over.is_none() {
        ui.theme().border_strong
    } else {
        bg
    };
    let content = (width - 20.).max(40.);
    let height = height_for(content, item);
    let (_, response) = ui
        .column()
        .w_fill()
        .gap(0)
        .pb(6)
        .children_with_response(|ui| {
            ui.column()
                .w_fill()
                .px(10)
                .py(10)
                .gap(0)
                .bg(bg)
                .rounded(8)
                .border(
                    if copied > 0. { 2 } else { 1 },
                    edge.mix(chrome::ACCENT, copied),
                )
                .children(|ui| {
                    ui.row()
                        .h(20)
                        .w_fill()
                        .items_center()
                        .gap(4)
                        .children(|ui| {
                            if nav.multiple {
                                let (_, choice) = ui
                                    .row()
                                    .size(20, 20)
                                    .center()
                                    .rounded(10)
                                    .bg(if checked.is_some() {
                                        chrome::ACCENT
                                    } else {
                                        bg
                                    })
                                    .children_with_response(|ui| {
                                        if let Some(order) = checked {
                                            ui.text(order + 1)
                                                .text_size(11)
                                                .text_color(Color::hex(0xffffff));
                                        } else {
                                            let color = ui.theme().muted_foreground;
                                            ui.icon(IconName::Circle).size(14).text_color(color);
                                        }
                                    });
                                if choice.clicked() {
                                    action = Some(Action::Toggle(i));
                                }
                            }
                            if let Some(icon) = &item.origin_icon {
                                ui.image(icon).size(16, 16);
                            }
                            ui.text(format!(
                                "{}   {}",
                                timestamp(item.created_ms),
                                details(item)
                            ))
                            .w_fill()
                            .truncate()
                            .text_size(11)
                            .muted();
                            if nav.over == Some(item.id) {
                                if chrome::button(ui, "复制", '\u{e647}', 20., None, false) {
                                    action = Some(Action::Copy(i));
                                }
                                if chrome::button(
                                    ui,
                                    if item.favorite {
                                        "取消收藏"
                                    } else {
                                        "收藏"
                                    },
                                    '\u{e69b}',
                                    20.,
                                    item.favorite.then_some(Color::hex(0xf5a623)),
                                    false,
                                ) {
                                    action = Some(Action::Favorite(i));
                                }
                                if chrome::button(ui, "贴图", '\u{e612}', 20., None, false) {
                                    action = Some(Action::Pin(i));
                                }
                                if chrome::button(ui, "移除", '\u{e65b}', 20., None, false) {
                                    action = Some(Action::Remove(i));
                                }
                            }
                        });
                    ui.row().h(2).w_fill().children(|_| {});
                    let (line, body) = ui
                        .row()
                        .w_fill()
                        .h(height)
                        .gap(6)
                        .items_center()
                        .children_with_response(|ui| {
                            if let Some(doc) = &item.rich {
                                part = mixed_body(ui, doc, height, content);
                                None
                            } else {
                                body(ui, item, height)
                            }
                        });
                    if body.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if line.is_some() || body.clicked() {
                        action = Some(Action::Activate(i, line));
                    }
                    ui.row().h(12).w_fill().children(|_| {});
                    let (choice, hot) =
                        footer(ui, item, i, rack, nav.over_tags == Some(item.id), content);
                    tag_hot = hot;
                    if choice.is_some() {
                        action = choice;
                    }
                });
        });
    if action.is_none() && response.clicked() {
        action = Some(Action::Activate(i, None));
    }
    (action, response, part, tag_hot)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copied_border_eases_in_holds_then_fades() {
        for (ms, alpha) in [
            (300., 0.),
            (275., 0.5),
            (250., 1.),
            (100., 1.),
            (50., 0.5),
            (0., 0.),
        ] {
            assert_eq!(flash(ms), alpha);
        }
    }
    #[test]
    fn text_preview_uses_the_column_width_and_three_line_limit() {
        let text = Item::from_content(1, &Content::Text("文".repeat(34)));
        assert_eq!(height_for(520., &text), 18.);
        assert_eq!(height_for(260., &text), 36.);
        assert_eq!(height_for(180., &text), 54.);
    }
}
