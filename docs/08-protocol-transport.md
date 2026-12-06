# 08 协议与传输

状态：设计。同一套协议服务本机客户端、`berth` 命令、远端 daemon（SSH）和将来的手机伴侣端。类型放在 crate `term-proto`，编码用 postcard（选择理由：紧凑、serde 生态；schema 演进靠显式版本号和「只追加」规则，是否换更严格的格式待定）。

## 1. 分层

```mermaid
flowchart TB
  A["应用消息：Command / StatePatch / ScreenDelta / ReverseRPC"]
  B["帧：长度前缀 + 种类 + 载荷（可选 zstd）"]
  C["传输：UDS / Named Pipe / SSH stdio / QUIC（之后）"]
  A --> B --> C
```

### 1.1 帧格式（设计）

```text
+----------+--------+-----------+----------------------+
| len: u32 | kind:u8| flags: u8 | payload (postcard)   |   len 不含自身，小端
+----------+--------+-----------+----------------------+
flags: bit0 = zstd 压缩；其余保留
kind : 0 Hello 1 HelloAck 2 Command 3 Ack/Rejected 4 StatePatch 5 Snapshot
       6 ScreenDelta 7 ScreenSnapshot 8 FetchRows 9 Rows 10 ReverseReq 11 ReverseResp 12 Ping/Pong 13 Bye
```

单帧上限默认 16 MiB（设计值）；超限断开。本机连接不压缩，远端连接默认对大于 512 字节的载荷压缩（阈值为估算，待基准）。

## 2. 握手与版本

```rust
pub struct Hello {
    pub proto_version: u16,          // 主版本不同直接拒绝；次版本差异靠 caps 协商
    pub client_id: ClientId,         // 客户端持久 id
    pub last_epoch: Option<Epoch>,   // 03：重连补丁或快照
    pub caps: ClientCaps,            // 见下
    pub auth: Option<AuthToken>,     // 远端用；本机靠 OS 对端凭据（03 第 6 节）
}
pub struct ClientCaps {
    pub platform: Platform,          // MacOs / Linux / Windows / Mobile
    pub max_fps: u16,                // 显示器节奏提示
    pub supports: ClientFeatures,    // bitflags：zstd、reverse_clipboard、kitty_graphics(保留)…
}
```

## 3. 消息

### 3.1 Command（客户端 → daemon，改变状态）

```rust
pub struct CommandEnvelope { pub cmd_id: u64, pub base_epoch: Epoch, pub cmd: Command }
pub enum Command {
    SplitPane { target: PaneId, dir: SplitDir, spawn: SpawnRequest },
    ClosePane { pane: PaneId, reap_grace_ms: u32 },
    FocusPane { window: WindowId, pane: PaneId },
    ResizeLayout { window: WindowId, node: NodeId, ratio: f32 },
    SetTitle { pane: PaneId, title: String },
    NewWorktree { repo: RepoId, branch: String, base: Option<String> },
    RemoveWorktree { wt: WorktreeId, force: bool },
    SendInput { pane: PaneId, data: Bytes },                 // 已编码的字节（键盘编码在客户端完成）
    PasteText { pane: PaneId, text: String },                // daemon 按该 pane 的 2004 模式封装
    PtyResize { pane: PaneId, size: GridSize },              // 仅尺寸所有者可发（第 6 节）
    StartTurn { wt: WorktreeId },                            // 手动标记（04）
    RevertHunk { wt: WorktreeId, hunk: HunkId },
    // …（只追加，不改已有变体的编号）
}
pub enum CommandReply { Ack { cmd_id: u64, epoch: Epoch }, Rejected { cmd_id: u64, reason: Reason, epoch: Epoch } }
```

### 3.2 StatePatch（daemon → 所有客户端，状态变化）

```rust
pub struct StatePatch { pub from: Epoch, pub to: Epoch, pub ops: Vec<StateOp> }
pub enum StateOp {
    PaneAdded(Pane), PaneRemoved(PaneId), PaneUpdated { pane: PaneId, fields: PaneFields },
    LayoutChanged { window: WindowId, layout: LayoutTree },
    WorktreeAdded(Worktree), WorktreeUpdated { wt: WorktreeId, fields: WorktreeFields }, WorktreeRemoved(WorktreeId),
    StatusChanged { pane: PaneId, status: PaneStatus },       // 02：OSC 7501 聚合结果
    SettingsChanged(SettingsPatch),
}
```

### 3.3 ScreenDelta（daemon → 订阅了该 pane 的客户端，屏幕内容）

屏幕不进 `State`，不占 epoch。每个 pane 有独立的 `pane_seq`。

```rust
pub struct ScreenDelta {
    pub pane: PaneId,
    pub seq: u64,                    // 连续；客户端发现跳号就请求 ScreenSnapshot
    pub size: GridSize,
    pub ops: Vec<DeltaOp>,
    pub styles: Vec<(StyleId, Style)>,  // 新出现的样式定义；StyleId 在 pane 生命周期内稳定（与页内 id 无关）
}
pub enum DeltaOp {
    ScrollRegion { top: u16, bottom: u16, lines: i16 },      // 负数向下
    Rows(Vec<RowPatch>),
    Cursor { x: u16, y: u16, shape: CursorShape, visible: bool },
    Mode(ModeSnapshot),               // 与渲染、输入编码有关的模式：鼠标、bracketed paste、kitty 标志、alt screen…
    Title(String),
    Bell,
    SemanticMarks(Vec<(u16 /*row*/, RowSemantic)>),
}
pub struct RowPatch { pub y: u16, pub runs: Vec<Run> }
pub struct Run { pub x: u16, pub text: CompactString, pub style: StyleId, pub width_flags: RunWidth, pub link: Option<LinkId> }
```

- 编码粒度是「行内的文本 + 样式 run」，不是逐 cell：与 mosh 的状态同步同类思路（参考 `terminaldisplay.cc`，只读）。
- 客户端只镜像可见区域（`RenderGrid`）；滚动历史用 `FetchRows { pane, from_abs_row, count }` 按需拉取，回 `Rows`。
- 同步输出（DEC 2026）期间不发 delta，结束或 150 ms 超时后发（[02](02-protocols.md)）。

**流量估算（估算，不是承诺）**：视口 50×200、每帧整屏滚动时，按文本 + 样式 run 编码约 10 KB/帧，60 Hz 约 600 KB/s，zstd 压缩后估计 100–200 KB/s。所以「远端刷屏时流量恒定几十 KB/s」不成立；流量有上限但到不了那个量级。对策：学 mosh 做**自适应帧率**，按链路 RTT 与排队情况降低 delta 生成频率（远端默认上限 30 fps，设计）。

**背压**：daemon 对每个客户端每个 pane 维护「未确认字节」；超过阈值时丢弃中间 delta，改发一次 `ScreenSnapshot`（最新屏幕），慢客户端永远追得上最新状态而不会积压（设计）。

### 3.4 ReverseRPC（daemon → 客户端的请求，需要客户端回应）

用于「只有客户端才能做」的事：

```rust
pub enum ReverseReq {
    ReadClipboard { pane: PaneId, kind: ClipboardKind },     // OSC 52 读（默认拒绝，需用户确认）
    WriteClipboard { pane: PaneId, kind: ClipboardKind, data: Bytes },
    ConfirmResume { record: ResumeRecordId, argv_display: String },   // OSC 7577 恢复前确认（02）
    RequestPermission { chat: ChatId, req: PermissionRequest },       // ACP session/request_permission（03）
    ShowNotification(Notification),
    OpenUrl(String), PickFile(PickSpec),
}
pub enum ReverseResp { Clipboard(Bytes), Confirmed(bool), Permission(PermissionDecision), Done, Failed(String) }
```

多个客户端同时在线时，ReverseRPC 发给「该 pane 的活跃客户端」，超时（默认 30 s，设计）则按保守默认处理（拒绝）。

## 4. 传输

| 传输 | 用途 | 细节（设计） |
|---|---|---|
| UDS | macOS、Linux 本机 | 路径放在 0700 目录（macOS）或 `$XDG_RUNTIME_DIR`（Linux）；`getpeereid` / `SO_PEERCRED` 校验 uid |
| Named Pipe | Windows 本机 | 名字带用户 SID；DACL 只给当前用户；`PIPE_REJECT_REMOTE_CLIENTS`；首个实例 `FILE_FLAG_FIRST_PIPE_INSTANCE`；tokio `named_pipe` 模块 |
| SSH stdio | 远端 daemon | 客户端 `ssh host berthd --stdio`，帧走 stdin/stdout；认证和加密由 SSH 承担。**远端 server 自己没有鉴权**，所以不开放裸 TCP（Rex 的远程 server 目前也是靠 SSH 或 Tailscale，已确认，见 [14](14-references.md)） |
| QUIC | 手机伴侣端、弱网（之后，首版不做） | 库待选；连接迁移与 0-RTT 的安全影响单独评估 |

**本机不用共享内存环形缓冲**：首版属于过度设计，本机 UDS 的带宽比增量帧需要的高好几个数量级（已确认，原方案审核结论）。

## 5. 连接生命周期

```mermaid
stateDiagram-v2
  [*] --> Connecting
  Connecting --> Handshaking: 传输就绪
  Handshaking --> Syncing: HelloAck（补丁或 Snapshot）
  Syncing --> Live: 已追平 epoch，订阅 pane 的 ScreenSnapshot 已收到
  Live --> Reconnecting: 断线 / Ping 超时
  Reconnecting --> Handshaking: 重连（带 last_epoch）
  Live --> [*]: Bye
```

Ping 间隔与超时默认 5 s / 15 s（设计，远端可放宽）。

## 6. 多端尺寸协商及其对 TUI 的限制

PTY 只有一个尺寸；多个客户端看同一个 pane 时必须取舍：

```rust
pub enum SizePolicy {
    FollowActive,      // 默认：PTY 尺寸跟随当前活跃（最近有输入或有焦点）的客户端
    Fixed(GridSize),   // 固定尺寸
    Smallest,          // tmux 式：取所有客户端最小，其余出现空白边（"黑边"）
}
pub struct Pane { /* … */ pub size_policy: SizePolicy, pub size_owner: Option<ClientId> }

pub enum ObserverView {
    Crop { anchor: CropAnchor },     // 观察端比 PTY 小：裁剪（可跟随光标）
    Scale,                           // 缩放字号适配
    Reflow,                          // 仅在可重排时才允许，见下
}
```

规则：

1. 只有 `size_owner` 能发 `PtyResize`；owner 切换（用户在另一台设备开始输入）时 daemon 用新 owner 的尺寸 resize，并通知其他客户端。
2. **观察端重排只对主屏的普通行有效**（`ObserverView::Reflow` 仅当 pane 在主屏且未处于鼠标上报/应用光标键等 TUI 模式时可用）。
3. **「观察端靠软换行独立重排，彻底消除 tmux 黑边」不成立**（已确认，原方案审核「错」）：Claude Code、Codex、Neovim 这类按 PTY 宽度布局的 TUI 没法重排，观察端只能裁剪或缩放。文档与 UI 文案都不承诺能重排 TUI。
4. 手机端（窄屏）默认 `Scale` 或 `Crop`；需要读 agent 输出的场景用「文本视图」（对 capture 后的逻辑行重排，非实时、只读，设计）。

## 7. 兼容性与演进

- 规则：变体编号只追加，不改不删；新增字段放在结构体末尾并带 `#[serde(default)]`（是否能与 postcard 的位置式编码安全配合待验证，必要时每个消息自带长度前缀的扩展区）。
- 主版本不同拒绝连接并给出升级提示；远端 daemon 与本机客户端版本不一致时按 `caps` 降级。
- 协议类型有序列化往返的属性测试和黄金字节样本测试（[11](11-testing-perf.md)）。
