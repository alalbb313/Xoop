"""Portable, synthetic preference fixtures. Never read or write user profiles."""
import json
import plistlib
from pathlib import Path
import runpy
import unittest


IMPORT = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts/import-loop.py"))


class LoopReleasePreferences(unittest.TestCase):
    def test_icon_unlocks_and_selection_are_local_to_xoop(self):
        for preferences in [
            {},
            {"currentIcon": "AppIcon-White", "timesLooped": 698},
            {"currentIcon": "AppIcon-Unknown", "timesLooped": 5000},
        ]:
            with self.subTest(preferences=preferences):
                values = IMPORT["convert"](preferences, False)
                self.assertNotIn("icon", values)
                self.assertNotIn("times_looped", values)
                self.assertTrue(values["notify_unlock"])
                merged = {"icon": 1, "times_looped": 30, **values}
                self.assertEqual((merged["icon"], merged["times_looped"]), (1, 30))

    def test_release_conversions_and_order(self):
        actions = [
            {"direction": "Cycle", "keybind": [126], "name": "顶部循环",
             "cycle": [{"direction": "TopHalf"}, {"direction": "TopThird"}]},
            {"direction": "TopRightQuarter", "keybind": [126, 124]},
            {"direction": "NoAction", "keybind": []},
        ]
        preferences = {
            "trigger": [59, 55], "triggerDelay": 0.4,
            "keybinds": [json.dumps(a) for a in actions],
            "radialMenuActions": [json.dumps({"type": {"custom": {"_0": a}}}) for a in actions],
            "customAccentColor": ["kCGColorSpaceGenericGrayGamma2_2", [1., 1.]],
            "gradientColor": ["kCGColorSpaceSRGB", [0., 0.5, 1., 1.]],
            "previewCornerRadius": 10.625,
            "previewBackgroundAccentOpacity": 0.2,
            "sizeIncrement": 9.5, "disableCursorInteraction": True,
            "padding": json.dumps({"configureScreenPadding": True, "window": 4,
                                   "top": 1, "right": 2, "left": 3, "bottom": 4, "externalBar": 16}),
        }
        cfg = IMPORT["convert"](preferences, True)
        self.assertEqual(cfg["trigger"], "left-control+left-command")
        self.assertEqual(cfg["delay"], 400)
        self.assertEqual(cfg["bindings"][0]["name"], "顶部循环")
        self.assertEqual(cfg["bindings"][0]["cycle"], ["top-half", "top-third"])
        self.assertEqual(cfg["bindings"][1], {"key": "up+right", "action": "top-right-quarter"})
        self.assertEqual(cfg["bindings"][2], {"key": "", "action": "no-action"})
        self.assertEqual(cfg["cycles"][0], cfg["bindings"][0]["cycle"])
        self.assertEqual(cfg["custom_colors"], [0xffffff, 0x0080ff])
        self.assertEqual((cfg["corner"], cfg["step"], cfg["opacity"]), (10.625, 9.5, 20))
        self.assertEqual(cfg["outer_padding"], [1, 2, 4, 3])
        self.assertEqual((cfg["gap"], cfg["external_bar"]), (4, 16))
        self.assertFalse(cfg["pointer_control"])
        self.assertNotIn("enable_gestures", cfg)
        self.assertNotIn("enabled", cfg)

    def test_physical_keys_and_detached_modifiers_preserve_display_order(self):
        actions = [
            {"direction": "Center", "keybind": [54, 60, 61, 62, 41],
             "bypassTriggerKey": True, "name": "独立"},
            {"direction": "FocusNextInStack", "keybind": [55, 59, 76],
             "bypassTriggerKey": False},
            {"direction": "LeftHalf", "keybind": [63, 115], "bypassTriggerKey": True},
            {"direction": "RightHalf", "keybind": [55, 54, 36, 76]},
        ]
        prefs = {"trigger": [62, 54], "keybinds": [json.dumps(a).encode() for a in actions]}
        # A binary plist carries JSON objects as Data rather than strings.
        cfg = IMPORT["convert"](plistlib.loads(plistlib.dumps(prefs, fmt=plistlib.FMT_BINARY)), False)
        self.assertEqual(cfg["trigger"], "right-control+right-command")
        self.assertEqual(cfg["bindings"], [
            {"key": "cmd+shift+alt+ctrl+;", "action": "center",
             "bypass_trigger_key": True, "name": "独立"},
            {"key": "cmd+ctrl+enter", "action": "focus-next-in-stack"},
            {"key": "fn+left", "action": "left-half", "bypass_trigger_key": True},
            {"key": "cmd+enter", "action": "right-half"},
        ])

    def test_function_navigation_punctuation_and_numeric_keys(self):
        combination = IMPORT["key_combination"]
        self.assertEqual(combination([114, 115, 116, 117, 119, 121]),
                         "insert+home+pageup+delete+end+pagedown")
        self.assertEqual(combination([63, 115, 116, 117, 119, 121]),
                         "fn+left+up+backspace+right+down")
        self.assertEqual(combination([24, 27, 30, 33, 39, 41, 42, 43, 44, 47, 50]),
                         "=+-+]+[+'+;+\\+,+/+.+`")
        self.assertEqual(combination([65, 67, 69, 71, 75, 78, 81]),
                         "numpad-decimal+numpad-multiply+numpad-add+numpad-clear+"
                         "numpad-divide+numpad-subtract+numpad-equal")
        self.assertEqual(combination([82, 83, 84, 85, 86, 87, 88, 89, 91, 92]),
                         "+".join(f"numpad-{n}" for n in range(10)))
        self.assertEqual(combination([122, 120, 99, 118, 96, 97, 98, 100, 101, 109,
                                      103, 111, 105, 107, 113, 106, 64, 79, 80, 90]),
                         "+".join(f"f{n}" for n in range(1, 21)))
        with self.assertRaisesRegex(ValueError, "999"):
            combination([55, 999])

    def test_custom_and_stash_settings_keep_zeroes_fractions_and_names(self):
        actions = [
            {"direction": "Custom", "keybind": [0], "name": "编辑器",
             "unit": 0, "positionMode": 1, "sizeMode": 2, "anchor": 9,
             "xPoint": 0, "yPoint": 24.5, "width": 1000.25, "height": 720},
            {"direction": "Stash", "keybind": [1], "name": "暂存",
             "unit": None, "anchor": 3, "width": 33.3, "height": None,
             "sizeMode": 1, "positionMode": None},
            {"direction": "Stash", "keybind": [], "anchor": None},
        ]
        rows = IMPORT["convert"]({"keybinds": json.dumps(actions)}, False)["bindings"]
        self.assertEqual(rows[0], {
            "action": "custom", "key": "a", "name": "编辑器",
            "settings": {k: v for k, v in actions[0].items() if k not in ("direction", "keybind")},
        })
        self.assertEqual(rows[1]["settings"], {
            "name": "暂存", "unit": 1, "anchor": 3, "positionMode": 0, "sizeMode": 1,
            "xPoint": 0, "yPoint": 0, "width": 33.3, "height": 80,
        })
        self.assertEqual(rows[2]["settings"]["anchor"], 0)
        self.assertEqual(rows[2]["key"], "")

    def test_cycle_settings_are_indexed_including_repeated_actions(self):
        action = {"direction": "Cycle", "keybind": [48], "name": "分屏", "cycle": [
            {"direction": "MacOSCenter"},
            {"direction": "Custom", "name": "左边", "anchor": 0, "width": 40},
            {"direction": "Custom", "name": "右边", "anchor": 2, "width": 60},
            {"direction": "Stash", "name": "收起", "anchor": 4},
            {"direction": "Maximize"},
        ]}
        row = IMPORT["binding"](action)
        self.assertEqual(row["name"], "分屏")
        self.assertEqual(row["action"], "macos-center")
        self.assertEqual(row["cycle"], ["macos-center", "custom", "custom", "stash", "maximize"])
        settings = row["cycle_settings"]
        self.assertIsNone(settings[0])
        self.assertEqual((settings[1]["anchor"], settings[1]["width"]), (0, 40))
        self.assertEqual((settings[2]["name"], settings[2]["width"]), ("右边", 60))
        self.assertEqual((settings[3]["name"], settings[3]["anchor"]), ("收起", 4))
        self.assertIsNone(settings[4])
        self.assertNotIn("settings", row)

    def test_empty_cycle_and_linked_radial_slots(self):
        for fields in ({}, {"cycle": None}, {"cycle": []}):
            self.assertEqual(IMPORT["binding"]({"direction": "Cycle", **fields}),
                             {"key": "", "action": "cycle", "cycle": []})
        action = {"id": "ABCD", "direction": "Cycle", "keybind": [123],
                  "cycle": [{"direction": "LeftHalf"}, {"direction": "LeftThird"}]}
        cfg = IMPORT["convert"]({
            "keybinds": [action],
            "radialMenuActions": [
                {"type": {"keybindReference": {"_0": "abcd"}}},
                {"type": {"custom": {"_0": {"direction": "Cycle", "cycle": []}}}},
                {"type": {"keybindReference": {"_0": "missing"}}},
            ],
        }, False)
        self.assertEqual(cfg["cycles"], [["left-half", "left-third"], ["no-action"], ["no-action"]])
        self.assertNotIn("cycle_settings", cfg["bindings"][0])
        with self.assertRaisesRegex(ValueError, "another cycle"):
            IMPORT["binding"]({"direction": "Cycle", "cycle": [action]})

    def test_default_and_cleared_trigger_are_distinct(self):
        self.assertEqual(IMPORT["convert"]({}, False)["trigger"], "fn")
        self.assertEqual(IMPORT["convert"]({"trigger": []}, False)["trigger"], "")
        with self.assertRaises(KeyError):
            IMPORT["convert"]({"trigger": [999]}, False)


if __name__ == "__main__":
    unittest.main()
