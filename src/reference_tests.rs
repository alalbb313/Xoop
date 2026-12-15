//! Comparison with the pinned Craft Anything source snapshot. No desktop required.
use crate::layout::{Action, CYCLES, Rect, sector};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Reference {
    frames: BTreeMap<String, [f32; 4]>,
    radial: Vec<Vec<Action>>,
    defaults: BTreeMap<String, f32>,
}

fn reference() -> Reference {
    serde_json::from_str(include_str!("../docs/craft/loop-reference.json")).unwrap()
}

#[test]
fn fixed_window_frames_match_loop() {
    let mut frames = reference().frames;
    // A native fullscreen transition cannot be verified by comparing a rectangle.
    frames.remove("fullscreen").unwrap();
    assert_eq!(frames.len(), 28);

    // Nonzero origin and dimensions divisible by every denominator in the reference.
    let work = Rect::new(-1200., 24., 1200., 840.);
    let original = Rect::new(-896., 76., 472., 218.);
    for (name, [x, y, w, h]) in frames {
        let action = Action::parse(&name).unwrap_or_else(|| panic!("missing layout {name}"));
        assert_eq!(action.fraction(), Some(Rect::new(x, y, w, h)), "{name}");
        let expected = Rect::new(
            work.x + x * work.w,
            work.y + y * work.h,
            w * work.w,
            h * work.h,
        );
        assert_eq!(action.frame(work, original, 0., 20.), expected, "{name}");
    }
}

#[test]
fn default_radial_actions_match_loop_in_order() {
    let radial = reference().radial;
    assert_eq!(radial.len(), CYCLES.len());
    for (index, actions) in radial.iter().enumerate() {
        assert_eq!(CYCLES[index], actions, "radial slot {index}");
    }
}

#[test]
fn radial_distance_boundaries_match_loop() {
    let d = reference().defaults;
    let dead = d["noActionDistance"];
    let radius = d["directionalActionDistance"];
    assert_eq!(radius, d["radialMenuSize"] / 2.);
    for thickness in [d["radialMenuThickness"], 12., 32.] {
        let inner = radius - thickness;
        assert_eq!(sector(dead, 0., thickness), None);
        assert_eq!(sector(dead + 0.01, 0., thickness), Some(8));
        assert_eq!(sector(inner, 0., thickness), Some(8));
        assert_eq!(sector(inner + 0.01, 0., thickness), Some(2));
        assert_eq!(sector(4. * radius, 0., thickness), Some(2));
    }
}

#[test]
fn clockwise_sector_transitions_include_the_wrap_back_to_north() {
    let data = reference();
    let count = data.radial.len() - 1; // Last entry is the center.
    let span = std::f32::consts::TAU / count as f32;
    let thickness = data.defaults["radialMenuThickness"];
    let hit = |angle: f32| sector(80. * angle.sin(), -80. * angle.cos(), thickness);
    for index in 0..count {
        let boundary = (index as f32 + 0.5) * span;
        // Sample both sides so trig rounding at an exact tie is immaterial.
        assert_eq!(hit(boundary - 0.001), Some(index));
        assert_eq!(hit(boundary + 0.001), Some((index + 1) % count));
    }
}

#[test]
fn shortcuts_match_all_ten_reference_bindings() {
    use crate::{
        config::Config,
        gesture::{Choice, key_action},
    };
    use serde_json::Value;
    let snapshot: Value =
        serde_json::from_str(include_str!("../docs/craft/loop-reference.json")).unwrap();
    let cfg = Config::default();
    let keys = snapshot["keybinds"].as_object().unwrap();
    assert_eq!(keys.len(), 10);
    for (name, cycle) in keys {
        let chord: Vec<String> = name
            .split('+')
            .map(|key| match key {
                "Return" => "enter".to_owned(),
                other => other.trim_end_matches("Arrow").to_lowercase(),
            })
            .collect();
        let mut choice = Choice::default();
        for want in cycle.as_array().unwrap() {
            choice.keyboard(
                key_action(&chord, chord.last().unwrap(), &cfg).unwrap(),
                false,
            );
            assert_eq!(
                choice.action.unwrap().id(),
                want.as_str().unwrap(),
                "{name}"
            );
        }
    }
}

#[test]
fn xoop_appearance_preset_keeps_loop_geometry_and_supports_the_legacy_style() {
    let c = crate::config::Config::default();
    let d = reference().defaults;
    for (name, value) in [
        ("radialMenuCornerRadius", c.radius),
        ("previewPadding", c.inset),
        ("sizeIncrement", c.step as u32),
    ] {
        assert_eq!(d[name], value as f32, "{name}");
    }
    assert_eq!(
        (c.thickness, c.corner, c.border, c.opacity),
        (10, 10.42413330078125, 0, 0)
    );
    // The pinned Loop preset is still valid when upgrading a saved profile.
    let legacy: crate::config::Config =
        serde_json::from_str(r#"{"thickness":22,"corner":10,"border":4,"opacity":10}"#).unwrap();
    legacy.validate().unwrap();
    assert_eq!(d["radialMenuThickness"], legacy.thickness as f32);
    assert_eq!(d["previewCornerRadius"], legacy.corner as f32);
    assert_eq!(d["previewBorderThickness"], legacy.border as f32);
    assert_eq!(
        d["previewBackgroundAccentOpacity"],
        legacy.opacity as f32 / 100.
    );
}

#[test]
fn every_user_action_and_input_default_is_represented() {
    let source: serde_json::Value =
        serde_json::from_str(include_str!("../docs/craft/loop-reference.json")).unwrap();
    // noSelection is an internal sentinel, represented by Choice::default().
    let directions: Vec<_> = source["directions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.as_str())
        .filter(|&s| s != "no-selection")
        .collect();
    for &id in &directions {
        assert!(Action::parse(id).is_some(), "missing {id}");
    }
    assert_eq!(directions.len(), Action::ALL.len());
    let c = crate::config::Config::default();
    for (name, actual) in [
        ("windowSnapping", c.window_snapping),
        ("restoreWindowFrameOnDrag", c.restore_on_drag),
        ("ignoreFullscreen", c.ignore_fullscreen),
        ("enableGestures", c.enable_gestures),
        ("doubleClickToTrigger", c.double_click),
        ("middleClickTriggersLoop", c.middle_click),
        ("hapticFeedback", c.haptic_feedback),
        ("focusWindowOnResize", c.focus_on_resize),
        ("enableRadialMenuCustomization", c.custom_radial),
        ("showSettingsInspector", c.inspector),
    ] {
        assert_eq!(source["flags"][name], actual, "{name}");
    }
    // The non-Mac default accepts Shift + Alt on either side.
    assert_eq!(
        c.side_dependent,
        cfg!(target_os = "macos") && source["flags"]["sideDependentTriggerKey"] == true
    );
    let d = reference().defaults;
    for (key, value) in [
        ("gestureTitlebarHeight", c.titlebar_height),
        ("snapThreshold", c.snap_threshold),
        ("stageStripSize", c.stage_strip),
        ("triggerKeyTimeout", c.trigger_timeout),
        ("stashedWindowVisiblePadding", c.stash_padding),
    ] {
        assert_eq!(d[key], value as f32, "{key}");
    }
    assert_eq!(d["swipeStepSize"], crate::touch::SWIPE_STEP);
    assert_eq!(d["magnifyStepSize"], crate::touch::MAGNIFY_STEP);
}
