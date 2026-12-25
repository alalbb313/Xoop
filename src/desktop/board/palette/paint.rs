use super::*;
use cpui::{ColorStop, GradientShape};

const HUE: [u32; 6] = [0xff0000, 0xffd900, 0x1eff00, 0x00ffea, 0x0900ff, 0xff00dd];

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let a = a.to_be_bytes();
    let b = b.to_be_bytes();
    u32::from_be_bytes(std::array::from_fn(|i| {
        (f32::from(a[i]) * (1. - t) + f32::from(b[i]) * t).round() as u8
    }))
}

pub(super) fn hue_rgb(t: f32) -> u32 {
    let i = ((t * 5.) as usize).min(4);
    mix(HUE[i], HUE[i + 1], t * 5. - i as f32)
}

fn checker(p: &mut Painter<'_>, rect: Rect, cell: f32, radius: f32) {
    // Pre-clip the checkerboard to the same corners as the color overlay.
    p.rounded(rect, radius, Color::hex(0xebebeb));
    let cols = (rect.w / cell).ceil() as i32;
    let rows = (rect.h / cell).ceil() as i32;
    for row in 0..rows {
        for col in 0..cols {
            if (row + col) % 2 == 0 {
                continue;
            }
            let x = cell * col as f32;
            let y = cell * row as f32;
            let tile = Rect::new(
                rect.x + x,
                rect.y + y,
                cell.min(rect.w - x),
                cell.min(rect.h - y),
            );
            let left = col == 0;
            let right = col == cols - 1;
            let top = row == 0;
            let bottom = row == rows - 1;
            let corners = cpui::Corners {
                top_left: if left && top { radius } else { 0. },
                top_right: if right && top { radius } else { 0. },
                bottom_left: if left && bottom { radius } else { 0. },
                bottom_right: if right && bottom { radius } else { 0. },
            };
            p.rounded(tile, corners, Color::hex(0xb3b3b3));
        }
    }
}

pub(in crate::desktop::board) fn swatch(
    p: &mut Painter<'_>,
    rect: Rect,
    tone: Tone,
    radius: f32,
    outline: bool,
) {
    if tone.percent < 100 {
        checker(p, rect, rect.w / 4.5, radius);
    }
    p.rounded(rect, radius, tone.color());
    if outline && tone.rgb == 0xffffff {
        let w = rect.w / 18.;
        let mut path = Path::new();
        path.rounded_rect(rect.inset(w * 0.5, w * 0.5), radius);
        p.stroke_path(&path, cpui::StrokeStyle::new(w), Color::hex(0xa8a8a8));
    }
}

impl Board {
    pub(in crate::desktop::board) fn draw_picker(
        &self,
        p: &mut Painter<'_>,
        panel: Rect,
        pointer: Option<Point>,
        ink: Color,
        control: Color,
    ) {
        self.colors
            .paint_tone(p, panel, pointer, ink, control, self.picker_tone(), MIN);
    }
}

impl Picker {
    pub(super) fn paint_tone(
        &self,
        p: &mut Painter<'_>,
        panel: Rect,
        pointer: Option<Point>,
        ink: Color,
        control: Color,
        tone: Tone,
        min: u8,
    ) {
        let s = panel.w / 200.;
        let pos = |x: f32, y: f32| (panel.x + x * s, panel.y + y * s);
        let rect = |x: f32, y: f32, w: f32, h: f32| {
            Rect::new(panel.x + x * s, panel.y + y * s, w * s, h * s)
        };
        let thumb = |p: &mut Painter<'_>, pt: Point, rgb: u32| {
            dot(p, pt, 10. * s, Color::hex(0).alpha(0.28));
            dot(p, pt, 9.5 * s, WHITE);
            dot(p, pt, 6.5 * s, Color::hex(rgb));
        };
        let hsv = &self.hsv;
        let pure = Hsv {
            hue: hsv.hue,
            saturation: 1.,
            value: 1.,
        }
        .rgb();
        let board = rect(14., 14., 174., 140.);
        // CPUI interpolates in linear light. Intermediate stops preserve the
        // source picker's sRGB interpolation throughout the saturation range.
        let stops: [_; 17] = std::array::from_fn(|i| {
            let t = i as f32 / 16.;
            ColorStop::new(Color::hex(mix(0xffffff, pure, t)), t)
        });
        p.fill_gradient(board, 10. * s, GradientShape::Linear(90.), &stops);
        p.fill_gradient(
            board,
            10. * s,
            GradientShape::Linear(180.),
            &[
                ColorStop::new(Color::hex(0).alpha(0.), 0.),
                ColorStop::new(Color::hex(0), 1.),
            ],
        );
        thumb(
            p,
            pos(
                14. + (174. * hsv.saturation).clamp(6., 168.),
                14. + (140. * (1. - hsv.value)).clamp(6., 134.),
            ),
            tone.rgb,
        );

        let stops: [_; 31] = std::array::from_fn(|i| {
            let t = i as f32 / 30.;
            ColorStop::new(Color::hex(hue_rgb(t)), t)
        });
        p.fill_gradient(
            rect(56., 166., 132., 12.),
            6. * s,
            GradientShape::Linear(90.),
            &stops,
        );
        thumb(p, pos(62. + 120. * hsv.hue, 172.), pure);
        let alpha = rect(56., 192., 132., 12.);
        checker(p, alpha, 6. * s, 6. * s);
        p.fill_gradient(
            alpha,
            6. * s,
            GradientShape::Linear(90.),
            &[
                ColorStop::new(Color::hex(tone.rgb).alpha(0.), 0.),
                ColorStop::new(Color::hex(tone.rgb), 1.),
            ],
        );
        let alpha_fraction = (tone.percent.clamp(min, MAX) - min) as f32 / f32::from(MAX - min);
        thumb(p, pos(62. + 120. * alpha_fraction, 198.), tone.rgb);

        let dropper = rect(14., 171., 28., 28.);
        let hot = pointer.is_some_and(|at| inside(dropper, at)) || self.picking;
        p.rounded(dropper, 5. * s, control);
        if hot {
            p.rounded(dropper, 5. * s, ink.alpha(0.1));
        }
        toolbar::symbol(
            p,
            '\u{e617}',
            pos(28., 185.),
            20. * s,
            if hot { ink } else { ink.alpha(0.7) },
        );
        p.rounded(rect(14., 218., 122., 28.), 5. * s, control);
        p.rounded(rect(146., 218., 42., 28.), 5. * s, control);
        swatch(p, rect(19., 223., 18., 18.), tone, 4. * s, false);
        for (part, x) in [(Part::Hex, 43.), (Part::Percent, 151.)] {
            let field = self.field.as_ref().filter(|f| f.part == part);
            let default;
            let text = if let Some(field) = field {
                field.value.as_str()
            } else {
                default = Field::new(part, tone);
                default.value.as_str()
            };
            let mut size = 12.;
            if part == Part::Percent && p.measure(Font::ui(size * s), text) > 22. * s {
                size = 11.;
            }
            let font = Font::ui(size * s);
            if let Some(field) = field {
                let offset = |i: usize| p.measure(font, &text[..i]);
                let a = offset(field.anchor);
                let b = offset(field.caret);
                let mut selection = rect(x, 224., 0., 16.);
                if field.anchor != field.caret {
                    selection.x += a.min(b);
                    selection.w = (b - a).abs();
                    p.rect(selection, Color::hex(0x3498ef).alpha(0.3));
                } else {
                    selection.x += b;
                    selection.w = s;
                    p.rect(selection, ink);
                }
            }
            p.text(font, pos(x, 225.), text, ink);
        }
        p.text(Font::ui(10. * s), pos(174., 226.), "%", ink.alpha(0.6));
        for (i, &rgb) in PRESETS.iter().enumerate() {
            swatch(
                p,
                rect(17. + i as f32 * 30., 260., 18., 18.),
                Tone { rgb, percent: 100 },
                4. * s,
                true,
            );
        }
    }
}

impl Board {
    pub(in crate::desktop::board) fn picker_loupe(
        &self,
        ui: &mut Ui<'_>,
        view: View,
        at: Point,
        panel: Rect,
        work: Rect,
        s: f32,
    ) {
        if !self.colors.picking {
            return;
        }
        let dark = self.appearance.dark(ui.theme().is_dark());
        loupe(ui, at, work, s, dark, |dx, dy| {
            self.pick_pixel(
                view,
                (
                    at.0 + dx as f32 * view.scale.0,
                    at.1 + dy as f32 * view.scale.1,
                ),
                panel,
            )
        });
    }
}

pub(super) fn loupe(
    ui: &mut Ui<'_>,
    at: Point,
    work: Rect,
    s: f32,
    dark: bool,
    sample: impl Fn(i32, i32) -> u32,
) {
    let (w, h) = (200. * s, 64. * s);
    let gap = 18. * s;
    let x = if at.0 + w + gap > work.right() {
        at.0 - w - gap
    } else {
        at.0 + gap
    };
    let y = if at.1 + h + gap > work.bottom() {
        at.1 - h - gap
    } else {
        at.1 + gap
    };
    let r = dock::Screen {
        work,
        bounds: work,
        scale: s,
    }
    .fit((x, y), w, h);
    let rgb = sample(0, 0);
    overlay(ui, r, |p| {
        let ink = Color::hex(if dark { 0xe0e0e5 } else { 0x515151 });
        p.rounded(
            Rect::new(0., 0., w, h),
            10. * s,
            Color::hex(if dark { 0x1e1e1f } else { 0xffffff }),
        );
        let cell = 50. * s / 7.;
        let mut grid = Path::new();
        for row in 0..7 {
            for col in 0..7 {
                let color = sample(col - 3, row - 3);
                let r = Rect::new(
                    6. * s + col as f32 * cell,
                    6. * s + row as f32 * cell,
                    cell,
                    cell,
                );
                p.rect(r, Color::hex(color));
                grid.rounded_rect(r, 0.);
            }
        }
        p.stroke_path(&grid, cpui::StrokeStyle::new(0.5 * s), ink.alpha(0.3));
        let mut frame = Path::new();
        frame.rounded_rect(
            Rect::new(6. * s + 3. * cell, 6. * s + 3. * cell, cell, cell),
            0.,
        );
        p.stroke_path(&frame, cpui::StrokeStyle::new(3. * s), Color::hex(0));
        p.stroke_path(&frame, cpui::StrokeStyle::new(1.5 * s), WHITE);
        swatch(
            p,
            Rect::new(66. * s, 14. * s, 16. * s, 16. * s),
            Tone { rgb, percent: 100 },
            4. * s,
            true,
        );
        p.text(
            Font::ui(12. * s),
            (87. * s, 13. * s),
            format!("#{rgb:06X}"),
            ink,
        );
        toolbar::symbol(p, '\u{e634}', (74. * s, 46. * s), 16. * s, ink.alpha(0.7));
        let text = tr("单击确认颜色");
        let font = Font::ui(10. * s);
        let size = 10. * s * (106. * s / p.measure(font, text).max(1.)).min(1.);
        p.text(Font::ui(size), (87. * s, 40. * s), text, ink.alpha(0.7));
    });
}
