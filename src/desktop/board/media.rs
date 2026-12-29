//! ToolSub's snapshot album and demo recorder. A live session owns
//! its own edit stack. Only the displayed page is swapped into the editor.
use super::*;
use cpui::{FileDialog, FileDialogOutcome, Shortcut};
use std::path::PathBuf;
#[cfg(windows)]
mod audio;
mod frame;
mod panel;
#[cfg(any(windows, test))]
mod surface;
mod video;
pub(super) use video::Control;
mod record;
use panel::{Action as Button, Layout};

const DIALOG: &str = "xoop-demo-export";
const MAX_STORAGE: usize = 512 << 20;

struct Scene {
    source: Bitmap,
    live: bool,
    edits: Vec<Edit>,
    redo: Vec<Edit>,
    watermark: watermark::Style,
}
struct Page {
    scene: Scene,
    thumb: Bitmap,
}

#[derive(Default)]
pub(super) struct State {
    #[cfg(windows)]
    surface: surface::Surface,
    #[cfg(target_os = "linux")]
    input_region: Option<(usize, Vec<[u32; 4]>)>,
    hud: crate::desktop::presenter::Hud,
    pages: Vec<Page>,
    selected: Option<usize>,
    dirty: bool,
    panel: Option<Tool>,
    layout: Option<Layout>,
    first_row: usize,
    press: Option<(Button, Point)>,
    moving: bool,
    scroll_after: Option<Instant>,
    pub(super) confirm: bool,
    pub(super) confirm_capture: bool,
    discard_recording: bool,
    resume_through: bool,
    pub(super) exit: bool,
    dialog: bool,
    album: Option<crate::desktop::studio::picture::Album>,
    pub(super) system: bool,
    mic: bool,
    mic_disabled: bool,
    through_on_start: bool,
    auto_through: bool,
    pub(super) grip_origin: Option<Point>,
    pub(super) grip_moved: bool,
    include_toolbar: bool,
    pub(super) gif: bool,
    pub(super) gif_format: crate::desktop::AnimationFormat,
    format_preference: Option<(bool, crate::desktop::AnimationFormat)>,
    format_pending: bool,
    pub(super) still: crate::desktop::StillFormat,
    quality: Option<[capture::Quality; 2]>,
    #[cfg(unix)]
    preparing: Option<record::Preparing>,
    rec: Option<record::Recording>,
    closing: Option<record::Closing>,
    export: Option<record::Movie>,
    writing: Option<std::thread::JoinHandle<Result<PathBuf>>>,
    saving_since: Option<Instant>,
    published: Option<PathBuf>,
    toggle_requested: bool,
    queued: Option<Button>,
    pub(super) frame: Option<(Region, Bitmap)>,
}
impl State {
    pub(super) fn configure(&mut self, cfg: &crate::desktop::ToolsConfig) {
        self.still = cfg.still;
        // A toolbar toggle belongs to this session. Only an actual change
        // of the saved format should override it, never a color or FPS edit.
        let format = (!cfg.mp4, cfg.gif_format);
        if self.format_preference != Some(format) {
            self.format_preference = Some(format);
            self.format_pending = true;
        }
        self.hud.side = match cfg.video_key_overlay {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        self.mic_disabled = cfg.video_mic_disabled;
        if !self.recording() {
            self.apply_start_options();
        }
        self.through_on_start = cfg.video_through;
        self.include_toolbar = !cfg.video_exclude_toolbar;
        self.quality = Some([
            capture::Quality::configured(cfg),
            capture::Quality::animation(cfg.gif_quality, cfg.gif_fps),
        ]);
    }
    fn apply_start_options(&mut self) {
        // Both the duration limit and the toolbar describe the active
        // writer, even during a pause. Switch only between recordings.
        if std::mem::take(&mut self.format_pending)
            && let Some(format) = self.format_preference
        {
            (self.gif, self.gif_format) = format;
        }
        self.mic &= !self.mic_disabled;
    }
    fn quality(&self) -> capture::Quality {
        self.quality.unwrap_or_else(|| {
            [
                capture::Quality::video(4, 0),
                capture::Quality::animation(1, 1),
            ]
        })[usize::from(self.gif)]
    }
    pub(super) fn selected(&self, tool: Tool) -> bool {
        self.panel == Some(tool)
            || match tool {
                Tool::Snapshot => self.snapshot_active(),
                Tool::Record => self.recording(),
                _ => false,
            }
    }
    pub(super) fn snapshot_active(&self) -> bool {
        self.selected.is_some()
    }
    pub(super) fn blocks_through(&self) -> bool {
        self.snapshot_active() || self.modal()
    }
    pub(super) fn modal(&self) -> bool {
        self.confirm || self.dialog
    }
    #[cfg(target_os = "linux")]
    pub(super) fn hide_toolbar(&self) -> bool {
        !self.include_toolbar && self.recording() && !self.paused() && !self.modal()
    }
    pub(super) fn recording(&self) -> bool {
        self.rec.is_some()
    }
    pub(super) fn finalizing(&self) -> bool {
        self.closing.is_some() || self.export.is_some() || self.writing.is_some()
    }
    pub(super) fn panel_open(&self) -> bool {
        self.panel.is_some() || self.modal()
    }
    pub(super) fn contains(&self, pos: Point, _: Point) -> bool {
        self.confirm
            || self.dialog
            || self.press.is_some()
            || self.layout.as_ref().is_some_and(|l| inside(l.area, pos))
    }
    fn close_panel(&mut self) {
        self.panel = None;
        self.layout = None;
        self.press = None;
        self.scroll_after = None;
        self.moving = false;
    }
    fn reorder(&mut self, from: usize, to: usize) {
        if from == to || from >= self.pages.len() || to >= self.pages.len() {
            return;
        }
        let item = self.pages.remove(from);
        self.pages.insert(to, item);
        self.selected = self.selected.map(|i| {
            if i == from {
                to
            } else if from < i && i <= to {
                i - 1
            } else if to <= i && i < from {
                i + 1
            } else {
                i
            }
        });
        self.dirty = true;
    }
    fn disabled(&self, action: Button) -> bool {
        match action {
            Button::Delete => !self.snapshot_active(),
            Button::Save => self.pages.is_empty(),
            Button::Mic if self.mic_disabled => true,
            Button::Mic | Button::Audio => self.recording() || self.gif,
            Button::Gif => self.recording(),
            Button::Done | Button::Discard | Button::SaveVideo => !self.recording(),
            _ => false,
        }
    }
    fn paused(&self) -> bool {
        self.rec.as_ref().is_some_and(|r| r.paused())
    }
    pub(super) fn elapsed(&self) -> u64 {
        self.rec.as_ref().map_or(0, |r| r.elapsed().as_secs())
    }
}

impl Board {
    // When a page is selected its slot holds the live scene. Swap back before
    // switching so undo/redo and in-progress edits never leak between pages.
    fn swap_scene(&mut self, i: usize) {
        use std::mem::swap;
        self.commit_text();
        self.finish_watermark();
        self.focused.clear();
        self.group_angle = 0.;
        self.drag = None;
        self.last_click = None;
        let s = &mut self.media.pages[i].scene;
        swap(&mut s.source, &mut self.source);
        swap(&mut s.live, &mut self.live);
        swap(&mut s.edits, &mut self.edits);
        swap(&mut s.redo, &mut self.redo);
        swap(&mut s.watermark, &mut self.watermark.style);
    }
    fn suspend_through(&mut self) {
        self.media.resume_through |= self.dock.through;
        self.stop_through();
    }
    fn restore_through(&mut self) {
        if !self.media.blocks_through() && std::mem::take(&mut self.media.resume_through) {
            self.dock.through = true;
        }
    }
    pub(in crate::desktop) fn sync_key_window(&mut self, app: &mut cpui::AppControl<'_>) {
        self.media.hud.sync(app);
    }
    pub(in crate::desktop) fn key_window_ui(&mut self, ui: &mut Ui<'_>) {
        self.media.hud.ui(ui);
    }
    #[cfg(target_os = "linux")]
    pub(super) fn paint_recording_keys(&self, ui: &mut Ui<'_>, view: View) {
        if let Some((frame, (x, y))) = self.media.hud.canvas_tile() {
            let (left, top) = view.screen(((x - self.origin.0) as f32, (y - self.origin.1) as f32));
            let (w, h) = frame.size();
            let (w, h) = (w as f32 * view.scale.0, h as f32 * view.scale.1);
            ui.container(Style::row().absolute().left(left).top(top).size(w, h))
                .children(|ui| {
                    ui.image(frame).size(w, h);
                });
        }
    }
    pub(super) fn media_live(&mut self) {
        if let Some(i) = self.media.selected.take() {
            self.swap_scene(i);
            self.restore_through();
        }
    }
    fn select_snapshot(&mut self, i: usize) {
        if i >= self.media.pages.len() {
            return;
        }
        let toggle = self.media.selected == Some(i);
        self.media_live();
        if !toggle {
            self.stop_presentation();
            self.suspend_through();
            self.swap_scene(i);
            self.media.selected = Some(i);
        }
    }
    fn create_snapshot(&mut self) {
        let bytes = self.source.rgba().len();
        if bytes.saturating_mul(self.media.pages.len() + 1) > MAX_STORAGE
            && !self.media.pages.is_empty()
        {
            self.copy_error = Some(tr("快照数量已达上限").into());
            return;
        }
        self.commit_text();
        self.finish_watermark();
        if !self.media.snapshot_active() && self.demo_snapshot().is_none() {
            return;
        }
        let thumb = panel::card_image(&self.source);
        let scene = Scene {
            source: self.source.clone(),
            live: false,
            edits: self.marks().cloned().map(Edit::Mark).collect(),
            redo: vec![],
            watermark: self.watermark.style.clone(),
        };
        self.media.pages.push(Page { scene, thumb });
        self.media.dirty = true;
        self.media.first_row = self.media.pages.len().div_ceil(5).saturating_sub(3);
    }
    fn snapshot_dialog(&mut self, ui: &mut Ui<'_>) {
        if self.media.pages.is_empty() {
            return;
        }
        match crate::desktop::studio::picture::choose_album(ui, self.media.still) {
            Ok(rx) => {
                self.suspend_through();
                self.media.album = Some(rx);
                self.media.dialog = true;
            }
            Err(_) => self.copy_error = Some(tr("操作失败").into()),
        }
    }
    fn save_snapshots(
        &mut self,
        path: &std::path::Path,
        format: crate::desktop::StillFormat,
    ) -> Result<()> {
        let prefix = path.file_stem().context("未找到保存目录")?;
        let mut files = vec![];
        for i in 1..=self.media.pages.len() {
            let mut name = prefix.to_os_string();
            name.push(format!("-{i}.{}", format.extension()));
            let target = path.with_file_name(name);
            ensure!(!target.try_exists()?, "操作失败");
            files.push(target);
        }
        let selected = self.media.selected;
        self.media_live();
        for (i, file) in files.iter().enumerate() {
            self.swap_scene(i);
            let image = self.render_content(self.full());
            self.swap_scene(i);
            if let Err(e) = format.save(file, &image, false) {
                if let Some(index) = selected {
                    self.select_snapshot(index);
                }
                return Err(e);
            }
        }
        if let Some(index) = selected {
            self.select_snapshot(index);
        }
        self.media.dirty = false;
        Ok(())
    }
    pub(super) fn media_command(&mut self, tool: Tool) -> bool {
        if !self.demo {
            return false;
        }
        if matches!(tool, Tool::Record | Tool::Snapshot) {
            let close = self.media.panel == Some(tool);
            self.media.close_panel();
            if !close {
                self.media.panel = Some(tool);
            }
            true
        } else if tool == Tool::Cancel && self.media.dirty && !self.media.pages.is_empty() {
            self.suspend_through();
            self.media.confirm = true;
            self.media.press = None;
            true
        } else {
            if tool.annotation()
                || matches!(tool, Tool::Whiteboard | Tool::Laser | Tool::ClearCanvas)
            {
                self.media.close_panel();
            }
            if self.media.snapshot_active() && matches!(tool, Tool::Undo | Tool::ClearCanvas) {
                self.media.dirty = true;
            }
            false
        }
    }
    pub(super) fn dispatch_demo_keys(&mut self, ui: &mut Ui<'_>, keys: u16) {
        use crate::desktop::DemoKey;
        if self.media.confirm || self.media.dialog {
            return;
        }
        for key in DemoKey::ALL {
            if keys & (1 << key as usize) == 0 {
                continue;
            }
            match key {
                DemoKey::Toolbar => {
                    self.toggle_demo_bar();
                }
                DemoKey::Through if !self.demo => {
                    self.video_command(Tool::Through);
                }
                DemoKey::Record if !self.demo => {
                    self.video_command(Tool::Record);
                }
                DemoKey::Through => self.demo_through(),
                DemoKey::Record => self.media.toggle_requested = true,
                DemoKey::Magnifier => self.laser.toggle_magnifier(),
                DemoKey::Snapshot => self.media_action(ui, Button::New),
                DemoKey::Mic => self.media_action(ui, Button::Mic),
                DemoKey::Audio => self.media_action(ui, Button::Audio),
                DemoKey::Gif => self.media_action(ui, Button::Gif),
                DemoKey::ScrollOffset => self.toggle_scroll_offset(),
            }
        }
        ui.request_repaint();
    }

    pub(in crate::desktop) fn take_demo_recording(&mut self) -> Option<PathBuf> {
        if self.media.published.is_some() {
            self.media.saving_since = None;
        }
        self.media.published.take()
    }
    pub(in crate::desktop) fn recording_save_started(&self) -> Option<Instant> {
        self.media.saving_since
    }
    fn media_action(&mut self, ui: &mut Ui<'_>, action: Button) {
        if self.media.disabled(action) {
            return;
        }
        match action {
            Button::New => self.create_snapshot(),
            Button::Cell(i) => self.select_snapshot(i),
            Button::Delete => {
                if let Some(i) = self.media.selected {
                    self.media_live();
                    self.media.pages.remove(i);
                    self.media.dirty = !self.media.pages.is_empty();
                }
            }
            Button::Save => self.snapshot_dialog(ui),
            Button::Stay => {
                self.media.press = None;
                self.media.confirm = false;
                self.media.confirm_capture = false;
                self.media.discard_recording = false;
                self.restore_through();
            }
            Button::Leave if self.media.discard_recording => {
                self.media.confirm = false;
                self.media.discard_recording = false;
                if self.media.recording() {
                    self.media_action(ui, Button::Discard);
                }
            }
            Button::Leave => self.media.exit = true,
            Button::Mic => self.media.mic ^= true,
            Button::Audio => self.media.system ^= true,
            Button::Gif => self.media.gif ^= true,
            _ => {
                if self.record_action(ui, action).is_err() {
                    self.copy_error = Some(tr("录屏启动失败").into());
                }
            }
        }
        ui.request_repaint();
    }
    pub(in crate::desktop) fn capture_prompt(&self) -> Option<Rect> {
        if !self.media.confirm_capture {
            return None;
        }
        self.media.layout.as_ref().map(|layout| layout.area)
    }

    // The OCR result can still own keyboard focus when the user clicks ×.
    pub(in crate::desktop) fn confirmation_key(&mut self, ui: &mut Ui<'_>) -> bool {
        if ui.key_pressed(Key::Escape) {
            self.media_action(ui, Button::Stay);
        } else if ui.key_pressed(Key::Enter) {
            self.media_action(ui, Button::Leave);
        } else {
            return false;
        }
        true
    }

    pub(super) fn media_input(
        &mut self,
        ui: &mut Ui<'_>,
        bar: &Toolbar,
        pos: Option<Point>,
    ) -> bool {
        if self.primary == Tool::Record {
            if ui.input().pressed {
                self.media.grip_origin = pos.filter(|p| bar.hit(*p) == Some(Tool::Grip));
                self.media.grip_moved = false;
            }
            if let (Some(a), Some(b)) = (self.media.grip_origin, pos) {
                self.media.grip_moved |= a != b;
            }
            if ui.input().released || ui.input().cancel {
                self.media.grip_origin = None;
            }
            self.watch_dock(ui, bar, pos);
        }
        self.poll_recording(ui);
        if self.media.dialog {
            if let Some(rx) = &self.media.album {
                use std::sync::mpsc::TryRecvError;
                let result = match rx.try_recv() {
                    Ok(choice) => choice,
                    Err(TryRecvError::Empty) => return true,
                    Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("操作失败")),
                };
                self.media.album = None;
                self.media.dialog = false;
                self.restore_through();
                if result
                    .and_then(|choice| match choice {
                        Some((path, format)) => self.save_snapshots(&path, format),
                        None => Ok(()),
                    })
                    .is_err()
                {
                    self.copy_error = Some(tr("操作失败").into());
                }
                ui.request_repaint();
                return true;
            }
            if let Some(outcome) = ui.file_dialog_outcome(DIALOG) {
                self.media.dialog = false;
                self.restore_through();
                {
                    let path = match outcome {
                        FileDialogOutcome::Chosen(paths) => paths.first().cloned(),
                        _ => None,
                    };
                    let result = if let Some(movie) = self.media.export.take() {
                        self.publish_recording(movie, path, ui.waker())
                    } else {
                        Ok(())
                    };
                    if result.is_err() {
                        self.media.saving_since = None;
                        self.copy_error = Some(tr("操作失败").into());
                    }
                }
            }
            return true;
        }
        if self.media.finalizing() {
            return true;
        }
        if self.media.confirm {
            if self.confirmation_key(ui) {
                return true;
            }
        } else {
            if std::mem::take(&mut self.media.toggle_requested) {
                self.close_whiteboard_panel();
                self.media.panel = Some(Tool::Record);
                self.media_action(ui, Button::Play);
                return true;
            }
            if self.media.panel == Some(Tool::Snapshot)
                && !self.media.pages.is_empty()
                && ui.shortcut_pressed(Shortcut::command('s'))
            {
                self.snapshot_dialog(ui);
                return true;
            }
            if self.media.snapshot_active()
                && (ui.input().pressed
                    && pos.is_some_and(|p| {
                        !bar.contains(p) && !self.media.contains(p, ui.window_size())
                    })
                    || !ui.input().text.is_empty()
                    || ui.key_pressed(Key::Delete)
                    || ui.shortcut_pressed(Shortcut::command('z')))
            {
                self.media.dirty = true;
            }
        }
        if self.drag.is_some() && !self.media.confirm {
            return false;
        }
        self.media.layout = Layout::new(self, bar, ui.window_size(), ui.font_system());
        let Some(layout) = &self.media.layout else {
            return self.media.confirm;
        };
        let over = pos.is_some_and(|p| inside(layout.area, p));
        if over && ui.input().scroll != 0. && self.media.panel == Some(Tool::Snapshot) {
            let max = self.media.pages.len().div_ceil(5).saturating_sub(3);
            self.media.first_row = self
                .media
                .first_row
                .saturating_add_signed(if ui.input().scroll < 0. { -1 } else { 1 })
                .min(max);
            ui.request_repaint();
        }
        let hit = pos.and_then(|p| layout.hit(p));
        if over {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if ui.input().pressed
            && let Some(a) = hit
            && !self.media.disabled(a)
        {
            self.media.press = Some((a, pos.unwrap()));
        }
        if let Some((action, start)) = self.media.press {
            if ui.input().cancel || ui.input().secondary {
                self.media.moving = false;
                self.media.press = None;
                self.media.scroll_after = None;
                return true;
            }
            if let Button::Cell(_) = action
                && let Some(p) = pos
                && (p.0 - start.0).abs() + (p.1 - start.1).abs() >= 5.
            {
                self.media.moving = true;
            }
            if self.media.moving && ui.input().down && !ui.input().released {
                let step = pos.map_or(0, |p| layout.scroll_step(p));
                if step != 0 {
                    let now = Instant::now();
                    let max = self.media.pages.len().div_ceil(5).saturating_sub(3);
                    let next = self.media.first_row.saturating_add_signed(step).min(max);
                    if next != self.media.first_row {
                        if self.media.scroll_after.is_none_or(|t| t <= now) {
                            self.media.first_row = next;
                            self.media.scroll_after = Some(now + Duration::from_millis(150));
                        }
                        if let Some(deadline) = self.media.scroll_after {
                            ui.request_repaint_after(deadline.saturating_duration_since(now));
                        }
                    }
                } else {
                    self.media.scroll_after = None;
                }
            }
            if ui.input().released || !ui.input().down && !ui.input().pressed {
                self.media.press = None;
                self.media.scroll_after = None;
                if std::mem::take(&mut self.media.moving) {
                    if ui.input().released
                        && let Button::Cell(from) = action
                        && let Some((slot, _)) = pos.and_then(|p| layout.insertion(p))
                    {
                        // Before/after is decided by the midpoint of each card.
                        self.media.reorder(from, slot - usize::from(slot > from));
                    }
                } else if ui.input().released && hit == Some(action) {
                    self.media_action(ui, action);
                }
                ui.request_repaint();
            }
            return true;
        }
        over || self.media.confirm
    }
    pub(super) fn layout_media(&mut self, ui: &Ui<'_>, bar: &Toolbar) {
        if !self.media.panel_open() {
            self.media.layout = None;
            return;
        }
        self.media.layout = Layout::new(self, bar, ui.window_size(), ui.font_system());
    }

    pub(in crate::desktop) fn media_paint(&self, ui: &mut Ui<'_>, pos: Option<Point>) {
        if let Some(l) = &self.media.layout {
            let dark = self.appearance.dark(ui.theme().is_dark());
            l.draw(ui, &self.media, pos, dark);
        }
    }
}

#[cfg(test)]
mod tests;
