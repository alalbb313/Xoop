use super::*;
const GREEN: Color = Color::hex(0x34c759);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Cell(usize),
    New,
    Delete,
    Save,
    Play,
    Mic,
    Audio,
    Gif,
    Done,
    Discard,
    SaveVideo,
    Leave,
    Stay,
}

impl Action {
    pub(super) fn glyph(self, s: &State) -> (char, &'static str, bool) {
        match self {
            Self::New => ('\u{e69a}', "创建快照", false),
            Self::Delete => ('\u{e65b}', "删除快照", false),
            Self::Save | Self::SaveVideo => ('\u{e635}', "保存为", false),
            Self::Play => (
                if s.recording() && !s.paused() {
                    '\u{e645}'
                } else {
                    '\u{e646}'
                },
                if !s.recording() {
                    "开始录制"
                } else if s.paused() {
                    "继续录制"
                } else {
                    "暂停录像"
                },
                s.recording(),
            ),
            Self::Mic => ('\u{e63b}', "录制麦克风", !s.gif && s.mic),
            Self::Audio => ('\u{e644}', "录制系统声音", !s.gif && s.system),
            Self::Gif => (
                match s.gif_format.extension() {
                    "png" => '\u{e6a5}',
                    "webp" => '\u{e6a6}',
                    _ => '\u{e6a3}',
                },
                "录制动图",
                s.gif,
            ),
            Self::Done => ('\u{e616}', "完成录制", false),
            Self::Discard => ('\u{e624}', "取消录制", false),
            _ => (' ', "", false),
        }
    }
}

struct CapturePrompt {
    lines: Vec<&'static str>,
    scale: f32,
    // In local coordinates, excluding the caret. Layout::area includes it.
    body: Rect,
}

impl CapturePrompt {
    const PAD: f32 = 16.;
    const TOP: f32 = 14.;
    const LINE: f32 = 20.;

    fn layout(
        screen: dock::Screen,
        close: Option<(Rect, Rect)>,
        fonts: &cpui::FontSystem,
        question: &'static str,
    ) -> Layout {
        let work = screen.work;
        let font = Font::ui(14.);
        let measure = |text: &str| fonts.measure(font, text);
        let button = (measure(tr("取消")).max(measure(tr("退出"))).ceil() + 24.).max(82.);
        let row = 2. * button + 12.;
        let limit = (work.w / screen.scale - 16. - 2. * Self::PAD)
            .min(328.)
            .max(row);

        // Prefer word boundaries. For unspaced text, keep each shaped cluster intact.
        let mut lines = Vec::new();
        let mut rest = question;
        while measure(rest) > limit {
            let mut ends = Vec::new();
            fonts.clusters(font, rest, cpui::TextDirection::of(rest), |c| {
                ends.push(c.range.end)
            });
            ends.sort_unstable();
            let n = ends.partition_point(|&i| measure(&rest[..i]) <= limit);
            let Some(&end) = ends[..n].last() else { break };
            let cut = ends[..n]
                .iter()
                .rev()
                .copied()
                .find(|&i| rest[i..].starts_with(' ') || rest[..i].ends_with(['，', '。']))
                .unwrap_or(end);
            lines.push(&rest[..cut]);
            rest = rest[cut..].trim_start();
        }
        lines.push(rest);

        let width = lines
            .iter()
            .fold(row, |w, line| w.max(measure(line)))
            .ceil()
            + 2. * Self::PAD;
        let y = Self::TOP + lines.len() as f32 * Self::LINE + 12.;
        let height = y + 32. + 12.;
        let mut scale = screen
            .scale
            .min(work.w / (width + 16.))
            .min(work.h / (height + 16.));
        let (area, anchor, body_y) = if let Some((panel, close)) = close {
            // The close button can be reordered or on a wrapped row. Point to
            // its actual centre, but clear every row of the main toolbar.
            let center = close.x + close.w * 0.5;
            let room = (work.bottom() - panel.bottom()).max(panel.y - work.y);
            // A wrapped toolbar on a short display can leave neither side
            // quite tall enough. Avoid shrinking text to an unreadable size.
            scale = scale.min((room / (height + toolbar::POPUP_GAP)).max(0.75 * scale));
            let below = dock::below(work, panel, (height + toolbar::POPUP_GAP) * scale, true);
            let tip = toolbar::POPUP_TIP * scale;
            let gap = toolbar::POPUP_GAP * scale - tip;
            let frame_h = height * scale + tip;
            let top = if below {
                panel.bottom() + gap
            } else {
                panel.y - gap - frame_h
            };
            let area = screen.fit((center - width * scale * 0.5, top), width * scale, frame_h);
            (
                area,
                Some((center - area.x, !below)),
                if below { tip } else { 0. },
            )
        } else {
            // A hidden or collapsed toolbar has no visible button to point to.
            let area = Rect::new(
                work.x + (work.w - width * scale) * 0.5,
                work.y + (work.h - height * scale) * 0.5,
                width * scale,
                height * scale,
            );
            (area, None, 0.)
        };
        let body = Rect::new(0., body_y, area.w, height * scale);
        let rect = |x: f32| Rect::new(x * scale, body_y + y * scale, button * scale, 32. * scale);
        let right = width - Self::PAD;
        Layout {
            area,
            buttons: vec![
                (Action::Stay, rect(right - row)),
                (Action::Leave, rect(right - button)),
            ],
            anchor,
            capture: Some(Self { lines, scale, body }),
        }
    }
}

#[test]
fn capture_prompt_tracks_reordered_close_buttons_and_flips_on_their_monitor() {
    let fonts = cpui::FontSystem::new(&cpui::FontSet::default()).unwrap();
    let work = Rect::new(1280., 40., 960., 680.);
    for scale in [1., 1.25, 1.5, 2.] {
        let screen = dock::Screen {
            bounds: work,
            work,
            scale,
        };
        let slot = 42. * scale;
        for bottom in [false, true] {
            let y = if bottom {
                work.bottom() - 2. * slot
            } else {
                work.y
            };
            let panel = Rect::new(work.x, y, work.w, 2. * slot);
            for x in [work.x, work.x + 320., work.right() - slot] {
                let button = Rect::new(x, y, slot, slot);
                let layout = CapturePrompt::layout(
                    screen,
                    Some((panel, button)),
                    &fonts,
                    "已有标注，确定取消并关闭吗？",
                );
                let r = layout.area;
                let (tip, above) = layout.anchor.unwrap();
                let body = layout.capture.as_ref().unwrap().body;
                assert_eq!(above, bottom);
                assert!((r.x + tip - x - slot / 2.).abs() < 0.001);
                assert!(r.x >= work.x && r.right() <= work.right());
                assert!(r.y >= work.y && r.bottom() <= work.bottom());
                let gap = if above {
                    panel.y - r.y - body.bottom()
                } else {
                    r.y + body.y - panel.bottom()
                };
                assert!((gap - toolbar::POPUP_GAP * scale).abs() < 0.001);
                for &(action, rect) in &layout.buttons {
                    let at = (r.x + rect.x + rect.w * 0.5, r.y + rect.y + rect.h * 0.5);
                    assert!(layout.hit(at) == Some(action));
                }
            }
        }
    }
}

#[test]
fn capture_prompt_fits_the_work_area_and_keeps_both_buttons_below_the_question() {
    let fonts = cpui::FontSystem::new(&cpui::FontSet::default()).unwrap();
    let layout = |work, scale, text| {
        CapturePrompt::layout(
            dock::Screen {
                bounds: work,
                work,
                scale,
            },
            None,
            &fonts,
            text,
        )
    };
    let work = Rect::new(700., 30., 900., 540.);
    let short = layout(work, 1., "已有标注，确定取消并关闭吗？");
    assert!(short.area.w < 430.);
    assert_eq!(short.area.h, 90.);
    let large = layout(work, 1.5, "已有标注，确定取消并关闭吗？");
    assert_eq!(large.area.h, short.area.h * 1.5);
    assert_eq!(large.area.w, short.area.w * 1.5);

    let work = Rect::new(900., 28., 184., 105.);
    let long = layout(
        work,
        2.,
        "This screenshot has annotations. Cancel and close?",
    );
    let prompt = long.capture.as_ref().unwrap();
    assert!(prompt.lines.len() > 1);
    let area = long.area;
    assert!(area.x >= work.x && area.right() <= work.right());
    assert!(area.y >= work.y && area.bottom() <= work.bottom());
    let bottom = CapturePrompt::TOP + prompt.lines.len() as f32 * CapturePrompt::LINE;
    for &(key, r) in &long.buttons {
        assert!(r.y > bottom * prompt.scale && r.bottom() <= area.h);
        assert!(r.x >= 0. && r.right() <= area.w);
        let mid = (area.x + r.x + r.w * 0.5, area.y + r.y + r.h * 0.5);
        assert!(long.hit(mid) == Some(key));
    }
}

pub(super) struct Layout {
    pub area: Rect,
    buttons: Vec<(Action, Rect)>,
    anchor: Option<(f32, bool)>,
    capture: Option<CapturePrompt>,
}
impl Layout {
    pub(super) fn new(
        board: &Board,
        bar: &Toolbar,
        size: Point,
        fonts: &cpui::FontSystem,
    ) -> Option<Self> {
        let s = &board.media;
        let slot = board.appearance.slot();
        let screen = board.dock.screen(size, bar.panel.w <= 0., bar.panel);
        let work = screen.work;
        let (w, h) = (work.w, work.h);
        use self::Action::*;
        if s.confirm {
            if s.confirm_capture && !s.discard_recording {
                let close = bar.rect(Tool::Cancel);
                let mut screen = board.dock.screen(size, false, close.unwrap_or(bar.panel));
                screen.work = screen.work.intersect(Rect::new(0., 0., size.0, size.1));
                return Some(CapturePrompt::layout(
                    screen,
                    close.map(|button| (bar.panel, button)),
                    fonts,
                    tr("已有标注，确定取消并关闭吗？"),
                ));
            }
            let width = (w - 20.).clamp(240., 430.);
            let area = Rect::new(
                work.x + (w - width) * 0.5,
                work.y + (h - 140.) * 0.5,
                width,
                140.,
            );
            return Some(Self {
                area,
                buttons: vec![
                    (Stay, Rect::new(width - 194., 94., 82., 32.)),
                    (Leave, Rect::new(width - 100., 94., 82., 32.)),
                ],
                anchor: None,
                capture: None,
            });
        }
        if board.dock.hidden || board.dock.collapsed {
            return None;
        }
        let tool = s.panel?;
        let button = bar.rect(tool)?;
        let n = s.pages.len();
        let cols = n.min(5);
        let rows = n.div_ceil(5).min(3);
        let grid_w = (cols as f32 * 72. - 12.).max(0.);
        let grid_h = rows as f32 * 57.;
        let side = slot - 8.;
        let step = side + 4.;
        let mut buttons = vec![];
        let (width, height) = if tool == Tool::Snapshot {
            let width = grid_w.max(3. * step - 4.) + 24.;
            for (i, key) in [New, Delete, Save].into_iter().enumerate() {
                buttons.push((
                    key,
                    Rect::new(
                        (width - 3. * step + 4.) * 0.5 + i as f32 * step,
                        6.,
                        side,
                        side,
                    ),
                ));
            }
            let offset = s.first_row.min(n.div_ceil(5).saturating_sub(3)) * 5;
            for i in 0..15.min(n - offset) {
                buttons.push((
                    Cell(offset + i),
                    Rect::new(
                        (width - grid_w) * 0.5 + (i % 5) as f32 * 72.,
                        side + 18. + (i / 5) as f32 * 57.,
                        60.,
                        45.,
                    ),
                ));
            }
            // The empty album is only the action row. With cards, the
            // first row starts at side+18 and the last leaves a 12 px inset.
            (width, side + if n == 0 { 12. } else { 18. + grid_h })
        } else {
            for (i, key) in [Play, Audio, Mic, Gif, SaveVideo, Discard, Done]
                .into_iter()
                .enumerate()
            {
                buttons.push((
                    key,
                    Rect::new(
                        8. + i as f32 * step + if i == 0 { 0. } else { 62. },
                        6.,
                        side,
                        side,
                    ),
                ));
            }
            (7. * step + 74., side + 12.)
        };
        let scale = screen.scale.min(w / width).min(h / height).max(0.25);
        let (width, height) = (width * scale, height * scale);
        for (_, r) in &mut buttons {
            r.x *= scale;
            r.y *= scale;
            r.w *= scale;
            r.h *= scale;
        }
        let center = button.x + button.w / 2.;
        let above = !dock::below(work, bar.panel, height + 8., true);
        let y = if above {
            bar.panel.y - height - 8.
        } else {
            bar.panel.y + bar.panel.h + 8.
        };
        let area = screen.fit((center - 0.5 * width, y), width, height);
        Some(Self {
            area,
            buttons,
            anchor: Some(((center - area.x).clamp(12., width - 12.), above)),
            capture: None,
        })
    }
    fn cards(&self) -> impl DoubleEndedIterator<Item = (usize, Rect)> + '_ {
        self.buttons.iter().filter_map(|&(key, r)| match key {
            Action::Cell(index) => Some((index, r)),
            _ => None,
        })
    }

    pub(super) fn scroll_step(&self, (x, y): Point) -> isize {
        let Some((_, first)) = self.cards().next() else {
            return 0;
        };
        if x < self.area.x || x > self.area.right() {
            return 0;
        }
        let inset = first.h * 0.3;
        let y = y - self.area.y;
        if y < first.y + inset {
            -1
        } else if y > self.cards().next_back().unwrap().1.bottom() - inset {
            1
        } else {
            0
        }
    }

    pub(super) fn insertion(&self, (x, y): Point) -> Option<(usize, Rect)> {
        let (start, first) = self.cards().next()?;
        let (last, _) = self.cards().next_back()?;
        let scale = first.w / 60.;
        let row = (((y - self.area.y - first.y) / (57. * scale)).floor() as usize)
            .min((last - start) / 5);
        let mut slot = (start, first);
        for (i, r) in self.cards().skip(row * 5).take(5) {
            if x < self.area.x + r.x + r.w * 0.5 {
                return Some((
                    i,
                    Rect::new((r.x - 6. * scale).max(first.x), r.y, 2. * scale, r.h),
                ));
            }
            slot = (
                i + 1,
                Rect::new(r.right() + 3. * scale, r.y, 2. * scale, r.h),
            );
        }
        Some(slot)
    }

    pub fn hit(&self, pos: Point) -> Option<Action> {
        let pos = (pos.0 - self.area.x, pos.1 - self.area.y);
        self.buttons
            .iter()
            .find(|(_, r)| inside(*r, pos))
            .map(|(a, _)| *a)
    }
    pub(super) fn draw(&self, ui: &mut Ui<'_>, s: &State, pos: Option<Point>, dark: bool) {
        use self::Action::*;
        let icon = if dark {
            Color::hex(0xe0e0e5)
        } else {
            Color::hex(0x515151)
        };
        let bg = if dark { Color::hex(0x1e1e1f) } else { WHITE };
        let area = self.area;
        let scale = self.capture.as_ref().map_or(1., |prompt| prompt.scale);
        let hover = pos.and_then(|p| self.hit(p));
        if s.confirm && self.capture.is_none() {
            let (w, h) = ui.window_size();
            overlay(ui, Rect::new(0., 0., w, h), |p| {
                p.rect(Rect::new(0., 0., w, h), Color::hex(0).alpha(0.30))
            });
        }
        let mut tip = None;
        overlay(ui, area, |p| {
            let icon = if let (Some(prompt), Some((x, above))) = (&self.capture, self.anchor) {
                toolbar::qr_bubble(p, prompt.body, x, !above, scale, dark)
            } else {
                let mut frame = Path::new();
                frame.rounded_rect(Rect::new(0.5, 0.5, area.w - 1., area.h - 1.), 10. * scale);
                p.fill_path(&frame, cpui::FillRule::NonZero, bg);
                p.stroke_path(&frame, cpui::StrokeStyle::new(1.), icon.alpha(0.15));
                icon
            };
            if let Some(prompt) = &self.capture {
                for (i, &line) in prompt.lines.iter().enumerate() {
                    let y = CapturePrompt::TOP + i as f32 * CapturePrompt::LINE;
                    p.text(
                        Font::ui(14. * scale),
                        (CapturePrompt::PAD * scale, prompt.body.y + y * scale),
                        line,
                        icon,
                    );
                }
            } else if s.confirm {
                let font = Font::ui(14.);
                let mut line = String::new();
                let mut y = 17.;
                let question = if s.discard_recording {
                    tr("放弃本次录制并退出吗？")
                } else {
                    tr("快照有未保存的修改，退出演示画布后会丢失。确定退出吗？")
                };
                for c in question.chars() {
                    if p.measure(font, &line) > area.w - 52. {
                        p.text(font, (18., y), &line, icon);
                        line.clear();
                        y += 20.;
                    }
                    line.push(c);
                }
                p.text(font, (18., y), line, icon);
            }
            for &(key, r) in &self.buttons {
                let mid = (r.x + r.w * 0.5, r.y + r.h * 0.5);
                let hot = hover == Some(key);
                if let Cell(_) = key {
                    p.rounded(
                        r,
                        r.w / 12.,
                        if dark {
                            Color::hex(0x333333)
                        } else {
                            Color::hex(0xe5e5e5)
                        },
                    );
                    continue;
                }
                if matches!(key, Stay | Leave) {
                    p.rounded(
                        r,
                        8. * scale,
                        if key == Leave {
                            Color::hex(0xff383c)
                        } else {
                            icon.alpha(if hot { 0.16 } else { 0.08 })
                        },
                    );
                    let label = tr(if key == Leave { "退出" } else { "取消" });
                    let font = Font::ui(14. * scale);
                    p.text(
                        font,
                        (mid.0 - p.measure(font, label) * 0.5, mid.1 - 9. * scale),
                        label,
                        if key == Leave { WHITE } else { icon },
                    );
                    continue;
                }
                if key == Play {
                    let sec = s.elapsed();
                    let text = format!("{:02}:{:02}", sec / 60, sec % 60);
                    let font = Font::ui(14.);
                    p.text(
                        font,
                        (
                            r.right() + (area.w - 7. * r.w) * 0.345 - p.measure(font, &text) * 0.5,
                            mid.1 - 9.,
                        ),
                        text,
                        icon,
                    );
                }
                let (glyph, title, on) = key.glyph(s);
                if hot && !s.disabled(key) {
                    p.rounded(r, 8., icon.alpha(0.09));
                    tip = Some((tr(title), mid.0 + area.x));
                }
                let color = match key {
                    Discard => Color::hex(0xff383c),
                    Done => GREEN,
                    _ if on => GREEN,
                    _ => icon,
                };
                toolbar::symbol(
                    p,
                    glyph,
                    mid,
                    (r.w - 8.).clamp(14., 21.),
                    if s.disabled(key) {
                        color.alpha(0.4)
                    } else {
                        color
                    },
                );
            }
        });
        if self.capture.is_none()
            && let Some((x, above)) = self.anchor
        {
            overlay(
                ui,
                Rect::new(
                    area.x + x - 6.,
                    if above {
                        area.bottom() - 1.
                    } else {
                        area.y - 6.
                    },
                    12.,
                    7.,
                ),
                |p| {
                    for i in 0..6 {
                        let i = i as f32;
                        p.rect(
                            Rect::new(i, if above { i } else { 5. - i }, 12. - 2. * i, 1.),
                            bg,
                        );
                    }
                },
            );
        }
        for &(key, r) in &self.buttons {
            if let Cell(i) = key {
                let rect = Rect::new(area.x + r.x, area.y + r.y, r.w, r.h);
                thumbnail(ui, rect, &s.pages[i].thumb, i, s.selected == Some(i));
            }
        }
        if s.moving
            && let Some((Cell(i), _)) = s.press
            && let Some((x, y)) = pos
            && let Some(page) = s.pages.get(i)
        {
            if let Some((_, r)) = self.insertion((x, y)) {
                overlay(ui, Rect::new(area.x + r.x, area.y + r.y, r.w, r.h), |p| {
                    p.rounded(Rect::new(0., 0., r.w, r.h), r.w * 0.5, GREEN);
                });
            }
            if let Some((_, r)) = self.cards().next() {
                thumbnail(
                    ui,
                    Rect::new(x - r.w / 2., y - r.h / 2., r.w, r.h),
                    &page.thumb,
                    i,
                    false,
                );
            }
        }
        if let Some((text, x)) = tip
            && s.press.is_none()
        {
            let w = ui.window_size().0;
            let width = 200_f32.min(w);
            let x = (x - width * 0.5).clamp(0., w - width);
            overlay(
                ui,
                Rect::new(
                    x,
                    if area.y >= 32. {
                        area.y - 30.
                    } else {
                        area.bottom() + 7.
                    },
                    width,
                    24.,
                ),
                |p| {
                    let f = Font::ui(12.);
                    let w = p.measure(f, text);
                    p.rounded(
                        Rect::new((width - w) * 0.5 - 9., 0., w + 18., 23.),
                        7.,
                        Color::hex(0x1e1e1e).alpha(0.94),
                    );
                    p.text(f, ((width - w) * 0.5, 4.), text, WHITE);
                },
            );
        }
    }
}

// Contain the complete source in the 60x45 card. Cache a 2x rounded
// alpha mask so dragging a toolbar never rescales the original desktop.
pub(super) fn card_image(source: &Bitmap) -> Bitmap {
    let (w, h) = source.size();
    let scale = (120. / w as f64).min(90. / h as f64);
    let iw = (scale * w as f64).round().clamp(1., 120.) as u32;
    let ih = (scale * h as f64).round().clamp(1., 90.) as u32;
    let image = image::ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, source.rgba()).unwrap();
    let scaled = image::imageops::thumbnail(&image, iw, ih);
    let mut pixels = RgbaImage::new(120, 90);
    image::imageops::replace(
        &mut pixels,
        &scaled,
        i64::from((120 - iw) / 2),
        i64::from((90 - ih) / 2),
    );
    for (x, y, p) in pixels.enumerate_pixels_mut() {
        let dx = (9.5 - x.min(119 - x) as f32).max(0.);
        let dy = (9.5 - y.min(89 - y) as f32).max(0.);
        if dx > 0. && dy > 0. {
            p[3] = (p[3] as f32 * (10.5 - dx.hypot(dy)).clamp(0., 1.)).round() as u8;
        }
    }
    Bitmap::from_rgba(120, 90, pixels.into_raw()).unwrap()
}

fn thumbnail(ui: &mut Ui<'_>, r: Rect, image: &Bitmap, i: usize, selected: bool) {
    ui.container(Style::row().absolute().left(r.x).top(r.y).size(r.w, r.h))
        .children(|ui| {
            ui.image(image).size(r.w, r.h);
        });
    overlay(ui, r, |p| {
        let scale = r.w / 60.;
        let number = (i + 1).to_string();
        let f = Font::ui(10. * scale);
        let w = p.measure(f, &number);
        p.rounded(
            Rect::new(3. * scale, 3. * scale, 18. * scale, 13. * scale),
            3. * scale,
            Color::hex(0).alpha(0.55),
        );
        p.text(f, (12. * scale - w * 0.5, 3. * scale), number, WHITE);
        if selected {
            let mut path = Path::new();
            path.rounded_rect(
                Rect::new(scale, scale, r.w - 2. * scale, r.h - 2. * scale),
                4. * scale,
            );
            p.stroke_path(&path, cpui::StrokeStyle::new(2. * scale), GREEN);
        }
    });
}
