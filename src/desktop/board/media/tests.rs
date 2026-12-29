use super::*;
fn demo() -> Board {
    board_for(Action::Demo)
}

fn board_for(action: Action) -> Board {
    Board::new(
        Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::from_pixel(1040, 580, Rgba([80, 90, 120, 255])),
        },
        action,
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
fn demo_recorder_starts_in_the_configured_format_and_keeps_its_audio_defaults() {
    let mut cfg = crate::desktop::ToolsConfig {
        gif_fps: 1,
        video_fps: 2,
        ..Default::default()
    };
    // Switching back to MP4 should remember APNG for the animation button.
    for (index, animation, extension) in [
        (0, true, "gif"),
        (1, true, "webp"),
        (2, true, "png"),
        (3, false, "png"),
    ] {
        cfg.select_recording(index);
        let mut b = demo();
        b.configure_demo(&cfg);
        assert!(b.media_command(Tool::Record));
        assert_eq!(Button::Gif.glyph(&b.media).2, animation);
        assert_eq!(b.media.gif_format.extension(), extension);
        assert_eq!(b.media.quality().fps, if animation { 15 } else { 60 });
        assert_eq!(b.media.disabled(Button::Audio), animation);
        assert!(!b.media.system && !b.media.mic);
    }
}

#[test]
fn settings_refresh_keeps_local_toggles_and_updates_the_next_recording() {
    let mut b = demo();
    let mut cfg = crate::desktop::ToolsConfig::default();
    b.configure_demo(&cfg);
    b.media.system = true;
    b.media.mic = true;
    b.media.gif = true;
    assert!(!Button::Mic.glyph(&b.media).2 && !Button::Audio.glyph(&b.media).2);
    cfg.gif_fps = 2;
    cfg.gif_quality = 0;
    cfg.still = crate::desktop::StillFormat::Webp;
    cfg.video_key_overlay = 1;
    cfg.video_exclude_toolbar = false;
    b.configure_capture(&cfg);
    assert_eq!(b.media.quality().fps, 24);
    assert_eq!(b.media.quality().dimensions([960, 960]), [480, 480]);
    assert_eq!(b.media.still, cfg.still);
    assert_eq!(b.media.hud.side, Some(true));
    assert!(b.media.include_toolbar && b.media.gif && b.media.system && b.media.mic);
    cfg.select_recording(2);
    cfg.video_mic_disabled = true;
    b.configure_capture(&cfg);
    assert!(b.media.gif && !b.media.mic);
    assert_eq!(b.media.gif_format.extension(), "png");
    cfg.select_recording(3);
    cfg.video_fps = 5;
    b.configure_capture(&cfg);
    assert!(!b.media.gif);
    assert_eq!(b.media.quality().fps, 5);
    assert!(b.media.disabled(Button::Mic));
    assert!(Button::Audio.glyph(&b.media).2);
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
    b.configure_capture(&crate::desktop::ToolsConfig {
        demo_edge: 1,
        ..Default::default()
    });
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
    b.configure_capture(&Default::default());
    assert!(!b.dock.attached && !b.dock.collapsed);
    b.configure_capture(&crate::desktop::ToolsConfig {
        demo_edge: 1,
        ..Default::default()
    });
    b.toolbar = Some((20., 120.));
    b.media.grip_moved = true;
    b.settle_toolbar(size);
    assert!(!b.dock.collapsed);
    assert_eq!(b.toolbar, Some((20., 120.)));
}

#[test]
fn recorder_uses_demo_edge_and_returns_to_following_the_crop() {
    let mut b = board_for(Action::Video);
    let size = (1040., 580.);
    b.select(Region {
        x: 90,
        y: 80,
        w: 600,
        h: 250,
    });
    for edge in [0, 1, 2] {
        b.configure_capture(&crate::desktop::ToolsConfig {
            demo_edge: edge,
            ..Default::default()
        });
        b.toolbar = None;
        let anchor = Toolbar::new(&b, size).panel;
        b.toolbar = Some((anchor.x + 10., anchor.y - 24.));
        b.media.grip_moved = true;
        b.settle_toolbar(size);
        assert_eq!(b.toolbar, None);
        assert!(!b.dock.collapsed && !b.dock.attached);
        b.toolbar = Some((40., 3.));
        b.media.grip_moved = true;
        b.settle_toolbar(size);
        assert_eq!(b.dock.collapsed, edge == 1);
        assert_eq!(b.toolbar.unwrap().1, [12., 0., 3.][edge as usize]);
    }
}

#[test]
fn recorded_demo_toolbar_uses_the_whole_canvas_and_respects_the_hidden_strip() {
    let mut b = demo();
    b.selected = None;
    let size = (1040., 580.);
    let original = RgbaImage::from_pixel(1040, 580, Rgba([70, 80, 90, 255]));
    let mut scene = original.clone();
    assert!(!Toolbar::new(&b, size).buttons.is_empty());
    b.overlay_video_toolbar(size, false, &mut scene);
    assert!(scene != original, "the demo toolbar was not composited");
    assert!(b.selected.is_none());
    b.dock.hidden = true;
    scene.clone_from(&original);
    b.overlay_video_toolbar(size, false, &mut scene);
    assert!(
        scene == original,
        "the hidden toolbar changed the recording"
    );
}

#[test]
fn region_tools_stay_hidden_before_a_selection() {
    for action in [Action::Capture, Action::Video] {
        let b = board_for(action);
        assert!(b.selected.is_none());
        assert!(Toolbar::new(&b, (1040., 580.)).buttons.is_empty());
    }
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
