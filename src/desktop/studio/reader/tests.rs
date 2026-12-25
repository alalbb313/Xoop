use super::*;
use crate::desktop::{Action, capture::Shot};
use image::Rgba;

fn document() -> Document {
    let source = RgbaImage::from_pixel(600, 280, Rgba([255; 4]));
    Document::from_ocr(
        &source,
        (
            "Xoop 文字识别\n拖动选择文字，也可以直接编辑。\nCompare with the original capture."
                .into(),
            vec![
                Some([0.06, 0.22, 0.76, 0.35]),
                Some([0.06, 0.47, 0.94, 0.57]),
                Some([0.06, 0.70, 0.88, 0.79]),
            ],
        ),
    )
}

#[test]
fn edit_keeps_utf8_boundaries_and_selected_line_order() {
    let mut doc = document();
    doc.select(Caret(1, "拖动".len()), Caret(0, 5));
    assert_eq!(doc.output(), "文字识别\n拖动");
    doc.edit(None, "移动");
    assert_eq!(doc.output().lines().next().unwrap(), "Xoop 移动");
    doc.edit(Some(Key::Left), "");
    doc.edit(Some(Key::Backspace), "");
    assert_eq!(doc.output().lines().next().unwrap(), "Xoop 动");
    doc.select_all();
    assert!(doc.selected());
    assert_eq!(doc.output().lines().count(), 3);
}

#[test]
fn comparison_fits_negative_monitor_and_preserves_pixel_size() {
    let work = Rect::new(-1440., 0., 1440., 840.);
    let area = Rect::new(-780., 220., 340., 330.);
    assert_eq!(
        compare_frame(area, work, (550., 330.), 8.),
        Rect::new(-1338., 220., 550., 330.)
    );
    let large = compare_frame(area, work, (3000., 3000.), 8.);
    assert!(large.x >= work.x && large.right() <= work.right());
    assert!(large.y >= work.y && large.bottom() <= work.bottom());
    assert_eq!(large.w, large.h);
}

const AREA: [i32; 4] = [206, 100, 600, 280];
struct TestApp(Board, Reader, Response);
impl TestApp {
    fn new() -> Self {
        let mut board = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::from_pixel(1024, 546, Rgba([255; 4])),
            },
            Action::Capture,
            false,
        )
        .unwrap();
        board.preselect(AREA);
        Self(
            board,
            Reader {
                revealed: Some(Instant::now() - Duration::from_secs(1)),
                doc: document(),
                ..Reader::default()
            },
            Response::None,
        )
    }
}
impl cpui::App for TestApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let response = self.1.ui(ui, &mut self.0);
        if !matches!(response, Response::None) {
            self.2 = response;
        }
    }
}

#[test]
fn offscreen_drag_and_escape_do_not_move_or_cancel_selection() {
    let mut app = TestApp::new();
    let mut view = cpui::Offscreen::new_transparent(1024., 546., 1.).unwrap();
    let mut ctx = cpui::Context::new(cpui::Theme::light());
    ctx.frame(&mut view, &mut app);
    for (x, y, pressed, released) in [
        (220., 218., true, false),
        (771., 263., false, false),
        (771., 263., false, true),
    ] {
        ctx.input.pointer = Some((x, y));
        ctx.input.down = !released;
        ctx.input.pressed = pressed;
        ctx.input.released = released;
        ctx.frame(&mut view, &mut app);
    }
    assert_eq!(app.1.doc.output(), "拖动选择文字，也可以直接编辑。");
    ctx.input.push_key(Key::SelectAll);
    ctx.frame(&mut view, &mut app);
    assert_eq!(app.1.doc.output().lines().count(), 3);
    ctx.input.push_key(Key::Escape);
    ctx.frame(&mut view, &mut app);
    assert!(matches!(app.2, Response::Clear));
    assert_eq!(app.0.screen_rect(), Some(AREA));
}

#[test]
fn pending_recognition_cannot_export_an_image_in_place_of_text() {
    let mut app = TestApp::new();
    app.1.revealed = None;
    let mut view = cpui::Offscreen::new_transparent(1024., 546., 2.).unwrap();
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    ctx.frame(&mut view, &mut app);
    // Click confirm and translate while scanning, then switch OCR off.
    for x in [970., 803., 761.] {
        for pressed in [true, false] {
            ctx.input.pointer = Some((x, 405.));
            ctx.input.pressed = pressed;
            ctx.input.down = pressed;
            ctx.input.released = !pressed;
            ctx.frame(&mut view, &mut app);
        }
        if x == 761. {
            assert!(matches!(app.2, Response::Clear));
        } else {
            assert!(matches!(app.2, Response::None));
        }
        assert_eq!(app.0.screen_rect(), Some(AREA));
    }
}

#[test]
fn ocr_button_switches_out_of_translation_in_one_click_even_while_scanning() {
    let mut app = TestApp::new();
    let image = RgbaImage::from_pixel(600, 280, Rgba([255; 4]));
    let (_tx, rx) = mpsc::channel();
    app.1 = Reader {
        pending: Some((Arc::new(image.clone()), rx)),
        scan: Some(Instant::now()),
        ..Reader::default()
    };
    app.1.translate_inline(Some((0, 1)));
    let mut view = cpui::Offscreen::new_transparent(1024., 546., 1.).unwrap();
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    ctx.frame(&mut view, &mut app);
    for pressed in [true, false] {
        ctx.input.pointer = Some((761., 405.));
        ctx.input.pressed = pressed;
        ctx.input.down = pressed;
        ctx.input.released = !pressed;
        ctx.frame(&mut view, &mut app);
    }
    let Response::Board(Output::Ocr(pixels)) = app.2 else {
        panic!("expected OCR");
    };
    assert_eq!(pixels, image);
    assert!(app.1.resume(&pixels));
    assert!(app.1.inline.is_none() && app.1.pending.is_some());
    assert_eq!(app.0.screen_rect(), Some(AREA));
}

#[test]
fn same_pixels_reuse_pending_and_finished_ocr_but_not_edited_text() {
    let image = RgbaImage::from_pixel(600, 280, Rgba([255; 4]));
    let (tx, rx) = mpsc::channel();
    let mut app = TestApp::new();
    app.1 = Reader {
        pending: Some((Arc::new(image.clone()), rx)),
        scan: Some(Instant::now() - SCAN),
        ..Reader::default()
    };
    app.1.hide();
    assert!(app.1.resume(&image));
    let expected = document().output();
    assert!(tx.send(Ok(document())).is_ok());
    let mut view = cpui::Offscreen::new_transparent(1024., 546., 1.).unwrap();
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    ctx.frame(&mut view, &mut app);
    assert_eq!(app.1.cached_text(&image).unwrap(), expected);
    app.1.doc.select_all();
    app.1.doc.edit(None, "replaced");
    app.1.hide();
    let mut different = image.clone();
    different[(33, 34)] = Rgba([1, 2, 3, 255]);
    assert!(!app.1.resume(&different));
    assert!(
        !app.1
            .resume(&RgbaImage::from_pixel(280, 600, Rgba([255; 4])))
    );
    assert!(app.1.resume(&image));
    assert!(app.1.pending.is_none());
    assert_eq!(app.1.doc.output(), expected);
    assert!(!app.1.hidden);
}

#[test]
fn main_toolbar_translates_inside_capture_after_hovering_ocr() {
    for scale in [1., 1.5, 2.] {
        let mut app = TestApp::new();
        let mut view = cpui::Offscreen::new_transparent(1024., 546., scale).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        // Hover the OCR trigger first. Translation must remain accessible
        // from the primary toolbar when the QR-only popup is visible.
        let r = app.0.translate_anchor((1024., 546.)).unwrap();
        for (x, y) in [(761., 405.), (r.x + r.w * 0.5, r.y + r.h * 0.5)] {
            ctx.input.pointer = Some((x, y));
            ctx.frame(&mut view, &mut app);
        }
        for pressed in [true, false] {
            ctx.input.down = pressed;
            ctx.input.pressed = pressed;
            ctx.input.released = !pressed;
            ctx.frame(&mut view, &mut app);
        }
        assert!(
            matches!(app.2,Response::Board(Output::InlineTranslate(ref pixels)) if pixels.dimensions()==(600,280))
        );
        assert_eq!(app.0.screen_rect(), Some(AREA));
    }
}

#[test]
fn in_place_translation_preserves_boxes_and_restores_ocr_without_mutating_the_capture() {
    let mut app = TestApp::new();
    let source = RgbaImage::from_pixel(600, 280, Rgba([255; 4]));
    app.1.original = Some(bitmap(source.clone()));
    app.1.pristine = document();
    let original = app.1.pristine.output();
    let output = "Text recognition\nSelect or edit text.\n与原图对比。";
    assert!(app.1.pristine.translated("missing row").is_none());
    app.1.doc = app.1.pristine.translated(output).unwrap();
    let mut view = cpui::Offscreen::new_transparent(1024., 546., 1.5).unwrap();
    let mut ctx = cpui::Context::new(cpui::Theme::light());
    ctx.frame(&mut view, &mut app);
    assert_eq!(app.1.doc.output(), output);
    assert_eq!(app.1.doc.hit((60., 78.), false).unwrap().0, 0);
    assert_eq!(app.1.doc.hit((60., 145.), false).unwrap().0, 1);
    assert_eq!(app.1.doc.hit((60., 210.), false).unwrap().0, 2);
    assert_eq!(
        app.1.cached_text(&source).as_deref(),
        Some(original.as_str())
    );
    app.1.hide();
    assert!(app.1.resume(&source));
    assert_eq!(app.1.doc.output(), original);
    assert_eq!(app.0.screen_rect(), Some(AREA));
}

#[test]
fn translation_image_uses_full_pixel_size_without_selection_chrome() {
    let original = bitmap(RgbaImage::from_pixel(600, 280, Rgba([255; 4])));
    let mut r = Reader {
        revealed: Some(Instant::now()),
        doc: document(),
        original: Some(original),
        ..Default::default()
    };
    r.translate_inline(Some((0, 1)));
    assert!(r.translated_pixels().is_none());
    r.translate_image = true;
    let clean = r.translated_pixels().unwrap();
    assert_eq!(clean.dimensions(), (600, 280));
    assert!(clean.pixels().any(|p| p[0] < 100));
    assert_eq!(clean[(599, 279)], Rgba([255; 4]));
    r.doc.select(Caret(1, 0), Caret(1, "拖动".len()));
    assert_eq!(r.doc.output(), "拖动");
    assert_eq!(r.pin_text().unwrap(), document().output());
    assert_eq!(r.translated_pixels().unwrap(), clean);
}

#[test]
fn explicitly_copying_translation_as_image_wins_over_disabled_ocr_auto_copy() {
    struct Confirm(Reader, Response);
    impl cpui::App for Confirm {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.1 = self.0.confirm(ui, None);
        }
    }
    let pixels = RgbaImage::from_pixel(600, 280, Rgba([255; 4]));
    let mut reader = Reader {
        original: Some(bitmap(pixels.clone())),
        doc: document(),
        revealed: Some(Instant::now()),
        translate_image: true,
        image_only: true,
        ..Default::default()
    };
    reader.translate_inline(Some((0, 1)));
    let mut app = Confirm(reader, Response::None);
    let mut view = cpui::Offscreen::new_transparent(100., 100., 1.).unwrap();
    let mut ctx = cpui::Context::new(cpui::Theme::light());
    ctx.frame(&mut view, &mut app);
    assert!(matches!(&app.1, Response::Board(Output::Copy(image)) if image != &pixels));
    app.0.translate_image = false;
    view.invalidate();
    ctx.frame(&mut view, &mut app);
    assert!(matches!(&app.1, Response::Board(Output::Copy(image)) if image == &pixels));
}

#[test]
fn quick_pin_uses_the_visible_translation_but_rack_hang_keeps_the_crop() {
    let TestApp(mut board, mut reader, _) = TestApp::new();
    let crop = board.pin_selection().unwrap();
    reader.original = Some(bitmap(crop.clone()));
    reader.translate_inline(Some((0, 1)));
    reader.translate_image = true;
    let shown = reader.translated_pixels().unwrap();
    assert_ne!(shown, crop);
    let mut studio = Studio {
        board: Some(board),
        reader: Some(reader),
        ..Default::default()
    };
    assert_eq!(studio.quick_selection(Action::QuickPin).unwrap(), shown);
    assert_eq!(studio.quick_selection(Action::RackHang).unwrap(), crop);
    assert!(studio.quick_selection(Action::Translate).is_none());
    studio.reader.as_mut().unwrap().hide();
    assert_eq!(studio.quick_selection(Action::QuickPin).unwrap(), crop);
}

#[test]
fn save_shortcut_in_ocr_exports_the_selection_and_preserves_the_document() {
    let mut app = TestApp::new();
    let mut view = cpui::Offscreen::new_transparent(1024., 546., 1.).unwrap();
    let mut ctx = cpui::Context::new(cpui::Theme::light());
    let original = app.1.doc.output();
    ctx.frame(&mut view, &mut app);
    ctx.input.push_shortcut(Shortcut::command('s'));
    ctx.frame(&mut view, &mut app);
    assert!(
        matches!(app.2, Response::Board(Output::Save(ref image)) if image.dimensions() == (600,280))
    );
    assert_eq!(app.1.doc.output(), original);
    assert_eq!(app.0.screen_rect(), Some(AREA));
}

#[test]
fn ocr_hover_buttons_and_select_all_reset_drag_without_cutting_the_result() {
    let area = Rect::new(0., 0., 600., 280.);
    let controls = buttons(area);
    assert_eq!(controls[0].1, Rect::new(514., 10., 34., 34.));
    assert_eq!(controls[1].1, Rect::new(556., 10., 34., 34.));
    let mut app = TestApp::new();
    let mut cx = cpui::Context::new(cpui::Theme::dark());
    let mut view = cpui::Offscreen::new_transparent(1024., 546., 1.).unwrap();
    cx.frame(&mut view, &mut app);
    let original = app.1.doc.all_text();
    app.1.doc.select_box((5., 5.), (590., 260.));
    cx.input.push_key(Key::SelectAll);
    cx.frame(&mut view, &mut app);
    assert!(app.1.doc.marquee.is_none() && app.1.drag.is_none());
    cx.input.push_key(Key::Cut);
    cx.frame(&mut view, &mut app);
    assert_eq!(app.1.doc.output(), original);
    assert!(matches!(app.2, Response::None));
}

#[test]
fn comparison_falls_back_to_right_then_above_without_enlarging() {
    let work = Rect::new(-1000., -200., 1000., 700.);
    let left = Rect::new(-995., -100., 220., 180.);
    assert_eq!(
        compare_frame(left, work, (220., 180.), 8.),
        Rect::new(-767., -100., 220., 180.)
    );
    let centered = Rect::new(-760., 130., 520., 180.);
    assert_eq!(
        compare_frame(centered, work, (500., 160.), 8.),
        Rect::new(-750., -38., 500., 160.)
    );
}

#[test]
fn inspecting_original_does_not_destroy_a_prior_selection() {
    let mut app = TestApp::new();
    let mut view = cpui::Offscreen::new_transparent(1024., 546., 1.).unwrap();
    let mut ctx = cpui::Context::new(cpui::Theme::light());
    ctx.frame(&mut view, &mut app);
    app.1.doc.select(Caret(0, 0), Caret(0, 4));
    ctx.input.pointer = Some((260., 178.));
    ctx.input.down = true;
    ctx.input.pressed = true;
    ctx.frame(&mut view, &mut app);
    app.1.drag.as_mut().unwrap().time = Instant::now() - HOLD;
    ctx.input.pressed = false;
    ctx.input.down = false;
    ctx.input.released = true;
    ctx.frame(&mut view, &mut app);
    assert_eq!(app.1.doc.output(), "Xoop");
    assert!(app.1.drag.is_none());
    assert!(app.1.last_press.is_none());
}
