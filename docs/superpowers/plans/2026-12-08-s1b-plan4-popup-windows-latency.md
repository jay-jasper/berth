# S1b 计划 4：弹层、多窗口与按键延迟实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 收掉 S1b 剩下的目标：新建 pane 用 nsh 弹层（同时验证弹层盖在终端画布上方）；Cmd+N 开第二个窗口并挂终端；macOS 按键到帧提交 p99 ≤ 8 ms（经 daemon）。最后做 S1b 的手动验收并写进 spike-report。

**Architecture:** 延迟：macOS 的 `post_ui` 从 `dispatch_async` 到主队列换成主 run loop 上的高优先级 `CFRunLoopSource`（队列 + signal + `CFRunLoopWakeUp`），所有经 `post_ui` 回 UI 线程的工作（屏幕帧、重画）都走它。多窗口：`berth-shell` 的布局、侧栏改成按窗口保存，根组件为每个打开的窗口声明一个 nsh `window()`；`berth-app` 的 `App` 管多个窗口，每个窗口一个画布（slot = 窗口 id）；`AppModel` 本来就支持多窗口。弹层：nsh-base 的 `Popover`（内容放在 nsh 的 overlay 里，可以盖到画布区域），里面一个命令输入框与「新建」「取消」。

**Tech Stack:** Rust 2024；nsh（`window()`、`Popover`、文本输入组件）；objc2 / core-foundation（macOS run loop）。

**Spec:** [docs/superpowers/specs/2026-12-08-s1b-client-skeleton-design.md](../specs/2026-12-08-s1b-client-skeleton-design.md) 第 2 节目标 3、6、7、8，第 5.5、5.6 节，第 6 节手动验收。

S1b 共 4 个计划：1 屏幕推送 → 2 界面模型与镜像 → 3 窗口接入 daemon 与侧栏（均已完成）→ **4 弹层、多窗口与按键延迟（本计划）**。

## Global Constraints

- 延迟口径与 spike-report 第 8 项相同：release 构建、经 daemon、pane 里跑 `cat`、≥150 个样本，按键 → 帧提交；分段：按键 → UI 线程收到屏幕帧、收到 → 取到画布、取到 → 提交。目标 p99 ≤ 8 ms；达不到不阻塞 S1b，记录分段数据与差距（负责人决定前按此处理）。
- `post_ui` 的语义不变：任意线程可调用、总是推迟到事件循环的下一轮（不在调用处当场执行）、按调用顺序执行。只改 macOS；Windows / Linux 保持现状。
- 多窗口：Cmd+N（Ctrl+Shift+N）开新窗口（侧栏 + 画布，独立选择 pane，打开时选第一个 pane）；关掉一个窗口只结束它自己的订阅；关掉最后一个窗口退出应用（daemon 与 pane 继续运行）。窗口 id 从 1 起递增，画布 slot 号等于窗口 id。
- 新建弹层：侧栏「+ 新建」与 Cmd+T 打开；输入框默认填用户的登录 shell，回车或「新建」确定，Escape 或「取消」关闭；确定后按空白切分成 argv（不做 shell 引号解析，Ruling 记入）发 `NewPane`，新 pane 在这个窗口选中。弹层的宽度至少 360 pt、锚在侧栏右侧，保证它盖到画布区域（验证层级）。
- Windows 上弹层被子 HWND 挡住是已知限制（docs/06），只记录，不修。

## Review Focus

1. **弹层开着时按键**：输入进弹层的输入框，不进终端。→ Task 3 手动验收第 3 项（nsh 的焦点管理；自动化测不到，记 Ruling）。
2. **关掉显示同一个 pane 的两个窗口之一**：另一个窗口照常显示、尺寸改由它决定。→ Task 2 `closing_a_window_hands_size_to_the_remaining_viewer`（顺带修计划 2 推迟的小问题：关掉有焦点的窗口后剩下的窗口不发尺寸）。
3. **很快地连续 `post_ui`**（刷屏时每帧都 post）：不丢、不乱序、不饿死输入事件。→ Task 1 `posted_closures_run_in_order`。
4. **空输入或全是空白的命令**：不发 `NewPane`，弹层保持打开。→ Task 3 `blank_command_is_ignored`。
5. **新窗口打开时画布尺寸还是 0**：不发 0×0 的 `PaneResize` / `NewPane`。→ Task 2 `zero_canvas_size_is_never_sent`（顺带修计划 2 推迟的 0×0 小问题）。

---

### Task 1: macOS `post_ui` 走高优先级的 run loop source

**Files:**
- Modify: `crates/berth-shell/src/nsh/macos.rs`、`crates/berth-shell/Cargo.toml`（如需 `objc2-core-foundation` 的 run loop 特性）
- Test: `crates/berth-shell/src/nsh/macos.rs` 内 `#[cfg(test)]`（在测试线程上跑一个 run loop）

**Interfaces:**
- 内部：`static QUEUE: Mutex<VecDeque<Box<dyn FnOnce() + Send>>>`；主 run loop 上加一个 order 为负（先于其他 source）的 `CFRunLoopSource`，其 `perform` 回调取空队列依次执行；`post_ui` 入队后 `CFRunLoopSourceSignal` + `CFRunLoopWakeUp(main)`。source 在 `platform::run` 里、进入事件循环前创建；创建之前调用 `post_ui` 的闭包先进队列，创建时若队列非空立即 signal。
- 为了能测：把「队列 + source」做成 `struct UiQueue` 绑定到给定的 run loop，`post_ui` 用绑定到主 run loop 的那一个。

- [ ] **Step 1: 写失败的测试**：

```rust
#[test]
fn posted_closures_run_in_order() {
    // 在测试线程上：UiQueue::new(当前 run loop)；从另一个线程连续 post 1000 个闭包，
    // 每个把自己的序号推进一个 Arc<Mutex<Vec<usize>>>，最后一个 CFRunLoopStop；
    // CFRunLoopRun 返回后序列为 0..1000
}

#[test]
fn post_from_the_loop_thread_is_deferred() {
    // 在 run loop 线程上的闭包里 post 另一个闭包：外层返回前它不执行（看一个标志）
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-shell --lib`
Expected: 编译失败（`UiQueue` 不存在）。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过并冒烟**

Run: `cargo test -p berth-shell && cargo run -p berth-app -- --smoke`
Expected: 通过；`berth: smoke ok`。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-shell Cargo.lock
git commit -m "perf(shell): macOS 的 post_ui 走高优先级 run loop source"
```

---

### Task 2: 多窗口

**Files:**
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`open_window` / `close_window` 实现；布局与侧栏按窗口；根组件声明多个 `window()`；窗口被用户关掉时回调）、`crates/berth-shell/src/types.rs`（如需）
- Modify: `crates/berth-app/src/app.rs`（多窗口、Cmd+N）
- Modify: `crates/berth-ui-model/src/model.rs`（两个推迟的小问题）
- Test: `crates/berth-ui-model/tests/model.rs`（追加）

**Interfaces:**
- `berth_shell::nsh`：
  - `ShellHost::open_window(spec) -> WindowHandle` 真正开窗口（返回新的 handle）；`close_window(w)` 关掉它；`apply_layout(w, layout)` 按窗口保存
  - `pub fn set_window_closed_handler(h: Box<dyn Fn(WindowHandle) + Send + Sync>)`：用户关掉窗口时（engine 线程）调用
  - `set_sidebar(w: WindowHandle, rows, footer)`；`SidebarAction` 回调带上窗口：`Box<dyn Fn(WindowHandle, SidebarAction) + Send + Sync>`
- `berth-app`：`WindowId` 与 `WindowHandle.0` 一一对应，画布 slot = 窗口 id；所有窗口共用一个 GPU 与渲染器。
- `berth-ui-model`（小问题）：关窗后对仍显示该 pane 的窗口重新判断尺寸归属并发尺寸；`NewPane` 与 `resize_if_owner` 都不发 0×0（`NewPane` 画布尺寸为 0 时用 80×24）。

- [ ] **Step 1: 写失败的测试**（model.rs 追加）：

```rust
#[test]
fn closing_a_window_hands_size_to_the_remaining_viewer() {
    // 窗口 1（100×30）与窗口 2（120×40，有焦点）都显示 p1；关掉窗口 2 → 发 p1 的 PaneResize(100, 30)
}

#[test]
fn zero_canvas_size_is_never_sent() {
    // WindowOpened { cols: 0, rows: 0 } → 没有 PaneResize；NewPane → NewPane 的尺寸是 80×24
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-ui-model`
Expected: 两个新测试失败。

- [ ] **Step 3: 实现** model 的两处、`berth-shell` 的多窗口、`berth-app` 的多窗口与 Cmd+N。

- [ ] **Step 4: 运行确认通过并冒烟**

Run: `cargo test -p berth-ui-model -p berth-shell -p berth-app && cargo run -p berth-app -- --smoke`
Expected: 通过；`berth: smoke ok`。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-shell crates/berth-app crates/berth-ui-model
git commit -m "feat: 多窗口（Cmd+N），每个窗口独立选择 pane"
```

---

### Task 3: 新建弹层

**Files:**
- Modify: `crates/berth-shell/src/nsh/mod.rs`（侧栏「+ 新建」改成 Popover 的触发器；`pub fn open_new_pane_popover(w: WindowHandle, default_command: String)`；确定时回调 `SidebarAction::NewCommand(String)`）
- Create: `crates/berth-app/src/command.rs`（`pub fn parse_command(input: &str) -> Option<Vec<String>>`）
- Modify: `crates/berth-app/src/app.rs`（Cmd+T 打开弹层；`NewCommand` → `parse_command` → `NewPane`）
- Test: `command.rs` 内单元测试

**Interfaces:**
- `SidebarAction` 新增 `NewCommand(String)`；`New` 保留给「打开弹层」。
- `parse_command`：按 Unicode 空白切分，去掉空项；结果为空返回 None。

- [ ] **Step 1: 写失败的测试**

```rust
#[test]
fn blank_command_is_ignored() {
    assert_eq!(parse_command(""), None);
    assert_eq!(parse_command("   \t "), None);
}

#[test]
fn command_is_split_on_whitespace() {
    assert_eq!(parse_command(" claude  --resume "), Some(vec!["claude".into(), "--resume".into()]));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-app --lib command`
Expected: 编译失败。

- [ ] **Step 3: 实现**弹层与 `parse_command`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-app && cargo run -p berth-app -- --smoke`
Expected: 通过；`berth: smoke ok`。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-shell crates/berth-app
git commit -m "feat: 新建 pane 的弹层（侧栏 + 新建、Cmd+T）"
```

---

### Task 4: 文档、三平台 CI、手动验收

**Files:**
- Modify: `docs/spike-report.md`（新增「S1b 验收」一节：手动验收八项的结果、延迟复测的分段数据、弹层层级与副窗口的结论）、`docs/06-shell-nsh.md`（第 9 节弹层层级、副窗口两项的结论）、`docs/12-roadmap.md`（第 2 节「nsh 弹层盖在视图上方；第二个窗口也能挂终端」的 macOS 结论）

- [ ] **Step 1: 本地全量检查与 CI**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`，然后 `git push && gh workflow run ci --ref main -R jay-jasper/berth`
Expected: 四个作业全绿。

- [ ] **Step 2: 整体审查（opus）并修复**（按 executing-plans 的 Final Review）。

- [ ] **Step 3: 手动验收（负责人，macOS 真机，release 构建）**：规格第 6 节八项。给负责人的步骤里写明：先 `cargo build --release -p berth-pty -p berthd -p berth-cli -p berth-app`；延迟复测用 `berth pane new -- cat` 后在窗口里选中它，敲 ≥150 个字符，读窗口进程打印的 `berth: latency` 行。

- [ ] **Step 4: 写结论并提交**

```bash
git add docs/spike-report.md docs/06-shell-nsh.md docs/12-roadmap.md
git commit -m "docs: S1b 验收结果"
git push
```

---

## 计划 4 完成标准

- 弹层、多窗口可用；延迟复测有数据（达标或写明差距）。
- 三平台 CI 全绿；S1b 手动验收八项有结论，写进 spike-report。
