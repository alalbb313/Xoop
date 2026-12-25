//! Geometry and colours from WinClipboard.cpp (revision dab4924).
//! The title uses Xoop's active app icon. Accessory popups own separate chrome.
use super::*;
use cpui::{Font, Response, Scrollbar, Style};

pub(super) const ACCENT: Color = Color::hex(0x34c759);

#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    pub columns: usize,
    pub card: f32,
    pub joined: bool,
}

impl Layout {
    pub fn new(width: f32) -> Self {
        let list = (width - 20.).max(280.);
        let columns = ((list + 6.) / 286.).floor().max(1.) as usize;
        Self {
            columns,
            card: (list - 6. * (columns - 1) as f32) / columns as f32,
            joined: width >= 872.,
        }
    }

    fn search(self, width: f32) -> f32 {
        if self.joined {
            self.card.clamp(240., 380.)
        } else {
            (width - 100.).max(1.)
        }
    }
}

pub(super) fn tone(ui: &Ui<'_>, light: u32, dark: u32) -> Color {
    Color::hex(if ui.theme().is_dark() { dark } else { light })
}

pub(super) fn tag(ui: &Ui<'_>) -> Color {
    tone(ui, 0xe9e7e7, 0x333333)
}

pub(super) fn chip_hover(ui: &Ui<'_>) -> Color {
    tone(ui, 0xedecec, 0x2e2e2e)
}

// Ordinary toolbar symbols use the same outlines as the capture editor.
// The background and glyph are separate so a pinned button stays white on green.
pub(super) fn button(
    ui: &mut Ui<'_>,
    label: &str,
    code: char,
    side: f32,
    ink: Option<Color>,
    pinned: bool,
) -> bool {
    let t = ui.theme();
    let hover = tone(ui, 0xe5e5e5, 0x4a4a4a);
    let (radius, size, base, hot) = match side as i32 {
        32 => (
            8.,
            16.,
            if ink.is_some() {
                hover
            } else {
                tone(ui, 0xf5f4f4, 0x3a3a3a)
            },
            hover,
        ),
        26 => (7., 14., t.background.alpha(0.), hover),
        20 => (6., 12., tag(ui), chip_hover(ui)),
        _ => (4., 12., tag(ui), chip_hover(ui)),
    };
    let color = if pinned {
        Color::hex(0xffffff)
    } else {
        ink.unwrap_or(t.muted_foreground)
    };
    let (_, r) = ui
        .row()
        .size(side, side)
        .center()
        .rounded(radius)
        .bg(if pinned { ACCENT } else { base })
        .hover(|s| s.bg(if pinned { ACCENT } else { hot }))
        .children_with_response(|ui| {
            ui.canvas(side, side).pointer_events_none().paint(|p| {
                crate::desktop::board::toolbar::symbol(
                    p,
                    code,
                    (side / 2., side / 2.),
                    size,
                    color,
                );
            });
        });
    if r.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    ui.tooltip(&r, tr(label));
    r.clicked()
}

pub(super) fn title(ui: &mut Ui<'_>, nav: &Navigation, history: &mut History, busy: bool) -> bool {
    let closed = ui
        .row()
        .h(40)
        .w_fill()
        .gap(6)
        .items_center()
        .children(|ui| {
            ui.row()
                .h(40)
                .pl(2)
                .w_fill()
                .min_w(0)
                .items_center()
                .gap(6)
                .drag_window()
                .children(|ui| {
                    crate::desktop::quick_title_icon(ui);
                    ui.text(format!("Xoop {}", tr("剪切板")))
                        .text_size(12)
                        .truncate()
                        .w_fill();
                });
            if busy || nav.indexing {
                ui.spinner().size(14).tooltip(tr(if busy {
                    "输出"
                } else {
                    "正在识别图片文字…"
                }));
            }
            let fixed = history.options.pinned;
            if button(
                ui,
                if fixed {
                    "取消置顶"
                } else {
                    "窗口置顶"
                },
                '\u{e612}',
                26.,
                None,
                fixed,
            ) {
                history.options.pinned = !fixed;
            }
            button(ui, "关闭", '\u{e624}', 26., None, false)
        });
    let border = ui.theme().border;
    ui.row()
        .w_fill()
        .h(1)
        .bg(border.alpha(0.4))
        .children(|_| {});
    ui.row().w_fill().h(7).children(|_| {});
    closed
}

fn chip(ui: &mut Ui<'_>, slot: &categories::catalog::Slot, width: f32, selected: bool) -> bool {
    let t = ui.theme();
    let on = tone(ui, 0xe5e5e5, 0x424242);
    let hot = chip_hover(ui);
    let (_, chip) = ui
        .row()
        .size(width, 26)
        .rounded(7)
        .center()
        .bg(if selected { on } else { on.alpha(0.) })
        .hover(|s| s.bg(if selected { on } else { hot }))
        .children_with_response(|ui| {
            ui.text(&slot.title)
                .text_size(12)
                .truncate()
                .text_color(if selected {
                    t.foreground
                } else {
                    t.muted_foreground
                });
        });
    if chip.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    ui.tooltip(&chip, &slot.name);
    chip.clicked()
}

fn filters(ui: &mut Ui<'_>, nav: &mut Navigation, history: &mut History) {
    let slots = categories::catalog::visible_slots(history);
    if slots.is_empty() {
        return;
    }
    let mut widths = Vec::with_capacity(slots.len());
    tags::measure(ui, |p| {
        widths.extend(slots.iter().map(|s| {
            if s.title.chars().count() == 1 {
                26.
            } else {
                (p.measure(Font::ui(12.), &s.title).ceil() + 16.).clamp(26., 260.)
            }
        }));
    });
    let mut chosen = None;
    let (_, strip) = ui
        .row()
        .w_fill()
        .min_w(0)
        .h(26)
        .gap(5)
        .children_with_response(|ui| {
            if chip(ui, &slots[0], widths[0], slots[0].active(history, nav)) {
                chosen = Some(0);
            }
            let total =
                widths[1..].iter().sum::<f32>() + (slots.len().saturating_sub(2) as f32) * 5.;
            let (_, area) = ui
                .scroll()
                .both_axes()
                .w_fill()
                .min_w(0)
                .h(26)
                .scrollbar(Scrollbar::Never)
                .children_with_response(|ui| {
                    ui.row().w(total).h(26).gap(5).children(|ui| {
                        for (i, s) in slots.iter().enumerate().skip(1) {
                            if chip(ui, s, widths[i], s.active(history, nav)) {
                                chosen = Some(i);
                            }
                        }
                    });
                });
            let offset = ui.scroll_offset_x(&area);
            if let Some((x, y)) = ui.input().pointer {
                let r = area.rect();
                if x >= r.x - widths[0] - 5. && x < r.right() && y >= r.y && y < r.bottom() {
                    if ui.input().scroll != 0. {
                        ui.set_scroll_offset_x(&area, offset - ui.input().scroll.signum() * 48.);
                    }
                    if ui.input().pressed {
                        nav.chip_drag = Some((x, offset));
                    }
                }
                if let Some((start, origin)) = nav.chip_drag
                    && (x - start).abs() > 5.
                {
                    ui.set_scroll_offset_x(&area, origin + start - x);
                    chosen = None;
                }
            }
            if !ui.input().down {
                nav.chip_drag = None;
            }
            if let Some(i) = chosen
                && i > 0
            {
                let left = widths[1..i].iter().sum::<f32>() + 5. * (i - 1) as f32;
                let right = left + widths[i];
                if left < offset {
                    ui.set_scroll_offset_x(&area, left);
                } else if right > offset + area.rect().w {
                    ui.set_scroll_offset_x(&area, right - area.rect().w);
                }
            }
        });
    if strip.hovered() && ui.input().secondary {
        nav.toggle(Drawer::More);
    } else if let Some(i) = chosen {
        slots[i].choose(history, nav);
        ui.request_repaint();
    }
}

pub(super) fn search(
    ui: &mut Ui<'_>,
    nav: &mut Navigation,
    history: &mut History,
    layout: Layout,
) -> Option<Response> {
    let width = layout.search(ui.window_size().0);
    let heading = match nav.drawer {
        Some(Drawer::Categories) => Some("分类设置"),
        Some(Drawer::Tags) => Some("筛选标签"),
        _ => None,
    };
    let input = ui
        .row()
        .w_fill()
        .h(32)
        .items_center()
        .gap(8)
        .children(|ui| {
            let input = if let Some(label) = heading {
                ui.row()
                    .w_fill()
                    .h(32)
                    .px(10)
                    .items_center()
                    .children(|ui| {
                        ui.text(tr(label)).text_size(13).font_medium().truncate();
                    });
                None
            } else {
                let bg = tone(ui, 0xf5f4f4, 0x1a1a1a);
                Some(
                    ui.row()
                        .size(width, 32)
                        .px(10)
                        .items_center()
                        .rounded(8)
                        .bg(bg)
                        .children(|ui| {
                            ui.text_input(&mut history.search)
                                .unframed()
                                .w_fill()
                                .h(32)
                                .placeholder(tr("搜索剪切板…"))
                                .clearable()
                                .max_length(128)
                                .autofocus()
                                .response()
                        }),
                )
            };
            if layout.joined && heading.is_none() {
                ui.row()
                    .w_fill()
                    .min_w(0)
                    .pl(2)
                    .items_center()
                    .children(|ui| filters(ui, nav, history));
            }
            for (name, code, drawer) in [
                ("分类设置", '\u{e649}', Drawer::Categories),
                ("筛选标签", '\u{e66d}', Drawer::Tags),
            ] {
                let active =
                    nav.drawer == Some(drawer) || drawer == Drawer::Tags && nav.tag.is_some();
                if button(ui, name, code, 32., active.then_some(ACCENT), false) {
                    nav.toggle(drawer);
                    ui.request_repaint();
                }
            }
            input
        });
    if !layout.joined && heading.is_none() {
        ui.row().w_fill().h(10).children(|_| {});
        filters(ui, nav, history);
    }
    input
}

// Extended Xoop actions remain available through the counter. This keeps
// the two title controls and two search controls in their original places.
pub(super) fn counter(ui: &mut Ui<'_>, nav: &mut Navigation, total: usize, current: Option<usize>) {
    let text = match current {
        Some(i) => tr("共 {total} / {current} 条").replace("{current}", &(i + 1).to_string()),
        None => tr("共 {total} 条").to_owned(),
    }
    .replace("{total}", &total.to_string());
    let mut width = 0.;
    tags::measure(ui, |p| width = p.measure(Font::ui(11.), &text).ceil() + 14.);
    let bg = tag(ui);
    let (_, r) = ui
        .container(
            Style::row()
                .absolute()
                .right(14.)
                .bottom(14.)
                .size(width, 18.)
                .rounded(9.)
                .bg(bg)
                .center(),
        )
        .children_with_response(|ui| {
            ui.text(text).text_size(11).muted();
        });
    if r.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    ui.tooltip(&r, tr("显示更多"));
    if r.clicked() {
        nav.toggle(Drawer::More);
        ui.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn columns_and_header_switch_at_the_source_widths() {
        for (w, n, one_row, field) in [
            (360., 1, false, 260.),
            (585., 1, false, 485.),
            (586., 2, false, 486.),
            (871., 2, false, 771.),
            (872., 3, true, 280.),
            (1160., 4, true, 280.5),
        ] {
            let layout = Layout::new(w);
            assert_eq!(layout.columns, n);
            assert_eq!(layout.joined, one_row);
            assert_eq!(layout.search(w), field);
        }
    }
}
