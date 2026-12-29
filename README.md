<p align="center">
  <a href="https://github.com/alalbb313/Xoop/releases/latest"><img src="docs/readme/xoop.svg" width="100%" alt="Xoop • macOS · Windows · Linux"></a>
</p>

<p align="center">
  <strong>English</strong> · <a href="docs/readme/zh-Hans.md">简体中文</a> · <a href="docs/readme/zh-Hant.md">繁體中文</a> · <a href="docs/readme/ja.md">日本語</a> · <a href="docs/readme/ko.md">한국어</a> · <a href="docs/readme/es.md">Español</a> · <a href="docs/readme/fr.md">Français</a> · <a href="docs/readme/de.md">Deutsch</a> · <a href="docs/readme/it.md">Italiano</a> · <a href="docs/readme/pt-BR.md">Português (Brasil)</a><br>
  <a href="docs/readme/ar.md">العربية</a> · <a href="docs/readme/hi.md">हिन्दी</a> · <a href="docs/readme/id.md">Bahasa Indonesia</a> · <a href="docs/readme/nl.md">Nederlands</a> · <a href="docs/readme/pl.md">Polski</a> · <a href="docs/readme/ru.md">Русский</a> · <a href="docs/readme/th.md">ไทย</a> · <a href="docs/readme/tr.md">Türkçe</a> · <a href="docs/readme/vi.md">Tiếng Việt</a>
</p>

<h2 align="center">Arrange windows with a flick of the pointer.</h2>

Hover over a window and hold the trigger keys. Move the pointer around the ring to preview a layout, then release the keys to snap the window into place.

| Platform | Download · [v0.0.15](https://github.com/alalbb313/Xoop/releases/latest) | Default trigger |
| --- | --- | --- |
| **macOS 13+** | DMG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.dmg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.dmg)<br>PKG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.pkg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.pkg) | <kbd>Left Shift</kbd> + <kbd>Left ⌘</kbd> |
| **Windows** | Installer　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-setup.exe) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-setup.exe) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-setup.exe)<br>Portable ZIP　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-portable.zip) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-portable.zip) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-portable.zip) | <kbd>Left Shift</kbd> + <kbd>Left Win</kbd> |
| **Linux** | DEB　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86_64.deb) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-arm64.deb) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86.deb) | <kbd>Left Shift</kbd> + <kbd>Left Super</kbd> |

**While holding the trigger keys**

- <kbd>←</kbd> <kbd>↑</kbd> <kbd>↓</kbd> <kbd>→</kbd>　Press the same arrow again to cycle through ½, ⅓ and ⅔ of the screen.
- <kbd>-</kbd> <kbd>+</kbd>　Move the window to the previous or next display.
- <kbd>&#92;</kbd>　Restore the original window size.

The interface follows your system language. Switch between 19 languages in <strong>Behavior → General → Language</strong>.

<details>
<summary>macOS · Linux</summary>

If you choose the DMG, drag Xoop into Applications and open it from there.

On macOS, allow Xoop in System Settings → Privacy & Security → Accessibility. Starting with 0.0.14, Xoop uses the same self-signed certificate. Apple has not notarized Xoop.

Linux requires X11.　Debian / Ubuntu (x64) · `sudo apt install ./xoop-linux-x86_64.deb`

</details>

---

[Release notes](https://github.com/alalbb313/Xoop/releases/latest) · [SHA256SUMS](https://github.com/alalbb313/Xoop/releases/latest/download/SHA256SUMS) · [Feedback](https://github.com/alalbb313/Xoop/issues/new) · [Guide (Chinese)](docs/guide.md) · [GPL-3.0](LICENSE)

An unofficial cross-platform port of [Loop](https://github.com/mrkai77/Loop), built with Rust and CPUI.
