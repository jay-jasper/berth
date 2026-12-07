# P0a spike 报告

状态：草稿。G1 一节由计划 2 Task 8 定稿；其余小节由计划 4 补齐。状态只用「已确认」「不支持」「待 P0b」，尚未检查的项写「待人工检查」（规格 2.8）。

## G1：三平台嵌入

依据：计划 2（[docs/superpowers/plans/2026-12-07-p0a-plan2-embedding-spike.md](superpowers/plans/2026-12-07-p0a-plan2-embedding-spike.md)）；nsh v0.8.1（git rev `d2a7621`）；CI 运行 [47755653853](https://github.com/jay-jasper/berth/actions/runs/47755653853)。

### 已由自动化确认

| 项 | macOS | Windows | Linux |
|---|---|---|---|
| nsh 纯 Rust 应用 + 自研画布原生组件编译、运行 | 已确认（本机 + CI macos-15） | 已确认（CI windows-2025） | 已确认（CI ubuntu-24.04，Xvfb） |
| 两栏画布都至少上屏一帧（`--smoke`） | 已确认 | 已确认 | 已确认 |
| CI 拿到的 GPU 适配器 | Metal，Apple Paravirtual device（硬件；规格 2.9「托管 runner 能否跑 Metal」→ 能） | DX12 WARP（Microsoft Basic Render Driver，软件） | GL llvmpipe（软件） |
| 离屏渲染 + 回读像素正确（`berth-render` 测试） | 已确认 | 已确认 | 已确认 |
| 依赖图不含 `deny.toml` 禁止的 crate | 已确认（`cargo deny check bans` + `cargo tree --target all`） | 同左 | 同左 |

spike 过程中的发现（已写进 docs/06 第 2.1 节）：根组件必须用 `window().id("main")` 声明主窗口，否则 nsh 的宿主窗口永不显示；原生组件在窗口显示之前就布局完毕，首帧被报成 `Occluded`，画布要自己补画；wgpu 29 在 Windows 上用窗口句柄建 surface 时必须给出 `WindowsDisplayHandle`。

### 待人工检查（计划 2 Task 4 Step 7、Task 8）

| 项 | macOS（真机） | Windows（虚拟机，x64 构建） | Linux（虚拟机，GNOME Wayland / X11） |
|---|---|---|---|
| 拖动窗口与分隔条不拉伸、不闪黑（docs/06 第 9 节第 1、2 题） | 待人工检查 | 待人工检查 | 待人工检查 |
| 点击切换焦点；点击侧栏后焦点去向 | 待人工检查 | 待人工检查 | 待人工检查 |
| 按键送到画布（Esc、Tab、方向键、Ctrl+C、Option/Alt+字母） | 待人工检查 | 待人工检查 | 待人工检查 |
| 外壳快捷键（交换两栏、切换焦点）经第一道分发生效 | 待人工检查 | 待人工检查 | 待人工检查 |
| 交换两栏后画布保留状态、不黑屏 | 待人工检查 | 待人工检查 | 待人工检查 |
| 缩放（Retina ↔ 1x 外接屏 / 分数缩放 125%） | 待人工检查 | 待人工检查 | 待人工检查 |
| 最小化、遮挡、切换桌面后恢复 | 待人工检查 | 待人工检查 | 待人工检查 |
| Alt+Tab 切回后焦点（源码推断：回到 nsh 主窗口） | — | 待人工检查 | — |
| 回读耗时（`berth: readback … avg … max`） | — | — | 待 P0b（虚拟机数据只作参考） |
| 副窗口挂组件（docs/06 第 9 节第 8 题） | 未验证，S1b | 未验证，S1b | 未验证，S1b |
| airspace：nsh 弹层与子 HWND（第 3 题） | — | 未验证，S1b（P0a 没有弹层） | — |

### G1 决策

待 Task 8 的人工检查完成后填写：每个平台「嵌入能否工作」的结论；需要改 nsh 才能做到的项记为 fork 补丁或上游 PR，并按 docs/06 第 4.1 节判断是否启动该平台的退路。
