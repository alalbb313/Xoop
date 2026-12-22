# Xoop 构建和验证记录

## CPUI 客户端

[提交 `5da1c12`](https://github.com/alalbb313/Xoop/commit/5da1c1296198d51901524ceb2d9e830249715bbe) 的 [GitHub Actions 构建](https://github.com/alalbb313/Xoop/actions/runs/51137817281) 已通过。该提交沿用 0.0.7 版本号，构建包可在工作流的 Artifacts 区域下载。正式发布记录请查看 [Releases](https://github.com/alalbb313/Xoop/releases)。

| 平台 | 已验证的内容 |
| --- | --- |
| macOS Apple Silicon | 本机从干净的源码副本运行 210 项单元测试和 4 项命令行测试，Clippy 通过。云端交叉编译应用和测试程序，检查签名、架构和版本。 |
| macOS Intel | 在 Intel 运行器上执行测试和打包。本机通过 Rosetta 复查了 210 项单元测试和 4 项命令行测试。 |
| Windows x64 | 在 Windows 运行器上执行测试和打包，包含托盘菜单的勾选栏与命令编号测试。另检查单文件程序使用 GUI 子系统。 |
| Linux x86_64 | 在 Ubuntu 运行器上执行测试和打包，产出单文件程序及包含桌面入口和图标的压缩包。 |

## 窗口和菜单

- macOS 独立测试副本中，触发键能呼出轮盘，设置主窗口可移至左半屏或右半屏，Esc 可取消。展开和收起预览后都能拖动标题栏，关闭后可从程序坞或菜单栏重开。
- 菜单栏图标的菜单保留设置和退出快捷键。本机测得简中、英文、德文和阿拉伯文菜单宽度分别为 130、188、207 和 173 点，实际宽度由系统字体及本地化内容决定。
- CPUI 离屏测试覆盖 11 个页面的深浅主题、侧栏点击、滚动、语言菜单和弹窗。语言列表按最长选项定宽，支持键盘翻页和确认。

## 复查方法

在项目根目录执行以下命令，详见[构建指南](guide.md)。最后一条命令会在项目内的 `.local/cpui/` 生成离屏截图。

```sh
. ./.local-env
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
XOOP_TEST_SCREENSHOTS=1 cargo test --locked --release settings_pages_respond_to_sidebar
```

macOS 的窗口和合成输入测试见[测试助手](../scripts/macos-probe/README.md)。Windows 上的模糊合成与缩放、Linux X11 桌面交互，以及实体触控板、多屏和高刷新率表现仍需在对应设备上验证。
