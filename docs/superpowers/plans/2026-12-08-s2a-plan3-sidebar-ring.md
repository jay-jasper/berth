# S2a 计划 3：侧栏状态环与未读切换 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 窗口侧栏为每个有 agent 状态的 pane 画状态环、行尾显示最新消息、状态行显示来源；未读对 agent pane 改为 `turn > seen_turn`，用户看着它（选中且窗口有焦点）或在它里面输入时发 `MarkSeen`。

**Architecture:** 纯逻辑都在 `berth-ui-model`（`PaneView.status`、`is_unread`、`MarkSeen` 何时发）与 `berth-app/src/sidebar.rs`（行的状态环、颜色、消息、状态行），各自单元测试；nsh 侧只是把 `SidebarRow` 的新字段画出来；窗口层把画布失焦报给模型（`Event::WindowBlurred`）。

**Tech Stack:** Rust；nsh（`text(..).text_color(rgb(..))`）；term-proto 的 `PaneStatus`、`MarkSeen`。

**Spec:** `docs/superpowers/specs/2026-12-08-s2-agent-attention-design.md`（§2 目标 2、3；§5.4）。

## Global Constraints

- 状态环：「空闲 / 在跑不提醒；等批准、等回答醒目色；一轮完成完成色；出错错误色；行尾显示最新一条消息；悬停或状态行可以看到当前状态来自哪个来源」（§2 目标 2）。本计划用状态行（侧栏底部），不做悬停。
- 未读：`turn > seen_turn`；`MarkSeen` 在「窗口在该 pane 被选中且窗口有焦点、或用户在该 pane 有输入时发」（§5.4）。
- 「有 `PaneStatus.state != None` 的 pane 用状态环与 turn 未读；其余 pane 保持 S1b 的输出计数未读点」（§5.4）。
- `turn` 只服务未读（§7）。
- 颜色（本计划定）：醒目（blocked）`0xe8590c`，完成 `0x2f9e44`，出错 `0xe03131`，空闲 / 在跑 `0x868e96`，消息文字 `0x868e96`。
- 文案（本计划定）：空闲、在跑、等批准、等回答、等登录、等待（blocked 无 kind）、完成、出错；来源：hook、OSC 7501、OSC 9。

## Review Focus

1. 用户切到别的应用时，正选中的 agent pane 一轮结束：应保持未读，回到 Berth 时才算看过（Task 1 `blurred_window_does_not_mark_seen`；真实的应用失焦是否触发画布 `focus(false)` 留给手动验收）。
2. 两个窗口显示同一 pane，只有一个有焦点：只有有焦点的那个算看过（Task 1 `only_focused_window_marks_seen`）。
3. 断线重连后，快照里选中的 pane 仍有未读：重连后立即标为已读（Task 1 `reconnect_marks_selected_seen`）。
4. agent 退出、状态回到 None：不能因为期间输出计数涨了而突然冒出输出未读点（Task 1 `status_cleared_does_not_flash_output_unread`）。
5. `MarkSeen` 被拒（pane 刚关）或 daemon 还没回补丁：不能每个事件重发一次（Task 1 `mark_seen_sent_once_per_turn`）。

---

### Task 1: 模型——agent 状态、turn 未读、MarkSeen

**Files:**
- Modify: `crates/berth-ui-model/src/model.rs`
- Test: 同文件 `mod tests`

**Interfaces:**
- Produces:
  - `pub struct AgentView { pub state: AgentState, pub kind: Option<AgentBlockedKind>, pub msg: String, pub app: String, pub source: StatusSource, pub turn: u64, pub seen_turn: u64 }`（枚举用 `term_proto::msg` 的；`kind` 为 `Unspecified` 时 None）
  - `PaneView.status: Option<AgentView>`：`PaneState.status` 存在且 `state != None` 时为 Some。
  - `Event::WindowBlurred(WindowId)`：`focused == Some(w)` 时置 None。
  - `AppModel::is_unread(w, pane)`：有 status → `turn > seen_turn` 且（该窗口选中它且有焦点时为 false）；否则 S1b 原逻辑。
  - 有 status 的 pane：每次更新把所有窗口的 `seen[pane]` 推到当前 `out_seq`（状态清掉后不冒输出未读点）。
  - `MarkSeen` 规则：`fn mark_seen(&mut self, w, force: bool, fx)`——窗口 `w` 选中的 pane 有 status 且 `turn > seen_turn` 且 `marked[pane] < turn`，并且（`force` 或 `focused == Some(w)`）时，经 `self.command` 发 `Command::MarkSeen(MarkSeen { pane, unseen: false })`，记 `marked[pane] = turn`。触发点：`Select`、`WindowFocused`、`Connected`（对 focused 窗口）、补丁 / 快照更新后（对 focused 窗口）、输入（`force = true`）。pane 移除时清 `marked`。

- [ ] **Step 1: 写失败的测试**（测试里用 helper `fn marks(fx: &[Effect]) -> Vec<String>` 取出所有 `MarkSeen` 的 pane，`fn status(turn, seen, state) -> PaneStatus`）

```rust
#[test] fn agent_pane_unread_follows_turn() {
    // p1（选中）、p2 有 status Done turn=2 seen=1 → is_unread(w,p2)；
    // p2 out_seq 涨（Activity）但 turn==seen 的另一个 p3 → 不未读
}
#[test] fn selecting_agent_pane_in_focused_window_marks_seen() {
    // WindowOpened + WindowFocused；Select p2 → marks == ["p2"]；再 Select p1、Select p2 → 不再发
}
#[test] fn turn_ending_while_watching_marks_seen() {
    // 选中 p2 且有焦点，补丁把 p2 turn 1→2 → marks == ["p2"]
}
#[test] fn blurred_window_does_not_mark_seen() {
    // WindowBlurred 后补丁 turn++ → marks 空，is_unread(w,p2) 为 true；WindowFocused → marks == ["p2"]
}
#[test] fn input_marks_seen() {
    // 失焦状态下 Event::Text 发给选中的 p2 → marks == ["p2"]
}
#[test] fn only_focused_window_marks_seen() {
    // 窗口 1、2 都选中 p2，焦点在 1：补丁 turn++ → 恰好一个 MarkSeen
}
#[test] fn reconnect_marks_selected_seen() {
    // Disconnected → Connected(快照里选中的 p2 turn>seen) → marks == ["p2"]
}
#[test] fn status_cleared_does_not_flash_output_unread() {
    // p2 有 status 时 Activity out_seq 涨；补丁把 status 去掉 → is_unread(w,p2) == false
}
#[test] fn mark_seen_sent_once_per_turn() {
    // 选中且有焦点，同一 turn 连续多个补丁（只改 msg）→ 总共一个 MarkSeen
}
```

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p berth-ui-model`
Expected: 编译失败（`WindowBlurred`、`PaneView.status` 不存在）。

- [ ] **Step 3: 实现上面 Interfaces 里的类型与规则**

- [ ] **Step 4: 运行通过**

Run: `cargo test -p berth-ui-model`
Expected: 全部通过（含 S1b 原有测试）。

- [ ] **Step 5: 提交** `feat(ui-model): agent 状态、按 turn 的未读与 MarkSeen`

### Task 2: 侧栏——状态环、消息、来源；窗口失焦

**Files:**
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`SidebarRow`、`sidebar_view`）
- Modify: `crates/berth-app/src/sidebar.rs`（`rows`、新 `status_line`）
- Modify: `crates/berth-app/src/app.rs`（画布 `focus(false)` → `Event::WindowBlurred(w)`；侧栏底部加状态行）

**Interfaces:**
- Consumes: Task 1 的 `PaneView.status`、`AgentView`、`Event::WindowBlurred`。
- Produces:
  - `pub enum Ring { Plain, Idle, Working, Attention, Done, Error }`（berth-shell `nsh`，`Plain` = 没有 agent 状态）
  - `SidebarRow` 加 `ring: Ring`、`msg: String`（agent 的最新消息，截到 `MSG_MAX = 32` 字符加「…」，无则空）。
  - `status` 字段：Plain 保持「●」/「✕ n」；agent pane 用环形字符：Idle「○」、Working「◐」、Attention「◉」、Done「●」、Error「✕」（pane 已退出时仍用「✕ n」）。
  - `pub fn status_line(model: &AppModel, window: WindowId) -> Option<String>`：选中的 pane 有 status 时为 `"<app 或命令名>：<文案>（来源：<来源>）"`，如 `"claude-code：等批准（来源：hook）"`。
  - nsh 渲染：状态字符按 Global Constraints 的颜色（`text(..).text_color(rgb(..))`），行尾消息灰色；Sidebar 底部在连接状态上方显示 `status_line`（`Sidebar` 加 `status_line: Option<String>`）。

- [ ] **Step 1: 写失败的测试**（`sidebar.rs` 的 `mod tests`）

```rust
#[test] fn ring_follows_agent_state() {
    // Working→(Working,"◐")，Blocked+Permission→(Attention,"◉")，Done→(Done,"●")，Error→(Error,"✕")，Idle→(Idle,"○")，无 status→(Plain,"●")
}
#[test] fn exited_agent_pane_shows_exit_code() { /* alive=false 且有 status → status == "✕ 3" */ }
#[test] fn row_msg_is_truncated() { /* 40 字符消息 → 32 字符 + "…"；空消息 → "" */ }
#[test] fn status_line_names_source() {
    // 选中 p（app "claude-code"，Blocked Permission，来源 Hook）→ Some("claude-code：等批准（来源：hook）")；
    // app 为空时用命令名；未选中或无 status → None
}
```

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p berth-app --lib sidebar`
Expected: 编译失败（`Ring`、`status_line` 不存在）。

- [ ] **Step 3: 实现 `rows` / `status_line`、nsh 渲染与 `WindowBlurred` 接线**

- [ ] **Step 4: 运行通过并检查整体**

Run: `cargo test -p berth-app -p berth-shell -p berth-ui-model && cargo clippy --workspace --all-targets -- -D warnings`
Expected: 通过、无警告。

- [ ] **Step 5: 提交** `feat(app): 侧栏状态环、最新消息与来源，窗口失焦上报`

### Task 3: 文档与验收清单

**Files:**
- Modify: `docs/spike-report.md`（加「S2a 验收（待做）」：规格 §8 的 1、5 项与本计划 Review Focus 1、2，和 S1b 验收合并做）
- Modify: `docs/16-*.md` 或侧栏相关文档里注明 S2a 的状态环与未读规则（找不到对应文档则写进 `docs/15-agent-signals.md` 的状态仲裁附注）

- [ ] **Step 1: 写文档**
- [ ] **Step 2: 全量检查**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 全部通过。

- [ ] **Step 3: 提交并推送** `docs: S2a 侧栏状态环与未读`；尝试 `gh workflow run ci --ref main -R jay-jasper/berth`（账单问题未解决时记入 ledger）。
