//! Both the Alt+V panel and the rack envelope edit the same category order.
use super::*;
use cpui::{Font, Rect, Style};

#[derive(Clone, Copy)]
struct Drag(usize);

fn nearest(
    rects: &[(usize, Rect)],
    omit: usize,
    area: Rect,
    (x, y): (f32, f32),
) -> Option<(usize, bool)> {
    rects
        .iter()
        .filter(|(index, r)| *index != omit && r.bottom() > area.y && r.y < area.bottom())
        .map(|(index, r)| {
            let dx = x - (r.x + r.w * 0.5);
            let dy = y - (r.y + r.h * 0.5);
            (*index, dx > 0., dx * dx + dy * dy)
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(index, after, _)| (index, after))
}

fn move_to(
    history: &mut History,
    nav: &mut Navigation,
    slots: Vec<catalog::Slot>,
    from: usize,
    hidden: bool,
    target: Option<(usize, bool)>,
) {
    let Some(slot) = slots.get(from) else { return };
    if slot.builtin == Some(0) && hidden {
        return;
    }
    let reset = hidden && slot.active(history, nav);
    slot.set_hidden(history, hidden);
    if let Some((to, after)) = target {
        catalog::reorder(history, slots, from, to, after);
    }
    if reset {
        if let Some(first) = catalog::visible_slots(history).first() {
            first.choose(history, nav);
            nav.drawer = Some(Drawer::Categories);
        }
    }
}

fn badge(ui: &mut Ui<'_>, title: &str) -> bool {
    let (_, r) = ui
        .container(
            Style::row()
                .absolute()
                .right(-2.)
                .top(-2.)
                .size(14., 14.)
                .rounded(7.)
                .center()
                .bg(Color::hex(0xff383c)),
        )
        .children_with_response(|ui| {
            ui.icon(IconName::Close)
                .size(10)
                .text_color(Color::hex(0xffffff));
        });
    if r.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    ui.tooltip(&r, tr(title));
    r.clicked()
}

fn label(ui: &mut Ui<'_>, slot: &catalog::Slot, history: &History) {
    let style = match slot.builtin {
        Some(id) => history.catalog.builtins.get(&id).map(|(_, style)| style),
        None => history.catalog.styles.get(&slot.name),
    };
    if let Some(style) = style.filter(|d| !d.icon.is_empty()) {
        ui.text(&style.icon).text_size(18);
        if style.hide {
            return;
        }
    }
    ui.text(&slot.name).text_size(12).truncate();
}

pub(in crate::desktop::history::panel) fn draw(
    ui: &mut Ui<'_>,
    history: &mut History,
    nav: &mut Navigation,
) {
    let slots = catalog::slots(history);
    let mut widths = Vec::with_capacity(slots.len());
    let max_width = (ui.window_size().0 - 44.).max(38.);
    let height = ui.window_size().1;
    tags::measure(ui, |p| {
        widths.extend(slots.iter().map(|slot| {
            if slot.title.chars().count() == 1 {
                38.
            } else {
                (p.measure(Font::ui(12.), &slot.title).ceil() + 24.).clamp(38., max_width)
            }
        }));
    });
    let bg = chrome::tone(ui, 0xf5f4f4, 0x1a1a1a);
    let hover = chrome::chip_hover(ui);
    let chip = chrome::tag(ui);
    let mut over = None;
    let mut insert = None;
    let mut dropped = None;
    ui.column().fill().gap(10).children(|ui| {
        for hidden in [false, true] {
            let mut rects = Vec::new();
            let (_, area) = ui
                .column()
                .fill()
                .rounded(8)
                .bg(bg)
                .p(8)
                .gap(0)
                .children_with_response(|ui| {
                    ui.scroll()
                        .fill()
                        .scrollbar(cpui::Scrollbar::Scroll)
                        .children(|ui| {
                            ui.row()
                                .w_fill()
                                .flex_wrap()
                                .gap(5)
                                .items_center()
                                .children(|ui| {
                                    for (i, slot) in slots
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, slot)| slot.hidden(history) == hidden)
                                    {
                                        let (delete, r) = ui
                                            .row()
                                            .size(widths[i], 38.)
                                            .center()
                                            .gap(3)
                                            .rounded(8)
                                            .bg(chip)
                                            .hover(|s| s.bg(hover))
                                            .children_with_response(|ui| {
                                                label(ui, slot, history);
                                                if let Some((id, after)) = nav.chip_insert
                                                    && id == i
                                                {
                                                    let bar = Style::row()
                                                        .absolute()
                                                        .top(3.)
                                                        .size(2., 32.)
                                                        .bg(chrome::ACCENT);
                                                    ui.container(if after {
                                                        bar.right(-3.)
                                                    } else {
                                                        bar.left(-3.)
                                                    })
                                                    .children(|_| {});
                                                }
                                                slot.builtin.is_none()
                                                    && nav.chip_hover == Some(i)
                                                    && badge(ui, "移除分类")
                                            });
                                        rects.push((i, r.rect()));
                                        if !hidden && rects.len() == 1 {
                                            let color = ui.theme().border.alpha(0.24);
                                            ui.row().size(0.5, 28.).bg(color).children(|_| {});
                                        }
                                        if r.hovered() {
                                            over = Some(i);
                                            ui.set_cursor(CursorIcon::Grab);
                                        }
                                        if slot.name != slot.title {
                                            ui.tooltip(&r, &slot.name);
                                        }
                                        if ui.drag_source(&r, || Drag(i)) {
                                            ui.set_cursor(CursorIcon::Grabbing);
                                            ui.drag_preview(|ui| {
                                                ui.row()
                                                    .size(widths[i], 38.)
                                                    .rounded(8)
                                                    .center()
                                                    .bg(chip)
                                                    .children(|ui| label(ui, slot, history));
                                            });
                                        } else if delete {
                                            nav.dialog = Some(Dialog::remove(&slot.name, true));
                                        } else if r.double_clicked() {
                                            let mut edit = Dialog::edit(Some(&slot.name));
                                            edit.builtin = slot.builtin;
                                            edit.style = match slot.builtin {
                                                Some(id) => history
                                                    .catalog
                                                    .builtins
                                                    .get(&id)
                                                    .map(|(_, d)| d),
                                                None => history.catalog.styles.get(&slot.name),
                                            }
                                            .cloned()
                                            .unwrap_or_default();
                                            nav.dialog = Some(edit);
                                        }
                                    }
                                    if !hidden {
                                        let (_, r) = ui
                                            .row()
                                            .size(38, 38)
                                            .rounded(8)
                                            .center()
                                            .bg(chip)
                                            .hover(|s| s.bg(hover))
                                            .children_with_response(|ui| {
                                                let ink = ui.theme().muted_foreground;
                                                ui.icon(IconName::Plus).size(16).text_color(ink);
                                            });
                                        ui.tooltip(&r, tr("添加分类"));
                                        if r.hovered() {
                                            ui.set_cursor(CursorIcon::Pointer);
                                        }
                                        if r.clicked() {
                                            nav.dialog = Some(Dialog::edit(None));
                                        }
                                    }
                                });
                        });
                    if hidden
                        && (rects.is_empty()
                            || rects
                                .last()
                                .is_some_and(|(_, r)| r.bottom() < height * 0.75 - 5.))
                    {
                        ui.container(
                            Style::row()
                                .absolute()
                                .left(0.)
                                .top(0.)
                                .fill()
                                .center()
                                .px(10),
                        )
                        .children(|ui| {
                            ui.text(tr("拖动分类到这里隐藏"))
                                .text_size(12)
                                .muted()
                                .truncate();
                        });
                    }
                });
            if let Some(pos) = ui.pointer() {
                let mut target = ui.drop_target::<Drag>(&area);
                if let Some(&Drag(from)) = target.payload() {
                    let allowed = slots
                        .get(from)
                        .is_some_and(|s| !(hidden && s.builtin == Some(0)));
                    if allowed {
                        insert = nearest(&rects, from, area.rect(), pos);
                        if target.drop().is_some() {
                            dropped = Some((from, hidden, insert));
                        }
                    }
                }
            }
        }
    });
    if nav.chip_hover != over || nav.chip_insert != insert {
        nav.chip_hover = over;
        nav.chip_insert = insert;
        ui.request_repaint();
    }
    if let Some((from, hidden, target)) = dropped {
        move_to(history, nav, slots, from, hidden, target);
        nav.chip_insert = None;
        nav.chip_hover = None;
        ui.request_repaint();
    }
}

pub(in crate::desktop::history::panel) fn tags_card(
    ui: &mut Ui<'_>,
    history: &History,
    nav: &mut Navigation,
) {
    let mut labels = std::collections::BTreeMap::<&str, usize>::new();
    for item in &history.entries {
        for (name, category) in item.labels() {
            if !category {
                *labels.entry(name).or_default() += 1;
            }
        }
    }
    let bg = chrome::tone(ui, 0xf6f5f5, 0x1e1e1e);
    let chip = chrome::tag(ui);
    let hover = chrome::tone(ui, 0xe5e5e5, 0x3a3a3a);
    let max_width = (ui.window_size().0 - 48.).max(24.);
    let mut over = None;
    ui.column().fill().rounded(8).p(12).bg(bg).children(|ui| {
        if labels.is_empty() {
            ui.row().fill().center().children(|ui| {
                ui.text(tr("暂无标签")).text_size(12).muted();
            });
            return;
        }
        let mut chips = Vec::new();
        tags::measure(ui, |p| {
            for (name, count) in labels {
                let text = format!("{name}  {count}");
                let w = (p.measure(Font::ui(12.), &text).ceil() + 12.).min(max_width);
                chips.push((name, text, w));
            }
        });
        ui.scroll()
            .fill()
            .scrollbar(cpui::Scrollbar::Scroll)
            .children(|ui| {
                ui.row().w_fill().flex_wrap().gap(6).children(|ui| {
                    for (i, (name, text, w)) in chips.into_iter().enumerate() {
                        let active = nav.tag.as_deref() == Some(name);
                        let (delete, r) = ui
                            .row()
                            .size(w, 20.)
                            .rounded(4)
                            .center()
                            .bg(if active { chrome::ACCENT } else { chip })
                            .hover(|s| s.bg(if active { chrome::ACCENT } else { hover }))
                            .children_with_response(|ui| {
                                let t = ui.theme();
                                ui.text(text).text_size(12).truncate().text_color(
                                    if active || nav.chip_hover == Some(i) {
                                        t.foreground
                                    } else {
                                        t.muted_foreground
                                    },
                                );
                                nav.chip_hover == Some(i) && badge(ui, "移除标签")
                            });
                        if r.hovered() {
                            over = Some(i);
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        if delete {
                            nav.dialog = Some(Dialog::remove(name, false));
                        } else if r.clicked() {
                            nav.tag = (!active).then(|| name.to_owned());
                            nav.drawer = None;
                            nav.reset_rows();
                            ui.request_repaint();
                        }
                    }
                });
            });
    });
    if nav.chip_hover != over {
        nav.chip_hover = over;
        ui.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_uses_nearest_visible_chip_in_the_target_lane() {
        let area = Rect::new(0., 0., 300., 94.);
        let rects = [
            (0, Rect::new(8., 8., 42., 38.)),
            (1, Rect::new(55., 8., 48., 38.)),
            (2, Rect::new(8., 51., 50., 38.)),
            (3, Rect::new(8., 96., 48., 38.)),
        ];
        assert_eq!(nearest(&rects, 0, area, (20., 65.)), Some((2, false)));
        assert_eq!(nearest(&rects, 1, area, (52., 22.)), Some((0, true)));
        assert_eq!(nearest(&rects, 0, area, (44., 95.)), Some((2, true)));
        assert_eq!(nearest(&[], 1, area, (30., 25.)), None);
    }
}
