# S2b 计划 1：收件箱 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** daemon 维护最近 500 条注意力事件（状态进入等待 / 完成 / 出错、终端输出的通知、`berth notify`），经状态补丁同步给客户端；`berth inbox` 列出与跟随；窗口侧栏顶部「收件箱 (N)」打开列表，点一条跳到 pane 并标为已读。

**Architecture:** 纯逻辑在 `berthd::inbox`（环形、去重、清洗、限速、由状态变化生成条目）；`State` 持有条目镜像以便快照与补丁追平；daemon 在状态仲裁之后、终端事件里、`Command::Notify` 里喂它。客户端（CLI、ui-model）只读补丁。

**Tech Stack:** Rust；prost（term-proto 手写消息）；nsh。

**Spec:** `docs/superpowers/specs/2026-12-08-s2-agent-attention-design.md`（§2 目标 5、§5.5、§5.7 中与收件箱相关的「不可信处理」「来源标注」「回到 working 时撤掉」）。

## Global Constraints

- 「daemon 维护环形表（500 条，易失，不落盘）」；条目 `AttentionItem { id, pane, kind: FeedRequest|Blocked|TurnDone|Error|Notification, title, body, origin: Hook|TerminalOutput|Cli, created_unix_ms, read }`；「新条目与已读变化经 `StatePatch` 同步（新的 `StateOp`）」。
- 来源：状态进入 blocked / error / done「按 turn 去重：同一 turn 同一种只记一条」；OSC 9 / 777 / 99 通知；「已接 hook 的 agent 的原始 OSC 通知被抑制」；`berth notify`。
- 「来自终端输出的剥控制字符、限长 256、按 pane 每 10 秒至多 1 条」；「来自终端输出的通知标题前加『终端输出：』」；「结构化事件的原始 JSON 从不显示」。
- 「收件箱条目……在该 pane 回到 working 时撤掉」——本计划解释为：该 pane 的条目全部标为已读（列表里保留历史）。
- 只加不改协议字段与 tag（§8）。
- 窗口：「侧栏顶部一个『收件箱 (N)』入口，打开一个 nsh 面板列出条目；点击跳到 pane 并标为已读」；CLI：`berth inbox [--unread] [--follow]`（加 `--json`）。
- 文案：种类——等待（FeedRequest / Blocked）、完成、出错、通知；状态条目标题 `"<app 或命令名>：<等批准|等回答|等登录|等待|完成|出错>"`（与侧栏状态行同一套文案），正文是状态消息。

## Review Focus

1. `cat` 一个带大量 OSC 9 的文件：每个 pane 10 秒至多一条，不会把 500 条挤满（Task 2 `terminal_notifications_are_rate_limited`）。
2. OSC 文本里有转义序列、换行、超长内容：剥掉控制字符、限 256 字符，原样文字不被当成命令（Task 2 `terminal_text_is_sanitized`）。
3. pane 关掉后它的条目：一并移除，客户端不会点到一个不存在的 pane（Task 2 `removing_a_pane_drops_its_items`，Task 5 `open_item_of_missing_pane_only_marks_read`）。
4. 断线重连：快照带上全部条目，列表与未读数一致（Task 3 `snapshot_carries_attention_items`）。
5. 同一轮里反复进入等待：只记一条；下一轮再等待记新的一条（Task 2 `status_items_dedupe_per_turn`）。

---

### Task 1: 协议与终端通知

**Files:**
- Modify: `crates/term-proto/src/msg.rs`（新消息、`StateOp`、`Snapshot`、`Command`）
- Modify: `crates/berth-client/src/client.rs`（`apply_patch` 处理新 op）
- Modify: `crates/term-core/src/engine.rs`、`crates/term-core/src/screen.rs`（OSC 777 / 99）
- Test: `crates/term-proto` 已有的编解码测试文件；`crates/term-core` 的 screen 测试

**Interfaces:**
- Produces（term-proto）：
  - `enum AttentionKind { Unspecified = 0, FeedRequest = 1, Blocked = 2, TurnDone = 3, Error = 4, Notification = 5 }`
  - `enum AttentionOrigin { Unspecified = 0, Hook = 1, TerminalOutput = 2, Cli = 3 }`
  - `message AttentionItem { uint64 id = 1; string pane = 2; AttentionKind kind = 3; string title = 4; string body = 5; AttentionOrigin origin = 6; uint64 created_unix_ms = 7; bool read = 8; uint64 turn = 9; }`
  - `message RemoveAttention { uint64 id = 1; }`
  - `state_op::Op::UpsertAttention(AttentionItem)` tag 3，`state_op::Op::RemoveAttention(RemoveAttention)` tag 4
  - `Snapshot.attention: Vec<AttentionItem>` tag 4
  - `Command::MarkRead(MarkRead { repeated uint64 ids = 1; bool unread = 2; })` tag 17
  - `Command::Notify(Notify { string pane = 1; string title = 2; string body = 3; })` tag 18
- Produces（berth-client）：`apply_patch` 对 `UpsertAttention` 按 id 替换或追加，对 `RemoveAttention` 删除。
- Produces（term-core）：`TermEvent::Notify { title: String, body: String }`——OSC `777;notify;<title>;<body>` 与 OSC `99;<metadata>;<payload>`（只处理单段：metadata 里没有 `d=0`；`p=title` 的段作为标题、其余作为正文）。OSC 9 仍是 `TermEvent::Osc9`。

- [ ] **Step 1: 写失败的测试**
  - term-proto：`attention_roundtrip`——一个带两条 `AttentionItem` 的 `Snapshot` 与一个含 `UpsertAttention`、`RemoveAttention` 的 `StatePatch`、`MarkRead { ids: [3, 4], unread: true }`、`Notify` 编解码后相等。
  - berth-client：`apply_patch_tracks_attention`——快照无条目，补丁 upsert id 1、2，再 upsert id 1（read=true）、remove 2 → 快照只剩 id 1 且 read。
  - term-core：`osc777_and_osc99_notify`——输入 `\x1b]777;notify;Build;done\x07` 产生 `Notify { title: "Build", body: "done" }`；`\x1b]99;;hello\x1b\\` 产生 `Notify { title: "", body: "hello" }`；`\x1b]99;d=0;part\x1b\\` 不产生事件；`\x1b]777;other;x\x07` 不产生事件。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p term-proto -p berth-client -p term-core` → 编译失败（新类型不存在）。
- [ ] **Step 3: 实现**（daemon 里对 `TermEvent::Notify` 先加一个空分支，Task 3 再接）。
- [ ] **Step 4: 运行通过**：同上命令全部通过；`cargo build --workspace` 通过（所有 `match` 补全）。
- [ ] **Step 5: 提交** `feat(proto): 收件箱条目、MarkRead / Notify 命令；终端 OSC 777 / 99 通知`

### Task 2: `berthd::inbox`（纯逻辑）

**Files:**
- Create: `crates/berthd/src/inbox.rs`（`lib.rs` 加 `pub mod inbox;`）
- Test: 同文件 `mod tests`

**Interfaces:**
- Consumes: Task 1 的 `AttentionItem` 等。
- Produces:
  - `pub const CAP: usize = 500; pub const TEXT_MAX: usize = 256; pub const TERM_INTERVAL: Duration = Duration::from_secs(10);`
  - `pub struct NewItem { pub pane: String, pub kind: AttentionKind, pub title: String, pub body: String, pub origin: AttentionOrigin, pub turn: u64 }`
  - `pub enum Change { Upsert(AttentionItem), Remove(u64) }`
  - `pub struct Inbox`（`Default`）：
    - `pub fn push(&mut self, item: NewItem, now: Instant, wall_ms: u64) -> Vec<Change>`——`TerminalOutput` 来源：`sanitize` 标题与正文、同一 pane `TERM_INTERVAL` 内只收第一条；`Blocked` / `TurnDone` / `Error`：同一 `(pane, turn, kind)` 只收一条；超过 `CAP` 淘汰最旧的（产生 `Remove`）。id 从 1 递增。
    - `pub fn mark(&mut self, ids: &[u64], read: bool) -> Vec<Change>`（只为真正变了的产生 `Upsert`）
    - `pub fn mark_pane(&mut self, pane: &str, read: bool) -> Vec<Change>`——read：该 pane 全部标已读；unread：该 pane 最新一条标未读。
    - `pub fn remove_pane(&mut self, pane: &str) -> Vec<Change>`
    - `pub fn items(&self) -> impl Iterator<Item = &AttentionItem>`（旧到新）
  - `pub fn sanitize(s: &str, max: usize) -> String`——去掉 C0 / DEL / C1 控制字符（换行、制表符替换成空格），截到 `max` 个字符。
  - `pub fn from_status(pane: &str, name: &str, before: &PaneStatus, after: &PaneStatus) -> StatusEvent`，`pub struct StatusEvent { pub item: Option<NewItem>, pub withdraw: bool }`：`after.state` 为 Blocked 且（`before.state` 不是 Blocked 或 kind 变了）→ `Blocked` 条目；`after.state` 为 Done 且 `after.turn > before.turn` → `TurnDone`；`after.state` 为 Error 且 `before.state` 不是 Error → `Error`；`after.state` 为 Working 且 `before.state` 不是 Working → `withdraw = true`。标题按 Global Constraints 的文案（`name` 是 `after.app`，空则命令名）；来源 `Hook`（`after.source` 为 Hook）否则 `TerminalOutput`；`turn = after.turn`（Blocked 用 `after.turn`，即当前轮）。

- [ ] **Step 1: 写失败的测试**

```rust
#[test] fn ring_keeps_500_newest() { /* push 501 条 Cli 通知 → items().count()==500，最旧 id 1 被 Remove(1) */ }
#[test] fn status_items_dedupe_per_turn() { /* 同 pane turn 3 两次 Blocked → 只一条；turn 4 Blocked → 第二条 */ }
#[test] fn terminal_notifications_are_rate_limited() { /* 同 pane 0 s、5 s 各一条 → 一条；11 s → 两条；别的 pane 不受影响 */ }
#[test] fn terminal_text_is_sanitized() { /* body "a\x1b[31mb\nc" + 300 个 x → 无 '\x1b'、'\n' 变空格、chars().count()==256；Cli 来源同样清洗 */ }
#[test] fn mark_pane_read_and_unread() { /* p1 两条未读 → mark_pane(p1,true) 两个 Upsert；再 mark_pane(p1,false) 只有最新一条变未读 */ }
#[test] fn removing_a_pane_drops_its_items() { /* p1、p2 各一条 → remove_pane(p1) 返回 [Remove(id1)]，items 只剩 p2 */ }
#[test] fn from_status_maps_transitions() {
    // Working→Blocked(Permission) → Blocked 条目，标题 "claude-code：等批准"，正文为 msg；
    // Working→Done 且 turn 1→2 → TurnDone；Done→Done 同 turn → None；
    // Idle→Error → Error；Done→Working → withdraw；source Osc7501 → origin TerminalOutput
}
```

- [ ] **Step 2: 运行，确认失败**：`cargo test -p berthd --lib inbox` → 编译失败。
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：`cargo test -p berthd --lib inbox`
- [ ] **Step 5: 提交** `feat(berthd): 收件箱环形表、去重、清洗与限速`

### Task 3: daemon 接线、`berth notify`、`berth inbox --json`

**Files:**
- Modify: `crates/berthd/src/state.rs`（条目镜像）、`crates/berthd/src/daemon.rs`、`crates/berthd/src/agent.rs`（`pub fn hooked(&self) -> bool`）
- Modify: `crates/berth-cli/src/cli.rs`、`crates/berth-cli/src/commands.rs`
- Test: `crates/berthd/src/state.rs` 的 tests；`crates/berth-cli/tests/inbox.rs`（新）

**Interfaces:**
- Consumes: Task 1、Task 2。
- Produces:
  - `State::attention(&mut self, changes: Vec<inbox::Change>) -> Option<Change>`——把一组变化作为一个补丁提交（`Persist::None`；空则 None）；`State::snapshot()` 带上 `attention`（按 id 升序）。`State::commit` 改为接受多个 op。
  - daemon：
    - `agent_signal` 里 `important` 时调 `inbox::from_status`：有条目就 `push`，`withdraw` 就 `mark_pane(id, true)`。
    - `TermEvent::Osc9(s)` / `TermEvent::Notify { title, body }`：pane 的 `agent.hooked()` 为假时 `push` 一条 `Notification`、来源 `TerminalOutput`、`turn` 取当前 turn（OSC 9 照旧也送进状态仲裁）。
    - `Command::Notify`：`pane` 非空时必须存在（`find`，否则按现有方式 Rejected NotFound）；`push` 来源 `Cli`；ack 带条目所在 pane。
    - `Command::MarkRead`：`mark(ids, !unread)`，ack。
    - `Command::MarkSeen`：除了原有的 turn 处理，再 `mark_pane(pane, !unseen)`。
    - pane 移除时 `remove_pane`。
  - CLI：
    - `berth notify [--pane P] TITLE [BODY]`：`--pane` 缺省取环境变量 `BERTH_PANE_ID`（没有则为空）。
    - `berth inbox [--unread] [--json] [--follow]`（Task 3 只做 `--json` 与 `--unread`；人读输出与 `--follow` 在 Task 4）：`--json` 输出 `{"items":[{id,pane,kind,title,body,origin,created_unix_ms,read}]}`，新到旧；`kind` 取值 `feed|blocked|done|error|notification`，`origin` 取值 `hook|terminal|cli`。
    - 现有 `inbox read|unread PANE` 子命令保持；`berth inbox` 不带子命令时列出。

- [ ] **Step 1: 写失败的测试**
  - state.rs：`snapshot_carries_attention_items`——`attention([Upsert(a), Upsert(b)])` 返回一个补丁（两个 op）、epoch + 1；`snapshot().attention` 两条；`catch_up` 从旧 epoch 回放得到这个补丁。
  - `tests/inbox.rs`（用 `common`，参照 `tests/hook.rs` 的 `pane` / `Cleanup` 写法）：
    - `turn_done_from_hook_lands_in_inbox`：pane 里依次 `berth hook UserPromptSubmit`、`berth hook Stop`（`--agent claude`，stdin `/dev/null`）→ 10 秒内 `berth inbox --json` 有一条 `kind == "done"`、`origin == "hook"`、`pane == id`、`read == false`。
    - `notify_from_cli`：`berth notify --pane <id> 部署 完成` → 一条 `notification`、`origin == "cli"`、title `部署`、body `完成`；`berth notify --pane nope x` 退出码 4。
    - `osc_notification_from_terminal`（Unix）：pane 里 `printf '\033]777;notify;T;B\007'; sleep 30` → 一条 `origin == "terminal"`、title `T`、body `B`；同一 pane 立刻再发一条不增加（限速）。
    - `hooked_agent_osc_is_suppressed`（Unix）：pane 里先 `berth hook SessionStart`，再 `printf '\033]9;hi\007'` → 没有 `notification` 条目。
    - `inbox_read_marks_items`：`notify_from_cli` 之后 `berth inbox read <id>` → 该条 `read == true`；`berth inbox --json --unread` 为空。
    - `closing_pane_removes_items`：notify 后 `berth pane close <id>` → 10 秒内列表里没有该 pane 的条目。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berthd --lib state && cargo test -p berth-cli --test inbox`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：同上；再跑 `cargo test -p berthd -p berth-cli` 全绿。
- [ ] **Step 5: 提交** `feat: daemon 收件箱接线，berth notify、berth inbox --json`

### Task 4: `berth inbox` 的人读输出与 `--follow`

**Files:**
- Modify: `crates/berth-cli/src/commands.rs`
- Modify: `crates/berth-client/src/client.rs`（如需：`pub fn wait_patch(&mut self, timeout: Duration) -> Result<bool, ClientError>`，epoch 变了返回 true，超时 false）
- Test: `crates/berth-cli/tests/inbox.rs`

**Interfaces:**
- Produces: 人读一行一条，新到旧：`"{未读 '•' 或 ' '} {id}  {pane 前 6 位或 '-'}  {种类文案}  {标题}{正文非空时 '：' + 正文}"`；`origin == TerminalOutput` 的标题前加「终端输出：」。`--follow`：先打印现有（受 `--unread` 过滤），之后每出现一个新 id 打印一行（`--json` 时每行一个条目对象），直到连接断开（退出码 0）。

- [ ] **Step 1: 写失败的测试**
  - `inbox_human_output_labels_terminal_origin`（Unix）：OSC 777 条目 → `berth inbox` 输出里有一行含 `终端输出：T：B`，行首是 `•`。
  - `inbox_follow_prints_new_items`：后台起 `berth inbox --follow --json`（stdout 管道），然后 `berth notify --pane <id> later`，5 秒内从管道读到一行含 `"title":"later"`；结束时 kill 子进程。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berth-cli --test inbox`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：同上。
- [ ] **Step 5: 提交** `feat(cli): berth inbox 人读输出与 --follow`

### Task 5: 窗口——收件箱入口与面板

**Files:**
- Modify: `crates/berth-ui-model/src/model.rs`（条目镜像、`Event::OpenInboxItem`）
- Modify: `crates/berth-app/src/sidebar.rs`（`inbox_title`、`inbox_rows`）、`crates/berth-app/src/app.rs`（每个窗口的面板开关、`SidebarAction` 处理）
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`InboxRow`、`SidebarAction::{ToggleInbox, OpenItem(u64)}`、渲染）
- Test: `crates/berth-ui-model/tests/inbox.rs`（新）、`sidebar.rs` 的 tests

**Interfaces:**
- Consumes: Task 1 的协议。
- Produces:
  - ui-model：`AppModel::inbox(&self) -> &[AttentionItem]`（新到旧）、`AppModel::inbox_unread(&self) -> usize`；快照与补丁维护它。`Event::OpenInboxItem { window: WindowId, id: u64 }`：条目的 pane 还在 → 等同 `Select`（含 MarkSeen 规则）；条目未读 → 发 `Command::MarkRead { ids: [id], unread: false }`。
  - nsh：`pub struct InboxRow { pub id: u64, pub title: String, pub body: String, pub unread: bool }`；`set_sidebar` 再加参数 `inbox: (String, Option<Vec<InboxRow>>)`——入口文字与（打开时的）条目；侧栏标题下一行是入口（点击发 `ToggleInbox`），打开时其下列出条目（未读加「•」，正文灰色），点条目发 `OpenItem(id)`。
  - sidebar.rs：`pub fn inbox_title(model) -> String` → `"收件箱 (N)"`（N = 未读数；0 时 `"收件箱"`）；`pub fn inbox_rows(model) -> Vec<InboxRow>`——最多 50 条新到旧；标题按 Task 4 的规则（终端输出前缀）、正文截到 `MSG_MAX`。
  - app.rs：每个窗口一个「面板是否打开」标志；`OpenItem` 后保持打开。

- [ ] **Step 1: 写失败的测试**
  - ui-model `tests/inbox.rs`：`inbox_follows_snapshot_and_patches`（快照 2 条、补丁 upsert 1 条、remove 1 条 → `inbox()` 新到旧、`inbox_unread()` 正确）；`open_item_selects_pane_and_marks_read`（`OpenInboxItem` → 选中该 pane，发 `MarkRead { ids: [id], unread: false }`）；`open_item_of_missing_pane_only_marks_read`（pane 已不在 → 选择不变，仍发 `MarkRead`）；`open_read_item_sends_nothing`。
  - sidebar.rs：`inbox_title_counts_unread`（0 → "收件箱"，2 → "收件箱 (2)"）；`inbox_rows_label_terminal_origin_and_cap`（60 条 → 50；终端来源标题以「终端输出：」开头）。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berth-ui-model --test inbox && cargo test -p berth-app --lib sidebar`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：同上；`cargo clippy --workspace --all-targets -- -D warnings`；`cargo run -p berth-app -- --smoke` 输出 `smoke ok`。
- [ ] **Step 5: 提交** `feat(app): 侧栏收件箱入口与面板`

### Task 6: 文档与全量检查

**Files:**
- Modify: `docs/16-attention.md` 第 2 节（S2b 实际做法：500 条、去重、限速、撤掉 = 标已读、pane 关闭即移除条目、OSC 99 只处理单段）
- Modify: `docs/10-agent-cli.md`（`berth inbox` / `berth notify` 标注已实现）
- Modify: `docs/spike-report.md` 的「S2a 验收（待做）」改名「S2 验收（待做）」，加：收件箱入口与面板、点条目跳转。

- [ ] **Step 1: 写文档**
- [ ] **Step 2: 全量检查**：`cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 全部通过。
- [ ] **Step 3: 提交并推送** `docs: S2b 收件箱`；尝试 CI（账单问题未解决时记入 ledger）。
