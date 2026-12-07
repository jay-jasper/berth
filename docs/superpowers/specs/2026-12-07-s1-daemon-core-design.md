# S1：daemon 核心 设计

- 日期：2026-12-07
- 状态：负责人已审阅通过（2026-12-07）
- 依据：[总体规划第 1 部分](2026-12-06-berth-plan-and-p0a-spike-design.md)（S1 的范围与验收）；[spike-report](../../spike-report.md) 的「S1 冻结的接口」「已知问题与 S1 必修」；[docs/03](../../03-daemon.md)、[docs/08](../../08-protocol-transport.md)、[docs/10](../../10-agent-cli.md)；ADR-0008、0009、0010、0012
- 范围：第 1 部分的子项目 S1。S1b（客户端连 daemon）、S2（agent 集成）、S3（Git）各自另写规格

## 1. 意图

把 P0a 的「窗口进程直接连持有进程」换成正式架构：一个常驻的 daemon `berthd` 管理所有 pane，命令行 `berth` 操作它。S1 结束时，用户在自己现有的终端（Rex、iTerm2 等）里用 `berth attach` 使用 daemon 管理的 pane，**daemon 崩溃、被杀或升级都不会丢掉里面的 shell 和 agent**。

为什么现在做（ADR-0012「价值先行」）：先交付不依赖 Berth 自己窗口的闭环，尽早开始自用，自用过程同时产出 term-core 的真实回放语料（S4）。S1 是 S1b、S2、S3 共同的地基。

## 2. 目标、非目标、反目标

**目标**

1. `berthd`：常驻进程，单写者状态机（ADR-0008 三层状态），本机 IPC 服务多个客户端；每个 pane 一个 `berth-pty` 持有进程，由 daemon 拉起；daemon 重启后重新连上所有存活的持有进程。
2. `term-proto`：daemon ↔ 客户端协议的类型与编码（prost，ADR-0010），帧格式与握手（docs/08 第 1–2 节），schema 快照测试与黄金字节测试。
3. `berth` 命令行：`daemon start|stop|status`、`ls`、`pane new|close|send|capture|resize`、`attach`。
4. `berth attach`：在用户的终端里透传 pane 的原始字节（ADR-0012），经 daemon 转发（第 5 节，已定）；重新 attach 时恢复终端模式（5.6，已定）。
5. spike-report 的 S1 必修项第 1–4 条（第 7 节）。

**非目标（属于后续子项目）**

- Berth 自己的窗口连 daemon、`StatePatch` 镜像、侧栏（S1b）；按键延迟 p99 的修复也在 S1b（问题在窗口主线程的调度，spike-report 验收第 8 项）。
- agent 状态、hook、OSC 7501、Feed、通知（S2）；worktree、Git（S3）；term-core 完整兼容与查询应答（S4）。S1 只从 S4 提前做 attach 必需的模式跟踪（5.6）。
- 远端 proxy、QUIC、手机端（S6 及以后）；`ScreenDelta` / `ScreenSnapshot` 的屏幕同步（S1b 才有消费方）。

**反目标（即使能工作也算失败）**

- 用户输入的内容（包括密码）写进磁盘：数据流永不落盘（ADR-0008）。
- daemon 的任何故障（崩溃、panic、解析器缺陷、被 `kill -9`）导致 shell 或 agent 退出。
- 其他本机用户能连上 daemon 或持有进程、读到终端输出。
- `berth` 命令在 agent 的 hook 里失败导致 agent 失败（S2 才有 hook，但 CLI 的退出码约定现在就定）。

## 3. 约束

- 第 0 节的约束不变：1 人主导、AI agent 编写；Mac 真机 + Windows / Linux 只靠 CI（虚拟机检查仍暂缓）；CI 手动触发；直接在 main 上提交。
- `berth-pty` 保持极小：无解析器、无异步运行时（ADR-0009）。
- 协议载荷用 prost，直接 derive，不写 `.proto`、不做代码生成（ADR-0010）。
- `deny.toml` 的禁止列表不变。

## 4. 方案

### 4.1 考虑过的做法

attach 怎么拿到 pane 的字节（总体规划第 1 部分点名必须在 S1 冻结协议前定案）：

| 做法 | 取舍 |
|---|---|
| **A. 经 daemon 转发**（选定） | 持有进程保持「单客户端」（ADR-0009 的极小原则）；daemon 崩溃时 attach 画面中断，但进程不受影响，daemon 重启后重新 attach 即可 |
| B. 持有进程支持多个订阅者 | daemon 崩溃时画面也不断；代价是持有进程要管多连接、协议变复杂 |

**负责人选 A**（2026-12-07）。理由：验收要证明的是「agent 不丢」而不是「画面不断」，daemon 崩溃应当罕见。

daemon 内部的并发模型：

| 做法 | 取舍 |
|---|---|
| **tokio**（选定，实现方的判断） | Named Pipe 与 UDS 都有现成的异步支持（`tokio::net::windows::named_pipe`、`UnixListener`）；多客户端 + 每 pane 一条持有进程连接，连接数随 pane 增长，适合异步 |
| 线程 + 通道（P0a `berth-session` 的做法） | 每条连接一两个线程；pane 多时线程数膨胀，Windows 的命名管道多实例要自己管 |

持有进程连接复用 `berth-pty` 的同步客户端库，放在阻塞线程里（`spawn_blocking`），不改持有进程协议 v0。

### 4.2 进程与 crate

```mermaid
flowchart LR
  subgraph User["用户的终端（Rex / iTerm2 …）"]
    A["berth attach"]
  end
  CLI["berth（其他命令）"]
  D["berthd<br/>State + 每 pane 一个 term-core"]
  H1["berth-pty（pane 1）"]
  H2["berth-pty（pane 2）"]
  A <-->|"term-proto：Attach 数据流<br/>（原始字节）"| D
  CLI <-->|"term-proto：Command / 查询"| D
  D <-->|"持有进程协议 v0"| H1
  D <-->|"持有进程协议 v0"| H2
```

| crate | 内容 |
|---|---|
| `term-proto`（新） | 消息类型（prost derive）、帧编解码、握手、版本与 caps；schema 快照测试、黄金字节测试。不依赖 tokio，编解码是纯函数 |
| `berthd`（新，库 + 可执行文件） | 状态机、持久化（SQLite）、IPC 服务、pane 运行时、attach 转发、持有进程发现 |
| `berth-cli`（新，可执行文件名 `berth`） | 子命令、拉起 daemon、attach 的终端处理（raw 模式、脱离键、尺寸跟随） |
| `berth-session`（已有） | daemon 的 pane 运行时复用其中的 `ReplyGate` 与重连重放。公开 API 保持兼容：P0a 的 `berth-app` 到 S1b 之前继续直接连持有进程、CI 冒烟保持绿色（实现方的决定，见第 8 节） |
| `berth-pty`（已有） | 协议 v0 不变；补第 7 节的安全项；`kill_tree` 的回收改进 |

## 5. 设计

### 5.1 状态（ADR-0008）

S1 的 `State` 只放 S1 用得到的部分，类型按 docs/03 第 2 节的正式形态定义，字段只增不减：

| 层 | S1 内容 |
|---|---|
| 持久 | pane 记录：`PaneId`、持有进程的会话 id（socket 名）、argv、cwd、创建时间；会话（S1 只有一个默认会话） |
| 易失 | pane 的尺寸、`size_owner`、标题（OSC 0/2）、退出码、attach 状态 |
| 数据流 | 输入、尺寸变化、输出字节，永不落盘 |

- 单写者：所有修改经 `Command`，串行应用，成功时 epoch + 1 并产生 `StatePatch`；补丁环形缓冲（默认 4096）只在内存。
- 持久层变化时 upsert 进 SQLite（`rusqlite`，WAL 模式）；S1 的表：`panes`、`meta`（schema 版本）。
- `Hello` 带 `(instance, last_epoch)`：实例相同且补丁覆盖就回放，否则 `Snapshot`。S1 的消费方是 CLI（`berth ls` 取 `Snapshot` 即可），补丁回放留给 S1b，但协议和环形缓冲在 S1 就实现并测试。
- 测试保证数据流消息进不了持久化路径（ADR-0008 后果一节）。

### 5.2 daemon 生命周期

- 拉起：`berth` 的任何命令发现 daemon 不在时拉起它（docs/03 第 1 节），等它的 socket 就绪（超时 5 秒）。`berth daemon start` 显式拉起。
- daemon 与调用方脱离：Linux 上有 systemd 用户实例时用 `systemd-run --user --scope` 拉起，让 daemon 及其持有进程离开启动它的终端标签页所在的 cgroup（否则关掉那个标签页会连带结束它们）；没有 systemd 时退回 `setsid`，`berth daemon status` 标明「随登录会话结束」。macOS 与其余 Unix 用 `setsid` 并重定向标准流；Windows 上 `DETACHED_PROCESS` + `CREATE_BREAKAWAY_FROM_JOB`。调用方所在的 Job 不允许脱离时（Windows Terminal、VS Code 等），记录原因并以退出码失败，`berth daemon status` 给出说明——不静默降级成会随终端关闭而结束的 daemon（spike-report：规格 2.8 的 Job Object 一条由此解决：持有进程由 daemon 拉起，只要 daemon 脱离成功，持有进程就继承这个状态）。
- 单实例：daemon 启动时独占 socket（Unix：锁文件 + socket；Windows：`FILE_FLAG_FIRST_PIPE_INSTANCE`）；第二个实例立即退出。
- 结束：`berth daemon stop` 或系统关机。daemon 退出不结束持有进程。
- 日志：写入运行目录下的轮转文件，`berth daemon status` 显示路径。

### 5.3 持有进程的拉起与重新发现

- pane 创建：daemon 生成 `PaneId`，用 `spawn_holder` 拉起 `berth-pty`（会话 id = `berthd-<PaneId>`；前缀 `berthd-` 与 P0a 窗口用的 `berth-spike-` 等区分），写入 pane 记录，然后连接。
- 环境：`NewPane` 带 `env`（全量），由发起命令的 `berth` 填入它所在 shell 的环境——不用 daemon 自己那份（daemon 常驻，它的环境是第一次拉起它的那个 shell 的旧快照：`PATH`、API key、`SSH_AUTH_SOCK` 都会过期）。覆盖 `TERM=xterm-256color`、`COLORTERM=truecolor`；`TERM_PROGRAM` 等保留调用方的值（attach 时画面由用户的终端绘制，agent 据此选择通知与状态协议是对的）；另设 `BERTH_PANE_ID`。
- daemon 启动时恢复：读 SQLite 里的 pane 记录，逐个用 `RESUME_OLDEST` 重连；连上的恢复为活动 pane，连不上的（持有进程已结束）标为已退出并保留一条记录，`berth ls` 显示，`berth pane close` 清除。运行目录里有、SQLite 里没有、且名字带 `berthd-` 前缀的持有进程 socket（daemon 在写记录前崩溃）也尝试连接并补记；其他前缀的一律不碰（持有进程只服务一个客户端，接管会断开别人的连接）。
- 屏幕恢复：重连后把持有进程环形缓冲里的历史喂给该 pane 的 term-core，`ReplyGate` 保证不重复应答（P0a 已验证）。这比 ADR-0009 的「P2 空屏 + 抖动尺寸」更好，缓冲溢出时才退回抖动。
- 持有进程的可执行文件：来源是与 daemon 同目录的 `berth-pty`（取代 P0a 测试用的「沿上级目录查找」，审查推迟项）。拉起前复制到数据目录下按内容哈希命名的版本目录（`holders/<hash>/berth-pty`），从那里启动：老 pane 继续用老版本（ADR-0009），Windows 上重新构建或安装时不会因为程序正在运行而无法覆盖。找不到来源时 pane 创建失败并给出路径。

### 5.4 IPC 与协议（term-proto）

- 传输：macOS / Linux 用 UDS，放在仅当前用户可访问（0700）的运行目录；Windows 用 Named Pipe，名字带用户 SID。
- 帧：docs/08 第 1.1 节的格式（`len:u32 | kind:u8 | flags:u8 | payload`），S1 不压缩；单帧上限 16 MiB。
- S1 实现的帧种类：`Hello`、`HelloAck`、`Command`、`Ack/Rejected`、`StatePatch`、`Snapshot`、`Ping/Pong`、`Bye`、`PaneInput`、`PaneResize`，加 S1 新增的 attach 数据流（5.5）与查询类请求（`Capture`）。`ScreenDelta` 一族的类型定义先占好标签号，S1 不实现。
- S1 的 `Command`：`NewPane { argv, cwd, size, env }`、`ClosePane { pane, grace_ms }`、`SetTitle`（易失）、`ClaimSizeOwner`。其余 docs/08 列出的命令先占标签号，收到时回 `Rejected { Unsupported }`。
- `PaneInput`：S1 支持 `Text`、`Raw`（CLI `--raw` 与 attach）、`Key`（按 term-core 当前模式编码，复用 `encode_key`）；`Paste`、`Mouse`、`Focus` 先占标签号。
- 兼容性测试（ADR-0010）：schema 快照测试导出所有消息的「字段名 → 标签号」表，与仓库里的基准文件比对，只允许新增；黄金字节测试保存 S1 版本编码的样本，以后每个版本都必须能解码。

### 5.5 attach（ADR-0012，做法 A）

```mermaid
sequenceDiagram
  participant T as 用户的终端
  participant A as berth attach
  participant D as berthd
  participant H as berth-pty
  A->>D: Attach{ pane, size }
  D->>D: 记为该 pane 的 attach 端（已有则拒绝或按 --force 接管）
  D-->>A: 当前屏幕（由 term-core 状态生成的 ANSI）
  D->>H: Resize 抖动一次（触发全屏程序重绘）
  loop 透传
    H-->>D: 输出字节
    D->>D: 喂给 term-core（并行解析，用于 capture / 状态）
    D-->>A: 同一份原始字节
    A-->>T: 原样写出
    T-->>A: 用户按键（终端已编码）
    A->>D: PaneInput::Raw
    D->>H: 写入 PTY
  end
  A->>D: Detach（Ctrl+\ 两次）
```

- **画面衔接**：attach 时先发一份由 term-core 当前状态生成的 ANSI：终端模式（5.6）、主屏或备用屏、清屏、逐行写字符与 SGR、定位光标与光标可见性；再接实时字节；然后抖动一次 PTY 尺寸让全屏程序重绘。不重放原始历史字节：用户的终端会应答其中的查询，应答又被当作输入写回 PTY。
- **终端查询由谁应答**：有 attach 端时，查询原样到达用户的终端，由它应答（应答作为输入回到 PTY），daemon 里的 term-core **不应答**，否则会应答两次；没有 attach 端时 daemon 应答（P0a 的 `ReplyGate` 行为），避免 agent 等不到应答。切换点以 daemon 处理到的输出偏移为准。
- **尺寸**：attach 端成为 `size_owner`；用户的终端窗口变化时（SIGWINCH / Windows 控制台事件）发 `PaneResize`；脱离后所有权释放，尺寸保持不变。
- **独占**：同一 pane 同时只有一个 attach 端（ADR-0012）；第二个 `berth attach` 默认失败并提示，`--force` 接管（旧端收到 `Detached` 后退出）。
- **脱离**：默认 `Ctrl+\` 连按两次（1 秒内），可用 `--detach-key` 改。daemon 断开时 attach 打印「daemon 连接已断开，pane 仍在运行」并以非零码退出；终端模式总能恢复（panic 与信号路径都恢复 raw 模式）。
- **终端模式**：`berth attach` 把用户的终端切到 raw 模式，退出时恢复。Windows 上开启 VT 输入输出（`ENABLE_VIRTUAL_TERMINAL_INPUT` / `PROCESSING`）。

### 5.6 终端模式的跟踪与恢复（负责人决定：做，2026-12-07）

程序只在启动时设置一次终端模式，改变尺寸时不会重发；重新 attach 的终端若不恢复这些模式，Claude Code 的多行粘贴会在第一个换行处被提交，全屏程序的画面会错乱。S1 从 S4 提前做这一块：

| 模式 | 序列 | attach 时 | 脱离时（复原用户的终端） |
|---|---|---|---|
| 备用屏幕 | `?1049`（及 `?47`、`?1047`） | 先进入备用屏再画该屏内容；主屏内容保留在 term-core 里 | 离开备用屏 |
| 括号粘贴 | `?2004` | 恢复 | 关闭 |
| 应用光标键 | `?1` | 恢复 | 关闭 |
| 光标可见性 | `?25` | 恢复 | 打开 |
| 鼠标上报 | `?1000`、`?1002`、`?1003`、`?1006`、`?1015` | 恢复 | 全部关闭 |
| 焦点上报 | `?1004` | 恢复 | 关闭 |
| Kitty 键盘协议 | `CSI > flags u` / `CSI < u` 的标志栈 | 按栈顶标志压一次 | 弹出 attach 时压入的那一层 |
| modifyOtherKeys | `CSI > 4 ; n m` | 恢复 | `CSI > 4 m` |

- term-core 增加：主屏 / 备用屏两套网格（备用屏无滚动历史）、上表各模式的状态、Kitty 键盘标志栈。这些同时让 daemon 的 `encode_key`（`PaneInput::Key`）按正确的模式编码。
- 不在 S1：滚动历史（attach 只恢复当前屏）、同步输出 `?2026`（透传时由用户的终端处理）、其他 S4 项。
- 测试：对每种模式，喂入「设置模式 + 内容」→ 生成 attach 画面 → 在一个干净的 term-core 里重放这份画面 → 两边模式与屏幕一致；脱离序列把每种模式复原。

### 5.7 CLI（docs/10 的子集）

```text
berth daemon start | stop | status
berth ls [--json]
berth pane new [--cwd D] [--size COLSxROWS] [-- CMD...]   # 默认 $SHELL / %COMSPEC%；打印 PaneId
berth pane close PANE [--grace 2s]
berth pane send PANE (--text T | --stdin | --raw HEX) [--enter]
berth pane capture PANE [--lines N]                        # 当前屏幕文本（term-core）
berth pane resize PANE COLSxROWS
berth attach PANE [--force] [--detach-key KEY]
```

- `--json` 与退出码按 docs/10 第 3–4 节；S1 先给 `ls`、`pane new`、`daemon status` 加 `--json`。
- `PANE` 接受完整 id 或唯一前缀。

### 5.8 关闭与回收

- `ClosePane`：持有进程的 `kill_tree`（宽限后强制），收到 `Exited` 后删除 pane 记录。
- shell 自己退出：pane 标为已退出，保留到用户 `close`（`berth ls` 能看到退出码）。

## 6. 测试与验收

**自动（三平台 CI）**

- `term-proto`：编解码往返、帧边界与超限、未知 kind / 未知 oneof 的处理、schema 快照、黄金字节。
- `berthd`：状态机（命令 → 补丁 → epoch）、补丁环形缓冲与 `Snapshot` 决策、持久化往返、数据流不落盘；集成测试在临时运行目录里起 daemon，跑真 shell：新建、输入、capture、关闭。
- **daemon 重启不丢进程**（S1 验收的自动版）：新建 pane 运行一个持续输出的进程 → 杀掉 daemon（Unix 上 `SIGKILL`，Windows 上 `TerminateProcess`）→ 重启 daemon → 同一 pane 仍在、进程仍在、capture 里有重启前后的输出。
- attach：用伪终端驱动 `berth attach`（Unix），检查画面衔接、输入透传、脱离键、终端模式恢复与复原（5.6）；Windows 只测编译与非交互路径。
- 环境：新 pane 里 `env` 能看到调用方 shell 的变量，而不是 daemon 启动时的。
- 安全项：第 7 节每条一个测试。

**人工（Mac 真机）**

- 在 Rex 里 `berth attach` 一个运行 Claude Code 的 pane，正常使用；`kill -9` daemon 后 attach 退出、`berth daemon start`、再 attach，agent 仍在、画面恢复，多行粘贴不会被提前提交。在 pane 里开 vim 后脱离再 attach，画面正确；脱离后用户的终端没有残留的鼠标上报或备用屏。
- 在 iTerm2 或 Terminal.app 里重复一次（用户终端不同、应答查询的终端不同）。

## 7. S1 必修项（spike-report）

| # | 项 | S1 的做法 |
|---|---|---|
| 1 | Windows Named Pipe 的 DACL | daemon 管道与持有进程管道都设只允许当前用户 SID 的 DACL，`PIPE_REJECT_REMOTE_CLIENTS`；测试：用另一个 SID 的安全描述符检查（CI 上能做到的程度） |
| 2 | Unix 对端 uid 校验 | daemon 与持有进程的 socket 接受连接后用 `getpeereid`（macOS）/ `SO_PEERCRED`（Linux）校验 uid，不同则断开 |
| 3 | ConPTY 关闭后客户端不退出 | 保留 3 秒宽限 + `TerminateJobObject`；补测 OpenConsole 是否在 Job 里（CI 上看进程树），结论更新 docs/03 第 5.3 节 |
| 4 | `setsid` 逃逸与 `ProcessReaper` | Linux：持有进程设 `PR_SET_CHILD_SUBREAPER`，孤儿进程归它回收，`kill_tree` 扫描「会话 + 以持有进程为祖先」两类；macOS：给根进程环境加 `BERTH_PANE_ID`，`kill_tree` 额外按环境标签查找（`sysctl KERN_PROCARGS2`）；P0a 里 `#[ignore]` 的测试转正 |
| 5 | 按键延迟 p99 | 不在 S1（见非目标），S1b 处理 |

## 8. 实现方已做的决定（负责人可推翻）

- daemon 内部用 tokio；持有进程连接用 `spawn_blocking` 包住同步客户端库（4.1）。
- attach 画面由 term-core 状态生成，不重放原始历史；有 attach 端时由用户的终端应答查询，没有时 daemon 应答（5.5）。
- Windows 上 daemon 脱离不了调用方的 Job 时报错，不静默降级（5.2）。
- daemon 重启后用持有进程的历史缓冲重建屏幕（5.3）。
- 新 pane 的环境取自发起命令的 shell；`TERM_PROGRAM` 保留调用方的值（5.3）。
- Linux 用 `systemd-run --user --scope` 拉起 daemon（5.2）。
- P0a 的 `berth-app` 到 S1b 前保持可用；daemon 只接管 `berthd-` 前缀的持有进程（4.2、5.3）。
- 持有进程程序按内容哈希复制到版本目录再启动（5.3）。

## 9. 留给实现方（不影响用户可见的结果）

- 运行目录的具体位置（macOS `$TMPDIR/berth-<uid>`、Linux `$XDG_RUNTIME_DIR/berth`、Windows `%LOCALAPPDATA%\Berth\run`）与文件命名。
- 日志轮转大小与保留份数。
- `PaneId` 的格式（短且可读，支持前缀匹配）。
- 由 term-core 屏幕生成 ANSI 的细节（只需覆盖 term-core 已有的属性：前景、背景、粗体、反色）。
- 慢的 attach 端的缓冲策略、attach 与 `Capture` 的帧种类编号、SQLite 文件位置、第一下 `Ctrl+\` 的处理、attach 期间 `pane resize` 的行为。
- 计划的拆分：预计 4–5 个计划（协议 → daemon 核心与发现 → term-core 模式跟踪 → CLI 与 attach → 必修项），按依赖顺序执行。

## 10. 交付物

- crate：`term-proto`、`berthd`、`berth-cli`；`berth-session`、`berth-pty` 的改动。
- 文档：本规格；docs/03、08、10 中 attach 改为「经 daemon 转发」的更新；docs/03 第 5.3 节（ConPTY）结论。
- CI：新 crate 进入现有三平台矩阵；daemon 集成测试。
