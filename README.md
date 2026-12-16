<p align="center">
  <a href="https://github.com/alalbb313/Xoop/releases/latest"><img src="docs/readme/xoop.svg" width="100%" alt="Xoop • macOS · Windows · Linux"></a>
</p>

<p align="center">
  <strong>简体中文</strong> · <a href="docs/readme/zh-Hant.md">繁體中文</a> · <a href="docs/readme/en.md">English</a> · <a href="docs/readme/ja.md">日本語</a> · <a href="docs/readme/ko.md">한국어</a> · <a href="docs/readme/es.md">Español</a> · <a href="docs/readme/fr.md">Français</a> · <a href="docs/readme/de.md">Deutsch</a> · <a href="docs/readme/it.md">Italiano</a> · <a href="docs/readme/pt-BR.md">Português (Brasil)</a><br>
  <a href="docs/readme/ar.md">العربية</a> · <a href="docs/readme/hi.md">हिन्दी</a> · <a href="docs/readme/id.md">Bahasa Indonesia</a> · <a href="docs/readme/nl.md">Nederlands</a> · <a href="docs/readme/pl.md">Polski</a> · <a href="docs/readme/ru.md">Русский</a> · <a href="docs/readme/th.md">ไทย</a> · <a href="docs/readme/tr.md">Türkçe</a> · <a href="docs/readme/vi.md">Tiếng Việt</a>
</p>

<h2 align="center">轻拨鼠标，窗口就位。</h2>

把光标放在目标窗口上，按住触发键。移动鼠标选择布局，松开按键，窗口就会移到预览的位置。

| 系统 | 下载 · [v0.0.6](https://github.com/alalbb313/Xoop/releases/latest) | 默认触发键 |
| --- | --- | --- |
| **macOS 13+** | [Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.zip) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.zip) | <kbd>左 Shift</kbd> + <kbd>左 ⌘</kbd> |
| **Windows x64** | [单文件 EXE](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64.exe) | <kbd>左 Shift</kbd> + <kbd>左 Win</kbd> |
| **Linux x86-64** | [桌面版](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86_64.tar.gz) · [单文件](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86_64) | <kbd>左 Shift</kbd> + <kbd>左 Super</kbd> |

**按住触发键时的快捷操作**

- <kbd>←</kbd> <kbd>↑</kbd> <kbd>↓</kbd> <kbd>→</kbd>　重复按同一方向键，在半屏、三分之一屏和三分之二屏之间切换。
- <kbd>-</kbd> <kbd>+</kbd>　将窗口移到上一个或下一个屏幕。
- <kbd>&#92;</kbd>　恢复窗口的初始大小。

界面默认跟随系统，可在「**行为 → 通用 → 语言**」中切换 19 种语言。

<details>
<summary>macOS · Linux</summary>

macOS 需要为 Xoop 开启辅助功能权限。发布包使用临时签名，未经 Apple 公证。

Linux 需要 X11。使用单文件版前请运行 `chmod +x xoop-linux-x86_64`。

</details>

---

[更新日志](https://github.com/alalbb313/Xoop/releases/latest) · [SHA256SUMS](https://github.com/alalbb313/Xoop/releases/latest/download/SHA256SUMS) · [反馈](https://github.com/alalbb313/Xoop/issues/new) · [使用与构建指南](docs/guide.md) · [GPL-3.0](LICENSE)

基于 Rust 和 GPUI 的非官方 [Loop](https://github.com/mrkai77/Loop) 跨平台移植版。
