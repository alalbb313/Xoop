//! Clipboard child windows have a single owner. Editing transfers focus for
//! IME input, whereas a preview must never interrupt search or paste.
use super::{tags::Editor, *};
use crate::desktop::studio::win;
use cpui::{AppControl, Options, Rect};

#[derive(Default)]
pub(in crate::desktop::history) struct Windows {
    editor: Option<Editor>,
    opened: bool,
    blur_until: Option<Instant>,
    return_focus: bool,
    pub(super) focus_search: bool,
    pub(super) preview: preview::Flyout,
}

fn options(owner: cpui::Window, title: &str, bounds: Rect) -> Options {
    Options::new(format!("Xoop · {}", tr(title)))
        .parent(owner)
        .position(bounds.x, bounds.y)
        .size(bounds.w, bounds.h)
        .min_size(1., 1.)
        .always_on_top(true)
        .decorations(false)
        .resizable(false)
        .transparent(true)
        .skip_taskbar(true)
}

pub(super) fn place(ui: &mut Ui<'_>, r: Rect) {
    if ui
        .window_position()
        .is_none_or(|(x, y)| (x - r.x).abs() >= 1. || (y - r.y).abs() >= 1.)
    {
        ui.set_window_position(r.x, r.y);
    }
    let (w, h) = ui.window_size();
    if (w - r.w).abs() >= 1. || (h - r.h).abs() >= 1. {
        ui.set_window_size(r.w, r.h);
    }
}

impl Windows {
    pub(super) fn begin(
        &mut self,
        ui: &mut Ui<'_>,
        entries: &VecDeque<Item>,
        categories: &[String],
        index: usize,
    ) {
        self.editor = Some(Editor::new(ui, entries, categories, index));
        self.opened = false;
        self.preview = Default::default();
        self.return_focus = false;
        self.focus_search = false;
        ui.waker().wake();
    }
    pub(super) fn editing(&self) -> bool {
        self.editor.is_some()
    }
    pub(super) fn protect_focus(&self, now: Instant) -> bool {
        self.editing() || self.blur_until.is_some_and(|until| now < until)
    }
    fn finish(&mut self, restore: bool) -> Option<Editor> {
        self.blur_until = Some(Instant::now() + Duration::from_millis(300));
        self.return_focus = restore;
        self.focus_search = restore;
        self.opened = false;
        self.editor.take()
    }
    pub(super) fn cancel(&mut self, ui: &mut Ui<'_>) {
        self.finish(false);
        ui.waker().wake();
    }
}

impl History {
    pub(in crate::desktop) fn sync_windows(&mut self, app: &mut AppControl<'_>) {
        let tags = win("history-tags");
        let owner = if let Some(bubble) = &self.envelope {
            bubble.popup.window()
        } else {
            win("history")
        };
        let w = &mut self.windows;
        if !app.windows().contains(&owner) {
            *w = Windows::default();
        }
        let visible = app.windows().contains(&tags);
        if w.editor.as_ref().is_some_and(|e| {
            !self.entries.iter().any(|item| e.matches(item))
                && !self
                    .envelope
                    .as_ref()
                    .is_some_and(|env| env.shots.iter().any(|item| e.matches(item)))
        }) || (w.opened && !visible)
        {
            w.finish(false);
        }
        if let Some(editor) = &w.editor {
            if !visible {
                app.open_window(
                    tags,
                    options(owner, "分类与标签", editor.bounds()).focused(true),
                );
            }
            w.opened = true;
        } else if visible {
            app.close_window(tags);
        }
        if std::mem::take(&mut w.return_focus) && app.windows().contains(&owner) {
            app.focus_window(owner);
        }
        let recent = win("recent");
        if !app.windows().contains(&recent) {
            self.recent_preview = Default::default();
        }
        for (parent, id, title, bounds) in [
            (
                owner,
                win("history-preview"),
                self.envelope.as_ref().map_or("剪切板", |e| e.popup.title()),
                w.preview.bounds(),
            ),
            (
                recent,
                win("recent-preview"),
                "截图历史",
                self.recent_preview.bounds(),
            ),
        ] {
            let visible = app.windows().contains(&id);
            if let Some(bounds) = bounds {
                if !visible {
                    app.open_window(
                        id,
                        options(parent, title, bounds)
                            .focused(false)
                            .click_through(true),
                    );
                }
            } else if visible {
                app.close_window(id);
            }
        }
    }

    pub(in crate::desktop) fn capture_preview(
        &mut self,
        ui: &mut Ui<'_>,
        item: Option<(&Bitmap, f32)>,
    ) {
        self.recent_preview.capture(ui, item);
    }

    pub(in crate::desktop) fn popup_ui(&mut self, ui: &mut Ui<'_>) -> bool {
        if ui.window() == win("history-tags") {
            self.editor_ui(ui);
        } else if ui.window() == win("history-preview") {
            self.windows.preview.ui(ui);
        } else if ui.window() == win("recent-preview") {
            self.recent_preview.ui(ui);
        } else {
            return false;
        }
        true
    }

    pub(super) fn editor_ui(&mut self, ui: &mut Ui<'_>) {
        let Some(editor) = &mut self.windows.editor else {
            return;
        };
        let mut theme = ui.theme().with_accent(GREEN);
        theme.accent_foreground = Color::hex(0xffffff);
        let Some(save) = ui.with_theme(theme, |ui| editor.render(ui)) else {
            return;
        };
        let Some(editor) = self.windows.finish(ui.window_focused()) else {
            return;
        };
        if save {
            if let Some(entry) = self.entries.iter_mut().find(|item| editor.matches(item)) {
                entry.tag = editor.encode();
                self.apply_categories();
                self.trim();
                self.storage
                    .observe(&self.entries, &self.catalog, self.options);
            } else if let Some(env) = &mut self.envelope
                && let Some(shot) = env.shots.iter_mut().find(|item| editor.matches(item))
            {
                shot.tag = editor.encode();
            }
        }
        ui.waker().wake();
    }
}
