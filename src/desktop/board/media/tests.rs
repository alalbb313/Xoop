use super::*;
fn demo() -> Board {
    Board::new(
        Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::from_pixel(1040, 580, Rgba([80, 90, 120, 255])),
        },
        Action::Demo,
        false,
    )
    .unwrap()
}
#[test]
fn live_and_album_keep_separate_edit_stacks_when_reordered() {
    let mut b = demo();
    b.watermark.style.text = "first".into();
    b.create_snapshot();
    b.watermark.style.text = "live".into();
    b.create_snapshot();
    assert!(b.media.selected.is_none());
    b.select_snapshot(0);
    assert_eq!(b.watermark.style.text, "first");
    b.watermark.style.text = "edited".into();
    b.media.reorder(0, 1);
    assert_eq!(b.media.selected, Some(1));
    b.select_snapshot(1);
    assert_eq!(b.watermark.style.text, "live");
    b.select_snapshot(1);
    assert_eq!(b.watermark.style.text, "edited");
    b.media_live();
    assert_eq!(b.watermark.style.text, "live");
    assert!(b.media_command(Tool::Cancel));
    assert!(b.media.confirm);
}
#[test]
fn snapshot_grid_wraps_at_five_and_caps_visible_rows() {
    let mut b = demo();
    let size = (1040., 580.);
    assert!(b.media_command(Tool::Snapshot));
    for _ in 0..16 {
        b.create_snapshot();
    }
    let bar = Toolbar::new(&b, size);
    let fonts = cpui::FontSystem::new(&cpui::FontSet::default()).unwrap();
    let layout = Layout::new(&b, &bar, size, &fonts).unwrap();
    assert_eq!(b.media.first_row, 1);
    assert!(layout.area.w < 400. && layout.area.h < 260.);
    assert!(layout.area.bottom() <= bar.panel.y || layout.area.y >= bar.panel.bottom());
    assert!(b.media_command(Tool::Record));
    assert!(!b.media.system && !b.media.mic);
    assert!(b.media.disabled(Button::Done));
    b.media.gif = true;
    assert!(b.media.disabled(Button::Audio));
    assert!(b.media.disabled(Button::Mic));
}
struct Session(Board);
impl cpui::App for Session {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let _ = self.0.ui(ui);
    }
}
#[test]
fn clicking_create_and_escaping_confirmation_keeps_canvas_open() {
    let mut app = Session(demo());
    let mut screen = cpui::Offscreen::new_transparent(1040., 580., 1.5).unwrap();
    let mut cx = cpui::Context::new(cpui::Theme::dark());
    app.0.media_command(Tool::Snapshot);
    cx.frame(&mut screen, &mut app);
    let area = app.0.media.layout.as_ref().unwrap().area;
    cx.input.pointer = Some((area.x + 25., area.y + 22.));
    cx.input.pressed = true;
    cx.input.released = true;
    cx.frame(&mut screen, &mut app);
    assert_eq!(app.0.media.pages.len(), 1);
    assert!(app.0.media_command(Tool::Cancel));
    cx.frame(&mut screen, &mut app);
    assert!(app.0.media.confirm);
    cx.input.push_key(Key::Escape);
    cx.frame(&mut screen, &mut app);
    assert!(!app.0.media.exit && !app.0.media.confirm);
    assert_eq!(app.0.media.pages.len(), 1);
}

#[test]
fn editing_and_confirmation_cannot_pass_input_to_the_desktop() {
    let mut b = demo();
    b.create_snapshot();
    b.demo_through();
    assert!(b.dock.through);
    b.select_snapshot(0);
    b.demo_through();
    assert!(!b.dock.through);
    b.create_snapshot();
    b.select_snapshot(1);
    assert!(!b.dock.through);
    b.media_live();
    assert!(b.dock.through);
    b.toggle_demo_bar();
    b.command(Tool::Cancel);
    assert!(b.media.confirm);
    b.demo_through();
    assert!(!b.dock.through);
}

#[test]
fn album_and_recording_follow_toolbar_without_crossing_to_another_monitor() {
    let mut b = demo();
    let size = (1840., 700.);
    let fonts = cpui::FontSystem::new(&cpui::FontSet::default()).unwrap();
    b.dock.screens = [0., 920.]
        .map(|x| dock::Screen {
            bounds: Rect::new(x, 0., 920., 700.),
            work: Rect::new(x, 30., 920., 620.),
            scale: 1.,
        })
        .to_vec();
    for tool in [Tool::Snapshot, Tool::Record] {
        assert!(b.media_command(tool));
        for x in [130., 1050.] {
            for y in [160., 500., 603.] {
                b.toolbar = Some((x, y));
                let bar = Toolbar::new(&b, size);
                let layout = Layout::new(&b, &bar, size, &fonts).unwrap();
                let work = b.dock.screen(size, false, bar.panel).work;
                assert!(layout.area.x >= work.x && layout.area.right() <= work.right());
                if y == 603. {
                    assert!(layout.area.bottom() <= bar.panel.y);
                } else {
                    assert!(layout.area.y >= bar.panel.bottom());
                }
            }
        }
    }
}

#[test]
fn album_preserves_aspect_ratio_and_accepts_drops_between_cards() {
    let source = Bitmap::from_rgba(200, 40, vec![255; 200 * 40 * 4]).unwrap();
    let card = panel::card_image(&source);
    assert_eq!(card.size(), (120, 90));
    let alpha = |x: usize, y: usize| card.rgba()[(y * 120 + x) * 4 + 3];
    assert_eq!(alpha(60, 32), 0);
    assert_eq!(alpha(60, 33), 255);
    assert_eq!(alpha(60, 56), 255);
    assert_eq!(alpha(60, 57), 0);
    let mut b = demo();
    let size = (1040., 580.);
    b.media_command(Tool::Snapshot);
    for _ in 0..6 {
        b.create_snapshot();
    }
    let fonts = cpui::FontSystem::new(&cpui::FontSet::default()).unwrap();
    let layout = Layout::new(&b, &Toolbar::new(&b, size), size, &fonts).unwrap();
    let area = layout.area;
    let x = area.x + 12.;
    let y = area.bottom() - 114.;
    assert_eq!(layout.insertion((x + 29., y + 15.)).unwrap().0, 0);
    assert_eq!(layout.insertion((x + 31., y + 15.)).unwrap().0, 1);
    assert_eq!(layout.insertion((x + 65., y + 15.)).unwrap().0, 1);
    assert_eq!(layout.insertion((x + 12., y + 60.)).unwrap().0, 5);
    assert_eq!(layout.insertion((x + 210., y + 60.)).unwrap().0, 6);
    assert_eq!(layout.scroll_step((x, y)), -1);
    assert_eq!(layout.scroll_step((x, area.bottom())), 1);
}

#[test]
fn recorder_peek_requires_a_drag_to_the_monitor_edge() {
    let mut b = demo();
    b.demo = false;
    b.primary = Tool::Record;
    b.media.mic_disabled = true;
    assert!(b.media.disabled(Button::Mic));
    assert!(!b.media.disabled(Button::Audio));
    b.media.peek = true;
    let size = (1040., 580.);
    b.toolbar = Some((20., 4.));
    b.settle_toolbar(size);
    assert!(!b.dock.collapsed);
    b.media.grip_moved = true;
    b.settle_toolbar(size);
    assert!(b.dock.collapsed);
    let bar = Toolbar::new(&b, size);
    assert_eq!(bar.panel.h, 4.);
    assert_eq!(bar.panel.y, 0.);
    assert!(bar.buttons.is_empty());
    b.dock.detach();
    b.toolbar = Some((20., 120.));
    b.media.grip_moved = true;
    b.settle_toolbar(size);
    assert!(!b.dock.collapsed);
    assert_eq!(b.toolbar, Some((20., 120.)));
}

#[test]
fn recording_toolbar_composes_only_the_intersection_with_the_selected_crop() {
    let mut b = demo();
    b.demo = false;
    b.primary = Tool::Record;
    b.toolbar = Some((20., 90.));
    let size = (1040., 580.);
    let mut scene = RgbaImage::from_pixel(400, 200, Rgba([70, 80, 90, 255]));
    let original = scene.clone();
    b.selected = Some(Region {
        x: 100,
        y: 190,
        w: 400,
        h: 200,
    });
    b.overlay_video_toolbar(size, false, &mut scene);
    assert_eq!(scene, original);
    b.selected = Some(Region {
        x: 100,
        y: 100,
        w: 400,
        h: 200,
    });
    b.overlay_video_toolbar(size, false, &mut scene);
    assert_ne!(scene[(5, 5)], original[(5, 5)]);
    assert_eq!(scene[(5, 130)], original[(5, 130)]);
    assert_eq!(b.toolbar, Some((20., 90.)));
    assert_eq!(b.primary, Tool::Record);
}
