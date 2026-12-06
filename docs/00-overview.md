# 00 总览

状态：设计阶段，尚无代码。标注约定见根目录 [README](../README.md)：已确认 / 待验证 / 估算 / 设计。

## 1. 目标

1. 在 macOS、Linux、Windows 上提供同等体验的 AI agent 终端复用器（设计）。
2. 每个任务一个 git worktree，每个 worktree 若干终端窗格，窗格里跑 Claude Code、Codex、Neovim、shell 等任意程序（设计）。
3. daemon 持有会话状态，每个 pane 的进程由独立的持有进程 `berth-pty` 托管：客户端关闭、崩溃、断线，以及 daemon 崩溃、升级，都不影响 agent 继续运行（设计，[ADR-0009](decisions/ADR-0009-pty-holder-process.md)）。
4. 一眼看到每个 agent 的状态：working / blocked / idle / done / error。来源按可信度依次是 agent 的 hook、OSC 7501、屏幕规则（设计，[ADR-0011](decisions/ADR-0011-agent-signal-trust.md)；OSC 7501 协议已确认，见 [02](02-protocols.md)）。
5. 注意力管理：未读、收件箱、在侧栏直接回应 agent 的权限 / 计划 / 提问（Feed），统一的通知管线（设计，[ADR-0013](decisions/ADR-0013-attention-inbox-feed.md)、[16](16-attention.md)）。
6. 原生 Code Review：看上一轮期间工作区改了什么（Last-Turn Diff，审查基准可切换），批量批注并原子回传给 agent，把失败（命令、check、hook、冲突）一键变成 agent 的输入，必要时回滚单个 hunk（设计，见 [04](04-git-engine.md)、[09](09-ui-blocks.md)）。
7. 终端内核和 GPU 画布完全自研，可控、可测、可为 agent 场景定制（设计，原因见 [ADR-0002](decisions/ADR-0002-own-kernel-no-libghostty.md)）。
8. 一份协议同时服务本机客户端、远端 daemon（SSH）和将来的手机伴侣端（设计）。

## 2. 非目标

- 不做 Web 版、不做 Electron/WebView 外壳（[ADR-0001](decisions/ADR-0001-no-web-stack.md)）。
- 不做通用的 tmux 替代品：不追求 tmux 的全部命令和脚本兼容。
- 不做自己的 shell，也不做 agent 本身；agent 是被托管的外部进程。
- 第一版不做：kitty 图形协议和 sixel、连字、移动端、QUIC、ACP 卡片流、CDP 预览、多端独立重排、跨 daemon 混排分屏、流式脱敏、Flatpak/Snap（完整清单见 [12](12-roadmap.md)）。
- 不承诺端到端「按键到光子」延迟；只承诺软件内部可测的指标（[11](11-testing-perf.md)）。
- 不兼容 Rex、cmux、herdr 的内部格式；只兼容公开协议（OSC 7501/7577 等）和各 agent 的 hook。
- 不内嵌浏览器、不做云同步与账号体系、不接管 shell 的行编辑、不默认以跳过权限的参数启动 agent、遥测不默认开启（竞品调研后的不采纳清单，见 [research](research/2026-12-06-competitive-research.md) 第 5 节）。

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
    St["状态机<br/>三层状态 + 内存补丁环 + SQLite 快照"]
    TC["term-core<br/>每个 pane 一份；输入编码"]
    OSC["OSC 拦截层<br/>133 / 7501 / 7577 / 9 / 777 / 52"]
    Git["Git 引擎<br/>worktree / baseline / diff / CoW"]
    ACP["ACP 桥<br/>agent 子进程 JSON-RPC"]
    St --- TC
    OSC --> TC
    St --- Git
    St --- ACP
  end

  subgraph Holders["berth-pty（每个 pane 一个，独立于 daemon）"]
    PTY["PTY<br/>openpty / ConPTY"]
    Proc["进程回收锚点<br/>cgroup / subreaper / 轮询 / Job Object"]
    PTY --- Proc
  end

  CLI["berth（agent-cli）"]
  Attach["berth attach<br/>（在用户自己的终端里透传）"]
  Remote["远端 berthd<br/>经 SSH 上的 berth daemon proxy"]

  Holders -->|"原始字节"| OSC
  Client <-->|"Command / StatePatch / PaneInput / ScreenDelta<br/>UDS 或 Named Pipe"| Daemon
  CLI -->|"RPC（--json）"| Daemon
  Attach -.->|"原始字节透传"| Holders
  Client -.->|"同一协议"| Remote
```

要点（设计）：

- term-core 跑在 daemon 里，是每个 pane 唯一的权威网格，也负责键盘、鼠标、粘贴的编码；客户端只发语义输入事件、只镜像可见区域，靠 `ScreenDelta` 更新，滚动历史按需拉取（[08](08-protocol-transport.md)）。
- PTY 与进程树挂在 `berth-pty` 下，daemon 崩溃或升级后重新连上即可（[ADR-0009](decisions/ADR-0009-pty-holder-process.md)）。
- `berth attach` 让用户在自己现有的终端里直接看 pane 的原始输出，是 P1 自用的通道，长期保留为可选功能（[ADR-0012](decisions/ADR-0012-passthrough-attach-value-first.md)）。
- 渲染器不知道自己在哪个平台的窗口里：它画到一张 `wgpu::Texture`，由平台宿主决定怎么上屏（[05](05-renderer.md)）。
- 外壳只经 `ShellHost` 接口访问，nsh 只是它的一个实现，任何平台都可以单独换成纯原生外壳（[06](06-shell-nsh.md)）。

## 4. 建议的代码布局（设计，当前不创建）

```text
berth/
  crates/
    term-core/        # 纯逻辑，no_std 友好，无 IO，无平台依赖
    term-proto/       # Command / StatePatch / ScreenDelta / ReverseRPC 的类型与编码
    berthd/           # daemon 可执行文件
    berth-pty/        # 每个 pane 的 PTY 持有进程（极小、协议长期稳定，ADR-0009）
    berth-cli/        # `berth` 命令（含 attach、hook、daemon proxy）
    berth-git/        # worktree、baseline、diff、CoW
    berth-render/     # wgpu 渲染器、图集、shader、字体抽象
    berth-font-*/     # coretext / directwrite / fontconfig-freetype 三个后端
    berth-host-*/     # macos / windows / linux 宿主视图与 IME、无障碍
    berth-ui-model/   # 业务面板的视图模型：纯 Rust、无 UI 依赖（06 第 5 节）
    berth-shell/      # ShellHost 接口 + nsh 薄视图实现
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
| daemon | 状态机、协议、进程回收、Last-Turn Diff | tokio、rustix、`windows` crate、gix（只读路径）、git CLI（写路径）、SQLite、prost、zstd、文件监听库（如 `notify`） | — |
| 测试 | 回放、模糊、金样 | cargo-fuzz、proptest；离线差分对照可以用现成内核，见下 | 现成内核不进产品依赖图 |

关于差分对照（oracle）：同一份录制字节同时喂给 term-core 和一个现成内核，比对网格。这属于离线工具，放在 `tools/oracle`，不在产品 workspace 的依赖图里，CI 用依赖检查（`cargo deny`）保证产品 crate 不会依赖它们。项目负责人已允许（2026-12-06 设计评审，[13](13-risks.md) Q4）。

## 6. 平台矩阵

| 能力 | macOS | Linux | Windows |
|---|---|---|---|
| Berth 最低系统版本 | macOS 14 | GTK 4.14+ 的发行版 | Windows 10 22H2 / Windows 11（设计） |
| nsh 外壳后端 | AppKit（macOS 14+）已确认 | GTK 4.14+ 已确认 | Win32 + Direct2D（nsh 要求 Windows 10 1809+）已确认 |
| 画布宿主 | NSView + CAMetalLayer | GtkWidget + 回读纹理（P2 评估 dmabuf / GtkGLArea） | 子 HWND |
| wgpu 后端 | Metal | Vulkan（无 GPU 时 llvmpipe / GL） | DX12（Vulkan 备选；无 GPU 时 WARP） |
| PTY | openpty，在 `berth-pty` 内 | openpty，在 `berth-pty` 内 | ConPTY（随包带 OpenConsole），在 `berth-pty` 内 |
| 进程回收 | 以 `berth-pty` 为根轮询进程树 + 环境变量标签 | cgroup v2 / `berth-pty` 做 subreaper | `berth-pty` 持有的 Job Object |
| daemon IPC | UDS | UDS | Named Pipe |
| CoW | `clonefile` | `FICLONE` | ReFS 块克隆 |
| IME | NSTextInputClient | GtkIMContext | IMM32，后换 TSF |
| 无障碍 | NSAccessibility | GtkAccessibleText → AT-SPI | UIA |

详细内容和各格的确认状态见对应文档。

## 7. 术语

- **pane**：绑定一个 PTY 的终端窗格。Berth 的层级是 worktree → window（布局）→ pane，模型见 [03](03-daemon.md)。注意各产品的「block」含义不同：Rex 的 block 就是 pane（"one pane in a window"），Warp 的 Block 是「一条命令加其输出」（已确认，见 [research](research/2026-12-06-competitive-research.md)）；Berth 的「命令块」采用后者的含义，但基于 OSC 133 行标记实现（[ADR-0015](decisions/ADR-0015-command-blocks-row-marks.md)），界面里的「Terminal 块」「Review 块」指布局里的一种内容（[09](09-ui-blocks.md)）。
- **turn**：agent 的一轮（从收到提示到回到 idle/done），用于 Last-Turn Diff 与未读判断（[04](04-git-engine.md)、[16](16-attention.md)）。
- **Feed**：在侧栏或系统通知上直接回应 agent 的权限、计划、提问请求（[16](16-attention.md)）。
- **epoch**：daemon 状态（持久层与易失层）的单调版本号，只在同一个 daemon 实例内有意义（[ADR-0008](decisions/ADR-0008-state-layers.md)）。
- **berth-pty**：每个 pane 一个的 PTY 持有进程，独立于 daemon 存活（[ADR-0009](decisions/ADR-0009-pty-holder-process.md)）。
- **ScreenDelta**：一个 pane 一帧的屏幕增量。
- **baseline**：agent 一轮开始前的工作区快照，用来算 Last-Turn Diff。
- **airspace**：Windows 上子窗口总是盖在父窗口绘制内容之上的限制。
