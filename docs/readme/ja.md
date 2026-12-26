<p align="center">
  <a href="https://github.com/alalbb313/Xoop/releases/latest"><img src="xoop.svg" width="100%" alt="Xoop • macOS · Windows · Linux"></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="zh-Hans.md">简体中文</a> · <a href="zh-Hant.md">繁體中文</a> · <strong>日本語</strong> · <a href="ko.md">한국어</a> · <a href="es.md">Español</a> · <a href="fr.md">Français</a> · <a href="de.md">Deutsch</a> · <a href="it.md">Italiano</a> · <a href="pt-BR.md">Português (Brasil)</a><br>
  <a href="ar.md">العربية</a> · <a href="hi.md">हिन्दी</a> · <a href="id.md">Bahasa Indonesia</a> · <a href="nl.md">Nederlands</a> · <a href="pl.md">Polski</a> · <a href="ru.md">Русский</a> · <a href="th.md">ไทย</a> · <a href="tr.md">Türkçe</a> · <a href="vi.md">Tiếng Việt</a>
</p>

<h2 align="center">ポインタをさっと動かして、ウインドウを整列。</h2>

ウインドウにポインタを合わせて、トリガーキーを押したままにします。リング上のレイアウトを指してキーを放すと、選んだ位置にウインドウが収まります。

| プラットフォーム | ダウンロード · [v0.0.13](https://github.com/alalbb313/Xoop/releases/latest) | デフォルトのトリガーキー |
| --- | --- | --- |
| **macOS 13+** | DMG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.dmg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.dmg)<br>PKG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.pkg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.pkg) | <kbd>左の Shift</kbd> + <kbd>左の ⌘</kbd> |
| **Windows** | インストーラー　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-setup.exe) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-setup.exe) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-setup.exe)<br>ポータブル版 ZIP　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-portable.zip) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-portable.zip) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-portable.zip) | <kbd>左の Shift</kbd> + <kbd>左の Win</kbd> |
| **Linux** | DEB　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86_64.deb) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-arm64.deb) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86.deb) | <kbd>左の Shift</kbd> + <kbd>左の Super</kbd> |

**トリガーキーを押しながら**

- <kbd>←</kbd> <kbd>↑</kbd> <kbd>↓</kbd> <kbd>→</kbd>　同じ矢印キーを繰り返し押すと、画面の ½、⅓、⅔ の順にサイズが切り替わります。
- <kbd>-</kbd> <kbd>+</kbd>　前または次のディスプレイに移動します。
- <kbd>&#92;</kbd>　ウインドウを元のサイズに戻します。

表示言語はシステム設定に従います。<strong>動作 → 一般 → 言語</strong> で 19 言語から選べます。

<details>
<summary>macOS · Linux</summary>

DMG を使う場合は、Xoop を「アプリケーション」フォルダにドラッグし、そこから起動してください。

macOS では、Xoop にアクセシビリティへのアクセスを許可してください。0.0.13 より後のバージョンでは、同じ自己署名証明書を使用します。Xoop は Apple の公証を受けていません。

Linux では X11 が必要です。　Debian / Ubuntu (x64) · `sudo apt install ./xoop-linux-x86_64.deb`

</details>

---

[リリースノート](https://github.com/alalbb313/Xoop/releases/latest) · [SHA256SUMS](https://github.com/alalbb313/Xoop/releases/latest/download/SHA256SUMS) · [フィードバック](https://github.com/alalbb313/Xoop/issues/new) · [GPL-3.0](../../LICENSE)

[Loop](https://github.com/mrkai77/Loop) を Rust と CPUI で複数のプラットフォームに移植した非公式版です。
