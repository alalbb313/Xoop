# Xoop 的 macOS 图标

Xoop 使用 [Loop 1.4.2](https://github.com/mrkai77/Loop/tree/1.4.2) 的图标资源，原作者为 Kai Azim 及 Loop 贡献者。许可证见 [GPL-3.0](../../LICENSE)。

- `Assets.car` 来自 [Loop 1.4.2](https://github.com/mrkai77/Loop/releases/tag/1.4.2) 第 1693 次构建的应用资源目录。Xoop 通过 AppKit 按名称读取模板和多尺寸图标，不需要另行安装 Loop。
- 发行包默认使用 `AppIcon-White`。为兼容旧版更新器的文件清单，备用图标保留 `AppIcon-Classic.icns` 文件名。其内容由 `iconutil` 将 Loop 原版 [White 图标集](https://github.com/mrkai77/Loop/tree/1.4.2/Loop/Assets.xcassets/App%20Icons/AppIcon-White.appiconset) 的 16 至 1024 像素资源打包而成。Windows 和 Linux 采用同一图标集的 [256 像素 PNG](../icons/White.png)。
- [status.png](../status.png) 对应原版的 `menubarIcon.imageset/menubarIconx2.png`。不带应用包单独运行时，AppKit 将其作为 16 点模板使用。Windows 和 Linux 托盘使用这张模板和同一目录下的 [menubarIconx3.png](../status@3x.png)，根据图标尺寸和主题调整大小与明暗。
- White 显示在图标设置的第一格，Classic 在第六格，完成 400 次操作后解锁。Xoop 启动和切换图标时，用 NSWorkspace 写入应用包的 Finder 自定义图标，并更新程序坞。重新打开设置窗口时会再次应用程序坞图标。设置页、关于页和解锁徽章按缩放比例及外观取用 AppKit 图标。
- 打包脚本在临时目录签名并执行严格验证。首次运行后，应用包根目录包含系统创建的 FinderInfo 与图标资源分支。常规签名验证仍有效，直接对已使用的应用运行 `codesign --verify --strict` 会报告这些元数据。可以在未启动过的 ZIP 解压副本上复核严格验证。

在项目根目录运行 `shasum -a 256 assets/macos/{AppIcon-Classic.icns,Assets.car} assets/status.png assets/status@3x.png` 可检查原始资源。

| 文件 | SHA-256 |
| --- | --- |
| AppIcon-Classic.icns | 2eb7fc2e455e051eed6430eef8a446b4975e5f80c3cbd3741dae9e18e44ee68c |
| Assets.car | e0958c6e209ce33a539a4efa634df0fff6fae009ed251b07e811ce2fd33ae3b7 |
| status.png | 6aeae9ee83ff98bbe25c0894fb0e78979f08592f3b53356d63791e1b955ef32d |
| status@3x.png | 18f112470211fb7eeb1b4ecd311091c5158b68725401c81a02b3f6bc23f4ea50 |
