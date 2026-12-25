"""Generate the desktop tool fixture from the two pinned source trees."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
work = root / "target" / "desktop-reference"
work.mkdir(parents=True, exist_ok=True)
cli = os.environ.get("CRAFT_CLI", "craft-anything-cli")
sources = [
    ("capture", "dab4924202d073dc22d1964abf72fb3725410ee1", Path(sys.argv[1]).resolve()),
    ("TranslucentTB", "05bbdf57c8a185bfbb44e5f11457e45365994e82", Path(sys.argv[2]).resolve()),
]
evidence = {"engine": "0.7.0", "sources": {}}


def inspect(name, *args):
    project = work / (name + ".cany")
    report = json.loads(subprocess.check_output([cli, "--deep", "--project", project, *args]))
    if report["environment"]["engine_version"] != evidence["engine"]:
        raise RuntimeError("Unexpected CLI version")
    return report


def read(name, folder, files, filename):
    sha = files[filename]
    pages = []
    for offset in range(0, 100000, 2000):
        page = inspect(name, "core-text-read", "--path", folder / filename,
                       "--limit", "2000", "--offset", str(offset))
        if page["subject"]["sha256"] != sha:
            raise RuntimeError("Source changed during inspection")
        pages.append(page["result"]["text"])
        if page["coverage"]["status"] == "complete" or len(pages[-1].splitlines()) < 2000:
            break
    evidence["sources"][name]["files"][filename] = sha
    return "\n".join(pages)


for name, revision, folder in sources:
    graph = inspect(name, "app-source-import", "--path", folder,
                    "--max-file-bytes", "33554432", "--max-total-bytes", "268435456")
    if graph["coverage"]["status"] != "complete":
        raise RuntimeError("Incomplete import")
    if (folder / ".git").exists():
        head = subprocess.check_output(["git", "-C", folder, "rev-parse", "HEAD"], text=True).strip()
        if head != revision:
            raise RuntimeError("Unexpected reference revision")
    elif not folder.name.endswith(revision):
        raise RuntimeError("Use a checkout or an archive named for its commit")
    evidence["sources"][name] = {"revision": revision, "files": {}}
    files = {f["path"]: f["sha256"] for f in graph["result"]["files"]}
    if name == "capture":
        settings = read(name, folder, files, "Native/Src/Setting.cpp")
        keys = re.findall(r'if \(type == L"(\w+)"\) return L"((?:Alt\+|F)[A-Z0-9]+)";', settings)
        evidence["keys"] = dict(keys)
        table = settings.split("const HotkeyEntry kHotkeys[] = {", 1)[1].split("};", 1)[0]
        evidence["global_hotkeys"] = re.findall(r'\{ L"(\w+)",\s+\d+ \}', table)
        assert len(set(evidence["global_hotkeys"])) == 19
        assert set(evidence["keys"]).issubset(evidence["global_hotkeys"])
    else:
        schema = json.loads(read(name, folder, files, "settings.schema.json"))
        evidence["effects"] = schema["$defs"]["TaskbarAppearance"]["properties"]["accent"]["enum"]
        worker = read(name, folder, files, "TranslucentTB/taskbar/taskbarattributeworker.cpp")
        function = worker.split("TaskbarAppearance TaskbarAttributeWorker::GetConfig")[1].split("\n}")[0]
        evidence["priority"] = re.findall(r"config\.(\w+)Appearance\.Enabled", function)
        config = read(name, folder, files, "Common/config/config.hpp")
        assert "DesktopAppearance = { ACCENT_ENABLE_TRANSPARENTGRADIENT" in config
        evidence["desktop"] = "clear"
assert len(evidence["keys"]) == 5 and len(evidence["priority"]) == 6
(root / "docs/craft/desktop-tools.json").write_text(json.dumps(evidence, indent=2) + "\n")
