//! Exercise the real settings pages with CPUI's offscreen renderer. No app
//! instance, event tap, tray icon or saved preferences are involved.
use super::*;
use async_executor::LocalExecutor;
use cpui::{Context, Offscreen, Theme};
use std::{
    cell::RefCell,
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

impl Settings {
    // Saving a control also syncs the process-wide language used by the
    // tray, picker and action labels. Use the same source language in each
    // parallel UI test, independent of the host's locale.
    pub(super) fn test_window(mut config: Config) -> Rc<RefCell<Self>> {
        config.language = crate::i18n::Language::Simplified;
        Rc::new(RefCell::new(Self::new(config, true)))
    }
}

pub(super) struct TestView {
    pub(super) owner: Rc<RefCell<Settings>>,
    pub(super) cx: App,
    pub(super) view: Surface,
}

#[test]
fn tray_network_toggle_only_changes_the_speed_setting() {
    let mut cfg = Config::default();
    cfg.tools.capture_enabled = false;
    let owner = Settings::test_window(cfg);
    let executor = Rc::new(LocalExecutor::new());
    let mut cx = App::new(&owner, &executor);
    let mut settings = owner.borrow_mut();
    let original = settings.cfg.tools;
    let mut expected = original;
    expected.show_speed = !original.show_speed;
    for tools in [expected, original] {
        settings.tray_tool(platform::status::TrayTool::ToggleNetwork, &mut cx);
        assert_eq!(settings.cfg.tools, tools);
    }
}

impl cpui::App for TestView {
    fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
        let mut window = Window::new(ui);
        let root = self.owner.borrow_mut().render(&mut window, &mut self.cx);
        surface(root, ui, &mut self.view, &mut window, &mut self.cx);
    }
}

pub(super) fn click(
    ctx: &mut Context,
    output: &mut Offscreen,
    client: &mut TestView,
    x: f32,
    y: f32,
) {
    ctx.input.pointer = Some((x, y));
    ctx.input.pressed = true;
    ctx.input.released = true;
    ctx.frame(output, client);
    ctx.input.pointer = None;
    ctx.frame(output, client);
}

// Deliberately exclude the animated preview, active sidebar item and title.
fn controls(frame: &cpui::Snapshot) -> u64 {
    let mut hasher = DefaultHasher::new();
    for row in frame.pixels.chunks_exact(frame.width as usize).skip(55) {
        row[241..632].hash(&mut hasher);
    }
    hasher.finish()
}

pub(super) fn capture(name: &str, frame: &cpui::Snapshot) {
    if std::env::var_os("XOOP_TEST_SCREENSHOTS").is_none() {
        return;
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/cpui");
    std::fs::create_dir_all(&dir).unwrap();
    let rgba: Vec<_> = frame
        .pixels
        .iter()
        .flat_map(|x| {
            [
                (*x >> 16) as u8,
                (*x >> 8) as u8,
                *x as u8,
                (*x >> 24) as u8,
            ]
        })
        .collect();
    image::save_buffer(
        dir.join(format!("{name}.png")),
        &rgba,
        frame.width,
        frame.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
}

#[test]
fn settings_pages_respond_to_sidebar_and_render_distinct_content() {
    use Page::*;
    let pages = [
        (Icon, "icon"),
        (Accent, "accent"),
        (Radial, "radial"),
        (Preview, "preview"),
        (Behavior, "behavior"),
        (Keys, "keys"),
        (Advanced, "advanced"),
        (Exclusions, "exclusions"),
        (DesktopTools, "desktop-tools"),
        (About, "about"),
        (Gestures, "gestures"),
        (Extra, "extra"),
    ];
    let top = if cfg!(target_os = "windows") {
        12.
    } else {
        49.
    };
    for (mode, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
        let mut ctx = Context::new(theme);
        let mut output = Offscreen::new(settings::WIDTH, 652., 1.).unwrap();
        let owner = Settings::test_window(Config {
            inspector: true,
            ..Default::default()
        });
        let executor = Rc::new(LocalExecutor::new());
        let cx = App::new(&owner, &executor);
        let mut client = TestView {
            owner: owner.clone(),
            cx,
            view: Surface::default(),
        };
        ctx.frame(&mut output, &mut client);
        let mut signatures = HashSet::new();
        // Sidebar rows are 38pt with a 4pt gap. A section adds 40pt.
        for (i, (page, name)) in pages.into_iter().enumerate() {
            if page == Gestures {
                click(&mut ctx, &mut output, &mut client, 80., top + 342.);
            }
            let section = usize::from(i >= 4) + usize::from(i >= 6);
            let y = top + 40. + 42. * i as f32 + 40. * section as f32;
            click(&mut ctx, &mut output, &mut client, 80., y);
            let frame = output.snapshot();
            capture(&format!("{mode}-{name}"), frame);
            assert!(
                owner.borrow().page == page,
                "sidebar click did not open {name}"
            );
            let signature = controls(frame);
            assert!(signatures.insert(signature), "identical content for {name}");
            let header = if cfg!(target_os = "windows") {
                42.
            } else {
                51.
            };
            if page == Behavior {
                let language_y = header + 54. + if cfg!(target_os = "macos") { 78. } else { 39. };
                click(&mut ctx, &mut output, &mut client, 550., language_y);
                assert!(owner.borrow().ui.editing());
                let menu = controls(output.snapshot());
                assert_ne!(menu, signature);
                capture(&format!("{mode}-languages"), output.snapshot());
                ctx.input.pointer = Some((550., language_y + 60.));
                ctx.input.scroll = 166.;
                ctx.frame(&mut output, &mut client);
                ctx.input.pointer = None;
                ctx.frame(&mut output, &mut client);
                assert_ne!(controls(output.snapshot()), menu);
                capture(&format!("{mode}-languages-scroll"), output.snapshot());
                click(&mut ctx, &mut output, &mut client, 240., 30.);
                assert!(!owner.borrow().ui.editing());
                assert_eq!(
                    controls(output.snapshot()),
                    signature,
                    "scroll leaked to underlying page"
                );
            }
            if page == Keys {
                ctx.input.pointer = Some((325., 575.));
                ctx.input.scroll = 2000.;
                ctx.frame(&mut output, &mut client);
                ctx.input.pointer = None;
                ctx.frame(&mut output, &mut client);
                capture(&format!("{mode}-keys-bottom"), output.snapshot());
                assert_ne!(controls(output.snapshot()), signature);
            }
            if page == Extra {
                click(&mut ctx, &mut output, &mut client, 412., header + 478.);
                assert!(owner.borrow().ui.editing());
                capture(&format!("{mode}-restore"), output.snapshot());
                click(&mut ctx, &mut output, &mut client, 80., top + 40.);
                assert!(!owner.borrow().ui.editing());
                assert!(
                    owner.borrow().page == Extra,
                    "click passed through modal backdrop"
                );
            }
        }
        click(&mut ctx, &mut output, &mut client, 606., 20.);
        assert!(!owner.borrow().cfg.inspector);
    }
}

#[test]
fn only_the_inspector_exposes_the_native_backdrop() {
    // Omit the moving ring and frame. On macOS AppKit owns the backdrop.
    // On Windows CPUI paints the old 70% tint into the composition surface.
    // The fallback target and the two settings columns stay fully opaque.
    for scale in [1., 1.25, 1.5, 2.] {
        let owner = Settings::test_window(Config {
            inspector: true,
            preview: false,
            window_snapping: false,
            radial: false,
            ..Default::default()
        });
        let executor = Rc::new(LocalExecutor::new());
        let cx = App::new(&owner, &executor);
        let mut client = TestView {
            owner,
            cx,
            view: Surface::default(),
        };
        for transparent in [true, false] {
            let mut ctx = Context::new(Theme::dark());
            let mut out = Offscreen::new(settings::WIDTH, 652., scale)
                .unwrap()
                .transparent(transparent);
            ctx.frame(&mut out, &mut client);
            let f = out.snapshot();
            let beside = (settings::RAIL * scale) as usize;
            let y = (320. * scale) as usize;
            let row = &f.pixels[y * f.width as usize..(y + 1) * f.width as usize];
            assert!(row[..beside].iter().all(|px| px >> 24 == 255));
            let tint = row[beside + 20];
            let alpha = tint >> 24;
            if !transparent || cfg!(target_os = "linux") {
                assert_eq!(alpha, 255);
            } else if cfg!(target_os = "windows") {
                assert!((178..=179).contains(&alpha));
                for shift in [0, 8, 16] {
                    assert!((tint >> shift) & 255 <= alpha);
                }
            } else {
                assert_eq!(alpha, 0);
            }
        }
    }
}
