# 00 总览

状态：设计阶段，尚无代码。标注约定见根目录 [README](../README.md)：已确认 / 待验证 / 估算 / 设计。

## 1. 目标

1. 在 macOS、Linux、Windows 上提供同等体验的 AI agent 终端复用器（设计）。
2. 每个任务一个 git worktree，每个 worktree 若干终端窗格，窗格里跑 Claude Code、Codex、Neovim、shell 等任意程序（设计）。
3. daemon 持有会话与进程：客户端关闭、崩溃、断线都不影响 agent 继续运行（设计）。
4. 一眼看到每个 agent 的状态：working / blocked / idle / done / error，主来源是 OSC 7501，其次是 agent 的 hook，最后才是启发式（设计；OSC 7501 协议已确认，见 [02](02-protocols.md)）。
5. 原生 Code Review：看 agent 上一轮改了什么（Last-Turn Diff），在行上批注，一键回传给 agent，必要时回滚单个 hunk（设计，见 [04](04-git-engine.md)、[09](09-ui-blocks.md)）。
6. 终端内核和 GPU 画布完全自研，可控、可测、可为 agent 场景定制（设计，原因见 [ADR-0002](decisions/ADR-0002-own-kernel-no-libghostty.md)）。
7. 一份协议同时服务本机客户端、远端 daemon（SSH）和将来的手机伴侣端（设计）。

## 2. 非目标

- 不做 Web 版、不做 Electron/WebView 外壳（[ADR-0001](decisions/ADR-0001-no-web-stack.md)）。
- 不做通用的 tmux 替代品：不追求 tmux 的全部命令和脚本兼容。
- 不做自己的 shell，也不做 agent 本身；agent 是被托管的外部进程。
- 第一版不做：kitty 图形协议和 sixel、连字、移动端、QUIC、ACP 卡片流、CDP 预览、多端独立重排、流式脱敏、Flatpak/Snap（完整清单见 [12](12-roadmap.md)）。
- 不承诺端到端「按键到光子」延迟；只承诺软件内部可测的指标（[11](11-testing-perf.md)）。
- 不兼容 Rex、cmux、herdr 的内部格式；只兼容公开协议（OSC 7501/7577 等）和各 agent 的 hook。

## 3. 总体架构

```mermaid
flowchart LR
  subgraph Client["客户端进程（每个窗口）"]
    Shell["外壳 nsh<br/>窗口 / 分屏 / 侧栏 / 设置 / Review / Chat"]
    SH["ShellHost 接口"]
    Host["平台宿主视图<br/>NSView / 子 HWND / GtkWidget"]
    R["wgpu 渲染器<br/>终端与 diff 画布"]
    IME["输入层<br/>IME / 键盘 / 剪贴板 / 无障碍"]
    Shell --> SH --> Host --> R
    Host --> IME
  end

  subgraph Daemon["berthd（常驻）"]
    St["状态机<br/>epoch + SQLite WAL"]
    TC["term-core<br/>每个 pane 一份"]
    OSC["OSC 拦截层<br/>133 / 7501 / 7577 / 9 / 777 / 52"]
    PTY["PTY 层<br/>openpty / ConPTY"]
    Proc["进程回收<br/>cgroup / subreaper / 轮询 / Job Object"]
    Git["Git 引擎<br/>worktree / baseline / diff / CoW"]
    ACP["ACP 桥<br/>agent 子进程 JSON-RPC"]
    St --- TC
    PTY --> OSC --> TC
    St --- Git
    St --- ACP
    PTY --- Proc
  end

  CLI["berth（agent-cli）"]
  Remote["远端 berthd<br/>经 SSH stdio"]

  Client <-->|"Command / StatePatch / ScreenDelta<br/>UDS 或 Named Pipe"| Daemon
  CLI -->|"RPC（--json）"| Daemon
  Client -.->|"同一协议"| Remote
```

要点（设计）：

- term-core 跑在 daemon 里，是每个 pane 唯一的权威网格；客户端只镜像可见区域，靠 `ScreenDelta` 更新，滚动历史按需拉取（[08](08-protocol-transport.md)）。
- 渲染器不知道自己在哪个平台的窗口里：它画到一张 `wgpu::Texture`，由平台宿主决定怎么上屏（[05](05-renderer.md)）。
- 外壳只经 `ShellHost` 接口访问，nsh 只是它的一个实现，任何平台都可以单独换成纯原生外壳（[06](06-shell-nsh.md)）。

## 4. 建议的代码布局（设计，当前不创建）

```text
berth/
  crates/
    term-core/        # 纯逻辑，no_std 友好，无 IO，无平台依赖
    term-proto/       # Command / StatePatch / ScreenDelta / ReverseRPC 的类型与编码
    berthd/           # daemon 可执行文件
    berth-cli/        # `berth` 命令
    berth-git/        # worktree、baseline、diff、CoW
    berth-render/     # wgpu 渲染器、图集、shader、字体抽象
    berth-font-*/     # coretext / directwrite / fontconfig-freetype 三个后端
    berth-host-*/     # macos / windows / linux 宿主视图与 IME、无障碍
    berth-shell/      # ShellHost 接口 + nsh 实现
    berth-app/        # 客户端可执行文件
  tools/oracle/       # 仅测试用的差分对照工具，不进产品依赖图（见 11）
  docs/
```

crate 命名说明：发布到 crates.io 时需要避开已被占用的名字（2026-12-06 检索：`berth`、`term-core` 已被占用，见 [ADR-0006](decisions/ADR-0006-project-name-berth.md)），届时统一加 `berth-` 前缀。

依赖方向：`term-core` 不依赖任何其他 crate；`berth-render` 只依赖 `term-core` 的 `RenderGrid` 视图类型，不依赖 daemon。

## 5. 自研与可用库的划线

「渲染和内核逻辑自己写，底层系统和图形 API 封装可以用。」（用户约束，原话归纳）

| 层 | 必须自研 | 可以用的库 | 禁止 |
|---|---|---|---|
| 终端语义 | 解析器、网格、PageList、滚动、重排、模式、键盘编码、OSC 处理、宽度与字素表 | `memchr`（SIMD 扫描）；宽度和字素表用自己的生成器从 UCD 生成 | alacritty_terminal、vte、wezterm-term/termwiz、libghostty、cosmic-text（当终端用） |
| 渲染 | 字形图集管理、塑形缓存、实例化 pass、WGSL shader、box drawing、宿主视图、IME 客户端、选区、滚动 | `wgpu`、`raw-window-handle`；`objc2-*`、`windows`、`gtk4-rs`；字体：CoreText、DirectWrite、fontconfig + FreeType 或 swash；塑形 rustybuzz；装箱 etagere | GPUI、gpui-kit、其他 UI/终端渲染库 |
| 外壳 | `ShellHost` 接口、分屏树逻辑、业务面板 | nsh | — |
| daemon | 状态机、协议、进程回收、Last-Turn Diff | tokio、rustix、`windows` crate、gix（只读路径）、git CLI（写路径）、SQLite、postcard、zstd | — |
| 测试 | 回放、模糊、金样 | cargo-fuzz、proptest；离线差分对照可以用现成内核，见下 | 现成内核不进产品依赖图 |

关于差分对照（oracle）：同一份录制字节同时喂给 term-core 和一个现成内核，比对网格。这属于离线工具，放在 `tools/oracle`，不在产品 workspace 的依赖图里，CI 用依赖检查保证产品 crate 不会依赖它们。这一点是否允许由项目负责人确认，见 [13](13-risks.md) 的待决项。

## 6. 平台矩阵

| 能力 | macOS | Linux | Windows |
|---|---|---|---|
| nsh 外壳后端 | AppKit（macOS 14+）已确认 | GTK 4.14+ 已确认 | Win32 + Direct2D（Windows 10 1809+）已确认 |
| 画布宿主 | NSView + CAMetalLayer | GtkWidget + 纹理交接 | 子 HWND |
| wgpu 后端 | Metal | Vulkan | DX12（Vulkan 备选） |
| PTY | openpty | openpty | ConPTY（随包带 OpenConsole） |
| 进程回收 | 轮询进程树 + 环境变量标签 | cgroup v2 / subreaper | Job Object |
| daemon IPC | UDS | UDS | Named Pipe |
| CoW | `clonefile` | `FICLONE` | ReFS 块克隆 |
| IME | NSTextInputClient | GtkIMContext | IMM32，后换 TSF |
| 无障碍 | NSAccessibility | GtkAccessibleText → AT-SPI | UIA |

详细内容和各格的确认状态见对应文档。

## 7. 术语

- **pane**：绑定一个 PTY 的终端窗格；**session / window / block**：沿用 Rex 的层级叫法（参考，见 [14](14-references.md)），Berth 里的实际模型见 [03](03-daemon.md)。
- **epoch**：daemon 状态的单调版本号。
- **ScreenDelta**：一个 pane 一帧的屏幕增量。
- **baseline**：agent 一轮开始前的工作区快照，用来算 Last-Turn Diff。
- **airspace**：Windows 上子窗口总是盖在父窗口绘制内容之上的限制。
