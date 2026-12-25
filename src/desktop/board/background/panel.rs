//! ToolSub::showBoardTools. The property bar is attached to the
//! whiteboard slot, independently of the current drawing tool.
use super::*;
const PRESETS: [u32; 6] = [0xffffff, 0, 0x274c43, 0xec221f, 0x34c759, 0x1677ff];
const GREEN: Color = Color::hex(0x34c759);
const LABELS: [&str; 11] = [
    "退出白板",
    "编辑背景",
    "图片背景",
    "透明度",
    "白色",
    "黑色",
    "深绿",
    "红色",
    "绿色",
    "蓝色",
    "自定义颜色",
];

#[derive(Default)]
pub(super) struct Panel {
    slider: bool,
    dragging: bool,
    pressed: Option<usize>,
}
impl Panel {
    pub(super) fn tracking(&self) -> bool {
        self.dragging || self.pressed.is_some()
    }
}
struct Geometry {
    r: Rect,
    x: f32,
    below: bool,
    step: f32,
    slider: Option<Rect>,
}
impl Geometry {
    fn new(work: Rect, button: Rect, bar: Rect, slider: bool) -> Self {
        let slot = button.h;
        let step = (slot - 2.).min(((work.w - 16.) / 11.).max(1.));
        let width = (step * 11. + 16.).min(work.w);
        let x = button.x + button.w / 2.;
        // A narrow display may wrap the main toolbar. Point the caret at
        // the whiteboard button, but clear all rows, not just its own row.
        let need = (8. + slot) * if slider { 2. } else { 1. };
        let below = dock::below(work, bar, need, true);
        let y = if below {
            bar.bottom() + 8.
        } else {
            bar.y - slot - 8.
        };
        let r = Rect::new(
            (x - width / 2.).clamp(work.x, (work.right() - width).max(work.x)),
            y.clamp(work.y, (work.bottom() - slot).max(work.y)),
            width,
            slot,
        );
        let slider = slider.then(|| {
            let sy = if below {
                r.bottom() + 8.
            } else {
                r.y - 8. - slot
            };
            Rect::new(
                (r.x + 8. + step * 3.5 - 80.).clamp(work.x, (work.right() - 160.).max(work.x)),
                sy.clamp(work.y, (work.bottom() - slot).max(work.y)),
                160.,
                slot,
            )
        });
        Self {
            r,
            below,
            x,
            step,
            slider,
        }
    }
    fn hit(&self, p: Point) -> bool {
        inside(self.r, p) || self.slider.is_some_and(|r| inside(r, p))
    }
    fn slot(&self, p: Point) -> Option<usize> {
        let id = ((p.0 - self.r.x - 8.) / self.step).floor();
        (inside(self.r, p) && (0.0..11.).contains(&id)).then_some(id as usize)
    }
}
impl Board {
    fn properties(&self, size: Point) -> Option<Geometry> {
        if !self.backdrop.open || self.media.snapshot_active() {
            return None;
        }
        let bar = Toolbar::new(self, size);
        let anchor = bar.whiteboard_anchor()?;
        Some(Geometry::new(
            self.dock.screen(size, false, anchor).work,
            anchor,
            bar.panel,
            self.backdrop.panel.slider
                && self.backdrop.state.color.is_some()
                && !self.showing_deck(),
        ))
    }
    pub(in crate::desktop::board) fn whiteboard_panel_contains(
        &self,
        p: Point,
        size: Point,
    ) -> bool {
        self.backdrop.panel.tracking()
            || (self.drag.is_none() && self.properties(size).is_some_and(|g| g.hit(p)))
    }
    fn board_disabled(&self, i: usize) -> bool {
        i == 1 && self.showing_deck()
            || i == 3 && (self.backdrop.state.color.is_none() || self.showing_deck())
    }
    pub(super) fn board_panel_input(&mut self, ui: &mut Ui<'_>) -> bool {
        let Some(g) = self.properties(ui.window_size()) else {
            self.backdrop.panel = Panel::default();
            return false;
        };
        let input = ui.input();
        let pointer = ui.pointer();
        let panel = &mut self.backdrop.panel;
        if input.cancel || !(input.down || input.pressed || input.released) {
            panel.dragging = false;
            panel.pressed = None;
        }
        let Some(pos) = pointer else {
            if input.released {
                panel.dragging = false;
                panel.pressed = None;
                return true;
            }
            return panel.tracking();
        };
        if let Some(r) = g.slider
            && (panel.dragging || input.pressed && inside(r, pos))
        {
            panel.dragging = !input.released;
            self.backdrop.state.opacity =
                (10. + 90. * ((pos.0 - r.x - 12.) / 100.).clamp(0., 1.)).round() as u8;
            ui.set_cursor(CursorIcon::Pointer);
            ui.request_repaint();
            return true;
        }
        let hit = g.slot(pos);
        if input.pressed {
            panel.pressed = hit;
            if hit != Some(3) {
                panel.slider = false;
            }
        }
        if input.released
            && let Some(i) = panel.pressed.take()
        {
            if hit == Some(i) && !self.board_disabled(i) {
                match i {
                    0 => self.reset_backdrop(),
                    1 => self.backdrop.state.adjust ^= true,
                    2 => self.backdrop.pick = true,
                    3 => self.backdrop.panel.slider ^= true,
                    4..=9 => self.board_color(PRESETS[i - 4]),
                    10 => self.pick_whiteboard_color(),
                    _ => {}
                }
                ui.request_repaint();
            }
            return true;
        }
        if hit.is_some_and(|i| !self.board_disabled(i)) {
            ui.set_cursor(CursorIcon::Pointer);
        }
        g.hit(pos) || self.backdrop.panel.pressed.is_some()
    }
    // WinCap::demoBoardPickColor uses the native palette, like the shadow swatch.
    fn pick_whiteboard_color(&mut self) {
        if let Some(rgb) =
            crate::desktop::pick_color(self.mounted, self.backdrop.state.color.unwrap_or(0xffffff))
        {
            self.board_color(rgb);
        }
    }
    pub(in crate::desktop::board) fn paint_board_panel(&self, ui: &mut Ui<'_>) {
        let size = ui.window_size();
        let Some(g) = self.properties(size) else {
            return;
        };
        let hot = ui.pointer().and_then(|p| g.slot(p));
        let dark = self.appearance.dark(ui.theme().is_dark());
        let (bg, ink, hover) = if dark {
            (0x1e1e1f, 0xe0e0e5, 0x333333)
        } else {
            (0xffffff, 0x515151, 0xe5e5e5)
        };
        let (bg, ink) = (Color::hex(bg), Color::hex(ink));
        let b = &self.backdrop.state;
        let draw = |ui: &mut Ui<'_>, r: Rect, x: f32, slider: bool| {
            let bounds = r.inset(0., -7.);
            overlay(ui, bounds, |p| {
                let mut border = Path::new();
                border.rounded_rect(Rect::new(0.5, 7.5, r.w - 1., r.h - 1.), 10.);
                p.rounded(Rect::new(0., 7., r.w, r.h), 10., bg);
                p.stroke_path(&border, cpui::StrokeStyle::new(1.), ink.alpha(0.15));
                let anchor = (x - r.x).clamp(12., (r.w - 12.).max(12.));
                let (y, d) = if g.below { (8., -7.) } else { (r.h + 6., 7.) };
                let mut tip = Path::new();
                tip.move_to(anchor - 7., y)
                    .line_to(anchor, y + d)
                    .line_to(anchor + 7., y);
                p.fill_path(&tip, cpui::FillRule::NonZero, bg);
                let cy = r.h * 0.5 + 7.;
                if slider {
                    let t = (b.opacity as f32 - 10.) / 90.;
                    p.rounded(Rect::new(12., cy - 2., 100., 4.), 2., ink.alpha(0.22));
                    p.rounded(Rect::new(12., cy - 2., 100. * t, 4.), 2., GREEN);
                    p.rounded(
                        Rect::new(5. + 100. * t, cy - 7., 14., 14.),
                        7.,
                        Color::hex(0xd9d9d9),
                    );
                    p.text(
                        Font::ui(12.),
                        (119., cy - 7.),
                        format!("{}%", b.opacity),
                        ink,
                    );
                    return;
                }
                for i in 0..11 {
                    let cx = 8. + g.step * (i as f32 + 0.5);
                    let disabled = self.board_disabled(i);
                    let active = match i {
                        1 => b.adjust,
                        3 => g.slider.is_some(),
                        4..=9 => b.color == Some(PRESETS[i - 4]),
                        10 => b.color.is_some_and(|c| !PRESETS.contains(&c)),
                        _ => false,
                    };
                    if hot == Some(i) && !disabled {
                        let h = (r.h - 8.).min(g.step - 2.).max(1.);
                        p.rounded(
                            Rect::new(cx - h * 0.5, cy - h * 0.5, h, h),
                            8.,
                            Color::hex(hover),
                        );
                    }
                    if i < 4 {
                        let code = ['\u{e673}', '\u{e674}', '\u{e675}', '\u{e66b}'][i];
                        let color = if disabled {
                            ink.alpha(0.3)
                        } else if active {
                            GREEN
                        } else {
                            ink
                        };
                        toolbar::symbol(p, code, (cx, cy), 24f32.min(g.step), color);
                        continue;
                    }
                    if i == 10 {
                        for (j, &color) in
                            [0xec221f, 0xffa500, 0xffd600, 0x34c759, 0x1677ff, 0xa161f1]
                                .iter()
                                .enumerate()
                        {
                            p.rect(
                                Rect::new(cx - 9. + j as f32 * 3., cy - 9., 3., 18.),
                                Color::hex(color),
                            );
                        }
                    } else {
                        p.rounded(
                            Rect::new(cx - 9., cy - 9., 18., 18.),
                            2.,
                            Color::hex(PRESETS[i - 4]),
                        );
                    }
                    if active || i == 4 {
                        let mut ring = Path::new();
                        let h = if active { 11. } else { 9. };
                        ring.rounded_rect(Rect::new(cx - h, cy - h, 2. * h, 2. * h), 3.);
                        p.stroke_path(
                            &ring,
                            cpui::StrokeStyle::new(1.),
                            if active { GREEN } else { ink.alpha(0.42) },
                        );
                    }
                }
            });
        };
        draw(ui, g.r, g.x, false);
        if let Some(r) = g.slider {
            draw(ui, r, g.r.x + 8. + 3.5 * g.step, true);
        }
        if let Some(i) = hot
            && !self.board_disabled(i)
            && g.slider.is_none()
        {
            let y = if g.below {
                g.r.bottom() + 5.
            } else {
                g.r.y - 28.
            };
            let text = tr(LABELS[i]);
            let x =
                (g.r.x + 8. + g.step * (i as f32 + 0.5) - 100.).clamp(0., (size.0 - 200.).max(0.));
            if y >= 0. && y + 23. <= size.1 {
                overlay(ui, Rect::new(x, y, 200., 23.), |p| {
                    let f = Font::ui(12.);
                    let w = (p.measure(f, text) + 18.).min(200.);
                    p.rounded(
                        Rect::new((200. - w) * 0.5, 0., w, 23.),
                        7.,
                        Color::hex(0x1e1e1e).alpha(0.94),
                    );
                    p.text(f, ((200. - w) * 0.5 + 9., 4.), text, WHITE);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_controls_anchor_to_the_whiteboard_and_stay_on_its_screen() {
        let work = Rect::new(1920., 32., 1440., 848.);
        let anchor = Rect::new(2040., 44., 42., 42.);
        let g = Geometry::new(work, anchor, anchor, true);
        assert!(g.below);
        assert_eq!(g.x, 2061.);
        assert_eq!(g.r.y, 94.);
        assert_eq!(g.r.x, work.x);
        assert_eq!(g.slot((g.r.x + 28., 115.)), Some(0));
        assert_eq!(g.slot((g.r.x + 428., 115.)), Some(10));
        assert_eq!(g.slot((g.r.x + 454., 115.)), None);
        let slider = g.slider.unwrap();
        assert_eq!(slider.y, g.r.bottom() + 8.);
        let end = Rect::new(3204., 820., 42., 42.);
        let bottom = Geometry::new(work, end, end, true);
        assert!(!bottom.below);
        assert_eq!(bottom.r.right(), work.right());
        assert_eq!(bottom.slider.unwrap().bottom(), bottom.r.y - 8.);
        let bar = Rect::new(1960., 44., 480., 84.);
        let wrapped = Geometry::new(work, anchor, bar, true);
        assert_eq!(wrapped.r.y, bar.bottom() + 8.);
    }

    struct Demo(Board);
    impl cpui::App for Demo {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let view = View::new(ui.window_size(), self.0.full(), false, 0.);
            self.0.background_ui(ui);
            ui.container(Style::stack().fill()).children(|ui| {
                self.0.paint_background(ui, view);
                self.0.paint_board_panel(ui);
            });
        }
    }

    #[test]
    fn changing_opacity_resizing_and_dismissing_the_board_preserve_the_drawing_tool() {
        let mut b = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(1280, 720),
            },
            Action::Demo,
            false,
        )
        .unwrap();
        b.tool = Tool::Laser;
        b.toggle_whiteboard();
        assert_eq!(b.tool, Tool::Move);
        let mut demo = Demo(b);
        let size = (1280., 720.);
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut frame = cpui::Offscreen::new_transparent(size.0, size.1, 1.).unwrap();
        ctx.frame(&mut frame, &mut demo);
        let g = demo.0.properties(size).unwrap();
        let pos = |n: usize| (g.r.x + 8. + g.step * (n as f32 + 0.5), g.r.y + g.r.h * 0.5);
        let mut click = |from: Point, to: Point, d: &mut Demo| {
            for (p, pressed, released) in
                [(from, true, false), (to, false, false), (to, false, true)]
            {
                ctx.input.pointer = Some(p);
                ctx.input.pressed = pressed;
                ctx.input.released = released;
                ctx.input.down = !released;
                ctx.frame(&mut frame, d);
            }
        };
        click(pos(6), pos(6), &mut demo);
        assert_eq!(demo.0.backdrop.state.color, Some(0x274c43));
        click(pos(3), pos(3), &mut demo);
        let slider = demo.0.properties(size).unwrap().slider.unwrap();
        click(
            (slider.x + 108., slider.y + 18.),
            (slider.x + 12., slider.y + 18.),
            &mut demo,
        );
        assert_eq!(demo.0.backdrop.state.opacity, 10);
        click(pos(1), pos(1), &mut demo);
        assert!(demo.0.whiteboard_adjusting());
        click((1., 1.), (99., 102.), &mut demo);
        assert!(demo.0.background_contains((100., 110.)));
        assert!(!demo.0.background_contains((50., 50.)));
        click(pos(0), pos(0), &mut demo);
        assert!(!demo.0.whiteboard_active());
        assert_eq!(demo.0.tool, Tool::Laser);
    }
}
