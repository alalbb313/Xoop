<p align="center">
  <a href="https://github.com/alalbb313/Xoop/releases/latest"><img src="xoop.svg" width="100%" alt="Xoop • macOS · Windows · Linux"></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <strong>简体中文</strong> · <a href="zh-Hant.md">繁體中文</a> · <a href="ja.md">日本語</a> · <a href="ko.md">한국어</a> · <a href="es.md">Español</a> · <a href="fr.md">Français</a> · <a href="de.md">Deutsch</a> · <a href="it.md">Italiano</a> · <a href="pt-BR.md">Português (Brasil)</a><br>
  <a href="ar.md">العربية</a> · <a href="hi.md">हिन्दी</a> · <a href="id.md">Bahasa Indonesia</a> · <a href="nl.md">Nederlands</a> · <a href="pl.md">Polski</a> · <a href="ru.md">Русский</a> · <a href="th.md">ไทย</a> · <a href="tr.md">Türkçe</a> · <a href="vi.md">Tiếng Việt</a>
</p>

<h2 align="center">轻拨鼠标，窗口就位。</h2>

把光标放在目标窗口上，按住触发键。移动鼠标选择布局，松开按键，窗口就会移到预览的位置。

| 系统 | 下载 · [v0.0.14](https://github.com/alalbb313/Xoop/releases/latest) | 默认触发键 |
| --- | --- | --- |
| **macOS 13+** | DMG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.dmg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.dmg)<br>PKG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.pkg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.pkg) | <kbd>左 Shift</kbd> + <kbd>左 ⌘</kbd> |
| **Windows** | 安装包　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-setup.exe) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-setup.exe) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-setup.exe)<br>便携版 ZIP　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-portable.zip) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-portable.zip) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-portable.zip) | <kbd>左 Shift</kbd> + <kbd>左 Win</kbd> |
| **Linux** | DEB　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86_64.deb) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-arm64.deb) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86.deb) | <kbd>左 Shift</kbd> + <kbd>左 Super</kbd> |

**按住触发键时的快捷操作**

- <kbd>←</kbd> <kbd>↑</kbd> <kbd>↓</kbd> <kbd>→</kbd>　重复按同一方向键，在半屏、三分之一屏和三分之二屏之间切换。
- <kbd>-</kbd> <kbd>+</kbd>　将窗口移到上一个或下一个屏幕。
- <kbd>&#92;</kbd>　恢复窗口的初始大小。

界面默认跟随系统，可在「**行为 → 通用 → 语言**」中切换 19 种语言。

<details>
<summary>macOS · Linux</summary>

如果下载的是 DMG，请将 Xoop 拖入「应用程序」，再从那里打开。

在 macOS 上，请为 Xoop 开启「辅助功能」权限。从 0.0.14 起，Xoop 使用同一张自签名证书。Xoop 未经 Apple 公证。

Linux 需要 X11。　Debian / Ubuntu (x64) · `sudo apt install ./xoop-linux-x86_64.deb`

</details>

---

[更新日志](https://github.com/alalbb313/Xoop/releases/latest) · [SHA256SUMS](https://github.com/alalbb313/Xoop/releases/latest/download/SHA256SUMS) · [反馈](https://github.com/alalbb313/Xoop/issues/new) · [使用与构建指南](../guide.md) · [GPL-3.0](../../LICENSE)

基于 Rust 和 CPUI 的非官方 [Loop](https://github.com/mrkai77/Loop) 跨平台移植版。
