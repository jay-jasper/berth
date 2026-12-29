# 终端区补齐交互与重画 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 命令块照 AgentTerm 重画（淡竖线、块间不画线、悬停提亮），块上加能点的 ↻ ⋯，新增回到底部按钮和 agent 批准条。

**Architecture:**
- 块的画法和块上的记号都在 berth-render 的 `batch.rs` 里画，点击由 berth-app 按格子判断。
- 回到底部按钮、批准条由界面层（nsh）画，状态由应用层推过去。

**Tech Stack:** Rust、nsh 76eabc8、berth-render。

**Spec:** `docs/superpowers/specs/2026-12-29-terminal-area-design.md`。另外加上用户的反馈「终端的 ui 设计现在太丑」：块的画法照 AgentTerm 改。

## Global Constraints

- 不用 osascript 抢焦点；真窗口里的交互请用户亲手做。
- 低对比、无缝；尊重 `motion_on()`；新文案要有英文。
- 每轮全量检查之后，清理 `target/debug/build`、`incremental` 里的旧产物（memory: clean-old-rust-builds）。
- 每次提交前跑隐私检查；全量检查用 `full.sh`。

## Review Focus

1. 点在 ↻ / ⋯ 以外的地方，照常选字、点链接（Task 2 测 `click_outside_actions_is_ignored`）。
2. 右边提示符占着那几格时，不画记号、点击也不触发（Task 2 测 `no_actions_when_prompt_occupies`）。
3. 批准条只在「等你」时出现，每点一次只写一个按键（Task 4）。
4. 窄窗口（列数少于记号长度）不越界、不崩（Task 2）。
5. 回到底部按钮只在翻上去时出现（Task 3）。

---

### Task 1: 命令块重画

**Files:**
- Modify: `crates/berth-render/src/batch.rs`（块的画法那一段，~L496–520）

**Interfaces:**
- 「左边条」画法不画块间横线（「只有线」照旧画）。
- 竖线：x = 0，宽 `2 * thick`，上下各缩进 `3 * thick`，两头圆角（`KIND_ROUNDED`，半径 1 个 thick）。
- 竖线颜色：失败用 `ansi[9]`；运行中用 `cursor`；完成的用 `toward(bg, fg, 0.08)`，悬停时 0.22。
- 悬停的块（「左边条」画法、不是当前块）：整块垫 `toward(bg, fg, 0.025)` 的底，放在各格背景下面。

- [ ] **Step 1: 写失败的测试**（batch.rs 的 tests，照现有块测试的写法构造 grid 和 decor）

```rust
#[test]
fn edge_has_no_rule_between_blocks() {
    // 两个相邻的「左边条」块：第二块的 top 那一行不应该有整宽的细线。
    let quads = edge_quads(two_edge_blocks());
    assert!(!quads.iter().any(|q| q.rect[2] >= full_width() - 1.0 && q.rect[3] <= 2.0));
}

#[test]
fn finished_edge_bar_is_faint() {
    let c = edge_bar_color(&theme(), false, false, false);
    assert_eq!(c, toward(theme().bg, theme().fg, 0.08));
}
```

需要抽一个纯函数 `fn edge_bar_color(theme: &Theme, failed: bool, running: bool, hovered: bool) -> [f32; 4]`（颜色类型照 batch.rs 现有的）。`edge_quads` / `two_edge_blocks` / `full_width` 是测试辅助，照现有块测试的构造写。

- [ ] **Step 2:** `cargo test -q -p berth-render edge_`。Expected：FAIL。
- [ ] **Step 3:** 实现。
- [ ] **Step 4:** `cargo test -q -p berth-render`。Expected：全过（金样测试画的是固定网格，没有块，不受影响）。
- [ ] **Step 5:** 提交 `feat: 命令块照 AgentTerm 重画（淡竖线、块间不画线、悬停提亮）`。

### Task 2: 块上的 ↻ ⋯

**Files:**
- Modify: `crates/berth-render/src/batch.rs`
  - `BlockDecor` 加 `actions: bool`；
  - 为真时，标签末尾接上「 ↻ ⋯」；
  - 新增 `pub fn block_actions_cols(cols: u16, label_len: u16) -> Option<(u16, u16)>`：标签（含记号）从 `cols - len - 1` 起画，返回 ↻ 和 ⋯ 的列号；放不下返回 None。
- Modify: `crates/berth-app/src/app.rs`
  - `block_decor` 设 `actions = b.hovered || b.current`；
  - 画布左键按下时：在悬停块的 top 行，用同一个函数算出列号，点中 ↻ 就执行 `CommandKey::Rerun`，点中 ⋯ 就弹 `block_menu`，并吞掉这次点击；
  - 新增纯函数 `fn block_click(cols: u16, label_len: u16, x: u16) -> Option<BlockClick>`，其中 `enum BlockClick { Rerun, Menu }`。

- [ ] **Step 1: 写失败的测试**

```rust
// batch.rs
#[test]
fn actions_cols_sit_at_the_right_edge() {
    // 标签 "3.2s ↻ ⋯" 共 8 个字，80 列：从 71 列起，↻ 在 76，⋯ 在 78。
    assert_eq!(block_actions_cols(80, 8), Some((76, 78)));
    assert_eq!(block_actions_cols(6, 8), None);
}

// app.rs
#[test]
fn click_outside_actions_is_ignored() {
    assert_eq!(super::block_click(80, 8, 76), Some(super::BlockClick::Rerun));
    assert_eq!(super::block_click(80, 8, 78), Some(super::BlockClick::Menu));
    assert_eq!(super::block_click(80, 8, 40), None);
}
```

`no_actions_when_prompt_occupies`：沿用 batch.rs 里「那几格空着才画」的判断。点击这边，在应用层读 grid 那几格是不是空的，不空就不触发。测试构造一个右边有字的网格，断言 `block_click_on_grid` 返回 None。

- [ ] **Step 2:** `cargo test -q -p berth-render actions_cols && cargo test -q -p berth-app click_outside`。Expected：FAIL。
- [ ] **Step 3:** 实现。
- [ ] **Step 4:** `cargo test -q -p berth-render && cargo test -q -p berth-app`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 命令块上能点的重跑与更多`。

### Task 3: 回到底部按钮

**Files:**
- Modify: `crates/berth-ui-model/src/model.rs`：`pub fn scrolled_up(&self, w: WindowId) -> bool`（看现有的滚动位置字段，不在底部就为真）。
- Modify: `crates/berth-shell/src/nsh/mod.rs`
  - `pub fn set_scrolled(view: u64, up: bool)`（静态表加 `wake_engine`，照 `set_landing`）；
  - 画分屏叶子的地方（`tree()`，叶子是 `term_bg` 那个 view），在右下角叠一个 26pt 的圆形按钮：`hover` 底、0.5pt 细线、`↓`，位置 right 16、bottom 8；`scrolled` 为假时透明度 0、不接点击，150ms 淡入淡出。
  - 点了发 `SidebarAction::ScrollBottom(view)`。
- Modify: `crates/berth-app/src/app.rs`：每次画完一帧（或 `update_sidebar`），推送各栏的 `scrolled_up`；收到 `ScrollBottom` 时发 `Event::Scroll { window: view, by: ScrollBy::Bottom }`（照现有的写法）。

- [ ] **Step 1: 写失败的测试**（ui-model tests/scroll.rs，用现有的 Rig）

```rust
#[test]
fn scrolled_up_after_scrolling() {
    let mut r = Rig::new(40, 4, 1 << 20);
    r.write(&numbered(0..20));
    assert!(!r.model.scrolled_up(W));
    r.scroll(ScrollBy::Top);
    assert!(r.model.scrolled_up(W));
    r.scroll(ScrollBy::Bottom);
    assert!(!r.model.scrolled_up(W));
}
```

- [ ] **Step 2:** `cargo test -q -p berth-ui-model --test scroll scrolled_up`。Expected：FAIL。
- [ ] **Step 3:** 实现。
- [ ] **Step 4:** `cargo test -q -p berth-ui-model && cargo test -q -p berth-shell --lib && cargo build -q -p berth-app`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 翻上去时右下角出回到底部按钮`。

### Task 4: agent 批准条

**Files:**
- Create: `crates/berth-app/src/approval.rs`
  - `pub fn approval(agent: &str, waiting: bool) -> Option<String>`：是 agent（名字不空）而且在等，返回条上的文字「{agent} 等你确认」；
  - `pub fn key_bytes(key: ApprovalKey) -> &'static [u8]`：`enum ApprovalKey { Up, Down, Enter }` 分别对应 `\x1b[A`、`\x1b[B`、`\r`。
- Modify: `crates/berth-shell/src/nsh/mod.rs`
  - `pub fn set_approval(w: WindowHandle, a: Option<(String, String)>)`，参数是（pane, 文字）；
  - 在内容区底部、输入框上面画一条 30 高的条：呼吸的状态点、文字，右边三个按钮（`dialog::button` 的次要样式，↑、↓、「↩ 允许」）；
  - 按钮发 `SidebarAction::SendKeys(pane, String)`，String 是 "up" / "down" / "enter"。
- Modify: `crates/berth-app/src/app.rs`：`update_sidebar` 里按当前 pane 的 agent 和「等你」状态（就是侧栏用的那个）推 `set_approval`；收到 `SendKeys` 时把 `key_bytes` 写进那个 pane（照粘贴的写入路径）。

- [ ] **Step 1: 写失败的测试**（approval.rs）

```rust
#[test]
fn only_waiting_agents_get_a_bar() {
    assert_eq!(approval("claude", true).as_deref(), Some("claude 等你确认"));
    assert_eq!(approval("claude", false), None);
    assert_eq!(approval("", true), None);
}

#[test]
fn keys_are_single_presses() {
    assert_eq!(key_bytes(ApprovalKey::Up), b"\x1b[A");
    assert_eq!(key_bytes(ApprovalKey::Down), b"\x1b[B");
    assert_eq!(key_bytes(ApprovalKey::Enter), b"\r");
}
```

- [ ] **Step 2:** `cargo test -q -p berth-app approval`。Expected：FAIL。
- [ ] **Step 3:** 实现；`en.toml` 补「{agent} 等你确认」「允许」。
- [ ] **Step 4:** `cargo test -q -p berth-app && cargo test -q -p berth-i18n --test complete`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: agent 等你确认时的批准条（↑ ↓ ↩）`。

### Task 5: 验收

- [ ] **Step 1:** 跑 `full.sh`，推到 main，触发 CI，要全绿；然后清理旧的编译产物。
- [ ] **Step 2:** 派 opus 审查整个分支；严重和重要的修掉，次要的记进台账。
- [ ] **Step 3:** 重启测试实例：在测试实例的 pane 里用 `berth` CLI 跑一条失败的命令和几条成功的命令，截图看块的画法和 ↻ ⋯。回到底部、批准条请用户亲手试。
- [ ] **Step 4:** 对照 mock6 第三部分，差别修掉，再推一次。
