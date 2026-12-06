# 03 berthd：daemon

状态：设计。daemon 是所有会话、窗格、进程、滚动历史的唯一持有者。Rex 的 server 持有一切状态、herdr-core 的后台运行时也是同一思路（已确认，见 [14](14-references.md)）。

## 1. 进程与职责

| 职责 | 说明 |
|---|---|
| 状态机 | 持有 `State`（会话、窗口、窗格、worktree、agent 状态、设置），用 epoch 版本化 |
| PTY 与 term-core | 每个 pane 一个 PTY 和一个 `TermEngine` |
| 进程回收 | 关闭 pane/worktree 时杀光整棵后代 |
| Git 引擎 | worktree、baseline、diff、回滚，见 [04](04-git-engine.md) |
| ACP 桥 | 启动 agent 子进程，转成 Chat 卡片事件，见第 7 节 |
| 服务 | 本机 UDS / Named Pipe；远端 SSH stdio；将来 QUIC |

生命周期（设计）：首个客户端或 `berth` 命令发现没有 daemon 时拉起它；daemon 不随最后一个客户端退出；用户显式 `berth daemon stop` 或系统关机才结束。**daemon 重启不保留运行中的进程**（herdr 同样「进程不能跨重启存活，只恢复布局和支持 resume 的 agent」，已确认）；恢复靠布局 + OSC 7577 记录（[02](02-protocols.md)）。

## 2. 状态模型（设计）

```rust
pub struct State {
    pub epoch: Epoch,                            // u64，单调递增
    pub sessions: SlotMap<SessionId, Session>,
    pub windows:  SlotMap<WindowId, Window>,     // 客户端窗口的布局状态（可被多个客户端观看）
    pub panes:    SlotMap<PaneId, Pane>,
    pub worktrees: SlotMap<WorktreeId, Worktree>,
    pub settings: Settings,
}
pub struct Pane {
    pub id: PaneId,
    pub worktree: Option<WorktreeId>,
    pub title: String, pub cwd: PathBuf,
    pub size: GridSize,                          // 当前 PTY 尺寸
    pub size_owner: Option<ClientId>,            // 谁决定尺寸（见 08）
    pub status: PaneStatus,                      // 来自 StatusTable 聚合（02）
    pub process: ProcessInfo,                    // pid、启动时间、退出状态
    pub kind: PaneKind,                          // Terminal / AgentChat(AcpSessionId) / DiffView
}
pub struct Worktree {
    pub id: WorktreeId, pub repo: RepoId, pub path: PathBuf, pub branch: String,
    pub turn: Option<TurnId>,                    // 当前 Last-Turn 基线（04）
}
```

滚动历史和屏幕内容**不在 `State` 里**，也不进 SQLite：它们在 term-core 的内存里，由 `ScreenDelta` 单独同步（[08](08-protocol-transport.md)）。

## 3. epoch 状态机与 WAL

规则（设计）：

- 所有对 `State` 的修改只能经 `Command`；daemon 串行应用（单写者），每个成功的命令产生一个 `StatePatch`，epoch + 1。
- 修改先追加到 WAL（SQLite 的 WAL 模式，**不自己写 WAL**，已确认为原方案审核结论）再应用到内存。
- 客户端带着 `last_epoch` 重连：若 WAL 里还保留 `last_epoch+1 ..= now` 的补丁就回放补丁，否则下发全量 `Snapshot`。单向前进，没有回滚。

```mermaid
sequenceDiagram
  participant C as 客户端
  participant D as berthd
  participant DB as SQLite (WAL)
  C->>D: Hello{ proto_ver, last_epoch: 41, client_caps }
  alt WAL 覆盖 42..=45
    D-->>C: StatePatch[42..45]
  else 超出保留范围
    D-->>C: Snapshot{ epoch: 45, state }
  end
  C->>D: Command{ cmd_id, base_epoch: 45, cmd: SplitPane{...} }
  D->>DB: append(patch 46)
  D->>D: apply, epoch = 46
  D-->>C: Ack{ cmd_id, epoch: 46 }
  D-->>C: StatePatch[46]（广播给所有客户端）
```

```rust
pub struct Wal { conn: rusqlite::Connection }   // journal_mode=WAL, synchronous=NORMAL（待基准确认）
impl Wal {
    pub fn append(&mut self, epoch: Epoch, patch: &StatePatch) -> Result<()>;
    pub fn range(&self, from: Epoch, to: Epoch) -> Result<Option<Vec<StatePatch>>>; // None = 已被截断
    pub fn checkpoint(&mut self, keep_last: u64) -> Result<()>;                      // 定期截断旧补丁
}
```

冲突处理：`Command.base_epoch` 落后时，daemon 对「可交换」的命令（改标题、改设置）直接应用，对依赖具体对象的命令（`SplitPane { target }`）检查目标是否仍存在，不存在就返回 `Rejected { reason, epoch }`，让客户端基于最新状态重试（设计）。

## 4. PTY：三平台实现

```rust
pub trait PtyBackend: Send {
    fn spawn(&mut self, spec: SpawnSpec) -> Result<Box<dyn PtyHandle>>;
}
pub trait PtyHandle: Send {
    fn reader(&mut self) -> Box<dyn AsyncRead + Send + Unpin>;   // 子进程输出
    fn writer(&mut self) -> Box<dyn AsyncWrite + Send + Unpin>;  // 写入子进程
    fn resize(&mut self, size: GridSize) -> Result<()>;
    fn root_pid(&self) -> u32;
    fn kill_tree(&mut self, grace: Duration) -> Result<()>;      // 见第 5 节
    fn wait(&mut self) -> BoxFuture<'_, ExitStatus>;
}
pub struct SpawnSpec {
    pub argv: Vec<OsString>, pub cwd: PathBuf, pub env: Vec<(OsString, OsString)>,
    pub size: GridSize, pub pane_tag: PaneTag,   // 注入 BERTH_PANE_ID 等（第 5 节）
}
```

| | macOS | Linux | Windows |
|---|---|---|---|
| 实现 | `rustix` 的 `openpt/grantpt/unlockpt/ptsname`，子进程 `setsid` + `TIOCSCTTY` | 同左 | ConPTY：`CreatePseudoConsole`、`STARTUPINFOEX` + `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`、`ResizePseudoConsole`、`ClosePseudoConsole`（`windows` crate） |
| 最低版本 | macOS 14（nsh 要求，已确认） | GTK 4.14+（nsh 要求，已确认） | Windows 10 1809（build 17763）：`CreatePseudoConsole` 最低版本，已确认（Microsoft Learn）。Windows 10 已于 2025-10-14 停止支持，实际以 Windows 11 为主测试（微软公开日程，已确认） |
| 随包组件 | 无 | 无 | NuGet 包 Microsoft.Windows.Console.ConPTY（`conpty.dll` + `OpenConsole.exe`），2026-12-06 查到的最新为 1.25.261109001，包说明声称支持 10.0.17763.0 及以上（已确认） |

### 4.1 ConPTY 在 v1，以及它和透传的关系

- Windows Terminal 1.22 合并的 PR #17510（“Goodbye VtEngine”）把 ConPTY 从「解析 VT → 存进控制台缓冲 → 再重新生成 VT」改成把 Console API 调用直接翻译成 VT，应用写出的 VT 基本原样透传，DCS 透传也一并修好（已确认来源 PR）。
- 这个改动在 OpenConsole / conpty.dll 里，跟着 Windows Terminal 和 NuGet 包发布；系统自带的 conhost 何时带上取决于 Windows 版本（待验证）。**所以 v1 必须随包带 `conpty.dll` + `OpenConsole.exe`**，才能在 1809 以上得到一致行为（设计）。原方案说「ConPTY 吞掉 OSC/Kitty」只对旧行为成立（已确认为部分过时）。
- 仍要验证（待验证）：① ConPTY 向终端请求 win32-input-mode（DECSET 9001），term-core 要支持它的编码；② Kitty 键盘协议是否能穿过 ConPTY；③ resize 时 ConPTY 可能自己重绘一屏；④ OSC 7501/7577/133 原样透传。这四项都放进 P0 spike 验收（[12](12-roadmap.md)）和 ConPTY 回放语料（[11](11-testing-perf.md)）。

## 5. 进程回收

目标：关闭 pane、worktree 或 daemon 时，不留孤儿进程（`npm run dev`、测试服务器、agent 的后台任务）。

### 5.1 Linux（设计）

1. 首选 cgroup v2：每个 pane 一个子 cgroup，关闭时写 `cgroup.kill`。机制没问题，但**普通用户要先拿到委派的子树**（`systemd-run --user --scope`），没有 systemd 的服务器和容器做不到（已确认，原方案审核「存疑」）。
2. 退路：`prctl(PR_SET_CHILD_SUBREAPER)`，让 daemon 收养孤儿，再自己遍历后代。
3. 启动时探测 cgroup 委派是否可用，把选择记入 daemon 日志和 `berth doctor`。

### 5.2 macOS（设计）

**不能用 kqueue 递归追踪**：XNU 的 `bsd/sys/event.h` 写明 `NOTE_TRACK`、`NOTE_CHILD` 从 10.5 起不再支持（已确认）。`setsid` 或 daemonize 的孙进程会离开原进程组并被 launchd 收养，`killpg` 杀不到（已确认）。能用的做法：

1. 高频轮询进程树（libproc：`proc_listallpids` + `proc_pidinfo(PROC_PIDTBSDINFO)` 取 ppid），记下每个 pane 的所有后代及其启动时间；轮询间隔默认 250 ms，负载下自适应（估算，待实测 CPU 占用）。
2. 给 pane 的根进程注入环境变量标签 `BERTH_PANE_ID=<id>`；清理时扫描同用户进程的环境（`sysctl KERN_PROCARGS2`）找出带标签但已逃离树的进程（读取他进程环境的权限边界、hardened runtime 的影响，待验证）。
3. 对已知 pid 用 kqueue `EVFILT_PROC` + `NOTE_EXIT` 只监听「直接已知进程」的退出，不用于追踪新进程。
4. 清理流程：先对整棵树 `SIGHUP`，等待宽限期（默认 2 s，设计），再 `SIGKILL` 剩余；最后再扫一遍标签。

### 5.3 Windows（设计）

- Job Object + `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`。没有它 Windows 上同样留孤儿（已确认，原方案审核结论）。
- 创建进程时用 `PROC_THREAD_ATTRIBUTE_JOB_LIST` 直接把子进程放进 Job，避免「`CREATE_SUSPENDED` 再 `AssignProcessToJobObject`」的竞态（该属性的最低系统版本待验证）。不开 `BREAKAWAY_OK`；OpenConsole 进程也放进同一个 Job。
- 关闭 pane：先 `ClosePseudoConsole`，给宽限期，再 `TerminateJobObject`。

```rust
pub trait ProcessReaper: Send {
    fn adopt(&mut self, pane: PaneId, root_pid: u32) -> Result<()>;
    fn descendants(&self, pane: PaneId) -> Vec<ProcInfo>;       // 诊断与 UI（"此 pane 有 N 个后台进程"）
    fn reap(&mut self, pane: PaneId, grace: Duration) -> Result<ReapReport>;
}
// 实现：CgroupReaper / SubreaperReaper（Linux）、PollingReaper（macOS）、JobObjectReaper（Windows）
```

## 6. daemon IPC 概要

| 平台 | 机制 | 安全措施（设计） |
|---|---|---|
| macOS | UDS，放在 0700 目录 | `getpeereid` 校验对端 uid |
| Linux | UDS，放在 `$XDG_RUNTIME_DIR` | `SO_PEERCRED` 校验 |
| Windows | Named Pipe，名字带用户 SID | DACL 只给当前用户；`PIPE_REJECT_REMOTE_CLIENTS`；首个实例加 `FILE_FLAG_FIRST_PIPE_INSTANCE` 防抢占；tokio 有 `named_pipe` 模块 |

Windows 10 1803 起也有 AF_UNIX，但权限控制不如命名管道直接（已确认可用性，权限比较为设计判断）。消息格式与传输见 [08](08-protocol-transport.md)。

## 7. ACP 桥接

ACP（Agent Client Protocol）是基于 JSON-RPC 2.0 的协议，agent 通常作为客户端的子进程运行（已确认，agentclientprotocol.com 概览）。

已确认的方法（来自协议概览）：

| 方向 | 方法 |
|---|---|
| Client → Agent | `initialize`、`authenticate`、`session/new`、`session/prompt`；可选 `session/load`、`session/set_mode`、`logout`；通知 `session/cancel` |
| Agent → Client | `session/request_permission`（基线方法）；可选 `fs/read_text_file`、`fs/write_text_file`、`terminal/create`、`terminal/output`、`terminal/release`、`terminal/wait_for_exit`、`terminal/kill`、`elicitation/create`；通知 `session/update`（消息块、工具调用、计划、命令更新、模式变化等） |
| 约定 | 路径必须是绝对路径；行号从 1 开始；属性键 camelCase |

Berth 的做法（设计）：

```mermaid
flowchart LR
  UI["Agent Chat 卡片（nsh List）"] <-->|"ChatEvent / ChatCommand"| D["berthd ACP 桥"]
  D <-->|"stdin/stdout JSON-RPC"| A["agent 子进程（ACP）"]
  D -->|"terminal/* 请求"| PTY["新建 pane + PTY（term-core）"]
  D -->|"fs/* 请求"| FS["工作区文件（限定在 worktree 内）"]
  D -->|"session/request_permission"| UI
```

- ACP 桥是 daemon 里的一个任务，每个 ACP 会话一个 agent 子进程（也受进程回收管辖，第 5 节）。
- `terminal/*` 由 Berth 用普通 pane 实现：agent 要「开终端跑命令」时，Berth 开一个可见的 pane，用户能看到、能接管。
- `fs/*` 限制在该 worktree 路径内；越界请求拒绝并提示（设计）。
- `session/request_permission` 转成 Chat 卡片上的批准/拒绝按钮，同时把 pane 状态置为 `blocked(kind=permission)`。
- **「ACP 卡片流和原始终端一键无缝切换」不成立**（已确认）：ACP 进程的 stdout 是 JSON-RPC，不是 TUI。所谓切换是两个进程按 session id 交接会话（Orca 的 Chat UI 与 CLI 互切就是这样），前提是 agent 支持 `session/load`（待逐个 agent 验证）。Berth 的 UI 把它做成「在 CLI 中继续」「回到卡片视图」两个动作，交接时先结束一个进程再启动另一个（设计）。
- ACP 卡片流整体放在 P3 之后（[12](12-roadmap.md)）。

## 8. 错误与可观测性（设计）

- 结构化日志（tracing），按 pane、会话打标签；日志里不得记录 PTY 内容和 `OSC7577_TOKEN`。
- `berth doctor` 输出：回收方式（cgroup / subreaper / polling / job）、ConPTY 来源（随包 / 系统）、wgpu 后端、各平台特性探测结果。
- 崩溃保护：每个 pane 的 PTY 读循环和 term-core 解析放在独立任务里，panic 隔离到单个 pane（`catch_unwind` + 标记该 pane 为 `crashed`，设计）。
