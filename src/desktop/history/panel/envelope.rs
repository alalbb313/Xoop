//! The rack envelope and basket share an anchored panel and editors. The
//! basket shows only Recent, which is independent of the clipboard archive.
use super::*;
use crate::desktop::{BasketAction, RackPopup};
use cpui::{Font, Path, Response, Scrollbar, Style};
use std::path::PathBuf;

mod content;
mod labels;

const SUCCESS: Color = Color::hex(0x34c759);

#[derive(Default)]
pub(in crate::desktop::history) struct Envelope {
    pub(super) popup: RackPopup,
    basket_action: Option<BasketAction>,
    anchor: f32,
    nav: Navigation,
    filter: Filter,
    query: String,
    note: Option<String>,
    note_focus: bool,
    labels: Option<labels::Editor>,
    first_category: bool,
    chip_drag: Option<(f32, f32, bool)>,
    hovered_footer: Option<u32>,
    loaded: bool,
    pub(super) shots: VecDeque<Item>,
    hidden: Vec<u32>,
    // A screenshot may also have been copied to the clipboard. Show its
    // stored row once so pin, favorite, tags and delete all act on that row.
    aliases: Vec<(u32, u32)>,
    capture_rows: Vec<(u32, u64)>,
    locations: Vec<Location>,
    locating: Option<Receiver<Location>>,
    drag_files: Arc<Mutex<Option<tempfile::TempDir>>>,
}

struct Location {
    key: (u32, u64),
    path: Option<PathBuf>,
}

// Only already-exported rack images have a location. Match the filename
// used by rack::prepare::write_png without creating an image or directory.
fn existing_image(width: u32, height: u32, rgba: &[u8]) -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    let mut sha = Sha256::new();
    sha.update(width.to_le_bytes());
    sha.update(height.to_le_bytes());
    sha.update(rgba);
    let path = crate::desktop::rack::directory(false)
        .ok()?
        .join("cards")
        .join(format!("{}.png", hex::encode(sha.finalize())));
    path.is_file().then_some(path)
}

// Retain only the session's labels and flags across dismissals. A mark never
// owns any pixels, is pruned with the recent list and isn't part of Store.
pub(in crate::desktop::history) struct Mark {
    identity: (usize, u32, u32, [u8; 16]),
    favorite: bool,
    pinned: bool,
    hidden: bool,
    tag: String,
}

fn identity(b: &Bitmap) -> (usize, u32, u32, [u8; 16]) {
    let (w, h) = b.size();
    let data = b.rgba();
    let sample = std::array::from_fn(|i| data[((data.len() - 1) as u64 * i as u64 / 15) as usize]);
    (data.as_ptr() as usize, w, h, sample)
}

fn same_capture(saved: &Item, shot: &Bitmap) -> bool {
    if saved.source != Source::Capture || saved.format != CF_DIBV5 {
        return false;
    }
    let (w, h) = shot.size();
    if number(&saved.data, 4) != Some(w) || number(&saved.data, 8) != Some((-(h as i32)) as u32) {
        return false;
    }
    let Some(pixels) = saved.data.get(124..) else {
        return false;
    };
    let rgba = shot.rgba();
    if pixels.len() != rgba.len() || rgba.is_empty() {
        return false;
    }
    let same = |(p, q): (&[u8], &[u8])| p == &[q[2], q[1], q[0], q[3]];
    // Screenshots often have identical title bars and resolutions. Rule out
    // unrelated captures cheaply before comparing every pixel for equality.
    for i in 0..16 {
        let at = (rgba.len() / 4 - 1) * i / 15 * 4;
        if !same((&pixels[at..at + 4], &rgba[at..at + 4])) {
            return false;
        }
    }
    pixels.chunks_exact(4).zip(rgba.chunks_exact(4)).all(same)
}

impl Envelope {
    fn load(&mut self, history: &mut History, recent: &[Bitmap]) {
        let unchanged = self.loaded
            && self.shots.len() == recent.len()
            && self.shots.iter().zip(recent).all(|(item, image)| {
                item.preview
                    .as_ref()
                    .is_some_and(|b| std::ptr::eq(b.rgba(), image.rgba()))
            });
        if unchanged {
            self.refresh_aliases(&history.entries);
            return;
        }
        if self.loaded {
            self.labels = None;
            self.hovered_footer = None;
            history.envelope_marks = self.marks();
            self.shots.clear();
            self.hidden.clear();
            self.aliases.clear();
            self.capture_rows.clear();
            self.locations.clear();
            self.locating = None;
            self.nav.reset_rows();
            history.windows = Default::default();
        }
        self.loaded = true;
        let mut id = u32::MAX;
        for image in recent {
            while history.entries.iter().any(|e| e.id == id) {
                id = id.wrapping_sub(1);
            }
            let (w, h) = image.size();
            let title = format!("{w} × {h}");
            let key = identity(image);
            let mark = history.envelope_marks.iter().find(|m| m.identity == key);
            if mark.is_some_and(|m| m.hidden) {
                self.hidden.push(id);
            }
            self.shots.push_back(Item {
                source: Source::Capture,
                origin_icon: None,
                file_art: Weak::new(),
                text_bytes: 0,
                id,
                created_ms: 0,
                format: CF_DIBV5,
                data: Arc::from([]),
                search: format!("{} {}", tr("截图").to_lowercase(), title),
                title,
                preview: Some(image.clone()),
                rich: None,
                text_kind: TextKind::Plain,
                favorite: mark.is_some_and(|m| m.favorite),
                pinned: mark.is_some_and(|m| m.pinned),
                tag: mark.map(|m| m.tag.clone()).unwrap_or_default(),
            });
            id = id.wrapping_sub(1);
        }
        self.refresh_aliases(&history.entries);
        history.envelope_marks.clear();
    }

    fn refresh_aliases(&mut self, entries: &VecDeque<Item>) {
        if self.popup == RackPopup::Basket {
            return;
        }
        let current: Vec<_> = entries
            .iter()
            .filter(|item| item.source == Source::Capture && item.format == CF_DIBV5)
            .map(|item| (item.id, item.created_ms))
            .collect();
        if current == self.capture_rows {
            return;
        }
        self.capture_rows = current;
        self.aliases.clear();
        for shot in &self.shots {
            if self.hidden.contains(&shot.id) {
                continue;
            }
            if let Some(image) = &shot.preview
                && let Some(saved) = entries.iter().find(|entry| {
                    !self.aliases.iter().any(|(i, _)| *i == entry.id) && same_capture(entry, image)
                })
            {
                self.aliases.push((saved.id, shot.id));
            }
        }
    }

    fn marks(&self) -> Vec<Mark> {
        self.shots
            .iter()
            .filter_map(|s| {
                let hidden = self.hidden.contains(&s.id);
                if !hidden && !s.pinned && !s.favorite && s.tag.is_empty() {
                    return None;
                }
                Some(Mark {
                    identity: identity(s.preview.as_ref()?),
                    favorite: s.favorite,
                    pinned: s.pinned,
                    hidden,
                    tag: s.tag.clone(),
                })
            })
            .collect()
    }

    fn location(&self, item: &Item) -> Option<&PathBuf> {
        self.locations
            .iter()
            .find(|loc| loc.key == (item.id, item.created_ms))?
            .path
            .as_ref()
    }

    fn locate_hover(&mut self, ui: &mut Ui<'_>, h: &History) {
        if let Some(rx) = &self.locating {
            match rx.try_recv() {
                Ok(location) => {
                    self.locations.push(location);
                    self.locating = None;
                    ui.request_repaint();
                }
                Err(mpsc::TryRecvError::Disconnected) => self.locating = None,
                Err(mpsc::TryRecvError::Empty) => {
                    ui.request_repaint_after(Duration::from_millis(32));
                    return;
                }
            }
        }
        if self.nav.scroll_until.is_some() {
            return;
        }
        let Some(id) = self.nav.selected else {
            return;
        };
        let Some(item) = self
            .shots
            .iter()
            .chain(&h.entries)
            .find(|s| s.id == id && s.format == CF_DIBV5)
        else {
            return;
        };
        let key = (item.id, item.created_ms);
        if self.locations.iter().any(|loc| loc.key == key) {
            return;
        }
        let bitmap = if item.data.is_empty() {
            item.preview.clone()
        } else {
            None
        };
        let raw = item.data.clone();
        let (tx, rx) = mpsc::channel();
        // Compute at most one digest at a time, away from CPUI and without
        // borrowing the image after the lookup completes.
        if thread::Builder::new()
            .name("envelope-location".into())
            .spawn(move || {
                let path = if let Some(b) = bitmap {
                    let (w, h) = b.size();
                    existing_image(w, h, b.rgba())
                } else {
                    decode_dib(&raw).and_then(|b| existing_image(b.width(), b.height(), b.as_raw()))
                };
                let _ = tx.send(Location { key, path });
            })
            .is_ok()
        {
            self.locating = Some(rx);
            ui.request_repaint_after(Duration::from_millis(32));
        }
    }
}

impl History {
    // Let keyboard editing continue when the pointer leaves the bubble.
    pub(in crate::desktop) fn envelope_editing(&self) -> bool {
        self.envelope.as_ref().is_some_and(|env| {
            env.note.is_some()
                || env.labels.is_some()
                || env.nav.dialog.is_some()
                || self.windows.editing()
        })
    }

    pub(in crate::desktop) fn rack_open(&mut self, popup: RackPopup, anchor_x: f32) {
        self.envelope_close();
        self.windows = Default::default();
        self.envelope = Some(Envelope {
            popup,
            anchor: anchor_x,
            first_category: true,
            ..Default::default()
        });
    }

    pub(in crate::desktop) fn envelope_close(&mut self) {
        if let Some(state) = self.envelope.take() {
            if state.loaded {
                self.envelope_marks = state.marks();
            }
            self.windows = Default::default();
            if !self.options.auto_ocr {
                self.release_index();
            }
        }
    }

    pub(in crate::desktop) fn envelope_ui(
        &mut self,
        ui: &mut Ui<'_>,
        recent: &[Bitmap],
        recall_enabled: bool,
    ) -> Option<BasketAction> {
        let Some(mut state) = self.envelope.take() else {
            ui.close_window();
            return None;
        };
        let clipboard = state.popup == RackPopup::Envelope;
        if clipboard && self.watch_enabled() {
            self.poll();
            ui.request_repaint_after(Duration::from_millis(180));
        }
        state.load(self, recent);
        let before = (self.options.order, self.options.hidden);
        // Category editing and filtering share the panel's catalog. Don't
        // change the last Alt+V selection or its search text.
        std::mem::swap(&mut self.filter, &mut state.filter);
        let mut theme = ui.theme().with_accent(SUCCESS);
        theme.accent_foreground = Color::hex(0xffffff);
        let dismiss = ui.with_theme(theme, |ui| state.render(ui, self, recall_enabled));
        std::mem::swap(&mut self.filter, &mut state.filter);
        if before != (self.options.order, self.options.hidden) {
            self.layout = Some((self.options.pinned, self.options.order, self.options.hidden));
            ui.waker().wake();
        }
        if clipboard && self.watch_enabled() {
            self.storage
                .observe(&self.entries, &self.catalog, self.options);
        }
        let action = state.basket_action.take();
        self.envelope = Some(state);
        if dismiss {
            self.envelope_close();
            ui.close_window();
        }
        action
    }
}

#[cfg(test)]
#[test]
fn basket_keeps_recent_indices_when_the_envelope_hid_a_shot_or_sorting_changes() {
    struct Panel(History, Envelope);
    impl cpui::App for Panel {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.1.basket_action.is_some() {
                return;
            }
            let rows = self.1.rows(ui, &mut self.0, Instant::now());
            assert!(matches!(rows.as_slice(), [Row::Shot(1), Row::Shot(0)]));
            self.0.filter = Filter::Favorites;
            let rows = self.1.rows(ui, &mut self.0, Instant::now());
            assert!(matches!(rows.as_slice(), [Row::Shot(1)]));
            self.0.filter = Filter::All;
            assert!(
                !self
                    .1
                    .apply(ui, &mut self.0, rows[0], Choice::Remove)
                    .unwrap()
            );
            assert_eq!(self.1.basket_action, Some(BasketAction::Remove(1)));
        }
    }
    let mut panel = Panel(
        History::default(),
        Envelope {
            popup: RackPopup::Basket,
            ..Default::default()
        },
    );
    let shots = [1, 2].map(|n| Bitmap::from_rgba(2, 1, vec![n; 8]).unwrap());
    panel.1.load(&mut panel.0, &shots);
    panel.1.shots[1].pinned = true;
    panel.1.shots[1].favorite = true;
    panel.1.hidden.push(panel.1.shots[1].id);
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut out = cpui::Offscreen::new(380., 550., 1.).unwrap();
    ctx.frame(&mut out, &mut panel);
    assert_eq!(panel.1.shots.len(), 1);
    assert_eq!(panel.1.shots[0].preview.as_ref().unwrap().rgba()[0], 1);
}

#[cfg(test)]
#[test]
fn dismissing_the_bubble_drops_its_capture_pixels_and_preserves_labels() {
    let mut history = History::default();
    history.rack_open(RackPopup::Envelope, 40.);
    let pixels: Arc<[u8]> = vec![255; 16].into();
    let reference = Arc::downgrade(&pixels);
    let mut env = history.envelope.take().unwrap();
    env.load(&mut history, &[Bitmap::from_rgba(2, 2, pixels).unwrap()]);
    env.shots[0].tag = "keep".into();
    env.note = Some("draft".into());
    history.envelope = Some(env);
    assert!(history.envelope_editing());
    assert!(reference.upgrade().is_some());
    history.envelope_close();
    assert!(!history.envelope_editing());
    assert!(reference.upgrade().is_none());
    assert_eq!(history.envelope_marks[0].tag, "keep");
}

#[test]
fn narrow_bubbles_edit_inline_and_release_the_editor_on_escape() {
    struct Panel(History, Bitmap);
    impl cpui::App for Panel {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let _ = self.0.envelope_ui(ui, std::slice::from_ref(&self.1), true);
        }
    }

    for (popup, width) in [(RackPopup::Envelope, 240.), (RackPopup::Basket, 152.)] {
        let mut panel = Panel(
            History::default(),
            Bitmap::from_rgba(2, 2, vec![255; 16]).unwrap(),
        );
        panel.0.rack_open(popup, 24.);
        let mut context = cpui::Context::new(cpui::Theme::dark());
        let mut out = cpui::Offscreen::new(width, 420., 1.).unwrap();
        context.frame(&mut out, &mut panel);
        context.input.push_key(Key::F2);
        context.frame(&mut out, &mut panel);
        context.frame(&mut out, &mut panel);
        assert!(panel.0.envelope_editing());
        assert!(!panel.0.windows.editing());
        context.input.push_key(Key::Escape);
        context.frame(&mut out, &mut panel);
        assert!(!panel.0.envelope_editing());
        assert_eq!(panel.0.envelope.as_ref().unwrap().popup, popup);
        panel.0.envelope_close();
        assert!(panel.0.envelope.is_none());
    }
}

#[derive(Clone, Copy)]
enum Row {
    Saved(usize),
    Shot(usize),
}
impl Row {
    fn item<'a>(self, history: &'a History, env: &'a Envelope) -> &'a Item {
        match self {
            Self::Saved(i) => &history.entries[i],
            Self::Shot(i) => &env.shots[i],
        }
    }
    fn item_mut<'a>(self, history: &'a mut History, env: &'a mut Envelope) -> &'a mut Item {
        match self {
            Self::Saved(i) => &mut history.entries[i],
            Self::Shot(i) => &mut env.shots[i],
        }
    }
}

enum Choice {
    Copy(Option<String>),
    Edit,
    Pin,
    Reveal,
    Hang,
    Favorite,
    Remove,
    Top,
    Tags,
    FilterTag(String),
    Preview,
}

impl Envelope {
    fn apply(&mut self, ui: &mut Ui<'_>, h: &mut History, row: Row, op: Choice) -> Result<bool> {
        self.nav.error = None;
        let item = row.item(h, self);
        let id = item.id;
        self.nav.selected = Some(id);
        if matches!(op, Choice::Preview) {
            if self.nav.preview == Some(id) {
                self.nav.preview = None;
                self.nav.suppressed = Some(id);
            } else {
                self.nav.preview = Some(id);
                self.nav.suppressed = None;
            }
            return Ok(false);
        }
        self.nav.clear_preview();
        match op {
            Choice::Edit | Choice::Pin => {
                let Row::Shot(i) = row else {
                    anyhow::bail!("screenshot")
                };
                self.basket_action = Some(if matches!(op, Choice::Edit) {
                    BasketAction::Edit(i)
                } else {
                    BasketAction::Pin(i)
                });
                return Ok(true);
            }
            Choice::Copy(line) => {
                match row {
                    Row::Saved(i) => h.copy(ui, i, line.as_deref())?,
                    Row::Shot(i) => {
                        let b = self.shots[i].preview.as_ref().context("screenshot")?;
                        let (w, height) = b.size();
                        copy_image(ui, w, height, b.rgba())?;
                    }
                }
                return Ok(true);
            }
            Choice::Hang => {
                let content = match row {
                    Row::Saved(i) => h.entries[i].content(),
                    Row::Shot(i) => {
                        let b = self.shots[i].preview.as_ref().context("screenshot")?;
                        let (w, height) = b.size();
                        RgbaImage::from_raw(w, height, b.rgba().to_vec()).map(Content::Image)
                    }
                }
                .context("content")?;
                ensure!(crate::desktop::rack::hang(&content));
                return Ok(true);
            }
            Choice::Reveal => {
                let item = row.item(h, self);
                let path = if item.format == CF_DIBV5 {
                    self.location(item).cloned().filter(|p| p.is_file())
                } else {
                    decode_files(&item.data)
                        .context("files")?
                        .iter()
                        .map(PathBuf::from)
                        .find(|p| p.is_absolute() && p.exists())
                }
                .context("file")?;
                let root = std::env::var_os("SystemRoot").context("SystemRoot")?;
                std::process::Command::new(PathBuf::from(root).join("explorer.exe"))
                    .arg("/select,")
                    .arg(path)
                    .spawn()?;
            }
            Choice::Favorite => {
                let item = row.item_mut(h, self);
                item.favorite = !item.favorite;
            }
            Choice::Top => {
                let item = row.item_mut(h, self);
                item.pinned = !item.pinned;
                self.nav.reset_rows();
            }
            Choice::Tags => {
                self.labels = Some(labels::Editor::new(row.item(h, self), &h.catalog.names));
            }
            Choice::FilterTag(name) => {
                self.nav.tag = Some(name);
                self.nav.reset_rows();
                h.filter = Filter::All;
            }
            Choice::Remove => {
                match row {
                    Row::Saved(i) => {
                        if let Some((_, shot)) = self.aliases.iter().find(|(saved, _)| *saved == id)
                        {
                            self.hidden.push(*shot);
                        }
                        h.remove(i);
                    }
                    Row::Shot(i) if self.popup == RackPopup::Basket => {
                        self.basket_action = Some(BasketAction::Remove(i));
                        self.shots.remove(i);
                        self.hidden.retain(|&other| other != id);
                        self.locations.retain(|loc| loc.key.0 != id);
                    }
                    Row::Shot(_) => self.hidden.push(id),
                }
                self.nav.selected = None;
            }
            Choice::Preview => unreachable!(),
        }
        Ok(false)
    }
}

fn backplate(ui: &mut Ui<'_>, at: f32) {
    let (w, h) = ui.window_size();
    let t = ui.theme();
    let fill = Color::hex(if t.is_dark() { 0x262626 } else { 0xffffff });
    let edge = t.border;
    let margin = (w / 2.).min(24.);
    let x = at.clamp(margin, w - margin);
    ui.container(Style::row().absolute().left(0.).top(0.).size(w, h))
        .children(|ui| {
            ui.canvas(w, h).pointer_events_none().paint(|p| {
                // Draw the arrow and panel as a single outline, without a seam.
                let mut path = Path::new();
                path.move_to(17., 10.)
                    .line_to(x - 8., 10.)
                    .line_to(x, 0.5)
                    .line_to(x + 8., 10.)
                    .line_to(w - 17., 10.)
                    .quad_to(w - 1., 10., w - 1., 26.)
                    .line_to(w - 1., h - 17.)
                    .quad_to(w - 1., h - 1., w - 17., h - 1.)
                    .line_to(17., h - 1.)
                    .quad_to(1., h - 1., 1., h - 17.)
                    .line_to(1., 26.)
                    .quad_to(1., 10., 17., 10.)
                    .close();
                p.fill_path(&path, cpui::FillRule::NonZero, fill);
                p.stroke_path(&path, cpui::StrokeStyle::new(1.), edge);
            });
        });
}

fn button(ui: &mut Ui<'_>, name: IconName, label: &str, side: f32, active: bool) -> bool {
    let t = ui.theme();
    let large = side > 20.;
    let bg = if t.is_dark() {
        0x3a3a3a
    } else if large {
        0xf5f4f4
    } else {
        0xe5e5e5
    };
    let hot = if t.is_dark() {
        0x4a4a4a
    } else if large {
        0xe5e5e5
    } else {
        0xd4d4d4
    };
    let pinned = active && matches!(name, IconName::Pin);
    let ink = if pinned {
        Color::hex(0xffffff)
    } else if active && matches!(name, IconName::Star) {
        Color::hex(0xf5a623)
    } else if active {
        SUCCESS
    } else {
        t.muted_foreground
    };
    let (_, r) = ui
        .row()
        .size(side, side)
        .center()
        .rounded(if large {
            8
        } else if side <= 16. {
            4
        } else {
            6
        })
        .bg(if pinned {
            SUCCESS
        } else {
            Color::hex(if active && large { hot } else { bg })
        })
        .hover(|s| s.bg(if pinned { SUCCESS } else { Color::hex(hot) }))
        .children_with_response(|ui| {
            if matches!(name, IconName::Paperclip) {
                // A clothespin holding a line, independent of any icon font.
                ui.canvas(12., 12.).pointer_events_none().paint(|p| {
                    p.line((0.5, 6.5), (11.5, 6.5), 1.1, ink);
                    p.line((3.5, 1.), (7.5, 11.), 1.6, ink);
                    p.line((8.5, 1.), (4.5, 11.), 1.6, ink);
                    p.circle((6., 6.5), 1.6, 1.1, ink);
                });
            } else if active && matches!(name, IconName::Star) {
                ui.canvas(12., 12.).pointer_events_none().paint(|p| {
                    let mut star = Path::new();
                    star.move_to(6., 0.3)
                        .line_to(7.8, 4.)
                        .line_to(11.9, 4.5)
                        .line_to(8.9, 7.4)
                        .line_to(9.6, 11.5)
                        .line_to(6., 9.6)
                        .line_to(2.4, 11.5)
                        .line_to(3.1, 7.4)
                        .line_to(0.1, 4.5)
                        .line_to(4.2, 4.)
                        .close();
                    p.fill_path(&star, cpui::FillRule::NonZero, ink);
                });
            } else if large && matches!(name, IconName::Plus) {
                ui.canvas(14., 14.).pointer_events_none().paint(|p| {
                    p.line((1.5, 7.), (12.5, 7.), 1.4, ink);
                    p.line((7., 1.5), (7., 12.5), 1.4, ink);
                });
            } else {
                ui.icon(name)
                    .size(if large { 14 } else { 12 })
                    .text_color(ink);
            }
        });
    if r.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    ui.tooltip(&r, tr(label));
    r.clicked()
}

impl Envelope {
    fn header(&mut self, ui: &mut Ui<'_>, h: &mut History) -> Response {
        ui.row()
            .h(32)
            .w_fill()
            .items_center()
            .gap(8)
            .children(|ui| {
                let theme = ui.theme().with_font_size(12.);
                let input = ui
                    .row()
                    .w_fill()
                    .min_w(0)
                    .h(32)
                    .px(10)
                    .rounded(8)
                    .bg(Color::hex(if theme.is_dark() {
                        0x1a1a1a
                    } else {
                        0xf5f4f4
                    }))
                    .children(|ui| {
                        ui.with_theme(theme, |ui| {
                            ui.text_input(&mut self.query)
                                .unframed()
                                .w_fill()
                                .h(32)
                                .placeholder(tr(if self.popup == RackPopup::Basket {
                                    "搜索…"
                                } else {
                                    "请输入关键词..."
                                }))
                                .clearable()
                                .max_length(256)
                                .autofocus()
                                .response()
                        })
                    });
                if self.popup == RackPopup::Basket {
                    let favorites = h.filter == Filter::Favorites;
                    if button(ui, IconName::Star, "收藏", 32., favorites) {
                        h.filter = if favorites {
                            Filter::All
                        } else {
                            Filter::Favorites
                        };
                        self.nav.reset_rows();
                    }
                    if !self.shots.is_empty() && button(ui, IconName::Trash, "清空", 32., false) {
                        self.basket_action = Some(BasketAction::Clear);
                        self.shots.clear();
                        self.hidden.clear();
                        self.locations.clear();
                        self.locating = None;
                        self.nav.reset_rows();
                        self.nav.tag = None;
                        self.query.clear();
                        h.filter = Filter::All;
                    }
                    return input;
                }
                let settings = self.nav.drawer == Some(Drawer::Categories);
                if button(
                    ui,
                    IconName::Settings,
                    if settings {
                        "退出分类设置"
                    } else {
                        "分类设置"
                    },
                    32.,
                    settings,
                ) {
                    self.nav.toggle(Drawer::Categories);
                }
                if button(ui, IconName::Plus, "新建便签", 32., false) {
                    self.nav.clear_preview();
                    self.note = Some(String::new());
                    self.note_focus = true;
                }
                input
            })
    }

    fn chips(&mut self, ui: &mut Ui<'_>, h: &mut History) {
        if self.popup == RackPopup::Basket {
            ui.row()
                .h(28)
                .w_fill()
                .items_center()
                .gap(6)
                .children(|ui| {
                    ui.text(tr("截图历史")).font_medium().text_size(13);
                    ui.text(self.shots.len()).muted().text_size(12);
                    if let Some(name) = &self.nav.tag {
                        ui.text(name).w_fill().truncate().text_size(12);
                        if button(ui, IconName::Close, "取消", 20., false) {
                            self.nav.tag = None;
                            self.nav.reset_rows();
                        }
                    }
                });
            return;
        }
        let categories = categories::catalog::visible_slots(h);
        // The first visible chip is the default, including after a reorder.
        if (std::mem::take(&mut self.first_category)
            || !categories.iter().any(|cat| cat.active(h, &self.nav)))
            && let Some(first) = categories.first()
        {
            first.choose(h, &mut self.nav);
        }
        let mut widths = Vec::with_capacity(categories.len());
        let viewport = (ui.window_size().0 - 24.).max(28.);
        tags::measure(ui, |p| {
            widths.extend(categories.iter().map(|cat| {
                (p.measure(Font::ui(12.), &cat.title).ceil() + 20.).clamp(28., viewport)
            }));
        });
        let total = widths.iter().sum::<f32>() + 6. * widths.len().saturating_sub(1) as f32;
        let over = self.labels.is_none()
            && self.note.is_none()
            && ui.input().pointer.is_some_and(|(x, y)| {
                (59.0..95.0).contains(&y) && x >= 12. && x < ui.window_size().0 - 12.
            });
        let hot = Color::hex(if ui.theme().is_dark() {
            0x3a3a3a
        } else {
            0xe5e5e5
        });
        let selected = Color::hex(if ui.theme().is_dark() {
            0x4a4a4a
        } else {
            0xe5e5e5
        });
        let mut choose = None;
        let mut left = 0.;
        let (_, area) = ui
            .scroll()
            .both_axes()
            .w_fill()
            .h(28)
            .scrollbar(Scrollbar::Never)
            .children_with_response(|ui| {
                ui.row().w(total).h(28).gap(6).children(|ui| {
                    for (category, &width) in categories.iter().zip(&widths) {
                        let on = category.active(h, &self.nav);
                        let (_, chip) = ui
                            .row()
                            .size(width, 28)
                            .rounded(8)
                            .center()
                            .bg(if on { selected } else { hot.alpha(0.) })
                            .hover(|s| s.bg(hot))
                            .children_with_response(|ui| {
                                ui.text(&category.title).truncate().text_size(12);
                            });
                        if chip.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        if chip.clicked() {
                            choose = Some((category, left, width));
                        }
                        left += width + 6.;
                    }
                });
            });
        let offset = ui.scroll_offset_x(&area);
        if over && ui.input().scroll != 0. {
            ui.set_scroll_offset_x(&area, offset - ui.input().scroll.signum() * 56.);
        }
        if let Some((x, _)) = ui.input().pointer {
            if over && ui.input().pressed {
                self.chip_drag = Some((x, offset, false));
            }
            if let Some((start, origin, dragged)) = self.chip_drag
                && (dragged || (x - start).abs() > 6.)
            {
                self.chip_drag = Some((start, origin, true));
                ui.set_scroll_offset_x(&area, origin + start - x);
                choose = None;
            }
        }
        if !ui.input().down {
            self.chip_drag = None;
        }
        if let Some((cat, x, w)) = choose {
            cat.choose(h, &mut self.nav);
            let viewport = area.rect().w;
            if x < offset {
                ui.set_scroll_offset_x(&area, x);
            } else if x + w > offset + viewport {
                ui.set_scroll_offset_x(&area, x + w - viewport);
            }
            ui.request_repaint();
        }
        if let Some(name) = self
            .nav
            .tag
            .as_ref()
            .filter(|name| !h.catalog.names.contains(name))
        {
            let clear = ui
                .row()
                .w_fill()
                .h(20)
                .gap(6)
                .items_center()
                .children(|ui| {
                    ui.icon(IconName::Tag).size(12);
                    ui.text(name).w_fill().truncate().text_size(12);
                    button(ui, IconName::Close, "取消", 20., false)
                });
            if clear {
                self.nav.tag = None;
                self.nav.reset_rows();
            }
        }
    }

    fn note_dialog(&mut self, ui: &mut Ui<'_>) -> bool {
        let Some(text) = &mut self.note else {
            return false;
        };
        let (w, h) = ui.window_size();
        let t = ui.theme();
        let mut cancel = false;
        let mut save = false;
        let shortcut =
            ui.input().command && ui.input().preedit.is_empty() && ui.take_key(Key::Enter);
        let height = (h - 24.).clamp(1., 222.);
        let outside = labels::dialog(ui, height, |ui| {
            ui.text(tr("新建便签"))
                .font_medium()
                .text_size(14)
                .line_height(20);
            let field = ui
                .textarea(text)
                .w_fill()
                .h(((height - 102.) - if self.nav.error.is_some() { 26. } else { 0. }).max(1.))
                .max_length(16384)
                .response();
            if std::mem::take(&mut self.note_focus) {
                ui.focus(&field);
            }
            if let Some(error) = self.nav.error {
                ui.text(tr(error)).text_size(12).text_color(t.danger);
            }
            match labels::footer(ui, w, "完成", !text.trim().is_empty()) {
                Some(false) => cancel = true,
                Some(true) => save = true,
                None => {}
            }
        });
        if cancel || outside {
            self.note = None;
            self.nav.error = None;
        } else if (shortcut || save) && !text.trim().is_empty() {
            if crate::desktop::rack::hang(&Content::Text(text.trim().to_owned())) {
                return true;
            }
            self.nav.error = Some("操作失败");
        }
        false
    }
}

// Creating a drag payload must never write the clipboard or import a recent
// screenshot. Export PNG only when a drop target explicitly asks for a file.
fn drag(item: &Item, files: &Arc<Mutex<Option<tempfile::TempDir>>>) -> DragOut {
    if item.format == CF_DIBV5 {
        let bitmap = if item.data.is_empty() {
            item.preview.clone()
        } else {
            None
        };
        let pixels = item.data.clone();
        let files = files.clone();
        return DragOut::files_later(1, move || {
            let get = || -> Option<PathBuf> {
                let png = if let Some(b) = bitmap.as_ref() {
                    let (w, h) = b.size();
                    png_bytes(w, h, b.rgba()).ok()?
                } else {
                    let img = decode_dib(&pixels)?;
                    png_bytes(img.width(), img.height(), img.as_raw()).ok()?
                };
                let settings = crate::config::Config::path().ok()?;
                let dir = settings.parent()?;
                std::fs::create_dir_all(dir).ok()?;
                let temp = tempfile::Builder::new()
                    .prefix("envelope-drag-")
                    .tempdir_in(dir)
                    .ok()?;
                let path = temp.path().join("Xoop.png");
                std::fs::write(&path, png).ok()?;
                *files.lock().ok()? = Some(temp);
                Some(path)
            };
            get().into_iter().collect()
        });
    }
    match item.content() {
        Some(Content::Text(text)) => DragOut::text(text),
        Some(Content::Files(paths)) => DragOut::files(paths),
        _ => DragOut::default(),
    }
}

fn tag(ui: &mut Ui<'_>, text: &str) -> Response {
    let dark = ui.theme().is_dark();
    let bg = Color::hex(if dark { 0x3a3a3a } else { 0xe5e5e5 });
    let hot = Color::hex(if dark { 0x4a4a4a } else { 0xd4d4d4 });
    let (_, r) = ui
        .row()
        .h(16)
        .min_w(0)
        .px(4)
        .center()
        .rounded(4)
        .bg(bg)
        .hover(|s| s.bg(hot))
        .children_with_response(|ui| {
            ui.text(text).truncate().text_size(11).muted();
        });
    if r.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    r
}

impl Envelope {
    fn card(&self, ui: &mut Ui<'_>, item: &Item) -> (Option<Choice>, Response, Option<usize>) {
        let t = ui.theme();
        let bg = Color::hex(if t.is_dark() { 0x1a1a1a } else { 0xf5f4f4 });
        let selected = self.nav.selected == Some(item.id);
        let mut action = None;
        let mut part = None;
        let labels = content::tags_for(ui, item);
        let width = (ui.window_size().0 - 44.).max(20.);
        let reveal = matches!(item.format, CF_HDROP | CF_DIBV5);
        let count = 4
            + usize::from(reveal)
            + if self.popup == RackPopup::Basket {
                2
            } else {
                0
            };
        let per_line = ((width + 4.) / 24.).floor().max(1.) as usize;
        // Keep row height stable when a narrow display wraps the controls.
        let lines = count.div_ceil(per_line);
        let header_height = 24. * lines as f32 - 4.;
        let show_time = !selected || 24. * count as f32 + 20. < width;
        let header = Style::row().w_fill().h(header_height).items_center().gap(4);
        let header = if selected && lines > 1 {
            header.flex_wrap()
        } else {
            header
        };
        let (_, response) = ui
            .column()
            .w_fill()
            .p(0)
            .pb(8)
            .children_with_response(|ui| {
                ui.column()
                    .w_fill()
                    .p(10)
                    .gap(0)
                    .bg(bg)
                    .rounded(8)
                    .border(1.5, if item.pinned { SUCCESS } else { bg })
                    .children(|ui| {
                        ui.container(header).children(|ui| {
                            if show_time {
                                ui.text(cards::envelope_timestamp(item.created_ms))
                                    .w_fill()
                                    .truncate()
                                    .text_size(11)
                                    .muted();
                            }
                            if selected {
                                if button(ui, IconName::Copy, "复制", 20., false) {
                                    action = Some(Choice::Copy(None));
                                }
                                if self.popup == RackPopup::Basket {
                                    if button(ui, IconName::Edit, "图片编辑", 20., false) {
                                        action = Some(Choice::Edit);
                                    }
                                    if button(ui, IconName::Layers, "贴图", 20., false) {
                                        action = Some(Choice::Pin);
                                    }
                                }
                                if reveal {
                                    // Only disk-backed captures can be located. Keep the
                                    // icon in place while the lookup runs, without exporting.
                                    let enabled =
                                        item.format == CF_HDROP || self.location(item).is_some();
                                    let hit =
                                        ui.row().size(20, 20).disabled(!enabled).children(|ui| {
                                            button(
                                                ui,
                                                IconName::Folder,
                                                "在文件夹中显示",
                                                20.,
                                                false,
                                            )
                                        });
                                    if enabled && hit {
                                        action = Some(Choice::Reveal);
                                    }
                                }
                                if button(ui, IconName::Paperclip, "晾起来", 20., false) {
                                    action = Some(Choice::Hang);
                                }
                                if button(
                                    ui,
                                    IconName::Star,
                                    if item.favorite {
                                        "取消收藏"
                                    } else {
                                        "收藏"
                                    },
                                    20.,
                                    item.favorite,
                                ) {
                                    action = Some(Choice::Favorite);
                                }
                                if button(ui, IconName::Trash, "删除", 20., false) {
                                    action = Some(Choice::Remove);
                                }
                            }
                        });
                        ui.row().h(2).children(|_| {});
                        let (line, hovered_part, body) = content::body(ui, item);
                        part = hovered_part;
                        if body.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        if line.is_some() {
                            action = Some(Choice::Copy(line));
                        } else if body.clicked() {
                            action = Some(Choice::Preview);
                        }
                        drag_out(ui, &body, || {
                            if let Some(path) = self.location(item).filter(|p| p.is_file()) {
                                DragOut::files([path.clone()])
                            } else {
                                drag(item, &self.drag_files)
                            }
                        });
                        ui.row().h(12).children(|_| {});
                        ui.row()
                            .w_fill()
                            .h(16)
                            .items_center()
                            .gap(6)
                            .children(|ui| {
                                for (name, custom) in labels {
                                    let chip = tag(ui, name);
                                    if custom && chip.secondary_clicked() {
                                        action = Some(Choice::FilterTag(name.to_owned()));
                                    } else if chip.clicked() {
                                        action = Some(Choice::Tags);
                                    }
                                }
                                if button(ui, IconName::Plus, "新增标签", 16., false) {
                                    action = Some(Choice::Tags);
                                }
                                ui.spacer();
                                if self.hovered_footer == Some(item.id)
                                    && button(
                                        ui,
                                        IconName::Pin,
                                        if item.pinned {
                                            "取消置顶"
                                        } else {
                                            "置顶"
                                        },
                                        16.,
                                        item.pinned,
                                    )
                                {
                                    action = Some(Choice::Top);
                                }
                            });
                    });
            });
        (action, response, part)
    }
}

impl Envelope {
    fn rows(&mut self, ui: &mut Ui<'_>, h: &mut History, now: Instant) -> Vec<Row> {
        let query = self.query.trim().to_lowercase();
        let mut rows = Vec::new();
        if self.popup == RackPopup::Envelope && h.watch_enabled() {
            let index = h.search_index(ui);
            let result = index.lock().unwrap_or_else(|e| e.into_inner()).search(
                &h.entries,
                h.filter,
                &query,
                now,
                h.options.auto_ocr,
            );
            if result.reset {
                self.nav.reset_rows();
            }
            self.nav.indexing = result.retry.is_some();
            if let Some(after) = result.retry {
                ui.request_repaint_after(after);
            }
            if let Some(error) = result.unavailable {
                ui.text(tr(error)).text_size(12).muted();
            }
            rows.extend(result.rows.into_iter().map(Row::Saved));
        }
        let title_match = tr("截图").to_lowercase().contains(&query);
        for (i, item) in self.shots.iter().enumerate() {
            if h.filter.includes(item)
                && (title_match || item.matches(&query))
                && (self.popup == RackPopup::Basket
                    || (!self.hidden.contains(&item.id)
                        && !self.aliases.iter().any(|(_, id)| *id == item.id)))
            {
                rows.push(Row::Shot(i));
            }
        }
        if let Some(tag) = &self.nav.tag {
            rows.retain(|r| r.item(h, self).labels().any(|(s, _)| s == tag.as_str()));
        }
        rows.sort_by_key(|r| !r.item(h, self).pinned);
        rows
    }

    fn render(&mut self, ui: &mut Ui<'_>, h: &mut History, recall_enabled: bool) -> bool {
        let now = Instant::now();
        let editing = h.windows.editing();
        let composing = !ui.input().preedit.is_empty();
        let escape = !composing && ui.take_key(Key::Escape);
        if editing && (escape || ui.input().pressed || ui.input().secondary) {
            h.windows.cancel(ui);
        } else if escape {
            if self.labels.take().is_some() || self.note.take().is_some() {
                h.windows.focus_search = true;
            } else if let Some(dialog) = &mut self.nav.dialog {
                if dialog.picker {
                    dialog.picker = false;
                } else {
                    self.nav.dialog = None;
                }
            } else if self.nav.drawer.take().is_some() {
                h.windows.focus_search = true;
            } else if self.nav.preview.is_some() {
                self.nav.clear_preview();
            } else {
                return true;
            }
            ui.request_repaint();
        }
        if h.windows.protect_focus(now) {
            self.nav.focused = !editing && ui.window_focused();
        } else if ui.window_focused() {
            self.nav.focused = true;
        } else if self.nav.focused && !ui.input().down {
            return true;
        }

        let modal =
            editing || self.nav.dialog.is_some() || self.note.is_some() || self.labels.is_some();
        let remove = self.popup == RackPopup::Basket
            && !modal
            && !composing
            && !escape
            && self.nav.selected.is_some()
            && self.query.is_empty()
            && ui.take_key(Key::Delete);
        let direction = if !modal && self.nav.drawer.is_none() {
            navigation(ui)
        } else {
            None
        };
        let moved = self.nav.pointer != ui.input().pointer;
        self.nav.pointer = ui.input().pointer;
        if ui.input().scroll != 0. {
            self.nav.scroll_until = Some(now + Duration::from_millis(170));
            self.nav.clear_preview();
        }
        if let Some(end) = self.nav.scroll_until {
            if now >= end {
                self.nav.scroll_until = None;
            } else {
                ui.request_repaint_after(end - now);
            }
        }

        let mut hovered = None;
        let mut choice = None;
        let mut preview_anchor = None;
        if !modal && self.nav.drawer.is_none() {
            self.locate_hover(ui, h);
        }
        backplate(ui, self.anchor);
        ui.column()
            .fill()
            .disabled(modal)
            .pt(21)
            .px(12)
            .pb(12)
            .gap(10)
            .children(|ui| {
                let previous = self.query.clone();
                if self.popup == RackPopup::Basket && !recall_enabled {
                    self.chips(ui, h);
                    ui.column().fill().center().gap(8).children(|ui| {
                        ui.text(tr("未启用")).text_sm().muted();
                        ui.text(format!(
                            "{} → {} → {}",
                            tr("截图"),
                            tr("通用"),
                            tr("截图历史")
                        ))
                        .text_sm()
                        .muted();
                    });
                    return;
                }
                let input = self.header(ui, h);
                if self.query != previous {
                    self.nav.reset_rows();
                }
                if let Some(which) = self.nav.drawer {
                    drawer(ui, h, &mut self.nav, which);
                    return;
                }
                if !modal && (direction.is_some() || std::mem::take(&mut h.windows.focus_search)) {
                    ui.focus(&input);
                }
                self.chips(ui, h);
                if let Some(error) = self.nav.error {
                    let danger = ui.theme().danger;
                    ui.text(tr(error)).text_size(12).text_color(danger);
                }
                let rows = self.rows(ui, h, now);
                let notice = if self.popup == RackPopup::Basket {
                    None
                } else if h.watch_failed() {
                    Some(tr("剪切板监听中断，正在重试").to_owned())
                } else {
                    None
                };
                if let Some(label) = notice {
                    if rows.is_empty() && self.query.trim().is_empty() {
                        ui.row().fill().center().children(|ui| {
                            ui.text(label).text_sm().muted().truncate();
                        });
                        return;
                    }
                    ui.text(label).text_size(12).muted().truncate();
                }
                if rows.is_empty() {
                    ui.row().fill().center().gap(6).children(|ui| {
                        if self.nav.indexing {
                            ui.spinner().size(14);
                        }
                        let label = if self.nav.indexing {
                            "正在识别图片文字…"
                        } else if self.popup == RackPopup::Envelope {
                            if (!h.watch_enabled() || h.entries.is_empty())
                                && self.shots.len() <= self.hidden.len()
                            {
                                "还没有内容"
                            } else {
                                "这个分类下还没有内容"
                            }
                        } else if self.query.trim().is_empty() {
                            "暂无历史"
                        } else {
                            "无匹配结果"
                        };
                        ui.text(tr(label)).text_size(12).muted().truncate();
                    });
                    return;
                }
                let mut selected = rows
                    .iter()
                    .position(|row| Some(row.item(h, self).id) == self.nav.selected);
                if let Some(key) = direction {
                    selected = move_to(key, selected, rows.len());
                    self.nav.selected = selected.map(|i| rows[i].item(h, self).id);
                    self.nav.reveal = 1;
                    self.nav.clear_preview();
                }
                if !modal && !composing && !escape {
                    let row = rows[selected.unwrap_or(0)];
                    if input.submitted() {
                        choice = Some((row, Choice::Copy(None)));
                    } else if ui.key_pressed(Key::F2) {
                        choice = Some((row, Choice::Tags));
                    } else if remove && selected.is_some() {
                        choice = Some((row, Choice::Remove));
                    }
                }
                let mut hover_id = None;
                let mut footer_id = None;
                let mut artwork = Vec::new();
                let list = ui
                    .list(rows.len())
                    .estimated_row_height(118.)
                    .fill()
                    .row_key(|i| rows[i].item(h, self).id)
                    .show(|ui, i| {
                        let row = rows[i];
                        let item = row.item(h, self);
                        if let Row::Saved(index) = row
                            && item.format == CF_HDROP
                        {
                            artwork.push(index);
                        }
                        let (action, card, part) = self.card(ui, item);
                        if let Some(op) = action {
                            choice = Some((row, op));
                        }
                        let r = card.rect();
                        let y = r.y + (r.h - 8.) / 2.;
                        let within = self.nav.pointer.is_some_and(|(x, y)| {
                            x >= r.x
                                && x < r.x + r.w
                                && y >= r.y.max(101.)
                                && y < r.y + r.h - 8.
                                && y < ui.window_size().1 - 12.
                        });
                        if within && !modal {
                            hover_id = Some(item.id);
                            hovered = Some((row, y, part));
                            let bottom = r.y + r.h - 8. - 10.;
                            if self
                                .nav
                                .pointer
                                .is_some_and(|(_, py)| (bottom - 16. ..=bottom).contains(&py))
                            {
                                footer_id = Some(item.id);
                            }
                        }
                        if self.nav.preview == Some(item.id) {
                            preview_anchor = Some((row, y, None));
                        }
                    });
                source::file_artwork(ui, &mut h.entries, &artwork);
                if self.hovered_footer != footer_id {
                    self.hovered_footer = footer_id;
                    ui.request_repaint();
                }
                if (moved || self.nav.scroll_until.is_some())
                    && direction.is_none()
                    && self.nav.selected != hover_id
                {
                    self.nav.selected = hover_id;
                    ui.request_repaint();
                }
                if self.nav.reveal > 0 {
                    self.nav.reveal -= 1;
                    ui.scroll_to_row(&list, selected.unwrap_or(0));
                }
            });
        categories::draw_with_shots(ui, h, &mut self.nav, Some(&mut self.shots));
        if self.note_dialog(ui) {
            return true;
        }
        self.edit_labels(ui, h);
        if let Some((row, op)) = choice
            && !modal
        {
            match self.apply(ui, h, row, op) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(_) => self.nav.error = Some("操作失败"),
            }
            // The chosen row may no longer exist, so no indices from this
            // frame may be used for a flyout after a mutation.
            hovered = None;
            preview_anchor = None;
            ui.request_repaint();
        }
        let show = if modal
            || self.note.is_some()
            || self.labels.is_some()
            || self.nav.drawer.is_some()
            || self.nav.dialog.is_some()
            || h.windows.editing()
            || ui.input().down
            || self.nav.scroll_until.is_some()
        {
            None
        } else {
            let hover = hovered.map(|(row, _, _)| row.item(h, self).id);
            let wanted = self.nav.preview_id(hover, h.options.hover);
            preview_anchor
                .or(hovered)
                .filter(|(row, _, _)| Some(row.item(h, self).id) == wanted)
        };
        match show {
            Some((Row::Shot(i), y, _)) => h
                .windows
                .preview
                .capture(ui, self.shots[i].preview.as_ref().map(|b| (b, y))),
            Some((Row::Saved(i), y, part)) => h.windows.preview.update(
                ui,
                native_owner(ui).unwrap_or_default(),
                Some((&h.entries[i], y)),
                part,
            ),
            None => h.windows.preview.update(ui, 0, None, None),
        }
        false
    }
}
