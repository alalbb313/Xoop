mod cards;
pub(super) mod categories;
mod chrome;
#[cfg_attr(unix, path = "panel/delivery_unix.rs")]
mod delivery;
pub(super) mod envelope;
pub(super) mod output;
pub(super) mod popups;
pub(super) mod preview;
mod tags;

use super::*;
use crate::i18n::tr;
use cpui::{Color, CursorIcon, IconName, Key};
use std::time::Instant;
#[cfg(windows)]
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::GetDoubleClickTime,
    WindowsAndMessaging::{GetSystemMetrics, SM_CXDOUBLECLK, SM_CYDOUBLECLK},
};

const GREEN: Color = Color::hex(0x2fb867);

#[derive(Clone, Default)]
struct Navigation {
    pages: Pages,
    selected: Option<u32>,
    pointer: Option<(f32, f32)>,
    chip_drag: Option<(f32, f32)>,
    chip_hover: Option<usize>,
    chip_insert: Option<(usize, bool)>,
    over: Option<u32>,
    over_tags: Option<u32>,
    layout_width: f32,
    anchor: Option<u32>,
    copied: Option<(u32, Instant)>,
    reveal: u8,
    indexing: bool,
    clicked: Option<Click>,
    preview: Option<u32>,
    suppressed: Option<u32>,
    scroll_until: Option<Instant>,
    marked: Vec<u32>,
    multiple: bool,
    tag: Option<String>,
    drawer: Option<Drawer>,
    dialog: Option<categories::Dialog>,
    target: Option<delivery::Target>,
    focused: bool,
    error: Option<&'static str>,
    dismiss_at: Option<Instant>,
}

#[derive(Clone, Default)]
struct Pages {
    count: usize,
    step: usize,
    offset: f32,
    before_search: Option<(usize, f32)>,
    filter: Filter,
    tag: Option<String>,
}

impl Pages {
    // A drawer or footer can change the filter after the list has been
    // built. Compare against the last displayed list, not the frame's input.
    fn filter_changed(&mut self, filter: Filter, tag: Option<&str>) -> bool {
        if self.filter == filter && self.tag.as_deref() == tag {
            return false;
        }
        self.filter = filter;
        self.tag = tag.map(str::to_owned);
        true
    }

    fn prepare(
        &mut self,
        size: i32,
        reset: bool,
        searching: bool,
        filter_changed: bool,
    ) -> Option<f32> {
        let step = usize::try_from(size)
            .unwrap_or(MAX_ITEMS)
            .clamp(10, MAX_ITEMS);
        if self.step != step || filter_changed {
            self.step = step;
            self.count = step;
            self.offset = 0.;
            self.before_search = None;
            return Some(0.);
        }
        if !reset {
            return None;
        }
        if searching {
            self.before_search.get_or_insert((self.count, self.offset));
        } else if let Some((count, y)) = self.before_search.take() {
            self.count = count;
            return Some(y);
        }
        self.count = step;
        Some(0.)
    }

    fn include(&mut self, row: usize) {
        self.count = self.count.max((row + 1).div_ceil(self.step) * self.step);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Drawer {
    Tags,
    More,
    Categories,
    Clear,
}

#[derive(Clone)]
struct Click {
    id: u32,
    color: Option<String>,
    at: Instant,
    pos: (f32, f32),
}

impl Navigation {
    fn clear_preview(&mut self) {
        self.clicked = None;
        self.preview = None;
        self.suppressed = None;
    }

    fn reset_rows(&mut self) {
        self.clear_preview();
        self.marked.clear();
        self.selected = None;
        self.reveal = 1;
    }

    fn click(&mut self, click: Click, time: Duration, dx: f32, dy: f32) -> bool {
        if self.clicked.as_ref().is_some_and(|last| {
            last.id == click.id
                && last.color == click.color
                && click.at.saturating_duration_since(last.at) <= time
                && (click.pos.0 - last.pos.0).abs() <= dx
                && (click.pos.1 - last.pos.1).abs() <= dy
        }) {
            self.clear_preview();
            return true;
        }
        if self.preview == Some(click.id) {
            self.preview = None;
            self.suppressed = Some(click.id);
        } else {
            self.suppressed = None;
            self.preview = Some(click.id);
        }
        self.clicked = Some(click);
        false
    }

    fn preview_id(&mut self, hover: Option<u32>, enabled: bool) -> Option<u32> {
        if self.suppressed != hover {
            self.suppressed = None;
        }
        self.preview
            .or_else(|| hover.filter(|id| enabled && self.suppressed != Some(*id)))
    }

    fn mark(&mut self, id: u32, range: bool, visible: &[u32]) {
        self.clear_preview();
        self.multiple = true;
        if range
            && let Some(&anchor) = self.marked.last()
            && let Some(a) = visible.iter().position(|&i| i == anchor)
            && let Some(b) = visible.iter().position(|&i| i == id)
        {
            for k in 0..=a.abs_diff(b) {
                let next = visible[if a <= b { a + k } else { a - k }];
                if !self.marked.contains(&next) {
                    self.marked.push(next);
                }
            }
        } else if let Some(pos) = self.marked.iter().position(|&v| v == id) {
            self.marked.remove(pos);
        } else {
            self.marked.push(id);
        }
    }

    fn toggle(&mut self, drawer: Drawer) {
        self.error = None;
        self.drawer = (self.drawer != Some(drawer)).then_some(drawer);
        self.chip_hover = None;
        self.chip_insert = None;
        self.clear_preview();
    }
}

enum Action {
    Copy(usize),
    Activate(usize, Option<String>),
    Toggle(usize),
    Output(usize, Option<String>),
    OutputMarked,
    Favorite(usize),
    Top(usize),
    Tag(usize),
    FilterTag(String),
    Hang(usize),
    Pin(usize),
    Remove(usize),
}

fn navigation(ui: &mut Ui<'_>) -> Option<Key> {
    if !ui.input().preedit.is_empty() || ui.input().shift {
        return None;
    }
    [
        Key::Up,
        Key::Down,
        Key::PageUp,
        Key::PageDown,
        Key::Home,
        Key::End,
    ]
    .into_iter()
    .find(|&key| ui.take_key(key))
}

fn move_to(key: Key, current: Option<usize>, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match key {
        Key::Home => 0,
        Key::End => last,
        Key::Up => current.unwrap_or(0).saturating_sub(1),
        Key::PageUp => current.unwrap_or(0).saturating_sub(5),
        Key::Down => current.map_or(0, |row| (row + 1).min(last)),
        Key::PageDown => current.map_or(0, |row| (row + 5).min(last)),
        _ => return None,
    })
}

fn icon(ui: &mut Ui<'_>, title: &str, name: IconName, active: bool) -> bool {
    if active && matches!(name, IconName::Star) {
        let (_, star) = ui
            .row()
            .size(24, 24)
            .center()
            .rounded(6)
            .hover(|s| s.bg(Color::hex(0xfbbf24).alpha(0.13)))
            .children_with_response(|ui| {
                ui.icon(IconName::Star)
                    .size(15)
                    .text_color(Color::hex(0xe9a017));
            });
        if star.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        ui.tooltip(&star, tr(title));
        return star.clicked();
    }
    let button = ui
        .button(tr(title))
        .small()
        .icon(name)
        .icon_only()
        .tooltip(tr(title));
    if active {
        button.primary().clicked()
    } else {
        button.ghost().clicked()
    }
}

impl History {
    // Both the panel and external close requests (Alt+V, rack, capture)
    // must discard the previous query, even when OCR keeps the index alive.
    pub(in crate::desktop) fn close_panel(&mut self) {
        if !self.options.auto_ocr {
            self.release_index();
        }
        self.search.clear();
        self.filter = Filter::All;
        self.failed = false;
        self.windows = Default::default();
    }
}

fn close(history: &mut History, ui: &mut Ui<'_>) {
    if let Some(target) = delivery::Target::from_history(history)
        && let Ok(owner) = native_owner(ui)
    {
        let _ = target.refocus(owner);
    }
    history.close_panel();
    ui.close_window();
}

const FILTERS: [(Filter, &str); 9] = [
    (Filter::All, "全部"),
    (Filter::Capture, "截图"),
    (Filter::Text, "文字"),
    (Filter::Images, "图片"),
    (Filter::Files, "文件"),
    (Filter::Favorites, "收藏"),
    (Filter::Recording, "录屏"),
    (Filter::Colors, "色值"),
    (Filter::Links, "链接"),
];

fn drawer(ui: &mut Ui<'_>, history: &mut History, nav: &mut Navigation, which: Drawer) {
    if which == Drawer::Clear {
        ui.column().fill().center().gap(8).children(|ui| {
            ui.text(format!("{} · {}", tr("清空"), history.entries.len()))
                .font_medium();
            ui.row().items_center().gap(10).children(|ui| {
                if ui.button(tr("取消")).small().clicked() {
                    nav.drawer = None;
                }
                if ui.button(tr("清空")).danger().small().clicked() {
                    history.clear();
                    nav.reset_rows();
                    nav.multiple = false;
                    nav.drawer = None;
                    nav.tag = None;
                    nav.error = None;
                }
            });
        });
        return;
    }
    if which == Drawer::More {
        ui.row()
            .h(32)
            .items_center()
            .w_fill()
            .gap(8)
            .children(|ui| {
                if ui
                    .button(tr("多选"))
                    .icon(IconName::Checklist)
                    .small()
                    .clicked()
                {
                    nav.multiple = !nav.multiple;
                    nav.marked.clear();
                    nav.clear_preview();
                    nav.drawer = None;
                    ui.request_repaint();
                }
                if ui
                    .button(tr("清空"))
                    .icon(IconName::Trash)
                    .small()
                    .disabled(history.entries.is_empty())
                    .clicked()
                {
                    nav.toggle(Drawer::Clear);
                }
            });
    }
    if which == Drawer::Categories {
        return categories::manage::draw(ui, history, nav);
    }
    if which == Drawer::Tags {
        return categories::manage::tags_card(ui, history, nav);
    }
    let slots = categories::catalog::visible_slots(history);
    ui.row().h(24).items_center().w_fill().children(|ui| {
        ui.text(tr("显示更多")).text_size(12).muted();
        ui.spacer();
        if icon(ui, "重置", IconName::RotateCcw, false) {
            categories::catalog::reset(history);
        }
        if icon(ui, "完成", IconName::Check, false) {
            nav.drawer = None;
        }
    });
    ui.list(slots.len())
        .fill()
        .estimated_row_height(34.)
        .scrollbar_gutter()
        .show(|ui, row| {
            let slot = &slots[row];
            let t = ui.theme();
            let (_, option) = ui
                .row()
                .w_fill()
                .px(9)
                .h(34)
                .gap(6)
                .items_center()
                .rounded(6)
                .hover(|s| s.bg(t.muted))
                .children_with_response(|ui| {
                    if slot.active(history, nav) {
                        ui.icon(IconName::Check).size(15).text_color(chrome::ACCENT);
                    }
                    ui.text(&slot.title).w_fill().truncate().text_size(13);
                });
            if option.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            if option.clicked() {
                slot.choose(history, nav);
            }
        });
}

pub(super) fn render(history: &mut History, ui: &mut Ui<'_>) {
    let mut theme = ui.theme().with_accent(chrome::ACCENT).with_font_size(13.);
    theme.background = chrome::tone(ui, 0xffffff, 0x262626);
    theme.foreground = chrome::tone(ui, 0x0a0a0a, 0xfafafa);
    theme.muted_foreground = chrome::tone(ui, 0x737373, 0xa1a1a1);
    theme.border = chrome::tone(ui, 0xe5e5e5, 0x363636);
    theme.border_strong = chrome::tone(ui, 0xd4d4d4, 0x404040);
    theme.accent_foreground = Color::hex(0xffffff);
    ui.with_theme(theme, |ui| panel(history, ui));
}

fn panel(history: &mut History, ui: &mut Ui<'_>) {
    let mut nav = ui.local("clipboard-nav", || Navigation {
        target: delivery::Target::from_history(history),
        ..Navigation::default()
    });
    let mut job = ui.local_mut(
        "clipboard-output",
        Option::<output::Job>::default,
        Option::take,
    );
    let mut dismiss = false;
    let composing = !ui.input().preedit.is_empty();
    let editing = history.windows.editing();
    let modal = nav.dialog.is_some();
    let escape = !composing && ui.take_key(Key::Escape);
    if editing && (escape || ui.input().pressed || ui.input().secondary) {
        history.windows.cancel(ui);
    }
    if escape && modal {
        if let Some(dialog) = &mut nav.dialog
            && dialog.picker
        {
            dialog.picker = false;
        } else {
            nav.dialog = None;
        }
        ui.request_repaint();
    } else if escape && !editing {
        if job.is_some() {
            job = None;
            dismiss = true;
        } else if nav.drawer.take().is_none() {
            if nav.multiple {
                nav.marked.clear();
                nav.multiple = false;
            } else if nav.preview.is_some() {
                nav.clear_preview();
            } else {
                dismiss = true;
            }
        }
    }
    if !modal
        && !editing
        && !composing
        && nav.drawer == Some(Drawer::Categories)
        && ui.take_key(Key::Enter)
    {
        nav.drawer = None;
        history.windows.focus_search = true;
        ui.request_repaint();
    }
    let now = Instant::now();
    // Cancel a queued paste before a fresh click can be interpreted as
    // part of that earlier user action.
    if job.is_some() && (ui.input().pressed || ui.input().secondary || ui.input().cancel) {
        job = None;
        nav.error = Some("输出已中止，请检查目标窗口");
    }
    if let Some(active) = job.as_mut() {
        match active.tick(now) {
            Ok(Some(delay)) => ui.request_repaint_after(delay),
            Ok(None) => {
                job = None;
                nav.marked.clear();
                nav.multiple = false;
                if !history.options.pinned {
                    nav.dismiss_at = Some(now + Duration::from_millis(220));
                }
            }
            Err(_) => {
                job = None;
                nav.error = Some("输出已中止，请检查目标窗口");
                nav.focused = false;
            }
        }
    }
    if let Some(until) = nav.dismiss_at {
        if now >= until {
            dismiss = true;
        } else {
            ui.request_repaint_after(until - now);
        }
    }
    let busy = job.is_some() || nav.dismiss_at.is_some();
    let owner = native_owner(ui).unwrap_or_default();
    if owner != 0 && !busy {
        if history.windows.protect_focus(now) {
            nav.focused = !editing && ui.window_focused();
        } else if ui.window_focused() {
            nav.focused = true;
        } else if nav.focused {
            if nav.dialog.take().is_some() || nav.drawer == Some(Drawer::Tags) {
                if !modal {
                    nav.drawer = None;
                }
                nav.focused = false;
            } else if !history.options.pinned {
                dismiss = true;
            }
        }
    }
    if dismiss {
        close(history, ui);
        return;
    }
    if history.watch_enabled() {
        ui.request_repaint_after(Duration::from_millis(180));
    }
    history.poll();
    if nav.layout_width == 0.
        && history.filter == Filter::All
        && let Some(first) = categories::catalog::visible_slots(history).first()
    {
        first.choose(history, &mut nav);
    }
    let index = history.search_index(ui);
    let mut action = None;
    let direction = if editing || nav.drawer.is_some() || busy {
        None
    } else {
        navigation(ui)
    };
    let moved = ui.input().pointer != nav.pointer;
    nav.pointer = ui.input().pointer;
    if let Some((_, until)) = nav.copied {
        if until > now {
            ui.request_repaint();
        } else {
            nav.copied = None;
        }
    }
    let mut hovered = None;
    let mut preview_part = None;
    let mut anchor = None;
    let mut visible = Vec::new();
    let mut preview_anchor = None;
    let rack = super::super::rack::enabled();
    let (width, height) = ui.window_size();
    let layout = chrome::Layout::new(width);
    let resized = nav.layout_width != width;
    nav.layout_width = width;
    let t = ui.theme();
    let border = 1. / ui.scale_factor();
    ui.container(
        cpui::Style::row()
            .absolute()
            .left(0.)
            .top(0.)
            .size(width, height)
            .rounded(12.)
            .bg(t.background)
            .border(border, t.border),
    )
    .children(|_| {});
    ui.column()
        .fill()
        .disabled(editing || modal)
        .px(10)
        .pb(10)
        .gap(0)
        .children(|ui| {
            dismiss = chrome::title(ui, &nav, history, busy);
            let input = chrome::search(ui, &mut nav, history, layout);
            ui.row().w_fill().h(10).children(|_| {});
            if let Some(which) = nav.drawer {
                drawer(ui, history, &mut nav, which);
                return;
            }
            let Some(input) = input else {
                history.windows.focus_search = true;
                ui.request_repaint();
                return;
            };
            if escape || std::mem::take(&mut history.windows.focus_search) || direction.is_some() {
                ui.focus(&input);
            }
            let query = history.search.trim().to_lowercase();
            let mut results = index.lock().unwrap_or_else(|e| e.into_inner()).search(
                &history.entries,
                history.filter,
                &query,
                now,
                history.options.auto_ocr,
            );
            if let Some(tag) = &nav.tag {
                let clear = ui
                    .row()
                    .h(24)
                    .items_center()
                    .w_fill()
                    .gap(6)
                    .children(|ui| {
                        ui.icon(IconName::Tag).size(12);
                        ui.text(tag).w_fill().truncate().text_size(12);
                        icon(ui, "取消", IconName::Close, false)
                    });
                if clear {
                    nav.tag = None;
                    nav.reset_rows();
                } else {
                    results.rows.retain(|&i| {
                        history.entries[i]
                            .labels()
                            .any(|(label, _)| label == tag.as_str())
                    });
                }
            }
            let filter_changed = nav.pages.filter_changed(history.filter, nav.tag.as_deref());
            let reset_offset = nav.pages.prepare(
                history.options.page_size,
                results.reset,
                !query.is_empty(),
                filter_changed,
            );
            let rows = &results.rows;
            let indexing = results.retry.is_some() && !rows.is_empty();
            if nav.indexing != indexing {
                nav.indexing = indexing;
                ui.request_repaint();
            }
            if let Some(delay) = results.retry {
                ui.request_repaint_after(delay);
            }
            if let Some(key) = nav
                .error
                .or(history.watch_failed().then_some("剪切板监听中断，正在重试"))
                .or(history.storage_error())
                .or(results.unavailable)
                .or(history.failed.then_some("操作失败"))
            {
                ui.text(tr(key))
                    .w_fill()
                    .truncate()
                    .text_size(12)
                    .text_color(t.danger);
            }
            if results.reset || filter_changed {
                nav.reset_rows();
            }
            visible.extend(rows.iter().map(|&i| history.entries[i].id));
            if nav.multiple {
                nav.marked.retain(|id| visible.contains(id));
                ui.row()
                    .w_fill()
                    .h(26)
                    .items_center()
                    .gap(6)
                    .children(|ui| {
                        ui.text(format!(
                            "{} · {}",
                            tr(if history.options.merged {
                                "合并输出"
                            } else {
                                "连续输出"
                            }),
                            nav.marked.len()
                        ))
                        .text_size(12)
                        .w_fill()
                        .truncate();
                        if ui
                            .button(tr("输出"))
                            .icon(IconName::Send)
                            .small()
                            .primary()
                            .disabled(nav.marked.is_empty())
                            .clicked()
                        {
                            action = Some(Action::OutputMarked);
                        }
                        if icon(ui, "取消", IconName::Close, false) {
                            nav.marked.clear();
                            nav.multiple = false;
                        }
                    });
            }

            let mut selected = nav
                .selected
                .and_then(|id| visible.iter().position(|v| *v == id));
            if let Some(key) = direction {
                selected = move_to(key, selected, rows.len());
                nav.selected = selected.map(|row| visible[row]);
                nav.reveal = 1;
                nav.clear_preview();
            }
            if !editing
                && !composing
                && !busy
                && !escape
                && let Some(&i) = rows.get(selected.unwrap_or(0))
            {
                if input.submitted() {
                    action = Some(if nav.multiple {
                        Action::OutputMarked
                    } else {
                        Action::Output(i, None)
                    });
                } else if ui.key_pressed(Key::F2) {
                    action = Some(Action::Tag(i));
                }
            }
            if rows.is_empty() {
                let list_top = if layout.joined { 90. } else { 126. };
                let offset = ((height - list_top - 10.) * 0.2).max(0.);
                ui.row().fill().pb(offset).center().gap(8).children(|ui| {
                    if history.watch_failed() {
                        ui.spinner();
                        return;
                    }
                    if results.retry.is_some() {
                        ui.spinner();
                    }
                    let label = if results.retry.is_some() {
                        "正在识别图片文字…"
                    } else if history.entries.is_empty() {
                        "暂无历史"
                    } else {
                        "无匹配结果"
                    };
                    ui.text(tr(label)).text_size(13).muted().truncate();
                });
                if !busy {
                    chrome::counter(ui, &mut nav, 0, None);
                }
                return;
            }
            let reveal = if nav.reveal > 0 {
                Some(selected.unwrap_or(0))
            } else if resized {
                nav.anchor
                    .and_then(|id| visible.iter().position(|v| *v == id))
            } else {
                None
            };
            if let Some(row) = reveal {
                nav.pages.include(row);
            }
            let loaded = rows.len().min(nav.pages.count);
            let rows = &rows[..loaded];
            let mut artwork = Vec::new();
            let mut first = None;
            let mut over_tags = None;
            let mut render_card = |ui: &mut Ui<'_>, row: usize| {
                let i = rows[row];
                let item = &history.entries[i];
                let (choice, r, part, tag_hot) =
                    cards::card(ui, &nav, item, i, rack, layout.card, now);
                if let Some(choice) = choice {
                    action = Some(choice);
                }
                let rect = r.rect();
                let top = if layout.joined { 90. } else { 126. };
                // The virtual list only visits nearby rows. The multi-column
                // scroll view also builds cards for every previously loaded page.
                if item.format == CF_HDROP
                    && (layout.columns == 1
                        || (rect.h > 0. && rect.bottom() > top - 94. && rect.y < height + 94.))
                {
                    artwork.push(i);
                }
                if rect.bottom() > top && rect.y < height - 10. {
                    first = Some(first.map_or(row, |f: usize| f.min(row)));
                }
                let y = rect.y + rect.h / 2.;
                if r.hovered() || part.is_some() {
                    preview_part = part;
                    hovered = Some(item.id);
                    anchor = Some(y);
                }
                if tag_hot {
                    over_tags = Some(item.id);
                }
                if nav.preview == Some(item.id) {
                    preview_anchor = Some(y);
                }
                if layout.columns > 1 && reveal == Some(row) && reset_offset.is_none() {
                    ui.scroll_into_view(&r);
                }
            };
            let area = if layout.columns == 1 {
                let list = ui
                    .list(rows.len())
                    .estimated_row_height(94.)
                    .fill()
                    .scrollbar(cpui::Scrollbar::Auto)
                    .row_key(|row| visible[row])
                    .show(&mut render_card);
                if let Some(row) = reveal
                    && reset_offset.is_none()
                {
                    ui.scroll_to_row(&list, row);
                }
                list
            } else {
                let (_, area) = ui
                    .scroll()
                    .fill()
                    .scrollbar(cpui::Scrollbar::Auto)
                    .children_with_response(|ui| {
                        ui.row().w_fill().gap(6).items_start().children(|ui| {
                            for col in 0..layout.columns {
                                ui.column().w(layout.card).gap(0).children(|ui| {
                                    for row in (col..rows.len()).step_by(layout.columns) {
                                        ui.key(("clip-card", visible[row]), |ui| {
                                            render_card(ui, row)
                                        });
                                    }
                                });
                            }
                        });
                    });
                area
            };
            source::file_artwork(ui, &mut history.entries, &artwork);
            if let Some(y) = reset_offset {
                ui.set_scroll_offset(&area, y);
                nav.pages.offset = y;
            } else if let Some(metrics) = ui.scroll_metrics(&area) {
                nav.pages.offset = metrics.offset;
                if loaded < visible.len() && metrics.max_offset() - metrics.offset < 160. {
                    nav.pages.include(loaded);
                    ui.request_repaint();
                }
            }
            if let Some(row) = first {
                nav.anchor = Some(visible[row]);
            }
            if nav.over != hovered || nav.over_tags != over_tags {
                nav.over = hovered;
                nav.over_tags = over_tags;
                ui.request_repaint();
            }
            if moved && direction.is_none() && nav.selected != hovered {
                nav.selected = hovered;
                ui.request_repaint();
            }
            if nav.reveal > 0 {
                nav.reveal -= 1;
                if nav.reveal > 0 {
                    ui.request_repaint();
                }
            }
            if !busy {
                chrome::counter(ui, &mut nav, visible.len(), selected);
            }
        });
    if editing {
        let (w, h) = ui.window_size();
        let dim = Color::hex(0).alpha(if ui.theme().is_dark() { 0.45 } else { 0.20 });
        ui.container(
            cpui::Style::row()
                .absolute()
                .left(0.)
                .top(0.)
                .size(w, h)
                .bg(dim)
                .rounded(12),
        )
        .children(|_| {});
    }
    categories::draw(ui, history, &mut nav);
    if let Some(choice) = action
        && !modal
        && !editing
        && !dismiss
        && !busy
    {
        let activation = matches!(choice, Action::Activate(_, _));
        if !activation {
            nav.clear_preview();
        }
        history.failed = false;
        nav.error = None;
        let mut parts = Vec::new();
        let mut first = None;
        match choice {
            Action::Copy(i) => {
                if history.copy(ui, i, None).is_ok() {
                    nav.selected = Some(history.entries[i].id);
                    nav.copied = Some((history.entries[i].id, now + Duration::from_millis(300)));
                } else {
                    history.failed = true;
                }
            }
            Action::Toggle(i) | Action::Activate(i, _)
                if !activation || ui.input().command || ui.input().shift || nav.multiple =>
            {
                nav.mark(history.entries[i].id, ui.input().shift, &visible);
            }
            Action::Activate(i, color) | Action::Output(i, color) => {
                let item = &history.entries[i];
                nav.selected = Some(item.id);
                if !activation
                    || !history.options.double_click
                    || is_double(&mut nav, ui, item.id, color.clone(), now)
                {
                    parts.push(color.map_or_else(
                        || output::Part::entry(item),
                        |line| output::Part::text(&line),
                    ));
                    first = Some(item.id);
                } else {
                    preview_anchor = anchor;
                }
            }
            Action::OutputMarked => {
                first = nav.marked.first().copied();
                for id in &nav.marked {
                    if let Some(item) = history.entries.iter().find(|item| item.id == *id) {
                        parts.push(output::Part::entry(item));
                    } else {
                        parts.clear();
                        break;
                    }
                }
            }
            Action::Favorite(i) => history.entries[i].favorite = !history.entries[i].favorite,
            Action::FilterTag(name) => {
                nav.tag = Some(name);
                nav.reset_rows();
            }
            Action::Tag(i) => {
                let item = &history.entries[i];
                nav.selected = Some(item.id);
                nav.reveal = 2;
                history
                    .windows
                    .begin(ui, &history.entries, &history.catalog.names, i);
            }
            Action::Top(i) => {
                let item = &mut history.entries[i];
                item.pinned = !item.pinned;
                nav.selected = Some(item.id);
                nav.reveal = 1;
            }
            Action::Pin(i) => {
                history.pin = history.entries[i].content();
                history.failed = history.pin.is_none();
            }
            Action::Hang(i) => {
                history.failed = !history.entries[i]
                    .content()
                    .as_ref()
                    .is_some_and(super::super::rack::hang);
                dismiss |= !history.failed;
            }
            Action::Remove(i) => history.remove(i),
            Action::Toggle(_) => unreachable!(),
        }
        if !parts.is_empty() {
            nav.clear_preview();
            if let Some(target) = nav
                .target
                .filter(|t| Some(*t) == delivery::Target::from_history(history))
            {
                match output::Job::start(owner, target, parts, history.options.merged) {
                    Ok(started) => {
                        nav.copied = first.map(|id| (id, now + Duration::from_millis(300)));
                        job = Some(started);
                    }
                    Err(_) => nav.error = Some("输出已中止，请检查目标窗口"),
                }
            } else {
                nav.error = Some("没有可用的粘贴目标");
            }
        }
        ui.request_repaint();
    }
    // Inertial list scrolling changes row positions even when CPUI receives
    // no new wheel event. Do not remake a large popup at every animation tick.
    if ui.input().scroll != 0. {
        nav.scroll_until = Some(now + Duration::from_millis(170));
    }
    if let Some(until) = nav.scroll_until {
        if now >= until {
            nav.scroll_until = None;
        } else {
            ui.request_repaint_after(until - now);
        }
    }
    let show = if dismiss
        || busy
        || job.is_some()
        || nav.drawer.is_some()
        || history.windows.editing()
        || ui.input().down
        || nav.scroll_until.is_some()
    {
        None
    } else {
        let which = nav.preview_id(hovered, history.options.hover && !nav.multiple);
        which
            .and_then(|id| history.entries.iter().find(|item| item.id == id))
            .zip(preview_anchor.or(anchor))
    };
    history.windows.preview.update(
        ui,
        owner,
        show,
        preview_part.filter(|_| nav.preview.is_none()),
    );
    if dismiss {
        close(history, ui);
    } else {
        ui.local_mut(
            "clipboard-output",
            Option::<output::Job>::default,
            |state| *state = job,
        );
        ui.local_mut("clipboard-nav", Navigation::default, |state| *state = nav);
    }
}

fn is_double(
    nav: &mut Navigation,
    ui: &Ui<'_>,
    id: u32,
    color: Option<String>,
    at: Instant,
) -> bool {
    let Some(pos) = ui.pointer() else {
        return false;
    };
    #[cfg(unix)]
    return nav.click(
        Click { id, color, pos, at },
        double_click_interval(),
        4.,
        4.,
    );
    #[cfg(windows)]
    let scale = ui.scale_factor();
    #[cfg(windows)]
    unsafe {
        nav.click(
            Click { id, color, pos, at },
            Duration::from_millis(GetDoubleClickTime().max(1).into()),
            GetSystemMetrics(SM_CXDOUBLECLK).max(1) as f32 / scale,
            GetSystemMetrics(SM_CYDOUBLECLK).max(1) as f32 / scale,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_and_multiselect_do_not_paste_into_an_unidentified_window() {
        #[derive(Default)]
        struct Test(History, Navigation);
        impl cpui::App for Test {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.ui(ui);
                self.1 = ui.local("clipboard-nav", Navigation::default);
            }
        }
        let mut test = Test::default();
        test.0.options.double_click = true;
        test.0.options.hover = false;
        test.0
            .add(Item::from_content(1, &Content::Text("Example".into())));
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut out = cpui::Offscreen::new(360., 520., 1.).unwrap();
        ctx.frame(&mut out, &mut test);
        let mut click = |test: &mut Test, x, y| {
            ctx.input.pointer = Some((x, y));
            ctx.input.pressed = true;
            ctx.input.released = true;
            ctx.frame(&mut out, test);
            ctx.frame(&mut out, test);
        };
        click(&mut test, 66., 166.);
        assert_eq!(test.1.preview, Some(1));
        assert_eq!(test.1.error, None);
        test.0.options.double_click = false;
        click(&mut test, 66., 166.);
        assert_eq!(test.1.error, Some("没有可用的粘贴目标"));
        assert_eq!(test.1.preview, None);
        click(&mut test, 327., 493.);
        click(&mut test, 35., 141.);
        assert!(test.1.multiple);
        click(&mut test, 66., 191.);
        assert_eq!(test.1.marked, [1]);
        assert_eq!(test.1.error, None);
    }

    struct Panel(History, Option<u32>);
    impl cpui::App for Panel {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.0.windows.editing() {
                self.0.editor_ui(ui);
            } else {
                self.0.ui(ui);
                self.1 = ui.local("clipboard-nav", Navigation::default).selected;
            }
        }
    }

    #[test]
    fn paging_restores_the_loaded_range_and_scroll_after_search() {
        let mut pages = Pages::default();
        assert_eq!(pages.prepare(10, false, false, false), Some(0.));
        pages.include(10);
        assert_eq!(pages.count, 20);
        pages.offset = 351.;
        assert_eq!(pages.prepare(10, true, true, false), Some(0.));
        assert_eq!(pages.count, 10);
        pages.offset = 20.;
        assert_eq!(pages.prepare(10, true, true, false), Some(0.));
        assert_eq!(pages.prepare(10, true, false, false), Some(351.));
        assert_eq!(pages.count, 20);
        pages.prepare(-1, false, false, false);
        assert_eq!(pages.count, MAX_ITEMS);
    }

    #[test]
    fn changing_categories_or_tags_discards_old_page_anchors() {
        let mut pages = Pages::default();
        pages.prepare(10, false, false, false);
        pages.include(49);
        pages.offset = 1080.;
        pages.prepare(10, true, true, false);
        let changed = pages.filter_changed(Filter::Files, None);
        assert!(changed);
        assert_eq!(pages.prepare(10, false, true, changed), Some(0.));
        assert!(!pages.filter_changed(Filter::Files, None));
        assert_eq!(pages.prepare(10, true, false, false), Some(0.));
        assert_eq!(pages.count, 10);
        pages.include(59);
        let changed = pages.filter_changed(Filter::Files, Some("Work"));
        assert_eq!(pages.prepare(10, false, false, changed), Some(0.));
        assert_eq!(pages.count, 10);
        assert!(!pages.filter_changed(Filter::Files, Some("Work")));
        assert!(pages.filter_changed(Filter::Files, None));
    }

    #[test]
    fn multi_column_navigation_reaches_the_last_filtered_page() {
        let mut panel = Panel(History::default(), None);
        panel.0.options.page_size = 10;
        for id in 0..70 {
            let text = if id % 2 == 0 { "visible" } else { "other" };
            panel.0.add(Item::from_content(
                id,
                &Content::Text(format!("{text} {id}")),
            ));
        }
        panel.0.search = "visible".into();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut out = cpui::Offscreen::new(940., 410., 1.).unwrap();
        ctx.frame(&mut out, &mut panel);
        ctx.input.push_key(Key::End);
        ctx.frame(&mut out, &mut panel);
        ctx.frame(&mut out, &mut panel);
        assert_eq!(panel.1, Some(0));
        ctx.input.push_key(Key::PageUp);
        ctx.frame(&mut out, &mut panel);
        assert_eq!(panel.1, Some(10));
    }

    #[test]
    fn keyboard_scroll_and_tag_edit_follow_the_filtered_row_in_narrow_windows() {
        let mut panel = Panel(History::default(), None);
        for id in 0..MAX_ITEMS as u32 {
            panel
                .0
                .add(Item::from_content(id, &Content::Text(format!("row {id}"))));
        }
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut out = cpui::Offscreen::new(330., 410., 1.).unwrap();
        ctx.frame(&mut out, &mut panel);
        let first = out.snapshot().pixels.to_vec();
        ctx.input.push_key(Key::End);
        ctx.frame(&mut out, &mut panel);
        ctx.frame(&mut out, &mut panel);
        assert_eq!(panel.1, Some(0));
        assert_ne!(&first[330 * 180..], &out.snapshot().pixels[330 * 180..]);
        ctx.input.push_key(Key::PageUp);
        ctx.frame(&mut out, &mut panel);
        assert_eq!(panel.1, Some(5));
        ctx.input.push_key(Key::F2);
        ctx.frame(&mut out, &mut panel);
        ctx.frame(&mut out, &mut panel);
        ctx.input.text = "Study".into();
        ctx.frame(&mut out, &mut panel);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut out, &mut panel);
        assert!(
            panel
                .0
                .entries
                .iter()
                .any(|entry| entry.id == 5 && entry.matches("study"))
        );
        panel.0.search = "study".into();
        ctx.frame(&mut out, &mut panel);
        ctx.input.push_key(Key::Home);
        ctx.frame(&mut out, &mut panel);
        assert_eq!(panel.1, Some(5));
        let weak = panel.0.index.clone().unwrap();
        assert!(weak.upgrade().is_some());
        drop(ctx);
        assert!(weak.upgrade().is_none());
        panel.0.poll();
        assert!(panel.0.search.is_empty());
    }
    #[test]
    fn external_close_clears_search_and_filters_without_dropping_history() {
        let mut history = History::default();
        history.options.auto_ocr = true;
        history.add(Item::from_content(1, &Content::Text("sample".into())));
        history.search = "old query".into();
        history.filter = Filter::Images;
        history.close_panel();
        assert!(history.search.is_empty());
        assert_eq!(history.filter, Filter::All);
        assert_eq!(history.entries.len(), 1);
    }

    #[test]
    fn pinned_rows_are_first_and_history_stays_bounded() {
        let mut history = History::default();
        for id in 0..=MAX_ITEMS as u32 {
            let mut item = Item::from_content(id, &Content::Text(format!("row {id}")));
            item.pinned = id == 0;
            history.add(item);
        }
        assert_eq!(history.entries.len(), MAX_ITEMS);
        let mut index = ocr::Index::default();
        let visible = index.search(&history.entries, Filter::All, "row", Instant::now(), false);
        assert_eq!(history.entries[visible.rows[0]].id, 0);
        assert_eq!(history.entries[visible.rows[1]].id, MAX_ITEMS as u32);
    }

    #[test]
    fn double_click_needs_same_card_part_time_and_position() {
        let mut nav = Navigation::default();
        let now = Instant::now();
        let click = |id, color: &str, x, ms| Click {
            id,
            color: Some(color.into()),
            at: now + Duration::from_millis(ms),
            pos: (x, 2.),
        };
        let test = |nav: &mut Navigation, c| nav.click(c, Duration::from_millis(450), 4., 4.);
        assert!(!test(&mut nav, click(1, "rgb", 4., 0)));
        assert_eq!(nav.preview_id(None, false), Some(1));
        assert_eq!(nav.preview_id(Some(2), true), Some(1));
        assert!(!test(&mut nav, click(1, "rgb", 4., 500)));
        assert_eq!(nav.preview_id(Some(1), true), None);
        assert_eq!(nav.preview_id(Some(2), true), Some(2));
        assert!(!test(&mut nav, click(2, "rgb", 4., 510)));
        assert!(!test(&mut nav, click(2, "hex", 4., 520)));
        assert!(!test(&mut nav, click(2, "hex", 24., 530)));
        assert!(test(&mut nav, click(2, "hex", 25., 550)));
        assert_eq!(nav.preview_id(None, true), None);
    }
    #[test]
    fn range_preserves_selection_order_and_never_uses_hidden_rows() {
        let mut nav = Navigation::default();
        let rows = [8, 1, 7, 5, 4];
        nav.mark(1, false, &rows);
        nav.mark(5, true, &rows);
        assert_eq!(nav.marked, [1, 7, 5]);
        nav.mark(8, true, &rows);
        assert_eq!(nav.marked, [1, 7, 5, 8]);
        nav.mark(1, false, &rows);
        assert_eq!(nav.marked, [7, 5, 8]);
        nav.reset_rows();
        assert!(nav.marked.is_empty());
    }
}
