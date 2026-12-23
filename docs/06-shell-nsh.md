# 06 外壳：nsh 的嵌入、三平台状态与 `ShellHost`

状态：设计 + 调研结论。调研对象是 nsh（<https://github.com/longbridge/nsh>，文档 <https://nsh.dev>），依据是官方文档（native-components、linux、windows 三页）和 2026-12-06 的 main 分支源码。nsh 建仓于 2026-10-14，到调研日约 7 周，v0.8.1 发布于 2026-12-04，**API 每周在变**（已确认）；实施前必须对着当时的版本重新核对本页每一项。2026-12-07 已对 v0.8.1（git rev `d2a7621`，Berth 固定的版本）源码核对第 2、3 节，结论见第 2.1 节。

标注：**已确认** = 文档或源码里直接看到；**待验证** = 源码推断或需要 spike；**不支持** = 文档或源码表明做不到。

## 1. nsh 是什么，采用的范围

| 项 | 内容 |
|---|---|
| 定位 | 跨平台原生 UI 框架：每个平台挂系统控件，不是统一的 GPU 场景图（已确认） |
| 桌面后端 | macOS：AppKit（macOS 14+）；Linux：GTK 4.14+ 与 Pango；Windows：Win32 窗口 + Direct2D/DirectWrite 自绘全部视图（Windows 10 1809+），网页用 WebView2；另有 iOS、Android、Web、TUI、GPUI 后端（已确认；Berth 不用 Web、GPUI） |
| 技术栈 | Rust 核心（信号、flex/grid 布局）；界面可用 TSX（QuickJS）或纯 Rust 写；**Berth 用纯 Rust，不用 TSX**（设计，类型可与 daemon 协议共享） |
| 许可证 | Apache-2.0。已核对（2026-12-06）：仓库根 `Cargo.toml` 写明 `license = "Apache-2.0"`，根目录有 `LICENSE-APACHE`；GitHub 的许可证字段显示 NOASSERTION，很可能只是因为该文件在标准文本之前多了一段版权声明、自动识别不出来。按 Apache-2.0 使用并 vendor（保留许可证文件），vendor 时逐 crate 复核 `license` 字段；向上游提 issue 让它可被自动识别是可选项（[13](13-risks.md) Q6） |
| 文档列出的缺口 | Windows：UIA 不暴露 alert 与 toast；文本输入用 nsh 自己的编辑器 + IMM32（不是 TSF）。Linux：无障碍分组与自定义动作缺失；Ctrl+Q、F11 不能绑定；提交输入法组合的 Return 不会提交输入框（已确认） |
| 在 Berth 里的范围 | 窗口、分屏容器、侧栏、设置、Review 文件树与评论、Chat 卡片、菜单、托盘。**终端和 diff 正文不用 nsh 的 Canvas、Shader、GPU view。** |

不用 nsh 画终端的原因（已确认）：没有终端或字符网格元素；Canvas 是录制 2D 指令再回放，扛不住每帧几千个字形；Shader 元素的画面比显示晚 1–2 个显示帧；Linux 上 nsh 的 GPU view 是 wgpu 渲染后每帧回读成 `GdkMemoryTexture`（源码 `nsh-platform-linux/src/gpu.rs`），多一次 CPU 拷贝。

## 2. `NativeComponent`：三平台的接口（已确认）

```rust
// macOS（nsh_platform_macos）
impl NativeComponent for TermSurface {
    fn view(&self) -> Retained<NSView>;                         // 铺满 nsh 布局出的容器
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>);
    fn command(&mut self, name: &str, args: &JsonValue);
}

// Linux（nsh_platform_linux）
impl NativeComponent for TermSurface {
    fn widget(&self) -> gtk::Widget;                            // 铺满容器
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>);
    fn command(&mut self, name: &str, args: &JsonValue);
}

// Windows（nsh_platform_windows）——三种互斥的挂法
impl NativeComponent for TermSurface {
    fn window(&self) -> Option<HWND>;                           // 子 HWND：nsh 改成 WS_CHILD 并 SetParent，随视图移动、裁剪、隐藏
    fn draw(&self, dc: &ID2D1DeviceContext, size: (f32, f32));  // 用 nsh 的 Direct2D 上下文画（不适合 GPU 终端）
    fn composed(&self) -> bool;                                 // DComp visual 路线
    fn visual(&mut self, device: &IDCompositionDesktopDevice) -> Option<IDCompositionVisual2>;
    fn placed(&mut self, at: Option<Placement>);
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>);
    fn wheel(&mut self, e: &Wheel) -> bool;                     // draw/visual 路线可收滚轮与指针
    fn hit(&self, x: f32, y: f32, size: (f32, f32)) -> bool;
    fn pointer(&mut self, e: &Pointer) -> bool;
}
```

注册：`AppView::register_component("term.surface", factory)`（必须在 `AppView::load` 之前）；应用自己的 crate 里用 `#[native_components(<platform>)]` 注册，**但只有 nsh CLI 生成的宿主会调用它，`cargo run` 启动时不生效**，此时用 `AppOptions.components` 或 `set_components(fn(&Components))`（已确认，v0.8.1 源码）。`ComponentContext::emit`、`set_size` 在 Linux、Windows 上可跨线程调用。

### 2.1 v0.8.1 源码核对（2026-12-07）

文件与行号相对于 nsh 仓库 `crates/`。

| 项 | 核对结果 |
|---|---|
| 组件注册 | `cargo run` 启动时 `#[native_components(<平台>)]` 不生效（只有 nsh CLI 生成的宿主调用它）；用 `AppOptions.components` 或 `set_components(fn(&Components))`，后者的钩子在每个 `AppView` 创建时于 UI 线程调用（三平台 `app.rs`） |
| 主窗口显示 | `run_app` 创建的宿主窗口不自己显示（`WindowLaunch::visible_at_launch()` 恒为 `false`，`nsh-core/src/desktop/window.rs:767`）；纯 Rust 应用的根组件必须用 `window().id("main").content(..)` 声明主窗口，否则窗口一直不可见（macOS 原型实测） |
| `NativeComponent`（三平台） | 工厂 `Rc<dyn Fn(ComponentContext) -> Box<dyn NativeComponent>>`；没有尺寸回调、没有 destroy 钩子，资源在 `Drop` 里释放；属性在创建后立即逐个送达 |
| 首帧时机 | 原生组件在主窗口显示之前就被创建并布局，那时 wgpu 取帧是 `Occluded`；窗口显示后 nsh 不会触发任何回调，画布必须自己补画（macOS 原型实测） |
| macOS 尺寸 | nsh 直接 `setFrame:` 宿主 NSView，无 autoresizing；窗口 resize 时主线程最多等 engine 16 ms，错过则晚一帧（`nsh-platform-macos/src/surface.rs`） |
| macOS 焦点 | 本地事件监听先跑快捷键表；第一响应者是 NSTextInputClient 且 `hasMarkedText` 时整张表跳过（`keymap.rs` `composing()`）。非 nsh 视图为第一响应者时按「编辑中」处理：`When::Auto` 下只触发非编辑类组合键（Cmd/Ctrl+字母，a/c/v/x/y/z 除外；F 键）。点击 nsh 的其他区域时第一响应者可能回到 nsh 的根视图（源码推断） |
| Windows 线程 | UI 跑在 nsh 自建的 `nsh-ui` 线程，进程主线程只等待；进程经 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` 设为 Per-Monitor V2（无清单，`nsh-platform-windows/src/app.rs`） |
| Windows 子 HWND | `window()` 只在创建后问一次；nsh 去掉 `WS_POPUP`、加 `WS_CHILD \| WS_CLIPSIBLINGS` 并 `SetParent`；每帧 present 之后按像素矩形 `SetWindowPos`，被裁剪时 `SetWindowRgn`；**组件销毁时只隐藏不销毁 HWND**；`placed()` 只服务于 DComp 路线（`native.rs`） |
| Windows 键盘 | 子 HWND 有焦点时按键直接进它自己的窗口过程，nsh 的快捷键看不到；窗口重新激活时焦点回到 nsh 主窗口，不回子窗口 |
| Linux 嵌入与尺寸 | 宿主 `NshView` 在 `size_allocate` 里按视图框 `allocate` 我们的控件（最小尺寸被忽略）；窗口 resize 不等 engine，至少晚一帧（`nsh-platform-linux/src/view.rs`、`surface.rs`） |
| Linux 键盘 | 窗口级 capture 阶段的 `EventControllerKey` 与 `ShortcutController` 先于我们的控件；`keymap.rs` 没有预编辑检查；焦点不在 `NshView` 上时按「编辑中」处理；nsh 不会在点击别处时拿走自研控件的焦点 |
| Linux GPU 视图 | nsh 自己的 GPU view 是离屏 `Rgba8Unorm` + 两个 `MAP_READ` 回读缓冲 + `GdkMemoryTexture(R8g8b8a8Premultiplied)`，后端顺序先 GL 再 PRIMARY（nsh 源码注释：Mesa 上 Vulkan 回读 8–17 ms、GL 0.2 ms） |
| 分屏 | nsh-base 有 `h_resizable()` / `v_resizable()` / `resizable_panel()` |
| 依赖 | 所有 nsh crate 的 `license` 都是 `Apache-2.0`；`vte` 只经 nsh-base 的 `term` feature 引入，Berth 一律 `default-features = false` |

## 3. 三平台状态总表

| 环节 | macOS（AppKit） | Windows（Win32 + Direct2D） | Linux（GTK 4.14+） |
|---|---|---|---|
| 嵌入自定义视图 | **已确认** | **已确认**（子 HWND / DComp visual / Direct2D 三种） | **已确认**（`gtk::Widget`） |
| wgpu surface | **已确认**：CAMetalLayer → `CoreAnimationLayer` | **已确认**（机制）：子 HWND → Win32 句柄建 DX12 surface；DComp 路线 `CompositionVisual`（仅 DX12） | **不支持直连**：GTK4 不给控件原生窗口。P0–P1 用离屏 + 回读纹理；P2 评估 dmabuf 与 `GtkGLArea`（P2 评估，[05](05-renderer.md) 第 6 节） |
| 键盘焦点 | **已确认**：视图成为 first responder 后，nsh 对非 nsh 的 first responder 不生成自己的 KeyEvent | **已确认**（机制）：子 HWND 拿到 Win32 焦点后 `WM_KEYDOWN` 直接分发给它；nsh 消息循环只做 `TranslateMessage`/`DispatchMessageW`（`surface.rs`） | **已确认**：控件 focusable + `grab_focus`；焦点不是 `NshView` 时 nsh 视为 editing |
| 外壳快捷键 | **已确认**：nsh 本地事件监听先跑快捷键表，命中就吃掉键 | **已确认**（v0.8.1 源码）：nsh 的表在它自己窗口的按键处理里匹配（`keymap.rs`），子 HWND 有焦点时看不到按键；终端视图必须自己做第一道分发 | **已确认**：窗口级 `ShortcutController`，capture 阶段先于焦点控件；焦点在托管控件上时只有 `in_text` 绑定会触发 |
| 组合输入时让路（类似 hasMarkedText） | **已确认**：第一响应者遵循 NSTextInputClient 且 `hasMarkedText` 为真时整张表跳过（`keymap.rs` 的 `composing()`），注释举例就是终端 | **不需要**（子 HWND 路线）：按键不经过 nsh；nsh 自己只对 `VK_PROCESSKEY` 跳过打字类绑定 | **不支持**（nsh 侧）：`keymap.rs` 没有预编辑检查。Berth 不受影响：快捷键不注册给 nsh，由画布第一道分发处理，有预编辑时跳过 |
| IME | **已确认**（P0a 真机：拼音、emoji 面板）：自研 NSTextInputClient | **已实现、未验证**：子 HWND 自己处理 IMM32（P0a 最小实现，CI 只证明编译；效果待虚拟机 / P0b），P4 换 TSF。draw 与 DComp 路线的 trait 只有滚轮和指针回调，没有键盘和 IME：**不支持** | **已确认**（机制）：挂 `GtkIMMulticontext`，由 GTK 处理 text-input-v3（Wayland）与 IBus/Fcitx5 模块（X11）；P0a 已实现，效果待虚拟机 / P0b |
| 层级 | **未验证，S1b**：P0a 没有弹层 | **已确认限制（airspace）**：子 HWND 盖在 nsh 画的所有内容上方，nsh 画在它上面的内容被挡住（文档原文）；DComp visual 路线没有这个问题 | **已确认**：纹理在 GTK 渲染树里，正常叠放 |
| DPI 与帧节奏 | **已确认**：`backingScaleFactor`、`NSView.displayLink` | **待 P0b**（P0a 虚拟机检查未做）：Per-Monitor V2 取决于 nsh 宿主清单；子窗口 `WM_DPICHANGED_AFTERPARENT` | **已确认**（API）：`gdk_surface_get_scale`、`add_tick_callback` |
| 无障碍 | **已确认**（P0a 真机）：自研视图报告 AXTextArea，VoiceOver 读出当前行 | **待 P0b**（推迟到 P1）：子 HWND 响应 `WM_GETOBJECT`；nsh 的 UIA 树是否串入子窗口待查 | **已确认**（API）：`GtkAccessible` + `GtkAccessibleText`（4.14） |
| 副窗口挂组件 | **未验证，S1b** | **未验证，S1b**：文档说组件移到另一窗口时 `visual()` 会用新窗口设备再调一次 | **未验证，S1b** |

### 3.1 结论

**「nsh 做跨平台外壳」成立，但三个平台的确定性不同：**

- macOS：嵌入、焦点、IME、live resize、无障碍都已在 P0a 真机确认（[spike-report](spike-report.md)）；弹层层级与副窗口在 S1b 验证。
- Windows：**嵌入已确认**，v1 用子 HWND，它自己收键盘和 IME；代价是 airspace。长期方案是给上游提 PR，让 DComp visual 组件也能收到键盘、IME 与 UIA，消除 airspace。
- Linux：**嵌 GtkWidget 已确认**，IME 走 GTK 稳；缺口是 wgpu 画面怎么交给 GTK（先用回读，dmabuf 与 `GtkGLArea` 在 P2 评估）和 nsh 没有组合输入让路。
- 许可证已核对为 Apache-2.0（第 1 节），不再是前提条件。

## 4. 各平台的缺口与替代方案

| 平台 | 缺口 | 替代方案（按优先级） |
|---|---|---|
| Windows | airspace：终端区域上方 nsh 内容被挡住 | ① 给上游提 PR（或在 fork 里补）：composed visual 组件拿到键盘、IME、UIA 回调；② 接受 airspace，终端区域上方不放 nsh 内容，命令面板、菜单、通知一律用独立 popup 窗口；③ 该平台的 `ShellHost` 换成纯 Win32 外壳 |
| Windows | 外壳快捷键看不到子 HWND 的按键 | 终端视图自己做第一道分发，把没消费的外壳快捷键回调给 `ShellHost`（第 6 节）；或上游加转发钩子 |
| Windows | nsh 的 Input 是 nsh 自己的编辑器 + IMM32，不是系统控件；新版微软拼音走 TSF | P0 在 nsh Input 里测新版微软拼音、搜狗、日文 IME；不通过时：① Compose 框、批注框在 Windows 上改用系统 RichEdit 控件（`MSFTEDIT_CLASS`，原生支持 TSF），作为 `NativeComponent` 子 HWND 挂进面板（输入框不在终端画布上方，不受 airspace 影响），优先采用；② 给上游 nsh 提 TSF 支持的 PR |
| Linux | wgpu → GTK 的画面交接 | ① P0–P1 回读（2560×1600 的视图每帧约 16 MB，估算）；② P2 评估 dmabuf 纹理（`GdkDmabufTextureBuilder` + `GtkGraphicsOffload`，可参考 gtk4-rs issue #1278 的社区实现）；③ P2 评估 `GtkGLArea` + wgpu GL 后端 |
| Linux | 无组合输入让路 | ① 终端获得焦点时不向 nsh 注册 `in_text` 绑定，外壳快捷键由终端视图自己分发（第 6 节）；② 给 nsh 的 Linux 键盘层提 PR，在 capture 阶段查询托管控件的预编辑状态；③ 该平台的 `ShellHost` 换成直接用 gtk4-rs 写的外壳（仍是 GTK，只是不经过 nsh） |
| 全部 | nsh 年轻、API 常变、单一团队 | 锁定 git rev 并 vendor；升级单独开分支并跑三平台 spike 验收用例回归；业务 UI 拆成视图模型 + 薄视图（第 5 节），某个平台换外壳时只重写视图层；按第 4.1 节的触发条件判断何时放弃 |

### 4.1 放弃 nsh 的触发条件（设计）

P0 结束时以及之后每个里程碑检查点（[12](12-roadmap.md) 第 4 节），按平台判断一次；满足任一条，就启动该平台的原生外壳（AppKit、Win32、gtk4-rs）：

- 为该平台维护的 fork 补丁超过 5 个，或有补丁超过 8 周仍未被上游合并；
- 有阻断级 bug，上游 4 周内没有回应；
- 许可证问题无法解决。

阈值为初值，P1 结束后按实际情况修订。

## 5. 视图模型与 `ShellHost` 接口（设计）

换外壳的真实成本不在窗口和菜单，而在业务面板（侧栏、Review、评论、设置、Chat）。所以业务 UI 分两层：

- **视图模型**：crate `berth-ui-model`，侧栏、Review、评论、设置的全部状态与交互逻辑，纯 Rust，不依赖任何 UI 框架，可在无界面环境测试；对外暴露状态快照和意图（intent）接口。
- **薄视图**：每个外壳实现一份，只做「把模型渲染成控件、把用户操作作为意图回传」。nsh 实现在 crate `berth-shell`。

某个平台换外壳时只重写薄视图，估算每平台 4–8 周（P1 结束后按视图层实际代码量修订）。

`ShellHost` 只负责平台外壳那一层：窗口、菜单、托盘、弹层、画布挂载、快捷键；nsh 是它的一个实现（`NshShellHost`），原生实现是备选。

```rust
pub trait ShellHost: 'static {
    // ---- 窗口与布局 ----
    fn open_window(&self, spec: WindowSpec) -> WindowHandle;
    fn close_window(&self, w: WindowHandle);
    /// 布局树由 daemon 的状态下发，客户端据此重建。
    fn apply_layout(&self, w: WindowHandle, layout: &LayoutTree);
    fn focus_pane(&self, w: WindowHandle, pane: PaneId);

    // ---- 画布 ----
    /// 在布局叶子上挂一个画布；宿主视图由平台实现提供。
    fn mount_canvas(&self, w: WindowHandle, slot: SlotId, canvas: Box<dyn CanvasHost>);
    fn unmount_canvas(&self, w: WindowHandle, slot: SlotId);

    // ---- 面板与弹层 ----
    /// 挂一个业务面板：面板内容由 berth-ui-model 的视图模型驱动，宿主只提供该外壳的薄视图实现。
    fn show_panel(&self, w: WindowHandle, panel: PanelSpec);                 // Review、Chat、设置
    fn show_popup(&self, w: WindowHandle, popup: PopupSpec) -> PopupHandle;  // 命令面板、菜单；Windows 上必须是独立窗口
    fn notify(&self, n: Notification);

    // ---- 快捷键与命令 ----
    fn register_shortcuts(&self, table: &ShortcutTable);                     // 见第 6 节
    fn set_menu(&self, menu: &MenuSpec);

    // ---- 线程 ----
    fn post_ui(&self, f: Box<dyn FnOnce() + Send>);                          // 任意线程回到 UI 线程
}

/// 画布宿主：平台实现，负责 wgpu 上屏、输入、IME、无障碍。
pub trait CanvasHost {
    fn set_size(&mut self, size_px: (u32, u32), scale: f64);
    fn frame_sink(&mut self) -> &mut dyn FrameSink;                          // 05
    fn set_input_handler(&mut self, h: Box<dyn InputHandler>);               // 07
    fn set_ime_cursor_rect(&mut self, rect: RectPx);
    fn set_accessible_text(&mut self, text: AccessibleSnapshot);
    fn request_focus(&mut self);
    fn raw_shortcut_fallback(&mut self, cb: Box<dyn FnMut(&KeyEvent) -> bool>); // 未消费的组合键回调给外壳
}
```

## 6. 快捷键约定（设计）

三个平台的 nsh 快捷键实现各不相同（macOS 本地事件监听；Windows 主窗口按键处理；Linux capture 阶段的 `ShortcutController`），因此**不依赖 nsh 的快捷键表去处理「终端有焦点」的情形**：

1. **终端视图自己做第一道分发。** 按键先交给 IME；IME 没消费的，查 `ShortcutTable`（由 `ShellHost` 外壳定义）；命中就通过 `raw_shortcut_fallback` 回调给外壳执行；没命中才用 `encode_key` 编码写入 PTY。这样组合输入期间外壳快捷键天然不会误触发，三平台行为一致。（macOS 上 nsh 的本地事件监听实际先于视图运行，但因为只绑 Cmd 组合，效果相同。）
2. **保留给终端的键**：在终端有焦点时，Esc、Tab、Shift+Tab、所有不带平台主修饰键的组合、Ctrl/Alt 组合（macOS 上的 Ctrl、Option，Windows/Linux 上的 Ctrl、Alt）一律送 PTY。
3. **外壳快捷键的修饰键**：macOS 只用带 Cmd 的组合；Windows、Linux 用 Ctrl+Shift+字母（沿用多数终端的习惯）。取舍：用了 Kitty 键盘协议的程序收不到这些组合；可在设置里改键，tmux 式前缀键作为可选项。Windows 上 Kitty 键盘协议预计穿不过 ConPTY（[03](03-daemon.md) 第 4.3 节），所以快捷键约定不依赖它，spike 证明能通再放开。
4. **移动焦点出终端**：Tab 属于 PTY，所以用专门的组合（如 macOS Cmd+Option+方向键，Windows/Linux Ctrl+Shift+方向键，设计；其中上下键已经给了「跳到上一条命令」，S5c，到时另选）在 pane 之间和面板之间移动焦点。
5. **nsh 无法绑定的键**：Windows 的 Alt+F4、F11、Ctrl+Q；Linux 的 Ctrl+Q、F11（已确认）。不要给它们分配 Berth 功能。
6. 契约测试（三平台各一份）：终端有焦点时，命中外壳快捷键、未命中、IME 组合中三种情形的行为（[11](11-testing-perf.md)）。

## 7. airspace 与 dmabuf 问题的处理

**Windows airspace**（已确认的限制）：子 HWND 总在 nsh 绘制内容之上。后果与做法（设计）：

- 终端区域上方不放 nsh 内容；命令面板、菜单、通知、拖拽预览一律用独立 popup 窗口（popup 是顶层窗口，不受父窗口限制）；
- 终端被 nsh 覆盖层（如模态对话框）压住时，宿主视图要隐藏或用位图快照替代（待验证 nsh 是否提供覆盖层事件）；
- 圆角、半透明背景、动画过渡经过终端区域时会露馅，UI 设计上避免；
- 长期：推动 nsh 的 DComp visual 路线支持键盘、IME、UIA；该路线 wgpu 已有 `CompositionVisual` 接入口（已确认）。

**Linux 画面交接**：P0 用回读，记录四类环境（GNOME Wayland、KDE Wayland、X11、NVIDIA 专有驱动）下的拷贝耗时与延迟、分数缩放下是否清晰。P2 评估 dmabuf（`GtkGraphicsOffload` 是否真的直通合成器，用 `GDK_DEBUG=offload,dmabuf` 观察）与 `GtkGLArea`，见 [05](05-renderer.md) 第 6 节。

## 8. 多窗口

nsh 的 `Window` 支持主窗口加应用自己的窗口（normal、dialog、panel、popup、overlay），共用一个引擎（已确认，macOS 源码 `window.rs` 与 Windows 文档）；Windows 上每个窗口是独立顶层窗口，dialog/panel/popup 归父窗口所有。**副窗口里能否挂 native component 待验证**，P0 spike 加一个双窗口用例。

## 9. 需要 spike 回答的问题清单

| # | 问题 | 平台 |
|---|---|---|
| 1 | 组件注册、铺满容器、拖动窗口和分屏手柄时不拉伸、不闪黑 | 三平台 |
| 2 | 子 HWND 跟随布局移动、裁剪、隐藏；混合 DPI 多显示器 | Windows |
| 3 | 子 HWND 有焦点时外壳快捷键如何转发；nsh 覆盖层与子 HWND 的实际遮挡情形 | Windows |
| 4 | 回读纹理在四类环境能显示；拷贝耗时与按键延迟（dmabuf 与 `GtkGLArea` 移到 P2） | Linux |
| 5 | GtkIMMulticontext 在 Wayland（text-input-v3）、X11（IBus、Fcitx5）下的预编辑与候选窗定位 | Linux |
| 6 | 组合输入期间 nsh 快捷键是否误触发（预期：不会，因为终端视图自己分发） | 三平台 |
| 7 | 弹层层级、Tab 焦点进出、无障碍树收录 | macOS 为主 |
| 8 | 副窗口挂组件 | 三平台 |
| 9 | nsh Input 在新版微软拼音、搜狗、日文 IME 下的组合输入与候选窗；不通过则验证 RichEdit 子 HWND 退路 | Windows |

任何一项必须改 nsh 才能做到，就记成 fork 补丁或上游 PR，计入第 4.1 节的触发条件。验收清单见 [12](12-roadmap.md)。

## 配置文件（S5a 计划 4，`berth-client/src/config.rs`）

`$XDG_CONFIG_HOME/berth/config.toml`（缺省 `~/.config/berth/`；Windows `%APPDATA%\berth\`）。没有这个文件就全用默认值；**Berth 只读它，
从不写**。一项写错了只丢那一项，侧栏状态行说明是哪一项；语法错误给行号，接着用上次读到的设置；
一启动就读不出来时用默认值，但程序写剪贴板改成每次问（别处的一个错字不该把「禁止」变成「放行」）。

```toml
[font]
family = ["Menlo"]      # 依次尝试，排在平台默认字体前面
size = 14.0             # 6–72

[colors]                # "#rrggbb" 或 0xRRGGBB；不写就是内置主题的
foreground = "#d8d8d8"
background = "#1e1e1e"
cursor = "#e0a030"
selection = "#3a5a8a"
palette = []            # 0 号色起，最多 16 个

[terminal]
scrollback_mib = 16     # 每个 pane，0–1024；0 = 不留历史
image_files = false     # 让程序用文件路径传图片（docs/02 第 6.1 节）
word_chars = "-_./~:@%+="  # 双击选词时除字母数字外还算词的字符

[clipboard]
program_write = "allow" # 程序写剪贴板（OSC 52）：allow | ask | deny
copy_on_select = false

[shell]
integration = true      # 让 zsh / bash 报告命令的边界与当前目录（docs/02 第 1 节）

[pane]
undo_close_secs = 60    # 界面上关掉的 pane 留多少秒可以恢复（0–3600；0 = 立刻结束）

[[commands]]             # 快捷命令（Cmd+Shift+P、berth run）；仓库的 berth.toml 里同一种写法
name = "跑单个测试"
run = "cargo test -p {{crate}}"            # {{…}} 不要写在引号里；值当作位置参数交给登录 shell，不拼进命令
args = [{ name = "crate", options = ["berthd", "berth-app"], default = "berthd" }]

[app]
icon = "dusk"            # 程序坞图标：dusk harbor mint ocean grape paper ink sakura（只换运行中的程序坞图标）

[agent]
sleep_after_hours = 0   # 闲着的 agent 过多少小时自动休眠（0–720；0 = 不）

[update]
check = false           # 窗口每天去 GitHub 查一次有没有新版本（只查，不下载）

[naming]
summarize = false       # Claude Code 一轮结束时让它给 pane 起名（每轮多一次模型调用，提问会再发给模型一次）
command = ["claude", "-p", "--model", "haiku", "--no-session-persistence", "--tools", ""]  # 总结用的命令，提问从 stdin 给

[notify]
command = []            # 该提醒人时跑的命令，内容是 stdin 上的一行 JSON；空 = 不用
events = ["blocked", "error", "done"]  # 另有 "message"（berth notify 发的）
delay_secs = 10         # 等这么久，期间看过了就不跑（0–3600）
```

什么时候生效：窗口的部分（字体、颜色、`word_chars`、`[clipboard]`）在窗口下一次得到焦点时；daemon 的部分（`scrollback_mib`、
`image_files`、`[shell]`）对之后新建的 pane，以及 daemon 重启后恢复的全部 pane；`[notify]` 立刻；`[naming]` 在下一次新建 pane 或收件箱有新条目（daemon 那时重读配置）或 daemon 重启后对所有 pane 生效。环境变量 `BERTH_IMAGE_FILES` 优先于 `image_files`；`BERTH_CONFIG` 换一个文件（测试用）。

## 标题栏样式（界面改版，2026-12-23）

`[appearance] title_bar`：`system`（系统标题栏）、`unified`（融合）、`compact`（紧凑）。后两种用 nsh 的
`TitleBarStyle::Hidden`：系统的窗口按钮留着（macOS 红绿灯在侧栏左上角，Windows / Linux 的按钮在内容区顶栏右边），
顶栏与侧栏顶上那条用 `window_drag` 拖动窗口。**已确认**：三平台冒烟（CI）用 `unified` 能开出窗口。**待验证**：Windows / Linux
上拖动、双击放大、贴边分屏的手感（没有实机），所以这两个平台的默认仍是 `system`，另两种在设置里标「实验」。
结构（浮起 / 铺满、侧栏在哪边、标题栏）在开窗口时定，改了要重开窗口；颜色、圆角、间距实时变。

**系统材质**：nsh 的窗口属性有 `backdrop`（macOS 的毛玻璃材质、Windows 11 的 Mica / Acrylic）与 `transparent`。
macOS、Windows（11 的 Mica Alt）上平铺的造型用 `Backdrop::Sidebar`，侧栏底色七成不透明地透出材质，内容区照旧不透明
（`appearance::material`）；Linux 上 nsh 没有窗口材质。Windows 还没在实机上看过。**窗口透明度**（`[appearance] window_opacity`，macOS）：窗口 `transparent = true`，
窗口、面板、侧栏的底色乘上不透明度；终端画布的 Metal 层设成不是不透明的、表面用预乘透明度合成，清屏色带透明度（格子自己的底色不变）。
别的平台写了照 1.0 用并提示，外观页不列这一项（`berth_theme::Os::supports_window_opacity`）。**背景图模糊**：nsh 不会模糊图片，主题的 `blur` 由 app 先做一张模糊过的放在
数据目录的 `cache/backdrop/`（`backdrop_blur.rs`），好了再换上。**动效**：等你的状态点呼吸、在干活的转圈用 nsh 的
`animate_pulse` / `animate_spin`；`motion = false` 时不加，系统要求减少动态效果时 nsh 自己不动。
