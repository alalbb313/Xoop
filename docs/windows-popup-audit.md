# Windows 截图窗口及工具栏核对表

对照 CM-idea 的[截图工具 Lite 0.1.36](https://api.github.com/repositories/1347574896/commits/7c1f8f8dc8e39f32ce5da3267ec6825e6e80a6ca)和[晾衣架 0.1.16](https://api.github.com/repositories/1434826053/commits/a7fee54f0e554d5a15560f68058e2bc5420b291a)的窗口、事件及绘制代码。截图工具的上游路径相对于 `Native/Src/`，晾衣架的上游路径相对于仓库根目录。下表区分已接入的操作与尚有差异或需要在 Windows 比对的表现。尺寸采用逻辑像素。

本表记录源码核对结果。旧版离屏预览和现有本地测试包可能早于这些改动，实际效果仍需在 Windows 上验证。

### Lite 0.1.36 回归检查

| 操作 | 应观察到的结果 |
| --- | --- |
| 打开鼠标状态模拟，切换全局和场景模式 | 光标旁的鼠标图示跟随，右键红色，松开恢复。滚轮方向保留 300 毫秒。图示不抢焦点。 |
| 在不同缩放比例的屏幕四角取色 | 鼠标图示应避开取色放大镜，并留在当前屏幕内。 |
| 给截图和演示设置不同的初始颜色，只为截图开启颜色跟随 | 截图换色会更新下次主色，演示保留自己的颜色。 |
| 长截图第一帧放置行号，立刻滚动，再试偏移 | 起始行仍在。偏移时只移动选框，普通模式滚动页面。 |
| 贴图后移动再关闭、恢复，最后销毁 | 恢复到上次位置。销毁后无法再恢复，原始文件还在。 |
| 剪切板每页设 10，浏览三页再搜索 | 查找全量内容，清空搜索回原处。 |
| 在演示中按 Ctrl+C、Ctrl+V，再单独双击 Ctrl | 复制粘贴不切换放大镜，双击切换一次。 |
| 软件录制选择 2 线程，拖动工具栏到上下边缘 | 软件编码采用线程限制，工具栏遵循演示贴边设置。 |
| 框选多栏文本并译为英文，翻译中另建会话 | 检查阅读顺序、长行和字号。旧任务不会写入新会话。 |

### Windows 启动

程序清单声明了 Windows 公共控件 6.0。[快捷翻译浮窗](../src/desktop/studio/floating.rs)改用窗口属性记录历史侧栏宽度，已去掉对 [GetWindowSubclass](https://learn.microsoft.com/en-us/windows/win32/api/commctrl/nf-commctrl-getwindowsubclass) 的静态依赖。需在 Windows 10、11 上分别验证冷启动、历史侧栏收放、关闭并重开。

### 绘制与擦除

[输入采样](../src/desktop/board/motion.rs)在按住鼠标绘图时读取两帧间的坐标。只在同一次拖动中匹配到前一坐标和时间戳时补点。[绘制预览](../src/desktop/board/preview.rs)单独刷新当前笔画，长距离普通笔和荧光笔按区域绘制。[橡皮擦](../src/desktop/board/erase.rs)检查两个位置之间划过的标注。松开后下次按下会重新开始。

[按工具查操作](windows-toolbar-comparison.md) · [桌面工具说明](desktop-tools.md)


## 截图与标注

| 窗口或控件 | 上游源文件 | Xoop 源文件 | 操作和本轮核对点 | 差异或待实测项 |
| --- | --- | --- | --- | --- |
| 截屏遮罩和选区 | `Win/WinCap.cpp`、`Win/CutMask.cpp`、`Win/ScreenCapture.cpp` | [board/selection](../src/desktop/board/selection.rs)、[studio/selection](../src/desktop/studio/selection.rs) | 窗口内元素、拖动、八方向缩放、阴影、放大选点。白板和投影颜色沿用系统选色框。 | 按 Xoop 的要求从首次框选就显示箭头。复杂控件的识别范围要逐应用比较。 |
| 主工具栏和提示 | `Tool/ToolCap.cpp`、`Tool/ToolbarWindow.cpp`、`Tool/ToolbarChrome.cpp` | [board/toolbar](../src/desktop/board/toolbar.rs)、[board/dock](../src/desktop/board/dock.rs)、[board/toolbar/host](../src/desktop/board/toolbar/host.rs) | 截图、长截图、演示和录屏共用独立的无激活工具窗。按画布的物理坐标定位，主栏和子面板共享命中布局，拖动、按键和输入法由原画布接收。 | 子面板与主栏共用一个浮窗。创建、定位或排除捕获失败时在画布内绘制。混合 DPI、裁边和阴影待实测。 |
| 工具栏配置 | `Tool/ToolbarStore.cpp`、`Tool/ToolInitialDefs.h` | [toolbar_style](../src/desktop/toolbar_style.rs)、[board/initial](../src/desktop/board/initial.rs) | 截图、录屏和贴图分别记忆布局。按工具读取初始属性。 | 保留 Xoop 设置页与录屏栏可调高度。 |
| 二级属性和嵌套菜单 | `Tool/ToolSub.cpp`、`Tool/ToolNestedPanel.cpp`、`Tool/PropSlider.cpp` | [board/toolbar](../src/desktop/board/toolbar.rs)、[board/watermark](../src/desktop/board/watermark.rs)、[board/mosaic](../src/desktop/board/mosaic.rs)、[board/toolbar/group](../src/desktop/board/toolbar/group.rs) | 多选标注可批量调整相同的颜色及宽度。值不同或不适用时置灰，拖动一次可整组撤销。形状、水印和文字属性使用各自的面板。 | 混合字体属性、不同工具组合和窄屏折行待核对。 |
| 色板和吸管 | `Tool/ToolPicker.cpp`、`Tool/ToolColorPanel.cpp` | [board/palette](../src/desktop/board/palette.rs)、[board/palette/paint](../src/desktop/board/palette/paint.rs) | 六色快选、饱和度和亮度、色相、十六进制、透明度、取色放大镜。标注与拼图复用色板绘制。 | 跨显示器取色、HDR 和缩放比例需实测。 |
| 文字工具和字体列表 | `Tool/ToolFontPanel.cpp`、`Tool/SystemFonts.cpp` | [board/typography](../src/desktop/board/typography.rs)、[board/typography/editor](../src/desktop/board/typography/editor.rs)、[board/typography/panel](../src/desktop/board/typography/panel.rs) | 字体别名和中文首字母查找、键盘翻页、拖动滚动条、字号编辑、插入光标和文本选择。 | 本机字体覆盖、输入法候选框、字形和行距有待实测。 |
| 截图历史 | `Win/WinCapTrail.cpp` | [studio/recent](../src/desktop/studio/recent.rs)、[board](../src/desktop/board.rs)、[history/panel/popups](../src/desktop/history/panel/popups.rs) | 悬停预览独立显示。英文逗号和句号在选区历史中切页，保留各页本次修改。输入文字、取色和扫码时禁止切页。 | 仅保存确认过的裁剪图。旧截图已合并的标注无法拆分，历史不保存周边桌面。 |
| 保存、退出与提示 | `Win/WinCap.cpp`、`Win/CaptureEsc.cpp` | [studio/picture](../src/desktop/studio/picture.rs)、[board](../src/desktop/board.rs) | 图片直接进入 Windows 另存为。取消保存或写入失败保留画布，检查有标注时退出确认。 | 文件选择和焦点返回需实机验证。 |
| 热键提示 | `Win/HotkeyToast.cpp` | [studio/toast](../src/desktop/studio/toast.rs) | 主屏工作区右下角显示红叉或绿勾。切换时刷新 1.8 秒计时，鼠标可穿过浮窗。 | 其他程序全屏时只请求 Windows 默认通知，是否有声音取决于系统方案。 |

## 识别、扫码与翻译

| 窗口或控件 | 上游源文件 | Xoop 源文件 | 操作和本轮核对点 | 差异或待实测项 |
| --- | --- | --- | --- | --- |
| 二维码与条形码 | `Tool/ToolQrcode.cpp` | [board/scan](../src/desktop/board/scan.rs)、[board/scan/popup](../src/desktop/board/scan/popup.rs)、[board/scan/card](../src/desktop/board/scan/card.rs) | 识别标记、附属结果窗、上下避让、文本选取、复制和打开链接。 | 保留手动扫码和前一级翻译入口。多码、超长内容、不同缩放率需实测。 |
| 文字识别与选区翻译 | `Tool/ToolOcr.cpp`、`Win/WinCap.cpp` | [studio/reader](../src/desktop/studio/reader.rs)、[studio/reader/lines](../src/desktop/studio/reader/lines.rs)、[studio/reader/overlay](../src/desktop/studio/reader/overlay.rs) | 独立透明结果层跟随选区，给工具栏、扫码标记和语言列表留出点击区域。支持扫描动画、横排、斜排和竖排选字、拖框、复制和滚动译文。[文字框](../src/desktop/capture/ocr_geometry.rs)与[倾斜排版](../src/desktop/studio/reader/lines/tilted.rs)共用原图坐标。[原位识别](../src/desktop/studio/reader/lines/metrics.rs)按正文墨迹中位数、标题和表格分别计算字高，用 CPUI 字形轮廓对齐原图。[原位译文](../src/desktop/studio/reader/lines/placement.rs)先测整段，再按原图行框分配，放不下才整段折行。原字体和字重只能估计，CPUI 与 DirectWrite 的字形度量、行高及像素取整仍需在 Windows 比对。开启「以图片复制译文」后，复制或贴图取当前可见的译文，保存取原选区。 | [轻量和标准模型](../src/desktop/capture/tiny/models.rs)只在主动使用时按需下载。补充[竖排坐标还原](../src/desktop/capture/orientation.rs)、墨迹字号取样、行框合并、列表圆点恢复、原位覆盖和[文本重排](../src/desktop/studio/reader/lines/reflow.rs)。Windows OCR 只报告整图旋转角度，混排精度、日文假名及超长图仍需实测。 |
| 对比原图 | `Tool/ToolOcrCompare.cpp` | [studio/reader/compare](../src/desktop/studio/reader/compare.rs)、[studio/reader/overlay](../src/desktop/studio/reader/overlay.rs) | 按选区所在显示器计算工作区和物理坐标，浮窗归属截图窗口，保留主窗口键盘焦点。 | 需实测跨屏拖动、右键关闭、负坐标和从对比窗返回选区。 |
| 目标语言列表 | `Win/WinQuickTranslate.cpp`、`Win/WinCap.cpp` | [studio/translate/target](../src/desktop/studio/translate/target.rs)、[studio/translate/language](../src/desktop/studio/translate/language.rs) | 点击截图工具栏的翻译按钮或按 F 开始翻译，译文出现后悬停在「翻译」按钮上，点击按钮正上方或正下方的[目标语言框](../src/desktop/board/toolbar/translation.rs)搜索或切换语言。语言框优先避开选区，全屏时保持按钮对齐。原位翻译期间切换目标语言会从识别原文重新翻译。独立翻译、贴图和选区共用语言偏好。 | [快捷翻译语言菜单](../src/desktop/studio/translate/picker.rs)按语言名称调整宽度，最多六行。选区和快捷翻译可按原文名、语言代码、中文名和拼音搜索。需核对输入法和小屏边界。 |
| 快捷翻译与历史 | `Win/WinQuickTranslate.cpp`、`Win/WinSettingQuickTranslate.cpp` | [studio/translate](../src/desktop/studio/translate.rs)、[studio/floating](../src/desktop/studio/floating.rs)、[studio/translate/history_card](../src/desktop/studio/translate/history_card.rs)、[studio/translate/messages](../src/desktop/studio/translate/messages.rs) | 主卡默认 360 × 520。历史卡宽 180，间距 10，跟随主卡左右展开，记忆尺寸排除历史卡。分会话维护消息，支持切换、删除和草稿隔离，关闭时核对原前台窗口。 | 默认只在内存中保留。可单独开启[加密保存](../src/desktop/studio/translate/sessions.rs)，会话与临时草稿分开，需实测重启恢复、清空与帐户切换。账号设置和查词卡在同一浮窗内。 |
| 在线翻译 | `Translate/TranslateService.cpp` | [服务调度](../src/desktop/studio/translate/services.rs)、[在线请求](../src/desktop/studio/translate/online.rs)、[接口适配](../src/desktop/studio/translate/online/providers.rs) | 有道、百度、Index、微软、谷歌、本地翻译。微软支持三档语气。服务间独立排队，缺失行保留原文。 | 为避免在升级时外发选区，默认离线。显式选择「在线自动选择」才会跨服务重试。使用公开接口和用户提供的凭据，服务返回内容、限额及延迟无法保证相同。 |
| 译文查词 | `Translate/DictLookup.cpp` | [释义卡](../src/desktop/studio/translate/dictionary.rs)、[本机凭据](../src/desktop/studio/translate/credentials.rs) | 点击英文单词显示英美音标、标签、释义、词形和例句，再点收起。改选或关闭后丢弃旧请求。 | 仅「有道查词」开启并点击后发送单词。词典接口未开通时尝试普通翻译释义。 |

## 长截图、录屏和演示

| 窗口或控件 | 上游源文件 | Xoop 源文件 | 操作和本轮核对点 | 差异或待实测项 |
| --- | --- | --- | --- | --- |
| 长截图主栏与编辑栏 | `Tool/ToolLong.cpp`、`Win/CapLong.cpp` | [board/scroll](../src/desktop/board/scroll.rs)、[board/toolbar](../src/desktop/board/toolbar.rs)、[studio/long](../src/desktop/studio/long.rs)、[board/toolbar/host](../src/desktop/board/toolbar/host.rs) | 主栏固定高 42，拖柄区域宽 35。核对滚动、暂停、预览选边、裁剪、编辑、贴图、保存和完成。 | 滚动投递与拼接有保护阈值。真实网页、长列表的滚动流畅度未实测。 |
| 录屏控制栏 | `Tool/ToolVideo.cpp`、`Win/CapVideo.cpp` | [board/media/video](../src/desktop/board/media/video.rs)、[board/media/panel](../src/desktop/board/media/panel.rs)、[board/media/frame](../src/desktop/board/media/frame.rs)、[board/toolbar/host](../src/desktop/board/toolbar/host.rs) | 核对 42 高默认控制条、22 图标和 56 宽计时区。开始、暂停和继续按状态显示，穿透和录制热键随选区启停。 | 启动和切换模式时检查工具栏捕获排除。编码、音画同步、暂停恢复和隐藏工具栏待实测。 |
| 记录操作按键 | `Win/WinCap.cpp:7778–7920` | [presenter](../src/desktop/presenter.rs)、[board/media/record](../src/desktop/board/media/record.rs) | 默认「无」，可选视窗左侧或右侧。录制且鼠标穿透时最多显示三条，700 毫秒内重复操作合并，静默 1.5 秒清空。暂停、停止或退出穿透时收起。提示图直接合成到录制帧。 | 仅显示常用快捷组合、控制键和鼠标操作。普通文本不显示。短按、连按和实际录制帧待核对。 |
| 演示工具栏和白板 | `Win/WinCap.cpp`、`Tool/ToolCap.cpp` | [board/dock](../src/desktop/board/dock.rs)、[board/media/toolbar](../src/desktop/board/media/toolbar.rs)、[board/background](../src/desktop/board/background.rs)、[board/toolbar/host](../src/desktop/board/toolbar/host.rs) | 检查工作区锚点、拖动、隐藏、穿透和白板选色。录屏选区接入演示高亮、点击效果和局部放大，按裁剪原点定位。 | 高刷新率下的拖动表现、画面和光标同步需实测。 |

## 贴图、剪贴板和图像编辑

| 窗口或控件 | 上游源文件 | Xoop 源文件 | 操作和本轮核对点 | 差异或待实测项 |
| --- | --- | --- | --- | --- |
| 贴图工具栏 | `Win/WinPin.cpp`、`Win/ClipPin.cpp` | [studio/pins](../src/desktop/studio/pins.rs)、[studio/pins/tools](../src/desktop/studio/pins/tools.rs) | 贴图编辑使用所属窗口，核对旋转、缩放、锁定、编辑、复制、另存和动画状态。 | 混合 DPI、开关穿透和多贴图焦点需实测。 |
| 贴图右键与子菜单 | `Win/PinMenu.cpp` | [studio/pins/menu](../src/desktop/studio/pins/menu.rs) | 改为两层 CPUI 无边框浮窗。基准宽 168，行高 28，分隔区 11。核对顺序、圆角、颜色、勾选、键盘导航和子菜单避让。 | 长译文可扩大菜单。需实测边缘翻转、离开收起和连续跨层悬停。 |
| 贴图文字识别 | `Tool/ToolOcr.cpp`、`Win/WinPin.cpp` | [studio/pins/ocr](../src/desktop/studio/pins/ocr.rs)、[studio/pins](../src/desktop/studio/pins.rs) | 独立透明识别层随贴图移动、显示、隐藏及缩放。左上角显示状态，复制提示保留 1.5 秒，缩放时延后 200 毫秒重排。 | 需实测多贴图切换、缩放旋转后框选及关闭时的焦点。 |
| 剪贴板与标签 | `Win/WinClipboard.cpp`、`Win/ClipTagWindow.cpp` | [history/panel](../src/desktop/history/panel.rs)、[studio/floating](../src/desktop/studio/floating.rs)、[history/panel/popups](../src/desktop/history/panel/popups.rs)、[history/panel/tags](../src/desktop/history/panel/tags.rs)、[history/panel/categories](../src/desktop/history/panel/categories.rs) | Alt+V 使用 Xoop 名称和当前图标，卡片随宽度分列，标题和搜索区见[布局](../src/desktop/history/panel/chrome.rs)。标签和预览使用附属窗口。[分类管理](../src/desktop/history/panel/categories/manage.rs)支持拖动排序、隐藏与恢复、双击重命名及图标选择。 | [本机保存](../src/desktop/history/store/archive.rs)开启时一并保存空分类。新格式可读取旧档，旧程序不识别新增的分类段。需实测输入法、切换焦点、边缘翻转和预览原像素。 |
| 图文预览与输出 | `Win/WinClipboard.cpp` | [history/rich](../src/desktop/history/rich.rs)、[history/panel/preview](../src/desktop/history/panel/preview.rs)、[history/panel/output](../src/desktop/history/panel/output.rs) | 按顺序预览图文，悬停查看单段文字或单张图片。复制、合并输出和历史存储保留受支持的混合内容。 | 支持 CF_HTML 内嵌位图和同次复制的图片。不加载远程和本地文件引用。与上游实现（`Setting.cpp:1378–1408`）一样，纯 RTF 不解析嵌入图片。 |
| 拼图、合并和标注 | `Win/WinImageEdit.cpp`、`Win/ImageEditCollage.cpp`、`Win/ImageEditMerge.cpp`、`Win/ImageEditAnnot.cpp` | [studio/collage/editor](../src/desktop/studio/collage/editor.rs)、[studio/collage/document](../src/desktop/studio/collage/document.rs)、[board/collage](../src/desktop/board/collage.rs)、[board/toolbar/collage](../src/desktop/board/toolbar/collage.rs)、[studio/collage/artboard](../src/desktop/studio/collage/artboard.rs) | 15 个底栏工具与右侧属性区内嵌在编辑器中。标注、滤镜、水印和包浆使用截图绘制代码。全尺寸合成 PNG，预览缩放不改输出。按画板位置调整标注及撤销记录。合并文档走单独的页序和导出流程。 | 撤销优先处理活动工具或选中的标注，否则先撤销布局。需实测中文组合输入、混合选择、连续更改尺寸后的像素对齐和大图导出耗时。 |
| 拼图分割和图层 | `Win/ImageEditCollage.cpp` | [studio/collage/editor/dividers](../src/desktop/studio/collage/editor/dividers.rs)、[studio/collage/partition](../src/desktop/studio/collage/partition.rs)、[studio/collage/editor/dividers/photo](../src/desktop/studio/collage/editor/dividers/photo.rs) | 多条分割线、端点、局部换图、八方向缩放、Shift 多选和混合框选。Ctrl+C/V 或 Alt 拖动会拆分复制的组，保留各块裁剪。支持粘贴系统图片。锁定后自动重排并提示插入位置。双击普通图片或分割块后可平移、缩放、旋转和拉伸。 | 多格模板按组选择。最多导入 16 页，分割复制后最多 256 个图片容器。密集分割、锁定布局与跨图层操作需实测。 |
| 拼图锚点和键盘 | `Win/ImageEditAnnot.cpp`、`Win/WinImageEdit.cpp:846–998` | [锚点](../src/desktop/board/collage/anchor.rs)、[按键](../src/desktop/studio/collage/editor/dividers/anchor.rs)、[粘贴](../src/desktop/studio/collage/clipboard.rs) | 点左上角的锚点按钮或轻按 Ctrl，框选、拖动箭头、尺寸标注及自定义形状上的锚点。Tab 循环工具，Ctrl+X 仅清标注。 | 需核对输入焦点、拖到画布外松键与混合选择后的操作。 |
| 拼图形状与属性 | `Tool/ToolSub.cpp:1052`、`Shape/ShapeCustom.cpp`、`Win/AnnotHost.cpp:2653–2693` | [属性面板](../src/desktop/board/toolbar/collage.rs)、[落点和撤销](../src/desktop/board/trace.rs)、[曲线](../src/desktop/board/geometry/custom.rs) | 两行各四个属性按钮。自定义形状逐点落笔，Shift 绘制直线段。三点后可吸附起点闭合，右键保留开口。Delete 删除锚点，Ctrl+Z 逐步撤销。绘制中双击锚点断开切线联动，结束后双击切换相邻线段。 | 曲线用原图坐标计算，预览与导出共用路径。插值、缩放时线宽、选中手柄和输入框焦点需实测。 |
| 拼图背景色 | `Win/ImageEditColorPopup.cpp` | [board/palette/embedded](../src/desktop/board/palette/embedded.rs)、[studio/collage/editor](../src/desktop/studio/collage/editor.rs) | 200 × 292 的内嵌色板，距画布右缘 12。纵向跟随背景色行中心，窗口边缘保留 14。支持预设色、HEX、吸管、放大镜和 0% 到 100% 透明度。 | 窄窗口按可用空间缩小。跨屏取色和输入焦点待实测。 |
| 晾衣架 | [晾衣架 0.1.16](https://api.github.com/repositories/1434826053/commits/a7fee54f0e554d5a15560f68058e2bc5420b291a) | [rack](../src/desktop/rack.rs) | Rust 和 CPUI 统一处理[窗口](../src/desktop/rack/surface.rs)、[主题](../src/desktop/rack/art.rs)、[卡片读写](../src/desktop/rack/cards.rs)、[鼠标和菜单](../src/desktop/rack/surface/commands.rs)。四套[主题素材及授权](../assets/windows/rack/README.md)随程序提供。 | [卡片动画](../src/desktop/rack/surface/motion.rs)在删除时预留下落区域，按物理像素合并旋转和缩放，550 毫秒后完成下落。高刷新率表现和[资源预览](../src/desktop/rack/surface/assets.rs)需实测。动图预览限制为 600 帧、64 MiB 解码像素，超出时回退到静态预览。 |
| 信封、置物篮与文件拖放 | `src/ClipboardBubble.cpp`、`src/DragDrop.cpp` | [浮窗内容](../src/desktop/history/panel/envelope.rs)、[定位](../src/desktop/studio/floating.rs)、[文件拖放](../src/desktop/rack/surface/dropfiles.rs) | 浮窗位于各自图标下方，最大 380 × 550，包含顶部箭头，按当前屏幕工作区调整。信封展示剪贴板内容和截图，置物篮仅展示截图历史。[标签编辑](../src/desktop/history/panel/envelope/labels.rs)留在气泡内。关闭晾衣架时一起收起。卡片贴图成功后才从绳上取下。 | 检查浮窗开关与独立快捷键互不影响。目标程序若在鼠标松开前先读取文件列表，将沿用系统拖放行为。检查资源管理器、桌面、原目录、同名文件和多文件组合。 |

## 优先复查的操作

1. 在副屏按 F1 框选，拖动主栏到四个屏幕边缘。打开字体列表并用中文输入法定位字体，拖动滚动条，输入字号后换色，再退出。
2. 打开截图历史，确认一张截图。再次框选，添加标注后按英文逗号，再按句号，检查选区、标注和撤销记录是否恢复。
3. 框选同时含多行文字和二维码的区域。分别试扫码结果、识别选字、对比原图、滚动长译文和 Esc。检查关闭浮窗后键盘焦点仍留在选区。
4. 用 Alt+C 打开翻译，分别在屏幕左右边缘展开历史，缩放主窗后关闭重开。测试固定、切换焦点、缺少本地模型及复制失败状态。
5. 贴图后在工作区边界打开右键菜单，用鼠标和键盘切换子菜单。进入编辑，连续缩放后识别并选字，检查提示条的消失时间。
6. 在录屏选区内移动鼠标并缩放，切换穿透、暂停、继续、完成。回看成片，核对高亮、点击和放大位置，退出后再试全局快捷键。
7. 拼图时把背景透明度调到零，输入 HEX 后取屏幕颜色，切回标注，确认两个工具的透明度下限互不影响。
8. 在录制设置中切换「记录操作按键」的三个选项。在穿透状态连按 Ctrl+C、方向键和滚轮，再输入普通文字。分别暂停、恢复、关闭穿透并检查视频中有无重复提示或残影。
9. 在拼图中做两次斜切，替换单个区域，锁定后拖动插入。用中文输入一段文字并画箭头，移动最左侧图片、改变输出尺寸，依次撤销并导出透明 PNG 检查标注。
10. 在剪切板中编辑中文标签、更换图标、排序、取消删除，在屏幕四角打开混合图文预览。关掉主窗后检查所有子窗是否消失，且键盘焦点回到原应用。
11. 轻按 Ctrl 切换锚点，框选两个箭头锚点并拖动。复制分割组后连续粘贴两次，核对每次偏移 24 像素。在文字和右侧参数框内使用 Ctrl+V，确认不会向拼图添加图片。
12. 在拼图右侧选自定义形状，按住 Shift 加入直线段。拖动、删除、撤销锚点，在点回起点和右键结束两种情况下分别检查填充、描边和 PNG。再切回菱形、星形和矩形，确认普通截图界面无拼图专用按键。
13. 清空快捷翻译历史后关闭并重开。分别在「加密保存翻译历史」开关两种状态下重启。确认未发送的草稿不会恢复，剪切板保存策略不会跟着改变。

14. 点击 Alt+C 浮窗的设置按钮，在没有凭据、密钥错误、断网、服务限流四种情况下分别操作。切换翻译服务和微软语气，确认未发送的草稿不会随选择自动提交。提交后开启保存，确认临时请求不会进入已保存历史。
15. 开启有道查词，依次点两个词再快速关闭。检查迟到的结果不会覆写新词或出现在另一组会话中。
16. 在无标准模型的用户目录下先触发自动贴图，再主动识别。检查模型只在后者下载，网络中断后可重试。对比横竖混排、两列列表、日文与低分辨率文字的选字、复制和回填。
17. 在不同缩放的两台显示器上切换四套晾衣架主题，分别开关剪贴板历史和截图历史。达到贴图上限后点夹子，原卡片应继续保留。
    - 依次点击信封、置物篮。检查浮窗分别出现在对应图标下方，同一时刻只显示一个，再点同一图标收起。鼠标移入浮窗时晾衣架保持展开，收起晾衣架时浮窗、关联预览和标签窗口同时关闭。通过 Alt+V 和「开关历史记录」快捷键打开独立窗口，确认尺寸和关闭行为各自保留。
    - 同时关闭「截图历史」和「隐藏置物篮」。空架子上应显示数字为 0 的篮子，点击后浮窗应提示开启位置。只开启截图历史，关闭「截图自动上绳」，确认截图后检查数字增加。手动上绳或录屏不应增加篮子计数。隐藏再显示篮子，历史应保留。在置物篮内操作测试截图，检查搜索、编辑、贴图和移除，核对独立历史窗口是否同步。
    - 选择「跟随鼠标」，在主屏左侧或上方放置不同 DPI 的副屏。空架和有卡片时都测试悬停、快捷键、常驻和设置预览。检查目标屏顶边可以展开、原屏不会误触、拖动期间不换屏、松开后恢复跟随。改为固定屏后不再跟随。切换窄屏再返回，核对已有卡片和图片文件都保留。
    - 用曾选择旧版晾衣架的配置升级，检查四张主题预览、五个选项和下方四个开关。主题、显示位置、卡片和快捷键应保留。收起约 5 秒后再展开，确认卡片及主题正常重绘。
18. 在 100%、125%、150% 和 200% 缩放下快速写字、画很大的 8 字、用半透明荧光笔多次交叉。检查笔迹转角、分块边界及松开前后的颜色。跨屏时也在主屏左侧或上方的副屏试一次。
19. 连续画三条分开的细线，一次快速扫过其中两条。松开，移到第三条的另一边再按下，第三条应保留。用 Ctrl+Y 逐个恢复，确认顺序正确。
