# P0a 计划 2：三平台嵌入 spike Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 macOS（真机）、Windows（虚拟机，x64 构建）、Linux（虚拟机）上把纯色 wgpu 画面嵌进 nsh 窗口（侧栏占位 + 两栏可拖动分屏），焦点、resize、键盘路由到画布都能工作，并交付 `ShellHost` / `CanvasHost` / `FrameSink` 接口草案，产出 G1「嵌入能否工作」的逐平台结论。

**Architecture:** berth-app 是一个纯 Rust 的 nsh 应用（不带 QuickJS），用 `cargo run` 启动。nsh 负责窗口、侧栏与分屏布局；每个终端位置是一个 nsh 原生组件 `term.surface`，它只是一个**容器**，真正的画布（macOS 自研 NSView + CAMetalLayer、Windows 子 HWND + DX12、Linux GtkWidget + 回读纹理）由应用创建、归 `NshShellHost` 的槽位注册表所有，按 `slot` 属性挂进容器。所以布局重建时画布（以及将来的 GPU 资源、输入法状态）不随 nsh 元素销毁。渲染只做清屏成纯色；按键先经外壳快捷键的第一道分发（`route_key`），没命中才交给画布的输入处理器。

**Tech Stack:** Rust 1.100.0（edition 2024）；nsh v0.8.1（git rev `d2a7621b2669779fa199b635d02fcfdb51129dae`，`default-features = false`）；wgpu 29（Metal / DX12 / Vulkan / GL）；objc2 0.6.5 与 objc2-app-kit / -quartz-core / -foundation 0.3.2；windows-sys 0.61 与 nsh 再导出的 windows 0.62；gtk4 0.11（`v4_14`）；pollster 0.4；futures-channel 0.3；thiserror 2.0.21；raw-window-handle 0.6（经 wgpu）。

**Spec:** [docs/superpowers/specs/2026-12-06-berth-plan-and-p0a-spike-design.md](../specs/2026-12-06-berth-plan-and-p0a-spike-design.md)（下称「规格」）第 2.1–2.9 节，重点是 2.4（接口）、2.5 的 M0 / M1 与 G1、2.5.1（本计划的范围）、2.8（失败处理）。设计依据：[docs/06](../../06-shell-nsh.md)（nsh 嵌入与 `ShellHost`）、[docs/05](../../05-renderer.md) 第 2、6 节（`FrameSink`、三平台 surface）。执行者需要同时读规格与本计划。

**依据的源码调研（2026-12-07）：** 对 nsh v0.8.1 三个平台后端逐项读过源码，并在 macOS 上做过两个原型：① 纯 Rust nsh 应用 + `h_resizable` 分屏 + 自研 NSView（`CAMetalLayer`）原生组件，窗口与布局正常出现，两栏的纯色画面经 wgpu（Metal）上屏（中间踩到的两个坑：根组件必须声明主窗口、窗口显示前的帧被报成 `Occluded` 需要补画，已写进 Task 1 与 Task 4）；② wgpu 29 离屏清屏 + 回读（宽 333 像素，行距按 256 字节对齐后为 1536，像素值正确）。本计划里标注「已在 macOS 原型验证」的代码片段来自这两个原型；Windows 与 Linux 的片段按源码调研写成，**未在该平台编译运行，以 CI 与虚拟机为准**。

**与其他计划的关系：** 计划 1 的 Task 1（workspace、CI）已完成。本计划与计划 1 的 Task 2–9 并行，互不依赖：本计划**不**使用 term-core、`berth-pty`，键盘事件用本计划自己的 `berth_shell::KeyInput`，到计划 4 再转换成 `term_core::keys::KeyEvent`。计划 3（渲染器与字体）在本计划的 `berth-render` 骨架上继续长。

## Global Constraints

- 工具链 `1.100.0`，edition 2024，workspace `resolver = "3"`；每个 crate `publish.workspace = true`、`[lints] workspace = true`（`deny.toml` 的 `allow-wildcard-paths` 依赖它）。
- 产品依赖图禁止第三方终端 / UI 库（ADR-0002、`deny.toml`）。nsh 的 `vte` 只经 `nsh-base` 的 `term` feature 引入，所以**所有 nsh crate 一律 `default-features = false`**，任何人都不得打开 `term`、`js`、`dev`、`shader` feature；Task 1 用 `cargo tree -i vte` 守住这一条。
- nsh 版本固定为 v0.8.1，git rev `d2a7621b2669779fa199b635d02fcfdb51129dae`，只在根 `Cargo.toml` 的 `[workspace.dependencies]` 写一次。升级 nsh 单独开分支并重跑本计划的全部冒烟与人工检查（docs/06 第 4 节）。
- wgpu 与 nsh 同为 29（nsh 关掉 `shader` 后不链接 wgpu，Berth 自己依赖 `wgpu = "29"`；将来打开 nsh 的 `shader` 时两边是同一版本）。
- 终端区域不用 nsh 的 Canvas、Shader、GPU view（docs/06 第 1 节）；画布是自研宿主视图。
- 线程：nsh 原生组件的工厂、`NativeComponent` 的全部方法、本计划所有 `CanvasHost` 方法都在 **UI 线程**上调用：macOS 与 Linux 是进程主线程，**Windows 是 nsh 自己起的 `nsh-ui` 线程**（`run_app` 把主线程挂起等待）。应用的根组件（`#[component]`）跑在 nsh 的 **engine 线程**。两边只通过本计划定义的通道交换数据。
- 外壳快捷键的修饰键（docs/06 第 6 节）：macOS 只用含 Cmd 的组合；Windows / Linux 只用 Ctrl+Shift+键。Esc、Tab、Shift+Tab、所有不含上述修饰的组合一律送终端。Windows 的 Alt+F4、F11、Ctrl+Q 与 Linux 的 Ctrl+Q、F11 不分配功能。
- 「未在 Windows / Linux 上运行，以 CI 与虚拟机为准」的步骤，Expected 是按源码与类型推断写的；结果不符时先看该步骤的排查说明，再改代码，不改测试意图。依赖库的函数签名以锁定版本的 docs.rs 为准。
- 虚拟机与 CI 上的性能、帧节奏一律标「待 P0b」（规格 2.8）。
- CI 只手动触发：`gh workflow run ci --ref <分支>`；合并前手动跑一次且三平台全绿。提交信息用 conventional commits。

## Review Focus

规格隐含、但各 Task 的自动化测试覆盖不到、最可能让使用者踩到的五类情形（从最可能起）。每一条都已在负责该代码的 Task 里加了测试或检查项：

1. **窗口被遮挡、最小化或不在当前桌面（Space）**：wgpu 取帧返回 `Occluded` / `Timeout`。预期：跳过这一帧、不 panic，窗口重新可见时自动补画。macOS 原型里已经遇到（从全屏 Space 里的终端启动时窗口开在别的 Space）。→ Task 2 `surface_status_maps_to_frame_result`，Task 4 / 5 / 6 的人工检查「遮挡后恢复」。
2. **画布尺寸为 0 或超过 GPU 上限**（分屏拖到最小、首次布局之前、超大外接屏）：预期跳过而不是以 0 尺寸 `configure`（wgpu 会以校验错误 panic），超限时钳到 `max_texture_dimension_2d`。→ Task 2 `surface_size_*` 测试。
3. **布局重建时画布被换到另一个容器**（交换两栏、关掉再打开某栏）：预期画布保留自己的状态与 surface，不黑屏、不泄漏、不 panic。→ Task 3 的 `SlotRegistry` 测试（新容器胜出、旧容器释放时解绑），Task 4 / 5 / 6 的人工检查「交换两栏」。
4. **虚拟机或 CI 上没有硬件 GPU**：预期回退到软件适配器（WARP、llvmpipe / lavapipe），找不到任何适配器时报出尝试过的后端，侧栏显示原因，进程不 panic。→ Task 2 `no_backends_reports_what_was_tried`，Task 7 的 CI 冒烟。
5. **输入法组合中、或 Windows 的 AltGr（系统把它报成 Ctrl+Alt）**：预期组合中的按键全部交给输入法；AltGr 产生的字符送终端，不被当成 Ctrl 快捷键。→ Task 3 `composing_routes_everything_to_ime`、`altgr_text_goes_to_terminal`。

---

## 文件结构

```text
Cargo.toml                              # 追加 members 无需改（crates/*）；追加 [workspace.dependencies]
.github/workflows/ci.yml                # Linux 系统包、Windows 栈大小、冒烟步骤（Task 1、7 整体替换）
docs/06-shell-nsh.md                    # 源码核对结论（Task 1）、G1 结论（Task 8）
docs/superpowers/specs/…design.md      # 2.4 nsh 依赖方式（Task 1）
docs/spike-report.md                    # 新建，G1 一节（Task 8）
crates/berth-render/
  Cargo.toml
  src/lib.rs                            # 导出
  src/gpu.rs                            # GpuOptions、GpuContext、GpuInfo、GpuError
  src/sink.rs                           # FrameSink trait、FrameTarget、FrameError、FrameTiming、RedrawCallback、surface_size
  src/surface.rs                        # SurfaceSink：基于 wgpu::Surface 的 FrameSink（macOS、Windows 用）
  src/readback.rs                       # Readback、CpuFrame、padded_stride（Linux 上屏与测试用）
  src/clear.rs                          # Rgba、encode_clear
  tests/readback.rs  tests/sink.rs
crates/berth-shell/
  Cargo.toml
  src/lib.rs                            # 导出
  src/types.rs                          # WindowSpec、WindowHandle、SlotId、PaneId、RectPx、AccessibleSnapshot、NativeView、各类 Spec 占位
  src/layout.rs                         # Axis、LayoutTree、Layout、LayoutError
  src/keys.rs                           # Mods、KeyCode、KeyInput、Chord、ShortcutStyle、ShortcutTable、ShortcutError、KeyRoute、route_key
  src/host.rs                           # ShellHost、CanvasHost、InputHandler trait
  src/registry.rs                       # SlotRegistry、SlotContainer（平台无关的挂载逻辑）
  src/nsh/mod.rs                        # NshShellHost、run()、根组件 BerthRoot、engine 通道
  src/nsh/macos.rs  src/nsh/windows.rs  src/nsh/linux.rs   # 各平台的 term.surface 容器组件与 post_ui
  tests/layout.rs  tests/keys.rs  tests/registry.rs
crates/berth-host-macos/
  Cargo.toml  src/lib.rs  src/keymap.rs（全平台编译）  src/view.rs（macOS）  tests/keymap.rs
crates/berth-host-windows/
  Cargo.toml  src/lib.rs  src/keymap.rs（全平台编译）  src/window.rs（Windows）  tests/keymap.rs
crates/berth-host-linux/
  Cargo.toml  src/lib.rs  src/keymap.rs（全平台编译）  src/widget.rs（Linux）  tests/keymap.rs
crates/berth-app/
  Cargo.toml  src/main.rs  src/spike.rs（两栏纯色 spike 的组装）  src/smoke.rs（--smoke 看门狗）
```

依赖方向：`berth-render` 只依赖 wgpu；`berth-shell` 依赖 `berth-render`（`FrameSink`）与 nsh；三个 `berth-host-*` 依赖 `berth-shell`、`berth-render`；`berth-app` 汇总。宿主 crate 在非本平台上只编译 `keymap` 模块（纯函数，可在任何平台测试）。

---

### Task 1: 固定 nsh、源码核对入档、nsh 空窗口与 CI 系统依赖

**Files:**
- Modify: `Cargo.toml`（追加 `[workspace.dependencies]`）
- Create: `crates/berth-app/Cargo.toml`、`crates/berth-app/src/main.rs`
- Modify: `.github/workflows/ci.yml`（整体替换）
- Modify: `docs/06-shell-nsh.md`（第 0 行状态、第 2、3 节核对结论）、规格 2.4「nsh 依赖」一段

**Interfaces:**
- Consumes: 计划 1 Task 1 的 workspace 与 `deny.toml`
- Produces:
  - 根 `Cargo.toml` 的 workspace 依赖：`nsh-core`、`nsh-platform-macos`、`nsh-platform-windows`、`nsh-platform-linux`（全部 git rev 固定、`default-features = false`）。其余依赖由第一个用到它的 Task 追加（没人用的 workspace 依赖会让 cargo 每次调用都打印 `unused workspace dependency` 警告，计划 1 Task 1 同此约定）
  - 可执行文件 `berth-app`：`cargo run -p berth-app` 打开标题为 `Berth spike` 的 nsh 窗口（1200×800 点），左侧 200 点宽的侧栏占位显示 `Berth`，右侧空白。Task 4 起被替换
- 与规格的差异：规格 2.4 写「固定 git rev 并 vendor」。P0a 改为 **git 依赖固定 rev**（`Cargo.lock` 锁定提交，等效于固定版本），原因：nsh 仓库 50 万行以上，vendor 进 Berth 仓库让每次升级的 diff 不可读；出现第一个需要的 fork 补丁时改为「fork 仓库 + 根 `Cargo.toml` 的 `[patch]`」，是否 vendor 在 S1 开始前决定。本 Task 同步修改规格 2.4 的这句话

- [ ] **Step 1: 追加 workspace 依赖**

根 `Cargo.toml` 追加：

```toml
[workspace.dependencies]
nsh-core = { git = "https://github.com/longbridge/nsh", rev = "d2a7621b2669779fa199b635d02fcfdb51129dae", default-features = false }
nsh-platform-macos = { git = "https://github.com/longbridge/nsh", rev = "d2a7621b2669779fa199b635d02fcfdb51129dae", default-features = false }
nsh-platform-windows = { git = "https://github.com/longbridge/nsh", rev = "d2a7621b2669779fa199b635d02fcfdb51129dae", default-features = false }
nsh-platform-linux = { git = "https://github.com/longbridge/nsh", rev = "d2a7621b2669779fa199b635d02fcfdb51129dae", default-features = false }
```

后续 Task 追加依赖时，若计划 1 的 Task 已经在 `[workspace.dependencies]` 里加过同名依赖（`thiserror`、`serde_json`、`windows-sys`），合并成一行：版本以计划 1 为准，features 取并集。

各 Task 追加的 workspace 依赖（照抄版本与 features）：

| Task | 追加 |
|---|---|
| 2 | `wgpu = { version = "29", default-features = false, features = ["std", "wgsl", "metal", "dx12", "vulkan", "gles"] }`、`pollster = "0.4"`、`thiserror = "2.0.21"`、`log = "0.4"` |
| 4 | `nsh-base = { git = "https://github.com/longbridge/nsh", rev = "d2a7621b2669779fa199b635d02fcfdb51129dae", default-features = false }`、`serde_json = "1"`、`futures-channel = "0.3"`、`env_logger = "0.11"`、`objc2 = "0.6.5"`、`objc2-foundation = { version = "0.3.2", default-features = false, features = ["std", "NSGeometry", "NSString", "NSNotification"] }`、`objc2-app-kit = { version = "0.3.2", default-features = false, features = ["std", "NSView", "NSResponder", "NSEvent", "NSWindow", "NSGraphics", "NSApplication"] }`、`objc2-quartz-core = { version = "0.3.2", default-features = false, features = ["std", "CALayer", "CAMetalLayer", "objc2-core-foundation"] }`、`dispatch2 = "0.3.1"` |
| 5 | `windows-sys = { version = "0.61", features = ["Win32_Foundation", "Win32_UI_WindowsAndMessaging", "Win32_UI_Input_KeyboardAndMouse", "Win32_UI_HiDpi", "Win32_Graphics_Gdi", "Win32_System_LibraryLoader"] }` |
| 6 | 无（GTK 用 `nsh_platform_linux::gtk4` 再导出的版本，与 nsh 保持一致） |

- [ ] **Step 2: 写 nsh 空窗口**

`crates/berth-app/Cargo.toml`：

```toml
[package]
name = "berth-app"
version = "0.0.0"
edition.workspace = true
rust-version.workspace = true
publish.workspace = true

[lints]
workspace = true

[dependencies]
nsh-core.workspace = true

[target.'cfg(target_os = "macos")'.dependencies]
nsh-platform-macos.workspace = true

[target.'cfg(target_os = "windows")'.dependencies]
nsh-platform-windows.workspace = true

[target.'cfg(target_os = "linux")'.dependencies]
nsh-platform-linux.workspace = true
```

`crates/berth-app/src/main.rs`（Task 4 整体替换）：根组件**必须**返回 `nsh_core::element::desktop::window().id("main").content(|| ..)`。nsh v0.8.1 的宿主窗口从不自己显示（`WindowLaunch::visible_at_launch()` 恒为 `false`，nsh-core `desktop/window.rs:767`），由应用声明的主窗口才会出现在屏幕上；不声明时窗口创建了但一直不可见，画布取帧全部是 `Occluded`（macOS 原型实测）。`content` 里是一个横向的 `view()`：左侧 `view().w(px(200.0)).bg(rgb(0xeeeeee)).child(text("Berth"))`，右侧 `view().flex_1()`。`main` 按平台 `use nsh_platform_{macos,windows,linux} as platform;`，调用 `platform::run_app(platform::AppSource::Rust(platform::Root::of::<App>()), platform::AppOptions { title: "Berth spike".into(), app_id: "dev.berth.spike".into(), size: (1200, 800), ..Default::default() })`。不要加 `windows_subsystem = "windows"`：spike 在 Windows 上也要从控制台看日志。Linux 的 `run_app` 返回 `glib::ExitCode`，用 `if code == glib::ExitCode::SUCCESS { ExitCode::SUCCESS } else { ExitCode::FAILURE }` 转成 `std::process::ExitCode`（`glib` 取自 `nsh_platform_linux::gtk4::glib`）；`main` 统一返回 `std::process::ExitCode`。非这三个平台用 `compile_error!`。

- [ ] **Step 3: 本机构建并确认依赖图干净**

Run: `cargo build -p berth-app && cargo tree -i vte; cargo tree -e normal --prefix none | sort -u | grep -ciE '^(vte|vtparse|alacritty_terminal|wezterm-term|termwiz|portable-pty|cosmic-text|gpui|libghostty-vt|ghostty-sys) '`
Expected: 构建成功；`cargo tree -i vte` 输出 `error: package ID specification `vte` did not match any packages`（vte 不在依赖图里）；最后的计数为 `0`。

- [ ] **Step 4: 核对 nsh 各 crate 的许可证（规格 2.4「vendor 时逐 crate 复核」）**

Run: `cargo metadata --format-version 1 | python3 -c "import json,sys; d=json.load(sys.stdin); [print(p['name'], p['license']) for p in d['packages'] if p['name'].startswith('nsh')]"`
Expected: 每个 `nsh-*` 包的 license 都是 `Apache-2.0`。有任何一个不是，停下来，把结果写进 docs/13 的 Q6，按 ADR-0003 的触发条件处理。

- [ ] **Step 5（人工）: macOS 上看到窗口**

Run: `cargo run -p berth-app`
Expected: 出现窗口，左侧灰色侧栏显示 `Berth`。窗口没出现时先查根组件是否用 `window().id("main")` 声明了主窗口（见 Step 2）。

- [ ] **Step 6: 源码核对结论入档**

按以下核对结果修改 docs/06（第 0 行状态写「2026-12-07 已对 v0.8.1（`d2a7621`）源码核对第 2、3 节」）。每条写成「已确认（源码，文件:行）」：

| 项 | 核对结果（v0.8.1） |
|---|---|
| 组件注册 | 用 `cargo run` 启动时 `#[native_components(<平台>)]` **不生效**（只有 nsh CLI 生成的宿主会调用）；必须用 `AppOptions.components` 或 `set_components(fn(&Components))`。`set_components` 的钩子在每个 `AppView` 创建时于 UI 线程调用 |
| `NativeComponent`（三平台） | 工厂 `Rc<dyn Fn(ComponentContext) -> Box<dyn NativeComponent>>`；没有尺寸回调、没有 destroy 钩子，资源在 `Drop` 里释放；属性在创建后立即逐个送达 |
| macOS 尺寸 | nsh 直接 `setFrame:` 宿主 NSView，无 autoresizing；窗口 resize 时主线程最多等 engine 16 ms，错过则晚一帧 |
| macOS 焦点 | 本地事件监听先跑快捷键表；第一响应者是 NSTextInputClient 且 `hasMarkedText` 时整张表跳过（`keymap.rs` `composing()`）。非 nsh 视图为第一响应者时按「编辑中」处理：`When::Auto` 下只触发非编辑类组合键（Cmd/Ctrl+字母，a/c/v/x/y/z 除外，F 键） |
| Windows 线程 | UI 跑在 nsh 自建的 `nsh-ui` 线程；进程经 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` 设为 Per-Monitor V2（无清单） |
| Windows 子 HWND | `window()` 只在创建后问一次；nsh 去掉 `WS_POPUP`、加 `WS_CHILD | WS_CLIPSIBLINGS` 并 `SetParent`；每帧 present 之后按像素矩形 `SetWindowPos`，被裁剪时 `SetWindowRgn`；**组件销毁时只隐藏不销毁 HWND**；`placed()` 只服务于 DComp 路线 |
| Windows 键盘 | 子 HWND 有焦点时按键直接进它自己的窗口过程，**nsh 的快捷键看不到**（docs/06 原「待验证」→ 已确认）；窗口重新激活时焦点回到 nsh 主窗口，不回子窗口 |
| Linux 嵌入与尺寸 | 宿主 `NshView` 在 `size_allocate` 里按视图框 `allocate` 我们的控件（最小尺寸被忽略）；窗口 resize 不等 engine，至少晚一帧 |
| Linux 键盘 | 窗口级 capture 阶段的 `EventControllerKey` 与 `ShortcutController` 先于我们的控件；`keymap.rs` 没有预编辑检查（已确认）；焦点不在 `NshView` 上时按「编辑中」处理 |
| Linux GPU 视图 | nsh 自己的 GPU view 是离屏 `Rgba8Unorm` + 两个 `MAP_READ` 回读缓冲 + `GdkMemoryTexture(R8g8b8a8Premultiplied)`，后端顺序先 GL 再 PRIMARY（Mesa 上 Vulkan 回读 8–17 ms、GL 0.2 ms，nsh 源码注释） |
| 分屏 | nsh-base 有 `h_resizable()` / `v_resizable()` / `resizable_panel()`，不需要自己写分隔条 |
| 主窗口显示 | `run_app` 创建的宿主窗口不自己显示（`visible_at_launch()` 恒为 `false`）；纯 Rust 应用的根组件必须用 `window().id("main").content(..)` 声明主窗口，否则窗口不可见（macOS 原型实测，三平台共用 nsh-core 的这段逻辑） |
| 首帧时机 | 原生组件在主窗口显示之前就被创建并布局，此时取帧是 `Occluded`；窗口显示后 nsh 不会再触发任何回调，画布必须自己补画（macOS 原型实测） |

规格 2.4 的「nsh 依赖」一段，把「固定 git rev 并 vendor（保留许可证文件）」改为「P0a 用 git 依赖固定 rev（`Cargo.lock` 锁定提交）；出现第一个 fork 补丁时改为 fork 仓库 + `[patch]`；是否 vendor 在 S1 开始前决定；许可证已逐 crate 复核（计划 2 Task 1）」。

- [ ] **Step 7: CI 加系统依赖与 nsh 的构建要求**

`.github/workflows/ci.yml`（整体替换；与计划 1 Task 1 的版本相比只加了 `env` 与 Linux 系统包两步）：

```yaml
name: ci

# 只手动触发：gh workflow run ci --ref <分支>，或在 GitHub 的 Actions 页面点 Run workflow。
on:
  workflow_dispatch:

permissions:
  contents: read

concurrency:
  group: ${{ github.workflow }}-${{ github.ref }}
  cancel-in-progress: true

jobs:
  test:
    strategy:
      fail-fast: false
      matrix:
        os: [macos-15, ubuntu-24.04, windows-2025]
    runs-on: ${{ matrix.os }}
    timeout-minutes: 45
    env:
      # nsh 的 Windows CI 同样设置：rustc 编译 windows crate 的绑定时可能栈溢出。
      RUST_MIN_STACK: "268435456"
    steps:
      - uses: actions/checkout@v7
      - name: Toolchain
        run: rustup toolchain install
      - name: Linux system packages
        if: runner.os == 'Linux'
        run: |
          sudo apt-get update
          sudo apt-get install -y libgtk-4-dev pkg-config xvfb dbus mesa-vulkan-drivers libegl-mesa0 libgl1-mesa-dri
      - uses: Swatinem/rust-cache@v2
      - name: Format
        if: runner.os == 'Linux'
        run: cargo fmt --all --check
      - name: Clippy
        run: cargo clippy --workspace --all-targets --locked -- -D warnings
      - name: Test
        run: cargo test --workspace --locked

  deny:
    runs-on: ubuntu-24.04
    timeout-minutes: 10
    steps:
      - uses: actions/checkout@v7
      - uses: EmbarkStudios/cargo-deny-action@v2
        with:
          command: check bans
```

排查：Linux 构建若报缺 `libclang`（bindgen），说明有人打开了 nsh 的 `js` feature，先查 `cargo tree -e features -i nsh-js`，不要靠安装 clang 解决。

- [ ] **Step 8: 本地检查**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 退出码 0，无 `warning`。

- [ ] **Step 9: 提交并跑 CI**

```bash
git add Cargo.toml Cargo.lock crates/berth-app .github/workflows/ci.yml docs/06-shell-nsh.md docs/superpowers/specs/2026-12-06-berth-plan-and-p0a-spike-design.md
git commit -m "feat(app): 固定 nsh v0.8.1 并打开 nsh 空窗口；源码核对入档"
git push
gh workflow run ci --ref main && sleep 5 && gh run watch "$(gh run list -w ci -L 1 --json databaseId -q '.[0].databaseId')" --exit-status
```

Expected: 四个作业全部成功。macOS / Windows 上 nsh 首次编译约 1–3 分钟属正常。

---

### Task 2: berth-render 骨架：GPU 上下文、FrameSink、surface 上屏与离屏回读

**Files:**
- Create: `crates/berth-render/Cargo.toml`、`src/lib.rs`、`src/gpu.rs`、`src/sink.rs`、`src/surface.rs`、`src/readback.rs`、`src/clear.rs`
- Test: `crates/berth-render/tests/readback.rs`、`crates/berth-render/tests/sink.rs`

**Interfaces:**
- Consumes: workspace 依赖 `wgpu`、`pollster`、`thiserror`、`log`
- Produces（Task 3–7 依赖这些名字）：
  - `berth_render::gpu`：
    ```rust
    pub struct GpuOptions { pub backend_order: Vec<wgpu::Backends>, pub allow_software: bool }
    impl GpuOptions { pub fn platform_default() -> GpuOptions }
    pub struct GpuInfo { pub backend: wgpu::Backend, pub name: String, pub software: bool }
    pub struct GpuContext { pub instance: wgpu::Instance, pub adapter: wgpu::Adapter, pub device: wgpu::Device, pub queue: wgpu::Queue, pub info: GpuInfo }
    impl GpuContext { pub fn new(opts: &GpuOptions) -> Result<GpuContext, GpuError> }
    #[derive(Debug, thiserror::Error)]
    pub enum GpuError {
        #[error("no GPU adapter; tried {tried:?} (software allowed: {allow_software})")]
        NoAdapter { tried: Vec<wgpu::Backends>, allow_software: bool },
        #[error("device request failed on {backend:?}: {message}")]
        Device { backend: wgpu::Backend, message: String },
        #[error("surface: {0}")]
        Surface(String),
    }
    ```
  - `berth_render::sink`：
    ```rust
    pub struct FrameTiming { pub frame: u64, pub at: std::time::Instant }
    pub type RedrawCallback = Box<dyn FnMut(&mut dyn FrameSink, FrameTiming)>;
    pub trait FrameSink {
        fn acquire(&mut self, size_px: (u32, u32), scale: f64) -> Result<FrameTarget, FrameError>;
        fn present(&mut self, frame: FrameTarget);
        fn request_redraw_callback(&mut self, cb: RedrawCallback);
        fn request_redraw(&mut self);
        fn presented(&self) -> u64;
        /// 宿主视图在要一帧之前写入当前的像素尺寸与缩放；重画回调用 `target_size()` 取来传给 `acquire`。
        fn set_target_size(&mut self, size_px: (u32, u32), scale: f64);
        fn target_size(&self) -> ((u32, u32), f64);
    }
    /// 让宿主视图的事件处理与 `CanvasHost::frame_sink()` 共用同一个 sink：每个方法 `borrow_mut` 后转发。
    pub struct SharedSink<S: FrameSink>(pub std::rc::Rc<std::cell::RefCell<S>>);
    impl<S: FrameSink> FrameSink for SharedSink<S> { /* 逐个转发 */ }
    pub struct FrameTarget { pub view: wgpu::TextureView, pub size_px: (u32, u32), pub format: wgpu::TextureFormat, /* private: kind */ }
    impl FrameTarget {
        pub fn from_surface(tex: wgpu::SurfaceTexture, size_px: (u32, u32)) -> FrameTarget;
        pub fn offscreen(view: wgpu::TextureView, size_px: (u32, u32), format: wgpu::TextureFormat) -> FrameTarget;
        pub fn into_surface_texture(self) -> Option<wgpu::SurfaceTexture>;
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SkipReason { ZeroSize, Occluded, Timeout, Outdated, Busy }
    #[derive(Debug, thiserror::Error)]
    pub enum FrameError {
        #[error("frame skipped: {0:?}")] Skipped(SkipReason),
        #[error("surface lost")] Lost,
        #[error("gpu: {0}")] Gpu(String),
    }
    pub fn surface_size(size_px: (u32, u32), max_side: u32) -> Option<(u32, u32)>;
    pub fn map_surface_status(status: SurfaceStatus) -> Result<(), FrameError>;
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SurfaceStatus { Success, Suboptimal, Timeout, Occluded, Outdated, Lost, Validation }
    ```
  - `berth_render::surface::SurfaceSink`（实现 `FrameSink`）：
    ```rust
    impl SurfaceSink {
        /// # Safety: `target` 指向的图层 / 窗口在 SurfaceSink 被 drop 之前一直有效。
        pub unsafe fn new(gpu: std::rc::Rc<GpuContext>, target: wgpu::SurfaceTargetUnsafe) -> Result<SurfaceSink, GpuError>;
        pub fn fire_redraw(&mut self);   // 宿主视图在需要一帧时调用（尺寸 / 缩放变化、暴露、输入）
    }
    ```
  - `berth_render::readback`：
    ```rust
    pub const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    pub fn padded_stride(width: u32) -> u32;
    pub struct CpuFrame { pub width: u32, pub height: u32, pub stride: u32, pub pixels: Vec<u8> }
    impl CpuFrame { pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] }
    pub struct Readback { /* texture、view、2 个 MAP_READ 缓冲、各自的状态与序号 */ }
    impl Readback {
        pub fn new(gpu: &GpuContext, size_px: (u32, u32)) -> Readback;
        pub fn size(&self) -> (u32, u32);
        pub fn view(&self) -> &wgpu::TextureView;
        pub fn submit(&mut self, gpu: &GpuContext, encoder: wgpu::CommandEncoder) -> bool;   // 两个缓冲都忙时返回 false（这一帧丢弃）
        pub fn take_frame(&mut self, gpu: &GpuContext) -> Option<CpuFrame>;                // device.poll(Poll)，取序号最新的已映射缓冲
        pub fn read_blocking(&mut self, gpu: &GpuContext, encoder: wgpu::CommandEncoder) -> CpuFrame; // 测试用
    }
    ```
  - `berth_render::clear`：`#[derive(Clone, Copy, Debug, PartialEq)] pub struct Rgba { pub r: f64, pub g: f64, pub b: f64, pub a: f64 }`；`pub fn encode_clear(gpu: &GpuContext, view: &wgpu::TextureView, color: Rgba) -> wgpu::CommandEncoder`
- 与设计文档的差异（docs/05 第 2 节，spike-report 决定 S1 形态）：
  - `request_redraw_callback` 的回调多一个 `&mut dyn FrameSink` 参数：回调要在里面 `acquire` / `present`，而回调本身归 sink 所有；实现上在持有 sink 可变借用期间把回调 `take()` 出来、以该借用调用、再放回。回调里再调 `request_redraw` 时槽是空的，什么也不做（不会重入）
  - 新增 `request_redraw()`、`presented()`、`set_target_size()` / `target_size()`：输入处理之后能要一帧；冒烟测试与延迟埋点计数；回调不带尺寸参数，尺寸由宿主事先写入
  - 新增 `SharedSink`：宿主视图的事件回调（resize、按键）与 `CanvasHost::frame_sink()` 的调用方都要用同一个 sink，所以 sink 放在 `Rc<RefCell<..>>` 里，`frame_sink()` 返回宿主持有的 `SharedSink` 字段
  - `FrameDelivery` 枚举（docs/05 第 6 节）不实现：P0a 每个平台只有一种交付方式
- 未实现 / 留到计划 3：`Renderer`、`FontBackend`、图集、金样

- [ ] **Step 1: 写失败的测试**

`crates/berth-render/tests/sink.rs`：

```rust
use berth_render::sink::{FrameError, SkipReason, SurfaceStatus, map_surface_status, surface_size};

#[test]
fn surface_size_rejects_zero() {
    assert_eq!(surface_size((0, 10), 8192), None);
    assert_eq!(surface_size((10, 0), 8192), None);
    assert_eq!(surface_size((0, 0), 8192), None);
}

#[test]
fn surface_size_clamps_to_device_limit() {
    assert_eq!(surface_size((9000, 100), 8192), Some((8192, 100)));
    assert_eq!(surface_size((640, 480), 8192), Some((640, 480)));
}

#[test]
fn surface_status_maps_to_frame_result() {
    assert!(map_surface_status(SurfaceStatus::Success).is_ok());
    assert!(map_surface_status(SurfaceStatus::Suboptimal).is_ok());
    for (status, reason) in [
        (SurfaceStatus::Occluded, SkipReason::Occluded),
        (SurfaceStatus::Timeout, SkipReason::Timeout),
        (SurfaceStatus::Outdated, SkipReason::Outdated),
    ] {
        match map_surface_status(status) {
            Err(FrameError::Skipped(r)) => assert_eq!(r, reason),
            other => panic!("{status:?} -> {other:?}"),
        }
    }
    assert!(matches!(map_surface_status(SurfaceStatus::Lost), Err(FrameError::Lost)));
    assert!(matches!(map_surface_status(SurfaceStatus::Validation), Err(FrameError::Gpu(_))));
}
```

`crates/berth-render/tests/readback.rs`：

```rust
use berth_render::clear::{Rgba, encode_clear};
use berth_render::gpu::{GpuContext, GpuError, GpuOptions};
use berth_render::readback::{Readback, padded_stride};

/// CI 的 macOS runner 若没有 Metal，可设 BERTH_ALLOW_NO_GPU=1 让 GPU 测试跳过（结论写进 spike-report）。
fn gpu() -> Option<GpuContext> {
    match GpuContext::new(&GpuOptions::platform_default()) {
        Ok(gpu) => {
            eprintln!("gpu: {:?} {} software={}", gpu.info.backend, gpu.info.name, gpu.info.software);
            Some(gpu)
        }
        Err(e) if std::env::var_os("BERTH_ALLOW_NO_GPU").is_some() => {
            eprintln!("SKIP: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn stride_is_padded_to_256() {
    assert_eq!(padded_stride(1), 256);
    assert_eq!(padded_stride(64), 256);
    assert_eq!(padded_stride(65), 512);
    assert_eq!(padded_stride(333), 1536);
}

#[test]
fn clear_reads_back_exact_color_with_odd_width() {
    let Some(gpu) = gpu() else { return };
    let mut rb = Readback::new(&gpu, (333, 7));
    let enc = encode_clear(&gpu, rb.view(), Rgba { r: 1.0, g: 0.0, b: 1.0, a: 1.0 });
    let frame = rb.read_blocking(&gpu, enc);
    assert_eq!((frame.width, frame.height, frame.stride), (333, 7, 1536));
    assert_eq!(frame.pixel(0, 0), [255, 0, 255, 255]);
    assert_eq!(frame.pixel(332, 6), [255, 0, 255, 255]);
}

#[test]
fn second_frame_replaces_first() {
    let Some(gpu) = gpu() else { return };
    let mut rb = Readback::new(&gpu, (16, 16));
    let first = encode_clear(&gpu, rb.view(), Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
    assert_eq!(rb.read_blocking(&gpu, first).pixel(5, 5), [0, 0, 255, 255]);
    let second = encode_clear(&gpu, rb.view(), Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 });
    assert_eq!(rb.read_blocking(&gpu, second).pixel(5, 5), [0, 255, 0, 255]);
}

#[test]
fn no_backends_reports_what_was_tried() {
    let opts = GpuOptions { backend_order: vec![], allow_software: false };
    match GpuContext::new(&opts) {
        Err(GpuError::NoAdapter { tried, allow_software }) => {
            assert!(tried.is_empty());
            assert!(!allow_software);
        }
        Err(other) => panic!("unexpected error {other}"),
        Ok(_) => panic!("an adapter with no backends"),
    }
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p berth-render`
Expected: 编译失败（crate 还不存在或缺少模块）。

- [ ] **Step 3: 实现**

`crates/berth-render/Cargo.toml` 依赖 `wgpu`、`pollster`、`thiserror`、`log`（全部 `.workspace = true`）。要点：

- `GpuOptions::platform_default()`：macOS `[METAL]`；Windows `[DX12]`；Linux `[GL, VULKAN]`（照 nsh：Mesa 上 GL 回读快得多）；三者 `allow_software: true`。
- `GpuContext::new`：按 `backend_order` 依次 `wgpu::Instance::new(InstanceDescriptor { backends, ..InstanceDescriptor::new_without_display_handle() })`，`request_adapter(&RequestAdapterOptions { power_preference: HighPerformance, force_fallback_adapter: false, compatible_surface: None })`；全部失败且 `allow_software` 时再按同样顺序用 `force_fallback_adapter: true` 试一遍（Windows 上即 WARP）。`software = adapter.get_info().device_type == wgpu::DeviceType::Cpu`。`request_device(&DeviceDescriptor::default())`；`device.on_uncaptured_error` 只记 `log::error!`，不 panic。全部失败返回 `NoAdapter { tried: 所有尝试过的 Backends, allow_software }`。阻塞用 `pollster::block_on`。
- `surface_size`：任一边为 0 返回 `None`，否则两边各自 `min(max_side)`。
- `SurfaceStatus` 是 `wgpu::CurrentSurfaceTexture` 去掉载荷后的镜像（纯数据，便于测试）；`map_surface_status`：`Success | Suboptimal` → `Ok`，`Occluded` / `Timeout` / `Outdated` → `Skipped(对应原因)`，`Lost` → `Lost`，`Validation` → `Gpu("validation")`。
- `SurfaceSink`：持有 `Rc<GpuContext>`、`wgpu::Surface<'static>`（`create_surface_unsafe`）、`Option<SurfaceConfiguration>`、`needs_reconfigure: bool`、回调槽、计数器。`acquire`：`surface_size(size_px, device.limits().max_texture_dimension_2d)` 为 `None` 时返回 `Skipped(ZeroSize)`；首次或尺寸变化或 `needs_reconfigure` 时 `configure`（首次用 `surface.get_default_config(&adapter, w, h)`，`present_mode = Fifo`，`desired_maximum_frame_latency = 1`）。**首次创建后必须立即 `configure`**（macOS 原型第一次运行时忘了这一步，`get_current_texture` 以「Surface is not configured for presentation」panic）。`get_current_texture()` 的结果经 `map_surface_status`；`Suboptimal` 照常返回帧但置 `needs_reconfigure`；`Outdated` / `Lost` 置 `needs_reconfigure`。`present` 调 `SurfaceTexture::present()` 并计数。`fire_redraw`：回调槽 `take()`，以 `self` 调用，放回。`request_redraw` 在 `SurfaceSink` 里直接等同 `fire_redraw`（宿主若要合并到下一个显示帧，在自己那一层做）。`set_target_size` / `target_size` 只存取两个字段。`SharedSink` 的每个方法 `self.0.borrow_mut()` 后转发；`SharedSink::request_redraw` 因此会在借用期间调用回调，回调拿到的是借用中的 `&mut S`，不会再经过 `SharedSink`。
- `Readback`：照搬 nsh 的做法（docs/06 核对表「Linux GPU 视图」一行）：纹理 `OFFSCREEN_FORMAT`、`RENDER_ATTACHMENT | COPY_SRC`；两个 `stride * height` 的 `COPY_DST | MAP_READ` 缓冲，状态 `Idle / Mapping / Mapped / Failed` 存在 `Arc<AtomicU8>` 里，`map_async` 的回调只改状态。`submit`：找一个 `Idle` 缓冲，`copy_texture_to_buffer`（`bytes_per_row: Some(stride)`, `rows_per_image: Some(height)`），`queue.submit`，`map_async`，记序号；没有空闲缓冲返回 `false`。`take_frame`：`device.poll(PollType::Poll)`，取序号最大的 `Mapped` 缓冲，`get_mapped_range().to_vec()`，然后把序号不大于它的已映射缓冲全部 `unmap` 并置 `Idle`。`read_blocking`：`submit` 后 `device.poll(PollType::wait_indefinitely())` 再 `take_frame().expect(..)`。
- `encode_clear`：`create_command_encoder`，一个只有清屏的 render pass（`LoadOp::Clear`、`StoreOp::Store`、`depth_slice: None`），返回 encoder，不提交。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p berth-render`
Expected: 7 个测试 PASS；`clear_reads_back_exact_color_with_odd_width` 的 stderr 打印 `gpu: Metal Apple …`。颜色分量只用 0 与 1，避免各后端对 0.5 的取整差异（macOS 原型上 0.5 读回 128，其他后端未验证）。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-render Cargo.lock
git commit -m "feat(render): GPU 上下文、FrameSink、surface 上屏与离屏回读"
```

---

### Task 3: berth-shell 接口草案与平台无关逻辑

**Files:**
- Create: `crates/berth-shell/Cargo.toml`、`src/lib.rs`、`src/types.rs`、`src/layout.rs`、`src/keys.rs`、`src/host.rs`、`src/registry.rs`
- Test: `crates/berth-shell/tests/layout.rs`、`tests/keys.rs`、`tests/registry.rs`

**Interfaces:**
- Consumes: Task 2 的 `berth_render::sink::FrameSink`
- Produces（Task 4–7 依赖）：
  - `berth_shell::types`：`#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]` 的 `WindowHandle(pub u32)`、`SlotId(pub u32)`、`PaneId(pub u64)`；`pub struct WindowSpec { pub title: String, pub size_pt: (u32, u32) }`；`pub struct RectPx { pub x: i32, pub y: i32, pub w: u32, pub h: u32 }`；`pub struct AccessibleSnapshot { pub line: String }`；占位类型 `PanelSpec`、`PopupSpec`、`PopupHandle`、`Notification`、`MenuSpec`（都是空结构体，S1b 定形）；
    ```rust
    /// 画布的平台原生视图，供外壳挂进容器。指针在画布存活期间有效。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum NativeView {
        AppKit(std::ptr::NonNull<std::ffi::c_void>),   // NSView*
        Win32(std::num::NonZeroIsize),                // HWND
        Gtk(std::ptr::NonNull<std::ffi::c_void>),      // GtkWidget*
    }
    ```
  - `berth_shell::layout`：
    ```rust
    #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Axis { Horizontal, Vertical }
    #[derive(Clone, Debug, PartialEq)]
    pub enum LayoutTree { Leaf(SlotId), Split { axis: Axis, children: Vec<LayoutTree>, sizes_pt: Vec<Option<f32>> } }
    #[derive(Clone, Debug, PartialEq)]
    pub struct Layout { pub sidebar_pt: Option<f32>, pub tree: LayoutTree }
    #[derive(Debug, PartialEq, thiserror::Error)]
    pub enum LayoutError {
        #[error("split has no children")] EmptySplit,
        #[error("split has {children} children but {sizes} sizes")] SizeCountMismatch { children: usize, sizes: usize },
        #[error("slot {0:?} appears twice")] DuplicateSlot(SlotId),
        #[error("size must be positive, got {0}")] BadSize(f32),
    }
    impl LayoutTree { pub fn slots(&self) -> Vec<SlotId>; pub fn validate(&self) -> Result<(), LayoutError> }
    impl Layout { pub fn two_panes(left: SlotId, right: SlotId) -> Layout }   // sidebar 200 点 + 横向两栏等分
    ```
  - `berth_shell::keys`：
    ```rust
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Mods { pub shift: bool, pub ctrl: bool, pub alt: bool, pub logo: bool }  // logo = macOS Cmd / Windows 徽标键 / Linux Super
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum KeyCode { Char(char), Enter, Tab, Escape, Backspace, Up, Down, Left, Right, Home, End, PageUp, PageDown, Insert, Delete, F(u8), Other(u32) }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct KeyInput { pub code: KeyCode, pub mods: Mods, pub text: Option<String>, pub repeat: bool }
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct Chord { pub code: KeyCode, pub mods: Mods }
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub struct ShortcutId(pub u32);
    #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum ShortcutStyle { MacCmd, CtrlShift }
    impl ShortcutStyle { pub fn current() -> ShortcutStyle }   // macOS → MacCmd，其余 → CtrlShift
    #[derive(Debug, PartialEq, thiserror::Error)]
    pub enum ShortcutError {
        #[error("{0:?} is reserved for the terminal")] ReservedForTerminal(Chord),
        #[error("{0:?} cannot be bound on this platform")] Unbindable(Chord),
        #[error("{0:?} is already bound")] Duplicate(Chord),
    }
    pub struct ShortcutTable { /* style + Vec<(Chord, ShortcutId)> */ }
    impl ShortcutTable {
        pub fn new(style: ShortcutStyle) -> ShortcutTable;
        pub fn insert(&mut self, chord: Chord, id: ShortcutId) -> Result<(), ShortcutError>;
        pub fn lookup(&self, key: &KeyInput) -> Option<ShortcutId>;
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum KeyRoute { Ime, Shell(ShortcutId), Terminal }
    pub fn route_key(table: &ShortcutTable, key: &KeyInput, composing: bool) -> KeyRoute;
    ```
    约定：宿主把字母键报成**小写**的 `Char`（不受 Shift、Caps Lock 影响，表示键位本身），`text` 才是该键实际产生的文字；非拉丁键盘布局的键位映射留到计划 4。
  - `berth_shell::host`：
    ```rust
    pub trait InputHandler {
        /// 返回 true 表示画面需要重画。
        fn key(&mut self, key: &KeyInput) -> bool;
        fn focus(&mut self, focused: bool) -> bool;
        /// 输入法提交的文字（计划 4 接上；P0a 宿主不调用）。
        fn text(&mut self, _text: &str) -> bool { false }
    }
    pub type ShortcutFallback = Box<dyn FnMut(&KeyInput) -> bool>;
    pub trait CanvasHost {
        fn set_size(&mut self, size_px: (u32, u32), scale: f64);
        fn frame_sink(&mut self) -> &mut dyn berth_render::sink::FrameSink;
        fn set_input_handler(&mut self, h: Box<dyn InputHandler>);
        fn set_ime_cursor_rect(&mut self, rect: RectPx);
        fn set_accessible_text(&mut self, text: AccessibleSnapshot);
        fn request_focus(&mut self);
        fn raw_shortcut_fallback(&mut self, cb: ShortcutFallback);
        fn native_view(&self) -> NativeView;
    }
    pub trait ShellHost: 'static {
        fn open_window(&self, spec: WindowSpec) -> WindowHandle;
        fn close_window(&self, w: WindowHandle);
        fn apply_layout(&self, w: WindowHandle, layout: &Layout);
        fn focus_pane(&self, w: WindowHandle, pane: PaneId);
        fn mount_canvas(&self, w: WindowHandle, slot: SlotId, canvas: Box<dyn CanvasHost>);
        fn unmount_canvas(&self, w: WindowHandle, slot: SlotId);
        fn show_panel(&self, w: WindowHandle, panel: PanelSpec);
        fn show_popup(&self, w: WindowHandle, popup: PopupSpec) -> PopupHandle;
        fn notify(&self, n: Notification);
        fn register_shortcuts(&self, table: &ShortcutTable);
        fn set_menu(&self, menu: &MenuSpec);
        fn post_ui(&self, f: Box<dyn FnOnce() + Send>);
    }
    ```
  - `berth_shell::registry`：
    ```rust
    pub trait SlotContainer {
        fn attach(&mut self, view: NativeView);
        fn detach(&mut self, view: NativeView);
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub struct ContainerId(pub u64);
    pub struct SlotRegistry<C: SlotContainer> { /* canvases: HashMap<SlotId, Box<dyn CanvasHost>>; containers: HashMap<ContainerId, (Option<SlotId>, C)>; 每个 slot 当前挂在哪个容器 */ }
    impl<C: SlotContainer> SlotRegistry<C> {
        pub fn new() -> Self;
        pub fn mount(&mut self, slot: SlotId, canvas: Box<dyn CanvasHost>);         // 已有同 slot 的画布：先解绑并 drop 旧的
        pub fn unmount(&mut self, slot: SlotId) -> Option<Box<dyn CanvasHost>>;     // 解绑并交还
        pub fn container_created(&mut self, id: ContainerId, container: C);
        pub fn container_slot(&mut self, id: ContainerId, slot: Option<SlotId>);    // 容器收到 / 失去 slot 属性
        pub fn container_dropped(&mut self, id: ContainerId);
        pub fn attached_to(&self, slot: SlotId) -> Option<ContainerId>;
        pub fn canvas_mut(&mut self, slot: SlotId) -> Option<&mut (dyn CanvasHost + 'static)>;
    }
    ```
    规则：一个画布任何时刻至多挂在一个容器里；同一 slot 有多个容器时，**最后一个声明该 slot 的容器胜出**（布局切换时新容器可能先于旧容器的销毁到达），旧容器先 `detach` 再挂新的；容器销毁时若画布挂在它上面就 `detach`，并且若还有其他声明了该 slot 的容器，改挂到其中最后声明的那个。
- 与设计文档的差异（docs/06 第 5 节）：
  - `CanvasHost` 新增 `native_view()`：nsh 的原生组件由 nsh 在布局时创建，画布必须能被挂进 nsh 给的容器，外壳需要拿到平台视图
  - `set_size` 在 `NshShellHost` 下不驱动尺寸：尺寸由平台告诉宿主视图（nsh 设 frame / allocate / SetWindowPos），`set_size` 只记录，供不经 nsh 的外壳（测试、将来的原生外壳）使用。spike-report 里决定是否删掉
  - `ShellHost::register_shortcuts` 只把表交给画布的第一道分发（`raw_shortcut_fallback`），不向 nsh 注册任何快捷键：Windows 上 nsh 根本看不到子 HWND 的按键，三平台只有这样才一致
- 未实现 / 留到 S1b：`show_panel`、`show_popup`、`notify`、`set_menu` 只记一条 `log::warn!("… not implemented in P0a")`；`close_window` 只关副窗口

- [ ] **Step 1: 写失败的测试**

`crates/berth-shell/tests/layout.rs`：

```rust
use berth_shell::layout::{Axis, Layout, LayoutError, LayoutTree};
use berth_shell::types::SlotId;

fn leaf(n: u32) -> LayoutTree {
    LayoutTree::Leaf(SlotId(n))
}

#[test]
fn two_panes_has_sidebar_and_two_leaves() {
    let l = Layout::two_panes(SlotId(1), SlotId(2));
    assert_eq!(l.sidebar_pt, Some(200.0));
    assert_eq!(l.tree.slots(), vec![SlotId(1), SlotId(2)]);
    assert_eq!(l.tree.validate(), Ok(()));
}

#[test]
fn nested_split_lists_slots_in_order() {
    let tree = LayoutTree::Split {
        axis: Axis::Horizontal,
        children: vec![
            leaf(1),
            LayoutTree::Split { axis: Axis::Vertical, children: vec![leaf(2), leaf(3)], sizes_pt: vec![None, Some(120.0)] },
        ],
        sizes_pt: vec![Some(300.0), None],
    };
    assert_eq!(tree.slots(), vec![SlotId(1), SlotId(2), SlotId(3)]);
    assert_eq!(tree.validate(), Ok(()));
}

#[test]
fn invalid_trees_are_rejected() {
    let empty = LayoutTree::Split { axis: Axis::Horizontal, children: vec![], sizes_pt: vec![] };
    assert_eq!(empty.validate(), Err(LayoutError::EmptySplit));
    let mismatch = LayoutTree::Split { axis: Axis::Horizontal, children: vec![leaf(1), leaf(2)], sizes_pt: vec![None] };
    assert_eq!(mismatch.validate(), Err(LayoutError::SizeCountMismatch { children: 2, sizes: 1 }));
    let dup = LayoutTree::Split { axis: Axis::Vertical, children: vec![leaf(1), leaf(1)], sizes_pt: vec![None, None] };
    assert_eq!(dup.validate(), Err(LayoutError::DuplicateSlot(SlotId(1))));
    let bad = LayoutTree::Split { axis: Axis::Vertical, children: vec![leaf(1), leaf(2)], sizes_pt: vec![Some(0.0), None] };
    assert_eq!(bad.validate(), Err(LayoutError::BadSize(0.0)));
}
```

`crates/berth-shell/tests/keys.rs`：

```rust
use berth_shell::keys::*;

fn key(code: KeyCode, mods: Mods, text: Option<&str>) -> KeyInput {
    KeyInput { code, mods, text: text.map(str::to_owned), repeat: false }
}
const CMD: Mods = Mods { shift: false, ctrl: false, alt: false, logo: true };
const CTRL_SHIFT: Mods = Mods { shift: true, ctrl: true, alt: false, logo: false };
const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false, logo: false };
const NONE: Mods = Mods { shift: false, ctrl: false, alt: false, logo: false };

fn mac_table() -> ShortcutTable {
    let mut t = ShortcutTable::new(ShortcutStyle::MacCmd);
    t.insert(Chord { code: KeyCode::Char('t'), mods: CMD }, ShortcutId(1)).unwrap();
    t
}

fn pc_table() -> ShortcutTable {
    let mut t = ShortcutTable::new(ShortcutStyle::CtrlShift);
    t.insert(Chord { code: KeyCode::Char('t'), mods: CTRL_SHIFT }, ShortcutId(1)).unwrap();
    t
}

#[test]
fn hit_goes_to_shell_miss_goes_to_terminal() {
    assert_eq!(route_key(&mac_table(), &key(KeyCode::Char('t'), CMD, Some("t")), false), KeyRoute::Shell(ShortcutId(1)));
    assert_eq!(route_key(&mac_table(), &key(KeyCode::Char('u'), CMD, Some("u")), false), KeyRoute::Terminal);
    assert_eq!(route_key(&pc_table(), &key(KeyCode::Char('t'), CTRL_SHIFT, Some("T")), false), KeyRoute::Shell(ShortcutId(1)));
    assert_eq!(route_key(&pc_table(), &key(KeyCode::Char('t'), CTRL, None), false), KeyRoute::Terminal);
}

#[test]
fn composing_routes_everything_to_ime() {
    assert_eq!(route_key(&mac_table(), &key(KeyCode::Char('t'), CMD, Some("t")), true), KeyRoute::Ime);
    assert_eq!(route_key(&pc_table(), &key(KeyCode::Enter, NONE, None), true), KeyRoute::Ime);
}

#[test]
fn terminal_keys_cannot_be_bound() {
    let mut mac = ShortcutTable::new(ShortcutStyle::MacCmd);
    for chord in [
        Chord { code: KeyCode::Escape, mods: NONE },
        Chord { code: KeyCode::Tab, mods: NONE },
        Chord { code: KeyCode::Tab, mods: Mods { shift: true, ..NONE } },
        Chord { code: KeyCode::Char('c'), mods: CTRL },
        Chord { code: KeyCode::Char('x'), mods: Mods { alt: true, ..NONE } },
    ] {
        assert_eq!(mac.insert(chord, ShortcutId(9)), Err(ShortcutError::ReservedForTerminal(chord)));
    }
    let mut pc = ShortcutTable::new(ShortcutStyle::CtrlShift);
    let ctrl_t = Chord { code: KeyCode::Char('t'), mods: CTRL };
    assert_eq!(pc.insert(ctrl_t, ShortcutId(9)), Err(ShortcutError::ReservedForTerminal(ctrl_t)));
}

#[test]
fn nsh_unbindable_keys_are_refused() {
    let mut pc = ShortcutTable::new(ShortcutStyle::CtrlShift);
    for chord in [
        Chord { code: KeyCode::Char('q'), mods: CTRL_SHIFT },
        Chord { code: KeyCode::F(11), mods: CTRL_SHIFT },
    ] {
        assert_eq!(pc.insert(chord, ShortcutId(9)), Err(ShortcutError::Unbindable(chord)));
    }
}

#[test]
fn duplicates_are_refused() {
    let mut t = mac_table();
    let chord = Chord { code: KeyCode::Char('t'), mods: CMD };
    assert_eq!(t.insert(chord, ShortcutId(2)), Err(ShortcutError::Duplicate(chord)));
}

#[test]
fn altgr_text_goes_to_terminal() {
    // Windows 把 AltGr 报成 Ctrl+Alt；它产生了文字就是在打字，不是快捷键。
    let t = pc_table();
    let altgr = Mods { shift: true, ctrl: true, alt: true, logo: false };
    assert_eq!(route_key(&t, &key(KeyCode::Char('t'), altgr, Some("ŧ")), false), KeyRoute::Terminal);
    let altgr_no_shift = Mods { shift: false, ..altgr };
    assert_eq!(route_key(&t, &key(KeyCode::Char('q'), altgr_no_shift, Some("@")), false), KeyRoute::Terminal);
}

#[test]
fn repeat_and_letter_case_do_not_matter_for_lookup() {
    let mut k = key(KeyCode::Char('t'), CMD, Some("T"));
    k.repeat = true;
    assert_eq!(mac_table().lookup(&k), Some(ShortcutId(1)));
}
```

`crates/berth-shell/tests/registry.rs`：一个记录调用的假容器与假画布：

```rust
use std::cell::RefCell;
use std::num::NonZeroIsize;
use std::rc::Rc;

use berth_render::sink::FrameSink;
use berth_shell::host::{CanvasHost, InputHandler, ShortcutFallback};
use berth_shell::registry::{ContainerId, SlotContainer, SlotRegistry};
use berth_shell::types::{AccessibleSnapshot, NativeView, RectPx, SlotId};

type Log = Rc<RefCell<Vec<String>>>;

struct FakeContainer {
    name: &'static str,
    log: Log,
}

impl SlotContainer for FakeContainer {
    fn attach(&mut self, view: NativeView) {
        self.log.borrow_mut().push(format!("{} attach {view:?}", self.name));
    }
    fn detach(&mut self, view: NativeView) {
        self.log.borrow_mut().push(format!("{} detach {view:?}", self.name));
    }
}

struct FakeCanvas {
    id: isize,
    log: Log,
}

impl Drop for FakeCanvas {
    fn drop(&mut self) {
        self.log.borrow_mut().push(format!("drop canvas {}", self.id));
    }
}

impl CanvasHost for FakeCanvas {
    fn set_size(&mut self, _: (u32, u32), _: f64) {}
    fn frame_sink(&mut self) -> &mut dyn FrameSink {
        unimplemented!("not used by the registry")
    }
    fn set_input_handler(&mut self, _: Box<dyn InputHandler>) {}
    fn set_ime_cursor_rect(&mut self, _: RectPx) {}
    fn set_accessible_text(&mut self, _: AccessibleSnapshot) {}
    fn request_focus(&mut self) {}
    fn raw_shortcut_fallback(&mut self, _: ShortcutFallback) {}
    fn native_view(&self) -> NativeView {
        NativeView::Win32(NonZeroIsize::new(self.id).unwrap())
    }
}

fn view(id: isize) -> String {
    format!("{:?}", NativeView::Win32(NonZeroIsize::new(id).unwrap()))
}

fn setup() -> (SlotRegistry<FakeContainer>, Log) {
    (SlotRegistry::new(), Rc::new(RefCell::new(Vec::new())))
}

fn container(name: &'static str, log: &Log) -> FakeContainer {
    FakeContainer { name, log: log.clone() }
}

fn canvas(id: isize, log: &Log) -> Box<dyn CanvasHost> {
    Box::new(FakeCanvas { id, log: log.clone() })
}

#[test]
fn mount_then_container_attaches() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    assert!(log.borrow().is_empty());
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    assert_eq!(*log.borrow(), vec![format!("A attach {}", view(11))]);
    assert_eq!(reg.attached_to(SlotId(1)), Some(ContainerId(1)));
}

#[test]
fn container_then_mount_attaches() {
    let (mut reg, log) = setup();
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.mount(SlotId(1), canvas(11, &log));
    assert_eq!(*log.borrow(), vec![format!("A attach {}", view(11))]);
}

#[test]
fn newest_container_wins_and_old_one_releases() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.container_created(ContainerId(2), container("B", &log));
    reg.container_slot(ContainerId(2), Some(SlotId(1)));
    reg.container_dropped(ContainerId(1));
    assert_eq!(
        *log.borrow(),
        vec![
            format!("A attach {}", view(11)),
            format!("A detach {}", view(11)),
            format!("B attach {}", view(11)),
        ]
    );
    assert_eq!(reg.attached_to(SlotId(1)), Some(ContainerId(2)));
}

#[test]
fn dropping_the_active_container_falls_back_to_another() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.container_created(ContainerId(2), container("B", &log));
    reg.container_slot(ContainerId(2), Some(SlotId(1)));
    reg.container_dropped(ContainerId(2));
    assert_eq!(log.borrow().last().unwrap(), &format!("A attach {}", view(11)));
    assert_eq!(reg.attached_to(SlotId(1)), Some(ContainerId(1)));
}

#[test]
fn swapping_slots_moves_both_canvases() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.mount(SlotId(2), canvas(22, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_created(ContainerId(2), container("B", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.container_slot(ContainerId(2), Some(SlotId(2)));
    reg.container_slot(ContainerId(1), Some(SlotId(2)));
    reg.container_slot(ContainerId(2), Some(SlotId(1)));
    assert_eq!(reg.attached_to(SlotId(1)), Some(ContainerId(2)));
    assert_eq!(reg.attached_to(SlotId(2)), Some(ContainerId(1)));
    assert!(!log.borrow().iter().any(|l| l.starts_with("drop")));
}

#[test]
fn unmount_detaches_and_returns_canvas() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    let c = reg.unmount(SlotId(1)).expect("canvas");
    assert_eq!(log.borrow().last().unwrap(), &format!("A detach {}", view(11)));
    assert_eq!(reg.attached_to(SlotId(1)), None);
    drop(c);
    assert_eq!(log.borrow().last().unwrap(), "drop canvas 11");
}

#[test]
fn remounting_a_slot_replaces_the_old_canvas() {
    let (mut reg, log) = setup();
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.mount(SlotId(1), canvas(11, &log));
    reg.mount(SlotId(1), canvas(12, &log));
    assert_eq!(
        *log.borrow(),
        vec![
            format!("A attach {}", view(11)),
            format!("A detach {}", view(11)),
            "drop canvas 11".to_owned(),
            format!("A attach {}", view(12)),
        ]
    );
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p berth-shell`
Expected: 编译失败（crate 不存在）。

- [ ] **Step 3: 实现**

`crates/berth-shell/Cargo.toml` 本 Task 只依赖 `berth-render = { path = "../berth-render" }`、`thiserror`、`log`；nsh 依赖在 Task 4 加。`route_key` 的判定顺序：

```text
composing                                  → Ime
ctrl && alt && text 非空（AltGr 打字）      → Terminal
table.lookup(key) 命中                      → Shell(id)
其余                                        → Terminal
```

`ShortcutTable::insert` 的校验顺序：① 风格不符即 `ReservedForTerminal`：`MacCmd` 要求 `logo` 为真；`CtrlShift` 要求 `ctrl && shift && !logo && !alt`；② `Unbindable`：`CtrlShift` 风格下 `Char('q')`（即 Ctrl+Q 加 Shift 也一样被 nsh 截走）、任意 `F(11)`、`Alt+F(4)`；③ 重复即 `Duplicate`。`lookup` 比较时把 `Char` 转小写、忽略 `text` 与 `repeat`。

`SlotRegistry` 内部记录每个容器的声明序号（单调递增的 `u64`，`container_slot` 每次赋值时更新），用来实现「最后声明者胜出」与回退。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p berth-shell`
Expected: layout 3 个、keys 7 个、registry 7 个，全部 PASS。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-shell Cargo.lock
git commit -m "feat(shell): ShellHost / CanvasHost 接口草案、快捷键第一道分发与槽位注册表"
```

---

### Task 4: macOS 宿主视图与 NshShellHost，两栏纯色画面嵌进 nsh

**Files:**
- Create: `crates/berth-host-macos/Cargo.toml`、`src/lib.rs`、`src/keymap.rs`、`src/view.rs`、`tests/keymap.rs`
- Create: `crates/berth-shell/src/nsh/mod.rs`、`src/nsh/macos.rs`；Modify: `crates/berth-shell/Cargo.toml`、`src/lib.rs`
- Create: `crates/berth-app/src/lib.rs`、`src/spike.rs`、`src/smoke.rs`；Modify: `crates/berth-app/Cargo.toml`（依赖改为 `berth-shell`、`berth-render`、`env_logger`、`log`，以及按目标平台的 `berth-host-macos` / `-windows` / `-linux`；不再直接依赖 nsh）、`src/main.rs`（整体替换）

**Interfaces:**
- Consumes: Task 2 的 `GpuContext`、`SurfaceSink`、`FrameSink`、`encode_clear`、`Rgba`；Task 3 的全部 `berth_shell` 类型
- Produces：
  - `berth_host_macos::keymap::map_key(key_code: u16, chars_ignoring_mods: &str, chars: &str, flags: u64) -> Option<KeyInput>`（纯函数，全平台编译）。`flags` 是 `NSEventModifierFlags` 的原始位：Shift `1 << 17`、Control `1 << 18`、Option `1 << 19`、Command `1 << 20`。特殊键按 `keyCode`：36 Enter、48 Tab、51 Backspace、53 Escape、123 Left、124 Right、125 Down、126 Up、115 Home、119 End、116 PageUp、121 PageDown、117 Delete、114 Insert（Help 键）；F1–F12 依次为 122、120、99、118、96、97、98、100、101、109、103、111。其余键取 `chars_ignoring_mods` 的第一个字符并转小写为 `Char`；`text` 取 `chars`（为空或是控制字符时为 `None`）
  - `berth_host_macos::new_canvas(gpu: std::rc::Rc<GpuContext>) -> Result<Box<dyn CanvasHost>, GpuError>`（仅 macOS；必须在主线程调用）
  - `berth_shell::nsh::run(spec: WindowSpec, setup: impl FnOnce(&NshShellHost) + Send + 'static) -> std::process::ExitCode`
  - `berth_shell::nsh::NshShellHost`（UI 线程对象，`!Send`）：实现 `ShellHost`；另有 `pub fn set_shortcut_handler(&self, h: Box<dyn FnMut(ShortcutId)>)` 与 `pub fn main_window(&self) -> WindowHandle`
  - `berth_shell::nsh::post_ui(f: Box<dyn FnOnce() + Send>)`：任意线程调用。macOS 用 `dispatch2::DispatchQueue::main().exec_async(f)`
  - `berth_shell::nsh::set_status(text: &str)`：任意线程调用；侧栏 `Berth` 下方显示这行文字（P0a 用来显示 GPU 初始化失败的原因）
  - `berth-app` 的命令行：无参数 → spike 窗口；`--smoke` → 同一窗口加看门狗（见 Step 6）
- 与设计文档的差异：
  - `berth_host_macos` 的视图实现 `acceptsFirstResponder`、`keyDown:`、`mouseDown:`，**不实现 NSTextInputClient**（计划 4）；所以组合输入期间 nsh 不会自动让路，P0a 的 macOS 输入法检查放到计划 4
  - 帧节奏：P0a 不接 `NSView.displayLink`，只在尺寸 / 缩放变化、窗口遮挡状态变化、输入之后画一帧（纯色画面不需要持续出帧）；displayLink 在计划 3 接
- 未实现 / 留到计划 4：输入法、`set_ime_cursor_rect` 的实际效果、`set_accessible_text`（macOS 最小无障碍在计划 4）

- [ ] **Step 1: 写失败的键位测试**

`crates/berth-host-macos/tests/keymap.rs`：

```rust
use berth_host_macos::keymap::map_key;
use berth_shell::keys::{KeyCode, Mods};

const SHIFT: u64 = 1 << 17;
const CONTROL: u64 = 1 << 18;
const OPTION: u64 = 1 << 19;
const COMMAND: u64 = 1 << 20;

#[test]
fn letters_are_lowercase_key_positions() {
    let k = map_key(17, "t", "T", SHIFT).unwrap();
    assert_eq!(k.code, KeyCode::Char('t'));
    assert_eq!(k.mods, Mods { shift: true, ..Mods::default() });
    assert_eq!(k.text.as_deref(), Some("T"));
}

#[test]
fn command_shortcut_has_logo() {
    let k = map_key(17, "t", "t", COMMAND).unwrap();
    assert_eq!(k.mods, Mods { logo: true, ..Mods::default() });
}

#[test]
fn special_keys_by_key_code() {
    for (code, expect) in [
        (36, KeyCode::Enter),
        (48, KeyCode::Tab),
        (51, KeyCode::Backspace),
        (53, KeyCode::Escape),
        (123, KeyCode::Left),
        (126, KeyCode::Up),
        (117, KeyCode::Delete),
        (122, KeyCode::F(1)),
        (111, KeyCode::F(12)),
    ] {
        assert_eq!(map_key(code, "", "", 0).unwrap().code, expect, "keyCode {code}");
    }
}

#[test]
fn control_characters_produce_no_text() {
    let k = map_key(8, "c", "\u{3}", CONTROL).unwrap();
    assert_eq!(k.code, KeyCode::Char('c'));
    assert_eq!(k.text, None);
    assert!(k.mods.ctrl);
}

#[test]
fn option_text_is_kept() {
    let k = map_key(0, "a", "å", OPTION).unwrap();
    assert_eq!(k.code, KeyCode::Char('a'));
    assert_eq!(k.text.as_deref(), Some("å"));
    assert!(k.mods.alt);
}
```

Run: `cargo test -p berth-host-macos`
Expected: 编译失败。

- [ ] **Step 2: 实现 `keymap.rs` 并通过测试**

`crates/berth-host-macos/Cargo.toml`：`[dependencies]` 放 `berth-shell`、`berth-render`、`log`（全平台）；`[target.'cfg(target_os = "macos")'.dependencies]` 放 `objc2`、`objc2-app-kit`、`objc2-foundation`、`objc2-quartz-core`、`wgpu`。`lib.rs`：`pub mod keymap;` 全平台；`#[cfg(target_os = "macos")] mod view; #[cfg(target_os = "macos")] pub use view::new_canvas;`。

Run: `cargo test -p berth-host-macos`
Expected: 5 个测试 PASS。

- [ ] **Step 3: 实现宿主视图 `view.rs`**

结构（已在 macOS 原型验证的部分标 ✓）：

```rust
define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BerthCanvasView"]
    #[ivars = CanvasState]
    struct CanvasView;

    impl CanvasView {
        #[unsafe(method(acceptsFirstResponder))]                 // ✓
        fn accepts_first_responder(&self) -> bool { true }
        #[unsafe(method_id(makeBackingLayer))]                    // ✓ 返回 CAMetalLayer
        fn make_backing_layer(&self) -> Retained<CALayer> { Retained::into_super(CAMetalLayer::new()) }
        #[unsafe(method(setFrameSize:))]                          // ✓ 先调 super，再 redraw
        fn set_frame_size(&self, size: NSSize) { /* msg_send![super(self), setFrameSize: size]; self.redraw() */ }
        #[unsafe(method(viewDidChangeBackingProperties))]         // ✓ 缩放变化 → setContentsScale + redraw
        fn did_change_backing(&self) { .. }
        #[unsafe(method(viewDidMoveToWindow))]                    // 订阅所在窗口的 NSWindowDidChangeOcclusionStateNotification → redraw
        fn did_move_to_window(&self) { .. }
        #[unsafe(method(mouseDown:))]                             // ✓ makeFirstResponder(self) + redraw
        fn mouse_down(&self, _e: &NSEvent) { .. }
        #[unsafe(method(becomeFirstResponder))] / #[unsafe(method(resignFirstResponder))]  // 先调 super，再 handler.focus(..)
        #[unsafe(method(keyDown:))]                               // map_key → 第一道分发 → handler.key → 需要时 redraw
        fn key_down(&self, e: &NSEvent) { .. }
    }
);
```

- 创建：`Self::alloc(mtm).set_ivars(..)`，`msg_send![super(this), initWithFrame: NSRect::ZERO]`，然后 `setWantsLayer(true)`；此后 `self.layer()` 就是 `makeBackingLayer` 返回的 `CAMetalLayer`（✓）。
- `SurfaceSink::new(gpu, wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(Retained::as_ptr(&layer) as *mut c_void))` 在创建视图之后立即调用（✓）。sink 与输入处理器、快捷键回调存在 `CanvasState` 的 `RefCell` 里。
- `redraw`：`scale = window().backingScaleFactor()`（无窗口时不画），`layer.setContentsScale(scale)`（✓：nsh 从不设置它），像素尺寸 `round(bounds.size × scale)`，然后 `sink.fire_redraw()`。
- **补画（✓）**：原生组件在主窗口显示之前就布局完毕，那时取帧是 `Occluded`，而窗口显示后不会有任何回调。所以宿主视图提供 `pub fn schedule_retry(&self)`：用 `performSelector:withObject:afterDelay:` 在 100 ms 后对自定义选择子 `berthRetryRedraw` 调一次 `redraw`（同一时刻只挂一个）。重画回调拿到 `Skipped(Occluded | Timeout)` 时经 `CanvasShared` 里的一个 `retry: Box<dyn Fn()>` 调它。原型实测：前几次 `Occluded`、窗口显示后补画成功。另外仍订阅 `NSWindowDidChangeOcclusionStateNotification`（`viewDidMoveToWindow` 里），窗口重新可见时立即补画，不靠轮询。
- `keyDown:`：`map_key(e.keyCode(), e.charactersIgnoringModifiers(), e.characters(), e.modifierFlags().0 as u64)`；有快捷键回调且它返回 `true` 就结束；否则 `handler.key(&k)` 为 `true` 时 `redraw`。**不要**调 `super keyDown:`（会发出系统提示音）。
- 所有权：`MacCanvas`（实现 `CanvasHost`）持有 `Retained<CanvasView>`、`Rc<RefCell<CanvasShared>>` 与一个 `SharedSink<SurfaceSink>` 字段；`CanvasShared { handler: Option<Box<dyn InputHandler>>, fallback: Option<ShortcutFallback> }`。视图的 ivars 持有同一个 `Rc<RefCell<CanvasShared>>` 与同一个 `Rc<RefCell<SurfaceSink>>`。`frame_sink()` 返回 `&mut self.sink`（`SharedSink`）。事件回调里**先结束对 `CanvasShared` 的借用，再调 sink**，避免输入处理器里的代码与重画回调交叉借用。`native_view()` 返回 `NativeView::AppKit(NonNull::from(&*view).cast())`；`request_focus` 调 `window.makeFirstResponder(Some(&view))`；`set_size` 只记录（见 Task 3 的差异说明）。

- [ ] **Step 4: 实现 `berth_shell::nsh`（平台无关部分 + macOS 容器）**

`crates/berth-shell/Cargo.toml` 追加：`nsh-core`、`nsh-base`、`serde_json`、`futures-channel`（全平台）；macOS 目标下 `nsh-platform-macos`、`objc2`、`objc2-app-kit`、`objc2-foundation`、`dispatch2`；Windows 目标下 `nsh-platform-windows`、`windows-sys`；Linux 目标下 `nsh-platform-linux`。

`nsh/mod.rs` 的组成：

- **UI 线程状态**：`thread_local! { static SHELL: RefCell<Option<Rc<ShellState>>> }`。`ShellState` 持有 `SlotRegistry<PlatformContainer>`、`ShortcutTable`、快捷键处理器、下一个 `ContainerId`。`NshShellHost` 是 `Rc<ShellState>` 的薄包装。
- **启动**：`run(spec, setup)` 把 `setup` 放进 `static SETUP: Mutex<Option<Box<dyn FnOnce(&NshShellHost) + Send>>>`，调用平台的 `set_components(register)`，再 `run_app(AppSource::Rust(Root::of::<BerthRoot>()), AppOptions { title, app_id: "dev.berth.spike", size: spec.size_pt as i32, .. })`。`register(components: &Components)` 是普通 `fn`：注册 `term.surface` 工厂，然后**仅第一次**（`std::sync::Once`）创建 `ShellState` 并取出 `SETUP` 执行。nsh 在 UI 线程、加载应用之前调用这个钩子，所以 `setup` 里创建画布、挂载、设置布局都在 UI 线程上（Windows 的 `nsh-ui` 线程也成立）。
- **UI → engine 的布局通道**：`static LAYOUT_TX: OnceLock<futures_channel::mpsc::UnboundedSender<Layout>>`、`LAYOUT_RX: Mutex<Option<UnboundedReceiver<Layout>>>`、`CURRENT_LAYOUT: Mutex<Option<Layout>>`。`apply_layout` 先 `validate`，失败记 `log::error!` 并忽略；成功则写 `CURRENT_LAYOUT` 并 `unbounded_send`。
- **根组件 `BerthRoot`（engine 线程）**：返回 `window().id("main").content(..)`（见 Task 1 Step 2 的原因），以下内容都在 `content` 里。`let layout = signal(CURRENT_LAYOUT.lock().clone())`；第一次渲染时从 `LAYOUT_RX` 取出接收端，`spawn(async move { while let Some(l) = rx.next().await { layout.set(Some(l)) } })`；返回 `dynamic(move || render(layout.get()))`。`render`：`None` 时显示侧栏 + 「starting…」；`Some` 时侧栏（`sidebar_pt` 宽、`bg(rgb(0xeeeeee))`、文字 `Berth`，再加一行 `STATUS` 文本，见 Task 4 Step 5 的 GPU 失败显示）+ 布局树：`Split` 用 `nsh_base::h_resizable()` / `v_resizable()`，每个孩子包一层 `resizable_panel()`（有 `sizes_pt` 的设 `.size(px(..))`）；`Leaf(slot)` 是 `native("term.surface").prop("slot", json!(slot.0)).flex_1()`。
  - **spike 待验证点（记入 Task 8）**：nsh 的 `spawn` 是否会被另一线程的 `Waker` 唤醒。若 Step 7 的人工检查里「交换两栏」快捷键不生效，改为 `set_interval(Duration::from_millis(50), ..)` 轮询 `CURRENT_LAYOUT` 的版本号，并把现象写进 docs/06。
- **`term.surface` 工厂（UI 线程）**：分配 `ContainerId`，创建平台容器，`registry.container_created`；返回的组件在 `set_prop("slot", v)` 里调 `registry.container_slot(id, v.and_then(as_u64).map(|n| SlotId(n as u32)))`，在 `Drop` 里调 `registry.container_dropped(id)`。工厂、`set_prop`、`Drop` 都通过 `SHELL` 拿状态；拿不到（不应发生）就记日志并什么也不做。
- **快捷键第一道分发**：`mount_canvas` 给每个画布装 `raw_shortcut_fallback`：闭包按当前 `ShortcutTable` 调 `route_key(table, key, false)`（P0a 宿主没有组合输入状态），`Shell(id)` 时调用快捷键处理器并返回 `true`。
- **其余 `ShellHost` 方法**：`open_window` 返回 `main_window()`（`WindowHandle(0)`）并 `log::warn!` 说明 P0a 只有主窗口（副窗口见 Step 7 的人工检查项 8）；`focus_pane(w, PaneId(n))` 等同于对 `SlotId(n as u32)` 的画布 `request_focus`；`unmount_canvas` 调 `registry.unmount` 并 drop；`post_ui` 转给平台函数。

`nsh/macos.rs`：容器是一个普通的 `NSView`（`NSView::initWithFrame(mtm.alloc(), NSRect::ZERO)`）。`attach(AppKit(ptr))`：把指针还原成 `&NSView`，`setFrame(container.bounds())`，`setAutoresizingMask(NSViewWidthSizable | NSViewHeightSizable)`（nsh 用 `setFrame:` 调容器尺寸，子视图靠 autoresizing 跟随），`container.addSubview(child)`。`detach`：子视图的 `superview` 是本容器时 `removeFromSuperview()`。组件的 `view()` 返回容器。

- [ ] **Step 5: berth-app 组装两栏 spike**

`crates/berth-app/src/spike.rs`：

```rust
pub fn setup(shell: &berth_shell::nsh::NshShellHost);
```

- `GpuContext::new(&GpuOptions::platform_default())`：失败时 `berth_shell::nsh::set_status(&format!("GPU: {e}"))`（`nsh/mod.rs` 提供的 `pub fn set_status(text: &str)`，写入一个全局字符串并经同一通道唤醒根组件，侧栏显示它），然后返回，不 panic。成功时在 stdout 打印一行 `berth: gpu {backend:?} {name} software={software}`。
- 两个画布：`SlotId(1)` 初始色 `Rgba { r: 0.10, g: 0.30, b: 0.80, a: 1.0 }`（蓝），`SlotId(2)` 初始色 `Rgba { r: 0.80, g: 0.30, b: 0.10, a: 1.0 }`（橙）。每个画布：
  - 共享状态 `Rc<RefCell<Pane { slot, color, focused }>>`；
  - 输入处理器：`key` 打印 `berth: key slot={n} {code:?} mods={mods:?} text={text:?}`，`Char` 键把颜色的 r、g、b 轮换一位并返回 `true`；`focus` 打印 `berth: focus slot={n} {focused}` 并返回 `true`（有焦点的画面亮度乘 1.0，无焦点乘 0.6，方便目测焦点在哪栏）；
  - 重画回调：`let (size, scale) = sink.target_size(); sink.acquire(size, scale)`，`Skipped(..)` 时打印一次 `berth: skip slot={n} {reason:?}`（同一原因连续出现只打印一次；`Occluded` / `Timeout` 的补画由宿主视图负责，回调不用管），成功则 `encode_clear` + `queue.submit` + `present`，并调用 `smoke::presented(slot)`。
- 快捷键（`ShortcutTable::new(ShortcutStyle::current())`）：
  - `ShortcutId(1)` 交换两栏：macOS Cmd+K，其他 Ctrl+Shift+K → `apply_layout` 交替使用 `[1, 2]` 与 `[2, 1]` 两种顺序；
  - `ShortcutId(2)` 焦点切到另一栏：macOS Cmd+]，其他 Ctrl+Shift+] → `focus_pane`；
  - 处理器打印 `berth: shortcut {id:?}`。
- `shell.apply_layout(shell.main_window(), &Layout::two_panes(SlotId(1), SlotId(2)))`。

`crates/berth-app/src/smoke.rs`：

```rust
pub fn presented(slot: SlotId);               // 记录该 slot 至少成功上屏过一帧（AtomicU32 位图）
pub fn start_watchdog(slots: &[SlotId], timeout: std::time::Duration);
```

`start_watchdog` 起一个线程，每 100 ms 查一次位图：所有 slot 都上屏过 → 打印 `berth: smoke ok` 并 `std::process::exit(0)`；超时 → 打印 `berth: smoke timeout; presented={bitmap:#b}` 并 `exit(1)`。`main.rs`：参数含 `--smoke` 时在 `run` 之前 `start_watchdog(&[SlotId(1), SlotId(2)], Duration::from_secs(30))`；`env_logger::init()`；`berth_shell::nsh::run(WindowSpec { title: "Berth spike".into(), size_pt: (1200, 800) }, berth_app::spike::setup)`（`berth-app` 加一个 `src/lib.rs` 导出 `spike` 与 `smoke`，便于 Task 7 复用）。

- [ ] **Step 6: macOS 冒烟**

Run: `cargo run -p berth-app -- --smoke`
Expected: stdout 依次有 `berth: gpu Metal …`，以及 `berth: smoke ok`；退出码 0，耗时数秒。若输出 `berth: skip slot=… Occluded` 后超时：窗口不在当前桌面（见 Task 1 Step 5），切到普通桌面重跑；这不是失败，但要记进 docs/06。

- [ ] **Step 7（人工）: Mac 真机检查清单**

逐项在 Mac 上做，结果（通过 / 不通过 + 现象）写进 `docs/spike-report.md` 的 G1 一节草稿（Task 8 定稿）：

1. 窗口出现：侧栏 `Berth`，右侧蓝、橙两栏，中间有可拖动的分隔条。
2. 拖动窗口边缘与分隔条：两栏颜色始终铺满，不拉伸、不闪黑；松手后尺寸正确（docs/06 第 9 节第 1 题）。快速拖动时记录是否出现一帧的错位（nsh 等 engine 最多 16 ms）。
3. 点击某栏：该栏变亮、另一栏变暗；终端输出 `berth: focus …`。点击侧栏后，记录焦点是否被 nsh 拿走（源码推断会拿走）。
4. 在有焦点的栏里打字母：颜色轮换，`berth: key …` 正确报出键位与文字；Esc、Tab、方向键、Ctrl+C、Option+字母都送到画布（打印出来，不被 nsh 吃掉）。
5. Cmd+K 交换两栏：颜色跟着画布走（蓝橙互换位置），不黑屏、不 panic；Cmd+] 切换焦点。若 Cmd+K 无效，按 Step 4 的「spike 待验证点」改为轮询。
6. 把窗口拖到 1x 外接屏再拖回 Retina：画面清晰、无模糊（`contentsScale` 跟随）；没有外接屏则记「待验证」。
7. 最小化再恢复、切到别的 Space 再切回：画面恢复，不 panic。
8. 副窗口（docs/06 第 9 节第 8 题）：本计划不实现，记「未验证，S1b」。

- [ ] **Step 8: 提交**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
git add crates Cargo.lock
git commit -m "feat(host-macos): CAMetalLayer 画布嵌入 nsh，两栏纯色 spike 与冒烟"
```

---

### Task 5: Windows 宿主视图（子 HWND + DX12）

**Files:**
- Create: `crates/berth-host-windows/Cargo.toml`、`src/lib.rs`、`src/keymap.rs`、`src/window.rs`、`tests/keymap.rs`
- Create: `crates/berth-shell/src/nsh/windows.rs`；Modify: `crates/berth-app/src/spike.rs`（按平台选 `new_canvas`）

**Interfaces:**
- Consumes: Task 2、3、4 的全部接口
- Produces：
  - `berth_host_windows::keymap::map_vk(vk: u16, mods: Mods, text: Option<String>) -> Option<KeyInput>`（纯函数，全平台编译）：`VK_RETURN 0x0D` Enter、`VK_TAB 0x09`、`VK_BACK 0x08`、`VK_ESCAPE 0x1B`、`VK_LEFT 0x25`、`VK_UP 0x26`、`VK_RIGHT 0x27`、`VK_DOWN 0x28`、`VK_HOME 0x24`、`VK_END 0x23`、`VK_PRIOR 0x21` PageUp、`VK_NEXT 0x22` PageDown、`VK_INSERT 0x2D`、`VK_DELETE 0x2E`、`VK_F1 0x70`…`VK_F12 0x7B`；`'A'..='Z'`（0x41–0x5A）→ 小写 `Char`，`'0'..='9'` → `Char`；`VK_OEM_6 0xDD` → `Char(']')`、`VK_OEM_4 0xDB` → `Char('[')`；修饰键本身（`VK_SHIFT`、`VK_CONTROL`、`VK_MENU`、`VK_LWIN`、`VK_RWIN`）→ `None`；其余 → `Other(vk as u32)`
  - `berth_host_windows::new_canvas(gpu: Rc<GpuContext>) -> Result<Box<dyn CanvasHost>, GpuError>`（仅 Windows；必须在 `nsh-ui` 线程上调用，即 `setup` 里）
  - `berth_shell::nsh::post_ui` 的 Windows 实现
- 与设计文档的差异：DComp visual 路线（无 airspace）不做，P0a 用子 HWND（docs/06 第 3.1 节的 v1 方案）
- 未实现 / 留到计划 4：IMM32；`WM_CHAR` 只用来补 `text`（见下）

- [ ] **Step 1: 写失败的键位测试**

`crates/berth-host-windows/tests/keymap.rs`：

```rust
use berth_host_windows::keymap::map_vk;
use berth_shell::keys::{KeyCode, Mods};

#[test]
fn letters_are_lowercase() {
    let k = map_vk(0x54, Mods { shift: true, ctrl: true, ..Mods::default() }, None).unwrap();
    assert_eq!(k.code, KeyCode::Char('t'));
    assert!(k.mods.ctrl && k.mods.shift);
}

#[test]
fn special_keys() {
    for (vk, expect) in [(0x0D, KeyCode::Enter), (0x09, KeyCode::Tab), (0x1B, KeyCode::Escape), (0x25, KeyCode::Left), (0x2E, KeyCode::Delete), (0x70, KeyCode::F(1)), (0x7B, KeyCode::F(12)), (0xDD, KeyCode::Char(']'))] {
        assert_eq!(map_vk(vk, Mods::default(), None).unwrap().code, expect, "vk {vk:#x}");
    }
}

#[test]
fn modifier_keys_alone_are_ignored() {
    for vk in [0x10, 0x11, 0x12, 0x5B, 0x5C] {
        assert_eq!(map_vk(vk, Mods::default(), None), None, "vk {vk:#x}");
    }
}

#[test]
fn unknown_keys_are_other() {
    assert_eq!(map_vk(0xAD, Mods::default(), None).unwrap().code, KeyCode::Other(0xAD));
}
```

Run: `cargo test -p berth-host-windows`
Expected: 先编译失败；实现 `keymap.rs` 后 4 个 PASS（这些测试在 macOS / Linux 上也运行）。

- [ ] **Step 2: 实现子 HWND 画布 `window.rs`（未在 Windows 上运行，以 CI 与虚拟机为准）**

依赖（Windows 目标）：`windows-sys`、`wgpu`。要点（依据 docs/06 Task 1 核对表与 Windows 调研）：

- 窗口类 `BerthCanvas`：`RegisterClassExW`，`style = CS_OWNDC`，`hbrBackground = 0`（不要背景刷，避免 GDI 擦除闪烁）。只注册一次（`std::sync::Once`）。
- `new_canvas` 在调用线程（`nsh-ui`）上 `CreateWindowExW(0, "BerthCanvas", "", WS_POPUP, 0, 0, 1, 1, 0, 0, hinstance, null)`：**隐藏的顶层 `WS_POPUP`、不带 `WS_VISIBLE`**。之后由 Berth 自己的容器（Step 3）改成子窗口。状态 `Box<CanvasShared>` 的指针存进 `GWLP_USERDATA`，`Drop` 里清掉并 `DestroyWindow`（nsh 只隐藏、从不销毁 HWND）。
- surface：`RawWindowHandle::Win32(Win32WindowHandle::new(NonZeroIsize::new(hwnd as isize)))`，`SurfaceTargetUnsafe::RawHandle { raw_display_handle: None, raw_window_handle }`。
- 窗口过程：
  - `WM_ERASEBKGND` → 返回 1；`WM_PAINT` → `BeginPaint` / `EndPaint` 后 redraw；
  - `WM_SIZE` → 像素尺寸取 `LOWORD/HIWORD(lparam)`，缩放 `GetDpiForWindow(hwnd) as f64 / 96.0`，`set_target_size` 后 redraw；
  - `WM_DPICHANGED_AFTERPARENT` → 同上（nsh 不处理它）；
  - `WM_LBUTTONDOWN` → `SetFocus(hwnd)`；`WM_SETFOCUS` / `WM_KILLFOCUS` → `handler.focus(..)`，返回 `true` 时 redraw；
  - `WM_KEYDOWN` / `WM_SYSKEYDOWN` → 修饰键用 `GetKeyState(VK_SHIFT / VK_CONTROL / VK_MENU / VK_LWIN|VK_RWIN) < 0`；`text` 用 `PeekMessageW(PM_NOREMOVE)` 看紧随的 `WM_CHAR` / `WM_SYSCHAR` 取文字（不取走）；`map_vk` → 快捷键回调 → 返回 `true` 时把紧随的 `WM_CHAR` 用 `PeekMessageW(PM_REMOVE)` 吃掉；否则 `handler.key`；**`WM_SYSKEYDOWN` 处理后不交给 `DefWindowProcW`**，否则 Alt 会激活菜单（Alt+F4 例外：交给 `DefWindowProcW`）；
  - `WM_CHAR` → P0a 不单独处理，返回 0；
  - 其他 → `DefWindowProcW`。
- `request_focus` → `SetFocus(hwnd)`；`native_view` → `NativeView::Win32(hwnd)`。
- 窗口重新激活时 nsh 把焦点给主窗口（核对表）：P0a 记录现象，不修（人工检查第 4 项）。

- [ ] **Step 3: 实现 Windows 容器 `nsh/windows.rs`（未在 Windows 上运行）**

- `NativeComponent::window()` 只在创建后被问一次，所以容器必须在工厂里就有 HWND：容器类 `BerthSlot`（无背景刷，`WM_ERASEBKGND` 返回 1），同样以隐藏 `WS_POPUP` 创建，返回 `Some(HWND(hwnd as *mut c_void))`（类型取自 `nsh_platform_windows::windows::Win32::Foundation::HWND`，即 windows 0.62）。nsh 会把它改成 `WS_CHILD` 并按布局 `SetWindowPos`。
- 容器 `WM_SIZE` → 把挂着的画布 `SetWindowPos(child, 0, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE)` 铺满。
- `attach(Win32(child))`：`SetWindowLongPtrW(child, GWL_STYLE, (style & !WS_POPUP) | WS_CHILD | WS_CLIPSIBLINGS | WS_VISIBLE)`，`SetParent(child, container)`，按容器客户区铺满。
- `detach`：子窗口的父窗口是本容器时，`ShowWindow(child, SW_HIDE)`，`SetParent(child, parking)`；`parking` 是 `NshShellHost` 第一次需要时创建的隐藏 `WS_POPUP`（子窗口必须一直有父窗口才能保留 `WS_CHILD`）。
- 容器组件的 `Drop`：`registry.container_dropped` 之后 `DestroyWindow(container)`（nsh 不销毁它）。
- `post_ui`：`NshShellHost` 在 `nsh-ui` 线程上创建一个 message-only 窗口（`HWND_MESSAGE` 父窗口，类 `BerthPost`）；`post_ui(f)` 把 `Box<Box<dyn FnOnce() + Send>>` 转成指针，`PostMessageW(post_hwnd, WM_APP + 1, 0, ptr)`；窗口过程收到后还原并调用。`post_hwnd` 存在 `static POST_HWND: AtomicIsize`，任意线程可读。

- [ ] **Step 4: 本机交叉检查**

Run: `rustup target add x86_64-pc-windows-msvc --toolchain 1.100.0 && cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
Expected: 无警告（类型检查不需要 MSVC 链接器）。nsh 的 Windows 依赖若在 macOS 上做类型检查失败（例如某个 build script 只能在 Windows 上跑），记下错误并跳过本步，以 CI 为准。

- [ ] **Step 5: 提交**

```bash
git add crates Cargo.lock
git commit -m "feat(host-windows): 子 HWND + DX12 画布嵌入 nsh"
```

---

### Task 6: Linux 宿主视图（GtkWidget + 回读纹理）

**Files:**
- Create: `crates/berth-host-linux/Cargo.toml`、`src/lib.rs`、`src/keymap.rs`、`src/widget.rs`、`tests/keymap.rs`
- Create: `crates/berth-shell/src/nsh/linux.rs`；Modify: `crates/berth-app/src/spike.rs`
- Modify: `crates/berth-render/src/readback.rs`（追加 `ReadbackSink`）、`crates/berth-render/tests/readback.rs`

**Interfaces:**
- Consumes: Task 2、3、4 的全部接口
- Produces：
  - `berth_host_linux::keymap::map_keyval(keyval: u32, mods: Mods, text: Option<String>) -> Option<KeyInput>`（纯函数，全平台编译；`keyval` 是 X keysym）：`0xff0d` Enter、`0xff8d` KP_Enter → Enter、`0xff09` Tab、`0xfe20` ISO_Left_Tab → Tab（Shift+Tab 时 GTK 报这个）、`0xff08` Backspace、`0xff1b` Escape、`0xff51`–`0xff54` Left / Up / Right / Down、`0xff50` Home、`0xff57` End、`0xff55` PageUp、`0xff56` PageDown、`0xff63` Insert、`0xffff` Delete、`0xffbe`–`0xffc9` F1–F12；`0x20..=0x7e` → `Char`（字母转小写）；修饰键 keysym（`0xffe1`–`0xffee`、`0xfe03` ISO_Level3_Shift）→ `None`；其余 → `Other(keyval)`
  - `berth_render::readback::ReadbackSink`：实现 `FrameSink`；`acquire` 在尺寸变化时重建 `Readback`，返回 `FrameTarget::offscreen(..)`；`present` 调 `Readback::submit`（返回 `false` 时计为 `Skipped(Busy)`，不计 present）；新增 `pub fn take_frame(&mut self) -> Option<CpuFrame>` 与 `pub fn pending(&self) -> bool`；`presented()` 计的是 `take_frame` 成功交出的帧数
  - `berth_host_linux::new_canvas(gpu: Rc<GpuContext>) -> Result<Box<dyn CanvasHost>, GpuError>`（仅 Linux；主线程）
- 与设计文档的差异：无（docs/05 第 6 节的 P0–P1 方案）
- 未实现 / 留到计划 4 或 P2：`GtkIMMulticontext`（计划 4）；dmabuf 与 `GtkGLArea`（P2）

- [ ] **Step 1: 写失败的测试**

`crates/berth-host-linux/tests/keymap.rs`：

```rust
use berth_host_linux::keymap::map_keyval;
use berth_shell::keys::{KeyCode, Mods};

#[test]
fn ascii_letters_are_lowercase() {
    let k = map_keyval(0x54, Mods { shift: true, ctrl: true, ..Mods::default() }, Some("T".into())).unwrap();
    assert_eq!(k.code, KeyCode::Char('t'));
}

#[test]
fn special_keys() {
    for (kv, expect) in [(0xff0d, KeyCode::Enter), (0xff8d, KeyCode::Enter), (0xfe20, KeyCode::Tab), (0xff1b, KeyCode::Escape), (0xff52, KeyCode::Up), (0xffff, KeyCode::Delete), (0xffbe, KeyCode::F(1)), (0xffc9, KeyCode::F(12)), (0x5d, KeyCode::Char(']'))] {
        assert_eq!(map_keyval(kv, Mods::default(), None).unwrap().code, expect, "keyval {kv:#x}");
    }
}

#[test]
fn modifier_keysyms_are_ignored() {
    for kv in [0xffe1, 0xffe3, 0xffe9, 0xffeb, 0xfe03] {
        assert_eq!(map_keyval(kv, Mods::default(), None), None, "keyval {kv:#x}");
    }
}
```

`crates/berth-render/tests/readback.rs` 追加：

```rust
#[test]
fn readback_sink_delivers_presented_frames() {
    use berth_render::readback::ReadbackSink;
    use berth_render::sink::FrameSink;
    let Some(gpu) = gpu() else { return };
    let gpu = std::rc::Rc::new(gpu);
    let mut sink = ReadbackSink::new(gpu.clone());
    let frame = sink.acquire((40, 30), 1.0).expect("frame");
    let enc = encode_clear(&gpu, &frame.view, Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
    gpu.queue.submit([enc.finish()]);
    sink.present(frame);
    assert!(sink.pending());
    let mut got = None;
    for _ in 0..200 {
        if let Some(f) = sink.take_frame() {
            got = Some(f);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let f = got.expect("a frame within 1 s");
    assert_eq!((f.width, f.height), (40, 30));
    assert_eq!(f.pixel(39, 29), [0, 0, 255, 255]);
    assert_eq!(sink.presented(), 1);
}
```

`ReadbackSink::present` 需要在 `submit` 之前把颜色写进目标纹理：上面的测试先单独提交清屏命令，再 `present`（`present` 内部用一个空 encoder 只做拷贝）；这就是 `ReadbackSink` 的使用约定，写进它的文档注释。

Run: `cargo test -p berth-host-linux -p berth-render`
Expected: 编译失败。

- [ ] **Step 2: 实现 `keymap.rs` 与 `ReadbackSink`，测试通过**

Run: `cargo test -p berth-host-linux -p berth-render`
Expected: host-linux 3 个、render 8 个 PASS（macOS 上也运行）。

- [ ] **Step 3: 实现画布控件 `widget.rs`（未在 Linux 上运行，以 CI 与虚拟机为准）**

依赖（Linux 目标）：`nsh-platform-linux`（取它再导出的 `gtk4`，与 nsh 同一版本）、`wgpu`。要点（依据核对表与 Linux 调研）：

- 子类化 `gtk::Widget` 为 `BerthCanvasWidget`（`glib::wrapper!` + `#[glib::object_subclass]`），持有 `RefCell<Option<gdk::MemoryTexture>>` 与共享状态。
  - `measure` 返回 `(0, 0, -1, -1)`（nsh 忽略最小尺寸，最小值必须是 0）；
  - `size_allocate(w, h, _)`：缩放 `self.native().and_then(|n| n.surface()).map_or(self.scale_factor() as f64, |s| s.scale())`，像素尺寸 `round(w × scale)` × `round(h × scale)`，`set_target_size` 后 redraw；
  - `snapshot`：有纹理时 `snapshot.append_texture(&tex, &graphene::Rect::new(0.0, 0.0, w as f32, h as f32))`（逻辑尺寸，GTK 负责按缩放采样）；
  - `realize` 之后连接 `surface.connect_scale_notify` → redraw（分数缩放变化）。
- 构造时：`set_focusable(true)`、`set_can_focus(true)`；`GestureClick`（`connect_pressed` → `grab_focus()`）；`EventControllerFocus`（enter / leave → `handler.focus`）；`EventControllerKey`（`connect_key_pressed(keyval, _, state)`：`Mods` 由 `state` 的 `SHIFT_MASK`、`CONTROL_MASK`、`ALT_MASK`、`SUPER_MASK | META_MASK` 得出，`text` 取 `keyval.to_unicode()`（控制字符为 `None`）；`map_keyval(keyval.into_glib(), ..)` → 快捷键回调 → `handler.key`；处理了返回 `glib::Propagation::Stop`，否则 `Proceed`）。
- 交付：redraw 回调里 `acquire` / 清屏 / `present` 之后，若 `sink.pending()`，确保有一个 `add_tick_callback` 在跑：每帧 `take_frame()`，拿到就 `gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8Premultiplied, &glib::Bytes::from_owned(frame.pixels), frame.stride as usize)`，存起来并 `queue_draw()`；不再 pending 时返回 `ControlFlow::Break` 停掉 tick（空闲 0 帧）。
- 回读耗时：`take_frame` 到 `MemoryTexture::new` 之间计时，每 60 帧打印一次 `berth: readback {w}x{h} avg={ms:.2}ms max={ms:.2}ms`（docs/06 第 9 节第 4 题要的拷贝耗时）。
- `native_view` → `NativeView::Gtk(NonNull::new(widget.as_ptr() as *mut c_void))`（`glib::translate::ToGlibPtr`）；`request_focus` → `grab_focus()`。

- [ ] **Step 4: 实现 Linux 容器 `nsh/linux.rs`（未在 Linux 上运行）**

- 容器是 `gtk::Box::new(gtk::Orientation::Horizontal, 0)`；组件的 `widget()` 返回它。
- `attach(Gtk(ptr))`：用 `glib::translate::from_glib_none(ptr as *mut gtk::ffi::GtkWidget)` 还原 `gtk::Widget`；若它已有父控件且不是本容器，先 `unparent()`；然后 `set_hexpand(true)`、`set_vexpand(true)`、`container.append(&child)`。
- `detach`：子控件的父控件是本容器时 `container.remove(&child)`。画布控件的所有权：`new_canvas` 返回的 `LinuxCanvas` 持有一份强引用（`gtk::Widget` 是引用计数的），所以从容器里移除不会销毁它。
- `post_ui`：`gtk4::glib::MainContext::default().invoke(move || f())`。

- [ ] **Step 5: 提交**

```bash
git add crates Cargo.lock
git commit -m "feat(host-linux): GtkWidget + 回读纹理画布嵌入 nsh"
```

---

### Task 7: 三平台 CI 冒烟

**Files:**
- Modify: `.github/workflows/ci.yml`（`test` 作业末尾追加三步）

**Interfaces:**
- Consumes: Task 4 的 `berth-app --smoke`（退出码 0 = 两栏都至少上屏过一帧）
- Produces: CI 的「宿主视图冒烟」（规格 2.7）

- [ ] **Step 1: 追加冒烟步骤**

`.github/workflows/ci.yml` 的 `test` 作业，在 `Test` 步骤之后追加：

```yaml
      - name: Smoke (macOS)
        if: runner.os == 'macOS'
        run: cargo run -p berth-app --locked -- --smoke
      - name: Smoke (Linux, Xvfb)
        if: runner.os == 'Linux'
        run: dbus-run-session -- xvfb-run -a -s '-screen 0 1280x1024x24' cargo run -p berth-app --locked -- --smoke
        env:
          GDK_BACKEND: x11
      - name: Smoke (Windows)
        if: runner.os == 'Windows'
        run: cargo run -p berth-app --locked -- --smoke
```

- [ ] **Step 2: 跑 CI**

```bash
git add .github/workflows/ci.yml
git commit -m "ci: 三平台宿主视图冒烟"
git push
gh workflow run ci --ref main && sleep 5 && gh run watch "$(gh run list -w ci -L 1 --json databaseId -q '.[0].databaseId')" --exit-status
```

Expected: 四个作业成功，三个冒烟步骤的日志里都有 `berth: smoke ok`，并有一行 `berth: gpu …`（记下各平台拿到的后端与是否软件适配器，写进 spike-report）。

排查（结论都写进 spike-report，不靠关掉检查来过）：
- **macOS**：GPU 测试报 `NoAdapter` → runner 没有 Metal（规格 2.9 的待决项）；macOS 作业设 `BERTH_ALLOW_NO_GPU: "1"`，冒烟改为本机必跑，写进 PR 模板。冒烟超时且日志里是 `skip … Occluded` → runner 的窗口不可见，同样改为本机必跑。
- **Linux**：`berth: gpu` 报 `NoAdapter` → 检查 `mesa-vulkan-drivers`、`libegl-mesa0` 是否装上，`WGPU_BACKEND=vulkan` 重试一次看是否是 GL / EGL 的问题。GTK 报 `Failed to open display` → `xvfb-run` 没包住命令。
- **Windows**：冒烟超时且没有 `berth: gpu` 行 → `nsh-ui` 线程上的 `setup` 没有执行，查 `set_components` 钩子；有 `gpu` 行但没有 `smoke ok` → 子 HWND 尺寸为 0（容器 `WM_SIZE` 没把尺寸传给画布）或 DX12 取帧失败，日志里的 `skip` 原因会说明。软件适配器（WARP）属正常。

---

### Task 8（人工）: 虚拟机验证与 G1 结论

**Files:**
- Create: `docs/spike-report.md`（G1 一节；其余小节由计划 4 补齐）
- Modify: `docs/06-shell-nsh.md`（第 3 节状态表、第 9 节逐题结论）

**前置（人工，规格 2.5.1「虚拟机环境的搭建属于 M0」）：** Windows 11 on ARM 虚拟机里装 x64 的 Rust 工具链（`rustup toolchain install 1.100.0-x86_64-pc-windows-msvc`）与 Visual Studio Build Tools；Linux aarch64 虚拟机（GNOME Wayland，另装一个 X11 会话）里装 `libgtk-4-dev` 与 Mesa。

- [ ] **Step 1: Windows 虚拟机检查**

在虚拟机里 `cargo run -p berth-app --target x86_64-pc-windows-msvc`，按 Task 4 Step 7 的清单逐项检查，另加：
1. 拖动分隔条与窗口时子 HWND 跟随，不残留、不错位（docs/06 第 9 节第 2 题）；记录是否有一帧延迟（nsh 在 present 之后才 `SetWindowPos`）。
2. 子窗口有焦点时按 Ctrl+Shift+K：交换两栏（第一道分发生效，nsh 看不到这些键）；Alt+F4 仍能关窗口。
3. Alt+Tab 切走再切回：记录焦点是否回到画布（源码推断：回到 nsh 主窗口，画布收不到键）。
4. `berth: gpu` 那一行：DX12 硬件适配器还是 WARP。
5. airspace（docs/06 第 9 节第 3 题）：P0a 没有 nsh 弹层，记「未验证，S1b」。

- [ ] **Step 2: Linux 虚拟机检查**

分别在 GNOME Wayland 与 X11 会话里 `cargo run -p berth-app`，按 Task 4 Step 7 的清单逐项检查，另加：
1. `berth: readback … avg=… max=…`：记录两种会话下 1200×800 窗口一栏的回读耗时（标「待 P0b」）。
2. 分数缩放（设置里改成 125%）：画面不糊（docs/06 第 9 节第 4 题的「分数缩放下是否清晰」）。
3. 点击侧栏：记录画布是否仍保留焦点（源码推断：nsh 不会拿走）。

- [ ] **Step 3: 写 G1 结论**

`docs/spike-report.md` 新建，G1 一节对三平台各写一张表：每一行是 Task 4 Step 7 清单与本 Task 的附加项，状态只用「已确认」「不支持」「待 P0b」（规格 2.8：虚拟机证明不了的一律「待 P0b」），附现象与日志摘录。末尾写 G1 决策：每个平台「嵌入能否工作」的结论；任何需要改 nsh 才能做到的项，记为 fork 补丁或上游 PR，并按 docs/06 第 4.1 节的触发条件判断是否启动该平台的退路（规格 2.8 第 1 条）。同时把 docs/06 第 3 节状态表、第 9 节各题的状态改成实测结论。Windows 若遇到持有进程脱离不了 Job Object 一类问题不在本计划范围，不写。

- [ ] **Step 4: 提交**

```bash
git add docs/spike-report.md docs/06-shell-nsh.md
git commit -m "docs: G1 三平台嵌入结论"
```

---

## 计划 2 完成标准

1. Task 1–7 的自动化检查全部通过：本地 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`；手动触发的 CI 四个作业全绿，三个冒烟步骤输出 `berth: smoke ok`（或按 Task 7 的排查改为「本机必跑」并写明原因）。
2. Task 4 Step 7 的 Mac 真机清单、Task 8 的两台虚拟机检查都有记录。
3. `docs/spike-report.md` 的 G1 一节给出三平台「嵌入能否工作」的结论；docs/06 第 3、9 节按实测更新。
4. 依赖图里没有 `deny.toml` 禁止的 crate，nsh 的全部 crate 都是 `default-features = false`。
