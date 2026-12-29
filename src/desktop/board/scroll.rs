//! Same CPUI window throughout capture, inspection, trimming and editing.
//! Desktop coordinates never enter the annotation history.
use super::*;
#[cfg(windows)]
mod aperture;
#[cfg(windows)]
pub(super) use aperture::Aperture;
mod layout;
mod offset;
mod paint;
mod wheel;
use crate::desktop::studio::long::Long;
use layout::{DragView, Inspect, Layout};
use offset::Offset;
pub(super) use paint::hint;
pub(in crate::desktop) use wheel::Wheel;

// The capture thread's Page owns the full pixels while the aperture is open.
// Sampling the entire document at sidebar resolution matches CapLong's
// makeImgPreview without uploading a second full-size texture every refresh.
struct Thumbnail {
    image: Bitmap,
    extent: Region,
}

impl Thumbnail {
    fn new(raw: &RgbaImage, target_width: f32) -> Self {
        let (w, h) = raw.dimensions();
        let k = (target_width.clamp(1., 1024.) / w as f32)
            .min(8192. / h as f32)
            .min(1.);
        let width = ((w as f32 * k).round() as u32).max(1);
        let height = ((h as f32 * k).round() as u32).max(1);
        let columns: Vec<_> = (0..width)
            .map(|x| ((x as f32 / k) as u32).min(w - 1) as usize * 4)
            .collect();
        let stride = w as usize * 4;
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            let at = ((y as f32 / k) as u32).min(h - 1) as usize * stride;
            let row = &raw.as_raw()[at..at + stride];
            for &x in &columns {
                pixels.extend_from_slice(&row[x..x + 4]);
            }
        }
        Self {
            image: Bitmap::from_rgba(width, height, pixels).expect("bounded thumbnail"),
            extent: Region { x: 0, y: 0, w, h },
        }
    }
}

pub(super) struct Session {
    pub area: Region,
    desktop: Region,
    inspect: Inspect,
    editing: bool,
    held: bool,
    thumbnail: Option<Thumbnail>,
    live: Long,
    excluded: bool,
    frozen_column: Option<RgbaImage>,
    offset: Option<Offset>,
    generation: u64,
    content_generation: u64,
    prepended: u32,
    previewed: Option<Instant>,
}

// Stitching runs at capture speed. While only the thumbnail is visible,
// copying and scaling the entire growing document can wait for the next
// preview. Prepending changes annotation coordinates and cannot wait.
fn preview_delay(
    last: Option<Instant>,
    now: Instant,
    live: bool,
    prepend: u32,
    pixels: u64,
) -> Option<Duration> {
    if !live || prepend != 0 {
        return None;
    }
    // Give short captures a responsive sidebar. Slow down expensive
    // resampling as the document approaches the 64 MP limit.
    let budget = match pixels {
        ..=4_000_000 => 24,
        ..=12_000_000 => 40,
        ..=32_000_000 => 72,
        _ => 130,
    };
    let remaining =
        Duration::from_millis(budget).saturating_sub(now.saturating_duration_since(last?));
    (!remaining.is_zero()).then_some(remaining)
}

impl Session {
    fn extent(&self, source: Region) -> Region {
        self.thumbnail
            .as_ref()
            .map_or(source, |preview| preview.extent)
    }
    fn desktop_view(&self, size: Point) -> View {
        View::new(size, self.desktop, false, 0.)
    }
    pub(super) fn active(&self) -> bool {
        self.live.active() || self.offset.is_some()
    }
    fn start(&mut self, _manual: Option<i16>) {
        self.editing = false;
        self.held = false;
        self.inspect.drag = None;
        self.inspect.locked_pan = None;
        self.live.run(_manual);
    }
    fn status(&self) -> &str {
        match &self.offset {
            Some(offset) => offset.status(),
            None => self.live.status(),
        }
    }
}
impl Board {
    pub(super) fn enter_capture_mode(&mut self, primary: Tool) {
        self.primary = primary;
        if primary == Tool::Record {
            self.appearance = self.video_appearance;
        }
        self.tool = Tool::Move;
        self.focused.clear();
        self.number = None;
        self.drag = None;
        self.toolbar = None;
        self.show_cursor = false;
        self.selection_style = SelectionStyle::default();
        self.selection_dirty = false;
        self.info.set(None);
        self.last_click = None;
        self.scan = Default::default();
    }
    pub(super) fn scroll_editing(&self) -> bool {
        self.scroll.as_ref().is_some_and(|s| s.editing)
    }
    pub(super) fn scrolling(&self) -> bool {
        self.scroll
            .as_ref()
            .is_some_and(|s| s.offset.as_ref().map_or_else(|| s.live.auto(), |o| o.auto))
    }
    pub(super) fn toolbar_anchor(&self, size: Point, height: f32) -> Rect {
        if let Some(session) = &self.scroll {
            session.desktop_view(size).rect(session.area)
        } else {
            View::new(size, self.full(), self.file, height)
                .rect(self.selected.unwrap_or(self.full()))
        }
    }
    pub(super) fn begin_scroll(&mut self, edit: bool, manual: Option<i16>) {
        let Some(area) = self.selected else { return };
        if self.scroll.is_some() {
            return;
        }
        let Some(rect) = self.screen_rect() else {
            return;
        };
        // The wheel may already have moved the application. Seed the manual
        // stitch directly from the pre-selection frame, before any overlays.
        let pixels = if manual.is_some() {
            self.original_crop(area)
        } else {
            self.render(area)
        };
        let desktop = self.full();
        let excluded = self.mounted != 0 && capture::exclude_overlay(self.mounted as _);
        // X11 and older Windows compositors cannot exclude the dimming mask.
        // Retain only the selected column for offset on these platforms.
        let frozen_column = (!excluded && area.h < desktop.h).then(|| {
            self.original_crop(Region {
                y: 0,
                h: desktop.h,
                ..area
            })
        });
        self.source =
            Bitmap::from_rgba(area.w, area.h, pixels.as_raw().clone()).expect("validated crop");
        self.enter_capture_mode(Tool::Long);
        self.selected = Some(self.full());
        self.edits.clear();
        self.redo.clear();
        self.watermark = Default::default();
        self.filters = Default::default();
        let mut session = Session {
            area,
            desktop,
            inspect: Inspect::default(),
            editing: edit,
            held: false,
            thumbnail: None,
            live: Long::new(rect, pixels),
            excluded,
            frozen_column,
            offset: None,
            generation: 0,
            content_generation: 0,
            prepended: 0,
            previewed: None,
        };
        if !edit {
            session.start(manual);
        } else {
            session.live.pause();
        }
        self.scroll = Some(Box::new(session));
    }
    fn thumbnail_safe(&self) -> bool {
        !self
            .marks()
            .any(|m| m.tool.filter() || m.is_lens() || m.tool == Tool::Highlight)
            && self.tool != Tool::Patina
    }
    fn adopt_page(&mut self, mut ui: Option<&mut Ui<'_>>) {
        let thumbnail_safe = self.thumbnail_safe();
        let Some(s) = self.scroll.as_mut() else {
            return;
        };
        // A preview hold, editing and every output command need exact source
        // pixels. Existing annotations can reference source data (filters and
        // magnification); preserve that path if a user resumes after editing.
        let live_preview = ui.is_some() && s.active() && !s.held && !s.editing && thumbnail_safe;
        let need_full = !live_preview && s.thumbnail.is_some();
        if s.generation == s.live.generation && !need_full {
            return;
        }
        if s.content_generation == s.live.content_generation && !need_full {
            // Moving within existing rows only repositions the preview.
            s.generation = s.live.generation;
            s.inspect.top = s.live.page().viewport() as f32;
            return;
        }
        let now = Instant::now();
        let prepend = s.live.prepended.saturating_sub(s.prepended);
        if let Some(ui) = ui.as_deref_mut()
            && let Some(delay) = preview_delay(
                s.previewed,
                now,
                s.active() && !s.held,
                prepend,
                (s.live.page().image.as_raw().len() / 4) as u64,
            )
        {
            ui.request_repaint_after(delay);
            return;
        }
        s.previewed = Some(now);
        s.generation = s.live.generation;
        s.content_generation = s.live.content_generation;
        s.prepended = s.live.prepended;
        let image = &s.live.page().image;
        let (w, h) = image.dimensions();
        let dy = prepend as f32;
        if dy > 0. {
            let shift = |m: &mut Mark| {
                for (_, y) in &mut m.points {
                    *y += dy;
                }
            };
            for edit in self.edits.iter_mut().chain(&mut self.redo) {
                match edit {
                    Edit::Mark(m) | Edit::Rubbed(m) | Edit::Change(_, m) => shift(m),
                    Edit::Paste(_, marks) => marks.iter_mut().for_each(shift),
                    Edit::Transform(marks) => marks.iter_mut().for_each(|(_, m)| shift(m)),
                    _ => (),
                }
            }
        }
        if h < self.source.size().1 {
            s.inspect = Inspect::default();
            self.focused.clear();
            self.edits.clear();
            self.redo.clear();
            self.watermark = Default::default();
        }
        s.inspect.top = s.live.page().viewport() as f32;
        if live_preview && let Some(ui) = ui {
            let size = ui.window_size();
            let area = s.desktop_view(size).rect(s.area);
            let scale = self.dock.screen(size, false, area).scale * ui.scale_factor();
            s.thumbnail = Some(Thumbnail::new(image, 210. * scale));
        } else {
            s.thumbnail = None;
            self.source = Bitmap::from_rgba(w, h, image.as_raw().clone()).expect("validated page");
            self.selected = Some(Region { x: 0, y: 0, w, h });
            self.filters = Default::default();
        }
    }
    pub(super) fn hold_scroll(&mut self) {
        self.finish_offset(false);
        if let Some(s) = self.scroll.as_mut() {
            s.live.pause();
            self.adopt_page(None);
        }
    }
    pub(super) fn edit_scroll(&mut self) {
        if self.scroll.is_none() {
            self.begin_scroll(true, None);
            return;
        }
        self.hold_scroll();
        self.commit_text();
        self.finish_watermark();
        self.focused.clear();
        self.tool = Tool::Move;
        self.toolbar = None;
        self.info.set(None);
        self.palette = false;
        self.ocr_menu = false;
        self.tool_picker = None;
        self.drag = None;
        if let Some(s) = self.scroll.as_mut() {
            s.editing = !s.editing;
            s.inspect.drag = None;
            s.inspect.locked_pan = None;
        }
    }
    pub(super) fn toggle_scroll(&mut self) {
        if let Some(offset) = self.scroll.as_mut().and_then(|s| s.offset.as_mut()) {
            offset.toggle();
        } else if self.scroll.is_none() {
            self.begin_scroll(false, None);
        } else if self.scrolling() {
            self.hold_scroll();
        } else if let Some(s) = self.scroll.as_mut()
            && !s.editing
        {
            s.start(None);
        }
    }
    pub(super) fn scroll_crop(&self) -> Region {
        self.scroll.as_ref().unwrap().inspect.crop(self.full())
    }
    pub(super) fn scroll_image(&self) -> RgbaImage {
        self.render(self.scroll_crop())
    }
    pub(in crate::desktop) fn session_key(&mut self, a: Action) -> bool {
        // A selected recorder uses its configured Record binding. The
        // global Video action must not revive a cleared or rebound shortcut.
        if self.primary != Tool::Long || self.selected.is_none() {
            return false;
        }
        match a {
            Action::Capture if !self.scroll_editing() => self.toggle_scroll(),
            Action::Long | Action::Demo => self.edit_scroll(),
            _ => return false,
        }
        true
    }
    pub(super) fn scroll_layout(&self, size: Point, bar: &Toolbar) -> Layout {
        let s = self.scroll.as_ref().unwrap();
        let desktop = s.desktop_view(size);
        let main = desktop.rect(s.area);
        s.inspect.layout(
            main,
            bar.panel,
            self.dock.screen(size, false, main),
            s.extent(self.full()),
            desktop.scale,
        )
    }
    pub(super) fn scroll_ui(&mut self, ui: &mut Ui<'_>) -> Option<Output> {
        let size = ui.window_size();
        if size.0 < 1. || size.1 < 1. {
            return None;
        }
        let bar = Toolbar::new(self, size);
        let geo = self.scroll_layout(size, &bar);
        let desktop = self.scroll.as_ref().unwrap().desktop_view(size);
        let ptr = self.pointer(ui, desktop);
        let edit = self.scroll_editing();
        let input = ui.input();
        let over_bar = ptr.is_some_and(|p| bar.contains(p));
        // Inspect the newest page on the very first hover, click or wheel
        // over the preview. Its height can change when a frame is adopted.
        let geo = if !over_bar
            && ptr.is_some_and(|p| geo.hit_side(p, edit))
            && self
                .scroll
                .as_ref()
                .is_some_and(|s| s.thumbnail.is_some() || s.generation != s.live.generation)
        {
            self.adopt_page(None);
            self.scroll_layout(size, &bar)
        } else {
            geo
        };
        let on_side = ptr.is_some_and(|p| geo.hit_side(p, edit)) && !over_bar;
        let on_main = ptr.is_some_and(|p| inside(geo.main, p)) && !over_bar && !on_side;
        let full = self.full();
        let pan_allowed = on_side
            || !edit
            || self.tool == Tool::Move
                && !ptr.is_some_and(|at| {
                    self.marks()
                        .any(|m| m.touches(geo.page.pixel(at), 6. / geo.page.scale.0))
                });
        let s = self.scroll.as_mut().unwrap();
        let mut handled = false;
        let mut quit = false;
        if input.secondary
            && self.drag.is_none()
            && self.text.is_none()
            && self.focused.is_empty()
            && self.tool == Tool::Move
            && !self.palette
            && self.number.is_none()
        {
            if edit {
                self.edit_scroll();
                handled = true;
            } else {
                quit = true;
            }
        } else if ui.key_pressed(Key::Space)
            && !edit
            && self.drag.is_none()
            && s.inspect.drag.is_none()
        {
            self.toggle_scroll();
            handled = true;
        } else if !on_side
            && s.offset.is_some()
            && self.drag.is_none()
            && s.inspect.drag.is_none()
            && let Some(delta) = self.scroll_wheel.delta
        {
            self.scroll_offset_wheel(delta);
            handled = true;
        } else if !over_bar
            && self.drag.is_none()
            && s.inspect.drag.is_none()
            && (on_side || on_main)
            && let Some(delta) = self.scroll_wheel.delta
        {
            if on_main && !edit {
                s.start(Some(delta));
            } else {
                let step = if on_side {
                    9.6 / geo.preview.scale.1
                } else {
                    0.8 * geo.main.h / geo.page.scale.1
                };
                s.inspect.top = (s.inspect.top + Wheel::pan_steps(delta) * step).clamp(0., geo.max);
            }
            handled = true;
        } else if self.drag.is_none() {
            if let Some(pos) = ptr
                && input.pressed
                && !over_bar
                && self.text.is_none()
                && !self.palette
                && pan_allowed
            {
                s.inspect.drag = s.inspect.hit(pos, geo, full, edit, s.active());
                if matches!(s.inspect.drag, Some(DragView::Trim(_, _, true))) {
                    s.inspect.locked_pan = Some(geo.side.y - geo.preview.bounds.y);
                }
            }
            if s.inspect.drag.is_some() {
                if let Some(pos) = ptr
                    && (input.down || input.released || input.pressed)
                {
                    s.inspect.update(pos, geo, full);
                }
                // A captured drag can end outside the virtual desktop.
                if input.released || input.cancel || !input.down && !input.pressed {
                    s.inspect.drag = None;
                    s.inspect.locked_pan = None;
                }
                handled = true;
            }
        }
        if quit {
            return Some(Output::Cancel);
        }
        if !handled {
            let at =
                ptr.filter(|_| over_bar || edit && on_main || self.drag.is_some() || self.palette);
            if let Some(out) = self.handle(ui, geo.page, &bar, at) {
                return Some(out);
            }
        } else {
            ui.request_repaint();
        }
        self.tick_scroll_offset(ui, on_side || self.drag.is_some());
        self.paint_scroll_frame(ui)
    }
}

#[cfg(test)]
mod tests;
