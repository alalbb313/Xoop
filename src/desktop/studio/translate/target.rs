//! Selection translation keeps the OCR source and changes only the route.
//! The closed field follows its label. The open list keeps enough width
//! for every language and shrinks vertically as search narrows the results.
use super::*;
use crate::desktop::board::{LanguageWidths, TranslateAnchor};
use cpui::{Color, CursorIcon, Font, Rect, Style};

const FONT_SIZE: f32 = 12.5;

fn target_label(pair: Option<(usize, usize)>) -> &'static str {
    pair.and_then(|(_, to)| LANGUAGES.get(to))
        .map_or(tr("目标语言"), |l| l.label.as_str())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Press {
    Field,
    Row(usize),
}

#[derive(Default)]
pub(in crate::desktop::studio) struct Picker {
    shown: bool,
    hide_at: Option<Instant>,
    open: bool,
    pressed: Option<Press>,
    query: String,
    rows: Vec<usize>,
    labels: super::picker::LabelWidth,
    top: usize,
    thumb: Option<f32>,
    current: usize,
    changed: Option<(usize, usize)>,
}

impl Picker {
    pub fn widths(&mut self, ui: &Ui<'_>, pair: Option<(usize, usize)>) -> LanguageWidths {
        let measure = |text| ui.font_system().measure(Font::ui(FONT_SIZE), text).ceil();
        // Field includes the arrow. The list reserves a separate scrollbar
        // gutter so selecting a long name never changes the menu width.
        LanguageWidths {
            field: (measure(target_label(pair)) + 34.).max(58.),
            menu: (self
                .labels
                .widest(ui, FONT_SIZE)
                .max(measure(tr("无匹配结果")))
                + 28.)
                .max(measure(tr("搜索语言")) + 24.)
                .max(104.),
        }
    }

    fn visible(&self, layout: TranslateAnchor) -> TranslateAnchor {
        if self.open && !self.query.is_empty() {
            layout.with_rows(self.rows.len())
        } else {
            layout
        }
    }

    // A hover may reveal the field but must never take the main button's
    // click. Only an explicit field click opens the searchable list.
    pub fn hover(&mut self, ui: &mut Ui<'_>, layout: TranslateAnchor, panel: Rect) -> bool {
        let pointer = ui.pointer();
        let over = |r: Rect| pointer.is_some_and(|(x, y)| r.contains(x, y));
        if self.active()
            || over(layout.button)
            || self.shown && (over(layout.bar) || over(layout.bridge()))
        {
            self.shown = true;
            self.hide_at = None;
        } else if self.shown {
            let now = Instant::now();
            let until = *self.hide_at.get_or_insert(now + Duration::from_millis(120));
            if ui.input().pressed || over(panel) || now >= until {
                self.shown = false;
                self.hide_at = None;
            } else {
                ui.request_repaint_after(until - now);
            }
        }
        self.shown
    }

    #[cfg(any(windows, test))]
    pub fn exclusions(&self, layout: TranslateAnchor) -> impl Iterator<Item = Rect> {
        let layout = self.visible(layout);
        // Keep the crossing to the field on the same HWND as the toolbar.
        // Do not cut holes in the OCR window while the controls are hidden.
        [
            self.shown.then_some(layout.bar),
            self.open.then_some(layout.list),
        ]
        .into_iter()
        .flatten()
        .map(move |rect| {
            let mut area = rect.inset(-1., 0.);
            let gap = crate::desktop::board::toolbar::POPUP_GAP * layout.scale;
            if layout.below {
                area.y -= gap;
            }
            area.h += gap;
            area
        })
    }

    pub fn take_pair(&mut self) -> Option<(usize, usize)> {
        self.changed.take()
    }
    pub fn escape(&mut self) -> bool {
        self.shown = false;
        self.hide_at = None;
        self.thumb = None;
        self.pressed = None;
        std::mem::take(&mut self.open)
    }
    pub fn active(&self) -> bool {
        self.open || self.pressed.is_some()
    }

    pub fn input(
        &mut self,
        ui: &mut Ui<'_>,
        layout: TranslateAnchor,
        pair: Option<(usize, usize)>,
    ) -> (bool, Option<(usize, usize)>) {
        if !self.shown {
            return (false, None);
        }
        let cap = layout.capacity;
        let layout = self.visible(layout);
        let mouse = ui.pointer();
        let hot = |r: Rect| mouse.is_some_and(|(x, y)| r.contains(x, y));
        let input = ui.input();
        let key = |k| input.keys.contains(&k);
        let trigger = hot(layout.bar).then_some(Press::Field);
        let inside = trigger.is_some() || self.open && hot(layout.list);
        if !self.active() && !inside {
            return (false, None);
        }
        if input.cancel {
            self.thumb = None;
            self.pressed = None;
        }
        if input.secondary || (input.preedit.is_empty() && key(Key::Escape)) {
            let handled = self.active();
            self.escape();
            ui.request_repaint();
            return (handled, None);
        }
        if self.open && input.pressed && !inside {
            self.escape();
            ui.request_repaint();
            // Let the main icon toggle translation off with one click.
            return (!hot(layout.button), None);
        }
        if input.pressed {
            self.pressed = trigger;
        }
        let released = if input.released {
            self.pressed.take()
        } else {
            None
        };
        let mut next = None;
        if self.open {
            let old = self.query.clone();
            if key(Key::Backspace) && input.preedit.is_empty() {
                self.query.pop();
            }
            if key(Key::SelectAll)
                || input.pressed
                    && hot(layout.search())
                    && mouse.is_some_and(|(x, _)| x > layout.search().right() - 24. * layout.scale)
            {
                self.query.clear();
            }
            self.query.extend(
                input
                    .text
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(64usize.saturating_sub(self.query.len())),
            );
            if self.query != old {
                self.top = 0;
                self.current = 0;
                self.thumb = None;
                self.rows = super::picker::find(&self.query);
            }
            let rows = &self.rows;
            let max = rows.len().saturating_sub(cap);
            self.top = self.top.min(max);
            if let Some((x, y)) = mouse {
                let track = layout.track();
                let (len, unit) = layout.scroll_metrics(rows.len());
                let pos = y - track.y;
                if input.pressed && track.inset(-4. * layout.scale, 0.).contains(x, y) && max > 0 {
                    let rel = pos - unit * self.top as f32;
                    self.thumb = Some(if (0.0..=len).contains(&rel) {
                        rel
                    } else {
                        len / 2.
                    });
                }
                if let Some(offset) = self.thumb
                    && unit > 0.
                {
                    self.top = (((pos - offset) / unit).round() as usize).min(max);
                    if !input.down || input.released {
                        self.thumb = None;
                    }
                    return (true, None);
                }
            } else if input.released {
                self.thumb = None;
            }
            if input.scroll != 0. {
                let step = cap.min(3) as isize;
                self.top = self
                    .top
                    .saturating_add_signed(if input.scroll > 0. { step } else { -step })
                    .min(max);
                self.current = self.current.clamp(self.top, self.top + cap - 1);
            }
            let previous = key(Key::Up);
            if previous || key(Key::Down) {
                self.current = self
                    .current
                    .saturating_add_signed(if previous { -1 } else { 1 })
                    .min(rows.len().saturating_sub(1));
                self.top = self
                    .top
                    .min(self.current)
                    .max(self.current.saturating_sub(cap - 1));
            }
            if key(Key::Enter) && input.preedit.is_empty() {
                next = rows.get(self.current).copied()
            }
            if input.pressed || input.released {
                for (i, &id) in rows.iter().skip(self.top).take(cap).enumerate() {
                    if hot(layout.row(i)) {
                        if input.pressed && !input.released {
                            self.pressed = Some(Press::Row(id));
                        }
                        if released == Some(Press::Row(id)) || input.pressed && input.released {
                            next = Some(id);
                        }
                    }
                }
            }
        }
        if trigger.is_some() && released == trigger {
            self.open = !self.open;
            ui.request_repaint();
            self.query.clear();
            self.rows = (0..LANGUAGES.len()).collect();
            self.current = pair.map_or(0, |p| p.1);
            self.top = self
                .current
                .saturating_sub(3)
                .min(LANGUAGES.len().saturating_sub(layout.capacity));
            self.top = self
                .top
                .max(self.current.saturating_sub(layout.capacity - 1));
        }
        let change = next.and_then(|to| {
            self.escape();
            ui.request_repaint();
            let (from, prev) = pair.unwrap_or((0, 1));
            if prev == to && pair.is_some() {
                // Choosing the automatic route explicitly also saves it,
                // without submitting a duplicate translation.
                self.changed = pair;
                return None;
            }
            let from = if from == to {
                if prev != to {
                    prev
                } else {
                    usize::from(to == 0)
                }
            } else {
                from
            };
            self.changed = Some((from, to));
            self.changed
        });
        if inside {
            let search = self.open
                && hot(layout.search())
                && mouse.is_some_and(|(x, _)| x < layout.search().right() - 24. * layout.scale);
            ui.set_cursor(if search {
                CursorIcon::Text
            } else {
                CursorIcon::Pointer
            })
        }
        (true, change)
    }
    pub fn draw(
        &self,
        ui: &mut Ui<'_>,
        anchor: TranslateAnchor,
        pair: Option<(usize, usize)>,
        dark: bool,
    ) {
        if !self.shown {
            return;
        }
        let l = self.visible(anchor);
        let (w, h) = ui.window_size();
        let mouse = ui.pointer();
        let hot = |r: Rect| mouse.is_some_and(|(x, y)| r.contains(x, y));
        let s = l.scale;
        let hover = Color::hex(if dark { 0x333333 } else { 0xe5e5e5 });
        let preedit = ui.input().preedit.clone();
        ui.container(
            Style::row()
                .absolute()
                .left(0.)
                .top(0.)
                .size(w, h)
                .overflow_hidden(),
        )
        .children(|ui| {
            let canvas = ui.canvas(w, h).pointer_events_none();
            let canvas = if self.open { canvas.ime() } else { canvas };
            canvas.paint(|p| {
                let f = Font::ui(FONT_SIZE * s);
                let bar = l.bar;
                {
                    let fg = crate::desktop::board::toolbar::qr_bubble(
                        p,
                        bar,
                        l.button.x + l.button.w / 2.,
                        l.below,
                        s,
                        dark,
                    );
                    let r = bar.inset(4. * s, 4. * s);
                    p.rounded(r, 6. * s, hover);
                    let x = r.right() - 10. * s;
                    let y = r.y + r.h / 2.;
                    p.text(f, (r.x + 6. * s, y - 8. * s), target_label(pair), fg);
                    p.line((x - 3. * s, y - 2. * s), (x, y + s), 1.5 * s, fg);
                    p.line((x, y + s), (x + 3. * s, y - 2. * s), 1.5 * s, fg);
                }
                if !self.open {
                    return;
                }
                let fg = crate::desktop::board::toolbar::qr_bubble(
                    p,
                    l.list,
                    bar.x + bar.w / 2.,
                    l.below,
                    s,
                    dark,
                );
                let r = l.search();
                p.rounded(r, 6. * s, hover);
                let mut query = self.query.clone();
                query.push_str(&preedit);
                while !query.is_empty() && p.measure(f, &query) > r.w - 38. * s {
                    query.remove(0);
                }
                let x = r.x + 8. * s;
                let y = r.y + r.h / 2. - 8. * s;
                p.text(
                    f,
                    (x, y),
                    if query.is_empty() {
                        tr("搜索语言")
                    } else {
                        &query
                    },
                    if query.is_empty() { fg.alpha(0.55) } else { fg },
                );
                let x = x + p.measure(f, &query);
                p.rect(Rect::new(x, y, s, 16. * s), fg);
                p.ime_caret(Rect::new(x, y, s, 16. * s));
                if !query.is_empty() {
                    p.text(f, (r.right() - 17. * s, y), "×", fg)
                }
                let rows = &self.rows;
                if rows.is_empty() {
                    let r = l.row(0);
                    p.text(
                        f,
                        (r.x + 6. * s, r.y + r.h / 2. - 8. * s),
                        tr("无匹配结果"),
                        fg.alpha(0.55),
                    );
                }
                for (i, &id) in rows.iter().skip(self.top).take(l.capacity).enumerate() {
                    let r = l.row(i);
                    if hot(r) || self.current == self.top + i {
                        p.rounded(r, 6. * s, hover)
                    }
                    let color = if pair.is_some_and(|p| p.1 == id) {
                        Color::hex(0x34c759)
                    } else {
                        fg
                    };
                    let label = &LANGUAGES[id].label;
                    let width = p.measure(f, label);
                    let font = if width > r.w - 12. * s {
                        Font::ui(FONT_SIZE * s * (r.w - 12. * s) / width)
                    } else {
                        f
                    };
                    p.text(font, (r.x + 6. * s, r.y + r.h / 2. - 8. * s), label, color);
                }
                if rows.len() > l.capacity {
                    let track = l.track();
                    let (len, unit) = l.scroll_metrics(rows.len());
                    p.rounded(
                        Rect::new(track.x, track.y + self.top as f32 * unit, track.w, len),
                        2. * s,
                        fg.alpha(0.35),
                    );
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WIDTHS: LanguageWidths = LanguageWidths {
        field: 84.,
        menu: 136.,
    };

    #[test]
    fn label_widths_keep_the_arrow_clear_and_fit_every_name_in_one_menu() {
        struct Measure(Picker);
        impl cpui::App for Measure {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let menu = self.0.widths(ui, None).menu;
                for (id, language) in LANGUAGES.iter().enumerate() {
                    let widths = self.0.widths(ui, Some((0, id)));
                    let label = ui
                        .font_system()
                        .measure(Font::ui(FONT_SIZE), &language.label);
                    assert_eq!(widths.field, (label.ceil() + 34.).max(58.));
                    assert_eq!(widths.menu, menu);
                    assert!(widths.menu >= label + 28.);
                }
            }
        }
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut view = cpui::Offscreen::new_transparent(640., 480., 1.5).unwrap();
        ctx.frame(&mut view, &mut Measure(Picker::default()));
    }

    #[test]
    fn hover_reveals_the_field_and_keeps_the_translate_button_clickable() {
        struct Field(Picker, TranslateAnchor);
        impl cpui::App for Field {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let (handled, _) = self.0.input(ui, self.1, Some((0, 1)));
                if ui
                    .pointer()
                    .is_some_and(|(x, y)| self.1.button.contains(x, y))
                {
                    assert!(!handled);
                }
                self.0.hover(ui, self.1, Rect::new(120., 440., 600., 42.));
            }
        }
        let button = Rect::new(560., 440., 42., 42.);
        let anchor = TranslateAnchor::place(
            button,
            Rect::new(120., 440., 600., 42.),
            Rect::new(0., 0., 1024., 546.),
            Rect::new(120., 30., 350., 395.),
            None,
            WIDTHS,
        )
        .unwrap();
        let mut app = Field(Picker::default(), anchor);
        let mut view = cpui::Offscreen::new_transparent(1024., 546., 1.5).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let point = |r: Rect| Some((r.x + r.w * 0.5, r.y + r.h * 0.5));
        ctx.input.pointer = point(anchor.bar);
        ctx.frame(&mut view, &mut app);
        assert!(!app.0.shown);
        assert_eq!(app.0.exclusions(anchor).count(), 0);
        for r in [button, anchor.bridge(), anchor.bar] {
            ctx.input.pointer = point(r);
            ctx.frame(&mut view, &mut app);
            assert!(app.0.shown && !app.0.active());
            assert_eq!(app.0.exclusions(anchor).count(), 1);
        }
        ctx.input.pointer = Some((145., 460.));
        ctx.frame(&mut view, &mut app);
        assert!(!app.0.shown);
        let mut click = |app: &mut Field, area: Rect, fraction: f32, ctrl: bool| {
            for down in [true, false] {
                ctx.input.command = ctrl;
                ctx.input.pointer = Some((area.x + area.w * fraction, area.y + area.h * 0.5));
                ctx.input.pressed = down;
                ctx.input.down = down;
                ctx.input.released = !down;
                ctx.frame(&mut view, app);
            }
        };
        for x in [0.5, 0.84] {
            click(&mut app, button, x, false);
            assert!(!app.0.active());
        }
        click(&mut app, anchor.bar, 0.5, false);
        assert!(app.0.open);
        click(&mut app, anchor.row(2), 0.5, false);
        assert_eq!(app.0.take_pair(), Some((0, 2)));
        assert!(!app.0.active());

        assert!(!app.0.shown);
        click(&mut app, button, 0.84, true);
        assert!(!app.0.active());
        click(&mut app, anchor.bar, 0.5, false);
        assert!(app.0.open);
        assert_eq!(app.0.exclusions(anchor).count(), 2);
        click(&mut app, Rect::new(0., 0., 20., 20.), 0.5, false);
        assert!(!app.0.active());
        click(&mut app, button, 0.5, false);
        click(&mut app, anchor.bar, 0.5, false);
        ctx.input.released = false;
        ctx.input.scroll = 60.;
        ctx.frame(&mut view, &mut app);
        assert_eq!(app.0.top, 3);
        ctx.input.scroll = 0.;
        ctx.input.keys.push(Key::Down);
        ctx.frame(&mut view, &mut app);
        assert_eq!(app.0.current, 4);
        ctx.input.keys.clear();
        ctx.input.text = "ZH".into();
        ctx.frame(&mut view, &mut app);
        assert_eq!(app.0.rows.first(), Some(&1));
        ctx.input.text.clear();
        ctx.input.keys.push(Key::Escape);
        ctx.frame(&mut view, &mut app);
        assert!(!app.0.active());
    }

    #[test]
    fn filtering_shrinks_the_list_and_its_cutout_without_moving_the_field() {
        let picker = Picker {
            shown: true,
            open: true,
            query: "zh-tw".into(),
            rows: vec![2],
            ..Default::default()
        };
        for y in [0., 558.] {
            let button = Rect::new(286., y, 42., 42.);
            let anchor = TranslateAnchor::place(
                button,
                Rect::new(0., y, 600., 42.),
                Rect::new(0., 0., 600., 600.),
                Rect::new(0., 100., 100., 160.),
                None,
                WIDTHS,
            )
            .unwrap();
            assert_eq!(anchor.capacity, 6);
            let one = picker.visible(anchor);
            assert_eq!(one.bar, anchor.bar);
            assert_eq!(one.list.h, 54.);
            assert_eq!(one.list, anchor.with_rows(0).list);
            assert_eq!(one.list.w, anchor.list.w);
            assert_eq!(
                one.list.y,
                if one.below {
                    anchor.list.y
                } else {
                    anchor.list.bottom() - one.list.h
                }
            );
            assert_eq!(one.search(), anchor.search());
            assert!(one.row(0).bottom() <= one.search().y || one.search().bottom() <= one.row(0).y);
            let (thumb, step) = one.scroll_metrics(31);
            assert!(thumb >= 8.);
            assert!((thumb + 30. * step - one.track().h).abs() < 0.001);
            let rect = picker.exclusions(anchor).last().unwrap();
            assert_eq!(rect.h, one.list.h + 8.);
            assert!(rect.h < anchor.list.h);
        }
    }

    #[test]
    fn language_bubbles_remain_on_the_button_axis_even_with_large_or_full_crops() {
        let work = Rect::new(0., 0., 1024., 546.);
        let picker = Picker {
            shown: true,
            open: true,
            ..Default::default()
        };
        for (crop, panel, avoid_crop) in [
            (
                Rect::new(206., 100., 600., 280.),
                Rect::new(206., 384., 797., 42.),
                true,
            ),
            (
                Rect::new(190., 240., 830., 298.),
                Rect::new(190., 194., 797., 42.),
                true,
            ),
            (
                Rect::new(2., 4., 790., 534.),
                Rect::new(10., 480., 797., 42.),
                false,
            ),
            (
                Rect::new(0., 0., 1024., 420.),
                Rect::new(40., 424., 960., 42.),
                true,
            ),
            (work, Rect::new(10., 470., 990., 42.), false),
        ] {
            let button = Rect::new(panel.right() - 218., panel.y, 42., 42.);
            let layout = TranslateAnchor::place(button, panel, work, crop, None, WIDTHS).unwrap();
            for r in [layout.bar, layout.list] {
                assert!((r.x + r.w * 0.5 - button.x - button.w * 0.5).abs() < 0.001);
                assert!(r.bottom() <= panel.y || r.y >= panel.bottom());
            }
            for r in picker.exclusions(layout) {
                assert!(r.y >= panel.bottom() - 0.001 || r.bottom() <= panel.y + 0.001);
                if avoid_crop {
                    let hit = r.intersect(crop);
                    assert!(hit.w <= 0. || hit.h <= 0.);
                }
            }
        }
    }

    #[test]
    fn wrapped_toolbar_and_language_menu_stay_on_the_button_monitor() {
        let work = Rect::new(1440., 160., 480., 420.);
        for y in [160., 328., 496.] {
            let l = TranslateAnchor::place(
                Rect::new(1878., y, 42., 42.),
                Rect::new(1440., y, 480., 84.),
                work,
                Rect::new(1440., 250., 150., 160.),
                None,
                WIDTHS,
            )
            .unwrap();
            for r in [l.bar, l.list, l.row(l.capacity - 1)] {
                assert!(r.x >= work.x && r.right() <= work.right());
                assert!(r.y >= work.y && r.bottom() <= work.bottom());
                assert!(r.bottom() < y || r.y > y + 84.);
            }
        }
    }
    #[test]
    fn inline_uses_the_same_pair_as_the_standalone_panel() {
        let mut panel = Panel::default();
        panel.remember_inline((0, 1));
        assert_eq!(panel.take_preference(), Some((0, 1)));
        assert_eq!(panel.take_preference(), None);
        panel.remember_inline((0, 1));
        assert_eq!(panel.take_preference(), None);
    }
    #[test]
    fn target_rows_stay_inside_small_screens_and_filter_language_codes() {
        for y in [10., 278.] {
            let button = Rect::new(380., y, 42., 42.);
            let l = TranslateAnchor::place(
                button,
                button,
                Rect::new(0., 0., 430., 330.),
                Rect::new(0., 80., 180., 190.),
                None,
                WIDTHS,
            )
            .unwrap();
            let bar = l.bar;
            assert_eq!(bar.w, WIDTHS.field * l.scale);
            assert_eq!(bar.h, 30. * l.scale);
            assert_eq!(l.list.w, WIDTHS.menu * l.scale);
            assert!(l.list.h <= 174. * l.scale);
            assert_eq!(l.row(0).right() + 4. * l.scale, l.track().x);
            assert!(l.list.y >= bar.bottom() + 7.9 || l.list.bottom() + 7.9 <= bar.y);
            for r in [bar, l.list, l.row(0), l.row(l.capacity - 1)] {
                assert!(r.x >= 0. && r.y >= 0. && r.right() <= 430. && r.bottom() <= 330.);
            }
        }
        assert!(super::super::picker::find("ZH").contains(&1));
    }
}
