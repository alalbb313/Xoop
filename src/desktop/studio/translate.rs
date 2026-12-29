//! Alt+C and OCR share an explicit provider selection. Default to local only.
mod credentials;
mod dictionary;
mod engine;
mod history_card;
mod http;
mod language;
mod messages;
mod online;
mod picker;
mod services;
mod sessions;
use language::initial;
pub(super) mod inline;
mod packs;
pub(super) mod target;
use super::*;
use cpui::IconName;
const HISTORY_WIDTH: f32 = 180.;
const CARD_GAP: f32 = 10.;
use packs::{LANGUAGES, Route};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

// Indices are local to the current catalog. Save only language codes,
// never input text, translated text, or the user's translation history.
pub(in crate::desktop) mod preference_codes {
    use super::LANGUAGES;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    type Pair = Option<(usize, usize)>;

    pub fn serialize<S: Serializer>(pair: &Pair, serializer: S) -> Result<S::Ok, S::Error> {
        pair.and_then(|(from, to)| {
            Some((
                LANGUAGES.get(from)?.code.as_str(),
                LANGUAGES.get(to)?.code.as_str(),
            ))
        })
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Pair, D::Error> {
        let pair = Option::<(String, String)>::deserialize(deserializer)?;
        Ok(pair.and_then(|(from, to)| {
            let source = LANGUAGES.iter().position(|lang| lang.code == from)?;
            let target = LANGUAGES.iter().position(|lang| lang.code == to)?;
            (source != target).then_some((source, target))
        }))
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Entry {
    previous: Vec<(String, String)>,
    stamp: history_card::Stamp,
    route: Route,
    source: String,
    translated: String,
}
type Translation = (String, bool);
struct Job {
    stop: Arc<AtomicBool>,
    recv: Receiver<Result<Translation>>,
    install: bool,
}
impl Job {
    fn launch(
        provider: u8,
        route: Route,
        text: String,
        install: bool,
        wake: cpui::Waker,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let (send, recv) = mpsc::channel();
        thread::Builder::new()
            .name("Xoop translation".into())
            .spawn(move || {
                let result = services::run(provider, route, &text, install, &cancel);
                if send.send(result).is_ok() {
                    wake.wake();
                }
            })?;
        Ok(Self {
            stop,
            recv,
            install,
        })
    }

    fn result(&self) -> Option<Result<Translation>> {
        match self.recv.try_recv() {
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("translator stopped")))
            }
            Ok(result) => Some(result),
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Panel {
    searches: [String; 2],
    languages_open: bool,
    language_labels: picker::LabelWidth,
    provider: u8,
    provider_changed: bool,
    account: Option<credentials::Editor>,
    dict_enabled: bool,
    lookup: Option<dictionary::Lookup>,
    background: Vec<(u8, Job, Entry)>,
    bubbles: std::collections::VecDeque<services::Bubble>,
    // Keep an explicit choice separate from the inferred first-open route
    // and from the pair shown while browsing translation history.
    preferred: Option<Route>,
    preference_changed: bool,
    current: Option<Entry>,
    draft_id: u64,
    manual_source: bool,
    missing: u64,
    job: Option<Job>,
    history: Vec<Entry>,
    sessions: sessions::Sessions,
    session: Option<usize>,
    outgoing: Option<Entry>,
    restore: Option<Entry>,
    sidebar: bool,
    drawer: history_card::Drawer,
    pinned: bool,
    left: bool,
    activated: bool,
    focused: bool,
    error: Option<&'static str>,
    recognition_error: Option<String>,
    copied: Option<(usize, Instant)>,
    message_hover: Option<usize>,
    opened: Option<Instant>,
    closing: Option<Instant>,
    notice: Option<(Instant, &'static str)>,
}

// One byte is the repair sentinel. Its download size is still unknown.
fn download_label(missing: u64) -> String {
    let label = tr("下载语言包");
    if missing > 1 {
        format!("{label} · {} MB", missing.div_ceil(1_000_000))
    } else {
        label.to_owned()
    }
}

fn icon(ui: &mut Ui<'_>, label: &str, name: IconName, active: bool) -> bool {
    let b = ui
        .button(tr(label))
        .icon(name)
        .icon_only()
        .small()
        .tooltip(tr(label));
    if active {
        b.primary().clicked()
    } else {
        b.ghost().clicked()
    }
}

impl Panel {
    pub(super) fn preference(&self) -> Option<(usize, usize)> {
        self.preferred.map(|Route(from, to)| (from, to))
    }

    pub(super) fn recognition_options(&self) -> capture::OcrOptions {
        self.source_options(capture::OcrOptions::default())
    }

    fn source_options(&self, options: capture::OcrOptions) -> capture::OcrOptions {
        // The source is independent of the UI language and the selected
        // target. Tesseract already includes English alongside each locale.
        if (options.preference == 4 || (cfg!(unix) && matches!(options.preference, 0 | 1)))
            && let Some(Route(from, _)) = self.preferred
            && let Some(lang) = LANGUAGES.get(from)
        {
            return capture::OcrOptions {
                locale: lang.code.as_str(),
                ..options
            };
        }
        options
    }

    pub(super) fn apply_preference(&mut self, saved: Option<(usize, usize)>) {
        // The app supplies its last saved options before polling UI changes.
        // Do not lose a selection made by the preceding frame.
        if !self.preference_changed && saved != self.preference() {
            self.preferred = saved.map(|(from, to)| Route(from, to));
            self.sync_draft_route();
        }
    }

    pub(super) fn take_preference(&mut self) -> Option<(usize, usize)> {
        if std::mem::take(&mut self.preference_changed) {
            self.preference()
        } else {
            None
        }
    }

    pub(super) fn remember_inline(&mut self, pair: (usize, usize)) {
        self.remember(Route(pair.0, pair.1));
        self.sync_draft_route();
    }

    // A pinned panel can stay open while a screenshot changes the shared
    // target or settings are reset. Update the editable draft only. Jobs
    // already submitted and history cards retain their original routes.
    fn sync_draft_route(&mut self) {
        let Some(draft) = self.current.as_mut() else {
            return;
        };
        let route = self.preferred.unwrap_or_else(|| initial(&draft.source));
        if draft.route != route {
            draft.route = route;
            self.missing = services::missing(self.provider, route, &draft.source);
            self.error = None;
        }
    }
    fn remember(&mut self, route: Route) {
        if self.preferred != Some(route) {
            self.preferred = Some(route);
            self.preference_changed = true;
        }
    }

    pub(super) fn recognition_failed(&mut self, message: String) {
        self.recognition_error = Some(message);
    }

    pub fn close(&mut self) {
        self.searches = Default::default();
        self.languages_open = false;
        self.finish_bubbles();
        self.background.clear();
        self.lookup = None;
        self.account = None;
        self.sidebar = false;
        self.drawer = Default::default();
        self.left = false;
        self.activated = false;
        self.opened = None;
        self.closing = None;
        self.message_hover = None;
        self.session = None;
        self.outgoing = None;
        self.restore = None;
        self.notice = None;
        self.recognition_error = None;
        if self.current.is_some() {
            self.job = None;
            self.current = None;
            self.error = None;
            self.focused = false;
            self.copied = None;
        }
    }
    fn set(&mut self, route: Route, text: &str) {
        self.finish_bubbles();
        self.draft_id = self.draft_id.wrapping_add(1);
        self.manual_source = false;
        self.background.clear();
        self.lookup = None;
        self.job = None;
        self.outgoing = None;
        self.restore = None;
        self.session = None;
        self.copied = None;
        self.message_hover = None;
        self.edit(route, text);
    }

    fn edit(&mut self, route: Route, text: &str) {
        if !text.trim().is_empty() {
            self.recognition_error = None;
        }
        self.error = None;
        self.missing = services::missing(self.provider, route, text);
        self.current = Some(Entry {
            previous: Vec::new(),
            stamp: history_card::Stamp::now(),
            route,
            source: text.to_string(),
            translated: String::new(),
        });
    }

    fn active(&self) -> Option<&Entry> {
        self.session
            .and_then(|i| self.history.get(i))
            .filter(|e| !e.source.is_empty())
    }

    fn start(&mut self, ui: &mut Ui<'_>, text: &mut String) {
        let entry = self.current.as_ref().unwrap().clone();
        if entry.source.trim().is_empty()
            || entry.source.chars().count() > 5000
            || self.job.is_some()
        {
            return;
        }
        if self.bubbles.len() >= 30 {
            return;
        }
        if online::missing_credentials(self.provider) {
            self.error = Some("请先配置翻译服务");
            let mut editor = credentials::Editor::new(self.provider);
            editor.prompt();
            self.account = Some(editor);
            self.focused = false;
            ui.request_repaint();
            return;
        }
        self.job = Job::launch(
            self.provider,
            entry.route,
            entry.source.clone(),
            self.missing > 0,
            ui.waker(),
        )
        .ok();
        if self.job.is_none() {
            self.error = Some("翻译失败");
            return;
        }
        // Keep the submitted request separate from the next editable draft.
        // Language changes and typing cannot redirect a pending result.
        text.clear();
        self.edit(entry.route, text);
        self.schedule_bubble(&entry);
        self.outgoing = Some(entry);
        ui.request_repaint();
    }

    fn commit(&mut self, mut entry: Entry) {
        self.lookup = None;
        if let Some(i) = self.session.take().filter(|&i| i < self.history.len()) {
            let previous = self.history.remove(i);
            entry.previous = previous.previous;
            if !previous.source.is_empty() {
                entry.previous.push((previous.source, previous.translated));
            }
        }
        // Retain Xoop's bounded history. Repeated stand-alone
        // captures fold into one card, but never discard an ongoing session.
        if entry.previous.is_empty() {
            self.history.retain(|old| {
                !old.previous.is_empty()
                    || old.route != entry.route
                    || old.source != entry.source
                    || old.translated != entry.translated
            });
        }
        if entry.previous.len() >= 30 {
            entry.previous.remove(0);
        }
        entry.stamp = history_card::Stamp::now();
        self.history.insert(0, entry);
        self.history.truncate(30);
        self.sessions.changed(&self.history);
        self.session = Some(0);
        self.copied = None;
        self.message_hover = None;
    }

    fn poll(&mut self) {
        self.poll_background();
        let Some(job) = self.job.as_ref() else {
            return;
        };
        let Some(result) = job.result() else {
            return;
        };
        let install = job.install;
        let token = job.stop.clone();
        self.job = None;
        let Some(draft) = self.current.as_ref() else {
            self.outgoing = None;
            self.remove_bubble(&token);
            return;
        };
        self.missing = services::missing(self.provider, draft.route, &draft.source);
        let mut entry = self.outgoing.take().unwrap_or_else(|| draft.clone());
        match result {
            Ok((out, partial)) => {
                if partial {
                    self.notice = Some((Instant::now(), "部分内容未翻译"));
                }
                entry.translated = out;
                self.complete_bubble(&token, entry);
            }
            Err(error) => {
                let needs_package = self.provider == 0 && error.is::<engine::NeedsRepair>();
                self.error = if needs_package {
                    None
                } else if error.is::<engine::NeedsNode>() {
                    Some("Node.js ≥ 18")
                } else if install
                    && services::missing(self.provider, entry.route, &entry.source) != 0
                {
                    Some("下载失败")
                } else if self.provider != 0 {
                    Some("翻译服务不可用")
                } else {
                    Some("翻译失败")
                };
                if draft.source.is_empty() {
                    self.restore = Some(entry);
                    if needs_package {
                        self.missing = 1;
                    }
                }
                self.remove_bubble(&token);
            }
        }
    }

    fn restore_draft(&mut self, text: &mut String) {
        if let Some(entry) = self.restore.take()
            && text.is_empty()
        {
            let repair = self.missing == 1;
            *text = entry.source.clone();
            self.missing = services::missing(self.provider, entry.route, text);
            if repair {
                self.missing = self.missing.max(1);
            }
            self.current = Some(entry);
        }
    }

    fn title_button(ui: &mut Ui<'_>, label: &str, code: char, selected: bool) -> bool {
        use cpui::{Color, Rect};
        let response = ui.canvas(26., 26.).aria_label(tr(label)).paint(|p| {
            let hovered = p.response().hovered();
            let fg = if selected {
                p.rounded(Rect::new(0., 0., 26., 26.), 7., Color::hex(0x34c759));
                Color::hex(0xffffff)
            } else {
                if hovered {
                    p.rounded(Rect::new(0., 0., 26., 26.), 7., p.theme().muted);
                }
                p.theme().foreground.alpha(if hovered { 1. } else { 0.65 })
            };
            crate::desktop::board::toolbar::symbol(p, code, (13., 13.), 14., fg);
        });
        if response.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        ui.tooltip_with(&response, tr(label))
            .delay(Duration::from_secs(1));
        response.clicked()
    }

    fn title(&mut self, ui: &mut Ui<'_>, waiting: bool) {
        ui.row()
            .h(40)
            .w_fill()
            .items_center()
            .gap(6)
            .children(|ui| {
                ui.row()
                    .drag_window()
                    .h(40)
                    .w_fill()
                    .min_w(0)
                    .items_center()
                    .gap(6)
                    .children(|ui| {
                        crate::desktop::quick_title_icon(ui);
                        if let Some((_, message)) = self
                            .notice
                            .filter(|(t, _)| t.elapsed() < Duration::from_secs(2))
                        {
                            let color = match message {
                                "已保存" => cpui::Color::hex(0x34c759),
                                "在线服务会接收待译文字" | "自动选择会依次尝试在线服务。" => {
                                    ui.theme().muted_foreground
                                }
                                _ => ui.theme().danger,
                            };
                            ui.text(tr(message))
                                .text_color(color)
                                .text_size(12)
                                .truncate()
                                .w_fill();
                        } else {
                            ui.text(format!("Xoop {}", tr("快捷翻译")))
                                .text_size(12)
                                .truncate()
                                .w_fill();
                        }
                    });
                if !waiting
                    && icon(
                        ui,
                        "翻译服务设置",
                        IconName::Settings,
                        self.account.is_some(),
                    )
                {
                    self.account = if self.account.is_some() {
                        None
                    } else {
                        Some(credentials::Editor::new(self.provider))
                    };
                    self.focused = false;
                }
                if !waiting
                    && self.account.is_none()
                    && Self::title_button(
                        ui,
                        "翻译历史",
                        if self.sidebar { '\u{e650}' } else { '\u{e651}' },
                        false,
                    )
                {
                    self.sidebar = !self.sidebar;
                }
                if Self::title_button(
                    ui,
                    if self.pinned {
                        "取消置顶"
                    } else {
                        "置顶"
                    },
                    '\u{e612}',
                    self.pinned,
                ) {
                    // Both modes float above other windows. Pinning prevents
                    // dismissal when focus returns to the source application.
                    self.pinned = !self.pinned;
                }
                if Self::title_button(ui, "关闭", '\u{e624}', false) {
                    self.closing = Some(Instant::now());
                    ui.request_repaint();
                }
            });
    }

    fn opacity(&mut self, ui: &mut Ui<'_>) -> Option<f32> {
        // WinQuickTranslate uses two 8ms fade steps. Keep drawing during
        // close so focus loss cannot leave a stale or interactive frame.
        if let Some((when, _)) = self.notice {
            let time = Duration::from_secs(2).saturating_sub(when.elapsed());
            if time.is_zero() {
                self.notice = None;
            } else {
                ui.request_repaint_after(time);
            }
        }
        let opened = *self.opened.get_or_insert_with(Instant::now);
        self.activated |= ui.window_focused();
        let lost = self.activated && !ui.window_focused();
        let escape =
            !self.languages_open && ui.input().preedit.is_empty() && ui.key_pressed(Key::Escape);
        let dismiss = if escape && self.account.take().is_some() {
            false
        } else if escape && self.lookup.take().is_some() {
            false
        } else {
            escape
        };
        if (lost && !self.pinned && self.account.is_none()) || dismiss {
            self.closing.get_or_insert_with(Instant::now);
        }
        let elapsed = self.closing.unwrap_or(opened).elapsed();
        let duration = Duration::from_millis(16);
        if elapsed < duration {
            ui.request_repaint_after(Duration::from_millis(8));
            let amount = elapsed.as_secs_f32() / duration.as_secs_f32();
            Some(if self.closing.is_some() {
                1. - amount
            } else {
                amount
            })
        } else if self.closing.is_some() {
            super::floating::restore_focus(ui);
            ui.close_window();
            None
        } else {
            Some(1.)
        }
    }

    pub(super) fn waiting(&mut self, ui: &mut Ui<'_>) {
        let Some(opacity) = self.opacity(ui) else {
            return;
        };
        ui.column()
            .fill()
            .opacity(opacity)
            .px(12)
            .rounded(12)
            .bordered()
            .bg_surface()
            .children(|ui| {
                self.title(ui, true);
                ui.row().fill().center().gap(8).children(|ui| {
                    ui.spinner().size(16);
                    ui.text(tr(
                        capture::downloading_ocr(capture::ocr_preference()).unwrap_or("识别中…")
                    ));
                });
            });
        ui.request_repaint_after(Duration::from_millis(100));
    }

    fn directions(&mut self, ui: &mut Ui<'_>, text: &mut String, route: &mut Route) {
        let mut open = false;
        let mut theme = ui.theme().compact();
        theme.spacing = 4.;
        theme.font_size = ui.theme().font_size_sm.max(12.);
        theme.control_height_sm = ui.theme().control_height_sm;
        ui.with_theme(theme, |ui| {
            // Reserve the popover padding, row insets and selected-item check.
            let width = (self.language_labels.widest(ui, ui.theme().font_size) + 66.)
                .min(ui.window_size().0 - 12.);
            ui.row().w_fill().center().gap(6).children(|ui| {
                let prev = *route;
                open |= picker::choose(ui, &mut route.0, &mut self.searches[0], "源语言", width);
                if icon(ui, "交换语言", IconName::ArrowLeftRight, false) {
                    route.swap();
                    if let Some(entry) = self.active() {
                        *text = entry.translated.clone();
                    }
                }
                open |= picker::choose(ui, &mut route.1, &mut self.searches[1], "目标语言", width);
                if route.0 == route.1 {
                    *route = prev;
                    route.swap();
                }
                if route.0 != prev.0 {
                    self.manual_source = true;
                }
            });
        });
        self.languages_open = open;
        if self
            .current
            .as_ref()
            .is_some_and(|e| e.route != *route || e.source != *text)
        {
            self.edit(*route, text);
        }
    }
    pub(super) fn ui(&mut self, ui: &mut Ui<'_>, text: &mut String) -> Result<()> {
        if self.current.is_none() {
            self.set(language::for_capture(text, self.preference()), text);
            // Only Alt+C / an explicit screenshot translation reaches here.
            // Provider switches and history browsing never auto-send a draft.
            if self.missing == 0 && !text.trim().is_empty() && text.chars().count() <= 5000 {
                self.start(ui, text);
            }
        }
        let Some(opacity) = self.opacity(ui) else {
            return Ok(());
        };
        self.sessions.poll(&mut self.history);
        self.poll();
        if self.sessions.pending() {
            ui.request_repaint_after(Duration::from_millis(60));
        }
        self.restore_draft(text);
        let (width, height) = ui.window_size();
        let mut previous = self.current.as_ref().unwrap().route;
        let mut route = previous;
        let mut web = false;
        let mut submit = false;
        let mut output = Ok(());
        let was_open = self.sidebar;
        let expanded = self.reserve_history(ui);
        let only = expanded && width < 320. + HISTORY_WIDTH + CARD_GAP - 1.;
        let editor_width = width
            - if expanded {
                HISTORY_WIDTH + CARD_GAP
            } else {
                0.
            };
        ui.row()
            .fill()
            .gap(CARD_GAP)
            .opacity(opacity)
            .children(|ui| {
                if expanded && self.left {
                    self.history(ui, text, only);
                    route = self.current.as_ref().unwrap().route;
                    previous = route;
                }
                if !only {
                    ui.column()
                        .fill()
                        .rounded(12)
                        .bordered()
                        .bg_surface()
                        .px(12)
                        .pb(12)
                        .gap(6)
                        .children(|ui| {
                            self.title(ui, false);
                            if let Some(editor) = self.account.as_mut() {
                                if editor.ui(ui) {
                                    if editor.saved() {
                                        self.notice = Some((Instant::now(), "已保存"));
                                    }
                                    self.account = None;
                                    self.error = None;
                                    ui.request_repaint();
                                }
                                return;
                            }
                            self.directions(ui, text, &mut route);
                            let (result, messages) = ui
                                .column()
                                .fill()
                                .overflow_hidden()
                                .children_with_response(|ui| self.output(ui, editor_width));
                            output = result;
                            // The toolbar, input and resize edges remain usable while
                            // history is open. A click in the reading area dismisses it.
                            if self.history_ready()
                                && ui.input().pressed
                                && ui
                                    .pointer()
                                    .is_some_and(|(x, y)| messages.rect().contains(x, y))
                            {
                                self.sidebar = false;
                            }
                            submit = !self.languages_open
                                && self.focused
                                && ui.input().preedit.is_empty()
                                && !ui.input().shift
                                && ui.take_key(Key::Enter);
                            let mut area = ui.theme().with_radius(14.);
                            area.border = area.muted;
                            area.surface = area.muted;
                            ui.column()
                                .w_fill()
                                .gap(2)
                                .bg_muted()
                                .rounded_lg()
                                .p(7)
                                .children(|ui| {
                                    ui.with_theme(area, |ui| {
                                        let input =
                                            ui.key(("translation-input", self.draft_id), |ui| {
                                                ui.textarea(text)
                                                    .autofocus()
                                                    .placeholder(tr(
                                                        "请输入要翻译的文本，回车发送…",
                                                    ))
                                                    .w_fill()
                                                    .h((height * 0.22).clamp(62., 140.))
                                                    .response()
                                            });
                                        self.focused = input.focused();
                                        ui.row().w_fill().items_center().gap(4).children(|ui| {
                                            self.provider_menu(ui, editor_width);
                                            if editor_width >= 470.
                                                && icon(ui, "粘贴", IconName::Clipboard, false)
                                                && let Some(s) = ui.clipboard_text()
                                            {
                                                ui.replace_text(&input, 0..text.len(), &s);
                                                ui.focus(&input);
                                                ui.request_repaint();
                                            }
                                            let no_source =
                                                text.trim().is_empty() && self.active().is_none();
                                            web = editor_width>=510. && ui
                                                .button(tr("在 Google 翻译中打开"))
                                                .icon(IconName::Globe)
                                                .icon_only()
                                                .small()
                                                .ghost()
                                                .tooltip(format!(
                                                    "{}\n{}",
                                                    tr("在 Google 翻译中打开"),
                                                    tr("点击后才会将上方文字发送给 Google 翻译。")
                                                ))
                                                .disabled(no_source)
                                                .clicked();
                                            ui.spacer();
                                            let count = text.chars().count();
                                            if count > 5000 {
                                                ui.text(tr("文字过长")).text_sm();
                                            } else if editor_width >= 460.
                                                || (self.missing == 0
                                                    && crate::desktop::provider_index(
                                                        self.provider,
                                                    ) != 4)
                                            {
                                                ui.text(format!("{count} / 5000"))
                                                    .text_sm()
                                                    .muted();
                                            }
                                            if self
                                                .current
                                                .as_ref()
                                                .is_some_and(|e| e.source != *text)
                                            {
                                                if !self.manual_source
                                                    && self.provider == 0
                                                    && count <= 5000
                                                    && !text.trim().is_empty()
                                                {
                                                    route = language::for_capture(
                                                        text,
                                                        self.preference(),
                                                    );
                                                    // Inference must not overwrite the saved source on every keystroke.
                                                    previous = route;
                                                }
                                                self.edit(route, text);
                                            }
                                            let disabled = text.trim().is_empty()
                                                || count > 5000
                                                || self.job.is_some()
                                                || self.bubbles.len() >= 30;
                                            if self.missing > 0 {
                                                // Typing Enter alone must never start a package download.
                                                submit = ui
                                                    .button(download_label(self.missing))
                                                    .small()
                                                    .primary()
                                                    .disabled(disabled)
                                                    .clicked();
                                            } else {
                                                submit |= ui
                                                    .button(tr("翻译"))
                                                    .icon(IconName::ArrowUp)
                                                    .icon_only()
                                                    .tooltip(tr("翻译"))
                                                    .primary()
                                                    .disabled(disabled)
                                                    .clicked();
                                            }
                                            if disabled {
                                                submit = false;
                                            }
                                        });
                                    });
                                });
                        });
                }
                if expanded && !self.left {
                    self.history(ui, text, only);
                }
            });
        if was_open != self.sidebar {
            self.reserve_history(ui);
            ui.request_repaint();
        }
        if route != previous || submit || web {
            self.remember(route);
            if self.preference_changed {
                ui.waker().wake();
            }
        }
        if submit && !web {
            self.start(ui, text);
        }
        if web {
            let target = match LANGUAGES[route.1].code.as_str() {
                "zh" => "zh-CN",
                "zh_hant" => "zh-TW",
                code => code,
            };
            // Report launch/clipboard errors on this card, without spawning
            // a second Xoop window or clearing the translated text.
            let source = if text.trim().is_empty() {
                self.active().map_or("", |e| e.source.as_str())
            } else {
                text.as_str()
            };
            let error = match translation_url(source, target) {
                Ok(url) => open(url.as_str()).err().map(|_| "操作失败"),
                Err(_) => Some("翻译文字过长"),
            };
            if let Some(message) = error {
                self.notice = Some((Instant::now(), message));
            }
        }
        if output.is_err() {
            self.notice = Some((Instant::now(), "操作失败"));
        }
        if let Some((t, _)) = self.notice {
            if let Some(remaining) = Duration::from_secs(2).checked_sub(t.elapsed()) {
                ui.request_repaint_after(remaining);
                if web || output.is_err() {
                    ui.request_repaint();
                }
            } else {
                self.notice = None;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_translation_accepts_typing_without_a_click_on_each_open() {
        #[derive(Default)]
        struct Window(Panel, String);
        impl cpui::App for Window {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.ui(ui, &mut self.1).unwrap();
            }
        }

        let mut window = Window::default();
        let mut view = cpui::Offscreen::new_transparent(360., 520., 1.).unwrap();
        for draft in ["", "draft"] {
            let mut ctx = cpui::Context::new(cpui::Theme::light());
            if !draft.is_empty() {
                // A prepared draft must remain editable without submitting a job.
                window.1 = draft.into();
                window.0.set(Route(0, 1), draft);
            }
            ctx.frame(&mut view, &mut window);
            assert!(window.0.focused);
            ctx.input.text.push('字');
            ctx.frame(&mut view, &mut window);
            assert_eq!(window.1, format!("{draft}字"));
            assert!(window.0.job.is_none());
            window.0.close();
            window.1.clear();
        }
    }

    #[test]
    fn closing_translation_forgets_sidebar_but_preserves_pin_and_history() {
        let mut panel = Panel {
            sidebar: true,
            left: true,
            pinned: true,
            activated: true,
            ..Default::default()
        };
        panel.history.push(Entry {
            previous: Vec::new(),
            stamp: Default::default(),
            route: Route(0, 1),
            source: "item".into(),
            translated: "条目".into(),
        });
        panel.close();
        assert!(!panel.sidebar && !panel.left && !panel.activated);
        assert!(panel.pinned);
        assert_eq!(panel.history.len(), 1);
    }

    #[test]
    fn translation_preference_uses_codes_and_survives_close_and_restart() {
        use crate::desktop::ToolsConfig;
        let mut cfg = serde_json::from_str::<ToolsConfig>("{}").unwrap();
        assert_eq!(cfg.translation, None);
        let mut panel = Panel::default();
        panel.apply_preference(cfg.translation);
        panel.set(Route(1, 0), "private OCR text");
        assert_eq!(panel.take_preference(), None);
        panel.remember(Route(0, 2));
        panel.close();
        // The frame after a click still receives the old config.
        panel.apply_preference(cfg.translation);
        assert_eq!(panel.preference(), Some((0, 2)));
        cfg.translation = panel.take_preference();
        assert_eq!(panel.take_preference(), None);
        let saved = serde_json::to_value(cfg).unwrap();
        assert_eq!(saved["translation"], serde_json::json!(["en", "zh_hant"]));
        assert!(!saved.to_string().contains("private OCR text"));
        let restored: ToolsConfig = serde_json::from_value(saved).unwrap();
        let mut panel = Panel::default();
        panel.apply_preference(restored.translation);
        assert_eq!(panel.preference(), Some((0, 2)));
        panel.remember(Route(0, 2));
        assert_eq!(panel.take_preference(), None);
        panel.apply_preference(None);
        assert_eq!(panel.preference(), None);
    }

    #[test]
    fn screenshot_ocr_follows_the_source_and_preserves_a_manual_model() {
        let mut panel = Panel::default();
        for &(preference, name) in capture::OCR_ENGINES {
            let options = capture::OcrOptions {
                preference,
                locale: "fr",
            };
            let follows_source =
                name == "Tesseract" || name == "Apple Vision" || (cfg!(unix) && preference == 0);
            for (pair, code) in [((5, 1), "ja"), ((0, 5), "en")] {
                panel.apply_preference(Some(pair));
                let result = panel.source_options(options);
                assert_eq!(result.preference, preference);
                assert_eq!(result.locale, if follows_source { code } else { "fr" });
            }
            panel.apply_preference(None);
            assert_eq!(panel.source_options(options), options);
        }
    }

    #[test]
    fn shared_target_and_reset_update_open_draft_without_redirecting_submissions() {
        let mut panel = Panel {
            pinned: true,
            provider: 3,
            ..Default::default()
        };
        panel.set(Route(0, 1), "already sent");
        panel.outgoing = panel.current.clone();
        panel.edit(Route(0, 1), "draft");
        panel.remember_inline((0, 6));
        assert_eq!(panel.take_preference(), Some((0, 6)));
        assert_eq!(panel.current.as_ref().unwrap().route, Route(0, 6));
        assert_eq!(panel.current.as_ref().unwrap().source, "draft");
        panel.apply_preference(None);
        assert_eq!(panel.current.as_ref().unwrap().route, initial("draft"));
        assert_eq!(panel.outgoing.as_ref().unwrap().route, Route(0, 1));
        assert!(panel.job.is_none() && panel.background.is_empty());
    }

    #[test]
    fn removed_or_identical_languages_do_not_reset_other_settings() {
        for pair in [["en", "obsolete"], ["zh", "zh"]] {
            let cfg: crate::desktop::ToolsConfig = serde_json::from_value(serde_json::json!({
                "translation": pair, "capture_enabled": true, "delay_seconds": 9
            }))
            .unwrap();
            assert!(cfg.capture_enabled);
            assert_eq!(cfg.delay_seconds, 9);
            assert_eq!(cfg.translation, None);
        }
    }

    fn pending(panel: &mut Panel) -> (mpsc::Sender<Result<Translation>>, Arc<AtomicBool>) {
        let (send, recv) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        panel.job = Some(Job {
            recv,
            stop: stop.clone(),
            install: false,
        });
        (send, stop)
    }
    #[test]
    fn starting_a_new_conversation_discards_an_inflight_result() {
        let mut panel = Panel::default();
        let route = Route(8, 0);
        panel.set(route, "Guten Morgen");
        let (send, stop) = pending(&mut panel);
        panel.schedule_bubble(&panel.current.clone().unwrap());
        let id = panel.draft_id;
        panel.set(route, "");
        panel.start_session();
        assert_ne!(panel.draft_id, id);
        assert!(stop.load(Ordering::Relaxed));
        assert!(send.send(Ok(("late reply".into(), false))).is_err());
        panel.poll();
        assert!(panel.bubbles.is_empty());
        assert!(panel.active().is_none());
    }
    #[test]
    fn new_text_cancels_the_old_worker_and_never_uses_its_result() {
        let mut panel = Panel::default();
        panel.set(Route(0, 1), "first");
        let (send, stop) = pending(&mut panel);
        panel.set(Route(1, 0), "second");
        assert!(stop.load(Ordering::Relaxed));
        assert!(send.send(Ok(("old".into(), false))).is_err());
        panel.poll();
        assert!(panel.history.is_empty());
        assert_eq!(panel.current.as_ref().unwrap().source, "second");
        let (_, stop) = pending(&mut panel);
        panel.close();
        assert!(stop.load(Ordering::Relaxed));
        assert!(panel.current.is_none());
    }
    #[test]
    fn recognition_error_is_not_a_translation_draft() {
        let mut p = Panel::default();
        p.recognition_failed("failure".to_string());
        p.set(Route(0, 1), "");
        assert_eq!(p.recognition_error.as_deref(), Some("failure"));
        assert!(p.current.as_ref().unwrap().source.is_empty());
        p.edit(Route(0, 1), "actual words");
        assert!(p.recognition_error.is_none());
    }
    #[test]
    fn draft_and_pending_translation_do_not_overwrite_each_other() {
        let mut p = Panel::default();
        p.set(Route(0, 1), "first");
        let (send, _) = pending(&mut p);
        p.outgoing = p.current.clone();
        p.edit(Route(1, 0), "second");
        send.send(Ok(("one".into(), false))).unwrap();
        p.poll();
        assert_eq!(p.active().unwrap().source, "first");
        assert_eq!(p.current.as_ref().unwrap().source, "second");
        let (send, _) = pending(&mut p);
        send.send(Ok(("two".into(), false))).unwrap();
        p.poll();
        assert_eq!(p.history.len(), 1);
        assert_eq!(
            p.history[0].previous,
            [("first".to_string(), "one".to_string())]
        );
        assert_eq!(p.history[0].translated, "two");

        p.set(Route(0, 1), "");
        p.start_session();
        p.start_session();
        assert_eq!(p.history.len(), 2);
        let mut draft = String::new();
        p.session = Some(1);
        p.remove_session(0, &mut draft);
        assert_eq!(p.active().unwrap().translated, "two");
        p.remove_session(0, &mut draft);
        assert!(p.active().is_none());
    }

    #[test]
    fn translation_history_is_bounded_and_repeated_pairs_are_deduplicated() {
        let mut p = Panel::default();
        for n in (0..35).chain([34]) {
            p.set(Route(0, 1), &n.to_string());
            let (send, _) = pending(&mut p);
            send.send(Ok((format!("#{n}"), false))).unwrap();
            p.poll();
        }
        assert_eq!(p.history.len(), 30);
        assert_eq!(p.history[0].translated, "#34");
        assert_eq!(p.history[1].translated, "#33");
        p.close();
        assert_eq!(p.history.last().unwrap().source, "5");
    }
}
