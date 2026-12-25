//! ImageEditColorPopup for the collage inspector. It shares the annotation palette.
use super::*;
use std::{cell::Cell, rc::Rc};

const WIDTH: f32 = 200.;
const HEIGHT: f32 = 292.;
const MARGIN: f32 = 14.;
const CANVAS_GAP: f32 = 12.;

pub(in crate::desktop) struct ColorPopup {
    picker: Picker,
    tone: Tone,
    min: u8,
    anchor: Rc<Cell<Rect>>,
    panel: Rect,
    open: bool,
    sample: Option<(Point, [u32; 49])>,
    work: Rect,
}

impl ColorPopup {
    pub(in crate::desktop) fn new(anchor: Rc<Cell<Rect>>, rgb: u32, percent: u8, min: u8) -> Self {
        let mut picker = Picker::default();
        picker.hsv.read(rgb);
        let panel = anchor.get();
        Self {
            picker,
            tone: Tone {
                rgb,
                percent: percent.clamp(min, MAX),
            },
            min,
            anchor,
            panel,
            open: true,
            sample: None,
            work: panel,
        }
    }
    pub(in crate::desktop) fn open(&self) -> bool {
        self.open
    }

    pub(in crate::desktop) fn place(&mut self, work: Rect, canvas_right: f32) {
        // CPUI already reports logical coordinates. Keep the 200 × 292 panel
        // at its design size unless even the editor window cannot contain it.
        let s = (work.w / (WIDTH + 2. * MARGIN))
            .min(work.h / (HEIGHT + 2. * MARGIN))
            .clamp(0.01, 1.);
        let (w, h, m) = (WIDTH * s, HEIGHT * s, MARGIN * s);
        let anchor = self.anchor.get();
        let left = canvas_right - CANVAS_GAP * s - w;
        let top = anchor.y + (anchor.h - h) * 0.5;
        self.work = work;
        self.panel = Rect::new(
            left.clamp(work.x + m, (work.right() - m - w).max(work.x + m)),
            top.clamp(work.y + m, (work.bottom() - m - h).max(work.y + m)),
            w,
            h,
        );
    }

    pub(in crate::desktop) fn input(&mut self, ui: &mut Ui<'_>) -> Option<(u32, u8)> {
        let old = self.tone;
        let s = self.panel.w / WIDTH;
        let pos = ui
            .pointer()
            .map(|(x, y)| ((x - self.panel.x) / s, (y - self.panel.y) / s));
        let part = pos.and_then(Part::hit);
        let pointer = ui.pointer();
        let input = ui.input();
        let key = |k| input.keys.contains(&k);
        if key(Key::Escape) || input.secondary || input.cancel {
            if self.picker.picking {
                self.sample = None;
                self.picker.picking = false;
            } else {
                self.open = false;
            }
            self.picker.drag = None;
            ui.request_repaint();
            return None;
        }
        let mut cursor = match part {
            Some(Part::Hex | Part::Percent) => CursorIcon::Text,
            Some(_) => CursorIcon::Pointer,
            _ => CursorIcon::Default,
        };
        if self.picker.picking {
            cursor = CursorIcon::Crosshair;
            if let Some(at) = pointer
                && self.sample.as_ref().is_none_or(|(last, _)| *last != at)
            {
                self.sample = grid().map(|pixels| (at, pixels));
            }
            if input.pressed {
                if part != Some(Part::Dropper)
                    && let Some((_, pixels)) = self.sample
                {
                    self.tone.rgb = pixels[24];
                    self.picker.hsv.read(self.tone.rgb);
                }
                self.picker.picking = false;
                self.sample = None;
            }
        } else if let Some(drag) = self.picker.drag {
            if let Some(pos) = pos {
                self.tone = self.picker.scrub(drag, pos, self.tone, self.min);
            }
            if input.released || !input.down {
                self.picker.drag = None;
            }
            cursor = CursorIcon::Pointer;
        } else if input.pressed {
            self.picker.field = None;
            if !pointer.is_some_and(|p| inside(self.panel, p)) {
                self.open = false;
            } else if let (Some(part), Some(pt)) = (part, pos) {
                match part {
                    Part::Hex | Part::Percent => {
                        self.picker.field = Some(Field::new(part, self.tone))
                    }
                    Part::Dropper => self.picker.picking = true,
                    Part::Preset(i) => {
                        self.tone.rgb = PRESETS[i];
                        self.picker.hsv.read(self.tone.rgb);
                    }
                    _ => {
                        self.tone = self.picker.scrub(part, pt, self.tone, self.min);
                        self.picker.drag = (!input.released).then_some(part);
                    }
                }
            }
        } else if input.scroll != 0.
            && let Some(part) = part
        {
            self.picker.field = None;
            self.tone = self
                .picker
                .wheel_tone(part, input.scroll, self.tone, self.min);
        } else if let Some(field) = &mut self.picker.field {
            let part = field.part;
            if (key(Key::Copy) || key(Key::Cut))
                && !field.range().is_empty()
                && crate::desktop::history::copy_text(ui, &field.value[field.range()]).is_err()
            {
                return None;
            }
            if let Some(v) = field.edit_range(input, self.min) {
                if part == Part::Hex {
                    self.tone.rgb = v;
                    self.picker.hsv.read(v);
                } else {
                    self.tone.percent = v as u8;
                }
            }
            if key(Key::Enter) || key(Key::Tab) {
                self.picker.field = key(Key::Tab).then(|| {
                    Field::new(
                        if part == Part::Hex {
                            Part::Percent
                        } else {
                            Part::Hex
                        },
                        self.tone,
                    )
                });
            }
        }
        ui.set_cursor(cursor);
        if !self.open || old != self.tone {
            ui.request_repaint();
        }
        (old != self.tone).then_some((self.tone.rgb, self.tone.percent))
    }
    pub(in crate::desktop) fn paint(&self, ui: &mut Ui<'_>, dark: bool) {
        let s = self.panel.w / WIDTH;
        let frame = self.panel;
        let pointer = ui.pointer().map(|p| (p.0 - frame.x, p.1 - frame.y));
        overlay(ui, frame, |p| {
            let body = Rect::new(0., 0., frame.w, frame.h);
            let (ink, input) = toolbar::editor_color_panel(p, body, s, dark);
            self.picker
                .paint_tone(p, body, pointer, ink, input, self.tone, self.min);

            // ImageEditTheme gives the eyedropper its own button and icon
            // colors; the floating screenshot picker uses the input colors.
            let button = Rect::new(14. * s, 171. * s, 28. * s, 28. * s);
            let hot = self.picker.picking || pointer.is_some_and(|at| inside(button, at));
            let bg = match (dark, hot) {
                (true, true) => 0x333333,
                (true, false) => 0x232323,
                (false, true) => 0xd9d9d9,
                (false, false) => 0xe5e5e5,
            };
            p.rounded(button, 5. * s, Color::hex(bg));
            let muted = Color::hex(if dark { 0xa3a3a3 } else { 0x71717a });
            toolbar::symbol(
                p,
                '\u{e617}',
                (28. * s, 185. * s),
                20. * s,
                if hot { ink } else { muted },
            );
            let unit = if dark {
                WHITE.alpha(0.2)
            } else {
                Color::hex(0).alpha(1. / 3.)
            };
            let font = Font::ui(10. * s);
            let x = 185. * s - p.measure(font, "%");
            p.rect(Rect::new(173. * s, 223. * s, 14. * s, 18. * s), input);
            p.text(font, (x, 225. * s), "%", unit);
        });
        if let Some((at, pixels)) = &self.sample {
            paint::loupe(ui, *at, self.work, s, dark, |dx, dy| {
                pixels[((dy + 3) * 7 + dx + 3) as usize]
            });
        }
    }

    pub(in crate::desktop) fn swatch(
        ui: &mut Ui<'_>,
        rgb: u32,
        percent: u8,
    ) -> Option<Rc<Cell<Rect>>> {
        let response = ui.canvas(30., 28.).paint(|p| {
            swatch(
                p,
                Rect::new(4., 3., 22., 22.),
                Tone { rgb, percent },
                4.,
                true,
            )
        });
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        // Use the row's current, scroll-adjusted rectangle even while its
        // controls are disabled by the open picker.
        let rect = response.rect();
        let anchor = ui.local("collage-color-row", || Rc::new(Cell::new(rect)));
        if rect.h > 0. {
            anchor.set(rect);
        }
        response.clicked().then_some(anchor)
    }
}

// Read only a seven-pixel square per pointer move for the eyedropper.
fn grid() -> Option<[u32; 49]> {
    #[cfg(unix)]
    let (x, y) = crate::desktop::pointer()?;
    #[cfg(windows)]
    let (x, y) = {
        use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
        let mut pos = POINT::default();
        if unsafe { GetCursorPos(&mut pos) } == 0 {
            return None;
        }
        (pos.x, pos.y)
    };
    let img = capture::region([x - 3, y - 3, 7, 7]).ok()?;
    Some(std::array::from_fn(|i| {
        let [r, g, b, _] = img[(i as u32 % 7, i as u32 / 7)].0;
        u32::from_be_bytes([0, r, g, b])
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_tracks_the_canvas_edge_and_the_scrolled_color_row() {
        let anchor = Rc::new(Cell::new(Rect::new(970., 312., 30., 28.)));
        let mut popup = ColorPopup::new(anchor.clone(), 0xffffff, 100, 0);
        let work = Rect::new(0., 0., 1024., 768.);
        popup.place(work, 729.);
        assert_eq!(popup.panel, Rect::new(517., 180., 200., 292.));
        anchor.set(Rect::new(900., 230., 30., 28.));
        popup.place(work, 659.);
        assert_eq!(popup.panel, Rect::new(447., 98., 200., 292.));
    }

    #[test]
    fn picker_stays_inside_the_editor_at_either_edge() {
        let anchor = Rc::new(Cell::new(Rect::new(402., -16., 30., 28.)));
        let mut popup = ColorPopup::new(anchor.clone(), 0, 100, 0);
        let work = Rect::new(8., 20., 512., 450.);
        popup.place(work, 196.);
        assert_eq!(popup.panel, Rect::new(22., 34., 200., 292.));
        anchor.set(Rect::new(488., 450., 30., 28.));
        popup.place(work, 520.);
        assert_eq!(popup.panel, Rect::new(306., 164., 200., 292.));
    }

    #[test]
    fn background_and_ink_share_geometry_but_keep_their_own_alpha_range() {
        let anchor = Rc::new(Cell::new(Rect::new(478., 402., 26., 24.)));
        let mut popup = ColorPopup::new(anchor, 0xff8800, 80, 0);
        for min in [0, 10] {
            let mut field = Field::new(Part::Percent, popup.tone);
            let mut input = cpui::Input::default();
            input.push_key(Key::SelectAll);
            input.text = "0".into();
            assert_eq!(field.edit_range(&input, min), Some(min as u32));
            assert_eq!(
                popup
                    .picker
                    .scrub(Part::Alpha, (56., 193.), popup.tone, min)
                    .percent,
                min
            );
        }
    }
}
