# Xoop 的应用图标与托盘图标

Xoop 使用 [Loop 1.4.2](https://github.com/mrkai77/Loop/tree/1.4.2) 的图标资源，原作者为 Kai Azim 及 Loop 贡献者。许可证见 [GPL-3.0](../../LICENSE)。

- `Assets.car` 来自 [Loop 1.4.2](https://github.com/mrkai77/Loop/releases/tag/1.4.2) 第 1693 次构建的应用资源目录。macOS 通过 AppKit 按名称加载图标，无需另行安装 Loop。
- Classic 默认可用，White 在第六格，完成 400 次操作后解锁。Classic 由系统绘制，以保留 Tahoe 的外观变化。切换到其他图标时，Xoop 通过 NSWorkspace 同步 Finder 中的图标，并对程序坞使用的 128 点图像做轻微边缘增强。切回 Classic 会移除自定义图标。
- [AppIcon-Classic.icns](AppIcon-Classic.icns) 保留原版 ICNS 的 16、32、128、256 像素素材，另从原版 `AppIcon-Classic` 资源导出 64、512、1024 像素图。通过 `iconutil` 打包为从 16 到 512 点的 1x 和 2x 图标。
- [跨平台图标目录](../icons/) 中，根目录存放 256 像素图，数字子目录以物理像素命名。其他 12 款图标的 16、32、64、128、256 像素图来自原版各自的 `AppIcon-*.appiconset`。Windows 可执行文件和 Linux 桌面入口还使用由 AppKit 在目标尺寸下绘制的 Classic。运行时根据所选图标和实际像素尺寸取图，中间尺寸先预乘透明度再缩放。
- [status.png](../status.png) 和 [status@3x.png](../status@3x.png) 是原版的 `menubarIconx2.png` 和 `menubarIconx3.png`。16 像素版本将单像素圆环对齐像素网格。macOS 由系统为菜单栏模板着色，Windows 和 Linux 托盘根据主题切换黑白。
- 打包脚本在临时目录签名并执行严格验证。选择自定义图标会在应用包根目录创建 Finder 元数据。常规签名验证仍有效，严格验证可在未启动过的 ZIP 解压副本上复核。

在项目根目录运行 `shasum -a 256 assets/macos/{AppIcon-Classic.icns,Assets.car} assets/status.png assets/status@3x.png` 可检查资源。

| 文件 | SHA-256 |
| --- | --- |
| AppIcon-Classic.icns | 4557b9ea1731cee37f4404fa7d2def5f21fe8d90f6781bd00926d18cc0040316 |
| Assets.car | e0958c6e209ce33a539a4efa634df0fff6fae009ed251b07e811ce2fd33ae3b7 |
| status.png | 6aeae9ee83ff98bbe25c0894fb0e78979f08592f3b53356d63791e1b955ef32d |
| status@3x.png | 18f112470211fb7eeb1b4ecd311091c5158b68725401c81a02b3f6bc23f4ea50 |
