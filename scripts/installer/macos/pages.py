"""Generate localized, selectable rich text for Apple's Installer panes."""

import json
import plistlib
import struct
import sys
from pathlib import Path


# Font size in points, bold, space after in points. The system already shows
# the title above the welcome pane and its own status on the summary pane.
STYLES = {
    "welcome": [(18, True, 10), (13, False, 24), (14, True, 6), (13, False, 0)],
    "conclusion": [(16, True, 8), (13, False, 16), (13, False, 0)],
}


def escape(text):
    # RTF's Unicode escape takes one signed UTF-16 code unit, not a code point.
    return "".join(
        chr(n) if 32 <= n < 127 and chr(n) not in "\\{}" else rf"\u{n}?"
        for (n,) in struct.iter_unpack("<h", text.encode("utf-16le"))
    )


def render(styles, paragraphs, rtl):
    if len(paragraphs) != len(styles) or not all(p.strip() for p in paragraphs):
        raise ValueError(f"Missing Installer text: {paragraphs}")
    direction = r"\rtlpar\qr" if rtl else r"\ltrpar\ql"
    lines = []
    for (size, bold, after), text in zip(styles, paragraphs):
        lines.append(
            rf"\pard{direction}\sa{after * 20}\f0\fs{size * 2}\b{int(bold)} {escape(text)}"
        )
    # Keep the native text/background colors so Installer can adapt to dark mode.
    header = r"{\rtf1\ansi\deff0\uc1{\fonttbl{\f0\fswiss Helvetica Neue;}}"
    return header + "\n" + "\\par\n".join(lines) + "}\n"


def main(info, resources):
    locales = json.loads(Path(__file__).with_suffix(".json").read_text(encoding="utf-8"))
    languages = plistlib.loads(info.read_bytes())["CFBundleLocalizations"]
    if set(languages) != locales.keys():
        raise ValueError("Installer languages do not match Xoop.app")
    for language, pages in locales.items():
        folder = resources / f"{language}.lproj"
        folder.mkdir(parents=True)
        for page, styles in STYLES.items():
            contents = render(styles, pages[page], language == "ar")
            (folder / f"{page}.rtf").write_text(contents, encoding="ascii")


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
