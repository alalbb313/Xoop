//! The original selection overlay. Geometry and text are in CPUI logical units.
//! Pixel values, X/Y and the dimensions of the crop are in the frozen image.
use super::*;

// The information bar and magnifier keep their own accent, independent of the crop.
const MASK: Color = Color::hex(0).alpha(0.46);
const GREEN: Color = Color::hex(0x34c759);
const LENS_W: f32 = 128.;
const LENS_H: f32 = 190.;
const CANVAS: f32 = 120.;
const GAP: f32 = 12.;

// CutMask eases each edge toward the current element. Use elapsed time
// instead of a fixed 16 ms tick so that the motion also works at high Hz.
// A new target after an idle period still starts with one normal tick.
fn chase(from: Rect, target: Rect, scale: Point, elapsed: Duration) -> Rect {
    let a = 1. - (-75. * elapsed.as_secs_f32().min(0.016)).exp();
    let edge = |from: f32, to: f32, scale: f32| {
        let v = from + (to - from) * a;
        if (v - to).abs() < 0.4 * scale { to } else { v }
    };
    let x = edge(from.x, target.x, scale.0);
    let y = edge(from.y, target.y, scale.1);
    let right = edge(from.right(), target.right(), scale.0);
    let bottom = edge(from.bottom(), target.bottom(), scale.1);
    if x == target.x && y == target.y && right == target.right() && bottom == target.bottom() {
        target
    } else {
        Rect::new(x, y, right - x, bottom - y)
    }
}

pub(super) fn draw(
    ui: &mut Ui<'_>,
    board: &mut Board,
    view: View,
    pointer: Option<Point>,
    toolbar: Rect,
) {
    board.info.set(None);
    let hover = !board.file
        && board.selected.is_none()
        && matches!(board.drag, None | Some(Drag::Crop(_, _, false)));
    let adjusting = matches!(board.drag, Some(Drag::Crop(_, _, true) | Drag::Resize(..)));
    let moving = matches!(board.drag, Some(Drag::Move(..)));
    let region = if hover {
        board
            .hover
            .filter(|r| board.lookup == CaptureLookup::Window || *r != board.full())
    } else {
        board.current()
    };
    let previous = board.hover_display.take();
    if let Some(region) = region {
        // Only the hover preview animates. Clicks and dimensions use the
        // physical target immediately, and manual dragging never interpolates.
        let target = view.rect(region);
        let rect = if hover && board.drag.is_none() {
            let now = Instant::now();
            let shown =
                previous.map_or(target, |(last, t)| chase(last, target, view.scale, now - t));
            if shown != target {
                ui.request_repaint();
            }
            board.hover_display = Some((shown, now));
            shown
        } else {
            target
        };
        let effects = !hover && !matches!(board.primary, Tool::Long | Tool::Record);
        let style = board.selection_style;
        let scale = board.dock.screen(ui.window_size(), false, rect).scale;
        let radius = if effects {
            let radius_scale = if board.file { view.scale.0 } else { scale };
            (style.radius as f32 * radius_scale).min(rect.w.min(rect.h) * 0.5)
        } else {
            0.
        };
        let shade = !hover && board.primary != Tool::Record;
        let handles = !hover && !adjusting && !moving && !board.video_locked();
        if shade {
            shade_tiles(ui, rect);
        }
        if effects && handles && style.shadow {
            let pad = 12. * view.scale.0 + 1.;
            overlay(ui, rect.inset(-pad, -pad), |p| {
                shadow(
                    p,
                    Rect::new(pad, pad, rect.w, rect.h),
                    radius,
                    view.scale.0,
                    Color::hex(style.color),
                );
            });
        }
        border(
            ui,
            rect,
            handles,
            radius,
            shade,
            scale,
            board.capture_border,
        );
        if board.video_desktop_open() {
            return;
        }
        let bar = info(ui, board, region, rect, hover, toolbar, scale);
        if !hover {
            board.info.set(Some(bar));
            if board.drag.is_none()
                && let Some(at) = pointer
            {
                bar.tip(ui, at, toolbar, scale);
            }
        }
    }
    if !board.file
        && (hover || adjusting)
        && let Some(at) = pointer
    {
        let (x, y) = lens_position(at, ui.window_size());
        // At fractional DPI the upper placement may land on a half-pixel.
        // Align the nine-pixel sample grid to keep adjacent cells seamless.
        let scale = ui.scale_factor();
        let (x, y) = ((x * scale).round() / scale, (y * scale).round() / scale);
        // The hint has its own window. Relative coordinates survive a move
        // across the virtual desktop and are scaled on the pointer's screen.
        board.picker_lens = Some(Rect::new(x - at.0, y - at.1, LENS_W, LENS_H + 1.));
        overlay(ui, Rect::new(x, y, LENS_W, LENS_H + 1.), |p| {
            lens(p, board, view, at)
        });
    }
}

// Keep a stable set of mask cells. When an edge moves, only the cells
// it crosses change. The grid targets about 320 cells regardless of screen
// size, with boundaries on whole pixels at common Windows DPI settings.
fn shade_tiles(ui: &mut Ui<'_>, r: Rect) {
    let (w, h) = ui.window_size();
    let side = ((w * h / 320.).sqrt() / 4.).ceil().max(16.) * 4.;
    for row in 0..(h / side).ceil() as u32 {
        for col in 0..(w / side).ceil() as u32 {
            let (x, y) = (col as f32 * side, row as f32 * side);
            let tile = Rect::new(x, y, side.min(w - x), side.min(h - y));
            let cut = r.intersect(tile);
            overlay(ui, tile, |p| {
                let (w, h) = (tile.w, tile.h);
                if cut.w <= 0. || cut.h <= 0. {
                    p.rect(Rect::new(0., 0., w, h), MASK);
                } else {
                    let (l, t) = (cut.x - x, cut.y - y);
                    let (right, bottom) = (l + cut.w, t + cut.h);
                    // The four bands are disjoint to avoid double dimming.
                    for band in [
                        Rect::new(0., 0., w, t),
                        Rect::new(0., bottom, w, h - bottom),
                        Rect::new(0., t, l, cut.h),
                        Rect::new(right, t, w - right, cut.h),
                    ] {
                        if band.w > 0. && band.h > 0. {
                            p.rect(band, MASK);
                        }
                    }
                }
            });
        }
    }
}

fn corner((x, y): Point, (dx, dy): Point, mask: bool) -> Path {
    let mut path = Path::new();
    const K: f32 = 0.44771525;
    path.move_to(x + dx, y)
        .cubic_to(x + dx * K, y, x, y + dy * K, x, y + dy);
    if mask {
        path.line_to(x, y).close();
    }
    path
}

fn stroke(p: &mut Painter<'_>, r: Rect, rad: f32, width: f32, color: Color) {
    if rad <= 0. {
        outline(p, r, width, color);
        return;
    }
    let rad = rad.min(r.w * 0.5).min(r.h * 0.5);
    for x in [r.x, r.x + r.w] {
        p.line((x, r.y + rad), (x, r.y + r.h - rad), width, color);
    }
    for y in [r.y, r.y + r.h] {
        p.line((r.x + rad, y), (r.x + r.w - rad, y), width, color);
    }
    for (x, dx) in [(r.x, rad), (r.right(), -rad)] {
        for (y, dy) in [(r.y, rad), (r.bottom(), -rad)] {
            p.stroke_path(
                &corner((x, y), (dx, dy), false),
                cpui::StrokeStyle::new(width),
                color,
            );
        }
    }
}

pub(in crate::desktop) fn shadow(
    p: &mut Painter<'_>,
    r: Rect,
    radius: f32,
    scale: f32,
    color: Color,
) {
    // CutMask uses concentric rings with quadratic falloff and a 1.5 px drop.
    for (d, alpha) in effects::rings() {
        let d = d * scale;
        let rect = Rect::new(
            r.x - d,
            r.y - d + effects::SHADOW_DROP * scale,
            r.w + 2. * d,
            r.h + 2. * d,
        );
        let arc = if radius > 0. { radius + d * 0.25 } else { 0. };
        stroke(
            p,
            rect,
            arc,
            effects::SHADOW_STROKE * scale,
            color.alpha(alpha),
        );
    }
}

pub(super) fn border(
    ui: &mut Ui<'_>,
    rect: Rect,
    handles: bool,
    radius: f32,
    shade: bool,
    scale: f32,
    color: Color,
) {
    // The stroke and the eight handle centers sit one logical point
    // inside the crop on whichever monitor currently owns it.
    let line = 2. * scale;
    let inset = if rect.w >= line + 1. && rect.h >= line + 1. {
        scale
    } else {
        0.
    };
    let r = rect.inset(inset, inset);
    let arc = radius.min(r.w * 0.5).min(r.h * 0.5);
    // Keep the four edges independent even for a desktop-sized crop.
    for (x, y, w, h) in [
        (r.x + arc, r.y, r.w - 2. * arc, 0.),
        (r.x + arc, r.bottom(), r.w - 2. * arc, 0.),
        (r.x, r.y + arc, 0., r.h - 2. * arc),
        (r.right(), r.y + arc, 0., r.h - 2. * arc),
    ] {
        let frame = Rect::new(x - line, y - line, w + line * 2., h + line * 2.);
        overlay(ui, frame, |p| {
            p.line((line, line), (line + w, line + h), line, color)
        });
    }
    if radius > 0. {
        let side = radius + 2. * line;
        for (x, sx) in [(rect.x, 1.), (rect.right(), -1.)] {
            for (y, sy) in [(rect.y, 1.), (rect.bottom(), -1.)] {
                let cx = if sx > 0. { line } else { side - line };
                let cy = if sy > 0. { line } else { side - line };
                overlay(ui, Rect::new(x - cx, y - cy, side, side), |p| {
                    if shade {
                        let mask = corner((cx, cy), (sx * radius, sy * radius), true);
                        p.fill_path(&mask, cpui::FillRule::NonZero, MASK);
                    }
                    if arc > 0. {
                        let center = (cx + sx * inset, cy + sy * inset);
                        let path = corner(center, (sx * arc, sy * arc), false);
                        p.stroke_path(&path, cpui::StrokeStyle::new(line), color);
                    }
                });
            }
        }
    }
    if handles {
        for dx in [0., 0.5, 1.] {
            for dy in [0., 0.5, 1.] {
                if dx == 0.5 && dy == 0.5 {
                    continue;
                }
                let half = 5. * scale;
                let cell = Rect::new(
                    r.x + dx * r.w - half,
                    r.y + dy * r.h - half,
                    2. * half,
                    2. * half,
                );
                overlay(ui, cell, |p| {
                    let square = Rect::new(scale, scale, 8. * scale, 8. * scale);
                    p.rect(square, WHITE);
                    outline(p, square, scale, color);
                });
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum InfoAction {
    Number(Field),
    Aspect,
    Radius,
    Shadow,
    Slider(Rect),
    Swatch,
    Body,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Field {
    X,
    Y,
    Width,
    Height,
}

impl Field {
    fn value(self, r: Region) -> u32 {
        match self {
            Self::X => r.x,
            Self::Y => r.y,
            Self::Width => r.w,
            Self::Height => r.h,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::X => Self::Y,
            Self::Y => Self::Width,
            Self::Width => Self::Height,
            Self::Height => Self::X,
        }
    }
}

pub(super) struct NumberEdit {
    field: Field,
    text: String,
    fresh: bool,
}

impl Board {
    pub(super) fn edit_number(&mut self, field: Field) {
        self.number = self.selected.map(|r| NumberEdit {
            field,
            text: field.value(r).to_string(),
            fresh: true,
        });
    }

    fn commit_number(&mut self) {
        let Some(edit) = self.number.take() else {
            return;
        };
        let (Some(mut r), Ok(n)) = (self.selected, edit.text.parse::<u32>()) else {
            return;
        };
        let bounds = self.full();
        let ratio = self.ratio;
        match edit.field {
            Field::X => r.x = n.min(bounds.w - r.w),
            Field::Y => r.y = n.min(bounds.h - r.h),
            Field::Width | Field::Height if n == 0 => return,
            Field::Width | Field::Height => {
                let old = r;
                if edit.field == Field::Width {
                    r.w = n.min(bounds.w - r.x);
                } else {
                    r.h = n.min(bounds.h - r.y);
                }
                if let Some(ratio) = ratio {
                    r = r.constrained(old, bounds, ratio, 1, 1);
                }
            }
        }
        if self.selected != Some(r) {
            let tool = self.tool;
            self.select(r);
            self.tool = tool;
            self.ratio = ratio;
        }
    }

    // Only the active numeric field receives input. Digits must never fire
    // a drawing shortcut or cause Enter to export the selection.
    pub(super) fn number_input(&mut self, input: &cpui::Input) -> bool {
        let Some(edit) = &mut self.number else {
            return false;
        };
        if input.keys.contains(&Key::Escape) || input.secondary {
            self.number = None;
            return true;
        }
        if input.keys.contains(&Key::Backspace) {
            edit.text.pop();
            edit.fresh = false;
        }
        for ch in input.text.chars().filter(char::is_ascii_digit) {
            if std::mem::take(&mut edit.fresh) {
                edit.text.clear();
            }
            if edit.text.len() < 5 {
                edit.text.push(ch);
            }
        }
        if input.keys.contains(&Key::Tab) {
            let next = edit.field.next();
            self.commit_number();
            self.edit_number(next);
        } else if input.pressed || input.keys.contains(&Key::Enter) {
            self.commit_number();
        }
        !input.pressed
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct InfoBar {
    pub(super) body: Rect,
    fields: [(Field, Rect); 4],
    aspect: Rect,
    radius: Option<Rect>,
    slider: Option<Rect>,
    shadow: Option<Rect>,
    swatch: Option<Rect>,
}

impl InfoBar {
    fn tip(&self, ui: &mut Ui<'_>, at: Point, toolbar: Rect, scale: f32) {
        let (button, label) = match self.hit(at) {
            Some(InfoAction::Aspect) => (self.aspect, tr("锁定比例")),
            Some(InfoAction::Radius) => (self.radius.unwrap(), tr("圆角")),
            Some(InfoAction::Shadow) => (self.shadow.unwrap(), tr("投影")),
            _ => return,
        };
        let font = Font::ui(12. * scale);
        let w = ui.font_system().measure(font, label) + 18. * scale;
        let tip = Rect::new(
            button.x + (button.w - w) * 0.5,
            self.body.y - 30. * scale,
            w,
            23. * scale,
        );
        let tip = place(ui.window_size(), tip, &[self.body, toolbar]);
        if overlaps(tip, self.body) || overlaps(tip, toolbar) {
            return;
        }
        overlay(ui, tip, |p| {
            p.rounded(
                Rect::new(0., 0., tip.w, tip.h),
                7. * scale,
                Color::hex(0x1e1e1e).alpha(0.94),
            );
            p.text(font, (9. * scale, 4. * scale), label, WHITE);
        });
    }

    pub(super) fn hit(&self, pos: Point) -> Option<InfoAction> {
        use InfoAction::*;
        if !inside(self.body, pos) {
            return None;
        }
        Some(
            if let Some((field, _)) = self.fields.iter().find(|(_, r)| inside(*r, pos)) {
                Number(*field)
            } else if inside(self.aspect, pos) {
                Aspect
            } else if self.radius.is_some_and(|r| inside(r, pos)) {
                Radius
            } else if self.shadow.is_some_and(|r| inside(r, pos)) {
                Shadow
            } else if self.swatch.is_some_and(|r| inside(r, pos)) {
                Swatch
            } else if let Some(track) = self.slider
                && inside(track, pos)
            {
                Slider(track)
            } else {
                Body
            },
        )
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

// Keep the bar and its tooltips separate from the main toolbar, even
// when the latter has moved above a crop at the bottom of the monitor.
fn place(size: Point, mut r: Rect, avoid: &[Rect]) -> Rect {
    r.x = r.x.clamp(0., (size.0 - r.w).max(0.));
    r.y = r.y.clamp(0., (size.1 - r.h).max(0.));
    let clear = |r| avoid.iter().all(|other| !overlaps(r, *other));
    if clear(r) {
        return r;
    }
    for other in avoid {
        for y in [other.y - r.h - 4., other.y + other.h + 4.] {
            let at = Rect::new(r.x, y, r.w, r.h);
            if y >= 0. && y + r.h <= size.1 && clear(at) {
                return at;
            }
        }
        for x in [other.x - r.w - 4., other.x + other.w + 4.] {
            let at = Rect::new(x, r.y, r.w, r.h);
            if x >= 0. && x + r.w <= size.0 && clear(at) {
                return at;
            }
        }
    }
    r
}

fn info_position(
    screen: Rect,
    target: Rect,
    size: Point,
    hover: bool,
    gap: f32,
    avoid: &[Rect],
) -> Rect {
    let (w, h) = size;
    let x = |p: f32| p.clamp(screen.x, (screen.right() - w).max(screen.x));
    let y = |p: f32| p.clamp(screen.y, (screen.bottom() - h).max(screen.y));
    let fits = |r: Rect| {
        r.x >= screen.x
            && r.y >= screen.y
            && r.right() <= screen.right() + 0.01
            && r.bottom() <= screen.bottom() + 0.01
            && avoid.iter().all(|b| !overlaps(r, *b))
    };
    let across = |at: f32| {
        [
            target.x,
            target.right() - w,
            target.x + (target.w - w) * 0.5,
        ]
        .map(|left| Rect::new(x(left), at, w, h))
    };
    let alongside = |at: f32| {
        [
            target.y,
            target.bottom() - h,
            target.y + (target.h - h) * 0.5,
        ]
        .map(|top| Rect::new(at, y(top), w, h))
    };
    let above = across(target.y - gap - h);
    let below = across(target.bottom() + gap);
    let right = alongside(target.right() + gap);
    let left = alongside(target.x - gap - w);
    let choices = if hover {
        [above, below, right, left]
    } else {
        [above, right, left, below]
    };
    for r in choices.into_iter().flatten() {
        if fits(r) && !overlaps(target, r) {
            return r;
        }
    }
    // A toolbar above the selection may itself leave room above it.
    for obstacle in avoid {
        for r in across(obstacle.y - gap - h)
            .into_iter()
            .chain(across(obstacle.bottom() + gap))
        {
            if fits(r) && !overlaps(target, r) {
                return r;
            }
        }
    }
    let inset = 0.75 * gap;
    for top in [target.y + inset, target.bottom() - h - inset] {
        for left in [target.x + inset, target.right() - w - inset] {
            let r = Rect::new(x(left), y(top), w, h);
            if fits(r) {
                return r;
            }
        }
    }
    Rect::new(x(target.x + inset), y(target.y + inset), w, h)
}

fn info(
    ui: &mut Ui<'_>,
    board: &Board,
    region: Region,
    r: Rect,
    hover: bool,
    toolbar: Rect,
    d: f32,
) -> InfoBar {
    let (w, h) = ui.window_size();
    let fonts = ui.font_system();
    let value = |field: Field| {
        board
            .number
            .as_ref()
            .filter(|e| e.field == field)
            .map_or_else(
                || field.value(region).to_string(),
                |edit| {
                    if edit.text.is_empty() {
                        " ".into()
                    } else {
                        edit.text.clone()
                    }
                },
            )
    };
    let [left, top, width, height] = [Field::X, Field::Y, Field::Width, Field::Height].map(value);
    let pos = format!("X:{left}  Y:{top}");
    let size = format!("{width}×{height} px");
    let effects = !matches!(board.primary, Tool::Long | Tool::Record);
    let style = board.selection_style;
    let round = effects && style.radius > 0;
    let shade = effects && style.shadow;
    let font = Font::ui(14. * d);
    let pos_width = fonts.measure(font, &pos);
    let field_widths = [&left, &top, &width, &height].map(|s| fonts.measure(font, s).max(5. * d));
    let field_offsets = [
        fonts.measure(font, "X:"),
        fonts.measure(font, &format!("X:{left}  Y:")),
        pos_width + 40. * d,
        pos_width + 40. * d + fonts.measure(font, &format!("{width}×")),
    ];
    let dims = pos_width + 40. * d + fonts.measure(font, &size);
    // 24 px icon slots separated by 8 px. The radius slider includes its
    // value, and the shadow color appears only when the effect is active.
    let controls = 56. * d + if round { 144. * d } else { 0. } + if shade { 26. * d } else { 0. };
    let width = dims + 24. * d + if effects { 21. * d + controls } else { 0. };
    let screen = board
        .dock
        .screen((w, h), false, r)
        .bounds
        .intersect(Rect::new(0., 0., w, h));
    let wrap = effects && width > screen.w;
    let width = if wrap {
        dims.max(controls) + 24. * d
    } else {
        width
    };
    let height = if wrap { 72. * d } else { 36. * d };
    let body = info_position(screen, r, (width, height), hover, 4. * d, &[toolbar]);
    let (x, y) = (body.x + 12. * d, body.y);
    let aspect = Rect::new(x + pos_width + 8. * d, y + 6. * d, 24. * d, 24. * d);
    let (ex, ey) = if wrap {
        (x, y + 36. * d)
    } else {
        (x + dims + 21. * d, y)
    };
    let radius = effects.then(|| Rect::new(ex, ey + 6. * d, 24. * d, 24. * d));
    let slider = round.then(|| Rect::new(ex + 32. * d, ey, 100. * d, 36. * d));
    let sx = ex + 32. * d + if round { 144. * d } else { 0. };
    let shadow = effects.then(|| Rect::new(sx, ey + 6. * d, 24. * d, 24. * d));
    let swatch = shade.then(|| Rect::new(sx + 32. * d, ey + 9. * d, 18. * d, 18. * d));
    let fields = [Field::X, Field::Y, Field::Width, Field::Height].map(|field| {
        let idx = field as usize;
        (
            field,
            Rect::new(
                x + field_offsets[idx],
                y + 7. * d,
                field_widths[idx],
                22. * d,
            ),
        )
    });
    let bar = InfoBar {
        body,
        fields,
        aspect,
        radius,
        slider,
        shadow,
        swatch,
    };
    let background = Color::hex(0x1e1e1e).alpha(0.75);
    overlay(ui, body, |p| {
        let local = |r: Rect| Rect::new(r.x - body.x, r.y - body.y, r.w, r.h);
        let (x, y) = (x - body.x, y - body.y);
        let (ex, ey) = (ex - body.x, ey - body.y);
        let body = local(body);
        let aspect = local(aspect);
        let radius = radius.map(local);
        let shadow = shadow.map(local);
        let slider = slider.map(local);
        let swatch = swatch.map(local);

        let text = WHITE.alpha(0.9);
        p.rounded(body, 10. * d, background);
        if let Some(edit) = &board.number {
            let r = local(fields[edit.field as usize].1);
            p.rounded(
                Rect::new(r.x - d, r.y, r.w + 2. * d, r.h),
                3. * d,
                GREEN.alpha(0.36),
            );
            if !edit.fresh {
                let x = if edit.text.is_empty() { r.x } else { r.x + r.w };
                p.rect(Rect::new(x, r.y + 2. * d, d, r.h - 4. * d), GREEN);
            }
        }
        p.text(font, (x, y + 9. * d), pos, text);
        p.text(font, (aspect.x + 32. * d, y + 9. * d), size, text);
        if effects {
            let line = if wrap {
                Rect::new(x, y + 35.5 * d, body.w - 24. * d, 1. * d)
            } else {
                Rect::new(ex - 11. * d, ey + 10. * d, d, 16. * d)
            };
            p.rect(line, WHITE.alpha(0.28));
        }
        for (rect, code, active) in [
            (Some(aspect), '\u{e611}', board.ratio.is_some()),
            (radius, '\u{e61e}', round),
            (shadow, '\u{e61b}', shade),
        ] {
            if let Some(r) = rect {
                let color = if active { GREEN } else { WHITE.alpha(0.7) };
                toolbar::symbol(p, code, (r.x + 12. * d, r.y + 12. * d), 20. * d, color);
            }
        }
        if let Some(r) = slider {
            let (x, y) = (r.x + 7. * d, r.y + 18. * d);
            let limit = board.radius_limit(region);
            let radius = style.radius.min(limit);
            let progress = 86. * d * (radius - 1) as f32 / (limit - 1).max(1) as f32;
            p.rounded(
                Rect::new(x, y - 2. * d, 86. * d, 4. * d),
                2. * d,
                Color::hex(0x333333),
            );
            if progress > 0. {
                p.rounded(Rect::new(x, y - 2. * d, progress, 4. * d), 2. * d, GREEN);
            }
            dot(p, (x + progress, y), 7. * d, Color::hex(0xe0e0e5));
            let label = radius.to_string();
            let width = p.measure(font, &label);
            p.text(
                font,
                (r.x + 122. * d - width * 0.5, y - 9. * d),
                label,
                text,
            );
        }
        if let Some(s) = swatch {
            p.rounded(s, 2. * d, Color::hex(style.color));
            stroke(p, s, 2. * d, d, WHITE.alpha(0.35));
        }
    });
    bar
}

fn lens_position((x, y): Point, (w, h): Point) -> Point {
    // Reconsider the lower right on every move, even after crossing a corner.
    for top in [y + GAP, y - GAP - LENS_H] {
        for left in [x + GAP, x - GAP - LENS_W] {
            if left >= 0. && top >= 0. && left + LENS_W <= w && top + LENS_H <= h {
                return (left, top);
            }
        }
    }
    (
        (x + GAP).clamp(0., (w - LENS_W).max(0.)),
        (y + GAP).clamp(0., (h - LENS_H).max(0.)),
    )
}

fn focus(board: &Board, view: View, pointer: Point) -> (u32, u32) {
    let (x, y) = view.pixel(pointer);
    // Sample the pixel used by automatic selection, including right before
    // a shared edge. Manual handles still snap to the nearest crop edge.
    let (mut x, mut y) = if board.selected.is_none()
        && board.lookup != CaptureLookup::Manual
        && matches!(board.drag, None | Some(Drag::Crop(_, _, false)))
    {
        (hit_pixel(x).max(0) as u32, hit_pixel(y).max(0) as u32)
    } else {
        (x.round() as u32, y.round() as u32)
    };
    // The resize hit band is wider than the magnified patch. Keep the actual
    // edge under the crosshair, while the shell still dodges the pointer.
    if let Some(Drag::Resize(_, dx, dy, _)) = board.drag
        && let Some(r) = board.current()
    {
        x = match dx {
            -1 => r.x,
            1 => r.x + r.w,
            _ => x,
        };
        y = match dy {
            -1 => r.y,
            1 => r.y + r.h,
            _ => y,
        };
    }
    let (w, h) = board.source.size();
    (x.min(w - 1), y.min(h - 1))
}

fn sample(source: &Bitmap, (x, y): (u32, u32)) -> [u8; 3] {
    let i = (y as usize * source.size().0 as usize + x as usize) * 4;
    let rgba = source.rgba();
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn value([r, g, b]: [u8; 3], rgb: bool) -> String {
    if rgb {
        format!("{r},{g},{b}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}")
    }
}

pub(super) fn color_text(board: &Board, view: View, pointer: Point) -> String {
    let text = value(
        sample(&board.source, focus(board, view, pointer)),
        board.rgb,
    );
    if board.rgb {
        format!("rgb({text})")
    } else {
        text
    }
}

fn magnify(
    p: &mut Painter<'_>,
    source: &Bitmap,
    (cx, cy): (u32, u32),
    (x, y): Point,
    scale: Point,
) {
    // Nearest-neighbor magnification of the unmodified source. A source
    // pixel expands to nine physical pixels, regardless of monitor DPI.
    let (w, h) = source.size();
    let (sx, sy) = ((9. * scale.0).max(2.), (9. * scale.1).max(2.));
    let half = CANVAS * 0.5;
    let (rx, ry) = ((half / sx).ceil() as i32, (half / sy).ceil() as i32);
    let (cx, cy) = (cx as i32, cy as i32);
    for dy in (-ry).max(-cy)..ry.min(h as i32 - cy) {
        let top = (half + dy as f32 * sy).max(0.);
        let bottom = (half + (dy + 1) as f32 * sy).min(CANVAS);
        for dx in (-rx).max(-cx)..rx.min(w as i32 - cx) {
            let left = (half + dx as f32 * sx).max(0.);
            let right = (half + (dx + 1) as f32 * sx).min(CANVAS);
            let [r, g, b] = sample(source, ((cx + dx) as u32, (cy + dy) as u32));
            let color = Color::hex(u32::from_be_bytes([0, r, g, b]));
            let cell = Rect::new(x + left, y + top, right - left, bottom - top);
            let radius = [
                left == 0. && top == 0.,
                right == CANVAS && top == 0.,
                right == CANVAS && bottom == CANVAS,
                left == 0. && bottom == CANVAS,
            ];
            if radius.contains(&true) {
                p.rounded(cell, radius.map(|outer| if outer { 2. } else { 0. }), color);
            } else {
                p.rect(cell, color);
            }
        }
    }
    p.line((x + half, y), (x + half, y + CANVAS), 1.5, GREEN);
    p.line((x, y + half), (x + CANVAS, y + half), 1.5, GREEN);
}

fn lens(p: &mut Painter<'_>, board: &Board, view: View, pointer: Point) {
    let (x, y) = (0., 0.);
    let (px, py) = focus(board, view, pointer);
    p.rounded(
        Rect::new(x, y + 1., LENS_W, LENS_H),
        6.,
        Color::hex(0).alpha(0.24),
    );
    p.rounded(Rect::new(x, y, LENS_W, LENS_H), 6., Color::hex(0x1e1e1f));
    magnify(p, &board.source, (px, py), (x + 4., y + 4.), view.scale);

    let color = value(sample(&board.source, (px, py)), board.rgb);
    let rows = [
        (tr("坐标"), "X,Y", format!("{px}, {py}")),
        (if board.rgb { "RGB" } else { tr("色值") }, "HEX", color),
    ];
    let font = Font::ui(12.);
    for (i, (label, compact, text)) in rows.into_iter().enumerate() {
        let top = y + 131. + i as f32 * 20.;
        let right = x + LENS_W - 6. - p.measure(font, &text);
        let title = if x + 10. + p.measure(font, label) <= right {
            label
        } else {
            compact
        };
        p.text(font, (x + 6., top), title, WHITE.alpha(0.75));
        p.text(font, (right, top), text, WHITE);
    }
    let copied = board
        .copied_until
        .is_some_and(|t| t > std::time::Instant::now());
    let (text, ink) = if copied {
        (tr("色值复制成功！"), GREEN)
    } else {
        (tr("按 Ctrl+C 复制色值"), WHITE.alpha(0.45))
    };
    let width = LENS_W - 12.;
    let size = (11. * width / p.measure(Font::ui(11.), text).max(1.)).min(11.);
    let (font, text) = if size >= 9. {
        (Font::ui(size), text)
    } else {
        (
            Font::ui(11.),
            if copied { tr("已复制！") } else { "Ctrl+C" },
        )
    };
    p.text(font, (x + 6., y + 171.), text, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hovering_converges_at_the_same_rate_on_faster_displays() {
        let large = Rect::new(0., 0., 1280., 720.);
        let child = Rect::new(350., 100., 180., 45.);
        let step = |at, ms| chase(at, child, (0.8, 0.8), Duration::from_millis(ms));
        let one = step(large, 16);
        let two = step(step(large, 8), 8);
        assert!(one.x > 0. && one.x < child.x);
        assert!((one.x - two.x).abs() < 0.001 && (one.h - two.h).abs() < 0.001);
        assert_eq!(step(large, 2000), one);
        assert_eq!((0..10).fold(large, |r, _| step(r, 16)), child);
    }

    #[test]
    fn picker_switches_quadrant_at_each_edge_without_sticking() {
        let size = (800., 600.);
        for (cursor, expected) in [
            ((0., 0.), (12., 12.)),
            ((799., 0.), (659., 12.)),
            ((0., 599.), (12., 397.)),
            ((799., 599.), (659., 397.)),
            ((400., 300.), (412., 312.)),
        ] {
            assert_eq!(lens_position(cursor, size), expected);
        }
        assert_eq!(lens_position((60., 55.), (110., 110.)), (0., 0.));
    }

    #[test]
    fn picker_uses_frozen_physical_pixels_in_both_formats() {
        let mut pixels = RgbaImage::new(160, 90);
        pixels[(42, 17)] = Rgba([0, 171, 254, 255]);
        pixels[(159, 89)] = Rgba([7, 99, 32, 255]);
        let shot = Shot {
            x: -160,
            y: -90,
            rgba: pixels,
        };
        let mut board = Board::new(shot, Action::Long, false).unwrap();
        let view = View::new((80., 45.), board.full(), false, 0.);
        assert_eq!(color_text(&board, view, (21., 8.5)), "#00ABFE");
        board.rgb = true;
        assert_eq!(color_text(&board, view, (21., 8.5)), "rgb(0,171,254)");
        assert_eq!(color_text(&board, view, (80., 45.)), "rgb(7,99,32)");
    }

    struct Overlay(Board);
    impl cpui::App for Overlay {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let (w, h) = ui.window_size();
            let view = View::new((w, h), self.0.full(), false, 0.);
            ui.container(Style::stack().fill()).children(|ui| {
                ui.canvas(w, h)
                    .paint(|p| p.rect(view.bounds, Color::hex(0x808080)));
                let toolbar = Toolbar::new(&self.0, (w, h)).bounds();
                draw(ui, &mut self.0, view, Some((15., 15.)), toolbar);
            });
        }
    }

    #[test]
    fn info_prefers_free_space_outside_the_target_on_its_own_monitor() {
        let screen = Rect::new(800., 0., 800., 600.);
        let target = Rect::new(800., 0., 400., 600.);
        let info = info_position(screen, target, (300., 36.), false, 4., &[]);
        assert_eq!(info.x, 1204.);
        assert!(!overlaps(info, target));
        let toolbar = Rect::new(800., 0., 400., 60.);
        let inside = info_position(screen, screen, (300., 36.), false, 4., &[toolbar]);
        assert!(!overlaps(inside, toolbar));
        assert!(inside.x >= 800. && inside.right() <= 1600.);
    }

    #[test]
    fn info_controls_follow_the_bar_above_an_upward_toolbar() {
        let shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::new(900, 480),
        };
        let mut app = Overlay(Board::new(shot, Action::Long, false).unwrap());
        app.0.primary = Tool::Copy;
        app.0.selected = Some(Region {
            x: 180,
            y: 200,
            w: 600,
            h: 270,
        });
        app.0.selection_style.shadow = true;
        app.0.selection_style.radius = 64;
        let mut frame = cpui::Offscreen::new_transparent(900., 480., 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        ctx.frame(&mut frame, &mut app);
        let toolbar = Toolbar::new(&app.0, (900., 480.)).bounds();
        let info = app.0.info.get().unwrap();
        assert!(toolbar.y + toolbar.h < 200.);
        assert!(!overlaps(info.body, toolbar));
        let click = |r: Rect| info.hit((r.x + r.w * 0.5, r.y + r.h * 0.5)).unwrap();
        for (field, area) in info.fields {
            assert_eq!(click(area), InfoAction::Number(field));
        }
        assert_eq!(click(info.aspect), InfoAction::Aspect);
        assert_eq!(click(info.radius.unwrap()), InfoAction::Radius);
        let slider = info.slider.unwrap();
        assert_eq!(click(slider), InfoAction::Slider(slider));
        assert_eq!(click(info.shadow.unwrap()), InfoAction::Shadow);
        assert_eq!(click(info.swatch.unwrap()), InfoAction::Swatch);
        assert_eq!(
            info.hit((info.body.x + 4., info.body.y + 18.)),
            Some(InfoAction::Body)
        );
        assert_eq!(info.hit((0., 0.)), None);
        let pixels = &frame.snapshot().pixels;
        assert!((67..=71).contains(&(pixels[208 * 900 + 188] & 255)));
        assert_eq!(pixels[265 * 900 + 245], 0xff808080);
        app.0.selected = None;
        ctx.frame(&mut frame, &mut app);
        assert!(app.0.info.get().is_none());
    }

    #[test]
    fn scaled_info_controls_report_one_change_at_the_end_of_each_drag() {
        let shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::new(1200, 750),
        };
        let mut app = Overlay(Board::new(shot, Action::Capture, false).unwrap());
        app.0.select(Region {
            x: 48,
            y: 100,
            w: 920,
            h: 370,
        });
        let screen = Rect::new(0., 0., 1200., 750.);
        app.0.dock.screens.push(dock::Screen {
            bounds: screen,
            work: screen,
            scale: 1.5,
        });
        let mut frame = cpui::Offscreen::new_transparent(screen.w, screen.h, 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        ctx.frame(&mut frame, &mut app);
        let at = |r: Rect| (r.x + r.w * 0.5, r.y + r.h * 0.5);
        let info = app.0.info.get().unwrap();
        assert_eq!(info.body.h, 54.);
        assert!(info.slider.is_none() && info.swatch.is_none());
        assert!(app.0.info_press(at(info.radius.unwrap())));
        assert_eq!(app.0.take_selection_style().unwrap().radius, 20);
        ctx.frame(&mut frame, &mut app);
        let info = app.0.info.get().unwrap();
        let track = info.slider.unwrap();
        assert_eq!(track.w, 150.);
        assert!(app.0.info_press((track.x + 1., at(track).1)));
        assert_eq!(app.0.selection_style.radius, 1);
        assert!(app.0.take_selection_style().is_none());
        app.0.motion(
            View::new((screen.w, screen.h), app.0.full(), false, 0.),
            (track.right(), at(track).1),
        );
        assert!(app.0.take_selection_style().is_none());
        app.0.finish(None);
        assert_eq!(app.0.take_selection_style().unwrap().radius, 124);
        assert_eq!(app.0.export_style(app.0.selected.unwrap()).radius, 185);
        assert!(app.0.take_selection_style().is_none());
        assert!(app.0.info_press(at(info.shadow.unwrap())));
        assert!(app.0.take_selection_style().unwrap().shadow);
        ctx.frame(&mut frame, &mut app);
        assert_eq!(app.0.info.get().unwrap().swatch.unwrap().w, 27.);
    }

    #[test]
    fn border_follows_the_profile_without_tinting_the_saved_crop() {
        let pixel = Rgba([40, 90, 150, 255]);
        let shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::from_pixel(600, 400, pixel),
        };
        let mut app = Overlay(Board::new(shot, Action::Capture, false).unwrap());
        let area = Region {
            x: 200,
            y: 100,
            w: 240,
            h: 160,
        };
        app.0.hover = Some(area);
        let mut cfg = crate::desktop::ToolsConfig::default();
        let mut frame = cpui::Offscreen::new_transparent(600., 400., 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        for color in [0x34c759, 0xee2266, 0x000000] {
            cfg.capture_border_color = color;
            cfg.auto_qr = !cfg.auto_qr;
            app.0.configure_capture(&cfg);
            assert_eq!(app.0.auto_qr, cfg.auto_qr);
            ctx.frame(&mut frame, &mut app);
            let snap = frame.snapshot();
            for (x, y) in [(260, 100), (200, 150), (439, 150), (260, 259)] {
                assert_eq!(snap.pixels[y * 600 + x], 0xff000000 | color);
            }
            if app.0.selected.is_none() {
                app.0.select(area);
            }
        }
        let exported = app.0.closing_image().unwrap();
        assert_eq!(exported.dimensions(), (240, 160));
        assert!(exported.pixels().all(|p| *p == pixel));
    }

    #[test]
    fn hover_is_undimmed_and_confirmed_crop_has_eight_handles() {
        let shot = Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::from_pixel(600, 400, Rgba([40, 90, 150, 255])),
        };
        let mut app = Overlay(Board::new(shot, Action::Long, false).unwrap());
        app.0.hover = Some(Region {
            x: 200,
            y: 100,
            w: 240,
            h: 160,
        });
        let mut frame = cpui::Offscreen::new_transparent(600., 400., 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        ctx.frame(&mut frame, &mut app);
        assert!(app.0.info.get().is_none());
        let pixels = &frame.snapshot().pixels;
        assert_eq!(pixels[300 * 600 + 500], 0xff808080);
        // A magnified source cell, away from the cross and metadata.
        assert_eq!(pixels[60 * 600 + 60], 0xff285a96);
        app.0.selected = app.0.hover.take();
        ctx.frame(&mut frame, &mut app);
        let info = app.0.info.get().unwrap();
        assert!(info.radius.is_none() && info.shadow.is_none());
        let pixels = &frame.snapshot().pixels;
        assert_eq!(pixels[180 * 600 + 320], 0xff808080);
        assert!((67..=71).contains(&(pixels[300 * 600 + 500] & 255)));
        for y in [101, 180, 259] {
            for x in [201, 320, 439] {
                if (x, y) != (320, 180) {
                    assert_eq!(pixels[y * 600 + x], 0xffffffff, "handle at {x},{y}");
                }
            }
        }
    }
}
