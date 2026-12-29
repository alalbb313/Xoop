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

#[cfg(unix)]
#[test]
fn comparison_uses_the_screen_containing_most_of_the_selection() {
    use crate::{layout::Rect as Native, platform::Screen};
    let screens = [
        Screen {
            bounds: Native::new(0., 0., 1920., 1080.),
            work: Native::new(0., 32., 1920., 1048.),
        },
        Screen {
            bounds: Native::new(-2880., 0., 2880., 1800.),
            work: Native::new(-2880., 44., 2880., 1700.),
        },
    ];
    assert_eq!(
        comparison_work_area(Rect::new(-200., 40., 240., 140.), &screens),
        Some(Rect::new(-2880., 44., 2880., 1700.))
    );
    assert_eq!(
        comparison_work_area(Rect::new(-20., 80., 440., 120.), &screens),
        Some(Rect::new(0., 32., 1920., 1048.))
    );
    assert_eq!(
        comparison_work_area(Rect::new(2000., 0., 100., 120.), &screens),
        None
    );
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
    assert!(app.1.resume(&pixels, Default::default()));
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
    let other_language = capture::OcrOptions {
        locale: if app.1.recognition.locale == "ja" {
            "de"
        } else {
            "ja"
        },
        ..app.1.recognition
    };
    assert!(!app.1.resume(&image, other_language));
    assert!(app.1.resume(&image, Default::default()));
    let expected = document().output();
    assert!(tx.send(Ok(document())).is_ok());
    let mut view = cpui::Offscreen::new_transparent(1024., 546., 1.).unwrap();
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    ctx.frame(&mut view, &mut app);
    assert_eq!(
        app.1.cached_text(&image, Default::default()).unwrap(),
        expected
    );
    assert!(app.1.cached_text(&image, other_language).is_none());
    app.1.doc.select_all();
    app.1.doc.edit(None, "replaced");
    app.1.hide();
    let mut different = image.clone();
    different[(33, 34)] = Rgba([1, 2, 3, 255]);
    assert!(!app.1.resume(&different, Default::default()));
    assert!(!app.1.resume(
        &RgbaImage::from_pixel(280, 600, Rgba([255; 4])),
        Default::default()
    ));
    assert!(app.1.resume(&image, Default::default()));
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
        app.1.cached_text(&source, Default::default()).as_deref(),
        Some(original.as_str())
    );
    app.1.hide();
    assert!(app.1.resume(&source, Default::default()));
    assert_eq!(app.1.doc.output(), original);
    assert_eq!(app.0.screen_rect(), Some(AREA));
}

#[test]
fn layout_changes_keep_translation_and_never_recopy_or_discard_edits() {
    let fonts = cpui::FontSystem::new(&crate::desktop::ocr_fonts()).unwrap();
    let mut pristine = document();
    pristine.fit_source_at(&fonts, 1.);
    let translation = "Text recognition\nSelect or edit text.\n与原图对比。";
    for translated in [false, true] {
        let doc = if translated {
            pristine
                .translated_with_fonts(translation, &fonts, false)
                .unwrap()
        } else {
            pristine.clone()
        };
        let before = doc.all_text();
        let mut reader = Reader {
            doc,
            pristine: pristine.clone(),
            translation_text: translated.then(|| translation.to_owned()),
            fresh: true,
            ..Default::default()
        };
        assert!(reader.apply_layout(1., &fonts));
        for scale in [1.25, 1.5, 2., 1.] {
            assert!(reader.pristine.needs_scale(scale));
            assert!(!reader.apply_layout(scale, &fonts));
            assert!(!reader.pristine.needs_scale(scale));
            assert_eq!(reader.doc.all_text(), before);
        }
        for reflow in [true, false] {
            reader.reflow = reflow;
            assert!(!reader.apply_layout(1., &fonts));
            assert_eq!(reader.applied_reflow, reflow);
            assert_eq!(reader.doc.all_text(), before);
        }
        reader.doc.select(Caret(0, 0), Caret(0, 0));
        reader.doc.edit(None, "编辑");
        reader.reflow = true;
        assert!(!reader.apply_layout(1., &fonts));
        assert!(!reader.applied_reflow);
        assert!(reader.doc.all_text().starts_with("编辑"));
    }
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
    assert_eq!(r.translated_pixels().unwrap(), clean);
    let Some(PinText::Ready {
        document: pin,
        text,
    }) = r.take_pin_text(&clean)
    else {
        panic!("missing translation for pin");
    };
    assert_eq!(text, document().output());
    assert!(!pin.selected());
    assert_eq!(pin.output(), text);
}

#[test]
fn automatic_copy_controls_only_publication_and_selected_text_beats_image_copy() {
    let pixels = RgbaImage::from_pixel(600, 280, Rgba([255; 4]));
    let mut reader = Reader {
        original: Some(bitmap(pixels.clone())),
        doc: document(),
        revealed: Some(Instant::now()),
        translate_image: true,
        auto_copy: false,
        ..Default::default()
    };
    assert!(reader.copy_payload(CopyIntent::Automatic).is_none());
    for mode in [
        CopyIntent::Button,
        CopyIntent::Shortcut,
        CopyIntent::Confirm,
    ] {
        assert!(
            matches!(reader.copy_payload(mode), Some(Content::Text(text)) if text == document().all_text())
        );
    }
    reader.translate_inline(Some((0, 1)));
    assert!(reader.copy_payload(CopyIntent::Automatic).is_none());
    assert!(
        matches!(reader.copy_payload(CopyIntent::Confirm), Some(Content::Image(image)) if image != pixels)
    );
    reader.auto_copy = true;
    assert!(
        matches!(reader.copy_payload(CopyIntent::Automatic), Some(Content::Image(image)) if image != pixels)
    );
    reader.doc.select(Caret(1, 0), Caret(1, "拖动".len()));
    for mode in [CopyIntent::Button, CopyIntent::Shortcut] {
        assert!(matches!(reader.copy_payload(mode), Some(Content::Text(text)) if text == "拖动"));
    }
    reader.translate_image = false;
    reader.auto_copy = false;
    assert!(
        matches!(reader.copy_payload(CopyIntent::Confirm), Some(Content::Text(text)) if text == document().all_text())
    );
}

#[test]
fn translated_copy_shortcut_never_turns_the_clipboard_payload_into_a_file() {
    let mut reader = Reader {
        original: Some(bitmap(RgbaImage::from_pixel(600, 280, Rgba([255; 4])))),
        doc: document(),
        revealed: Some(Instant::now()),
        translate_image: true,
        ..Default::default()
    };
    reader.translate_inline(Some((0, 1)));
    let copied = reader.copy_with(
        CopyIntent::Shortcut,
        |payload| matches!(payload, Content::Image(img) if img.dimensions() == (600, 280)),
    );
    assert!(matches!(copied, Response::Copied));
    let confirmed = reader.copy_with(CopyIntent::Confirm, |_| panic!());
    assert!(matches!(confirmed, Response::Board(Output::Copy(_))));
}

#[test]
fn failed_translation_does_not_copy_its_source_until_explicit_ocr() {
    let pixels = RgbaImage::from_pixel(600, 280, Rgba([255; 4]));
    let mut reader = Reader {
        original: Some(bitmap(pixels.clone())),
        pristine: document(),
        doc: document(),
        revealed: Some(Instant::now()),
        auto_copy: true,
        translate_image: true,
        reflow: true,
        ..Default::default()
    };
    reader.translate_inline(Some((0, 1)));
    reader.showing_source = true;
    assert!(reader.copy_payload(CopyIntent::Automatic).is_none());
    assert!(matches!(
        reader.copy_payload(CopyIntent::Button),
        Some(Content::Text(_))
    ));
    assert!(reader.resume(&pixels, Default::default()));
    assert!(matches!(
        reader.copy_payload(CopyIntent::Automatic),
        Some(Content::Text(_))
    ));
}

#[test]
fn pin_reuses_in_flight_ocr_only_for_the_identical_crop() {
    let pixels = RgbaImage::new(600, 280);
    let (send, receive) = mpsc::channel();
    let mut reader = Reader {
        pending: Some((Arc::new(pixels.clone()), receive)),
        ..Default::default()
    };
    let changed = RgbaImage::from_pixel(600, 280, Rgba([255; 4]));
    assert!(reader.take_pin_text(&changed).is_none());
    let Some(PinText::Pending(result)) = reader.take_pin_text(&pixels) else {
        panic!("missing pending job");
    };
    assert!(reader.pending.is_none());
    assert!(send.send(Ok(document())).is_ok());
    assert_eq!(
        result.try_recv().unwrap().unwrap().output(),
        document().all_text()
    );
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
