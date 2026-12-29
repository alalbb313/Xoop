# Xoop 使用与构建指南

Xoop 是 [Loop](https://github.com/mrkai77/Loop) 的非官方跨平台移植版。按住触发键、移动光标或按方向键，松开时应用窗口布局。桌面界面和覆盖层使用 CPUI 0.4.2。窗口管理可离线使用。

![Xoop 图标设置](xoop-icons.png)

设置界面对照 [Loop 1.4.2](https://github.com/mrkai77/Loop/tree/1.4.2)，分为主题、设置和 Xoop 三组。在[桌面工具](desktop-tools.md)中可开启截图和网速窗口。透明任务栏仅在 Windows 提供。点击侧边栏「Xoop」标题可展开「手势」及「移植版设置」。窗口的明暗外观跟随系统。

## 开始使用

[下载最新正式版](https://github.com/alalbb313/Xoop/releases/latest) · [构建记录](https://github.com/alalbb313/Xoop/actions/workflows/check.yml) · [提交问题](https://github.com/alalbb313/Xoop/issues/new)

在 Mac 的「关于本机」查看芯片。Apple 芯片选 `arm64`，Intel 选 `x86_64`。两种安装方式任选其一。

- **PKG**　运行安装器，把 Xoop 安装到「应用程序」。从 v0.0.13 起，安装完成后会尝试为当前桌面用户启动 Xoop。如果没有自动打开，请从「应用程序」手动启动。
- **DMG**　打开磁盘映像，把 Xoop 拖到「应用程序」文件夹。复制完成后推出磁盘映像，从「应用程序」打开 Xoop。

PKG 安装器本身未签名，Xoop 未经 Apple 公证。从 0.0.14 起，DMG、PKG 和 ZIP 中的 Xoop 应用使用同一张长期自签名证书。首次使用辅助功能、截图或录屏时，仍需按 macOS 的提示授权。

Windows 和 Linux 都提供 ARM64、x64 和 x86。Windows 运行安装程序或将便携 ZIP 解压到可写目录。Debian 和 Ubuntu 用户选择 DEB，例如在 x64 上运行 `sudo apt install ./xoop-linux-x86_64.deb`。

卸载时会保留设置和个人文件。在 Mac 上，从「应用程序」打开 Xoop，选择「关于 → 卸载 Xoop」，点击「退出并在访达中显示」，再按 ⌘ Delete 将应用移入废纸篓。Windows 安装版可在「设置 → 应用 → 已安装的应用」中卸载。便携版退出后只删除 `Xoop.exe`，保留旁边的 `.loop-data` 文件夹。

| 系统 | 本地构建 | 默认触发键 | 运行条件 |
| --- | --- | --- | --- |
| macOS 13+，Apple Silicon 或 Intel | `dist/Xoop.app` | 左 Shift + 左 ⌘ | 在「系统设置 → 隐私与安全性 → 辅助功能」中允许 Xoop，若全局事件接口仍不可用请检查输入监控权限。终端启动和 Finder 启动的授权可能不同。 |
| Windows x64 | `dist/xoop-windows-x86_64.exe` | 左 Shift + 左 Win | 目标应用与 Xoop 应处于同一权限级别。当前源码构建为单个图形界面 EXE，双击启动无控制台，仍支持命令行和重定向。 |
| Linux x86-64 | `dist/xoop-linux-x86_64` | 左 Shift + 左 Super（Win） | glibc 2.35+、X11、EWMH 窗口管理器、XShape 和合成器。中文界面需要中文字体。 |

第一枚 Classic 默认可用，White 位于第六格，完成 400 次操作后解锁。全部 12 枚额外图标按原版的 25、50、100、200、400、500、1000、1500、2000、2500、3000、5000 次门槛依次解锁。用触发键、中键或触控板完成一次有效的轮盘操作计一次，取消、预览、切换焦点、拖动吸附和命令行操作都不计数。Xoop 从 `.loop-data` 读取自己的图标、进度和快捷键。导入原版偏好时保留本机 Xoop 的图标及次数。

macOS 上，首次打开前的 Xoop.app 在桌面和访达中显示灰底 White。启动后，访达和程序坞跟随 Xoop 的图标设置。新用户默认使用第一格的蓝底 Classic，已有用户沿用自己的选择。同步访达图标需要应用包可写。发行包的外观不影响图标解锁进度。

Windows 的可执行文件和 Linux 桌面入口使用 Classic。两个平台的窗口和任务栏图标跟随所选的程序坞图标。系统托盘独立使用 macOS 菜单栏的单色图标，切换应用图标不会更改托盘图形。Linux 托盘需要桌面支持 StatusNotifierItem 或 AppIndicator。Linux 的 DEB 包包含命令、桌面入口和图标。

从 0.0.3 或 0.0.4 升级时，原来显示 White 且使用不足 400 次的用户会切回 Classic。已经达到解锁条件的用户保留原图标。Linux 便携版的应用内更新只替换可执行文件。使用 DEB 安装的版本会同时更新桌面入口和图标。

1. 运行 `--demo` 可试用设置和布局，无全局监听，不保存设置。三个平台的右侧预览都不加载背景图。macOS 使用系统模糊。Windows 保留原生标题栏，右侧使用 Acrylic 模糊和半透明主题色。系统不支持或图形设备无法合成时，会回到不透明绘制。Linux X11 使用随明暗外观变化的纯色底。
2. 打开常驻应用。开启「调整光标下的窗口大小」后，把光标放在要调整的窗口上，再按住触发键。关闭该选项后，轮盘操作前台窗口。在 macOS、Windows 和 Linux 上，若按下触发键时目标是 Xoop 设置窗口，只显示轮盘和方向高亮。即使随后把光标移到其他应用，松键也不会移动或缩放任何窗口。仍可拖动顶部标题栏的空白处移动设置窗口。录入快捷键或打开编辑面板时暂停监听。macOS 和 Windows 上，光标指向桌面时可以预览轮盘。使用默认设置时，移动不超过 10 点不选中，超过 10 点到 40 点选择中心，更远时选择外圈。按 Esc 或移回起点取消。
3. 同一方向键连按可在半屏、三分之一和三分之二之间切换。按两个垂直方向键选择对应的四分之一。按住触发键时，按空格将窗口移到屏幕中心，按回车最大化。选中轮盘方向后左击可前进，若触发键中没有 Shift，可用 Shift 反向循环。
4. macOS 点击红色关闭按钮或按 ⌘W 会收起设置窗口，Xoop 继续在后台运行。点击程序坞中的 Xoop 图标、选择菜单栏的「打开设置」或重新打开应用可恢复窗口。按 ⌘Q 退出 Xoop。设置打开时显示程序坞图标，关闭后按「图标 → 在程序坞中显示」决定是否保留，在应用包的「行为」中申请登录启动。Windows 点击最小化或关闭会收起到系统托盘，点击托盘图标或重新运行 EXE 打开设置。右键托盘图标选择「退出 Xoop」或在设置中按 Ctrl+Q 退出。Linux 可通过托盘打开设置、检查更新或退出。最小化保留进程，关闭窗口会退出。

右键点击 macOS 菜单栏或 Windows、Linux 托盘中的 Xoop 图标，菜单依次显示版本号、「桌面工具」「检查更新」「打开设置」和「退出 Xoop」。macOS 和 Windows 的菜单宽度随当前语言调整，Linux 的宽度和间距由桌面面板决定。

Windows 任务栏图标的右键菜单也提供前四项。点击版本号打开「关于」，点击「桌面工具」弹出与托盘相同的工具列表。

### 界面语言

在「行为 → 通用 → 语言」中选择「跟随系统」或指定界面语言。macOS 的语言选项位于「隐藏菜单栏图标」下方，Windows 和 Linux 的选项位于「随系统启动」下方。菜单按各语言的本名显示，宽度随文字自动调整，可滚动浏览或用方向键选择、回车确认。切换后，设置页和应用菜单立即更新，手动选择的语言会保存在本机。

内置 19 种界面语言，包括简体中文、繁体中文、英语、阿拉伯语、德语、西班牙语、法语、印地语、印尼语、意大利语、日语、韩语、荷兰语、波兰语、葡萄牙语（巴西）、俄语、泰语、土耳其语和越南语。所有译文随应用打包，离线可用。

首次使用、旧版配置未指定语言或恢复默认设置后，Xoop 按系统的语言偏好顺序匹配支持的语言。所有首选语言均不受支持时使用英语。用户命名的快捷键、循环和应用名称保持原样。

### 便携版随系统启动

在 Windows 和 Linux 的「行为 → 随系统启动」中开启。默认关闭，仅对当前用户生效。Windows 登录后 Xoop 收起到托盘，托盘不可用时显示设置窗口。Linux 通过支持 XDG 自启动的桌面环境启动并请求最小化。macOS 继续使用「随 macOS 启动」和系统登录项。

开关记录当前可执行文件的绝对路径。移动或重命名程序前请先关闭，在新位置重新开启。关闭只移除当前副本的启动项。若系统启动管理器单独禁用了 Xoop，还需在那里允许启动。复制设置文件不会替另一台电脑开启自启动。

### 触发键和目标窗口

新安装或恢复默认设置后，macOS 使用左 Shift + 左 ⌘，Windows 使用左 Shift + 左 Win，Linux X11 使用左 Shift + 左 Super（Win 键）。默认区分左右键，按键先后顺序不限。如果与系统快捷键冲突，可在「快捷键 → 触发键」中更改。三个平台的通用默认值一致，轮盘半径为 50、厚度为 10，预览边距为 10、边框宽度和强调色不透明度均为 0，模糊默认开启。升级保留已保存的触发键、外观和图标进度。为修正早期 Windows 配置沿用的关闭状态，本次 Windows 构建首次读取旧配置时会开启「调整光标下的窗口大小」，之后手动关闭的选择会保留。

- 「行为 → 调整光标下的窗口大小」默认开启。按下触发键时锁定光标下的窗口，移动光标选方向或按关联的方向键都作用于该窗口。Windows 和 Linux 会在触发延迟结束时复核窗口及进程，目标已失效时取消操作。关掉此选项可改用前台窗口。
- 独立快捷键始终操作前台窗口。光标在另一台显示器上时，跨屏操作也从前台窗口所在的显示器开始。

### 轮盘与预览的刷新率

触发键唤出的轮盘和窗口预览使用同一个动画时钟，按弹窗所在屏幕的刷新周期绘制。跨屏时会重新选择显示器。Windows 和 Linux X11 如果使用不同刷新率的多台显示器，Xoop 会根据目标屏幕的周期安排重绘。静止后停止请求动画帧。系统合成器、可变刷新率和设备负载会影响实际显示帧率。

### 跨屏和初始大小快捷键

| 动作 | 三平台默认快捷键 |
| --- | --- |
| 上一个屏幕 | 触发键 + `-` |
| 下一个屏幕 | 触发键 + `+` |
| 初始大小 | 触发键 + `\` |

按住触发键，再按主键盘上的对应键。加号和等号共用一个键，配置文件将其记为 `=`。默认触发键已经包含 Shift。跨屏操作需要至少两台显示器，按设置中的屏幕顺序循环。三项操作都会跟随触发键变化，可在「快捷键」中右键解除关联。升级会保留已保存的快捷键。

### 检查更新与发送反馈

在「关于」点击「检查更新」。macOS 也可以从 Xoop 应用菜单或菜单栏图标检查。Xoop 在后台请求 [GitHub 的最新正式版接口](https://docs.github.com/en/rest/releases/releases#get-the-latest-release)，按版本号比较，跳过草稿和预发布版。若有新版，窗口会显示版本和下载大小。演示模式只能检查。

从 0.0.14 起，点击「更新并重新启动」后，Xoop 会先用内置的 Ed25519 公钥验证发布清单，再核对版本、本机对应的文件名和 GitHub 提供的 SHA-256。下载时校验长度和文件摘要，安装前重新核对文件。缺少签名、签名无效或文件不符都会停止更新。旧版客户端不会自动获得新的验签逻辑。

更新需要联网、系统 curl 和相应目录的写权限。macOS 需启动 Xoop.app，Windows 需要系统 Windows PowerShell，Linux 使用系统的 /bin/sh 和 coreutils。便携版会在应用所在目录暂存并检查可执行文件的架构和版本。系统安装的 PKG 和 DEB 在配置目录下暂存，通过校验后交给系统安装器。设置和解锁进度保存在原位置。

#### macOS 的授权与首次切换

- Xoop 直接从安装路径运行。客户端不生成证书、不导入钥匙串，也不对下载的应用重新签名。
- 从临时签名或开发证书首次切换时，macOS 可能要求重新授权。旧版 ZIP 更新器会拒绝新的自签名应用，遇到这种情况请退出 Xoop，用新 DMG 或 PKG 安装一次，保留原来的配置目录。
- 后续版本保持相同的应用标识、证书和[指定要求](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements/)，以便 macOS 按同一身份识别它。系统仍管理授权，无法保证每次升级都不再询问。
- ZIP 原位更新还会检查应用结构、实际签名证书和内嵌的指定要求。新程序启动失败时会尝试回滚。系统 PKG 更新验证的是签名清单和整个安装包的摘要，发布打包时另行检查安装包中的应用与签名原件一致。

#### 发布可更新的版本

推送到 `main`、创建面向 `main` 的拉取请求或手动运行 [GitHub Actions](../.github/workflows/check.yml) 时，会构建三个系统共八个架构版本。可在对应任务的 Artifacts 区域下载。这些构建不会创建正式发布版。

主分支的 `xoop-latest` 构建产物汇集 21 个文件、SHA-256 清单和独立的 Ed25519 签名。清单首行是 `# Xoop main <完整提交编号>`。解压后可在项目根目录运行 `python3 -B scripts/sign-updates.py --verify-only main-<完整提交编号> <解压目录>` 核对全部文件。正式客户端只接受带正式版标签的清单。

推送到 `main` 和发布正式版时，Intel Mac 交叉编译 ARM64 应用和测试程序，校验应用签名、架构和版本。手动运行和拉取请求会在 Apple Silicon 上运行 ARM64 测试。Windows ARM64 由 x64 构建机交叉编译并核对 EXE 架构。其余版本在构建机上运行测试。

正式发布时，将 Cargo.toml 与 Cargo.lock 的包版本同步到待发布版本，macOS 的 CFBundleVersion 由版本号生成，将英文更新说明写入 `docs/releases/版本号.md`。GitHub Actions 会添加英文简介、下载表和安装提示，并检查更新说明是否残留中文。提交后推送同名的 `v主版本.次版本.修订号` 标签。全部构建成功后，发布任务会验证 21 个文件，生成并校验 `SHA256SUMS` 和独立签名 `SHA256SUMS.sig`，再创建[正式发布版](https://github.com/alalbb313/Xoop/releases)。

| 平台 | 安装包 | 磁盘映像或便携包 |
| --- | --- | --- |
| macOS Apple Silicon | `Xoop-macos-arm64.pkg` | `Xoop-macos-arm64.dmg` |
| macOS Intel | `Xoop-macos-x86_64.pkg` | `Xoop-macos-x86_64.dmg` |
| Windows x64 | `xoop-windows-x86_64-setup.exe` | `xoop-windows-x86_64-portable.zip` |
| Windows ARM64 | `xoop-windows-arm64-setup.exe` | `xoop-windows-arm64-portable.zip` |
| Windows x86 | `xoop-windows-x86-setup.exe` | `xoop-windows-x86-portable.zip` |
| Linux x64 | `xoop-linux-x86_64.deb` | — |
| Linux ARM64 | `xoop-linux-arm64.deb` | — |
| Linux x86 | `xoop-linux-x86.deb` | — |

从 DMG 拖入「应用程序」的用户副本通常通过 ZIP 更新。macOS 通过 Launch Services 从原路径重新打开应用，更新器会核对实际启动路径和进程状态。通过 PKG 安装的 Xoop 更新时会打开系统安装器，安装完成后由安装脚本在当前用户的桌面上自动打开。Windows 和 Linux 的便携版通过单个可执行文件更新。Linux 的 DEB 更新由系统安装器接手，安装后请重新打开 Xoop。

「发送反馈」打开 [Xoop 的新建 Issue 页面](https://github.com/alalbb313/Xoop/issues/new)。「关于」页的「捐赠」打开 [Xoop 仓库主页](https://github.com/alalbb313/Xoop)。「致谢」只列出原版 [Loop](https://github.com/mrkai77/Loop)。

### 检查 macOS 触发键是否生效

1. 在「快捷键 → 触发键」查看当前组合。新用户默认按住左 ⌘ + 左 Shift，也可点击「更改」录入 Fn。确认「高级 → 仅在选择方向后显示」已关闭。把光标放在普通应用窗口上，按住触发键，确认轮盘出现。按左方向键或把鼠标向左移出圆环，松开触发键后窗口应移到左半屏。没有选择方向时，窗口会保持原位。
2. 运行 `./dist/Xoop.app/Contents/MacOS/Xoop doctor` 查看常驻进程的辅助功能授权、监听状态、触发次数和目标窗口可用性。次数只对应本次监听，切换到设置窗口、重启或修改设置会重建监听。若提示未连接，显示的权限仅适用于命令行进程。未授权时仍可在前台的设置窗口内预览轮盘。控制其他应用仍需辅助功能权限。
3. 临时签名的构建发生变化或切换证书后，macOS 可能要求重新授权。可在「高级 → 权限」点击「请求…」。如果旧条目已经打开但当前 Xoop 仍未授权，移除旧的 Xoop 条目，再添加实际运行的应用。系统安装的应用通常在 `/Applications/Xoop.app`，项目内的应用在 `dist/Xoop.app`。保持 Xoop 运行，授权生效后页面应变为「已授权」，启用中的快捷键监听会自动恢复。不要改动其他应用的权限。

## 手势、吸附和排除

| 设置位置 | 用法 |
| --- | --- |
| Xoop → 手势 → 触控板手势 | 默认关闭。开启后默认用双指在窗口顶部 50 点内滑动或缩放。滑动改变外圈方向，拉长或收回行程可切换循环步骤，缩放对应中心。可为 2 至 5 指指定单向、捏合、张开等动作。双指限定标题栏，三指以上可选任意位置。相同指数量和类别的重复绑定会冲突。单向绑定可以覆盖同指数量的轮盘方向。 |
| 行为 → 窗口贴靠 → 开启窗口吸附 | 默认关闭。将窗口拖至左右边缘、顶部、底部或四角，松开鼠标应用布局。默认距离 2 点，顶部另计菜单栏。沿长边拖动可选三分之一和三分之二。支持拖拽时恢复原始大小。 |
| 排除的应用 → 添加 | macOS 可在系统选择器多选应用，Windows 可浏览应用，其他平台可从列表或标识选择。标识使用 macOS bundle ID、Windows 可执行文件名或 X11 WM_CLASS。排除的目标不参与快捷键、手势和吸附。 |
| 快捷键 → 触发键 | 三平台都支持最多五个修饰键组合。Windows 和 Linux 支持左右 Ctrl、Alt、Shift 和 Win（Linux 上称为 Super）。macOS 支持左右 Control、Option、Shift、⌘ 以及 Fn。点击「更改」，按住需要的键后全部松开以保存。按 Esc 取消。macOS 和 Windows 可在录入时按 Delete 清空。可控制左右键区分、双击、延迟、中键附加触发和 Shift 逆向操作。 |
| 快捷键 → 快捷键 | 点左侧动作名称打开搜索，方向键选择，回车确认。点右侧键帽录入最多六个按键，松开第一个普通键时确认，Esc 取消。若组合已占用，会显示冲突动作并保留原绑定。选中行后可拖拽排序，按 Delete 移除选中的行。 |
| 快捷键 → 快捷键 → 右键菜单 | 右键点组合键，选「解除与触发键的关联」可将当前组合独立保存，今后不跟随触发键变化。独立录入至少需要一个修饰键。「关联触发键」恢复关联。「清空快捷键」清空按键并恢复关联，保留动作。 |
| 快捷键 → 快捷键 → 循环 | 点循环图标编辑名称、增删子项或拖动排序。点子项名称可另选动作。自定义布局和收纳可分别设置尺寸、位置和名称。 |
| 高级 → 允许自定义环形菜单 | 允许 1 至 32 个外圈扇区和 1 个中心。可增删、移动、重新指定动作及编辑循环。关闭自定义会暂时使用默认九个位置。 |
| 行为 → 边距 | 简单模式统一设置边距。自定义模式可独立调整上、右、下、左、全局菜单栏和窗口间距。 |

macOS 使用活动 Quartz 事件监控，Windows 使用定向低级钩子，X11 使用按键抓取与重放。触发期间命中绑定的按键及相应抬起由 Xoop 处理，普通输入与未绑定的按键继续传给前台应用。未收集文字或保存全局输入记录。系统保留组合、其他快捷键工具、桌面或手势驱动可能优先处理输入。若使用相同绑定，请先退出原版 Loop 或其他 Xoop 副本。

macOS 从 MultitouchSupport 接收触点，不可用时尝试通过 Quartz 获取双指滚动和缩放。Xoop 识别到已绑定的手势后会尝试阻止相应的滚动、缩放、导航和惯性事件继续发送。普通滚轮和未被接管的手势仍会放行。Windows 依赖精密触控板 HID 数据。X11 多指滑动和捏合需要 XI 2.4，双指滑动尝试读取触控板连续滚动轴。设备驱动和系统手势可能限制可用指数量或产生同时响应。

## 布局与存储

- 点击侧边栏的「Xoop」展开「移植版设置」，在页面底部点击「恢复默认设置…」。确认后会恢复本平台的默认外观、窗口行为、快捷键和手势，清空自定义布局和应用排除列表。使用次数、已解锁的图标和系统登录启动设置会保留。按 Esc 或点击「取消」可放弃恢复。
- 除固定布局外，支持定向伸缩、移动、等比缩放、填充可用空间、聚焦、最小化其他窗口、跨屏和边缘收纳。关闭预览时可直接调整布局。若目标应用设置了最小尺寸或禁止移动，系统可能限制结果。
- 边缘收纳默认保留 20 点。移开指针再悬停约 220 毫秒可取回。也可绑定取回快捷键。退出或暂停时会尝试恢复。窗口历史在进程内按窗口保留最近 32 步。
- 在项目中运行时，配置和快捷键导入导出分别位于 `.loop-data/settings.json` 和 `.loop-data/keybindings.json`。首次保存配置时创建目录，也会保存图标解锁计数。Windows 安装版和各平台便携版将数据放在程序或应用包旁。Windows 默认安装到 `%LOCALAPPDATA%\Programs\Xoop`。macOS 安装版优先使用当前用户已有的 `/Applications/.loop-data`，新配置放入 `~/Library/Application Support/Xoop/.loop-data`。Linux DEB 版使用 `$XDG_DATA_HOME/Xoop/.loop-data`，默认是 `~/.local/share/Xoop/.loop-data`。从便携版切换安装方式前请先退出 Xoop，如需迁移配置，请备份并复制原来的 `.loop-data` 到新位置。

### 从 Loop 1.4.2 迁移本机偏好

在 macOS 上使用 [导入脚本](../scripts/import-loop.py)。它只读取指定的原版 plist，默认列出差异。关闭项目移植版后加 `--apply`，脚本用本项目的应用副本校验设置，并把旧文件备份到 `.local/parity/`。不会修改原版权限、登录项或原版配置。界面亮色时可省略 `--dark`。

```bash
preferences="$HOME/Library/Preferences/com.MrKai77.Loop.plist"
source .local-env
python3 scripts/import-loop.py "$preferences" --dark
python3 scripts/import-loop.py "$preferences" --dark --apply
python3 scripts/import-loop.py "$preferences" --dark --check
```

导入面向 1.4.2 的常用键、循环、自定义颜色、边距和以应用网址保存的排除项。遇到无法识别的动作、键码或应用时会中止导入。手势等移植版独立设置保留原值。个人偏好与本机截图不随发行包分发。

## 命令行

macOS 使用 `./dist/Xoop.app/Contents/MacOS/Xoop`，下述 `xoop` 表示对应系统的可执行文件。

```sh
xoop --version
xoop --demo
xoop --preview
xoop doctor
xoop list actions
xoop list keybinds
xoop list radial-menu
xoop list gestures
xoop list screens
xoop list windows
xoop list apps
xoop list excluded-apps
xoop run left-half --dry-run
xoop run undo --window-id 1234
xoop --standalone list actions
xoop run keybind:left --window-id 1234 --dry-run
xoop run right-half --screen-id 2 --dry-run
xoop run maximize --bundle-id com.apple.Safari --dry-run
xoop 'xoop://list/gestures'
```

`--preview` 显示三秒覆盖层。运行 `run` 时可用 `--dry-run` 计算位置，省略后会执行操作。窗口编号与应用标识二选一。目标通常需要有可见窗口。macOS 常驻版执行带有 bundle ID 的命令或 URL 时，若目标应用未运行，会尝试用系统工作区启动已注册的本地应用，并等候窗口出现，最长约 3 秒。已排除应用和 `--dry-run` 不启动目标。跨屏编号从 1 起，按设置中的显示器顺序排列。

应用运行时，同一配置目录的 CLI 和 URL 会把请求交给常驻进程，共用窗口历史和循环进度。macOS 和 Linux 使用配置目录内的 `loop.sock`，Windows 使用按用户、会话和配置目录区分的本机命名管道。未运行常驻版时，CLI 仍可执行单次操作。也可加 `--standalone` 跳过连接。收纳、取回、撤销、恢复初始大小以及 Windows 无边框全屏需要常驻应用。

macOS 包声明了 `xoop://`，并兼容旧的 `loop://`。可用 `xoop://run/right-half`、`xoop://run/left-half?screenID=2` 等形式，也可传入 `windowID` 或 `bundleID`。系统决定使用哪个注册了该协议的应用。本项目没有改动默认协议处理器。直接向可执行文件传入 URL 可绕过协议选择。

## 构建和检查

本地使用 Rust 1.100.1，依赖见 Cargo.lock。源码包解压后需准备 Rust 工具链。`.local-env` 将工具链、依赖和临时文件目录指定在项目内，若使用 rustup，可在载入该文件后执行 `rustup toolchain install 1.100.1 --profile minimal --no-self-update` 并设置 `export RUSTUP_TOOLCHAIN=1.100.1`。macOS 使用 Xcode Command Line Tools。Windows 原生构建需要 MSVC 工具链和 Windows SDK 的资源编译器。Linux 需要 C/C++ 工具、pkg-config、fontconfig、FreeType、xcb、xkbcommon 和 xkbcommon-x11 开发包。

```sh
source .local-env
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
```

Windows x64 的本地构建和 CI 共用 `scripts/windows-flags.sh`。`.local-env` 已加载它。若交叉编译时单独设置了 `CARGO_HOME`，请在设置后执行 `source scripts/windows-flags.sh`。脚本缩短程序中记录的依赖源码路径，保留包名、版本和文件名。路径含空白字符时跳过映射。

macOS 运行 `./scripts/package-macos.sh` 生成本机架构的 `dist/Xoop.app`。安装两个架构的 Rust 目标后，可运行 `XOOP_MACOS_ARCH=universal ./scripts/package-macos.sh` 生成同时支持 Apple Silicon 和 Intel 的应用。指定 `--archive-only` 或单独交叉构建非本机架构时，脚本会用同一份已签名应用生成 PKG 安装包、DMG 磁盘映像和应用内更新用的 ZIP，输出到 `dist/`。

制作 DMG 需要 macOS 自带的磁盘映像工具、Xcode 命令行工具和带 pip 的 Python 3。打包脚本在项目临时目录下载并校验两项固定版本的 Finder 布局依赖，完成后清理。用户安装 Xoop 时无需 Python。

### 发布签名

正式打包使用 [macOS 签名脚本](../scripts/sign-macos.py) 和 [更新清单脚本](../scripts/sign-updates.py)。本地与主分支、正式标签的 Actions 构建共用同一张 RSA 3072 位证书，有效期至 2046 年 12 月 26 日。脚本校验 [rcodesign 0.29.0](https://github.com/indygreg/apple-platform-rs/releases/tag/apple-codesign%2F0.29.0) 工具包的 SHA-256，并用系统 codesign 检查每个架构的签名。指定要求固定 `app.loop.gpui` 与签名证书。证书的 SHA-1 指纹用于 macOS 的要求语法，发布清单中的文件摘要使用 SHA-256。

要保留发布身份，请安全备份 `.local/release-signing/` 中的四个文件。清理项目缓存时保留该目录，目录权限为 0700，文件权限为 0600。两把私钥分别加密，口令和密钥须作为机密保存。Git 仅跟踪 [证书指纹和更新公钥](../assets/signing/)。恢复项目时使用原有密钥，重新生成的密钥会与现有客户端不匹配。

[Actions 工作流](../.github/workflows/check.yml) 需要下列受保护的 Secrets。保护主分支和发布标签，限制能更改签名工作流的人员。不要把值写进工作流、构建日志或命令行参数。

| Actions Secret | 对应的本地机密 |
| --- | --- |
| `XOOP_MACOS_P12_BASE64` | `macos.p12` 文件的 Base64 |
| `XOOP_MACOS_P12_PASSWORD` | `macos.password` 的内容，去掉末尾换行 |
| `XOOP_UPDATE_KEY_BASE64` | `update.pem` 文件的 Base64 |
| `XOOP_UPDATE_KEY_PASSWORD` | `update.password` 的内容，去掉末尾换行 |

macOS 签名步骤只读取证书和对应口令。发布任务独立读取 Ed25519 私钥及其口令。缺少所需机密或密钥不匹配时对应任务会失败。拉取请求及其他分支的手动构建仅供测试，使用临时签名。没有发布凭据的贡献者可以显式运行 `./scripts/package-macos.sh --adhoc-test`，测试应用留在暂存区，不替换 `dist/Xoop.app`。

本地创建更新归档需要 OpenSSL 3 或更新版本。脚本会查找 PATH 和 Homebrew 常用目录。单架构打包生成的清单只覆盖本次生成的 DMG、PKG 和 ZIP。完整发布清单覆盖所有平台，首行为 `# Xoop release v主版本.次版本.修订号`，后续每行是小写 SHA-256、两个空格和文件名，均以 LF 结尾。`SHA256SUMS.sig` 是完整清单原始字节的 64 字节 Ed25519 签名。发布任务用客户端内置的同一公钥复核。

参见[验证记录](verification.md)和 [macOS 测试助手](../scripts/macos-probe/README.md)。

## 对照范围

本版尚未达到逐像素和全功能一致。CPUI 重绘控件，部分图标、模糊、动画和主题与 SwiftUI 有差异。macOS 从系统提供的本地墙纸图像取色，无法读取时保留上次有效颜色或使用内置配色。Windows 和 Linux 使用内置配色。快捷键和循环子项可保存各自的自定义窗口和收纳参数。轮盘引用在导入时解析为静态动作。macOS 上的快捷键动作选择器可越过设置窗口边界，Windows 和 Linux 在主窗口内弹出。未提供 iCloud 同步。命令行使用本项目的本地协议和顺序显示器编号，未完全兼容原版的输出格式及历史链接。macOS Spaces 和目标圆角使用可选系统接口，随系统版本变化。Windows 全屏采用可恢复的无边框方式，无法按编号把其他应用移到虚拟桌面。Windows、Linux 未提供通用触觉反馈。原生 Wayland 暂不支持。

项目按 [GPL-3.0](../LICENSE) 分发。[macOS 图标及来源](../assets/macos/README.md)对应原版 Loop 1.4.2。macOS 符号通过 AppKit 在运行时绘制。窗口行为及应用图标、菜单栏图标、解锁图标和关于页素材来自 [Kai Azim 与 Loop 贡献者的原始仓库](https://github.com/mrkai77/Loop/tree/5d72ca42940dc2a36e1d0af57ac63abe244b1c49)。
