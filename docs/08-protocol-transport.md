# 08 协议与传输

状态：设计。同一套协议服务本机客户端、`berth` 命令、远端 daemon（SSH）和将来的手机伴侣端。类型放在 crate `term-proto`，载荷编码用 prost（protobuf），直接在 Rust 类型上 derive，不写 `.proto`（[ADR-0010](decisions/ADR-0010-protocol-encoding-prost.md)）。

## 1. 分层

```mermaid
flowchart TB
  A["应用消息：Command / StatePatch（状态）<br/>PaneInput / PaneResize / ScreenDelta（数据流）/ ReverseRPC"]
  B["帧：长度前缀 + 种类 + 载荷（prost，可选 zstd）"]
  C["传输：UDS / Named Pipe / SSH stdio（经 proxy）/ QUIC（之后）"]
  A --> B --> C
```

消息分属 [ADR-0008](decisions/ADR-0008-state-layers.md) 的三层：`Command`/`StatePatch` 改变持久或易失状态，占 epoch；`PaneInput`、`PaneResize`、`ScreenDelta`、`Rows` 是数据流，不占 epoch、永不落盘。

### 1.1 帧格式（设计）

```text
+----------+--------+-----------+----------------------+
| len: u32 | kind:u8| flags: u8 | payload (prost)      |   len 不含自身，小端
+----------+--------+-----------+----------------------+
flags: bit0 = zstd 压缩；其余保留
kind : 0 Hello 1 HelloAck 2 Command 3 Ack/Rejected 4 StatePatch 5 Snapshot
       6 ScreenDelta 7 ScreenSnapshot 8 FetchRows 9 Rows 10 ReverseReq 11 ReverseResp 12 Ping 13 Bye
       14 PaneInput 15 PaneResize 16 Subscribe/Unsubscribe
       17 Request 18 Response 19 Attach 20 AttachReply 21 AttachOutput 22 Detach 23 Detached 24 Pong
       （17–24 由 S1 加入，见 crates/term-proto 的 FrameKind）
```

单帧上限默认 16 MiB（设计值）；超限断开。本机连接不压缩，远端连接默认对大于 512 字节的载荷压缩（阈值为估算，待基准）。未知的 `kind` 跳过整帧并记日志。

## 2. 握手与版本

```rust
pub struct Hello {
    pub proto_version: u16,          // 主版本不同直接拒绝；次版本差异靠 caps 协商
    pub client_id: ClientId,         // 客户端持久 id
    pub resume: Option<(DaemonInstanceId, Epoch)>, // 03：实例相同才可能回放补丁，否则发 Snapshot
    pub caps: ClientCaps,            // 见下
    pub auth: Option<AuthToken>,     // 预留；本机靠 OS 对端凭据（03 第 6 节），远端靠 SSH
}
pub struct HelloAck { pub instance: DaemonInstanceId, pub daemon_version: String, /* … */ }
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
pub enum Command {                                           // prost oneof；标签只增不减
    SplitPane { target: PaneId, dir: SplitDir, spawn: SpawnRequest },
    ClosePane { pane: PaneId, reap_grace_ms: u32 },
    FocusPane { window: WindowId, pane: PaneId },            // 易失
    ResizeLayout { window: WindowId, node: NodeId, ratio: f32, commit: bool }, // 拖动中 commit=false（易失），松手 true（持久）
    SetTitle { pane: PaneId, title: String },
    NewWorktree { repo: RepoId, branch: String, base: Option<String> },
    RemoveWorktree { wt: WorktreeId, force: bool },
    StartTurn { wt: WorktreeId },                            // 手动标记（04）
    RevertHunk { wt: WorktreeId, hunk: HunkId },
    ClaimSizeOwner { pane: PaneId, mode: ClaimMode },        // 第 6 节；Take 立即接管，Request 排队
    // 注意力（16，易失）
    AnswerFeed { id: FeedId, decision: FeedDecision },       // 第一个回答生效，其余返回 Rejected{AlreadyAnswered}
    MarkRead { pane: PaneId }, MarkUnread { pane: PaneId },
    // 元数据（易失，带 TTL；调用方校验见 03 第 6 节）
    SetPaneMeta { pane: PaneId, key: String, value: MetaValue, ttl_s: Option<u32> }, // 每 pane ≤ 32 个 key
    SetWorktreeStatus { wt: WorktreeId, status: WorkStatus, comment: Option<String> }, // todo/in-progress/in-review/completed
    // 布局（持久，ADR-0016）
    ApplyLayout { window: WindowId, template: LayoutTemplate },
    UndoClose { item: ClosedItemId },                        // 关闭后保留期内恢复（03 第 4.2 节）
    RespawnPane { pane, argv, cwd, env, kill },              // 在原 pane 换进程（tmux 的 respawn-pane，2026-12-21）
}
pub enum CommandReply { Ack { cmd_id: u64, epoch: Epoch }, Rejected { cmd_id: u64, reason: Reason, epoch: Epoch } }
// Reason 含 Unsupported：daemon 解出未知的 Command 变体（oneof 为 None）时返回
```

### 3.2 数据流：输入与尺寸（客户端 → daemon）

客户端**只发语义事件，不发编码后的字节**。键盘、鼠标、粘贴的编码由 daemon 按 term-core 里权威的模式状态完成（Kitty 标志栈、应用光标键、bracketed paste、鼠标模式、win32-input-mode），避免客户端镜像过期造成编码错误。

```rust
pub struct PaneInput { pub pane: PaneId, pub ev: InputEvent }
pub enum InputEvent {
    Key(KeyEvent),          // 未被 IME 消费的按键；shifted/base_layout 由客户端按平台 API 填好（02 第 5 节）
    Text(String),           // IME 提交或普通文本
    Paste { text: String, submit: Submit }, // daemon 按该 pane 的 2004 模式封装并剥掉 ESC [ 201 ~；见下
    Mouse(MouseEvent),      // cell 坐标；是否上报由 daemon 按鼠标模式决定
    Focus(bool),            // 模式 1004 开时写 CSI I / CSI O
    Raw(Bytes),             // 仅 CLI `--raw` 与测试使用
}
pub struct PaneResize { pub pane: PaneId, pub size: GridSize }   // 仅尺寸所有者可发（第 6 节）
```

- **原子提交**（参考 Rex `rex send --submit`、Orca 的批注回传，均已确认）：

  ```rust
  pub enum Submit {
      No,                                   // 只放进输入框
      Enter,                                // 粘贴后紧跟回车，作为一次不可分割的输入
      WhenIdle { timeout_ms: u32 },         // 先等该 pane 的 agent 进入 idle/done，再粘贴并回车；超时返回 Rejected{NotIdle}
  }
  ```

  - agent 处于 `blocked` 时，`Enter` 与 `WhenIdle` 都返回 `Rejected { AgentBlocked }`，避免把文本当作对权限提示的回答（参考 herdr `agent_blocked`）。
  - 批注回传（[09](09-ui-blocks.md) 第 3.1 节）、`berth pane send --submit`、`berth pane prompt --wait`（[10](10-agent-cli.md)）都走这条路径。
- 客户端仍然负责：外壳快捷键分发（必须在发出前完成，[06](06-shell-nsh.md)）、IME 预编辑（只在客户端画）、键盘布局信息。
- 客户端收到的 `DeltaOp::Mode` 模式镜像只用于界面判断（鼠标拖动是本地选区还是上报、备用屏下滚轮怎么转换），不参与编码；镜像过期最多导致一次点击走错方向。
- 延迟不变：按键本来就要经过 daemon。

**落地（S4a 计划 4，`term-proto` 的 `PaneInput` / `PaneResize`）**：

- `KeyInput` 在原来的键、字符、Shift / Alt / Ctrl 之外加了：Super / Hyper / Meta、Caps Lock / Num Lock 的状态、
  事件类型（按下 / 重复 / 松开）、这次按键打出的字、shifted 与 base 键位；`NamedKey` 加了小键盘、锁定键、
  Print Screen / Pause / Menu、修饰键自己。**窗口层现在填得出的只有**事件类型与文字（三个平台都送松开）；其余的留空，
  daemon 按「不知道」处理，Kitty 键盘协议里对应的部分就不上报。
- **松开只在 daemon 说「程序要」时发**（屏幕帧的 `key_release`，见 3.4）。这同时是兼容性的闸：不认识事件类型的旧
  daemon 会把松开当成又按了一次（每个键打两遍），而它不会设这个标志，所以收不到松开。宿主只送「按下交出去过」的键的
  松开：被快捷键吃掉的、输入法组合中的按下，松开不会单独出现。
- 打字（经输入法提交的文字，含普通的字母键）走 `Text`，不是 `Key`：程序开了「所有键都用转义码」（Kitty 标志 8）时，
  文字键的按下仍然是文字本身，不是 `CSI u`（已知缺口；功能键、带 Ctrl / Alt 的组合、松开不受影响）。
- `Mouse(MouseInput)`：类型（按下 / 松开 / 移动）、键（左中右、滚轮四个方向）、格子坐标、Shift / Alt / Ctrl。窗口把像素换成
  格子、同一格的移动只发一次；程序没要鼠标时窗口不发（见 3.4 的 `mouse`），daemon 收到后仍按 pane 当时的模式再判一次，
  不该给程序的丢掉。按着 Shift 按下的归窗口自己，不发；归属在按下时定，拖动与松开跟着那次按下（按下发了，松开一定发）。
- `Focus(bool)`：「正在看的 pane」变了（窗口得到 / 失去焦点、有焦点的窗口换了 pane）时发；程序开了 `?1004` 才会收到字节。
- `PaneResize` 带单元格的像素大小（`cell_width` / `cell_height`，0 = 不知道）：程序问文字区的像素大小（`CSI 14 t` / `16 t`）时用。
- 新旧不一致时：不认识新 `NamedKey` 的旧 daemon 丢掉这次按键；不认识新 oneof 分支（鼠标、焦点）的丢掉这个事件；
  松开由上面的闸挡住。`Subscribe.theme`（订阅的一方画默认前景 / 背景 / 光标用的颜色）旧 daemon 忽略。

### 3.3 StatePatch（daemon → 所有客户端，状态变化）

```rust
pub struct StatePatch { pub from: Epoch, pub to: Epoch, pub ops: Vec<StateOp> }
pub enum StateOp {
    PaneAdded(Pane), PaneRemoved(PaneId), PaneUpdated { pane: PaneId, fields: PaneFields },
    LayoutChanged { window: WindowId, layout: LayoutTree },
    WorktreeAdded(Worktree), WorktreeUpdated { wt: WorktreeId, fields: WorktreeFields }, WorktreeRemoved(WorktreeId),
    StatusChanged { pane: PaneId, status: PaneStatus },       // 02、16：状态、来源、turn/seen_turn、待处理 Feed 数（易失）
    AttentionAdded(AttentionItem), AttentionRead(AttentionId),// 16：收件箱
    FeedOpened(FeedRequest), FeedClosed { id: FeedId, outcome: FeedOutcome },
    MetaChanged { pane: PaneId, key: String, value: Option<MetaValue> },
    PortsChanged { pane: PaneId, ports: Vec<ListenPort> },    // 03 第 5.4 节
    SettingsChanged(SettingsPatch),
}
// 客户端遇到未知 StateOp：跳过并记日志
```

### 3.4 ScreenDelta（daemon → 订阅了该 pane 的客户端，屏幕内容）

> **S1b 已实现的子集**（[S1b 规格](superpowers/specs/2026-12-08-s1b-client-skeleton-design.md) 第 5.1–5.3 节，`term-proto` 与 `berthd::screen`）：
> - 只发 `Rows` 与 `Cursor` 两种操作（oneof 标签 2、3；1、4–7 预留给下面列的其余操作）；`size` 变了就发 `ScreenSnapshot`。
> - 样式内联：`Run.style`（`ScreenStyle`：前景、背景、粗体、反色）有值时优先于 `style_id`；两者都缺省即默认样式。字典与 `link` 尚未启用，`wrapped`、`trailing_spacer` 恒为 false，光标形状恒为方块。
> - `Subscribe { pane, unsubscribe }` 订阅 / 退订；重复订阅等于要一份新快照。`seq` 按订阅单调递增、永不回退（重复订阅也不重置）：快照总是接受，增量只在 `seq == 上一帧 + 1` 时应用。
> - 节流：前沿触发，间隔 16 ms；DEC 2026 期间最多压 150 ms。背压：屏幕帧只在连接队列剩余超过四分之一时发送，否则该连接的订阅一起落后，剩余回到一半以上时各补一份快照。
> - `PaneActivity { pane, out_seq }`（帧种类 25）：每块新输出 `out_seq` 加 1，按 pane 每 250 ms 至多广播一次给所有客户端；握手的 `Snapshot` 里 `PaneState.out_seq` 带当前值，补丁里的值可能落后，客户端取最大值。
> - 粘贴：`PaneInput` 的 `Paste(String)`，daemon 按 pane 当前的 bracketed paste 模式包裹。
> - 尚未实现：`FetchRows` / `Rows`（窗口内翻历史，P2）。

> **S4a 计划 4 加的**（都是新标签，旧的一端忽略）：
> - `ScreenStyle`：淡色、斜体、闪烁、隐藏、删除线、上划线、下划线的样式（单线 / 双线 / 波浪 / 点 / 虚线）与颜色。
> - 超链接：`Run.link` 是链接编号；`links` 里是这些行用到的 `LinkDef { id, uri, name }`。快照的 `links` 是完整的
>   （镜像整表换掉）；增量只带这个订阅还没收到过的、或内容变了的（编号被内核回收给了别的链接）——每个订阅记着
>   发过哪些，带链接的行反复变化不会让链接的全文一遍遍重发。编号就是内核的编号，没有另做按订阅的字典。
> - `ScreenCursor`：形状（方块 / 下划线 / 竖线）与闪不闪，跟着 DECSCUSR 与 `?12`。
> - 快照与增量各带 `reverse_video`（`?5`）、`mouse`（程序要哪些鼠标事件：0–3）、`key_release`（程序要不要按键的
>   松开事件），每一帧都是当前值；只有它们变了的那一帧 `ops` 是空的。这几项就是下面设计里 `DeltaOp::Mode` 的最小子集。
> - `colors`：程序改过的颜色（OSC 4 / 10–12 设的前景、背景、光标、调色板项），窗口把它们盖在主题上面画。
>   快照里有就带完整的一份；增量里只带变了的项（新设的照写，还原成主题色的列在 `cleared` 里）。
> - `images`（S4c 计划 2）：屏幕上的图片放置（句柄、位置、大小、源矩形、层次），大小与偏移以单元格为单位，按画的顺序排。
>   快照里有就带完整的一份，增量里只在变了时带一整份（可能是空的）。图片的字节另取：窗口发 `ImageFetch { pane, handle, offset }`
>   （帧种类 26），daemon 回一条 `ImageData`（27，不超过 1 MiB，带总长度），收到再要下一块；图已经不在了答格式「没有」。
>   窗口在 `Subscribe.images` 里声明能画图片；有这样的客户端连着、并且知道单元格大小时 daemon 才打开图片（Windows 上只收直接传的图，
>   ConPTY 是否透传图片命令待实机验收）。持有进程协议加了一种帧 `CellPixels`，PTY 的窗口大小因此带像素；旧的持有进程跳过它。
> - 翻看历史（S5a 计划 1）：每一帧带 `history { first, end, epoch }`（屏幕第一行的绝对行号就是 `end`，所以同一帧里的行与范围对得上）、
>   `alternate_scroll`（滚轮该变成方向键）、`bracketed_paste`。窗口发 `HistoryFetch { pane, epoch, from, count }`（帧种类 28），
>   daemon 每个请求答一条 `HistoryRows`（29）：最多 512 行、约 1 MiB，带这些行用到的链接与整个在历史里的图片；`epoch` 对不上或行已淘汰时是空的。
>   图片、历史、选区文本的字节合在一起算每连接 12 MiB 的排队上限。复制选区发 `TextFetch`（30：`epoch`、起止的绝对行号与格缝、是不是矩形），
>   每个请求答一条 `TextData`（31，最多 8 MiB，截断了会说）；`epoch` 对不上时是空的。`RowPatch.wrapped` 从 S5a 计划 2 起如实填。旧 daemon 不带 `history`：窗口不提供翻看。
> - `ClipboardWrite`（32，S5a 计划 3）：程序用 OSC 52 写剪贴板，只发给焦点在那个 pane 上的窗口。
> - 命令标记（S5c 计划 1）：`RowPatch.command`（编号、退出码、在不在跑）；增量的 `finished` 带上一帧之后结束的命令，窗口按编号盖到缓存着的
>   历史行上。`NewPane.near`：落在那个 pane 的当前目录（OSC 7 报的，是本机、还存在才算）。
> - 找命令（S5c 计划 2）：`CommandFetch`（kind 33；某一行上面、下面、就在那一行、最近跑完的）→ `CommandInfo`（kind 34；提示符行、命令行、
>   退出码、输出起止）。每个请求正好一条答复，找不到时没有 `mark`。`PaneState.now_in`：shell 报的当前目录，只用来显示。
> - 查找（S5c 计划 3）：`FindFetch`（kind 35）给一段行，daemon 从下往上找，`FindHits`（kind 36）给出全部命中的位置与找到了哪一行；
>   没找完窗口接着要。一批最多 2 万行或 1 MiB 文字，不占住 daemon。
> - agent 休眠（2026-12-21）：命令 `SleepPane` / `WakePane`，`PaneState.asleep`。休眠是结束进程、留着 pane 与终端状态；唤醒走 `RespawnPane` 那条路，
>   等提示符出来打一行 `claude --resume …` / `codex resume …`。易失：daemon 重启之后变成 `restorable`。
>   停之前按 hook 与进程表核对：最近一次 `Stop` 说没有后台任务、前台进程组就是调 hook 的那个 agent、会一起结束的进程
>   （和持有进程的 `kill_tree` 同一个范围）里除了 agent 的帮手（同一个会话、标准输入接着管道或 socket，
>   MCP 服务就是这样）与 shell 的帮手没有别的；拿不准就拒绝。
>   `Hook.teams`：在 `berth claude-teams` 里跑的，不休眠。
> - 布局模板（2026-12-22）：命令 `OpenLayout`（命令行开好 pane 后发），daemon 转给一个窗口程序：状态补丁里的 `OpenWindow`（不进快照）。
> - 按轮标注（2026-12-22）：请求 `Blame`（pane、文件、看第几轮结束时；0 = 现在），回每一行的轮次：0 回合之外，-1 不知道。
> - 快捷命令（2026-12-21）：请求 `Commands`（列出；带 `run` 时在新 pane 里跑一条）。仓库的命令没批准过时不跑，应答里 `pending` 带全文与哈希，
>   看过之后带着这个哈希再发一次；只有窗口、或用户自己终端里的命令行能批准。
> - Compose 框附图片（2026-12-21）：请求 `PutFile`（图片内容 → daemon 那边的路径），只收 `ClientKind::App`。
> - Compose 框（S5d 计划 2）：请求 `Prompt`（把文字当作粘贴交给 pane 里的 agent；检查与写入在一步里做完，不能发时 `Error` 带原因）与
>   `Files`（pane 当前目录底下的文件，`git ls-files` 取，只读）。关 pane 的撤销（计划 1）：`ClosePane.undo`、`Ack.undo_secs`、`UndoClose`。
> - 过滤与书签（2026-12-21）：`FindFetch.regex`、`FindHits.error`（正则写错的原因）、`HistoryFetch.only`（只要这些行，答复里各行的 `y` 说明是哪一行）；
>   命令 `ToggleBookmark`、`ScreenSnapshot.bookmarks`、`ScreenDelta.bookmarks`（变了才带，给全部）。
> - 分屏（2026-12-21）：命令 `SaveLayout`（所有窗口的布局整份替换，只收窗口程序发的）、`Snapshot.layouts`（变了不发补丁）、
>   `PaneState.replaces`（机器重启后恢复出来的 pane 换了 id，显示着旧的那一栏换成它）。
> - 仍然没有：`wrapped` / `trailing_spacer`、滚动操作、样式字典、`FetchRows`。

屏幕不进 `State`，不占 epoch。每个订阅（客户端 × pane）有独立的 `seq` 和独立的样式、超链接字典。

```rust
pub struct ScreenDelta {
    pub pane: PaneId,
    pub seq: u64,                        // 连续；客户端发现跳号就请求 ScreenSnapshot
    pub size: GridSize,
    pub styles: Vec<(StyleId, Style)>,   // 本订阅字典的新条目，先于使用下发
    pub links: Vec<(LinkId, LinkDef)>,   // 同上；LinkDef = URI（≤ 2048 字节）+ 可选 id 参数
    pub ops: Vec<DeltaOp>,
}
pub enum DeltaOp {
    ScrollRegion { top: u16, bottom: u16, lines: i16 },      // 负数向下
    Rows(Vec<RowPatch>),
    Cursor { x: u16, y: u16, shape: CursorShape, visible: bool },
    Mode(ModeSnapshot),               // 仅供界面判断：鼠标、bracketed paste、alt screen…
    Title(String),
    Bell,
    SemanticMarks(Vec<(u16 /*row*/, RowSemantic)>),
}
/// 整行替换：幂等，丢一个、重复一个都容易处理。
pub struct RowPatch { pub y: u16, pub wrapped: bool, pub runs: Vec<Run>, pub trailing_spacer: bool }
pub struct Run {
    pub x: u16,
    pub text: CompactString,
    pub style: StyleId,
    pub link: Option<LinkId>,
    pub layout: RunLayout,
}
pub enum RunLayout {
    Narrow,                    // 每个 char 占 1 格：ASCII 与多数文本的快路径
    Clusters(Vec<Cluster>),    // 显式的字素簇边界与格宽
}
pub struct Cluster { pub bytes: u8, pub cells: u8 }   // cells ∈ {1, 2}；宽字符尾部占位格由 cells = 2 隐含
```

- **宽度由 daemon 决定。** 客户端不自己切分字素、不查宽度表，只负责字体回退和塑形，网格位置照搬 daemon 给的结果。这样 Mode 2027、模糊宽度设置、VS16、ZWJ，以及两端 Unicode 版本不同（远端 daemon 可能较旧）都不会造成错位。
- `wrapped` 让客户端复制时能把折行拼回逻辑行；`trailing_spacer` 表示行尾因放不下宽字符而留下的占位格。
- **字典有上限**（默认样式 4096 条、链接 1024 条，估算值）。满了就发一次 `ScreenSnapshot`，字典清零重建；`ScreenSnapshot` 本身也清零字典。ID 只在本订阅内有效，与 term-core 的页内 id 无关。
- 编码粒度是「行内的文本 + 样式 run」，不是逐 cell：与 mosh 的状态同步同类思路（参考 `terminaldisplay.cc`，只读）。
- 客户端只镜像可见区域（`RenderGrid`）；滚动历史用 `FetchRows { pane, from_abs_row, count }` 按需拉取，回 `Rows`（同样的 `RowPatch` 编码）。
- 同步输出（DEC 2026）期间不发 delta，结束或 150 ms 超时后发（[02](02-protocols.md)）。
- 客户端遇到未知 `DeltaOp`：请求一次 `ScreenSnapshot`，避免屏幕不一致。

**流量估算（估算，不是承诺）**：视口 50×200、每帧整屏滚动时，按文本 + 样式 run 编码约 10 KB/帧，60 Hz 约 600 KB/s，zstd 压缩后估计 100–200 KB/s。所以「远端刷屏时流量恒定几十 KB/s」不成立。对策：学 mosh 做**自适应帧率**，按链路 RTT 与排队情况降低 delta 生成频率（远端默认上限 30 fps，设计）。

**背压**：daemon 对每个订阅维护「未确认字节」；超过阈值时丢弃中间 delta，改发一次 `ScreenSnapshot`（最新屏幕），慢客户端永远追得上最新状态而不会积压（设计）。

### 3.5 ReverseRPC（daemon → 客户端的请求，需要客户端回应）

用于「只有客户端才能做」的事：

```rust
pub enum ReverseReq {
    ReadClipboard { pane: PaneId, kind: ClipboardKind },     // OSC 52 读（默认拒绝，需用户确认）
    WriteClipboard { pane: PaneId, kind: ClipboardKind, data: Bytes },
    ConfirmResume { records: Vec<ResumeRecordSummary> },     // OSC 7577：机器重启后一次性列出待恢复记录（02）
    RequestPermission { chat: ChatId, req: PermissionRequest },       // ACP session/request_permission（03）
    ShowNotification(Notification),
    OpenUrl(String), PickFile(PickSpec),
}
pub enum ReverseResp { Clipboard(Bytes), Confirmed(bool), ResumeDecision(Vec<(ResumeRecordId, bool)>), Permission(PermissionDecision), Done, Failed(String) }
```

多个客户端同时在线时，ReverseRPC 发给「该 pane 的活跃客户端」，超时（默认 30 s，设计）则按保守默认处理（拒绝）。例外：`ConfirmResume` 不因超时丢弃记录，记录保持「待恢复」直到用户确认或手动丢弃（[02](02-protocols.md) 第 3.4 节）。

## 4. 传输

| 传输 | 用途 | 细节（设计） |
|---|---|---|
| UDS | macOS、Linux 本机 | 路径放在 0700 目录（macOS）或 `$XDG_RUNTIME_DIR`（Linux）；`getpeereid` / `SO_PEERCRED` 校验 uid 并取 pid |
| Named Pipe | Windows 本机 | 名字带用户 SID；DACL 只给当前用户；`PIPE_REJECT_REMOTE_CLIENTS`；首个实例 `FILE_FLAG_FIRST_PIPE_INSTANCE`；tokio `named_pipe` 模块 |
| SSH stdio（经 proxy） | 远端 daemon | 见 4.1 |
| QUIC | 手机伴侣端、弱网（之后，首版不做） | 库待选；连接迁移与 0-RTT 的安全影响单独评估 |

**本机不用共享内存环形缓冲**：首版属于过度设计，本机 UDS 的带宽比增量帧需要的高好几个数量级（设计判断）。

### 4.1 远端：proxy 模式

**落地（S6e）**：[S6e 规格](superpowers/specs/2026-12-18-s6e-remote-design.md)。`berth daemon proxy --stdio` 原样搬字节；`berth-client` 的 `Client::connect_command` 经任意传输命令连接（握手 20 秒时限，传输命令的 stderr 作为错误原因）。
配置 `[[remote]]`（`ssh` 或 `command`），窗口按 `Cmd+Shift+R` 选一台，**另起一个 Berth 进程**连它（一个进程一个 daemon，不混排）。
ssh 用 `BatchMode=yes`、`ConnectTimeout=10`、保活与压缩；认证失败、版本不对、远端没装 Berth 不重试。linger 只检测、提示；没做 zstd、自动安装、端口转发。

下面是原设计：

- 客户端执行 `ssh host berth daemon proxy --stdio`。proxy 不持有状态，只做帧转发：远端已有 daemon 就连它的 UDS / Named Pipe，没有就先拉起一个，再转发。
- SSH 断开时 proxy 跟着退出，远端 daemon 和各 `berth-pty` 照常运行；重连走第 2 节的 `(instance, epoch)` 追平。
- 认证和加密由 SSH 承担。**远端 server 自己没有鉴权**，所以不开放裸 TCP（Rex 的远程 server 目前也是靠 SSH 或 Tailscale，已确认，见 [14](14-references.md)）。
- 远端保活（设计）：有 systemd 时，`KillUserProcesses` 或用户 systemd 实例停止会清掉用户进程，因此把 daemon 作为 `systemd-run --user` 单元启动，并要求开启 linger（`loginctl enable-linger`；多数发行版的 polkit 默认允许用户为自己开启，待验证）；没有 systemd 时用 `setsid` 脱离会话。`berth doctor` 检测这一项并提示。
- 远端安装：严格检查版本（主版本不同拒绝并提示升级）。`ssh` 配的远端由用户在 Mac 上跑 `berth remote install <name>`，把 app 里带的同版本远端包装到 `~/.local/share/berth/bin/<版本>/`；连接时的远端命令优先跑那里的 `berth`，没有再用 PATH 里的（[远端自动安装规格](superpowers/specs/2026-12-20-remote-install-design.md)，2026-12-20）。连接时不自动装。

- 自定义传输（参考 herdr `--via`，已确认）：远端条目可以指定任意命令作为传输，例如 `--via 'fly ssh console -C "berth daemon proxy --stdio"'`、WSL、沙箱的 helper；该命令的 stdin/stdout 即帧通道。
- 认证失败的重连退避（参考 herdr）：2 分钟、5 分钟，之后每 10 分钟一次，避免触发 fail2ban；普通断线按 1、2、4…最长 60 s 的指数退避。
- 便利功能（P4，参考 Rex，已确认）：复制文件（`berth cp`，先写临时位置再改名）、端口转发（`berth forward`；远端窗口里点 pane 的端口自动转发并打开，[03](03-daemon.md) 第 5.4 节）。2026-12-20 落地时改为走 SSH 而不是 Berth 自己的连接，只支持 `ssh` 配的远端（[规格](superpowers/specs/2026-12-20-remote-cp-forward-design.md) 3.1）。

### 4.2 一个客户端连多个 daemon

- 客户端可同时连本机 daemon 和若干远端 daemon。客户端内部的所有 ID 带 `DaemonId` 前缀（daemon 的稳定标识 + 主机名），避免冲突。
- 只有可见的 pane 订阅屏幕（`Subscribe`）；其他 daemon 只同步状态（`StatePatch`），流量与 pane 总数无关（参考 herdr 多机侧栏「只有选中的机器推送屏幕」，已确认）。每个 daemon 独立重连，断线时侧栏显示缓存状态（变暗）并禁止输入。
- 布局树存在 daemon 里，所以 **v1 一棵分屏树只属于一个 daemon**；侧栏汇总所有已连接 daemon 的 worktree，每项标明本机或哪台远端。跨 daemon 混排分屏留到以后。

### 4.3 事件流

`berth events` 与客户端订阅共用同一套事件（`StatePatch` 的 op 加上数据流里的退出、端口等）：每条带单调的 `seq`；订阅方落后超过阈值（默认 8 MiB 未消费）时 daemon 断开该订阅，客户端重新订阅并用一次 `Snapshot` 对账（参考 Rex 与 herdr 的做法，已确认）。

## 5. 连接生命周期

```mermaid
stateDiagram-v2
  [*] --> Connecting
  Connecting --> Handshaking: 传输就绪
  Handshaking --> Syncing: HelloAck（补丁或 Snapshot）
  Syncing --> Live: 已追平 epoch，订阅 pane 的 ScreenSnapshot 已收到
  Live --> Reconnecting: 断线 / Ping 超时
  Reconnecting --> Handshaking: 重连（带 instance + last_epoch）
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

1. 只有 `size_owner` 能发 `PaneResize`；owner 切换（用户在另一台设备开始输入，`ClaimSizeOwner`）时 daemon 用新 owner 的尺寸 resize，并通知其他客户端。切换加 1 s 的滞后（设计），避免两端交替输入时 PTY 尺寸来回抖动。`ClaimMode::Take` 立即接管；`Request` 进入队列，当前 owner 断开或空闲后移交；原 owner 重连后收回（参考 Rex 的 block 所有权，已确认）。
2. **观察端重排只对主屏的普通行有效**（`ObserverView::Reflow` 仅当 pane 在主屏且未处于鼠标上报/应用光标键等 TUI 模式时可用）。
3. **「观察端靠软换行独立重排，彻底消除 tmux 黑边」不成立**（已确认）：Claude Code、Codex、Neovim 这类按 PTY 宽度布局的 TUI 没法重排，观察端只能裁剪或缩放。文档与 UI 文案都不承诺能重排 TUI。
4. 手机端（窄屏）默认 `Scale` 或 `Crop`；需要读 agent 输出的场景用「文本视图」（对 capture 后的逻辑行重排，非实时、只读，设计）。
5. `berth attach`（[10](10-agent-cli.md)）不走本协议的屏幕同步：daemon 把 `berth-pty` 的原始字节经 `AttachOutput` 帧原样转发给它（S1 规格第 5.5 节选定「经 daemon 转发」，持有进程保持单客户端），同一 pane 同时只能有一个 attach 端，attach 时 daemon 把尺寸所有权交给它、先发一份由 term-core 状态生成的画面（含终端模式），再抖动一次尺寸触发重绘。

## 7. 兼容性与演进

规则见 [ADR-0010](decisions/ADR-0010-protocol-encoding-prost.md)：

- 每个字段、每个 oneof 变体有 prost 标签号；**标签号只增不减、永不复用**；删除字段时把标签号记为 reserved。
- 旧版收到新字段：忽略。新版收到旧消息：缺失字段取默认值。未知变体：`Command` 回 `Rejected { Unsupported }`，未知 `StateOp` 跳过，未知 `DeltaOp` 请求 `ScreenSnapshot`。
- 主版本不同拒绝连接并给出升级提示；远端 daemon 与本机客户端次版本不一致时按 `caps` 降级。
- 测试：schema 快照测试（导出全部消息的标签表与仓库基准比对，只允许新增）、黄金字节样本测试（旧版本编码的样本新版必须能解）、编解码往返的属性测试（[11](11-testing-perf.md)）。
