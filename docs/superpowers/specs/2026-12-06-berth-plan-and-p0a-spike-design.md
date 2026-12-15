# Berth 实施规划与 P0a 三平台 spike 设计

- 日期：2026-12-06（迪拜时间）
- 状态：设计已逐节确认；2026-12-06 规划审核后修订（[审核记录](../../reviews/2026-12-06-plan-review.md)）
- 依据：[README](../../../README.md)、[docs/00–16](../../00-overview.md)、ADR-0001 至 ADR-0016、[设计评审](../../reviews/2026-12-06-design-review.md)、[竞品调研](../../research/2026-12-06-competitive-research.md)
- 范围：第 1 部分把整份方案拆成子项目并排序；第 2 部分是第一个子项目 S0（P0a 三平台 spike）的设计，供写实施计划使用。其他子项目以后各自写规格。

## 0. 已确认的约束

| 项 | 结论 |
|---|---|
| 规划目标 | 先全局拆分，再深入第一个子项目（P0a） |
| P0 代码定位 | **奠基型**：一开始就用正式的 Cargo workspace 与 crate 划分，接口按正式形态编写，内部实现允许粗糙，spike 结束后继续往上长 |
| 实施方式 | 项目负责人 1 人主导，大量交给 AI agent 编写；负责人做评审、真机验证和闸门决策。计划要切成小任务，每个任务都有自动化验证；只能人工完成的步骤单独标注 |
| 并行上限 | 瓶颈是负责人的评审与真机验证，不是写代码的人手。同一时间最多 1 条需要负责人真机验证的前台线，加至多 2 条可完全自动验证的 agent 后台线；后台线的合并以三平台 CI 全绿为准 |
| 工期口径 | [docs/12](../../12-roadmap.md) 的工期按「2 人全职、其中 1 人专做 term-core」估算，**不适用于本规划**。本文的周数只是排序用的估算，G1 之后用实测重估总工期并更新 docs/12 |
| 硬件 | 只有一台 Apple Silicon Mac。Windows / Linux 只能用虚拟机与 CI |
| CPU 架构 | 虚拟机是 ARM64（Windows 11 on ARM、aarch64 Linux），CI 的托管 runner 是 x64，两边验证的不是同一个产物。**Windows 虚拟机里一律运行 x64 构建**（`x86_64-pc-windows-msvc`，经系统仿真运行）：与 CI 产物一致；输入法是加载进进程的 DLL，必须与进程同架构，第三方输入法（搜狗等）不一定有 ARM64 版。Linux 虚拟机运行 aarch64 原生构建，x64 由 CI 覆盖。虚拟机里的性能数据一律标「待 P0b」 |
| P0 的拆分 | **P0a**：Mac 真机完整验收 + Windows / Linux 在虚拟机与 CI 里验证「能不能工作」；**P0b**：Windows / Linux 真机验收，独立里程碑，不阻塞 S1，但**最晚在 S5b 开始前完成**（2026-12-15 负责人从「S5 开始前」改）（真机才能暴露的输入法、混合 DPI、Wayland、帧节奏问题不能拖到自研终端日用阶段）。建议尽早购置一台 x64 小主机装 Windows 11 与 Linux 双系统 |
| 托管与 CI | GitHub + GitHub Actions（runner：macos-15、ubuntu-24.04、windows-2025，以 GitHub 当时提供的为准） |
| 推进方式 | 风险先行 + 接口先定（比较过的备选：平台纵切、横向分层）。风险先行落实到执行顺序上，见 2.5.1 |

## 第 1 部分：全局拆分

| # | 子项目 | 范围 | 对应阶段（[docs/12](../../12-roadmap.md)） | 依赖 |
|---|---|---|---|---|
| **S0** | **P0a 三平台 spike（奠基）** | 本文第 2 部分 | P0 | — |
| S0b | P0b 真机验收 | Windows / Linux 真机上的输入法、混合 DPI、Wayland（GNOME、KDE）、X11、NVIDIA 专有驱动；按结论启用替代方案 | P0 | S0，以及硬件到位；最晚在 S5b 开始前完成 |
| S1 | daemon 核心 | 三层状态（ADR-0008）、`berth-pty` 正式版与持有进程协议版本化（ADR-0009）、prost 协议与 schema 快照测试（ADR-0010）、CLI 骨架、`berth attach`（ADR-0012）。S1 规格必须先决定 attach 的接入方式（见本表下方说明） | P1 | S0 |
| S1b | 客户端骨架 | `berth-app` 连接 daemon（`term-proto` 客户端、`StatePatch` 镜像、重连）；`berth-ui-model` 的基础与测试方式；侧栏（worktree / pane 列表、状态环、未读点）的 nsh 薄视图；面板挂载点。S2、S3 的面板都长在它上面 | P1 | S0、S1 |
| S2 | agent 集成与注意力 | agent 适配器、hook、状态环（ADR-0011、[docs/15](../../15-agent-signals.md)）；收件箱、Feed、通知管线（ADR-0013、[docs/16](../../16-attention.md)）；skill 文件 | P1 | S1；界面部分依赖 S1b |
| S3 | Git 与审查闭环 | worktree 与 `berth.toml`、影子仓库与增量捕获、Last-Turn Diff、审查基准、Review 窗口、批量批注与原子回传（[docs/04](../../04-git-engine.md)、[docs/09](../../09-ui-blocks.md)） | P1 | S1；Review 窗口另依赖 S1b 与 S0 的渲染器 |
| S4 | term-core v0 与 agent 级兼容 | 解析器、网格、PageList、SGR、模式、键盘编码、查询应答、OSC 系列；回放语料与 oracle（[docs/01](../../01-term-core.md)、[docs/02](../../02-protocols.md)、[docs/11](../../11-testing-perf.md)） | P1 起作为后台线，P2 交付 | S0；语料依赖 S1 的 attach 自用 |
| S5 | 自研终端可日用 | 三平台字体后端完整实现、图集、选区；命令块（ADR-0015）、Compose 框、屏幕规则、Undo Close；应用内画布取代 attach | P2 | S0、S0b、S4 |
| S6 | MVP 收尾 | 重排与压缩、远端 proxy、恢复与签名批准（ADR-0014）、端口与 PR、基础无障碍、签名打包 | P3 | 以上全部 |

推进顺序：S0 → S1 → S1b → S2 与 S3；S4 从 S0 结束起作为后台线开发（纯逻辑、可完全自动验证，适合交给 agent，受第 0 节的并行上限约束）；S5 等 S4 与 S0b；S6 收尾。S0b 不在 S1–S4 的关键路径上，硬件到位就插入执行。每个子项目结束时都有可以独立验收的结果（例如 S1 结束时能用 `berth attach` 证明 daemon 重启不丢 agent；S1b 结束时侧栏能显示 daemon 里的 worktree 与 pane；S2 与 S3 结束时 P1 的自用闭环成立）。

**attach 的接入方式（S1 规格的待决项）**：[docs/00](../../00-overview.md) 的架构图里 `berth attach` 直连 `berth-pty`，同时 daemon 也在解析同一份字节；而持有进程协议 v0 只服务一个客户端（新连接接管旧连接）。两种做法二选一：attach 经 daemon 转发原始字节（持有进程保持单客户端，daemon 崩溃时 attach 画面中断、进程不受影响），或持有进程协议支持多个订阅者。前者让持有进程保持极小（ADR-0009），是倾向方案；在 S1 冻结协议之前定案。

## 第 2 部分：S0 —— P0a 三平台 spike

### 2.1 目标与非目标

**目标**：在最早的时间点回答 P0 的「待验证」项，同时留下可以继续生长的工程骨架。

1. nsh 外壳在 macOS（真机）、Windows（虚拟机）、Linux（虚拟机）上都能嵌入 wgpu 画布，并处理焦点、resize、键盘路由；
2. 同一份渲染器代码在三平台出图，文字管线可用；
3. `berth-pty` 持有进程在三平台都能托管 shell，客户端退出后进程存活、可重连；
4. macOS 输入法完整可用；Windows（IMM32）与 Linux（GTK IM）在虚拟机里完成最小验证；
5. 摸清 Claude Code、Codex 实际发出的信号与 hook 能力（[docs/15](../../15-agent-signals.md) 第 2 节）；
6. 三平台 CI 从第一天起保持全绿。

**非目标**：daemon 与客户端到 daemon 的协议、`term-proto`、Git 引擎、`berth-ui-model`、完整 term-core、无障碍（只做 macOS 上「读出当前行」的最小验证）、Windows / Linux 的真机验收（属于 P0b）。

### 2.2 进程结构

P0a 不做 daemon：客户端进程（`berth-app`）在进程内运行 term-core，通过正式的持有进程协议 v0 连接 `berth-pty`。

```mermaid
flowchart LR
  subgraph App["berth-app（客户端进程）"]
    Shell["NshShellHost<br/>窗口 / 侧栏占位 / 两栏分屏"]
    Host["平台宿主视图<br/>CanvasHost + FrameSink + 输入法"]
    R["berth-render<br/>离屏 wgpu"]
    TC["term-core（最小实现，进程内）"]
    Shell --> Host --> R
    TC --> R
    Host -->|"按键 / 文本"| TC
  end
  H["berth-pty（持有进程）<br/>PTY + shell"]
  TC <-->|"持有进程协议 v0<br/>UDS / Named Pipe"| H
```

代价：P0a 测得的按键到帧提交延迟不含客户端到 daemon 的一跳 IPC，报告里按 [docs/05](../../05-renderer.md) 第 7 节的估算补 1 ms。

### 2.3 代码结构

```text
berth/
  Cargo.toml                  # workspace；rust-toolchain.toml 锁定 stable；deny.toml 从第一天起禁止第三方终端 / UI 库
  crates/
    term-core/                # TermEngine trait（正式形态）+ 最小实现：UTF-8 增量解码、C0、光标移动、清屏 / 清行、行与字符的插入删除、滚动区、基础 SGR（16 色 + 粗体 / 反色）、DA1 与 DSR 应答；单元格内容按字素簇暴露（零宽字符不丢）
    berth-render/             # 离屏 wgpu 渲染器；FontBackend trait；R8 灰度图集；背景 pass + 字形 pass；输入为 RenderGrid
    berth-font-coretext/      # 完整实现：发现、回退（CJK、emoji）、光栅化、度量
    berth-font-directwrite/   # 最小实现：发现、光栅化、基础回退
    berth-font-fontconfig/    # 最小实现：fontconfig 发现 + FreeType 光栅化
    berth-host-macos/         # CanvasHost + FrameSink（自研 NSView + CAMetalLayer）+ NSTextInputClient
    berth-host-windows/       # 子 HWND + DX12 swapchain + IMM32 最小实现
    berth-host-linux/         # GtkWidget + 回读成 GdkMemoryTexture + GtkIMMulticontext 最小实现
    berth-shell/              # ShellHost trait + NshShellHost
    berth-pty/                # 持有进程可执行文件 + PtyHolder 客户端库；协议 v0（双向握手、输出带字节偏移、输出环形缓冲）；openpty / 随包 ConPTY（NuGet Microsoft.Windows.Console.ConPTY，版本与哈希锁定）
    berth-app/                # spike 客户端：外壳 + 画布 + 进程内 term-core + 连接 berth-pty
  tools/
    berth-rec/                # agent 信号录制器：PTY 透传 + 写 .berthrec（格式见 docs/11 第 1.1 节）
  .github/workflows/ci.yml    # 三平台矩阵
```

依赖方向：`term-core` 不依赖任何 crate；`berth-render` 只依赖 `term-core` 的 `RenderGrid` 视图类型；宿主 crate 依赖 `berth-render`；`berth-app` 汇总。产品 crate 不得依赖 `tools/`。

### 2.4 接口

以下接口按正式形态编写，形态以设计文档为准；spike-report 可以基于发现修改，S1 开始时冻结：

| 接口 | 定义位置 | P0a 实现范围 |
|---|---|---|
| `ShellHost` | [docs/06](../../06-shell-nsh.md) 第 5 节 | `open_window`、`apply_layout`（两栏）、`mount_canvas`、`register_shortcuts`、`post_ui`；面板与弹层只留桩 |
| `CanvasHost` | [docs/06](../../06-shell-nsh.md) 第 5 节 | `set_size`、`frame_sink`、`set_input_handler`、`set_ime_cursor_rect`、`request_focus`、`raw_shortcut_fallback`；`set_accessible_text` 只在 macOS 做最小实现 |
| `FrameSink` | [docs/05](../../05-renderer.md) 第 2 节 | 三平台各一个实现（Metal swapchain、DX12 HWND swapchain、Linux 回读纹理） |
| `FontBackend` | [docs/05](../../05-renderer.md) 第 4 节 | CoreText 完整；DirectWrite、fontconfig 最小 |
| `TermEngine` | [docs/01](../../01-term-core.md) 第 1 节 | `feed`、`take_replies`、`resize`、`snapshot`、按行读取、`take_delta`、`encode_key`（legacy）、`encode_paste`；其余留桩。渲染器只依赖 `RenderGrid` / `RenderCell` 的访问器，不依赖内部网格类型（S4 会换成 8 字节 cell） |
| `PtyHolder` 与持有进程协议 v0 | [docs/03](../../03-daemon.md) 第 4 节 | spawn、字节双向转发、resize、kill_tree、退出状态、断开后重连。协议里以后改起来贵的部分在 v0 就按正式形态做：双向握手与版本协商、未知帧可跳过、输出带字节偏移、输出环形缓冲与按偏移续传（取代单独的 `replay_buffer` 调用）、启动规格不走命令行参数 |

**持有进程的行为要求**（P0a 就要满足，存活测试覆盖）：

- 没有客户端连着时，输出进环形缓冲，不丢、不阻塞 shell；客户端连上后先补发缓冲里的字节再转发实时输出。
- 客户端在读时保持背压（`cat` 大文件不会变成缺口）；客户端长时间不读就把它断开，不让它卡住 shell 和后来的客户端。
- 新客户端连上即接管，旧客户端收到通知；任何一个客户端的行为（不读、不发握手、灌大段输入）都不能让持有进程卡死。
- 重放的历史字节带偏移；消费方不得对历史字节里的终端查询再次应答。

**nsh 依赖**：许可证已核对（2026-12-06）：仓库根 `Cargo.toml` 的 workspace 元数据写明 `license = "Apache-2.0"`，根目录有 `LICENSE-APACHE`；GitHub 的许可证字段显示 NOASSERTION，很可能只是因为该文件在标准文本之前多了一段版权声明，自动识别不出来。结论：按 Apache-2.0 使用。P0a 用 git 依赖固定 rev（`Cargo.lock` 锁定提交）；出现第一个 fork 补丁时改为 fork 仓库 + `[patch]`；是否 vendor 在 S1 开始前决定；许可证已逐 crate 复核（计划 2 Task 1，全部为 Apache-2.0）。向上游提 issue 让许可证可被自动识别是可选项，不阻塞任何里程碑。

### 2.5 里程碑与闸门

| 里程碑 | 时间（估算） | 交付 | 闸门 |
|---|---|---|---|
| **M0 骨架** | 第 1 周 | workspace、`deny.toml`、`rust-toolchain.toml`；CI 三平台矩阵跑通构建与单测；接口草案；nsh 空窗口在 Mac 上运行；Windows（x64 构建）与 Linux 虚拟机环境就绪；nsh 许可证核对结论入档 | CI 三平台全绿 |
| **M1 管道打通** | 第 2–3 周 | 三平台把纯色 wgpu 画面嵌进 nsh（Mac 真机、Windows 虚拟机子 HWND、Linux 虚拟机回读纹理）；焦点、resize、键盘路由到画布；三平台 `berth-pty` v0 能启动 zsh / pwsh，杀掉客户端**进程**后 shell 存活，重开后重连并补回期间的输出；`berth-rec` 可录制；agent 信号调研完成，[docs/15](../../15-agent-signals.md) 第 3 节矩阵填好 | **G1 风险闸门**：每个平台「嵌入能否工作」都有结论 |
| **M2 文字与输入** | 第 3–6 周 | 文字管线（图集、字形 pass；三个字体后端按 2.3 的范围）；软件后端金样进 CI；term-core 最小解析接上真实 zsh / pwsh；macOS 输入法完整；Windows IMM32、Linux GTK 输入法在虚拟机里最小验证；外壳快捷键「第一道分发」的契约测试（[docs/06](../../06-shell-nsh.md) 第 6 节） | — |
| **M3 验收与报告** | 第 6–7 周 | macOS 验收清单（[docs/12](../../12-roadmap.md) 第 2 节「共用」与「macOS」）全部通过；按键到帧提交的埋点数据；`docs/spike-report.md`；更新 docs/06、12、15；S1 要冻结的接口清单 | **G2 = P0a 出口**（2.8 节） |

#### 2.5.1 执行顺序与实施计划的划分

G1 要回答的是 P0 里不确定性最大的问题（nsh 能否在三平台嵌入 wgpu 画布），所以它必须最先动工，不能排在确定性高的工作后面：

| 计划 | 内容 | 谁做、何时 |
|---|---|---|
| 计划 1：骨架与平台无关核心（[已写](../plans/2026-12-06-p0a-plan1-skeleton-core.md)） | Task 1 是 workspace 与三平台 CI；其余是 term-core 最小实现、`berth-pty`、`berth-rec` 与两项人工任务 | Task 1 最先做，完成即开始计划 2。其余 Task 全部可自动验证，交给 agent 作为后台线，与计划 2 并行，不在 G1 的关键路径上 |
| 计划 2：三平台嵌入 spike（[已写](../plans/2026-12-07-p0a-plan2-embedding-spike.md)） | 固定 nsh rev 并阅读源码；nsh 空窗口；`ShellHost` / `CanvasHost` / `FrameSink` 接口草案；三平台各自把纯色 wgpu 画面嵌进 nsh；焦点、resize、键盘路由。产出 G1 的结论 | 负责人的前台线，Task 1 完成后立即开始；在动手前写，因为要先读 nsh 当时的源码 |
| 计划 3：渲染器与字体后端（[已写](../plans/2026-12-07-p0a-plan3-renderer-fonts.md)） | `berth-render`、`FontBackend` 与三个字体后端、图集、金样 | G1 通过后；依赖计划 1 的 `RenderGrid` |
| 计划 4：输入法、集成与验收（[已写](../plans/2026-12-08-p0a-plan4-ime-integration.md)） | 三平台输入法、`berth-app` 接上 term-core 与 `berth-pty`、macOS 验收清单、延迟埋点、`spike-report` | 计划 2、3 之后 |

虚拟机环境（Windows 11 ARM 上跑 x64 构建、Linux aarch64）的搭建属于 M0，和 Task 1 同时进行：它占用的是日历时间，不是工作量。

### 2.6 工作线与分工

| 线 | 内容 | 主要 crate |
|---|---|---|
| T1a / T1b / T1c | macOS / Windows / Linux 宿主视图（嵌入、FrameSink、焦点、resize、输入法） | `berth-host-*`、`berth-shell` |
| T2 | 渲染器与字体后端 | `berth-render`、`berth-font-*` |
| T3 | 持有进程与协议 v0 | `berth-pty` |
| T4 | term-core 最小解析、录制器 | `term-core`、`tools/berth-rec` |
| T5 | workspace、CI、依赖检查、PR 模板 | 根目录、`.github/` |

AI agent 承担的每个任务都必须带自动化验证（单测、金样或 CI 中的无界面测试），并以接口为边界，避免跨线修改。

**只能由项目负责人完成**（计划中标注「人工」）：Mac 真机验证（输入法、Retina 与 1x 外接屏切换、VoiceOver）；虚拟机环境搭建与虚拟机里的人工检查；用自己的账号运行真实的 Claude Code、Codex 会话供信号调研录制；G1、G2 的决策。

**信号调研的录制条件**：`berth-rec` 把 agent 发出的终端查询原样交给外层终端，agent 发不发 OSC 7501、用不用某个协议，可能取决于外层终端的应答和 `TERM_PROGRAM` 一类的环境变量。所以每个 agent 至少在两种外层终端下各录一遍：一种支持 OSC 7501 / 7577（如 Rex），一种不支持（如系统自带的 Terminal.app）；录制头记下外层终端的标识，扫描结果同时列出 agent 发出的查询和收到的应答。矩阵里的结论注明是在哪种终端下观察到的。

### 2.7 验证

| 类别 | 内容 | 平台 |
|---|---|---|
| 单测 | term-core 最小解析（喂字节、比较网格；另有一个固定种子的随机输入测试，断言不崩溃、宽字符不留半格）；持有进程协议 v0 编解码 | 三平台 CI |
| 渲染金样 | 离屏渲染 ASCII、CJK、box drawing、下划线，与金样比对；Linux 用 lavapipe，Windows 用 WARP | Linux、Windows CI；macOS 的 Metal 金样在托管 runner 不可用时改为本机必跑 |
| 存活测试 | 无界面：启动 `berth-pty` 跑 shell，杀掉客户端**进程**（`SIGKILL` / `TerminateProcess`，不是只断开一条连接），另一个进程重连后继续读写并补回期间的输出；另测：连接前的输出不丢、不读的客户端被断开且不挡住后来者、大段输入、启动失败能报出原因 | 三平台 CI（Windows 走随包 ConPTY） |
| 进程回收测试 | 带作业控制的交互 shell 下的后台作业、`nohup` 作业在 `kill_tree` 后无残留；`setsid` 逃逸的进程是已知缺口（留到 S1），用例保留并标注 | macOS、Linux CI；Windows 用 Job Object |
| 依赖检查 | `cargo deny check bans` | 三平台 CI |
| 宿主视图冒烟 | 创建窗口与画布并画出一帧；Linux 用 Xvfb；托管 runner 做不到的项标为「本地必跑」，写进 PR 模板 | 视平台 |
| 人工验收 | macOS 清单；虚拟机检查；信号调研录制 | 负责人 |

### 2.8 失败处理与出口标准

**失败处理**

- **G1 某个平台嵌入不通**：记录现象，按 [ADR-0003](../../decisions/ADR-0003-nsh-as-shell.md) 的触发条件评估退路（上游 PR、fork 补丁、该平台改原生外壳只重写视图层）；退路的工作量另立任务，不压缩其他线。
- **虚拟机证明不了的边界**（Windows / Linux 的真实延迟、帧节奏、驱动兼容、输入法）：报告里一律标「待 P0b」，不标「已确认」。
- **Windows 上持有进程脱离不了客户端所在的 Job Object**（Windows Terminal、VS Code、`cargo` 都会把子进程放进「关闭即杀」的 Job，对方不允许脱离时 `CREATE_BREAKAWAY_FROM_JOB` 会被拒绝）：记录在哪些宿主下发生，报告里给出 S1 的做法（例如由常驻的 daemon 而不是客户端拉起持有进程）。

**G2 出口标准**（全部满足才算 P0a 完成）

1. macOS 验收清单全部通过；
2. Windows / Linux 在虚拟机中：嵌入、焦点、resize、`berth-pty`、最小解析、输入法组合均能工作；
3. CI 三平台全绿；
4. [docs/15](../../15-agent-signals.md) 的 agent 信号矩阵填完，并据此给出每个 agent 的状态来源、回合边界、Feed 支持与恢复方式；
5. `docs/spike-report.md` 把每个「待验证」项改标为「已确认」「不支持」或「待 P0b」；
6. 列出 S1 开始时冻结的接口。

**交付物**：workspace 与 11 个 crate、`tools/berth-rec`、`.github/workflows/ci.yml`、`docs/spike-report.md`，以及 docs/06、12、15 的更新。

### 2.9 待决项

| 项 | 处理 |
|---|---|
| nsh 许可证 | 已核对，按 Apache-2.0 使用（2.4）；vendor 时逐 crate 复核 |
| `berth attach` 接持有进程还是经 daemon 转发 | S1 规格定案（第 1 部分） |
| Windows 第三方输入法在 x64 仿真构建下是否可用 | M2 在虚拟机里验证；不可用的记「待 P0b」 |
| Windows Named Pipe 的默认权限允许其他本地用户读取终端输出 | P0a 只在个人虚拟机上运行，可接受；S1 必须加 DACL，写进 spike-report 的「S1 必修」清单 |
| 随包 ConPTY 的 OpenConsole 进程是否要放进 pane 的 Job Object（[docs/03](../../03-daemon.md) 第 5.3 节这样要求，但 `conpty.dll` 不给出它的句柄） | M1 在 Windows 上观察关闭 pane 后 OpenConsole 是否残留，结论写进 spike-report 并更新 docs/03 |
| 根进程退出后仍存活的后代进程由谁回收 | P0a 不处理；S1 的 `ProcessReaper` 定案 |
| P0b 的硬件 | 最晚在 S5b 开始前到位（第 0 节） |
| macOS 托管 runner 能否跑 Metal | M0 验证；不行则 Metal 金样改为本机必跑 |
| 虚拟机里 Windows 的 DX12 / Linux 的 Vulkan 是否可用 | M1 验证；不可用时用软件后端（WARP / llvmpipe）证明管道，性能数据标「待 P0b」 |
| 路线图中 P0 拆为 P0a / P0b 的文档更新 | G2 时随 spike-report 一并修改 [docs/12](../../12-roadmap.md) |
