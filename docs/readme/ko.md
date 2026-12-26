<p align="center">
  <a href="https://github.com/alalbb313/Xoop/releases/latest"><img src="xoop.svg" width="100%" alt="Xoop • macOS · Windows · Linux"></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="zh-Hans.md">简体中文</a> · <a href="zh-Hant.md">繁體中文</a> · <a href="ja.md">日本語</a> · <strong>한국어</strong> · <a href="es.md">Español</a> · <a href="fr.md">Français</a> · <a href="de.md">Deutsch</a> · <a href="it.md">Italiano</a> · <a href="pt-BR.md">Português (Brasil)</a><br>
  <a href="ar.md">العربية</a> · <a href="hi.md">हिन्दी</a> · <a href="id.md">Bahasa Indonesia</a> · <a href="nl.md">Nederlands</a> · <a href="pl.md">Polski</a> · <a href="ru.md">Русский</a> · <a href="th.md">ไทย</a> · <a href="tr.md">Türkçe</a> · <a href="vi.md">Tiếng Việt</a>
</p>

<h2 align="center">포인터를 살짝 움직여 창을 정리하세요.</h2>

창 위에 포인터를 놓고 트리거 키를 길게 누르세요. 원형 메뉴에서 원하는 배치를 가리킨 후 키를 놓으면 창이 그 자리에 맞춰집니다.

| 플랫폼 | 다운로드 · [v0.0.13](https://github.com/alalbb313/Xoop/releases/latest) | 기본 트리거 키 |
| --- | --- | --- |
| **macOS 13+** | DMG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.dmg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.dmg)<br>PKG　[Apple Silicon](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-arm64.pkg) · [Intel](https://github.com/alalbb313/Xoop/releases/latest/download/Xoop-macos-x86_64.pkg) | <kbd>왼쪽 Shift</kbd> + <kbd>왼쪽 ⌘</kbd> |
| **Windows** | 설치 파일　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-setup.exe) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-setup.exe) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-setup.exe)<br>포터블 ZIP　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86_64-portable.zip) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-arm64-portable.zip) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-windows-x86-portable.zip) | <kbd>왼쪽 Shift</kbd> + <kbd>왼쪽 Win</kbd> |
| **Linux** | DEB　[x64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86_64.deb) · [ARM64](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-arm64.deb) · [x86](https://github.com/alalbb313/Xoop/releases/latest/download/xoop-linux-x86.deb) | <kbd>왼쪽 Shift</kbd> + <kbd>왼쪽 Super</kbd> |

**트리거 키를 누른 상태에서**

- <kbd>←</kbd> <kbd>↑</kbd> <kbd>↓</kbd> <kbd>→</kbd>　같은 방향키를 반복해서 누르면 창 크기가 화면의 ½, ⅓, ⅔ 순으로 바뀝니다.
- <kbd>-</kbd> <kbd>+</kbd>　이전 또는 다음 디스플레이로 창을 옮깁니다.
- <kbd>&#92;</kbd>　창을 원래 크기로 되돌립니다.

화면 언어는 시스템 설정을 따릅니다. **동작 → 일반 → 언어**에서 19개 언어 중 하나를 선택할 수 있습니다.

<details>
<summary>macOS · Linux</summary>

DMG를 사용하는 경우 Xoop을 응용 프로그램 폴더로 드래그한 다음 해당 폴더에서 실행하세요.

macOS에서는 Xoop에 손쉬운 사용 권한을 허용하세요. 0.0.13 다음 버전부터는 동일한 자체 서명 인증서를 사용합니다. Xoop은 Apple의 공증을 받지 않았습니다.

Linux에서는 X11이 필요합니다.　Debian / Ubuntu (x64) · `sudo apt install ./xoop-linux-x86_64.deb`

</details>

---

[릴리스 노트](https://github.com/alalbb313/Xoop/releases/latest) · [SHA256SUMS](https://github.com/alalbb313/Xoop/releases/latest/download/SHA256SUMS) · [피드백](https://github.com/alalbb313/Xoop/issues/new) · [GPL-3.0](../../LICENSE)

Rust와 CPUI로 [Loop](https://github.com/mrkai77/Loop)을 여러 플랫폼에 이식한 비공식 버전입니다.
