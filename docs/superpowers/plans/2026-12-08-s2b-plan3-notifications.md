# S2b 计划 3：系统通知 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** daemon 按规则决定「该通知」并经状态补丁告诉窗口；窗口在应用不在前台、或该 pane 不在任何窗口显示时弹 macOS 系统通知；点通知把窗口提到前面并选中该 pane；条目被看过或 pane 回到 working 时撤掉通知；`scripts/bundle-macos.sh` 打出能弹通知的 `Berth.app`。

**Architecture:** 规则在 `berthd::inbox`（由新条目得出通知）；daemon 把它作为不进快照的 `StateOp::Notify` 发出；`berth-ui-model` 决定弹不弹、何时撤；`berth-shell` 用 nsh 自带的通知接口（`show_notification` / `close_notification` / `next_notification_press`，nsh 在没有 bundle id 时自己返回 unavailable）；画布宿主加「提到前面」。

**Tech Stack:** Rust；nsh-core notifications；objc2-app-kit（提窗）；sh + `plutil` + `codesign`。

**Spec:** `docs/superpowers/specs/2026-12-08-s2-agent-attention-design.md`（§5.7、§6 验收 4、§7）。

## Global Constraints

- 「管线（daemon）：归一化 → 去重 → 不可信处理 → 规则（blocked、Feed、error：通知；done：应用在后台时通知；普通通知：只进收件箱）」——去重、清洗、限速已由收件箱完成（计划 1）；本计划只加规则。
- 「daemon 只决定『该通知』，经 `StatePatch`（新 `StateOp::Notify`，不落盘）交给窗口；窗口在应用不在前台、或该 pane 不是任何窗口当前显示的 pane 时弹系统通知」。done 只在应用不在前台时弹。
- 「macOS 用 … nsh 提供的通知接口」；「直接运行裸二进制时不弹系统通知（只进收件箱）」——nsh 在没有 bundle id 时权限为 unavailable、什么都不显示。
- 「点通知把对应窗口提到前面并选中该 pane」；「Windows / Linux：S2b 先不弹（记录）」。
- 「收件箱条目与系统通知在该 pane 回到 working 时撤掉」——条目变成已读（回到 working、被看过、被点开）或被移除时撤掉它的通知。
- 「来自终端输出的通知标题前加『终端输出：』」；「结构化事件的原始 JSON 从不显示」。
- `Berth.app`：`CFBundleIdentifier` = `dev.berth.app`，可执行文件 `Berth`（berth-app），同目录放 `berthd`、`berth`、`berth-pty`；ad-hoc 签名（`codesign --force --deep -s -`）。
- 回放保护：`Notify` 进了补丁环形缓冲，重连追平时会重放；窗口忽略产生时间早于 60 秒的。
- 只加不改协议字段与 tag；新消息进黄金样例并更新基准。

## Review Focus

1. 重连时补丁回放：旧通知不再弹（Task 2 `stale_notices_are_dropped` 在窗口层；Task 2 模型测试 `replayed_notice_for_read_item_is_dropped`）。
2. 用户正看着那个 pane（应用在前台且某窗口显示它）：不弹（Task 2 `no_notice_for_visible_pane`）。
3. 同一条目被看过 / pane 回到 working：已弹出的通知撤掉（Task 2 `read_item_withdraws_notice`）。
4. 点了一个 pane 已关闭的通知：不崩溃、不改选择（Task 2 `press_for_missing_pane_is_ignored`）。
5. 裸二进制运行：不弹、不报错（nsh unavailable；Task 3 冒烟仍 `smoke ok`）。

---

### Task 1: 协议与 daemon 规则

**Files:**
- Modify: `crates/term-proto/src/msg.rs`、`crates/term-proto/src/samples.rs`、`crates/term-proto/schema/baseline.txt`
- Modify: `crates/berthd/src/inbox.rs`（`notice_for`）、`crates/berthd/src/state.rs`（`State::notify`）、`crates/berthd/src/daemon.rs`
- Test: `crates/berthd/src/inbox.rs` tests、`crates/berthd/tests/state.rs`、`crates/berth-cli/tests/notify.rs`（新）

**Interfaces:**
- Produces:
  - `message NotifyEvent { uint64 item_id = 1; string pane = 2; string title = 3; string body = 4; bool background_only = 5; uint64 unix_ms = 6; }`；`state_op::Op::Notify(NotifyEvent)` tag 7（`apply_patch` 忽略它）。
  - `pub fn notice_for(item: &AttentionItem) -> Option<NotifyEvent>`（inbox.rs）：`Blocked` / `Error` / `FeedRequest` → `background_only = false`；`TurnDone` → `true`；`Notification` → None。标题：终端来源加「终端输出：」；空标题用「Berth」。
  - `State::notify(&mut self, ev: NotifyEvent) -> Change`：单独一个补丁，不进快照（`Persist::None`）。
  - daemon `inbox_push`：新条目（`Change::Upsert` 且是这次新建的）有 `notice_for` 就再 commit 一个 `Notify` 补丁。

- [ ] **Step 1: 写失败的测试**
  - inbox.rs `notice_rules`：Blocked / Error → Some(false)；TurnDone → Some(true)；Notification → None；终端来源的 Blocked 标题以「终端输出：」开头。
  - state.rs `notify_is_a_patch_but_not_in_snapshot`：`notify(ev)` 返回补丁（op 为 `Notify`）、epoch + 1；`snapshot()` 不含它；`catch_up` 回放时包含它。
  - `tests/notify.rs`（Unix）：`turn_done_sends_background_notice`——以 `ClientKind::App` 连接并 `split()`，pane 里 `berth hook UserPromptSubmit` 再 `berth hook Stop`（`--agent claude`），10 秒内收到一个含 `Notify` op 的 `StatePatch`，`pane` 为该 pane、`background_only == true`；`plain_notification_sends_no_notice`——`berth notify --pane <id> x` 之后 2 秒内没有 `Notify` op（但有 `UpsertAttention`）。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berthd --lib inbox && cargo test -p berthd --test state && cargo test -p berth-cli --test notify`
- [ ] **Step 3: 实现**（含 samples `StatePatch.notify` 与 `BERTH_UPDATE_SCHEMA=1` 更新基准；ui-model 先忽略新 op）
- [ ] **Step 4: 运行通过**：同上；`cargo test -p term-proto`。
- [ ] **Step 5: 提交** `feat: daemon 通知规则与 StateOp::Notify`

### Task 2: 模型——弹不弹、何时撤、点了去哪

**Files:**
- Modify: `crates/berth-ui-model/src/model.rs`
- Test: `crates/berth-ui-model/tests/notice.rs`（新）

**Interfaces:**
- Produces:
  - `Effect::Notice { id: String, title: String, body: String, unix_ms: u64 }`（`id` = `"item-<item_id>"`）、`Effect::Unnotice(String)`、`Effect::RaiseWindow(WindowId)`。
  - 收到 `Notify` op：对应条目已读或不存在 → 忽略；`background_only` 且有焦点窗口 → 忽略；该 pane 是有焦点窗口选中的 pane → 忽略（`focused` 为 None 时一律弹）；否则发 `Notice`，记入「已弹」。
  - 已弹的条目变为已读或被移除 → `Unnotice`。
  - `Event::NoticePressed(String)`：解析 `item-<id>`；条目的 pane 还在 → 在 `focused` 窗口（没有则最小的窗口 id）选中它（含 MarkSeen 规则）并发 `RaiseWindow(w)`；条目未读 → `MarkRead`。pane 不在 → 只 `MarkRead`。
- `stale` 判定不在模型（模型没有时钟）：`Notice.unix_ms` 交给窗口层比较。

- [ ] **Step 1: 写失败的测试**：`background_notice_only_when_unfocused`；`no_notice_for_visible_pane`（焦点窗口选中该 pane → 无；选中别的 → 有）；`read_item_withdraws_notice`（弹出后条目 upsert 为已读 → `Unnotice("item-N")`；移除同样）；`replayed_notice_for_read_item_is_dropped`；`press_selects_pane_and_raises`；`press_for_missing_pane_is_ignored`（只发 `MarkRead`，选择不变，无 `RaiseWindow`）。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berth-ui-model --test notice`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：`cargo test -p berth-ui-model`
- [ ] **Step 5: 提交** `feat(ui-model): 系统通知的弹出、撤回与点击`

### Task 3: 窗口接上 nsh 通知与提窗

**Files:**
- Modify: `crates/berth-shell/src/nsh/mod.rs`（通知队列、按下回调；只在 macOS 调 nsh）
- Modify: `crates/berth-shell/src/host.rs`（`CanvasHost::raise(&mut self)`，默认空实现）
- Modify: `crates/berth-host-macos/src/view.rs`（`raise`：`NSApplication.activate` + 窗口 `makeKeyAndOrderFront`）
- Modify: `crates/berth-app/src/app.rs`（处理三个新 Effect、注册按下回调、丢弃 60 秒前的 `Notice`）
- Test: `crates/berth-app/src/app.rs` 或新 `notice.rs` 的纯函数测试

**Interfaces:**
- Produces（berth-shell `nsh`）：`pub fn show_notice(id: String, title: String, body: String)`、`pub fn close_notice(id: String)`、`pub fn set_notice_handler(h: Box<dyn Fn(String) + Send + Sync>)`。任意线程调用：放进队列并唤醒 engine；engine 任务里第一次显示前调一次 `request_notification_permission()`，再 `show_notification(Notification::new(id, title, body))` / `close_notification(id)`；另起任务循环 `next_notification_press().await` → handler。非 macOS 时 `show_notice` / `close_notice` 什么都不做。
- berth-app：`pub fn fresh(unix_ms: u64, now_ms: u64) -> bool`（`now_ms.saturating_sub(unix_ms) <= 60_000`）。

- [ ] **Step 1: 写失败的测试**：`stale_notices_are_dropped`（`fresh(0, 60_001)` 为假；`fresh(1_000, 60_000)` 为真；时钟回拨 `fresh(70_000, 60_000)` 为真）。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berth-app --lib notice`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过并冒烟**：`cargo test -p berth-app -p berth-shell && cargo clippy --workspace --all-targets -- -D warnings`；`cargo run -p berth-app -- --smoke` 输出 `smoke ok`（裸二进制：nsh unavailable，不弹不报错）。
- [ ] **Step 5: 提交** `feat(app): macOS 系统通知、点击回到 pane`

### Task 4: `Berth.app` 打包脚本与文档

**Files:**
- Create: `scripts/bundle-macos.sh`
- Modify: `docs/16-attention.md` 第 4 节（S2b 实际做法）、`docs/spike-report.md`「S2 验收（待做）」（加：用 `scripts/bundle-macos.sh` 打包后运行，应用在后台时一轮完成收到通知，点通知回到那个 pane；回到 working 时通知消失）、`README` 或 `docs/` 中运行说明（若有「如何运行」一节则加一行）

**Interfaces:**
- `scripts/bundle-macos.sh [--release] [OUT_DIR]`：`cargo build -p berth-app -p berthd -p berth-cli -p berth-pty`（`--release` 时加 `--release`）；生成 `OUT_DIR/Berth.app`（默认 `target/Berth.app`）：`Contents/Info.plist`（`CFBundleIdentifier` `dev.berth.app`、`CFBundleName` `Berth`、`CFBundleExecutable` `Berth`、`CFBundlePackageType` `APPL`、`CFBundleShortVersionString` 取 `Cargo.toml` 的 workspace 版本或 `0.0.0`、`LSMinimumSystemVersion` `13.0`、`NSHighResolutionCapable` true）、`Contents/MacOS/{Berth,berthd,berth,berth-pty}`；`codesign --force --deep -s -`；最后打印 app 路径。`set -euo pipefail`；非 macOS 退出码 1 并说明。

- [ ] **Step 1: 写脚本**
- [ ] **Step 2: 验证**：`scripts/bundle-macos.sh /tmp/<scratch>` → `plutil -lint …/Info.plist` OK；`codesign -v …/Berth.app` 退出 0；`/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier'` 为 `dev.berth.app`；`ls Contents/MacOS` 四个文件。
- [ ] **Step 3: 写文档**
- [ ] **Step 4: 全量检查**：`cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 全部通过。
- [ ] **Step 5: 提交并推送** `feat: Berth.app 打包脚本；docs: S2b 系统通知`；尝试 CI（账单问题未解决时记入 ledger）。
