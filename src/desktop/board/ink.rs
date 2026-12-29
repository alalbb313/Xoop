//! Draw on a transparent surface exactly covering the recording rectangle.
//! The recorder sees normal composited pixels, while controls live on a
//! separate, capture-excluded window. Both encoders use the same surface.
use super::*;

const TOOLS: [Tool; 8] = [
    Tool::Cursor,
    Tool::Pen,
    Tool::Marker,
    Tool::Arrow,
    Tool::Box,
    Tool::Ellipse,
    Tool::Line,
    Tool::Undo,
];

pub(crate) struct Ink {
    rect: [i32; 4],
    tool: Tool,
    color: palette::Tone,
    marker_percent: u8,
    pending_rgb: Option<u32>,
    strokes: Vec<Mark>,
    pending: Option<Mark>,
    track: motion::Track,
    mounted: usize,
    #[cfg(windows)]
    panel: usize,
}

impl Ink {
    pub fn new(rect: [i32; 4], style: crate::desktop::ToolbarStyle) -> Self {
        Self {
            rect,
            tool: Tool::Cursor,
            color: palette::Tone::initial(style),
            marker_percent: style.initial.info(12).1 as u8,
            pending_rgb: None,
            strokes: Vec::new(),
            pending: None,
            track: motion::Track::default(),
            mounted: 0,
            #[cfg(windows)]
            panel: 0,
        }
    }

    pub fn rect(&self) -> [i32; 4] {
        self.rect
    }

    pub(in crate::desktop) fn take_tool_color(&mut self) -> Option<u32> {
        self.pending_rgb.take()
    }

    fn tone(&self) -> palette::Tone {
        let mut tone = self.color;
        if self.tool == Tool::Marker {
            tone.percent = self.marker_percent;
        }
        tone
    }

    pub fn active(&self) -> bool {
        self.tool != Tool::Cursor
    }

    fn select(&mut self, tool: Tool) {
        self.pending = None;
        match tool {
            Tool::Undo => {
                self.strokes.pop();
            }
            Tool::Eraser => self.strokes.clear(),
            Tool::Ink(i) => {
                self.color.rgb = COLORS[i as usize % COLORS.len()];
                self.pending_rgb = Some(self.color.rgb);
            }
            _ if TOOLS.contains(&tool) => self.tool = tool,
            _ => {}
        }
    }

    fn begin(&mut self, p: Point) {
        if self.active() {
            self.pending = Some(Mark {
                style: Default::default(),
                tool: self.tool,
                color: self.color.rgb,
                opacity: Some(self.tone().alpha()),
                ticks: Vec::new(),
                seed: 0,
                points: vec![p],
                width: 3.,
                angle: 0.,
                label: String::new(),
                type_style: Default::default(),
                highlight: Default::default(),
            });
        }
    }

    fn finish(&mut self) {
        if let Some(mark) = self.pending.take() {
            let mut size =
                self.strokes.iter().map(|m| m.points.len()).sum::<usize>() + mark.points.len();
            while self.strokes.len() >= MAX_EDITS || size > MAX_VERTICES {
                size -= self.strokes.remove(0).points.len();
            }
            self.strokes.push(mark);
        }
    }

    // True when a drawing tool first needs the overlay.
    pub fn controls(&mut self, ui: &mut Ui<'_>) -> bool {
        #[cfg(windows)]
        if let Some(hwnd) = crate::desktop::window_hwnd(ui) {
            self.panel = hwnd as usize;
        }
        let dark = ui.theme().is_dark();
        let mut clicked = None;
        ui.row().gap(3).children(|ui| {
            for tool in TOOLS.into_iter().chain([Tool::Eraser]) {
                let active = tool == self.tool;
                let label = if tool == Tool::Eraser {
                    tr("清空")
                } else {
                    tool.label()
                };
                let response = ui.canvas(28., 28.).aria_label(label).paint(|p| {
                    let tint = if active {
                        0x1677ff
                    } else if dark {
                        0xe0e0e5
                    } else {
                        0x515151
                    };
                    if active {
                        p.rounded(
                            Rect::new(0., 0., 28., 28.),
                            6.,
                            Color::hex(tint).alpha(0.13),
                        );
                    }
                    toolbar::icon(p, tool, (14., 14.), 16., Color::hex(tint));
                });
                ui.tooltip(&response, label);
                if response.clicked() {
                    clicked = Some(tool);
                }
            }
            let color = ui.canvas(28., 28.).aria_label(tr("颜色")).paint(|p| {
                dot(p, (14., 14.), 10., Color::hex(0x909090));
                dot(p, (14., 14.), 9., self.tone().color());
            });
            ui.tooltip(&color, tr("颜色"));
            if color.clicked() {
                let next = COLORS
                    .iter()
                    .position(|&rgb| rgb == self.color.rgb)
                    .map_or(0, |i| (i + 1) % COLORS.len());
                clicked = Some(Tool::Ink(next as _));
            }
        });
        if let Some(tool) = clicked {
            self.select(tool);
            ui.waker().wake();
            return self.active();
        }
        false
    }

    #[cfg(windows)]
    fn position(&mut self, ui: &Ui<'_>) {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let Some(hwnd) = crate::desktop::window_hwnd(ui) else {
            return;
        };
        if self.mounted == hwnd as usize {
            return;
        }
        let [x, y, w, h] = self.rect;
        // Keep the controller above the glass on fullscreen recordings.
        unsafe {
            if SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE) != 0 {
                self.mounted = hwnd as usize;
                if self.panel != 0 {
                    SetWindowPos(
                        self.panel as _,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }

    #[cfg(unix)]
    fn position(&mut self, ui: &mut Ui<'_>) {
        let Some(id) = crate::desktop::window_hwnd(ui) else {
            return;
        };
        if self.mounted == id {
            return;
        }
        self.mounted = id;
        let [x, y, w, h] = self.rect.map(|n| n as f32);
        let k = crate::platform::refresh::scale(crate::layout::Rect::new(x, y, w, h));
        ui.set_window_size(w / k, h / k);
        ui.set_window_position(x / k, y / k);
    }

    pub fn ui(&mut self, ui: &mut Ui<'_>) {
        self.position(ui);
        let (w, h) = ui.window_size();
        let input = ui.input();
        if self.active() {
            let action = if input.keys.contains(&Key::Escape) || input.secondary {
                Some(Tool::Cursor)
            } else if input.keys.contains(&Key::Undo) {
                Some(Tool::Undo)
            } else if input.keys.contains(&Key::Delete) {
                Some(Tool::Eraser)
            } else {
                Tool::shortcut(input).filter(|tool| TOOLS.contains(tool))
            };
            if let Some(tool) = action {
                self.select(tool);
                ui.waker().wake();
            } else if input.cancel {
                self.pending = None;
            } else {
                let pos = if self.pending.is_some() {
                    motion::live(ui).or(ui.pointer())
                } else {
                    ui.pointer()
                };
                let mut repaint = false;
                if let Some(pos) = pos {
                    if input.pressed {
                        self.begin(pos);
                    }
                    if let Some(mark) = self.pending.as_mut() {
                        repaint = input.down && mark.points.last() != Some(&pos);
                        if mark.tool.slot() == Tool::Pen {
                            self.track
                                .between(ui, pos, input.pressed, |pt, _| mark.extend(pt, 4096));
                        }
                        mark.extend(pos, 4096);
                    }
                }
                if input.released || !input.down {
                    self.finish();
                }
                if repaint {
                    ui.request_repaint();
                }
            }
        }
        ui.set_click_through(!self.active());
        if self.active() {
            ui.set_cursor(CursorIcon::Crosshair);
        }
        ui.canvas(w, h).track_pointer().paint(|p| {
            if self.active() {
                p.rect(Rect::new(0., 0., w, h), Color::hex(0).alpha(1. / 255.));
            }
            for mark in &self.strokes {
                if mark.points.len() == 1 {
                    dot(
                        p,
                        mark.points[0],
                        mark.stroke_width() / 2.,
                        Color::hex(mark.color).alpha(mark.alpha() as f32 / 255.),
                    );
                } else {
                    mark.draw_path(
                        View {
                            bounds: Rect::new(0., 0., w, h),
                            scale: (1., 1.),
                        },
                        p,
                    );
                }
            }
        });
        if let Some(mark) = &self.pending {
            mark.preview(
                ui,
                View {
                    bounds: Rect::new(0., 0., w, h),
                    scale: (1., 1.),
                },
            );
        }
    }
}

// Both the pinned image and its detached palette use the capture editor.
// Keep source pixels shared with the pin, including a playing animation.
#[derive(Clone, Copy)]
pub(super) struct PinOptions {
    pub border: bool,
    pub opacity: u8,
    pub adjusting: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::desktop) enum PinAction {
    Save,
    Copy,
    Drag,
}

struct Baseline {
    edits: Vec<Edit>,
    watermark: watermark::Style,
    initial_watermark: bool,
}

// Only retain the selected source pixels, never the original full desktop or
// its undo branch. Marks stay editable in the new image's pixel coordinates.
pub(in crate::desktop) struct PinLayers {
    marks: Vec<Mark>,
    watermark: watermark::Style,
    frame: SelectionStyle,
}

impl Board {
    pub(in crate::desktop) fn pin_document(&self) -> Option<(RgbaImage, PinLayers)> {
        if self.tool == Tool::Patina {
            return None;
        }
        let (crop, frame) = if self.scroll.is_some() {
            (self.scroll_crop(), SelectionStyle::default())
        } else {
            let crop = self.selected?;
            (crop, self.export_style(crop))
        };
        if !frame.shadow
            && frame.radius == 0
            && self.watermark.style.text.is_empty()
            && self.marks().next().is_none()
        {
            return None;
        }
        let full = self.full();
        let view = View::new((full.w as f32, full.h as f32), full, false, 0.);
        let selected = view.rect(crop);
        let marks = self
            .marks()
            .filter(|m| {
                // A highlight darkens the entire image outside its shape.
                let extent = match m.tool {
                    Tool::Highlight => return true,
                    Tool::Text => m.text_extent(),
                    _ => m.preview_bounds(view, 1.),
                };
                let overlap = selected.intersect(extent);
                overlap.w > 0. && overlap.h > 0.
            })
            .cloned()
            .map(|mut m| {
                for (x, y) in &mut m.points {
                    *x -= crop.x as f32;
                    *y -= crop.y as f32;
                }
                m
            })
            .collect();
        let layers = PinLayers {
            marks,
            watermark: self.watermark.style.clone(),
            frame,
        };
        Some((self.base_crop(crop), layers))
    }

    pub(in crate::desktop) fn restore_pin_layers(&mut self, layers: PinLayers) {
        self.edits = layers.marks.into_iter().map(Edit::Mark).collect();
        self.rebind_pasted(0);
        self.selection_style = layers.frame;
        if !layers.watermark.text.is_empty() {
            // Re-tile on the receiving image, excluding any export shadow.
            self.watermark.style = layers.watermark;
            self.initial_watermark = true;
        }
        self.show_cursor = false;
        self.tool = Tool::Move;
    }
}

pub(crate) struct PinInk {
    editor: Option<Box<Board>>,
    baseline: Option<Baseline>,
    appearance: crate::desktop::ToolbarStyle,
    palette_press: Option<Tool>,
    drawing_on_pin: bool,
}

impl Default for PinInk {
    fn default() -> Self {
        Self {
            editor: None,
            baseline: None,
            appearance: crate::desktop::ToolbarKind::Pin.defaults(),
            palette_press: None,
            drawing_on_pin: false,
        }
    }
}

impl PinInk {
    pub(in crate::desktop) fn take_tool_color(&mut self) -> Option<u32> {
        self.editor.as_deref_mut()?.take_tool_color()
    }

    pub(in crate::desktop) fn from_layers(source: &Bitmap, layers: PinLayers) -> Self {
        let mut b = Board::from_source(source.clone(), (0, 0), Action::Capture, true);
        b.restore_pin_layers(layers);
        Self {
            editor: Some(Box::new(b)),
            ..Default::default()
        }
    }

    pub(in crate::desktop) fn document(&self) -> Option<(RgbaImage, PinLayers)> {
        self.editor.as_deref()?.pin_document()
    }

    pub(in crate::desktop) fn frame_style(&self) -> (u32, Option<u32>) {
        self.editor.as_ref().map_or((0, None), |b| {
            let style = b.selection_style;
            (style.radius, style.shadow.then_some(style.color))
        })
    }

    pub(in crate::desktop) fn needs_export(&self) -> bool {
        self.has_marks() || self.frame_style() != (0, None)
    }

    pub fn configure(&mut self, style: crate::desktop::ToolbarStyle) {
        self.appearance = style;
        if self.editing()
            && let Some(b) = self.editor.as_mut()
        {
            b.appearance = style;
            b.colors.configure(style);
            if !Toolbar::pin_canvas(b).available(b.tool) {
                b.command(Tool::Move);
            }
            if !crate::desktop::ToolbarKind::Pin.enabled(style, 1) {
                b.pin.as_mut().unwrap().adjusting = false;
            }
        }
    }

    pub fn editing(&self) -> bool {
        self.baseline.is_some()
    }

    pub fn drawing(&self) -> bool {
        self.editing() && self.editor.as_ref().is_some_and(|b| b.tool != Tool::Move)
    }

    pub fn has_marks(&self) -> bool {
        self.editor.as_ref().is_some_and(|b| {
            b.marks().next().is_some()
                || !b.watermark.style.text.is_empty()
                || b.tool == Tool::Patina
                || b.text.is_some()
        })
    }

    pub fn start(&mut self, source: &Bitmap, border: bool, opacity: u8) {
        if self.editing() {
            return;
        }
        let b = self.editor.get_or_insert_with(|| {
            Box::new(Board::from_source(
                source.clone(),
                (0, 0),
                Action::Capture,
                true,
            ))
        });
        b.source = source.clone();
        b.appearance = self.appearance;
        b.pin = Some(PinOptions {
            border,
            opacity,
            adjusting: false,
        });
        self.baseline = Some(Baseline {
            edits: b.edits.clone(),
            watermark: b.watermark.style.clone(),
            initial_watermark: b.initial_watermark,
        });
        b.tool = if Toolbar::pin_canvas(b).available(Tool::Pen) {
            Tool::Pen
        } else {
            Tool::Move
        };
        b.configure_initial();
        if b.initial_watermark {
            b.watermark.style.size = self.baseline.as_ref().unwrap().watermark.size;
        }
        b.show_cursor = false;
    }

    pub fn finish(&mut self, apply: bool) {
        let Some(original) = self.baseline.take() else {
            return;
        };
        let b = self.editor.as_mut().unwrap();
        b.cancel_drag();
        if apply {
            b.finish_arrow_path();
        } else {
            b.geometry.arrow = Default::default();
        }
        b.commit_text();
        b.finish_watermark();
        if !apply {
            b.edits = original.edits;
            b.watermark.style = original.watermark;
            b.initial_watermark = original.initial_watermark;
        }
        b.redo.clear();
        b.focused.clear();
        b.close_picker();
        b.tool_picker = None;
        b.typography = Default::default();
        b.watermark.popup = None;
        b.geometry.popup = None;
        b.tool = Tool::Move;
        b.filters = Default::default();
        b.patina.invalidate();
        b.pin = None;
        self.drawing_on_pin = false;
        self.palette_press = None;
    }

    pub fn interrupt(&mut self) {
        if let Some(b) = &mut self.editor {
            b.cancel_drag();
        }
        self.drawing_on_pin = false;
        self.palette_press = None;
    }

    #[cfg(test)]
    fn opacity_open(&self) -> bool {
        self.editor
            .as_ref()
            .and_then(|b| b.pin)
            .is_some_and(|p| p.adjusting)
    }

    pub fn style(&self) -> crate::desktop::ToolbarStyle {
        self.appearance
    }

    // Layout the full property stack before sizing the HWND. The native
    // window is only as large as the open panels and a tooltip margin.
    fn toolbar(&self, available: Point) -> Toolbar {
        Toolbar::new(self.editor.as_ref().unwrap(), available)
    }
    pub fn measures(&self, available: Point) -> (Point, Point) {
        let bar = self.toolbar(available);
        let full = bar.bounds();
        (
            (bar.panel.w, full.bottom()),
            (full.right().ceil(), (full.bottom() + 32.).ceil()),
        )
    }

    pub fn controls(
        &mut self,
        ui: &mut Ui<'_>,
        available: Point,
        border: &mut bool,
        opacity: &mut u8,
    ) -> Option<PinAction> {
        let bar = self.toolbar(available);
        let pos = ui.pointer();
        let event = if !self.drawing_on_pin {
            self.palette_input(ui, &bar, pos, border, opacity)
        } else {
            None
        };
        if self.editing() {
            let bar = self.toolbar(available);
            ui.stack().fill().children(|ui| {
                let (w, h) = ui.window_size();
                ui.canvas(w, h).track_pointer().ime().paint(|_| {});
                bar.paint(ui, self.editor.as_ref().unwrap(), pos, false);
            });
        }
        event
    }

    fn palette_input(
        &mut self,
        ui: &mut Ui<'_>,
        bar: &Toolbar,
        pos: Option<Point>,
        border: &mut bool,
        opacity: &mut u8,
    ) -> Option<PinAction> {
        let b = self.editor.as_mut().unwrap();
        let hit = pos.and_then(|p| bar.hit(p));
        let main = pos.is_some_and(|p| inside(bar.panel, p));
        let input = ui.input();
        let options = b.pin.as_mut().unwrap();
        options.border = *border;
        options.opacity = *opacity;
        if input.cancel {
            self.palette_press = None;
        }
        if input.pressed {
            if hit == Some(Tool::Grip) {
                return Some(PinAction::Drag);
            }
            if (main
                && matches!(
                    hit,
                    Some(
                        Tool::HighlightBorder
                            | Tool::Opacity
                            | Tool::Copy
                            | Tool::Save
                            | Tool::Cancel
                    )
                ))
                || options.adjusting && hit == Some(Tool::Width)
            {
                self.palette_press = hit;
            } else if main {
                options.adjusting = false;
            }
        }
        if let Some(item) = self.palette_press {
            if item == Tool::Width
                && let Some((x, _)) = pos
            {
                let pct = ((x - bar.width_start()) / bar.track_length()).clamp(0., 1.);
                *opacity = (5. + 95. * pct).round() as u8;
                options.opacity = *opacity;
                ui.waker().wake();
            }
            if input.released {
                self.palette_press = None;
                if Some(item) == hit {
                    match item {
                        Tool::HighlightBorder => {
                            *border = !*border;
                            options.border = *border;
                        }
                        Tool::Opacity => {
                            options.adjusting = !options.adjusting;
                            b.command(Tool::Move);
                        }
                        Tool::Save => {
                            b.finish_arrow_path();
                            b.commit_text();
                            b.finish_watermark();
                            return Some(PinAction::Save);
                        }
                        Tool::Copy | Tool::Cancel => self.finish(item == Tool::Copy),
                        _ => {}
                    }
                }
                ui.waker().wake();
            }
            return None;
        }
        let view = View::new(ui.window_size(), b.full(), false, 0.);
        let pointer = pos.filter(|&p| bar.contains(p) || b.drag.is_some());
        self.input(ui, view, bar, pointer)
    }

    fn input(
        &mut self,
        ui: &mut Ui<'_>,
        view: View,
        bar: &Toolbar,
        pos: Option<Point>,
    ) -> Option<PinAction> {
        let b = self.editor.as_mut().unwrap();
        let input = ui.input();
        if input.pressed
            || input.down && !matches!(b.drag, Some(Drag::Draw(..) | Drag::Erase(..)))
            || input.released
            || input.secondary
            || !input.text.is_empty()
            || !input.keys.is_empty()
            || !input.shortcuts.is_empty()
        {
            ui.waker().wake();
        }
        if ui.shortcut_pressed(cpui::Shortcut::command('s')) {
            b.finish_arrow_path();
            b.commit_text();
            b.finish_watermark();
            return Some(PinAction::Save);
        }
        if b.text.is_none()
            && !b.watermark.focused()
            && b.typography.serial.is_none()
            && b.typography.popup.is_none()
            && b.number.is_none()
            && !b.palette
        {
            if ui.key_pressed(Key::Enter) {
                self.finish(true);
                return None;
            }
            if input.secondary && b.tool == Tool::Move && b.focused.is_empty() && b.drag.is_none() {
                self.finish(true);
                return None;
            }
        }
        match b.handle(ui, view, bar, pos) {
            Some(Output::Save(_)) => return Some(PinAction::Save),
            Some(Output::Copy(_)) => return Some(PinAction::Copy),
            Some(Output::Cancel) => self.finish(false),
            _ => {}
        }
        None
    }

    pub fn pointer(&mut self, ui: &mut Ui<'_>, bounds: Rect, image: &Bitmap) -> Option<PinAction> {
        let b = self.editor.as_mut()?;
        if self.palette_press.is_some() || !self.drawing_on_pin && b.drag.is_some() {
            return None;
        }
        if !self.drawing_on_pin
            && !b.geometry.arrow.active()
            && !ui.input().pressed
            && !ui.input().secondary
            && ui.input().scroll == 0.
            && ui.input().keys.is_empty()
            && ui.input().shortcuts.is_empty()
            && ui.input().text.is_empty()
            && b.text.is_none()
        {
            return None;
        }
        let (w, h) = image.size();
        let view = View {
            bounds,
            scale: (bounds.w / w as f32, bounds.h / h as f32),
        };
        let bar = Toolbar::pin_canvas(b);
        let pos = ui.pointer();
        let result = self.input(ui, view, &bar, pos);
        self.drawing_on_pin = self.editor.as_ref().is_some_and(|b| b.drag.is_some());
        if let Some(b) = self.editor.as_mut()
            && b.tool != Tool::Move
            && let Some(pin) = b.pin.as_mut()
        {
            pin.adjusting = false;
        }
        result
    }

    pub fn paint(&mut self, ui: &mut Ui<'_>, bounds: Rect, image: &Bitmap) {
        let Some(b) = self.editor.as_mut() else {
            return;
        };
        b.source = image.clone();
        let (w, h) = image.size();
        let view = View {
            bounds,
            scale: (bounds.w / w as f32, bounds.h / h as f32),
        };
        if b.tool == Tool::Patina {
            b.preview_patina(ui, view);
        } else {
            b.watermark
                .preview(ui, b.full(), bounds, b.tool == Tool::Watermark);
        }
        let filtered = b.draw_filters(ui, view);
        let (w, h) = ui.window_size();
        let canvas = ui.canvas(w, h).pointer_events_none();
        let canvas = if b.tool == Tool::Text {
            canvas.ime()
        } else {
            canvas
        };
        canvas.paint(|p| b.draw(p, view, filtered));
        b.draw_preview(ui, view);
    }

    pub fn pixels(&mut self, image: &Bitmap) -> RgbaImage {
        if let Some(b) = self.editor.as_mut() {
            b.source = image.clone();
            b.styled(b.full())
        } else {
            let (w, h) = image.size();
            RgbaImage::from_raw(w, h, image.rgba().to_vec()).expect("validated CPUI bitmap")
        }
    }

    pub fn composite(&mut self, source: &Bitmap) -> Bitmap {
        if !self.needs_export() {
            return source.clone();
        }
        let image = self.pixels(source);
        Bitmap::from_rgba(image.width(), image.height(), image.into_raw()).expect("RGBA pin")
    }

    pub(in crate::desktop) fn content_bitmap(&mut self, source: &Bitmap) -> Bitmap {
        // OCR and pixel transforms use the content rectangle without shadow padding.
        if !self.has_marks() {
            return source.clone();
        }
        let b = self.editor.as_mut().unwrap();
        b.source = source.clone();
        let image = b.render(b.full());
        Bitmap::from_rgba(image.width(), image.height(), image.into_raw()).expect("RGBA pin")
    }

    pub(in crate::desktop) fn transformed(&mut self, image: &Bitmap) {
        // The bitmap transform commits the old vector layers. Keep the
        // original frame independent so its border still hugs the content.
        let frame = self.editor.as_ref().map(|b| b.selection_style);
        self.editor = frame.filter(|f| f.shadow || f.radius != 0).map(|frame| {
            let mut b = Board::from_source(image.clone(), (0, 0), Action::Capture, true);
            b.selection_style = frame;
            b.tool = Tool::Move;
            Box::new(b)
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pin_edit_keeps_native_pixels_and_escape_rolls_back_only_this_session() {
        struct Surface(PinInk, Bitmap);
        impl cpui::App for Surface {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let display = Rect::new(0., 0., 200., 120.);
                if self.0.editing() {
                    self.0.pointer(ui, display, &self.1);
                }
                ui.stack()
                    .fill()
                    .children(|ui| self.0.paint(ui, display, &self.1));
            }
        }
        let poster = Bitmap::from_rgba(400, 240, [9, 8, 7, 33].repeat(400 * 240)).unwrap();
        let mut app = Surface(PinInk::default(), poster.clone());
        let mut screen = cpui::Offscreen::new_transparent(200., 120., 1.).unwrap();
        let mut cx = cpui::Context::new(cpui::Theme::dark());
        app.0.start(&poster, true, 100);
        cx.frame(&mut screen, &mut app);
        for (x, pressed, released) in [(25., true, false), (70., false, false), (160., false, true)]
        {
            cx.input.pointer = Some((x, 40.));
            cx.input.down = !released;
            cx.input.pressed = pressed;
            cx.input.released = released;
            cx.frame(&mut screen, &mut app);
        }
        assert_eq!(
            screen.snapshot().pixels[200 * 40 + 90].to_be_bytes(),
            [255, 255, 39, 44]
        );
        let marked = app.0.pixels(&poster);
        assert_eq!(marked.dimensions(), (400, 240));
        assert_eq!(marked.get_pixel(180, 80).0, [255, 39, 44, 255]);
        assert_eq!(marked.get_pixel(180, 40).0, [9, 8, 7, 33]);
        for (key, n) in [(Key::Undo, 0), (Key::Redo, 1), (Key::Enter, 1)] {
            cx.input.push_key(key);
            cx.frame(&mut screen, &mut app);
            assert_eq!(app.0.editor.as_ref().unwrap().marks().count(), n);
        }
        assert!(!app.0.editing());
        app.0.start(&poster, true, 100);
        app.0.editor.as_mut().unwrap().undo(false);
        assert!(!app.0.has_marks());
        cx.input.push_key(Key::Escape);
        cx.frame(&mut screen, &mut app);
        assert!(!app.0.editing());
        assert_eq!(app.0.composite(&poster).rgba(), marked.as_raw());
        assert_eq!(poster.rgba()[0..4], [9, 8, 7, 33]);
    }

    #[test]
    fn capture_to_pin_to_editor_keeps_layers_off_the_source_and_padding_outside() {
        let source = Bitmap::from_rgba(160, 100, [9, 8, 7, 255].repeat(160 * 100)).unwrap();
        let mut b = Board::from_source(source, (0, 0), Action::Capture, false);
        b.select(Region {
            x: 30,
            y: 20,
            w: 100,
            h: 60,
        });
        assert!(b.pin_document().is_none());
        let mut ink = Ink::new([0, 0, 160, 100], Default::default());
        ink.select(Tool::Pen);
        ink.begin((50., 45.));
        ink.finish();
        b.record(Edit::Mark(ink.strokes.pop().unwrap()));
        ink.begin((4., 4.));
        ink.finish();
        b.record(Edit::Mark(ink.strokes.pop().unwrap()));
        b.watermark.style.text = "test".into();
        b.watermark.style.size = 32;
        b.watermark.style.angle = 60;
        b.selection_style.shadow = true;
        b.selection_style.radius = 20;
        let (raw, layers) = b.pin_document().unwrap();
        assert_eq!(raw.dimensions(), (100, 60));
        assert!(raw.pixels().all(|px| px.0 == [9, 8, 7, 255]));
        let poster = Bitmap::from_rgba(100, 60, raw.into_raw()).unwrap();
        let mut pin = PinInk::from_layers(&poster, layers);
        assert_eq!(pin.frame_style(), (20, Some(0)));
        pin.start(&poster, true, 100);
        let editor = pin.editor.as_mut().unwrap();
        assert_eq!(editor.marks().next().unwrap().points[0], (20., 25.));
        editor.command(Tool::Watermark);
        assert_eq!(editor.watermark.style, b.watermark.style);
        editor.watermark.style.text = "changed".into();
        pin.finish(false);
        let (raw, layers) = pin.document().unwrap();
        let mut imported = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: raw,
            },
            Action::Edit,
            true,
        )
        .unwrap();
        imported.restore_pin_layers(layers);
        assert_eq!(imported.marks().count(), 1);
        assert_eq!(imported.watermark.style, b.watermark.style);
        assert_eq!(imported.styled(imported.full()).dimensions(), (140, 100));
        imported.undo(false);
        assert!(imported.marks().next().is_none());
    }

    #[test]
    fn pin_shapes_and_dots_survive_frame_changes_and_strip_boundaries() {
        let mut ink = PinInk::default();
        let src = Bitmap::from_rgba(2048, 540, [5, 5, 5, 255].repeat(2048 * 540)).unwrap();
        ink.start(&src, true, 100);
        let v = View::new(
            (2048., 540.),
            Region {
                x: 0,
                y: 0,
                w: 2048,
                h: 540,
            },
            false,
            0.,
        );
        for (tool, a, b) in [
            (Tool::Arrow, (40., 32.), (300., 32.)),
            (Tool::Box, (50., 500.), (230., 530.)),
            (Tool::Pen, (340., 42.), (340., 42.)),
        ] {
            let editor = ink.editor.as_mut().unwrap();
            editor.command(tool);
            editor.begin(v, &Toolbar::default(), a);
            editor.motion(v, b);
            editor.finish(None);
        }
        ink.editor.as_mut().unwrap().back(false);
        assert!(ink.editing() && !ink.drawing());
        ink.finish(true);
        assert!(!ink.editing());
        for gray in [5, 128] {
            let frame =
                Bitmap::from_rgba(2048, 540, [gray, gray, gray, 255].repeat(2048 * 540)).unwrap();
            let out = ink.pixels(&frame);
            for (x, y) in [(63, 32), (50, 511), (50, 512), (172, 530), (340, 42)] {
                assert_eq!(out.get_pixel(x, y).0, [255, 39, 44, 255], "{x},{y}");
            }
            assert_eq!(out.get_pixel(158, 514).0, [gray, gray, gray, 255]);
        }
    }

    #[test]
    fn pin_controls_follow_configured_order_and_dispatch_on_the_detached_window() {
        struct Bar(PinInk, bool, u8, Option<PinAction>);
        impl cpui::App for Bar {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.0.editing() {
                    self.3 = self
                        .0
                        .controls(ui, (900., 600.), &mut self.1, &mut self.2)
                        .or(self.3);
                }
            }
        }
        let source = Bitmap::from_rgba(310, 180, [30, 60, 80, 255].repeat(310 * 180)).unwrap();
        for scale in [1., 1.5, 2.] {
            let mut view = cpui::Offscreen::new_transparent(900., 600., scale).unwrap();
            let mut cx = cpui::Context::new(cpui::Theme::dark());
            let mut b = Bar(PinInk::default(), true, 100, None);
            let mode = crate::desktop::ToolbarKind::Pin;
            let mut style = mode.defaults();
            mode.move_to(&mut style, 10, 0);
            mode.toggle(&mut style, 5);
            b.0.configure(style);
            b.0.start(&source, true, 100);
            let rect = |b: &Bar, t| b.0.toolbar((900., 600.)).rect(t).unwrap();
            assert!(rect(&b, Tool::Save).x < rect(&b, Tool::HighlightBorder).x);
            assert!(!b.0.toolbar((900., 600.)).available(Tool::Text));
            let mut click = |b: &mut Bar, t| {
                let r = rect(b, t);
                for down in [true, false] {
                    cx.input.pointer = Some((r.x + r.w * 0.5, r.y + r.h * 0.5));
                    cx.input.pressed = down;
                    cx.input.down = down;
                    cx.input.released = !down;
                    cx.frame(&mut view, b);
                }
            };
            click(&mut b, Tool::Grip);
            assert_eq!(b.3.take(), Some(PinAction::Drag));
            click(&mut b, Tool::Save);
            assert_eq!(b.3.take(), Some(PinAction::Save));
            assert!(b.0.editing());
            click(&mut b, Tool::HighlightBorder);
            assert!(!b.1);
            click(&mut b, Tool::Opacity);
            assert!(b.0.opacity_open());
            click(&mut b, Tool::Width);
            assert_eq!(b.2, 53);
            click(&mut b, Tool::Mosaic);
            assert_eq!(b.0.editor.as_ref().unwrap().tool, Tool::Mosaic);
            click(&mut b, Tool::Copy);
            assert!(!b.0.editing());
            mode.toggle(&mut style, 1);
            b.0.configure(style);
            b.0.start(&source, b.1, b.2);
            assert!(!b.0.toolbar((900., 600.)).available(Tool::Opacity));
        }
    }

    #[test]
    fn recording_overlay_draws_only_the_stroke_and_escape_keeps_it() {
        struct Surface(Ink);
        impl cpui::App for Surface {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.ui(ui);
            }
        }
        let mut layer = Surface(Ink::new([2, 10, 360, 240], Default::default()));
        let mut screen = cpui::Offscreen::new_transparent(360., 240., 1.).unwrap();
        let mut cx = cpui::Context::new(cpui::Theme::dark());
        layer.0.select(Tool::Pen);
        cx.frame(&mut screen, &mut layer);
        for (x, pressed, released) in [
            (20., true, false),
            (140., false, false),
            (160., false, true),
        ] {
            cx.input.pointer = Some((x, 80.));
            cx.input.down = !released;
            cx.input.pressed = pressed;
            cx.input.released = released;
            cx.frame(&mut screen, &mut layer);
        }
        cx.input.push_key(Key::Escape);
        cx.frame(&mut screen, &mut layer);
        assert!(!layer.0.active());
        let pixels = screen.snapshot();
        assert_eq!(
            pixels.pixels[360 * 80 + 80].to_be_bytes(),
            [255, 255, 39, 44]
        );
        assert_eq!(pixels.pixels[360 * 70 + 80], 0);
        layer.0.select(Tool::Undo);
        cx.frame(&mut screen, &mut layer);
        assert!(screen.snapshot().pixels.iter().all(|p| *p == 0));
    }

    #[test]
    fn cursor_passes_through_and_tool_changes_leave_completed_strokes_visible() {
        let mut ink = Ink::new([-819, 30, 960, 540], Default::default());
        assert_eq!(ink.rect(), [-819, 30, 960, 540]);
        ink.begin((2., 1.));
        assert!(ink.pending.is_none());
        for tool in [Tool::Arrow, Tool::Pen, Tool::Ellipse] {
            ink.select(tool);
            ink.begin((20., 30.));
            ink.pending.as_mut().unwrap().extend((62., 50.), 4096);
            ink.finish();
        }
        ink.select(Tool::Cursor);
        assert!(!ink.active());
        assert_eq!(ink.strokes.len(), 3);
        ink.select(Tool::Undo);
        assert_eq!(ink.strokes.len(), 2);
        ink.select(Tool::Eraser);
        assert!(ink.strokes.is_empty());
    }
}
