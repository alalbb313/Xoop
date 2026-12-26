"""Write Finder's icon view on a mounted Xoop image, without launching Finder."""

import os
import sys
from pathlib import Path

from ds_store import DSStore
from mac_alias import Alias


# Coordinates in points match the viewBox and two orbits in Install.svg.
ICONS = {"Xoop.app": (174, 190), "Applications": (506, 190)}
WINDOW = {
    "WindowBounds": "{{160, 140}, {680, 412}}",
    "ShowToolbar": False,
    "ShowSidebar": False,
    "ContainerShowSidebar": False,
    "SidebarWidth": 0,
    "ShowStatusBar": False,
    "ShowPathbar": False,
    "ShowTabView": False,
    "PreviewPaneVisibility": False,
}
VIEW = {
    "viewOptionsVersion": 1,
    "backgroundType": 2,
    "backgroundColorRed": 0.045,
    "backgroundColorGreen": 0.094,
    "backgroundColorBlue": 0.205,
    "arrangeBy": "none",
    "gridOffsetX": 0.0,
    "gridOffsetY": 0.0,
    # Keep within Finder's grid slider range or the entire view is ignored.
    "gridSpacing": 54.0,
    "scrollPositionX": 0.0,
    "scrollPositionY": 0.0,
    "iconSize": 112.0,
    "textSize": 14.0,
    "showIconPreview": False,
    "showItemInfo": False,
    "labelOnBottom": True,
}


def layout(root, write):
    background = root / ".background" / "Install.tiff"
    store = str(root / ".DS_Store")
    if not os.path.ismount(root):
        raise ValueError(f"Not a mounted disk image: {root}")
    if write:
        # Generate the alias on the actual volume so Finder can resolve its
        # file ID even when two images with identical volume names are mounted.
        alias = Alias.for_file(str(background))
        alias.volume.posix_path = b"/Volumes/Xoop"
        with DSStore.open(store, "w+") as db:
            db["."]["vSrn"] = ("long", 1)
            db["."]["icvl"] = ("type", b"icnv")
            db["."]["bwsp"] = WINDOW
            db["."]["icvp"] = dict(VIEW, backgroundImageAlias=alias.to_bytes())
            for name, pos in ICONS.items():
                db[name]["Iloc"] = pos

    with DSStore.open(store, "r") as db:
        view = db["."]["icvp"]
        alias = Alias.from_bytes(view.pop("backgroundImageAlias"))
        if db["."]["bwsp"] != WINDOW or view != VIEW:
            raise ValueError("Invalid Finder window or icon view")
        if alias.target.cnid != background.stat().st_ino or alias.volume.posix_path != "/Volumes/Xoop":
            raise ValueError("Background does not refer to the packaged artwork")
        if any(db[name]["Iloc"] != pos for name, pos in ICONS.items()):
            raise ValueError("Incorrect Finder icon positions")
        if {p.name for p in root.iterdir() if not p.name.startswith(".")} != ICONS.keys():
            raise ValueError("Unexpected visible items on the disk image")


if __name__ == "__main__":
    operation, mountpoint = sys.argv[1:]
    if operation not in {"write", "verify"}:
        raise SystemExit("Expected write or verify")
    layout(Path(mountpoint).resolve(), operation == "write")
