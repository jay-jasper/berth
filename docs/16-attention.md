# 16 注意力：收件箱、Feed 与通知管线

状态：设计。决定见 [ADR-0013](decisions/ADR-0013-attention-inbox-feed.md)；竞品依据见 [research/2026-12-06](research/2026-12-06-competitive-research.md) 第 3.2 节。本页回答「多个 agent 并行时，Berth 怎么把需要人的那个推到用户面前，并让用户不切 pane 就能回应」。

## 1. 未读与已读

> **S2a 的实际做法**（2026-12-08）：有 agent 状态的 pane 未读 = `turn > seen_turn`（daemon 记录，所有窗口共用）；窗口选中它且窗口有焦点、或用户在它里面输入时，客户端发 `MarkSeen`（每个 turn 一次，重连后重发）。画布失焦（点侧栏、切到别的应用）时不算在看。没有 agent 状态的 pane 仍按输出计数（每个窗口各自记）。侧栏状态字符：空闲「○」、在跑「◐」（灰）、等人「◉」（橙 `#e8590c`）、完成「●」（绿 `#2f9e44`）、出错「✕」（红 `#e03131`），行尾灰色显示最新消息（截到 32 字）；侧栏底部一行显示选中 pane 的状态与来源（hook / OSC 7501 / OSC 9）。没有停留计时：选中即算看过。

```rust
pub struct PaneStatus {
    pub state: ProgramState,          // Idle/Working/Done/Blocked/Error（02、15）
    pub kind: Option<BlockedKind>,
    pub msg: Option<String>,
    pub source: StatusSource,         // Hook / Osc7501 / ScreenRule（15）
    pub turn: u64,                    // 根状态每离开一次 Working 加一
    pub seen_turn: u64,               // 用户已看过的 turn
    pub pending_feed: u16,            // 待处理的 Feed 请求数
    pub updated_at: Timestamp,
}
impl PaneStatus {
    pub fn unread(&self) -> bool { self.turn > self.seen_turn || self.pending_feed > 0 }
}
```

- 属于易失状态（[ADR-0008](decisions/ADR-0008-state-layers.md)），经 `StatePatch` 同步给所有客户端，所以桌面、远端、将来的手机看到同一份已读状态（参考 herdr 2 的 turn + seen）。
- 更新 `seen_turn`：用户聚焦该 pane 并有输入、在收件箱里点开、或显式「标为已读」；「标为未读」把 `seen_turn` 回退一格。
- UI：侧栏行与 tab 上的未读点；pane 边框的提示环（颜色可配置）；侧栏显示最新一条消息（`msg` 或最近的通知文本）。

## 2. 收件箱

> **S2b 的实际做法**（2026-12-08）：daemon 的 `inbox` 模块，500 条环形，易失；条目经 `StateOp::UpsertAttention / RemoveAttention` 同步，快照带全部条目。来源：状态进入等待 / 完成 / 出错（同一 pane 同一 turn 同一种只记一条）、终端输出的 OSC 9 / 777 / 99（OSC 99 只处理单段；已接 hook 的 agent 的不收；每 pane 10 秒至多一条）、`berth notify`。所有文本剥控制字符、限 256 字符；终端来源的标题显示时加「终端输出：」。pane 回到 working 时它的条目标为已读（不删）；pane 关闭时它的条目一并移除。窗口：侧栏顶部「收件箱 (N)」，点开在侧栏里列出最近 50 条，点一条跳到 pane 并标为已读。

daemon 维护一个有上限的注意力事件列表（默认 500 条，环形，易失）：

```rust
pub struct AttentionItem {
    pub id: AttentionId,
    pub pane: PaneId,
    pub kind: AttentionKind,          // FeedRequest / TurnDone / Error / Notification
    pub title: String, pub body: Option<String>,
    pub origin: Origin,               // Hook / TerminalOutput / Cli / Remote(daemon)
    pub created_at: Timestamp,
    pub read: bool,
}
```

- 排序：待你处理（Feed 请求、`blocked`）> 出错 > 完成 > 普通通知；同级按时间倒序。
- 快捷键（设计）：跳到最新未读；在未读之间前后跳；打开收件箱面板。具体键位按 [06](06-shell-nsh.md) 第 6 节的约定分配。
- 收件箱面板是 `berth-ui-model` 的一个视图模型（[06](06-shell-nsh.md) 第 5 节）；CLI 对应 `berth inbox`（[10](10-agent-cli.md)）。

## 3. Feed：在侧栏直接回应 agent

> **S2b 的实际做法**（2026-12-08）：Claude Code 的 `PermissionRequest`（计划 / 提问工具除外）与 `PreToolUse`（`ExitPlanMode`、`AskUserQuestion`）hook 带 `--wait`（hook 条目 `timeout: 150` 秒）。daemon 建请求、不立即回复；回答写回的格式：权限 `hookSpecificOutput.decision.behavior` allow / deny（「总是允许」原样带回 Claude 给的第一个允许类 `permission_suggestions` 作为 `updatedPermissions`，没有时不提供这个按钮）；计划 / 提问 `permissionDecision` allow + `updatedInput`（原样 `tool_input`，提问加 `answers`：问题 → 选项，多选用「, 」连接）或 deny + 理由。「无决定」= 退出码 0、无输出，以下情况立即或随后给出：没有窗口或 `berth inbox --follow` 在线、窗口报告用户正看着这个 pane（`SetFocus`）或它正被 attach、120 秒无人回答、同一 pane 之后来了 `PostToolUse` / `Stop` / `StopFailure` / `UserPromptSubmit` / `SessionEnd`、hook 进程断开、daemon 退出。卡片显示在侧栏 pane 行下方：权限（允许 / 总是允许 / 拒绝）、计划（批准 / 驳回）、单个单选问题（每个选项一个按钮 + 拒绝；多问题或多选只提示到 pane 里回答，`berth feed answer` 可答）。`data_dir/feed.log`（0600）每行记时间、pane、agent、种类、结果与摘要前 80 字。注意：「无决定」对权限请求的效果、计划驳回的效果，Claude Code 文档未写明，需在真实环境确认。

```mermaid
sequenceDiagram
  participant A as agent（阻塞式 hook）
  participant D as berthd
  participant C as 客户端（卡片 / 系统通知）
  A->>D: berth hook permission --wait（stdin：agent 的事件 JSON）
  D->>D: 校验调用方属于该 pane 进程树；生成 FeedRequest；pane 置 blocked(permission)
  D-->>C: StatePatch + 系统通知（带按钮）
  alt 用户在超时前回答
    C->>D: Command::AnswerFeed{ id, decision }
    D-->>A: 按该 agent 的 hook 输出格式返回决定
  else 超时（默认 120 s）或 Berth 无客户端在线
    D-->>A: 返回「无决定」，agent 回退到它自己 TUI 里的提示
  end
  D->>D: 记录到 feed 日志（0600，内容摘要经脱敏）
```

```rust
pub struct FeedRequest {
    pub id: FeedId,
    pub pane: PaneId,
    pub agent: AgentId,
    pub kind: FeedKind,
    pub created_at: Timestamp,
    pub deadline: Timestamp,
}
pub enum FeedKind {
    Permission { tool: String, summary: String },        // 例如「运行 npm test」；summary 经脱敏
    Plan { text: String },                                // 计划审批
    Question { prompt: String, options: Vec<String>, multi: bool },
}
pub enum FeedDecision { AllowOnce, AllowAlways, Deny { reason: Option<String> }, Answer(Vec<String>), ApprovePlan, RejectPlan }
```

- **第一个回答生效**：多个客户端同时在线时，任一端回答后其他端的卡片自动收起。
- **永远是建议性的**：没有回答就交还给 agent 自己的提示，Berth 不在线、客户端崩溃都不会卡住 agent。
- **哪些 agent 支持**：取决于其 hook 能否阻塞并接受外部决定，由 P0 信号调研回答（[15](15-agent-signals.md) 的矩阵有「Feed 阻塞 hook」一列）。不支持的 agent 只进收件箱，不显示回应按钮。
- **安全**：只接受来自该 pane 进程树的 hook；卡片显示来源 agent、pane、worktree 与请求摘要；`AllowAlways` 只写入该 agent 自己的权限机制（由适配器决定），Berth 不维护一份独立的「全局放行」列表。
- `Command::AnswerFeed` 属于易失层命令；Feed 请求本身不落盘，daemon 重启时未决请求全部按超时处理。

## 4. 统一通知管线

> **S2b 的实际做法**（2026-12-08）：去重、清洗、限速由收件箱完成；规则在 `inbox::notice_for`——等待、出错、Feed 通知，一轮完成只在应用不在前台时通知，普通通知只进收件箱。daemon 发 `StateOp::Notify`（不进快照）；窗口在应用不在前台、或该 pane 不是有焦点窗口正显示的 pane 时弹，产生超过 60 秒的（重连回放）不弹；条目变成已读（回到 working、被看过、被点开）或被移除时撤掉通知；点通知把窗口提到前面并选中该 pane。用 nsh 的通知接口，只在 macOS 上弹，且要从 `Berth.app` 运行（`scripts/bundle-macos.sh [--release] [OUT_DIR]` 打包，bundle id `dev.berth.app`，ad-hoc 签名）；裸二进制运行时 nsh 报告不可用，只进收件箱。Windows / Linux 暂不弹。

```mermaid
flowchart LR
  S1["OSC 9 / 777 / 99"] --> N["归一化"]
  S2["OSC 7501 状态转换"] --> N
  S3["hook 事件"] --> N
  S4["berth notify"] --> N
  N --> DD["去重：已接 hook 的 agent<br/>抑制其原始 OSC 通知"]
  DD --> SAN["不可信处理（终端输出、远端来源）<br/>剥控制字符 / 限长 / 按 pane 限速"]
  SAN --> R["规则：按状态与来源决定效果"]
  R --> E1["收件箱条目 + 未读"]
  R --> E2["系统通知（应用不在前台或 pane 不可见时）"]
  R --> E3["声音 / 角标"]
  R --> E4["用户命令钩子（stdin JSON，可选）"]
```

- 来源标注（`Origin`）贯穿到 UI：来自终端输出或远端的通知显示「来自终端输出」或主机名，防止伪造「请输入密码」一类的诱导（[ADR-0011](decisions/ADR-0011-agent-signal-trust.md)）。
- 规则（设计默认值）：`blocked` 与 Feed 请求 → 收件箱 + 系统通知 + 声音；`error` → 收件箱 + 系统通知；`done` → 收件箱（应用在后台时加系统通知）；普通 OSC 通知 → 收件箱。聚焦的 pane 不弹系统通知；可按 pane 静音。
- 用户命令钩子（参考 cmux notification hooks，[ADR-0016](decisions/ADR-0016-extension-model.md)）：**2026-12-21 做了**，配置 `[notify] command`，stdin 收到一行 JSON；
  看过了就不跑（人走开了不算在看：macOS 上键盘鼠标 2 分钟没动），输出不改变 Berth 的行为（[规格](superpowers/specs/2026-12-21-notify-command-design.md)）。

## 5. 自动命名（P4，默认关闭）

回合结束时调用该 agent 自己的 CLI（非交互模式）把对话总结成 2–5 个词，作为 worktree 或 pane 的显示名；用户手动命名后不再覆盖（参考 cmux、Rex）。

**落地（2026-12-20，[规格](superpowers/specs/2026-12-20-pane-naming-design.md)）**：只给 pane 起名。侧栏的名字依次取用户起的
（`berth pane rename`、`Cmd+Shift+L`，持久化）→ agent 总结的 → 程序设的终端标题（OSC 0 / 2，Claude Code 会设成任务摘要）→
命令名。agent 总结默认关（`[naming] summarize`），只用 Claude Code `UserPromptSubmit` hook 里这一轮的提问，不读对话记录文件；
同一轮的提问只总结一次，失败只记日志。

## 6. 阶段

| 功能 | 阶段 |
|---|---|
| 未读 / 已读、侧栏未读点与最新消息、跳到最新未读 | P1 |
| 收件箱面板、`berth inbox` | P1 |
| Feed（支持阻塞 hook 的 agent） | P1（依赖 P0 调研结论；不支持的 agent 只进收件箱） |
| 通知管线：归一化、去重、不可信处理、默认规则 | P1；用户命令钩子 P3 |
| 自动命名 | P4 |
