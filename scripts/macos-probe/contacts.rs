// Compiled only inside the disposable contact-probe crate, in the same module
// as the production callback. No event tap, device registration or UI process.
use crate::{
    config::{GestureBinding, GestureKind},
    engine::Engine,
    layout::Action,
};

struct Owner {
    pid: i32,
    number: u32,
    title: String,
}
static OWNER: OnceLock<Owner> = OnceLock::new();
static POINT: Mutex<Option<(f32, f32)>> = Mutex::new(None);

pub(super) fn test_position() -> Result<CGPoint> {
    let (x, y) = POINT.lock().unwrap().context("missing probe location")?;
    Ok(CGPoint::new(x.into(), y.into()))
}

pub fn verify_owned(target: &Target) -> Result<()> {
    let owner = OWNER.get().context("no approved window")?;
    let app = "local.loop.probe";
    ensure!(
        window_pid(target.ax_window()?)? == owner.pid,
        "owned window PID changed"
    );
    ensure!(
        target.window_id()? == owner.number,
        "owned CGWindowID changed"
    );
    ensure!(target.app == app, "wrong application identifier");
    ensure!(
        windows::foreground() == Some((owner.pid, app.to_owned())),
        "lost foreground"
    );
    ensure!(
        attribute::<CFString>(target.ax_window()?, "AXTitle")?.to_string() == owner.title,
        "unexpected title"
    );
    let application = unsafe { AXUIElement::new_application(owner.pid) };
    ensure!(
        attribute::<CFBoolean>(&application, "AXFrontmost")?.as_bool()
            && attribute::<AXUIElement>(&application, "AXFocusedWindow")? == *target.ax_window()?,
        "probe target no longer focused"
    );
    Ok(())
}

pub fn exercise() -> Result<()> {
    status()?;
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(
        args.len() == 3 && args[2].starts_with("touch-run-"),
        "invalid test token"
    );
    let pid: i32 = args[0].parse()?;
    let number: u32 = args[1].parse()?;
    ensure!(pid > 1 && number > 0, "missing probe owner");
    OWNER
        .set(Owner {
            pid,
            number,
            title: format!("Xoop probe {}", args[2]),
        })
        .map_err(|_| anyhow::anyhow!("target changed"))?;
    let application = unsafe { AXUIElement::new_application(pid) };
    let target = target_from_window(attribute(&application, "AXFocusedWindow")?)?;
    verify_owned(&target)?;
    let display = screens()?
        .into_iter()
        .find(|s| {
            let (x, y) = target.frame.center();
            s.bounds.contains(x, y)
        })
        .context("probe not on a display")?;
    let work = display.work;
    let bind = |fingers, kind, action| GestureBinding {
        fingers,
        kind,
        action,
        anywhere: fingers == 3,
    };
    let cfg = Config {
        enable_gestures: true,
        under_pointer: true,
        gestures: vec![
            bind(2, GestureKind::Left, Action::Left),
            bind(3, GestureKind::Right, Action::Right),
            bind(2, GestureKind::Pinch, Action::Top),
            bind(2, GestureKind::Spread, Action::Maximize),
        ],
        preview: true,
        focus_on_resize: false,
        haptic_feedback: false,
        match_corner: false,
        respect_stage_manager: false,
        ..Config::default()
    };
    cfg.validate()?;
    let mut engine = Engine::default();
    let mut device = Trackpad {
        devices: None,
        fallback: None,
        stream: ContactStream::default(),
        last_check: Instant::now(),
        last_frame: Instant::now(),
        accepted: None,
    };
    for (name, count, titlebar, dx, spread, expected) in [
        ("two-finger body", 2, false, -0.08, 0., None),
        (
            "two-finger titlebar",
            2,
            true,
            -0.08,
            0.,
            Some(Action::Left),
        ),
        ("three-finger body", 3, false, 0.08, 0., Some(Action::Right)),
        ("pinch", 2, true, 0., -0.12, Some(Action::Top)),
        ("spread", 2, true, 0., 0.12, Some(Action::Maximize)),
    ] {
        verify_owned(&target)?;
        let before = current_frame(&target)?;
        let x = before.center().0;
        let y = if titlebar {
            before.y + 14.
        } else {
            before.center().1
        };
        *POINT.lock().unwrap() = Some((x, y));
        verify_owned(&capture(true)?).with_context(|| format!("{name} hit-testing ({x}, {y})"))?;
        let input = Input {
            x,
            y,
            ..Input::default()
        };
        let old_count = engine.completed;
        let mut phases = Vec::new();
        let mut choice = None;
        for index in 0..=4 {
            let t = index as f32 / 3.;
            let mut raw = Vec::new();
            if index < 4 {
                for finger in 0..count {
                    let side = finger as f32 / (count - 1) as f32 - 0.5;
                    raw.push(Contact {
                        id: finger,
                        state: if index == 0 { 3 } else { 4 },
                        x: 0.5 + t * dx + side * (0.32 + t * spread),
                        y: 0.5,
                        ..Contact::default()
                    });
                }
            }
            // SAFETY: Synthetic contacts remain borrowed until this synchronous
            // call returns. The opaque device value is used solely as an ID.
            unsafe {
                contacts(
                    std::ptr::null_mut(),
                    raw.as_ptr(),
                    raw.len() as i32,
                    0.,
                    index,
                );
            }
            let mut batch = Vec::new();
            // The fixture uses no physical device and must never try to attach.
            device.last_check = Instant::now();
            device.append(&cfg, &input, &mut batch);
            batch.push(input.clone());
            for sample in batch {
                verify_owned(&target)?;
                if let Some(touch) = sample.touch {
                    phases.push(touch.phase);
                }
                if let Some(visual) = engine.tick(&cfg, sample)? {
                    choice = visual.choice.action;
                }
            }
            if index < 4 {
                ensure!(
                    current_frame(&target)?.near(before),
                    "{name}: moved before lift"
                );
            }
        }
        let want = match expected {
            Some(Action::Left) => Rect::new(work.x, work.y, work.w / 2., work.h),
            Some(Action::Right) => Rect::new(work.x + work.w / 2., work.y, work.w / 2., work.h),
            Some(Action::Top) => Rect::new(work.x, work.y, work.w, work.h / 2.),
            Some(Action::Maximize) => work,
            None => before,
            _ => bail!("unsupported synthetic gesture"),
        }
        .rounded();
        // Wait for WindowServer to publish the geometrical change for the
        // next AX hit-test, even if the app already reports its final frame.
        std::thread::sleep(Duration::from_millis(250));
        verify_owned(&target)?;
        let actual = current_frame(&target)?;
        println!("{name}: {phases:?}, {choice:?}, {before:?} -> {actual:?}");
        if expected.is_some() {
            ensure!(
                phases
                    == [
                        Phase::Start,
                        Phase::Move,
                        Phase::Move,
                        Phase::Move,
                        Phase::End
                    ]
            );
            ensure!(engine.completed == old_count + 1 && !actual.near(before));
        } else {
            ensure!(phases.is_empty() && engine.completed == old_count);
        }
        ensure!(
            choice == expected && !engine.busy() && actual.near(want),
            "{name}: expected {expected:?} {want:?}"
        );
    }
    Ok(())
}
