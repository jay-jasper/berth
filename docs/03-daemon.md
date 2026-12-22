# 03 berthd：daemon

状态：设计。daemon 是所有会话、窗格、滚动历史的唯一持有者；每个 pane 的 PTY 与进程树由一个独立的持有进程 `berth-pty` 托管（[ADR-0009](decisions/ADR-0009-pty-holder-process.md)）。Rex 的 server 持有一切状态、herdr-core 的后台运行时也是同一思路（已确认，见 [14](14-references.md)）。

## 1. 进程与职责

| 职责 | 说明 |
|---|---|
| 状态机 | 持有 `State`（会话、窗口、窗格、worktree、agent 状态、设置），按三层管理（第 3 节） |
| term-core | 每个 pane 一个 `TermEngine`，解析 `berth-pty` 转来的字节；键盘、鼠标、粘贴编码也在这里（[08](08-protocol-transport.md)） |
| PTY 持有进程 | 每个 pane 一个 `berth-pty`：持有 PTY、根进程与进程回收锚点（第 4、5 节） |
| Git 引擎 | worktree、baseline、diff、回滚，见 [04](04-git-engine.md) |
| ACP 桥 | 启动 agent 子进程，转成 Chat 卡片事件，见第 7 节 |
| 注意力与通知 | 未读 / 已读、收件箱、Feed、统一通知管线，见 [16](16-attention.md) |
| agent 适配器 | hook 事件映射、Feed 决定输出、session id 与原生 resume、屏幕规则，见 [15](15-agent-signals.md) |
| 服务 | 本机 UDS / Named Pipe；远端经 SSH 上的 `berth daemon proxy --stdio`；将来 QUIC |

生命周期（设计）：首个客户端或 `berth` 命令发现没有 daemon 时拉起它；daemon 不随最后一个客户端退出；用户显式 `berth daemon stop` 或系统关机才结束。

**S1 的实际形态**（[S1 规格](superpowers/specs/2026-12-07-s1-daemon-core-design.md)，`crates/berthd`）：一个 tokio 进程，所有状态由一个 actor 独占；每个 pane 的持有进程由 daemon 拉起（会话 id `berthd-<运行目录哈希>-<PaneId>`，程序先复制到 `<数据目录>/holders/<内容哈希>/` 再启动）；持久层只有 pane 记录（SQLite `panes` 表）；daemon 启动时先取单实例锁，再按记录重连持有进程、重放其缓冲重建屏幕，Unix 上另接管运行目录里同前缀但没有记录的持有进程；连不上的 pane 标为已退出。自动化测试 `daemon_restart_keeps_panes_and_processes` 在三个平台上验证：daemon 被强制结束后重启，pane 与其中的进程都还在。

**daemon 重启保留运行中的进程**（[ADR-0009](decisions/ADR-0009-pty-holder-process.md)）：进程挂在各自的 `berth-pty` 下，daemon 崩溃、升级、被杀都不影响它们；新 daemon 启动后扫描持有进程目录并重新连上。只有 `berth-pty` 退出或机器重启才会丢进程，后者靠布局 + OSC 7577 记录恢复（[02](02-protocols.md)）。

```mermaid
flowchart LR
  C["客户端 / berth CLI"] <-->|"UDS / Named Pipe"| D["berthd<br/>State + term-core + Git + ACP"]
  D <-->|"每 pane 一条本机连接<br/>原始字节 / resize / 信号 / 退出状态"| H1["berth-pty（pane 1）"]
  D <--> H2["berth-pty（pane 2）"]
  H1 --> P1["PTY + 进程树"]
  H2 --> P2["PTY + 进程树"]
```

## 2. 状态模型（设计）

```rust
pub struct State {
    pub instance: DaemonInstanceId,              // 每次 daemon 启动随机生成；重连时比对（08）
    pub epoch: Epoch,                            // u64，单调递增；只在本实例内有意义
    pub sessions: SlotMap<SessionId, Session>,
    pub windows:  SlotMap<WindowId, Window>,     // 客户端窗口的布局状态（可被多个客户端观看）
    pub panes:    SlotMap<PaneId, Pane>,
    pub worktrees: SlotMap<WorktreeId, Worktree>,
    pub settings: Settings,
}
pub struct Pane {
    pub id: PaneId,
    pub worktree: Option<WorktreeId>,
    pub title: String, pub cwd: PathBuf,         // 易失
    pub size: GridSize,                          // 当前 PTY 尺寸（易失）
    pub size_owner: Option<ClientId>,            // 谁决定尺寸（见 08）
    pub status: PaneStatus,                      // 来自 StatusTable 聚合（02），易失
    pub process: ProcessInfo,                    // pid、启动时间、退出状态
    pub holder: HolderId,                        // 对应的 berth-pty
    pub kind: PaneKind,                          // Terminal / AgentChat(AcpSessionId) / DiffView
}
pub struct Worktree {
    pub id: WorktreeId, pub repo: RepoId, pub path: PathBuf, pub branch: String,
    pub turn: Option<TurnId>,                    // 当前 Last-Turn 基线（04）
}
```

滚动历史和屏幕内容**不在 `State` 里**，也不进 SQLite：它们在 term-core 的内存里，由 `ScreenDelta` 单独同步（[08](08-protocol-transport.md)）。

## 3. 三层状态与 epoch

决定见 [ADR-0008](decisions/ADR-0008-state-layers.md)。

| 层 | 内容 | epoch | 落盘 | 重连时 |
|---|---|---|---|---|
| 持久状态 | 会话、布局树结构、分屏比例（松手时提交）、worktree、设置、OSC 7577 记录 | + 1 | 变化时写快照 | 补丁环形缓冲或 `Snapshot` |
| 易失状态 | 焦点、拖动中的分屏比例、标题、cwd、`PaneStatus`、进度 | + 1 | 不落盘 | 同上 |
| 数据流 | `PaneInput`、`PaneResize`、`ScreenDelta`、滚动历史 | 不占 | 永不落盘 | 不回放，靠 `ScreenSnapshot` |

规则（设计）：

- 对 `State` 的修改只能经 `Command`；daemon 串行应用（单写者），每个成功的命令产生一个 `StatePatch`，epoch + 1。数据流消息不是 `Command`（[08](08-protocol-transport.md)）。
- 补丁保存在内存环形缓冲里（默认最近 4096 个 epoch，设计值），只用于客户端追平；不写盘。
- 持久状态变化时，把当前值 upsert 进 SQLite 的状态快照表；SQLite 自身用 `journal_mode=WAL`。**不保存补丁历史。**
- 客户端带着 `(instance, last_epoch)` 重连：实例相同且环形缓冲覆盖 `last_epoch+1 ..= now` 就回放补丁，否则下发全量 `Snapshot`。daemon 重启后实例号改变，一律发 `Snapshot`。

```mermaid
sequenceDiagram
  participant C as 客户端
  participant D as berthd
  participant DB as SQLite（状态快照）
  C->>D: Hello{ proto_ver, instance: I1, last_epoch: 41, client_caps }
  alt 实例相同且环形缓冲覆盖 42..=45
    D-->>C: StatePatch[42..45]
  else 实例不同或超出范围
    D-->>C: Snapshot{ instance: I1, epoch: 45, state }
  end
  C->>D: Command{ cmd_id, base_epoch: 45, cmd: SplitPane{...} }
  D->>D: apply, epoch = 46
  D->>DB: upsert（仅当改动涉及持久状态）
  D-->>C: Ack{ cmd_id, epoch: 46 }
  D-->>C: StatePatch[46]（广播给所有客户端）
```

```rust
pub struct PatchRing { buf: VecDeque<StatePatch>, cap: usize }   // 内存，追平用
impl PatchRing {
    pub fn push(&mut self, p: StatePatch);
    pub fn range(&self, from: Epoch, to: Epoch) -> Option<Vec<StatePatch>>; // None = 已滚出
}
pub struct Store { conn: rusqlite::Connection }                  // 持久状态快照 + 7577 记录
impl Store {
    pub fn save(&mut self, durable: &DurableState) -> Result<()>;   // 只在持久层变化时调用
    pub fn load(&self) -> Result<Option<DurableState>>;
}
```

冲突处理：`Command.base_epoch` 落后时，daemon 对「可交换」的命令（改标题、改设置）直接应用，对依赖具体对象的命令（`SplitPane { target }`）检查目标是否仍存在，不存在就返回 `Rejected { reason, epoch }`，让客户端基于最新状态重试（设计）。

## 4. PTY：`berth-pty` 持有进程与三平台实现

`berth-pty` 是每个 pane 一个的极小进程（[ADR-0009](decisions/ADR-0009-pty-holder-process.md)）：创建 PTY、启动根进程、做进程回收锚点、保留一个原始输出字节环形缓冲（默认 4 MiB，设计值），通过本机连接把字节转给 daemon。它不含解析器，与 daemon 之间的协议单独版本化、长期稳定。

```rust
/// daemon 侧看到的持有进程句柄
pub trait PtyHolder: Send {
    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin>;   // 子进程输出（经持有进程转发）
    fn input(&mut self) -> Box<dyn AsyncWrite + Send + Unpin>;   // 写入子进程（已由 term-core 编码）
    fn resize(&mut self, size: GridSize) -> Result<()>;
    fn root_pid(&self) -> u32;
    fn kill_tree(&mut self, grace: Duration) -> Result<()>;      // 见第 5 节
    fn wait(&mut self) -> BoxFuture<'_, ExitStatus>;
    fn replay_buffer(&mut self) -> BoxFuture<'_, Result<Bytes>>; // daemon 重启后取回字节（P3 检查点重放用）
}
pub fn spawn_holder(spec: SpawnSpec) -> Result<Box<dyn PtyHolder>>;
pub fn reconnect_holders(dir: &Path) -> Vec<Result<Box<dyn PtyHolder>>>; // daemon 启动时
pub struct SpawnSpec {
    pub argv: Vec<OsString>, pub cwd: PathBuf, pub env: Vec<(OsString, OsString)>,
    pub size: GridSize, pub pane_tag: PaneTag,   // 注入 BERTH_PANE_ID 等（第 5 节）
}
```

daemon 重启后的屏幕恢复：daemon 每 30 秒看一次，离上一份检查点已经有 1 MiB 输出的 pane 把终端状态存成检查点（少于这些不重写：旧的那份加上持有进程缓冲里之后的字节就是现在的样子；正常停下时有新输出的都再存一次）——`term_core::attach::checkpoint`
写出的字节（滚动历史与主屏一行接一行写，折行、OSC 133 标记、命令与退出码、书签（从最后一行往上数，历史上限变小了也对得上）、备用屏、模式、光标、OSC 7501 状态
都在里面），前面加上 daemon 记着的标题（OSC 2）与目录（OSC 7），再记下它对应持有进程输出的第几个字节。存在
`data_dir/checkpoints/<pane>`（目录 0700、文件 0600，先写临时文件再改名、不 fsync——断电时最多读不出来；pane 关掉、
换进程（respawn、唤醒）就删，启动时删掉没有 pane 的）。重启后：先把检查点当成一块输出喂进去（标题、目录、命令标记照常处理），再向持有进程要
那个字节之后的输出接着喂，不抖尺寸。检查点读不出、格式不对、要的那段已经被环形缓冲（4 MiB）挤掉、比持有进程的输出还新（不是这个进程的）：退回只重放缓冲。
喂检查点时不应答任何查询。
回不来的：终端图片、命令输出范围精确到列。生成一次是整份历史（历史满 16 MiB 时几十到上百毫秒），一个 pane 一条消息、做完再排下一个，
中间让输入插进来；写文件在别的线程。

| | macOS | Linux | Windows |
|---|---|---|---|
| 实现（在 `berth-pty` 内） | `rustix` 的 `openpt/grantpt/unlockpt/ptsname`，子进程 `setsid` + `TIOCSCTTY` | 同左 | ConPTY：`CreatePseudoConsole`、`STARTUPINFOEX` + `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`、`ResizePseudoConsole`、`ClosePseudoConsole`（`windows` crate）；持有进程长期持有 `HPCON` 与管道（待 P0 验证） |
| 最低版本 | macOS 14（nsh 要求，已确认） | GTK 4.14+（nsh 要求，已确认） | Windows 10 22H2（build 19045）与 Windows 11（设计评审决定，[ADR-0005](decisions/ADR-0005-three-platforms-equal.md)）。`CreatePseudoConsole` 本身从 1809 起可用（已确认，Microsoft Learn）；Windows 10 已于 2025-10-14 停止支持（微软公开日程，已确认） |
| 随包组件 | 无 | 无 | NuGet 包 Microsoft.Windows.Console.ConPTY（`conpty.dll` + `OpenConsole.exe`），2026-12-06 查到的最新为 1.25.261109001（已确认） |

参考：herdr-core 也用 holder 进程托管终端，core 重启、更新、App 退出都不杀进程（已确认，见 [research](research/2026-12-06-competitive-research.md) 第 2 节 V2）。

### 4.2 Undo Close 与 agent 休眠（设计）

- **Undo Close**（P2，参考 Rex，已确认）：用户关闭 pane、tab 或 worktree 视图时，`berth-pty` 不立即回收进程，保留一段时间（默认 600 s）。期间可以 `UndoClose` 恢复（[08](08-protocol-transport.md)），过期后再按第 5 节回收。关闭 worktree 时这段时间内不删目录。
  - **落地（S5d 计划 1）**：默认 60 秒（不是 600：这段时间进程真的在跑，占端口、改文件、花 token），配置 `[pane] undo_close_secs`。
    由 daemon 记着，不是 `berth-pty`：记录从状态里拿掉（客户端看到的就是没了），终端照收输出；到期时刻存在 SQLite。到期、daemon 停止、删 worktree
    时结束；daemon 崩溃后重启，没到期的接着等、过期的结束。最多留 20 个。和持有进程的连接断着时不当作「已经没了」：一直重连，直到结束了它或者确认它不在。`berth pane close` 仍是立刻结束，`--undo` 才留。
- **重启后恢复（S6c）**：持有进程确认不在、又没收到过退出码的 pane 标为「可恢复」。窗口连上后问一次（每个 pane 一个开关、每种 agent 一个「以后自动恢复」）；
  恢复 = 在原来的目录（shell 最后报的）起默认 shell，等第一个提示符（没有集成的等 2 秒）把 `claude --resume <id>` / `codex resume <id>` 当作打的一行送进去，
  名字跟原来的走，旧记录删掉。目录 1 秒内看不到的不恢复。会话号与最后的目录存在 `pane_extra` 表里；会话结束（`SessionEnd`、程序撤回 OSC 7501）就删掉会话号。
  以 root 运行时只开 shell。会话号只认 UUID；程序自己退出过的 pane 不算可恢复；Codex 退出不报，回到 shell 提示符就当它退出了（要 shell 集成）。
- **Agent 休眠**（P4，默认关闭，[ADR-0014](decisions/ADR-0014-native-resume-signed-approval.md)）：后台空闲且可 resume 的 agent 超过阈值时，结束最久未用的那个，pane 显示占位符；用户回到该 pane 时按原生 resume 拉起。

### 4.3 ConPTY 在 v1，以及它和透传的关系

- Windows Terminal 1.22 合并的 PR #17510（“Goodbye VtEngine”）把 ConPTY 从「解析 VT → 存进控制台缓冲 → 再重新生成 VT」改成把 Console API 调用直接翻译成 VT，应用写出的 VT 基本原样透传，DCS 透传也一并修好（已确认来源 PR）。
- 这个改动在 OpenConsole / conpty.dll 里，跟着 Windows Terminal 和 NuGet 包发布；系统自带的 conhost 何时带上取决于 Windows 版本（待验证）。**所以 v1 必须随包带 `conpty.dll` + `OpenConsole.exe`**（设计）。原方案说「ConPTY 吞掉 OSC/Kitty」只对旧行为成立（已确认为部分过时）。
- 仍要验证（待验证）：① ConPTY 向终端请求 win32-input-mode（DECSET 9001），daemon 的键盘编码要支持它；② Kitty 键盘协议能否穿过 ConPTY——ConPTY 的输入基于 `INPUT_RECORD`，**设计上按「穿不过」处理**，快捷键约定不依赖它（[06](06-shell-nsh.md)），spike 证明能通再放开；③ resize 时 ConPTY 可能自己重绘一屏；④ OSC 7501/7577/133 原样透传。这四项都放进 P0 spike 验收（[12](12-roadmap.md)）和 ConPTY 回放语料（[11](11-testing-perf.md)）。

## 5. 进程回收

目标：关闭 pane、worktree 或 Berth 时，不留孤儿进程（`npm run dev`、测试服务器、agent 的后台任务）。回收以每个 pane 的 `berth-pty` 为锚点：它是该 pane 进程树的根，按 pane 隔离。

### 5.1 Linux（设计）

1. 首选 cgroup v2：每个 pane 一个子 cgroup，关闭时写 `cgroup.kill`。机制没问题，但**普通用户要先拿到委派的子树**（`systemd-run --user --scope`），没有 systemd 的服务器和容器做不到（已确认）。
2. 退路：`berth-pty` 自己设 `prctl(PR_SET_CHILD_SUBREAPER)`，收养本 pane 的孤儿，再遍历后代。
3. 启动时探测 cgroup 委派是否可用，把选择记入日志和 `berth doctor`。

### 5.2 macOS（设计）

**不能用 kqueue 递归追踪**：XNU 的 `bsd/sys/event.h` 写明 `NOTE_TRACK`、`NOTE_CHILD` 从 10.5 起不再支持（已确认）。`setsid` 或 daemonize 的孙进程会离开原进程组并被 launchd 收养，`killpg` 杀不到（已确认）。能用的做法：

1. 轮询进程树（libproc：`proc_listallpids` + `proc_pidinfo(PROC_PIDTBSDINFO)` 取 ppid），以 `berth-pty` 为根记下每个 pane 的所有后代及其启动时间；全局一次扫描、默认 250 ms，负载下自适应（估算，待实测 CPU 占用）。
2. 给 pane 的根进程注入环境变量标签 `BERTH_PANE_ID=<id>`；清理时扫描同用户进程的环境（`sysctl KERN_PROCARGS2`）找出带标签但已逃离树的进程（读取他进程环境的权限边界、hardened runtime 的影响，待验证）。**该标签只用于回收与推断「当前 pane」，不作为权限依据**（第 6 节）。
3. 对已知 pid 用 kqueue `EVFILT_PROC` + `NOTE_EXIT` 只监听「直接已知进程」的退出。
4. 清理流程：先对整棵树 `SIGHUP`，等待宽限期（默认 2 s，设计），再 `SIGKILL` 剩余；最后再扫一遍标签。

S1 的实现（Unix 两个平台共用，`berth-pty/src/pty/unix.rs`）：`kill_tree` 只在关闭时扫描，不常驻轮询。属于 pane 的进程 = 根进程会话的成员 ∪ 根进程的后代（按这一次扫描的 ppid）∪ 环境带 `BERTH_HOLDER=<tag>` 的进程；Linux 上持有进程另设 `PR_SET_CHILD_SUBREAPER`，再加上持有进程的后代。标签变量名定为 `BERTH_HOLDER`（值为每个根进程唯一的串），daemon 与持有进程启动时去掉它。读环境的权限边界（已确认）：同用户的普通程序可读；**Apple 平台二进制（`/bin/sh`、`/bin/sleep`、`/usr/bin/perl` 等）的环境不给别的进程看**，这类进程另立会话且父进程已退出时找不到（已知缺口）。

### 5.3 Windows（设计）

- `berth-pty` 持有一个 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）。没有它 Windows 上同样留孤儿（已确认）。持有进程本身不在该 Job 里，所以 daemon 退出不影响它。
- 创建进程时用 `PROC_THREAD_ATTRIBUTE_JOB_LIST` 直接把子进程放进 Job，避免「`CREATE_SUSPENDED` 再 `AssignProcessToJobObject`」的竞态（Windows 10 22H2 以上可用，待核对）。不开 `BREAKAWAY_OK`；OpenConsole 进程也放进同一个 Job。
- 关闭 pane：先 `ClosePseudoConsole`，给宽限期，再 `TerminateJobObject`。
- S1 结论（Windows CI，`crates/berth-pty/tests/conpty_host.rs`）：随包 ConPTY 的宿主 OpenConsole.exe 由 `CreatePseudoConsole` 以持有进程为父进程启动；`kill_tree`（`ClosePseudoConsole` + 宽限 + `TerminateJobObject`）之后它在 5 秒内退出，不需要另外把它加进 Job。`ClosePseudoConsole` 之后 `cmd.exe` 本身可能不退出，由 `TerminateJobObject` 结束（P0a 已知）。

```rust
pub trait ProcessReaper: Send {           // 在 berth-pty 内实现，daemon 经持有进程协议调用
    fn descendants(&self) -> Vec<ProcInfo>;          // 诊断与 UI（"此 pane 有 N 个后台进程"）；也用于第 6 节的 pid 归属校验
    fn reap(&mut self, grace: Duration) -> Result<ReapReport>;
}
// 实现：CgroupReaper / SubreaperReaper（Linux）、PollingReaper（macOS）、JobObjectReaper（Windows）
```

### 5.4 端口扫描与归属（S6d 计划 1 落地）

**落地的做法**（[S6d 规格](superpowers/specs/2026-12-18-s6d-ports-pr-design.md)）：不经 `berth-pty`，由 daemon 一次读出本机所有监听的 TCP socket 与 pid（`berthd/src/ports.rs`，读法见下表），
再用 hook 归属已有的父进程链（`procs::owner_pane`）归到 pane。命令开始（OSC 133 `C`、新开 pane）后 1、3、10 秒各扫一次，有命令在跑时每 10 秒一次，
命令结束扫一次，都歇着就不扫；macOS 上 800 个进程一次约 7 毫秒。结果是 `PaneState.ports`（不是单独的 `PortsChanged` 消息）。
脱离了 pane、被 init 收养的服务认不出（决定 1 的代价）。`BROWSER` 指向 shim 目录里的 `berth-open`，用户设了的不覆盖。

下面是原设计：

`berth-pty` 知道本 pane 的完整进程树，所以由它扫描这些进程的监听 socket，把端口归属到 pane 和 worktree（参考 cmux 直接从内核读、不起 `lsof`；Orca 按 cwd 与命令归属，均已确认）：

| 平台 | 读取方式 |
|---|---|
| Linux | `/proc/<pid>/fd` 对应的 socket inode ↔ `/proc/net/tcp{,6}` |
| macOS | libproc：`proc_pidinfo(PROC_PIDLISTFDS)` + `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)` |
| Windows | `GetExtendedTcpTable`（按 pid 过滤 Job 内的进程） |

- 触发：shell prompt 时（OSC 133）、子进程变化时，合并 200 ms 内的触发后扫描几次，不常驻轮询。
- 结果作为 `PortsChanged` 发给客户端（[08](08-protocol-transport.md)），侧栏显示；终端里打印的 `http://localhost:…` URL 记为该端口的展示地址。
- 远端 pane：点端口经 `ssh -L` 转到本机再打开（2026-12-20，`berth forward`；[规格](superpowers/specs/2026-12-20-remote-cp-forward-design.md)）。
- `BROWSER` 环境变量指向 `berth open`：程序要打开链接时由 Berth 处理，远端的 localhost 链接先自动转发再在本机打开（参考 Rex `BROWSER=rex-open`，已确认）。

## 6. daemon IPC 概要

| 平台 | 机制 | 安全措施（设计） |
|---|---|---|
| macOS | UDS，放在 0700 目录 | `getpeereid` 校验对端 uid；`LOCAL_PEERPID` 取对端 pid |
| Linux | UDS，放在 `$XDG_RUNTIME_DIR` | `SO_PEERCRED` 校验 uid 并取 pid |
| Windows | Named Pipe，名字带用户 SID | DACL 只给当前用户；`PIPE_REJECT_REMOTE_CLIENTS`；首个实例加 `FILE_FLAG_FIRST_PIPE_INSTANCE` 防抢占；`GetNamedPipeClientProcessId` 取对端 pid；tokio 有 `named_pipe` 模块 |

**调用方归属**（设计）：需要按 pane 授权的请求（`berth hook`、在 pane 内运行的 `berth` 默认的「同 worktree」限制，[10](10-agent-cli.md)），daemon 用对端 pid 判断它是否属于某个 pane 的进程树（以该 pane 的 `berth-pty` 为根）。环境变量 `BERTH_PANE_ID` 可以被伪造，只用来推断默认作用对象，不作为权限依据。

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
  D -->|"terminal/* 请求"| PTY["新建 pane（berth-pty + term-core）"]
  D -->|"fs/* 请求"| FS["工作区文件（限定在 worktree 内）"]
  D -->|"session/request_permission"| UI
```

- ACP 桥是 daemon 里的一个任务，每个 ACP 会话一个 agent 子进程（也受进程回收管辖，第 5 节）。
- `terminal/*` 由 Berth 用普通 pane 实现：agent 要「开终端跑命令」时，Berth 开一个可见的 pane，用户能看到、能接管。
- `fs/*` 限制在该 worktree 路径内：先把路径规范化（解析符号链接；Windows 上还要处理 junction 与大小写），再检查是否在 worktree 前缀内；越界请求拒绝并提示（设计）。
- `session/request_permission` 转成 Chat 卡片上的批准/拒绝按钮，同时把 pane 状态置为 `blocked(kind=permission)`。
- **「ACP 卡片流和原始终端一键无缝切换」不成立**（已确认）：ACP 进程的 stdout 是 JSON-RPC，不是 TUI。所谓切换是两个进程按 session id 交接会话（Orca 的 Chat UI 与 CLI 互切就是这样），前提是 agent 支持 `session/load`（待逐个 agent 验证）。Berth 的 UI 把它做成「在 CLI 中继续」「回到卡片视图」两个动作，交接时先结束一个进程再启动另一个（设计）。
- ACP 卡片流整体放在 P4（[12](12-roadmap.md)）。**2026-12-22 做了**（`crates/berthd/src/acp.rs`）：
  - Chat pane 没有持有进程：agent 是 daemon 的子进程，stdin / stdout 上一行一条 JSON-RPC，daemon 重启后 Chat pane 没有了（记录不存）。
  - 握手 `initialize`（协议版本 1，声明 fs 与 terminal）、`session/new`；一轮 `session/prompt`，这一轮没完时再说的话排着；`session/cancel`。
  - `session/update` 变成卡片（`ChatCard`，按 `index` 换、`seq` 递增，客户端用 `ChatRequest.Read{after}` 增量取）；
    权限请求 v1（`toolCall`）、v2（`title` / `subject`）都认，变成卡片加一个不超时的 Feed 请求，pane 状态 blocked；
    答了按「允许 / 总是允许 / 拒绝」选 agent 给的对应选项，撤了答 `cancelled`。
  - `fs/read_text_file`、`fs/write_text_file`：规范化之后必须在 Chat 的目录里；写只写普通文件（不顺着符号链接）。
  - `terminal/create` 开一个普通的可见 pane（目录也必须在 Chat 的目录里），`output` 取它的屏幕与历史，`wait_for_exit` 等它退出，
    `kill` 结束进程（pane 留着），`release` 之后 pane 归用户。
  - agent 状态借终端 agent 的那套（一组 `acp` 事件）：在做、等批准、做完、出错、退出；编排（`berth task send`）也能投到 Chat pane。

## 8. 错误与可观测性（设计）

- 结构化日志（tracing），按 pane、会话打标签；日志里不得记录 PTY 内容、用户输入和 `OSC7577_TOKEN`。
- `berth doctor` 输出：回收方式（cgroup / subreaper / polling / job）、ConPTY 来源（随包 / 系统）、wgpu 后端（含是否为软件回退）、各平台特性探测结果、远端的 linger 状态（[08](08-protocol-transport.md)）。
- 崩溃保护：每个 pane 的 term-core 解析放在独立任务里，panic 隔离到单个 pane（`catch_unwind` + 标记该 pane 为 `crashed`，之后可按第 4 节的恢复流程重建）。`catch_unwind` 拦不住 abort、栈溢出、内存耗尽——这些情况下 daemon 整体退出，但进程在 `berth-pty` 下继续运行，daemon 被重新拉起后重连（[ADR-0009](decisions/ADR-0009-pty-holder-process.md)）。
