<p align="center">
  <a href="https://github.com/alalbb313/Xoop/releases/latest"><img src="xoop.svg" width="100%" alt="Xoop • macOS · Windows · Linux"></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="zh-Hans.md">简体中文</a> · <strong>繁體中文</strong> · <a href="ja.md">日本語</a> · <a href="ko.md">한국어</a> · <a href="es.md">Español</a> · <a href="fr.md">Français</a> · <a href="de.md">Deutsch</a> · <a href="it.md">Italiano</a> · <a href="pt-BR.md">Português (Brasil)</a><br>
  <a href="ar.md">العربية</a> · <a href="hi.md">हिन्दी</a> · <a href="id.md">Bahasa Indonesia</a> · <a href="nl.md">Nederlands</a> · <a href="pl.md">Polski</a> · <a href="ru.md">Русский</a> · <a href="th.md">ไทย</a> · <a href="tr.md">Türkçe</a> · <a href="vi.md">Tiếng Việt</a>
</p>

<h2 align="center">輕移游標，快速排列視窗。</h2>

將游標移到視窗上並按住觸發鍵。指向環形選單中的版面配置，再放開按鍵，視窗就會貼齊選定的位置。

| 平台 | 下載 · [v0.0.15](https://github.com/alalbb313/Xoop/releases/latest) | 預設觸發鍵 |
| --- | --- | --- |
| **macOS 13+** | DMG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.dmg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.dmg)<br>PKG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.pkg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.pkg) | <kbd>左側 Shift</kbd> + <kbd>左側 ⌘</kbd> |
| **Windows** | 安裝程式　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-setup.exe) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-setup.exe) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-setup.exe)<br>免安裝版 ZIP　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-portable.zip) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-portable.zip) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-portable.zip) | <kbd>左側 Shift</kbd> + <kbd>左側 Win</kbd> |
| **Linux** | DEB　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86_64.deb) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-arm64.deb) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86.deb) | <kbd>左側 Shift</kbd> + <kbd>左側 Super</kbd> |

**按住觸發鍵時**

- <kbd>←</kbd> <kbd>↑</kbd> <kbd>↓</kbd> <kbd>→</kbd>　重複按下同一個方向鍵，讓視窗大小在螢幕的 ½、⅓ 和 ⅔ 之間循環切換。
- <kbd>-</kbd> <kbd>+</kbd>　將視窗移到上一個或下一個顯示器。
- <kbd>&#92;</kbd>　將視窗還原為原始大小。

介面預設使用系統語言。可在「**行為 → 通用 → 語言**」中切換 19 種語言。

<details>
<summary>macOS · Linux</summary>

若下載的是 DMG，請將 Xoop 拖入「應用程式」，再從該資料夾開啟。

在 macOS 上，請允許 Xoop 取用「輔助使用」。從 0.0.14 起，Xoop 使用同一張自簽憑證簽署。Xoop 未經 Apple 公證。

Linux 需要 X11。　Debian / Ubuntu (x64) · `sudo apt install ./xoop-linux-x86_64.deb`

</details>

---

[版本說明](https://github.com/alalbb313/Xoop/releases/latest) · [SHA256SUMS](https://github.com/alalbb313/Xoop/releases/latest/download/SHA256SUMS) · [意見回饋](https://github.com/alalbb313/Xoop/issues/new) · [GPL-3.0](../../LICENSE)

[Loop](https://github.com/mrkai77/Loop) 的非官方跨平台移植版，使用 Rust 和 CPUI 開發。
