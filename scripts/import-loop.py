#!/usr/bin/env python3
"""Read a Loop 1.4.2 plist without touching the application or its preferences.

Preview changes by default. --apply requires the port to be stopped, validates
the converted file in an isolated copy of the binary, and saves a local backup.
"""
import argparse
import datetime
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
PROFILE = ROOT / ".loop-data/settings.json"
WORK = ROOT / ".local/parity"
PORT = ROOT / "dist/Xoop.app/Contents/MacOS/Xoop"
TRIGGERS = {54: "right-command", 55: "left-command", 56: "left-shift",
            58: "left-alt", 59: "left-control", 60: "right-shift",
            61: "right-alt", 62: "right-control", 63: "fn"}
# macOS ANSI virtual codes, as in platform::key_name. Modifier sides are
# significant for the trigger, but Loop normalizes them for action bindings.
KEYS = {36: "enter", 48: "tab", 49: "space", 51: "backspace",
        54: "cmd", 55: "cmd", 56: "shift", 58: "alt", 59: "ctrl",
        60: "shift", 61: "alt", 62: "ctrl", 63: "fn",
        65: "numpad-decimal", 67: "numpad-multiply", 69: "numpad-add",
        71: "numpad-clear", 75: "numpad-divide", 76: "enter",
        78: "numpad-subtract", 81: "numpad-equal", 114: "insert",
        115: "home", 116: "pageup", 117: "delete", 119: "end", 121: "pagedown",
        123: "left", 124: "right", 125: "down", 126: "up"}
KEYS.update(zip([0,1,2,3,4,5,6,7,8,9,11,12,13,14,15,16,17,18,19,20,21,22,23,25,
                 26,28,29,31,32,34,35,37,38,40,45,46], "asdfhgzxcvbqweryt1234659780ouipljknm"))
KEYS.update(zip([24, 27, 30, 33, 39, 41, 42, 43, 44, 47, 50], "=-][';\\,/.`"))
KEYS.update({code: f"f{i}" for i, code in enumerate(
    [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90], 1)})
KEYS.update({code: f"numpad-{i}" for i, code in enumerate([82, 83, 84, 85, 86, 87, 88, 89, 91, 92])})
FN_BASE = {115: 123, 116: 126, 117: 51, 119: 124, 121: 125}
FLAGS = {
    "show_dock": "showDockIcon", "notify_unlock": "notificationWhenIconUnlocked",
    "gradient": "useGradient", "radial": "radialMenuVisibility", "preview": "previewVisibility",
    "match_corner": "previewUseWindowCornerRadius", "blur": "previewBackgroundEnableBlur",
    "hide_menu_bar_icon": "hideMenuBarIcon", "window_snapping": "windowSnapping",
    "suppress_mission_control": "suppressMissionControlOnTopDrag", "restore_on_drag": "restoreWindowFrameOnDrag",
    "enable_padding": "enablePadding", "pointer_screen": "useScreenWithCursor",
    "move_cursor": "moveCursorWithWindow", "under_pointer": "resizeWindowUnderCursor",
    "focus_on_resize": "focusWindowOnResize", "respect_stage_manager": "respectStageManager",
    "animate_stash": "animateStashedWindows", "shift_focus_stashed": "shiftFocusWhenStashed",
    "cycle_restart": "cycleModeRestartEnabled", "side_dependent": "sideDependentTriggerKey",
    "double_click": "doubleClickToTrigger", "middle_click": "middleClickTriggersLoop",
    "middle_delay": "enableTriggerDelayOnMiddleClick", "reverse": "cycleBackwardsOnShiftPressed",
    "use_system_window_manager": "useSystemWindowManagerWhenAvailable", "animate_resizes": "animateWindowResizes",
    "ignore_fullscreen": "ignoreFullscreen", "hide_no_selection": "hideUntilDirectionIsChosen",
    "haptic_feedback": "hapticFeedback", "custom_radial": "enableRadialMenuCustomization",
    "include_development_versions": "includeDevelopmentVersions", "automatically_update": "automaticallyUpdate",
    "lock_center": "lockRadialMenuToCenter", "inspector": "showSettingsInspector",
}
TRUE_DEFAULTS = set("notify_unlock radial preview match_corner blur suppress_mission_control pointer_screen "
                    "focus_on_resize respect_stage_manager animate_stash shift_focus_stashed side_dependent "
                    "reverse haptic_feedback inspector".split())


def decoded(value):
    """Defaults stores Codable objects as JSON strings or Data in a plist."""
    return json.loads(value) if isinstance(value, (str, bytes, bytearray)) else value


def directions(item):
    actions = (item.get("cycle") or []) if item["direction"] == "Cycle" else [item]
    result = []
    for action in actions:
        name = action["direction"]
        if name == "Cycle":
            raise ValueError("A shortcut cycle cannot contain another cycle")
        if name == "NoSelection":
            name = "NoAction"
        result.append(re.sub(r"(?<!^)([A-Z])", r"-\1", name.replace("MacOS", "Macos")).lower())
    return result


def action_settings(item):
    """Match the Rust ActionSettings defaults, including explicit nulls."""
    settings = {
        "unit": 1, "anchor": 0 if item["direction"] == "Stash" else 8,
        "positionMode": 0, "sizeMode": 0, "width": 80, "height": 80,
        "xPoint": 0, "yPoint": 0,
    }
    for key in settings:
        if item.get(key) is not None:
            settings[key] = item[key]
    if item.get("name"):
        settings["name"] = item["name"]
    return settings


def key_combination(codes):
    # The Swift Set can contain both sides of the same modifier, and Enter
    # and keypad Enter map to a single key. Keep the original display order.
    keys = []
    for code in codes:
        if 63 in codes:
            code = FN_BASE.get(code, code)
        if code not in KEYS:
            raise ValueError(f"Unsupported Loop shortcut key code: {code}")
        if KEYS[code] not in keys:
            keys.append(KEYS[code])
    return "+".join(keys)


def binding(item):
    events = directions(item)
    result = {"key": key_combination(item.get("keybind") or []),
              "action": events[0] if events else "cycle"}
    if item.get("name"):
        result["name"] = item["name"]
    if item.get("bypassTriggerKey"):
        # The original already stored the complete detached combination.
        result["bypass_trigger_key"] = True
    if item["direction"] in ("Custom", "Stash"):
        result["settings"] = action_settings(item)
    elif item["direction"] == "Cycle":
        result["cycle"] = events
        # The same action can occur multiple times with different geometry.
        settings = [
            action_settings(step) if step["direction"] in ("Custom", "Stash") or step.get("name")
            else None for step in (item.get("cycle") or [])
        ]
        if any(settings):
            result["cycle_settings"] = settings
    return result


def radial_directions(item, by_id):
    kind = item["type"]
    if "keybindReference" in kind:
        action = by_id.get(kind["keybindReference"]["_0"].lower())
    else:
        action = kind["custom"]["_0"]
    # A missing reference or an empty cycle has no effect, but radial slots
    # must stay in their original positions and cannot be empty in the port.
    return (directions(action) if action else []) or ["no-action"]


def color(item):
    space, components = item
    if "Gray" in space:
        components = [components[0]] * 3
    r, g, b = [round(v * 255) for v in components[:3]]
    return (r << 16) | (g << 8) | b


def bundle(url):
    path = Path(unquote(urlsplit(url).path))
    if not path.is_absolute() or path.suffix != ".app":
        raise ValueError("Unrecognized app in exclusions")
    with (path / "Contents/Info.plist").open("rb") as f:
        return plistlib.load(f)["CFBundleIdentifier"]


def convert(p, dark):
    # The current icon and unlock count belong to Xoop's own usage history.
    # Omitting both also preserves earned icons when importing preferences again.
    values = {k: bool(p.get(v, k in TRUE_DEFAULTS)) for k, v in FLAGS.items()}
    mode = int(p.get("accentColorMode", 0))
    trigger = "+".join(TRIGGERS[key] for key in p.get("trigger", [63]))
    padding = json.loads(p.get("padding", "{}"))
    sides = [round(padding.get(k, 0)) for k in ("top", "right", "bottom", "left")]
    values.update(
        dark=dark, trigger=trigger, delay=round(1000 * p.get("triggerDelay", 0)),
        trigger_timeout=round(p.get("triggerKeyTimeout", 0)),
        pointer_control=not p.get("disableCursorInteraction", False),
        animation=int(p.get("animationConfiguration", 2)),
        system_accent=mode == 0, wallpaper_accent=mode == 1, background_style=1,
        radius=round(p.get("radialMenuCornerRadius", 50)), thickness=round(p.get("radialMenuThickness", 22)),
        inset=round(p.get("previewPadding", 10)), border=round(p.get("previewBorderThickness", 4)),
        corner=float(p.get("previewCornerRadius", 10)), opacity=round(100*p.get("previewBackgroundAccentOpacity", .1)),
        stage_strip=round(p.get("stageStripSize", 150)), stash_padding=round(p.get("stashedWindowVisiblePadding", 20)),
        gap=round(padding.get("window", 0)), external_bar=round(padding.get("externalBar", 0)),
        outer_padding=sides if padding.get("configureScreenPadding", False) else None,
        step=float(p.get("sizeIncrement", 20)), excluded_apps=[bundle(url) for url in p.get("excludedApps", [])],
        custom_colors=[color(p[key]) if key in p else None for key in ("customAccentColor", "gradientColor")],
    )
    actions = [decoded(s) for s in decoded(p.get("keybinds", []))]
    if "keybinds" in p:
        values["bindings"] = [binding(item) for item in actions]
    if "radialMenuActions" in p:
        by_id = {a["id"].lower(): a for a in actions if a.get("id")}
        values["cycles"] = [
            radial_directions(decoded(s), by_id) for s in decoded(p["radialMenuActions"])
        ]
    return values


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("plist", type=Path)
    parser.add_argument("--dark", action="store_true", help="use the dark macOS appearance")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--apply", action="store_true")
    group.add_argument("--check", action="store_true")
    args = parser.parse_args()
    with args.plist.open("rb") as source:
        values = convert(plistlib.load(source), args.dark)
    before = PROFILE.read_bytes() if PROFILE.exists() else b"{}"
    current = json.loads(before)
    changes = [k for k in values if k not in current or current[k] != values[k]]
    print(f"{len(values)} mapped fields, {len(changes)} differences", *changes)
    if args.check:
        raise SystemExit(int(bool(changes)))
    if not args.apply or not changes:
        return
    for cmd in subprocess.check_output(["ps", "-ax", "-o", "comm="], text=True).splitlines():
        if cmd.strip() in (str(PORT), str(ROOT / "dist/Loop.app/Contents/MacOS/Loop"),
                           *(str(ROOT / "target" / profile / binary)
                             for profile in ("debug", "release") for binary in ("loop", "xoop"))):
            raise SystemExit("Quit only the CPUI port before importing.")
    WORK.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=WORK) as tmp:
        stage = Path(tmp)
        (stage/"src").mkdir()
        (stage/"Cargo.toml").touch()
        (stage/"src/main.rs").touch()
        settings = stage/".loop-data/settings.json"
        settings.parent.mkdir()
        settings.write_text(json.dumps({**current, **values}, ensure_ascii=False, indent=2)+"\n")
        shutil.copy2(PORT, stage/"xoop")
        subprocess.run([stage/"xoop", "--standalone", "list", "keybinds"], check=True, stdout=subprocess.DEVNULL)
        if PROFILE.exists():
            if PROFILE.read_bytes() != before:
                raise SystemExit("Profile changed while importing.")
            backup = WORK / ("before-import-" + datetime.datetime.now().strftime("%Y%m%d-%H%M%S-%f") + ".json")
            shutil.copy2(PROFILE, backup)
            print("Backup", backup.relative_to(ROOT))
        PROFILE.parent.mkdir(exist_ok=True)
        os.replace(settings, PROFILE)


if __name__ == "__main__":
    main()
