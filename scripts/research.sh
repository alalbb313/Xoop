#!/bin/sh
# Regenerate Loop reference data from Craft Anything evidence, without launching Loop.
set -eu
cd "$(dirname "$0")/.."
work="$PWD/.local/craft"
export HOME="$work/home" TMPDIR="$work/tmp" CRAFT_ANYTHING_CONFIG_DIR="$work/config"
export XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache" XDG_DATA_HOME="$HOME/.local/share"
export PYTHONDONTWRITEBYTECODE=1 GIT_CONFIG_GLOBAL=/dev/null
mkdir -p "$HOME" "$TMPDIR" docs/craft

if [ -z "${CRAFT_CLI:-}" ]; then
    if [ "$(uname -s)" != Darwin ]; then
        echo 'Set CRAFT_CLI to the path of Craft Anything CLI 0.7.0.' >&2
        exit 1
    fi
    release=craft-anything-cli-0.7.0-macos-universal
    sha=e1d3e13ac019096f48650b08870e8b35d2cfc5db829a83b5fbfaefa47a48f2eb
    if [ ! -f "$work/cli.zip" ]; then
        curl -fsSL "https://github.com/storytold/craft-anything/releases/download/v0.7.0/$release.zip" -o "$work/cli.zip.part"
        mv "$work/cli.zip.part" "$work/cli.zip"
    fi
    (cd "$work" && printf '%s  cli.zip\n' "$sha" | shasum -a 256 -c - && unzip -qo cli.zip)
    CRAFT_CLI="$work/$release/craft-anything-cli"
fi

revision=5d72ca42940dc2a36e1d0af57ac63abe244b1c49
reference="$PWD/.local/refs/Loop"
if [ ! -d "$reference/.git" ]; then
    git init -q "$reference"
    git -C "$reference" fetch --depth 1 https://github.com/mrkai77/Loop "$revision"
    git -C "$reference" checkout --detach -q "$revision"
fi
if [ "$(git -C "$reference" rev-parse HEAD)" != "$revision" ]; then
    echo "Expected Loop revision $revision in .local/refs/Loop. Existing checkout left untouched." >&2
    exit 1
fi

python3 - "$CRAFT_CLI" "$reference" "$revision" "$work/research.cany" <<'PY'
import json
import re
import subprocess
import sys
from pathlib import Path

cli, reference, revision, project = sys.argv[1:]
def inspect(command, *args):
    raw = subprocess.check_output([cli, "--deep", "--project", project, command, *args])
    evidence = json.loads(raw)
    if evidence["environment"]["engine_version"] != "0.7.0" or evidence["coverage"]["status"] != "complete":
        raise RuntimeError(f"Incomplete or unexpected evidence for {command}")
    return evidence

graph = inspect("app-source-import", "--path", reference,
                "--max-file-bytes", "33554432", "--max-total-bytes", "268435456")
files = graph["result"]["files"]
print(graph["summary"])
if graph["subject"]["sha256"] != "c1ff23689649f5d3f4f235d28d9238754aae879b6e62b8257c41ab7f3120ad6b":
    raise RuntimeError("Reference graph differs from the pinned Loop checkout")
sources = {}
def read(stem):
    entry, = [f for f in files if f["path"].endswith("/" + stem + ".swift")]
    path = entry["path"]
    evidence = inspect("core-text-read", "--path", str(Path(reference) / path), "--limit", "2000")
    if evidence["subject"]["sha256"] != entry["sha256"]:
        raise RuntimeError(f"Source changed after import: {path}")
    sources[path] = entry["sha256"]
    return evidence["result"]["text"]

def name(value):
    return re.sub(r"(?<!^)([A-Z])", r"-\1", value.replace("macOS", "macos")).lower()

def ratio(expression):
    # Only numbers or simple fractions occur in Loop's frame multipliers.
    numerator, _, denominator = expression.partition("/")
    return float(numerator) / float(denominator or 1)

frames = {}
pattern = r"case \.(\w+): \.init\(x: (.*?), y: (.*?), width: (.*?), height: (.*?)\)"
for action, *rect in re.findall(pattern, read("WindowDirection")):
    frames[name(action)] = list(map(ratio, rect))

def actions(block):
    return [name(a) for a in re.findall(r"(?:WindowAction|\.init)\(\.(\w+)", block)]

radial = [actions(b) for b in read("RadialMenuAction").split("static let defaultRadialMenuActions")[1].split(".custom(")[1:]]
keybinds = {}
for b in read("WindowAction+Defaults").split("WindowAction(")[1:]:
    keys = "+".join(re.findall(r"\.kVK_(\w+)", b))
    keybinds[keys] = actions("WindowAction(" + b)

settings = read("Defaults+Extensions")
defaults = {}
for key in ("radialMenuThickness", "radialMenuCornerRadius", "previewPadding", "previewCornerRadius",
            "previewBorderThickness", "previewBackgroundAccentOpacity", "sizeIncrement", "stashedWindowVisiblePadding"):
    defaults[key] = json.loads(re.search(rf'\("{key}", default: ([\d.]+)\)', settings)[1])
mouse = read("MouseInteractionObserver")
for key in ("directionalActionDistance", "noActionDistance"):
    defaults[key] = int(re.search(rf"{key}: CGFloat = (\d+)", mouse)[1])
defaults["radialMenuSize"] = int(re.search(r"radialMenuSize: CGFloat = (\d+)", read("RadialMenuView"))[1])
for key in ("snapThreshold", "gestureTitlebarHeight", "stageStripSize", "triggerKeyTimeout"):
    defaults[key] = json.loads(re.search(rf'\("{key}", default: ([\d.]+)\)', settings)[1])
flags = {}
for key in ("enableGestures", "windowSnapping", "restoreWindowFrameOnDrag", "ignoreFullscreen",
            "focusWindowOnResize", "doubleClickToTrigger", "middleClickTriggersLoop", "sideDependentTriggerKey",
            "hapticFeedback", "enableRadialMenuCustomization", "showSettingsInspector"):
    flags[key] = json.loads(re.search(rf'\("{key}", default: (true|false)\)', settings)[1])
touch = read("MultitouchTrigger")
for key in ("swipeStepSize", "magnifyStepSize"):
    defaults[key] = float(re.search(rf"{key}: CGFloat = ([\d.]+)", touch)[1])
directions = [name(x) for x in re.findall(r'(\w+) = "[A-Z]', read("WindowDirection").split("// These are used")[0])]
widths = [int(x) for x in re.findall(r"\.frame\(width: (\d+)\)", read("SettingsContentView"))]
unlocks = sorted({int(x) for x in re.findall(r"unlockTime: (\d+)",read("Icon"))})
for stem in ("RadialGestureGeometry", "AnimationConfiguration", "PaddingConfigurationView",
             "KeybindResolver", "AutomationRequest", "SkyLightBridgedSPI", "GestureBinding", "WindowDirection+Snapping", "WindowDragManager", "MultitouchGestureSession",
             "MultitouchTrigger+Swipe", "MultitouchTrigger+Magnify", "MultitouchTargetResolver", "SettingsTab",
             "SettingsContentView", "KeybindTrigger", "ScreenOrder", "ExcludedAppsConfiguration", "LoopManager", "CycleActionCoordinator", "PreviewView", "WindowFrameResolver"):
    read(stem)

if (len(frames), len(radial), len(keybinds)) != (29, 9, 10) or not all(radial + list(keybinds.values())):
    raise RuntimeError("Unexpected action shape")
result = {
    "revision": revision, "craft": graph["environment"]["engine_version"],
    "source_graph_id": graph["result"]["source_graph_id"], "files_examined": len(files),
    "flags": flags, "directions": directions, "defaults": defaults, "radial": radial, "keybinds": keybinds, "frames": frames,
    "settings_widths": widths, "icon_thresholds": unlocks, "source_sha256": sources,
}
destination = Path("docs/craft/loop-reference.json")
destination.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
print(f"{destination}: {len(frames)} layouts, {len(radial)} radial positions, {len(keybinds)} shortcuts, {len(sources)} checked sources")
PY
