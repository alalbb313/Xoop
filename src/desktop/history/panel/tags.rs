//! ClipTagWindow keeps a short, fixed footer even when its label pool scrolls.
use super::*;
use cpui::{Font, Rect, Style};

const WIDTH: f32 = 340.;
const PAD: f32 = 18.;
const FIELD_PAD: f32 = 6.;
const INPUT: f32 = 96.;
const FIELD_LIMIT: usize = 12;
pub(super) const CATEGORY: char = '\u{1f}';

impl Item {
    /// Original archives store one free-form line. New entries use one line
    /// per label, with a non-printing marker for custom categories.
    pub(in crate::desktop::history) fn labels(&self) -> impl Iterator<Item = (&str, bool)> {
        self.tag.lines().filter_map(|s| {
            let name = s
                .trim_start_matches(CATEGORY)
                .split('\u{1e}')
                .next()?
                .trim();
            (!name.is_empty()).then_some((name, s.starts_with(CATEGORY)))
        })
    }
}

#[derive(Clone, Debug)]
struct Chip {
    name: String,
    category: bool,
    caption: String,
    width: f32,
}

fn pool(entries: &VecDeque<Item>, categories: &[String]) -> Vec<Chip> {
    let mut seen = std::collections::HashMap::<&str, usize>::new();
    let mut count = Vec::<usize>::new();
    let mut list = Vec::<Chip>::new();
    for category in categories {
        seen.insert(category.as_str(), list.len());
        list.push(Chip {
            name: category.clone(),
            category: true,
            caption: category.clone(),
            width: 0.,
        });
        count.push(0);
    }
    for entry in entries {
        for (name, category) in entry.labels() {
            if let Some(&n) = seen.get(name) {
                list[n].category |= category;
                count[n] += 1;
            } else {
                seen.insert(name, list.len());
                list.push(Chip {
                    name: name.to_string(),
                    category,
                    caption: name.to_string(),
                    width: 0.,
                });
                count.push(1);
            }
        }
    }
    for (chip, n) in list.iter_mut().zip(count) {
        if !chip.category {
            chip.caption = format!("{} {n}", chip.name);
        }
    }
    list
}

fn rows(width: f32, sizes: impl Iterator<Item = f32>) -> f32 {
    let (mut h, mut x) = (0., 0.);
    for n in sizes {
        if x > 0. && x + n > width {
            h += 24.;
            x = 0.;
        }
        if h == 0. {
            h = 20.;
        }
        x += n + 4.;
    }
    h
}

pub(super) fn measure(ui: &mut Ui<'_>, f: impl FnOnce(&cpui::Painter<'_>)) {
    ui.container(Style::row().absolute().left(0.).top(0.).size(1., 1.))
        .children(|ui| {
            ui.canvas(1., 1.).pointer_events_none().paint(|p| f(p));
        });
}

pub(super) struct Editor {
    target: (u32, u64),
    selected: Vec<Chip>,
    pool: Vec<Chip>,
    panel: Rect,
    work: Rect,
    draft: String,
    focus: bool,
    activated: bool,
    button_widths: [f32; 2],
}

impl Editor {
    pub(super) fn new(
        ui: &mut Ui<'_>,
        entries: &VecDeque<Item>,
        categories: &[String],
        index: usize,
    ) -> Self {
        let scale = ui.scale_factor().max(0.1);
        let (w, h) = ui.window_size();
        let (x, y) = ui.window_position().unwrap_or_default();
        let fallback = Rect::new(x, y, w, h);
        let (panel, work) = native_owner(ui)
            .ok()
            .and_then(|owner| preview::geometry(ui, owner).ok())
            .map(|(panel, work)| {
                let [panel, work] = [panel, work].map(|r| {
                    Rect::new(
                        r.left as f32 / scale,
                        r.top as f32 / scale,
                        (r.right - r.left) as f32 / scale,
                        (r.bottom - r.top) as f32 / scale,
                    )
                });
                (panel, work)
            })
            .unwrap_or((fallback, fallback));
        let item = &entries[index];
        let mut pool = pool(entries, categories);
        let mut selected = Vec::new();
        for (name, category) in item.labels() {
            if !selected.iter().any(|c: &Chip| c.name == name) {
                selected.push(Chip {
                    name: name.to_owned(),
                    category: category || pool.iter().any(|c| c.name == name && c.category),
                    caption: name.to_owned(),
                    width: 0.,
                });
            }
        }
        let mut button_widths = [72.; 2];
        measure(ui, |p| {
            for c in pool.iter_mut().chain(&mut selected) {
                c.width = p.measure(Font::ui(12.), &c.caption).ceil() + 12.;
            }
            button_widths = ["取消", "保存"]
                .map(|s| (p.measure(Font::ui(12.), tr(s)).ceil() + 22.).clamp(72., 140.));
        });
        Self {
            target: (item.id, item.created_ms),
            selected,
            pool,
            panel,
            work,
            draft: String::new(),
            focus: true,
            activated: false,
            button_widths,
        }
    }

    pub(super) fn matches(&self, item: &Item) -> bool {
        self.target == (item.id, item.created_ms)
    }

    fn width(&self) -> f32 {
        WIDTH
            .min(self.panel.w - 16.)
            .min(self.work.w - 16.)
            .max(196.)
    }

    fn field(&self) -> impl Iterator<Item = &Chip> {
        self.selected
            .iter()
            .filter(|c| !c.category)
            .take(FIELD_LIMIT)
    }
    fn field_height(&self) -> f32 {
        rows(
            self.width() - 2. * (PAD + FIELD_PAD),
            self.field().map(|c| c.width).chain([INPUT]),
        ) + 10.
    }
    pub(super) fn bounds(&self) -> Rect {
        let w = self.width();
        let inner = w - PAD * 2.;
        let section = |category| {
            rows(
                inner,
                self.pool
                    .iter()
                    .filter(move |c| c.category == category)
                    .map(|c| c.width),
            )
        };
        let cat = section(true);
        let body = 19. + section(false) + if cat > 0. { cat + 29. } else { 0. };
        let fixed = 112. + self.field_height();
        let max_h = (self.panel.h.min(self.work.h) - 16.).max(fixed + 60.);
        let h = (fixed + body).min(max_h);
        let x = (self.panel.x + (self.panel.w - w) / 2.).clamp(
            self.work.x,
            (self.work.x + self.work.w - w).max(self.work.x),
        );
        let y = (self.panel.y + (self.panel.h - h) / 2.).clamp(
            self.work.y,
            (self.work.y + self.work.h - h).max(self.work.y),
        );
        Rect::new(x, y, w, h)
    }

    fn toggle(&mut self, chip: &Chip) {
        if let Some(i) = self.selected.iter().position(|c| c.name == chip.name) {
            self.selected.remove(i);
        } else if self.selected.len() < MAX_LABELS {
            let mut selected = chip.clone();
            selected.caption.clone_from(&chip.name);
            self.selected.push(selected);
        }
        self.focus = true;
    }

    fn can_save(&self) -> bool {
        self.selected.len() < MAX_LABELS
            || self.draft.trim().is_empty()
            || self.selected.iter().any(|c| c.name == self.draft.trim())
    }

    pub(super) fn encode(mut self) -> String {
        let name = self
            .draft
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect::<String>();
        let name = name.trim();
        if !name.is_empty() {
            let category = self.pool.iter().any(|c| c.name == name && c.category);
            if let Some(chip) = self.selected.iter_mut().find(|c| c.name == name) {
                chip.category |= category;
            } else if self.selected.len() < MAX_LABELS {
                self.selected.push(Chip {
                    name: name.to_owned(),
                    category,
                    caption: String::new(),
                    width: 0.,
                });
            }
        }
        self.selected
            .into_iter()
            .map(|c| {
                if c.category {
                    format!("{CATEGORY}{}", c.name)
                } else {
                    c.name
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn render(&mut self, ui: &mut Ui<'_>) -> Option<bool> {
        if ui.window_focused() {
            self.activated = true;
        } else if self.activated {
            return Some(false);
        }
        let composing = !ui.input().preedit.is_empty();
        if !composing && ui.take_key(Key::Escape) {
            return Some(false);
        }
        let bounds = self.bounds();
        popups::place(ui, bounds);
        let t = ui.theme();
        let (bg, line, field) = if t.is_dark() {
            (0x2c2c2c, 0x3a3a3a, 0x1a1a1a)
        } else {
            (0xffffff, 0xe6e3e3, 0xf5f4f4)
        };
        let inner = bounds.w - 2. * PAD;
        let mut action = None;
        let mut clicked = None;
        ui.column()
            .fill()
            .px(PAD - 1.)
            .py(15)
            .gap(10)
            .bg(Color::hex(bg))
            .border(1, Color::hex(line))
            .rounded(10)
            .children(|ui| {
                ui.row().h(20).w_fill().items_center().children(|ui| {
                    ui.text(tr("分类与标签"))
                        .font_medium()
                        .text_size(14)
                        .w_fill()
                        .truncate();
                    if self.selected.len() >= MAX_LABELS {
                        ui.text(format!("{MAX_LABELS} / {MAX_LABELS}"))
                            .text_size(12)
                            .muted();
                    }
                });
                ui.scroll().fill().children(|ui| {
                    ui.column().w_fill().gap(10).children(|ui| {
                        for category in [true, false] {
                            if category && !self.pool.iter().any(|c| c.category) {
                                continue;
                            }
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.text(tr(if category { "分类" } else { "标签" }))
                                    .text_size(12)
                                    .line_height(15)
                                    .muted();
                                ui.container(Style::row().w(inner).flex_wrap().gap(4))
                                    .children(|ui| {
                                        for c in self.pool.iter().filter(|c| c.category == category)
                                        {
                                            let selected =
                                                self.selected.iter().any(|v| v.name == c.name);
                                            if chip(ui, c, selected, inner) {
                                                clicked = Some(c.clone());
                                            }
                                        }
                                    });
                            });
                        }
                    });
                });
                let style = Style::row()
                    .w_fill()
                    .h(self.field_height())
                    .flex_wrap()
                    .px(FIELD_PAD)
                    .py(5)
                    .gap(4)
                    .bg(Color::hex(field))
                    .rounded(8);
                let (_, field) = ui.container(style).children_with_response(|ui| {
                    for c in self.field() {
                        if chip(ui, c, false, inner - 2. * FIELD_PAD) {
                            clicked = Some(c.clone());
                        }
                    }
                    let input = ui
                        .text_input(&mut self.draft)
                        .small()
                        .unframed()
                        .w(INPUT)
                        .h(20)
                        .max_length(80)
                        .placeholder(tr("输入标签…"))
                        .response();
                    if std::mem::take(&mut self.focus) || clicked.is_some() {
                        ui.focus(&input);
                    }
                    if !composing && input.submitted() && self.can_save() {
                        action = Some(true);
                    }
                });
                if field.pressed() {
                    self.focus = true;
                    ui.request_repaint();
                }
                ui.row()
                    .w_fill()
                    .h(30)
                    .items_center()
                    .gap(8)
                    .children(|ui| {
                        ui.spacer();
                        if ui
                            .button(tr("取消"))
                            .w(self.button_widths[0])
                            .ghost()
                            .small()
                            .clicked()
                        {
                            action = Some(false);
                        }
                        if ui
                            .button(tr("保存"))
                            .w(self.button_widths[1])
                            .disabled(!self.can_save())
                            .primary()
                            .small()
                            .clicked()
                        {
                            action = Some(true);
                        }
                    });
            });
        if let Some(mut chip) = clicked {
            measure(ui, |p| {
                chip.width = p.measure(Font::ui(12.), &chip.name).ceil() + 12.
            });
            self.toggle(&chip);
            ui.request_repaint();
        }
        action
    }
}

fn chip(ui: &mut Ui<'_>, c: &Chip, active: bool, limit: f32) -> bool {
    let theme = ui.theme();
    let dark = theme.is_dark();
    let color = if active {
        GREEN
    } else {
        Color::hex(if dark { 0x333333 } else { 0xe9e7e7 })
    };
    let hover = if active {
        GREEN.alpha(0.9)
    } else {
        Color::hex(if dark { 0x2e2e2e } else { 0xedecec })
    };
    let (_, response) = ui
        .row()
        .size(c.width.min(limit), 20)
        .px(6)
        .center()
        .bg(color)
        .rounded(4)
        .hover(|s| s.bg(hover))
        .children_with_response(|ui| {
            ui.text(&c.caption)
                .text_size(12)
                .truncate()
                .text_color(if active {
                    Color::hex(0xffffff)
                } else {
                    theme.muted_foreground
                });
        });
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn categories_are_separate_from_tag_counts_and_wrap_before_the_input() {
        let mut a = Item::from_content(1, &Content::Text("alpha".into()));
        let mut b = Item::from_content(2, &Content::Text("beta".into()));
        a.tag = "\u{1f}group\none\ntwo".into();
        b.tag = "one".into();
        let all = pool(&VecDeque::from([a, b]), &["group".into()]);
        assert_eq!(
            all.iter().map(|c| c.caption.as_str()).collect::<Vec<_>>(),
            ["group", "one 2", "two 1"]
        );
        assert!(all[0].category);
        assert_eq!(rows(292., [192., INPUT].into_iter()), 20.);
        assert_eq!(rows(292., [193., INPUT].into_iter()), 44.);
    }
}
