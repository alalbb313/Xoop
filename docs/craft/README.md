# Loop 行为参考

[Craft Anything CLI 0.7.0](https://github.com/storytold/craft-anything/releases/tag/v0.7.0) 以 `--deep` 模式读取了 [Loop 5d72ca4](https://github.com/mrkai77/Loop/tree/5d72ca42940dc2a36e1d0af57ac63abe244b1c49) 的公开源码。`app-source-import` 为 419 个文件建立索引，跳过 3 项。随后 `core-text-read` 完整读取 30 个不同的 Swift 文件，脚本核对每份文件的 SHA-256，再从读取结果中提取 [loop-reference.json](loop-reference.json)。

## 设置窗口的发行版基线

[Loop 1.4.2](https://github.com/mrkai77/Loop/tree/742f321d9688049811e8dfecc5f508adc4277e56) 的设置窗口与开发版不同。执行 `scripts/reference-release.sh` 会另建 Craft 项目，索引 328 个文件，核对 SettingsContentView 和 SettingsTab 的散列，生成 [loop-1.4.2.json](loop-1.4.2.json)。三栏宽度为 240、390、520 点，两个分隔线各占 1 点。macOS 实际测得窗口为 1152 × 652。功能对照仍保留开发版的手势、吸附和布局快照。

## 复跑

在项目根目录执行 `./scripts/research.sh`。需要 Git 和 Python 3。macOS 上脚本用 curl 下载官方通用 CLI 压缩包，校验 SHA-256 后解压。也可用 `CRAFT_CLI` 指定已有的 0.7.0 可执行文件。CLI、参考仓库和包含完整路径及原文的本机证据均保留在 `.local/` 下，证据项目为 `.local/craft/research.cany`。重复运行会重新生成 JSON。应用构建和运行无需下载参考仓库。

## 如何对照

- `frames` 的 29 个布局取自 [WindowDirection](https://github.com/mrkai77/Loop/blob/5d72ca42940dc2a36e1d0af57ac63abe244b1c49/Loop/Window%20Management/Window%20Action/WindowDirection.swift#L171-L206)。每项按左、上、宽、高排列，单位为工作区对应轴的比例，未计窗口间隙。全屏与最大化的比例相同，系统行为另行验证。
- `radial` 的前八项从正上方顺时针排列，最后一项为中心。按[鼠标距离判定](https://github.com/mrkai77/Loop/blob/5d72ca42940dc2a36e1d0af57ac63abe244b1c49/Loop/Core/Observers/MouseInteractionObserver.swift#L138-L163)，默认移动不超过 10 点不选中，超过 10 点到 28 点选中中心，更远时按 45° 分区。外圈起点等于半径减去环宽。
- `keybinds` 对应 [10 组默认快捷键](https://github.com/mrkai77/Loop/blob/5d72ca42940dc2a36e1d0af57ac63abe244b1c49/Loop/Window%20Management/Window%20Action/WindowAction%2BDefaults.swift#L14-L41)。数组中的动作按循环顺序排列。方向键连续触发分别占用一半、三分之一、三分之二。中心轮盘的第二项保留窗口尺寸，上方留白占剩余高度的四分之一。
- `defaults` 区分预览样式和实际窗口位置。原版在[开启预览时](https://github.com/mrkai77/Loop/blob/5d72ca42940dc2a36e1d0af57ac63abe244b1c49/Loop/Core/LoopManager.swift#L347-L375)于正常松开触发键后提交，取消时跳过提交。

- `directions` 记录 94 个方向，含 93 个用户可选动作和内部未选中状态。测试对照名称，并单独验证几何和部分行为。名称相同不代表平台功能完全相同。
- `flags` 与 `defaults` 还包括手势、吸附、修饰键、标题栏范围和手势步长。来源包括 GestureBinding、MultitouchTrigger、WindowDirection+Snapping 和 Defaults+Extensions。
- `settings_widths` 和 `icon_thresholds` 对照了 230 / 390 / 520 点宽度和 13 个不同的解锁门槛。

这些数据描述固定提交的源码行为。Craft Anything 负责取证，Python 提取数值和动作顺序，Rust 与 GPUI 实现由本项目编写。两套取证脚本都不会启动原版应用，也未使用 `rebuild` 调用外部 AI。另一次本机对照使用了已经打开的原版应用，见[验证记录](../verification.md)。
