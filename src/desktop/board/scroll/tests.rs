use super::*;
const SIZE: Point = (1100., 720.);
const AREA: Region = Region {
    x: 108,
    y: 86,
    w: 620,
    h: 494,
};
struct App(Board, Option<Output>);
impl cpui::App for App {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if let Some(output) = self.0.ui(ui) {
            self.1 = Some(output);
        }
    }
}
fn page(height: u32) -> RgbaImage {
    RgbaImage::from_fn(AREA.w, height, |x, y| {
        let line = y % 140;
        let c = if x < 24 || x >= AREA.w - 24 || line < 10 || line > 130 {
            [245, 248, 251]
        } else if x < 28 {
            [60, 176, 112]
        } else if (50..136).contains(&x) && (28..114).contains(&line) {
            [
                36 + (y / 140 * 17 % 140) as u8,
                95 + (y / 140 * 17 % 114) as u8,
                (x + 72) as u8,
            ]
        } else if x > 164 && (32..47).contains(&line) && x < 390 {
            [34, 54, 76]
        } else if (62..110).contains(&line) && line % 18 < 7 && x > 164 && x < 562 - line / 18 * 10
        {
            [183, 198, 211]
        } else {
            [255, 255, 255]
        };
        Rgba([c[0], c[1], c[2], 255])
    })
}
fn scene() -> Board {
    let mut rgba = RgbaImage::from_pixel(SIZE.0 as u32, SIZE.1 as u32, Rgba([204, 219, 232, 255]));
    image::imageops::overlay(&mut rgba, &page(AREA.h), AREA.x.into(), AREA.y.into());
    let mut board = Board::new(
        Shot {
            x: -1260,
            y: -20,
            rgba,
        },
        Action::Capture,
        false,
    )
    .unwrap();
    board.select(AREA);
    board
}
fn long() -> Board {
    let mut board = scene();
    assert!(board.command(Tool::Long).is_none());
    board.command(Tool::ScrollEdit);
    let frame = page(1550);
    board.source = Bitmap::from_rgba(AREA.w, 1550, frame.into_raw()).unwrap();
    board.selected = Some(board.full());
    board
}
fn center(r: Rect) -> Point {
    (r.x + r.w * 0.5, r.y + r.h * 0.5)
}
#[test]
fn long_capture_replaces_the_frozen_desktop_with_a_translucent_mask() {
    let mut a = App(scene(), None);
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut frame = cpui::Offscreen::new_transparent(SIZE.0, SIZE.1, 1.).unwrap();
    let alpha = |frame: &cpui::Offscreen, x: usize| {
        frame.snapshot().pixels[320 * SIZE.0 as usize + x] >> 24
    };
    ctx.frame(&mut frame, &mut a);
    assert_eq!(alpha(&frame, 32), 255);
    assert_eq!(alpha(&frame, 320), 255);

    a.0.command(Tool::Long);
    ctx.frame(&mut frame, &mut a);
    assert!((116..=120).contains(&alpha(&frame, 32)));
    // The undimmed area must still accept the very first wheel message.
    assert_eq!(alpha(&frame, 320), 1);
    for edit in [true, false] {
        a.0.command(Tool::ScrollEdit);
        ctx.frame(&mut frame, &mut a);
        assert_eq!(a.0.scroll_editing(), edit);
        assert!((116..=120).contains(&alpha(&frame, 32)));
        assert_eq!(alpha(&frame, 320), 255);
        assert_eq!(a.0.screen_rect(), Some([-1152, 66, 620, 494]));
    }
}
#[test]
fn wheel_outside_the_long_crop_neither_nudges_it_nor_starts_a_capture() {
    let mut a = App(scene(), None);
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut frame = cpui::Offscreen::new_transparent(SIZE.0, SIZE.1, 1.).unwrap();
    a.0.command(Tool::Long);
    for at in [(32., 320.), (840., 320.), (320., 15.), (320., 705.)] {
        ctx.input.pointer = Some(at);
        ctx.input.scroll = 60.;
        ctx.frame(&mut frame, &mut a);
        assert_eq!(a.0.selected, Some(AREA));
        assert!(a.0.scroll.is_none());
    }
}
#[test]
fn only_the_side_preview_accepts_inspection_drags_while_the_page_scrolls() {
    let b = long();
    let geo = b.scroll_layout(SIZE, &Toolbar::new(&b, SIZE));
    let i = b.scroll.as_ref().unwrap().inspect;
    let main = center(geo.main);
    assert!(i.hit(main, geo, b.full(), false, true).is_none());
    assert!(!geo.hit_side((geo.main.right() - 1., main.1), false));
    assert!(matches!(
        i.hit(main, geo, b.full(), false, false),
        Some(DragView::Pan(..))
    ));
    assert!(matches!(
        i.hit(center(geo.side), geo, b.full(), false, true),
        Some(DragView::Scrub(_))
    ));
}
#[test]
fn sidebar_samples_source_pixels_at_preview_resolution_without_changing_document_coordinates() {
    let source = RgbaImage::from_fn(640, 2048, |x, y| {
        Rgba([(x / 8) as u8, y as u8, (y / 256) as u8, 255])
    });
    let thumb = Thumbnail::new(&source, 160.);
    assert_eq!(thumb.image.size(), (160, 512));
    assert_eq!(thumb.image.rgba().len(), source.as_raw().len() / 16);
    for (x, y) in [(0, 0), (25, 137), (159, 511)] {
        let i = (y as usize * 160 + x as usize) * 4;
        assert_eq!(&thumb.image.rgba()[i..i + 4], &source[(x * 4, y * 4)].0);
    }
    let mut b = long();
    let size = b.source.size();
    let s = b.scroll.as_mut().unwrap();
    s.thumbnail = Some(thumb);
    let extent = s.extent(AREA);
    assert_eq!((extent.w, extent.h), source.dimensions());
    let layout = b.scroll_layout(SIZE, &Toolbar::new(&b, SIZE));
    assert_eq!(layout.max, 2048. - AREA.h as f32);
    assert_eq!(b.source.size(), size);
    let tall = Thumbnail::new(&RgbaImage::new(32, 32768), 210.);
    assert_eq!(tall.image.size(), (8, 8192));
}

#[test]
fn preview_throttling_never_defers_first_final_inspected_or_prepended_frames() {
    let start = Instant::now();
    let now = start + Duration::from_millis(32);
    for n in [2_000_000, 8_000_000, 24_000_000, 64_000_000] {
        assert_eq!(preview_delay(None, now, true, 0, n), None);
        assert_eq!(preview_delay(Some(start), now, false, 0, n), None);
        assert_eq!(preview_delay(Some(start), now, true, 30, n), None);
        assert_eq!(
            preview_delay(Some(start), start + Duration::from_millis(130), true, 0, n),
            None
        );
    }
    assert_eq!(preview_delay(Some(start), now, true, 0, 2_000_000), None);
    assert_eq!(
        preview_delay(Some(start), now, true, 0, 8_000_000),
        Some(Duration::from_millis(8))
    );
    assert_eq!(
        preview_delay(Some(start), now, true, 0, 24_000_000),
        Some(Duration::from_millis(40))
    );
    assert_eq!(
        preview_delay(Some(start), now, true, 0, 64_000_000),
        Some(Duration::from_millis(98))
    );
}
#[test]
fn same_window_long_toolbar_uses_original_order_and_selection_edge() {
    use Tool::*;
    let mut b = scene();
    b.command(Long);
    let bar = Toolbar::new(&b, SIZE);
    let tools = |bar: &Toolbar| bar.buttons.iter().map(|(t, _)| *t).collect::<Vec<_>>();
    assert_eq!(
        tools(&bar),
        [
            Grip,
            Scroll,
            ScrollOffset,
            ScrollEdit,
            Pin,
            Save,
            Cancel,
            Copy
        ]
    );
    assert!((bar.panel.right() - 728.).abs() < 1.);
    assert!(bar.panel.y >= 580.);
    assert_eq!(b.screen_rect(), Some([-1152, 66, 620, 494]));
    b.command(ScrollEdit);
    let edit = Toolbar::new(&b, SIZE);
    assert_eq!(
        tools(&edit),
        [
            Grip, Box, Arrow, Pen, Text, Number, Mosaic, Eraser, Undo, Save, Cancel, Copy
        ]
    );
    assert!(b.scroll_editing());
    assert_eq!(b.screen_rect(), Some([-1152, 66, 620, 494]));
    b.edit_scroll();
    assert_eq!(tools(&Toolbar::new(&b, SIZE)), tools(&bar));
}
#[test]
fn offset_adds_the_exact_exterior_rows_once_and_restores_the_physical_crop() {
    let mut b = scene();
    let column = b.original_crop(Region {
        y: 0,
        h: b.full().h,
        ..AREA
    });
    b.command(Tool::Long);
    b.command(Tool::ScrollOffset);
    assert!(b.offsetting() && !b.scrolling());
    let bounds = b.screen_rect();
    b.scroll_offset_wheel(120);
    assert_eq!(b.scroll.as_ref().unwrap().area.y, 0);
    b.scroll_offset_wheel(-600);
    let s = b.scroll.as_ref().unwrap();
    assert_eq!(s.area.y, s.desktop.h - AREA.h);
    assert_eq!(s.live.page().image, column);
    assert!(!s.live.active());
    b.command(Tool::ScrollOffset);
    assert!(!b.offsetting());
    assert_eq!(b.screen_rect(), bounds);
    assert_eq!(b.scroll.as_ref().unwrap().live.page().viewport(), AREA.y);
    b.command(Tool::ScrollOffset);
    b.scroll_offset_wheel(-120);
    b.command(Tool::ScrollEdit);
    assert!(b.scroll_editing() && !b.offsetting());
    assert_eq!(b.screen_rect(), bounds);
    assert_eq!(b.scroll_image(), column);
}

#[test]
fn offset_wheel_outside_the_crop_takes_over_auto_without_scrolling_the_page() {
    let mut a = App(scene(), None);
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut frame = cpui::Offscreen::new_transparent(SIZE.0, SIZE.1, 1.).unwrap();
    a.0.command(Tool::Long);
    a.0.command(Tool::ScrollOffset);
    a.0.command(Tool::Scroll);
    assert!(a.0.scrolling());
    ctx.input.pointer = Some((20., 20.));
    ctx.input.scroll = 60.;
    ctx.frame(&mut frame, &mut a);
    assert!(!a.0.scrolling());
    let s = a.0.scroll.as_ref().unwrap();
    assert_eq!(s.area.y, AREA.y + 96);
    assert_eq!(s.live.page().image.height(), AREA.h + 96);
    assert!(!s.live.active());
}

#[test]
fn pan_and_four_edges_share_one_crop_for_copy_save_and_pin() {
    let mut b = long();
    let g = b.scroll_layout(SIZE, &Toolbar::new(&b, SIZE));
    let full = b.full();
    let i = &mut b.scroll.as_mut().unwrap().inspect;
    for (x, y) in [(-1, 0), (1, 0), (0, 1), (0, -1)] {
        let p = (
            full.w as f32 * (x + 1) as f32 / 2.,
            full.h as f32 * (y + 1) as f32 / 2.,
        );
        assert!(
            matches!(i.hit(g.preview.screen(p),g,full,true,false),Some(DragView::Trim(dx,dy,true)) if dx==x && dy==y)
        );
        assert!(matches!(
            i.hit(g.preview.screen(p), g, full, false, false),
            Some(DragView::Scrub(_))
        ));
    }
    for (dx, dy, x, y) in [
        (-1, 0, 12., 50.),
        (0, -1, 12., 50.),
        (1, 0, 604., 1505.),
        (0, 1, 604., 1505.),
    ] {
        i.drag = Some(DragView::Trim(dx, dy, true));
        i.update(g.preview.screen((x, y)), g, full);
    }
    i.drag = Some(DragView::Scrub(0.5));
    i.update((g.side.x, g.side.bottom()), g, full);
    assert_eq!(i.top, g.max);
    i.drag = None;
    let expected = image::imageops::crop_imm(&page(1550), 12, 50, 592, 1455).to_image();
    for tool in [Tool::Copy, Tool::Save, Tool::Pin] {
        match b.command(tool) {
            Some(Output::Save(p) | Output::Pin(p) | Output::Copy(p)) => assert_eq!(p, expected),
            _ => panic!("missing output"),
        }
    }
}
#[test]
fn wheel_scroll_and_strokes_share_physical_coordinates_after_entering_edit() {
    let mut a = App(long(), None);
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut view = cpui::Offscreen::new(SIZE.0, SIZE.1, 1.).unwrap();
    ctx.input.pointer = Some((280., 320.));
    ctx.input.scroll = 60.;
    ctx.frame(&mut view, &mut a);
    let at = a.0.scroll.as_ref().unwrap().inspect.top;
    assert!((at - 0.8 * 494.).abs() < 0.1);
    a.0.command(Tool::Pen);
    for (down, point) in [(true, (270., 240.)), (false, (480., 240.))] {
        ctx.input.pointer = Some(point);
        ctx.input.pressed = down;
        ctx.input.down = down;
        ctx.input.released = !down;
        ctx.frame(&mut view, &mut a);
    }
    let y = (at + 240. - AREA.y as f32).round() as u32;
    assert!(a.0.thumbnail_safe());
    assert_eq!(a.0.scroll_image()[(245, y)], Rgba([255, 39, 44, 255]));
    ctx.input.secondary = true;
    ctx.frame(&mut view, &mut a);
    ctx.input.secondary = true;
    ctx.frame(&mut view, &mut a);
    assert!(!a.0.scroll_editing() && a.1.is_none());
    a.0.edit_scroll();
    assert_eq!(a.0.marks().count(), 1);
    a.0.undo(false);
    assert_eq!(a.0.scroll_image(), page(1550));
}
#[test]
fn cpui_scroll_down_and_up_pan_both_the_page_and_side_preview() {
    let mut a = App(long(), None);
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut view = cpui::Offscreen::new(SIZE.0, SIZE.1, 1.).unwrap();
    let geo = a.0.scroll_layout(SIZE, &Toolbar::new(&a.0, SIZE));
    for (surface, step) in [
        (geo.main, 0.8 * geo.main.h / geo.page.scale.1),
        (geo.side, 9.6 / geo.preview.scale.1),
    ] {
        for (scroll, expected) in [(60., step), (0., step), (-60., 0.)] {
            ctx.input.pointer = Some(center(surface));
            ctx.input.scroll = scroll;
            ctx.frame(&mut view, &mut a);
            let actual = a.0.scroll.as_ref().unwrap().inspect.top;
            assert!((actual - expected).abs() < 0.1, "{actual} != {expected}");
        }
    }
}
#[test]
fn video_preflight_is_adjustable_and_records_only_selection_with_annotations() {
    use Tool::*;
    use media::Control::*;
    let mut b = scene();
    assert!(b.command(Record).is_none());
    assert!(!b.media.recording());
    let bar = Toolbar::new(&b, SIZE);
    for t in [
        Through,
        Video(Play),
        Video(Clock),
        Video(Audio),
        Video(Mic),
        Box,
        Arrow,
        Pen,
        Text,
        Number,
        Mosaic,
        Eraser,
        Undo,
        Video(Gif),
        Save,
        Cancel,
        Copy,
    ] {
        let r = bar.rect(t).unwrap();
        assert_eq!(bar.hit(center(r)), Some(t));
    }
    assert!(b.video_disabled(Save));
    assert!(b.video_disabled(Copy));
    let view = View::new(SIZE, b.full(), false, 0.);
    b.command(Pen);
    b.begin(view, &bar, (202., 160.));
    b.motion(view, (350., 160.));
    b.finish(None);
    let base = page(AREA.h);
    let pixels = b.recording_frame(Some(base.clone())).unwrap();
    assert_eq!(pixels.dimensions(), (AREA.w, AREA.h));
    assert_eq!(pixels[(160, 74)], Rgba([255, 39, 44, 255]));
    assert_eq!(pixels[(500, 74)], base[(500, 74)]);
    assert!(b.recording_frame(Some(page(AREA.h + 1))).is_none());
}

#[test]
fn trim_tracks_the_active_line_and_keeps_forty_pixels() {
    let mut b = long();
    let g = b.scroll_layout(SIZE, &Toolbar::new(&b, SIZE));
    let full = b.full();
    let i = &mut b.scroll.as_mut().unwrap().inspect;
    i.drag = Some(DragView::Trim(0, -1, true));
    i.update(g.preview.screen((40., 680.)), g, full);
    assert_eq!(i.top, 680. - 247.);
    i.update(g.preview.screen((40., 1650.)), g, full);
    i.drag = Some(DragView::Trim(1, 0, true));
    i.update(g.preview.screen((0., 680.)), g, full);
    assert_eq!((i.crop(full).w, i.crop(full).h), (40, 40));
}
#[test]
fn initial_controls_and_mode_switch_disarm_inline_reading() {
    let mut b = scene();
    b.configure_initial();
    assert!(!b.editing_tool());
    b.command(Tool::Long);
    assert!(b.editing_tool());
    let mut b = scene();
    b.command(Tool::Record);
    assert!(b.editing_tool());
}

#[test]
fn live_pen_sampling_is_independent_of_repaints_and_keeps_the_release_point() {
    for mode in [
        None,
        Some(Tool::Dashed),
        Some(Tool::Shape(geometry::Control::Soft)),
    ] {
        let mut b = scene();
        b.command(Tool::Pen);
        if let Some(t) = mode {
            b.command(t);
        }
        let bar = Toolbar::new(&b, SIZE);
        let view = View::new(SIZE, b.full(), false, 0.);
        b.begin(view, &bar, (200., 200.));
        for _ in 0..4 {
            b.pointer_motion(view, (300., 200.), false);
        }
        b.pointer_motion(view, (320., 210.), true);
        b.finish(None);
        let m = b.marks().next().unwrap();
        assert_eq!(m.points, [(200., 200.), (300., 200.), (320., 210.)]);
        assert_eq!(m.points.len(), m.ticks.len());
    }
}
