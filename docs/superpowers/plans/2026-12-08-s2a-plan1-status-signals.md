# S2a 计划 1：状态信号与仲裁实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** daemon 知道每个 pane 里 agent 的状态：term-core 解析 OSC 7501（并应答探测）与 OSC 9；daemon 接收 hook 事件并按对端 pid 归属到 pane；按 ADR-0011 仲裁出每个 pane 的 `PaneStatus`（含 `turn` / `seen_turn`），经 `StatePatch` 同步给所有客户端。

**Architecture:** OSC 7501 的语法、限制、记录表与生命周期在 term-core 的新模块 `status.rs`（零依赖、纯逻辑）。hook 事件到状态的映射与仲裁在 berthd 的新模块 `agent.rs`（纯逻辑：输入事件与当前时刻，输出新状态与下一个定时点），用单元测试覆盖。daemon 只做接线：连接时记下对端 pid，`Command::Hook` 沿父进程链找到 pane，`agent.rs` 的结果写进 `PaneRec` 的易失状态。

**Tech Stack:** Rust 2024；term-core、term-proto、berthd；serde_json（解析 hook 的事件 JSON）。

**Spec:** [docs/superpowers/specs/2026-12-08-s2-agent-attention-design.md](../specs/2026-12-08-s2-agent-attention-design.md) 第 3 节、第 5.1、5.3、5.4 节；[docs/02](../../02-protocols.md) 第 2.1–2.2 节（OSC 7501 0.4）；[docs/15](../../15-agent-signals.md) 第 3 节矩阵。

S2a 共 3 个计划：**1 状态信号与仲裁（本计划）** → 2 包装脚本、shell 集成、`berth hook` / `skill` / `inbox` → 3 侧栏状态环与未读切换。S2b 另写计划。

## Global Constraints

- OSC 7501 严格按 docs/02 第 2.1–2.2 节：`OSC 7501 ; pairs ST`，pair 用 `:` 分隔、`key=value`；格式错的 pair 跳过；未知 key 忽略；重复 key 取最后一个；`state` 必填（`idle`、`working`、`done`、`blocked`、`error`、`clear`，不认识整条忽略）；`kind` 只配 `blocked`（`permission`、`question`、`auth`）；`msg` / `title` 是 base64 UTF-8，解码后含控制字符（U+0000–U+001F、U+007F、U+0080–U+009F）整条丢弃；整条 ≤ 4096 字节、key ≤ 16 字节、`msg` 编码后 ≤ 2732、`title` 编码后 ≤ 256、`app` ≤ 32、`id` 总长 ≤ 128 / 每段 ≤ 32 / 深度 ≤ 8；每终端最多 256 条记录，超限淘汰最久未更新的；`working` / `blocked` 记录在 OSC 133 A 与进程退出时丢弃，`done` / `error` 保留；RIS 清空全部，DECSTR 不清；`state=clear` 删除该记录。
- 探测 `OSC 7501 ; ? ST` 的应答固定为 `ESC ] 7501 ; ? : states=idle,working,done,blocked,error,clear : kinds=permission,question,auth ESC \`。
- 仲裁（规格 5.4）：hook 状态 2 分钟内有效（`HOOK_FRESH = 120 s`），期间 OSC 7501 只更新 `msg`；超时后 OSC 7501 接管；hook 状态为 working 而 OSC 7501 离开 working 后 3 秒（`ESC_GRACE = 3 s`）内没有新的 hook → 按 OSC 7501 更新；Codex 的 OSC 9 只在该 pane 从未收到过 hook、`notify` 与 OSC 7501 时当作一轮完成；第二段是数字的 OSC 9（`9;4;…` 进度）忽略。
- `turn` 在状态从 working 进入 done / blocked / error 时加一（任何来源）；`MarkSeen` 把 `seen_turn` 设为 `turn`，`unseen` 时设为 `turn - 1`（不小于 0）。`PaneStatus` 是易失状态：不写进 SQLite，daemon 重启后为空。
- `msg` 变化最多每秒推一次补丁（状态、来源、turn 变化立即推）。
- 协议只加不改；新字段与命令过 schema 基线。

## Review Focus

1. **伪造的 OSC 7501**（`cat` 一个含 `ESC]7501;state=blocked:kind=permission` 的文件）：只能影响来源为 OSC 7501 的状态，不能覆盖 2 分钟内的 hook 状态，`source` 如实标为 Osc7501。→ Task 3 `fresh_hook_state_is_not_overridden_by_osc`。
2. **hook 来自不属于任何 pane 的进程**（用户在别的终端里手动跑 `berth hook`）：Ack，但不改任何 pane。→ Task 4 `hook_from_outside_any_pane_is_ignored`。
3. **agent 退出时还是 working / blocked**：状态回到 idle（OSC 7501 记录按生命周期丢弃；hook 来源的 working 在进程退出时也清掉），不能永远亮着「在跑」。→ Task 4 `pane_exit_clears_working_status`。
4. **超长或畸形的 hook payload**（非 JSON、巨大、缺字段）：按「未知事件」处理，不 panic、不改状态。→ Task 3 `malformed_payload_is_ignored`。
5. **非常频繁的 OSC 7501 更新**（progress 每 100 ms 一条）：补丁不超过每秒一次（状态不变时）。→ Task 4 `msg_updates_are_throttled`。

---

### Task 1: term-core 的 OSC 7501 记录表、探测应答与 OSC 9

**Files:**
- Create: `crates/term-core/src/status.rs`；Modify: `crates/term-core/src/lib.rs`、`crates/term-core/src/screen.rs`（`osc_dispatch` 分派 7501、9、133；RIS 清空）、`crates/term-core/src/engine.rs`（`TermEvent` 新变体）、`crates/term-core/src/terminal.rs`（访问器）
- Test: `crates/term-core/tests/status.rs`

**Interfaces:**
- Produces（`term_core::status`）：
  - `pub enum ProgramState { Idle, Working, Done, Blocked, Error }`；`pub enum BlockedKind { Permission, Question, Auth }`
  - `pub struct StatusRecord { pub id: String /* 根记录为 "" */, pub state: ProgramState, pub kind: Option<BlockedKind>, pub progress: Option<u8>, pub app: Option<String> /* 已按祖先继承 */, pub title: Option<String>, pub msg: Option<String>, pub updated: u64 /* 单调计数，用于淘汰与「最近」 */ }`
  - `pub fn parse_report(body: &str) -> Option<Report>`（`body` 是 `7501;` 之后的部分；`Report` 为 `Probe` 或 `Set { id, record 字段 }` 或 `Clear { id }`；不合规返回 None）
  - `pub struct StatusTable`：`apply(&mut self, report)`、`drop_transient(&mut self)`（丢弃 working / blocked，用于 OSC 133 A 与进程退出）、`clear(&mut self)`（RIS）、`effective(&self) -> Option<&StatusRecord>`（有根记录取根记录，否则取 `updated` 最大的）
  - `pub const PROBE_REPLY: &[u8]`（Global Constraints 里的字节）
- Produces（`term_core`）：`TermEvent::Status`（记录表变了，一次 `feed` 至多一个）、`TermEvent::Osc9(String)`（剥控制字符；第二段是数字的不产生）；`Terminal::status(&self) -> Option<&StatusRecord>`（`effective`）、`Terminal::drop_transient_status(&mut self)`

- [ ] **Step 1: 写失败的测试**（`crates/term-core/tests/status.rs`；`fed(bytes) -> (Terminal, Vec<TermEvent>)` 帮手；`b64(s)` 用一个测试内的小 base64 编码函数）：

```rust
#[test]
fn root_report_sets_state_kind_msg() {
    let (t, ev) = fed(format!("\x1b]7501;state=blocked:kind=permission:app=claude-code:msg={}\x1b\\", b64("Bash: rm")).as_bytes());
    let r = t.status().unwrap();
    assert_eq!((r.state, r.kind, r.app.as_deref(), r.msg.as_deref()), (ProgramState::Blocked, Some(BlockedKind::Permission), Some("claude-code"), Some("Bash: rm")));
    assert!(ev.contains(&TermEvent::Status));
}

#[test]
fn bad_pairs_are_skipped_and_bad_reports_dropped() {
    // 格式错的 pair 跳过：state 仍生效
    assert_eq!(fed(b"\x1b]7501;state=working:junk:progress=40\x07").0.status().unwrap().progress, Some(40));
    // state 不认识：整条忽略
    assert!(fed(b"\x1b]7501;state=sleeping\x07").0.status().is_none());
    // msg 解码后含控制字符：整条丢弃
    assert!(fed(format!("\x1b]7501;state=done:msg={}\x07", b64("a\x1bb")).as_bytes()).0.status().is_none());
    // kind 配 working：忽略 kind
    assert_eq!(fed(b"\x1b]7501;state=working:kind=permission\x07").0.status().unwrap().kind, None);
}

#[test]
fn probe_is_answered() {
    let mut t = Terminal::new(10, 2);
    t.feed(b"\x1b]7501;?\x1b\\", &mut Vec::new());
    assert_eq!(t.take_replies(), PROBE_REPLY);
}

#[test]
fn child_records_inherit_app_and_effective_prefers_root() {
    // id=a 的子记录 a/b 继承 a 的 app；没有根记录时 effective 取最近更新的
}

#[test]
fn transient_records_drop_on_prompt_mark_and_ris_clears_all() {
    // working 记录 + OSC 133 ; A → 被丢弃；done 记录 + OSC 133 ; A → 保留；ESC c → 全清
}

#[test]
fn table_is_capped_at_256_records() {
    // 300 条不同 id 的报告后表里 256 条，最早的被淘汰
}

#[test]
fn osc9_notification_but_not_progress() {
    // ESC]9;hello ESC\ → TermEvent::Osc9("hello")；ESC]9;4;50 ESC\ → 不产生
}
```

（省略号处的测试体按注释写。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-core --test status`
Expected: 编译失败（模块与类型不存在）。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p term-core`
Expected: 全部通过（已有测试不受影响）。

- [ ] **Step 5: 提交**

```bash
git add crates/term-core
git commit -m "feat(term-core): OSC 7501 记录表与探测应答、OSC 9"
```

---

### Task 2: 协议增量（term-proto）

**Files:**
- Modify: `crates/term-proto/src/msg.rs`、`crates/term-proto/src/samples.rs`、`crates/term-proto/schema/baseline.txt`（更新模式生成）
- Test: `crates/term-proto/tests/msg.rs`

**Interfaces:**
- Produces（`term_proto::msg`）：
  - 枚举 `AgentState { None = 0, Idle = 1, Working = 2, Done = 3, Blocked = 4, Error = 5 }`、`AgentBlockedKind { Unspecified = 0, Permission = 1, Question = 2, Auth = 3 }`、`StatusSource { Unknown = 0, Hook = 1, Osc7501 = 2, Osc9 = 3 }`
  - `PaneStatus { AgentState state = 1; AgentBlockedKind kind = 2; string msg = 3; string app = 4; StatusSource source = 5; uint64 turn = 6; uint64 seen_turn = 7; uint64 updated_unix_ms = 8; uint32 progress = 9 /* 0–100，101 表示没有 */ }`
  - `PaneState` 加 `PaneStatus status = 13`
  - 命令：`Hook { string agent = 1; string event = 2; string payload = 3 }`（oneof 标签 15）、`MarkSeen { string pane = 1; bool unseen = 2 }`（标签 16）
  - `Ack` 加 `string output = 4`（hook 要写到 stdout 的内容；其余命令为空）
- 新样本进 `after_v1()`：`"Command.Hook"`、`"Command.MarkSeen"`、`"Snapshot.status"`（一个带 `PaneStatus` 的 pane）、`"CommandReply.Ack.output"`。

- [ ] **Step 1: 写失败的测试**：样本与 `tests/msg.rs`：

```rust
#[test]
fn old_pane_state_has_no_status() {
    let old = PaneState { id: "p".into(), ..Default::default() }.encode_to_vec();
    assert!(PaneState::decode(&*old).unwrap().status.is_none());
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-proto`
Expected: 编译失败。

- [ ] **Step 3: 实现**消息与样本；berthd 里新字段先给默认值，新命令先回 `Ack`（Task 4 接上）。

- [ ] **Step 4: 更新 schema 基线并运行**

Run: `BERTH_UPDATE_SCHEMA=1 cargo test -p term-proto && cargo test -p term-proto && cargo build --workspace --all-targets`
Expected: 基线只有 `+` 行；全部通过、整个工作区能编译。

- [ ] **Step 5: 提交**

```bash
git add crates/term-proto crates/berthd
git commit -m "feat(proto): PaneStatus、Hook、MarkSeen"
```

---

### Task 3: 仲裁（`berthd::agent`，纯逻辑）

**Files:**
- Create: `crates/berthd/src/agent.rs`；Modify: `crates/berthd/src/lib.rs`、`crates/berthd/Cargo.toml`（`serde_json`）
- Test: `agent.rs` 内 `#[cfg(test)]`

**Interfaces:**
- Consumes：Task 1 的 `StatusRecord`、`ProgramState`、`BlockedKind`；Task 2 的 `PaneStatus` 与枚举。
- Produces（`berthd::agent`）：
  - `pub const HOOK_FRESH: Duration = 120 s; pub const ESC_GRACE: Duration = 3 s;`
  - `pub enum Signal<'a> { Hook { agent: &'a str, event: &'a str, payload: &'a str }, Osc7501(Option<&'a StatusRecord>), Osc9(&'a str), Exited }`
  - `pub struct AgentState`；`AgentState::new() -> Self`
  - `pub fn apply(&mut self, signal: Signal, now: Instant, wall_ms: u64) -> bool`：返回 `PaneStatus` 是否变了（`msg` 变化也算）
  - `pub fn tick(&mut self, now: Instant, wall_ms: u64) -> bool`：处理到期的 `ESC_GRACE` / `HOOK_FRESH`
  - `pub fn next_deadline(&self) -> Option<Instant>`
  - `pub fn status(&self) -> PaneStatus`；`pub fn mark_seen(&mut self, unseen: bool) -> bool`
  - `pub fn hook_output(agent: &str, event: &str, pane: &str) -> String`：`SessionStart` 时给 agent 的一段上下文（所在 pane id 与 `berth pane ls` / `berth pane send` 的用法，3 行以内），其余为空
- 映射（规格 5.3）：claude：`UserPromptSubmit` → working；`PostToolUse` → 若 blocked 则 working；`Stop` → done，payload 的 `background_tasks` 或 `session_crons` 为非空数组时不变；`StopFailure` → error（`msg` 取 `error_type`）；`PermissionRequest` → blocked(permission)（`msg` 取 `tool_name` + 摘要）；`PreToolUse` 且 `tool_name` 为 `ExitPlanMode` / `AskUserQuestion` → blocked(question)，其他工具不变；`Notification`：`notification_type`（或 payload 里等价的字段，实现时对照 Claude Code 的 hook 文档 / docs/15 矩阵核对字段名，Ruling 记入）为 `agent_needs_input` → blocked(question)，`idle_prompt` 忽略；`SessionStart` → 记下 `session_id`，不改状态。codex：`notify` 且 payload 的 `type` 为 `agent-turn-complete` → done。未知事件或 payload 不是 JSON → 不改状态。

- [ ] **Step 1: 写失败的测试**（`at(s)` = 起点加 s 秒；`hook(a, e, p)` 构造 `Signal::Hook`；`osc(state)` 构造一条根记录）：

```rust
#[test]
fn claude_turn_cycle_counts_turns() {
    let mut a = AgentState::new();
    a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0), 0);
    assert_eq!(a.status().state, AgentState::Working as i32);
    a.apply(hook("claude", "Stop", "{}"), at(5), 0);
    let s = a.status();
    assert_eq!((s.state, s.turn, s.seen_turn, s.source), (AgentState::Done as i32, 1, 0, StatusSource::Hook as i32));
    a.mark_seen(false);
    assert_eq!(a.status().seen_turn, 1);
}

#[test]
fn permission_then_answered_in_agent_ui() {
    // UserPromptSubmit → PermissionRequest（blocked/permission，turn 1）→ PostToolUse → working
}

#[test]
fn stop_with_background_work_is_not_done() {
    // Stop 的 payload {"background_tasks":[{"id":"x"}]} → 仍是 working，turn 不变
}

#[test]
fn idle_prompt_notification_is_ignored_but_needs_input_blocks() {}

#[test]
fn fresh_hook_state_is_not_overridden_by_osc() {
    // hook working；OSC 7501 blocked/permission 在 1 秒后到 → 状态仍 working（msg 可更新）；
    // 121 秒后再来一条 OSC 7501 blocked → 接管，source = Osc7501
}

#[test]
fn esc_interrupt_falls_back_to_osc_after_grace() {
    // hook working；OSC 7501 idle 到达 → 状态仍 working；tick(at(+2s)) 不变；tick(at(+3.1s)) → idle，source Osc7501；
    // next_deadline 在 OSC 到达后为 +3s
}

#[test]
fn osc_only_agent_follows_osc() {}

#[test]
fn codex_notify_and_osc9_fallback() {
    // codex notify agent-turn-complete → done；全新的 AgentState 收到 Osc9("done") → done（Osc9 来源）；
    // 收到过 OSC 7501 之后再来 Osc9 → 不变
}

#[test]
fn exit_clears_transient_state() {
    // working（hook）→ Exited → idle；done → Exited → 仍 done
}

#[test]
fn malformed_payload_is_ignored() {
    // payload "not json"、"{}" 缺字段、10 MB 的字符串、未知事件名 → apply 返回 false，状态不变
}

#[test]
fn unseen_moves_seen_turn_back_one() {}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berthd --lib agent`
Expected: 编译失败。

- [ ] **Step 3: 实现**。payload 大于 64 KiB 直接当畸形处理。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berthd --lib`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd
git commit -m "feat(berthd): agent 状态仲裁（hook / OSC 7501 / OSC 9）"
```

---

### Task 4: daemon 接线：对端 pid 归属、hook、OSC 7501、MarkSeen

**Files:**
- Create: `crates/berthd/src/procs.rs`（`parent_pid`）；Modify: `crates/berthd/src/server.rs`（连接时取对端 pid）、`crates/berthd/src/daemon.rs`（`AgentState` 进 `PaneRt`、命令处理、OSC 事件、退出、定时、补丁节流）、`crates/berthd/src/state.rs`（`PaneRec` 带 `status`，不进 `Persist`）、`crates/berthd/Cargo.toml`（Windows 的 `Win32_System_Diagnostics_ToolHelp`）
- Test: `crates/berthd/src/procs.rs` 内测试；`crates/berthd/tests/status.rs`（新建，进程内 daemon）

**Interfaces:**
- Consumes：Task 1–3。
- Produces：
  - `berthd::procs::parent_pid(pid: u32) -> Option<u32>`（macOS `proc_pidinfo(PROC_PIDTBSDINFO)`；Linux `/proc/<pid>/stat`；Windows Toolhelp 快照）
  - `berthd::procs::owner_pane<'a>(pid: u32, roots: &'a HashMap<u32, String>, parent: impl Fn(u32) -> Option<u32>) -> Option<&'a String>`：沿父进程链最多走 64 层，碰到某个 pane 的根进程 pid 即返回该 pane
  - `ToDaemon::Connect` 带 `peer_pid: Option<u32>`（`peer_creds().pid()`）
  - `Command::Hook`：按对端 pid 找 pane；找不到回 `Ack`（不改状态）；找到则 `AgentState::apply`，回 `Ack { output: hook_output(...) }`
  - `Command::MarkSeen`：`find` pane 后 `mark_seen`
  - pane 的输出里 `TermEvent::Status` → `apply(Osc7501(term.status()))`；`TermEvent::Osc9(s)` → `apply(Osc9(&s))`；pane 退出 → `drop_transient_status` + `apply(Exited)`
  - `AgentState::next_deadline` 用现有的 `ToDaemon::Tick` 机制排定时（Ruling 可新增 `ToDaemon::AgentTick`）
  - 补丁：状态 / 来源 / turn / seen_turn 变化立即 `update`；只有 `msg` / `progress` 变化时最多每秒一次

- [ ] **Step 1: 写失败的测试**

`procs.rs`：

```rust
#[test]
fn parent_of_self_is_our_parent() {
    assert_eq!(parent_pid(std::process::id()), Some(std::os::unix::process::parent_id())); // Unix；Windows 用 Toolhelp 自查
}

#[test]
fn owner_pane_walks_up_the_chain() {
    // 假父进程表 30→20→10→1；roots {10: "p1"} → owner_pane(30) == Some("p1")；owner_pane(5) == None；环（30→30）不死循环
}
```

`tests/status.rs`（帮手同 `tests/screen.rs`；`b64` 小函数）：

```rust
#[test]
fn osc7501_from_the_pane_sets_status() {
    // pane 打印 ESC]7501;state=blocked:kind=permission:msg=<b64("x")>ESC\ 后睡眠
    // 客户端 wait 到该 pane 的 status.state == Blocked、source == Osc7501、turn == 0（没经过 working）
}

#[test]
fn probe_reply_reaches_the_pane() {
    // pane：printf 'ESC]7501;?ESC\\'; 读回应答（stty raw / dd 读若干字节）并 echo 成十六进制；capture 里看到 "7501;?:states="
}

#[test]
fn hook_from_outside_any_pane_is_ignored() {
    // 测试进程自己发 Command::Hook{agent:"claude", event:"UserPromptSubmit"} → Ack，所有 pane 的 status 不变
}

#[test]
fn mark_seen_updates_seen_turn() {
    // pane 依次打印 7501 working、done → turn 1；MarkSeen → seen_turn 1；MarkSeen{unseen} → 0
}

#[test]
fn pane_exit_clears_working_status() {
    // pane 打印 7501 working 后退出 → status.state 回到 Idle（或 None），不是 Working
}

#[test]
fn msg_updates_are_throttled() {
    // pane 每 50 ms 打印一条 working + 不同 progress，持续 1 秒；期间客户端收到的、只改了 status 的补丁 ≤ 3 条
}
```

（hook 归属到 pane 的正路径要从 pane 的进程树里调用 `berth hook`，在计划 2 的 berth-cli 测试里做；这里用 `owner_pane` 的单元测试覆盖逻辑。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty && cargo test -p berthd --lib procs && cargo test -p berthd --test status`
Expected: 编译失败。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berthd && cargo test -p berth-cli`
Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd Cargo.lock
git commit -m "feat(berthd): pane 的 agent 状态：hook 归属、OSC 7501、已读"
```

---

### Task 5: 文档与三平台 CI

- [ ] **Step 1: 文档**：docs/02 第 2.3 节写明 Berth 的 OSC 7501 实现（记录表、探测应答字节、生命周期）；docs/15 第 1 节写明仲裁的实际常量（2 分钟、3 秒）与 Codex 的 OSC 9 兜底。

- [ ] **Step 2: 本地全量检查并跑 CI**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo clippy --workspace --exclude berthd --exclude berth-cli --exclude berth-app --all-targets --target x86_64-pc-windows-msvc -- -D warnings && cargo test --workspace`，然后 `git push && gh workflow run ci --ref main -R jay-jasper/berth`
Expected: 全部通过；四个作业全绿。

- [ ] **Step 3: 提交**

```bash
git add docs/02-protocols.md docs/15-agent-signals.md
git commit -m "docs: S2a 的 OSC 7501 实现与状态仲裁"
```

---

## 计划 1 完成标准

- OSC 7501 解析、探测应答、OSC 9 通过单元测试；daemon 按 OSC 7501 / hook 更新 `PaneStatus`，经 `StatePatch` 同步；不属于任何 pane 的 hook 被忽略；三平台 CI 全绿。
