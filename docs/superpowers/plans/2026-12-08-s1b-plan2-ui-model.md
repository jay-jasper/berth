# S1b 计划 2：界面状态模型与屏幕镜像实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 新建 `berth-ui-model`：一个不碰 IO、不依赖平台的界面模型（连接状态、pane 列表镜像、每个窗口的选中与未读、订阅、尺寸归属、输入、新建 / 关闭、重连），以及把 `ScreenSnapshot` / `ScreenDelta` 还原成 `term_core::RenderGrid` 的屏幕镜像。全部用单元测试覆盖，计划 3 的窗口只做接线。

**Architecture:** 屏幕的编码从 `berthd::screen` 挪到 `term_proto::screen`（编码与镜像是一对，放在协议 crate 里，两端共用；`berthd` 只留节流与背压决策），`term-proto` 因此依赖 `term-core`（零依赖的 crate）。`berth-ui-model` 是一个状态机：`AppModel::handle(Event) -> Vec<Effect>`，事件是「daemon 发来了什么」与「用户做了什么」，效果是「发什么帧、重画什么、何时重连」。

**Tech Stack:** Rust 2024；term-proto、term-core。

**Spec:** [docs/superpowers/specs/2026-12-08-s1b-client-skeleton-design.md](../specs/2026-12-08-s1b-client-skeleton-design.md) 第 4.2、5.1、5.2（尺寸）、5.4 节；计划 1 的 Global Constraints（`seq` 规则、内联样式约定）。

S1b 共 4 个计划：1 屏幕推送（已完成）→ **2 界面模型与镜像（本计划）** → 3 窗口接入 daemon 与侧栏 → 4 弹层、多窗口与按键延迟。

## Global Constraints

- 镜像的接受规则：快照总是接受（整屏替换）；增量只在已有快照且 `seq == 上一帧 + 1`、尺寸与当前一致、没有不认识的操作（`DeltaOp.op == None`）时应用，否则要求重新订阅（拿快照）。
- 样式：`Run.style` 有值用内联样式，否则（`style_id` 为 0 或任何值）按默认样式；`clusters` 为空时每个 char 占 1 格，否则按 `Cluster { bytes, cells }` 切分，`cells == 2` 的簇后面补一个宽字符尾格。行内没写到的格是默认样式的空白。
- 一个应用进程一条连接、多个窗口：同一个 pane 只订阅一次（引用计数），最后一个显示它的窗口离开才退订；屏幕镜像按 pane 保存，多个窗口共用。
- 尺寸（负责人决定 A）：窗口选中 pane、画布尺寸变化、窗口获得焦点时，若这个窗口是有焦点的窗口（或是唯一显示这个 pane 的窗口），发 `PaneResize` 为画布尺寸；新建 pane 按画布尺寸创建。
- 未读：按窗口记「看过的 `out_seq`」；新开的窗口把当时所有 pane 视为已看；`out_seq`（来自 `PaneActivity` 或握手快照，取最大值）超过已看值、且不是本窗口正在显示的 pane 时为未读；选中即清除；正在显示时有新输出直接更新已看值。
- 重连：断开后退避 100 ms 起翻倍、上限 2 s；连上后按新的握手快照重建 pane 列表，对每个窗口当前显示的 pane 重新订阅；选中的 pane 不在了就改选第一个（没有就空）。
- 默认选择：窗口打开时、或 pane 列表从空变为非空时，没有选中的窗口选第一个 pane（按创建时间）。

## Review Focus

1. **daemon 重启成新实例**：所有镜像的 `seq` 都作废，必须等新快照，不能把旧镜像上的增量接到新流上。→ Task 4 `reconnect_resubscribes_and_drops_stale_mirrors`。
2. **pane 在显示中被关掉**（命令行 `berth pane close`）：窗口改选另一个 pane、退订已消失的 pane，不留悬空订阅。→ Task 4 `removed_pane_is_deselected_and_unsubscribed`。
3. **两个窗口显示同一个 pane、只关其中一个**：不能退订（另一个还在看）。→ Task 4 `subscription_is_refcounted_across_windows`。
4. **断开期间的输入**：不发帧（不排队到重连之后才乱打进去），也不崩。→ Task 4 `input_while_disconnected_is_dropped`。
5. **增量里的行号或列超出当前尺寸**（daemon 有 bug 或尺寸竞态）：忽略越界部分，不 panic。→ Task 2 `out_of_range_rows_and_runs_are_clipped`。

---

### Task 1: 编码挪到 `term_proto::screen`；`RenderCell` 公开构造

**Files:**
- Create: `crates/term-proto/src/screen.rs`（从 `crates/berthd/src/screen.rs` 挪来 `encode_row`、`cursor_of`、`Subscription`、`Update`、`next_update` 及其单元测试）；Modify: `crates/term-proto/src/lib.rs`、`crates/term-proto/Cargo.toml`（加 `term-core = { path = "../term-core" }`）
- Modify: `crates/berthd/src/screen.rs`（只留常量、`sync_since_after`、`flush_at`、`FlushAt`、`send_policy`、`SendPolicy` 及其测试；`pub use term_proto::screen::{Subscription, Update, next_update};` 保持 daemon 代码不变）
- Modify: `crates/term-core/src/engine.rs`（`RenderCell::new`）
- Test: `crates/term-core/tests/render_cell.rs`（新建）

**Interfaces:**
- Produces（term-core）：`pub fn RenderCell::new(text: &str, fg: Color, bg: Color, bold: bool, inverse: bool, width: CellWidth) -> RenderCell`：`text` 为空且 `width != WideTail` 时当作 `" "`；超过 31 字节的部分按 char 截掉（与 term-core 内部一致）。`RenderGrid` 的字段已是 `pub`。
- Produces（term-proto）：`term_proto::screen::{encode_row, cursor_of, Subscription, Update, next_update}`，签名与计划 1 相同。

- [ ] **Step 1: 写失败的测试**（`crates/term-core/tests/render_cell.rs`）：

```rust
use term_core::{CellWidth, Color, RenderCell};

#[test]
fn render_cell_new_round_trips_accessors() {
    let c = RenderCell::new("中", Color::Indexed(1), Color::Rgb(1, 2, 3), true, false, CellWidth::WideHead);
    assert_eq!((c.text(), c.fg(), c.bg(), c.bold(), c.inverse(), c.width()),
               ("中", Color::Indexed(1), Color::Rgb(1, 2, 3), true, false, CellWidth::WideHead));
    assert_eq!(RenderCell::new("", Color::Default, Color::Default, false, false, CellWidth::Narrow).text(), " ");
    assert_eq!(RenderCell::new("", Color::Default, Color::Default, false, false, CellWidth::WideTail).text(), "");
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-core --test render_cell`
Expected: 编译失败（`RenderCell::new` 不存在）。

- [ ] **Step 3: 实现** `RenderCell::new`，并把编码挪到 `term_proto::screen`（单元测试一起挪，`berthd` 端用 `pub use` 保持名字）。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p term-core && cargo test -p term-proto && cargo test -p berthd`
Expected: 全部通过；`berthd --lib` 剩节流 / 背压 / 同步的测试，`term-proto --lib` 多出编码测试。

- [ ] **Step 5: 提交**

```bash
git add crates/term-core crates/term-proto crates/berthd Cargo.lock
git commit -m "refactor: 屏幕编码挪到 term_proto::screen；RenderCell 公开构造"
```

---

### Task 2: 屏幕镜像（`berth-ui-model::mirror`）

**Files:**
- Create: `crates/berth-ui-model/Cargo.toml`（依赖 term-proto、term-core）、`crates/berth-ui-model/src/lib.rs`、`crates/berth-ui-model/src/mirror.rs`；Modify: 根 `Cargo.toml` 的 workspace members
- Test: `crates/berth-ui-model/tests/mirror.rs`

**Interfaces:**
- Consumes：Task 1 的 `term_proto::screen::{Subscription, next_update, Update}`（测试里当编码端）、`RenderCell::new`。
- Produces（`berth_ui_model::mirror`）：
  - `pub struct ScreenMirror`；`ScreenMirror::new() -> Self`（没有快照，`grid()` 为 None）
  - `pub enum Applied { Ok, NeedSnapshot }`
  - `pub fn apply_snapshot(&mut self, s: &ScreenSnapshot) -> Applied`、`pub fn apply_delta(&mut self, d: &ScreenDelta) -> Applied`
  - `pub fn grid(&self) -> Option<&term_core::RenderGrid>`；`pub fn reset(&mut self)`（回到没有快照的状态）

- [ ] **Step 1: 写失败的测试**（帮手 `stream(bytes_chunks: &[&[u8]], cols, rows) -> (Terminal, Vec<Update>)`：每喂一块就 `next_update` 一次；`same(a: &RenderGrid, b: &RenderGrid)` 逐格比较 `text/fg/bg/bold/inverse/width` 与光标）：

```rust
#[test]
fn mirror_matches_terminal_after_snapshot_and_deltas() {
    // 颜色、粗体、反色、中文、emoji、组合字符、清屏、光标移动、隐藏光标
    let chunks: [&[u8]; 4] = [b"plain \x1b[31mred\x1b[1mbold\x1b[0m\r\n", "中文 e\u{301} 🙂\r\n".as_bytes(), b"\x1b[7minv\x1b[0m\x1b[2;3H", b"\x1b[2J\x1b[?25lafter-clear"];
    let (term, updates) = stream(&chunks, 20, 4);
    let mut m = ScreenMirror::new();
    for u in &updates { assert_eq!(apply(&mut m, u), Applied::Ok); }
    assert!(same(m.grid().unwrap(), &term.snapshot()));
}

#[test]
fn delta_with_a_gap_or_before_snapshot_needs_snapshot() {
    let (_, updates) = stream(&[b"a", b"b", b"c"], 10, 2); // 快照、增量 1、增量 2
    let mut m = ScreenMirror::new();
    assert_eq!(apply(&mut m, &updates[1]), Applied::NeedSnapshot); // 还没有快照
    assert_eq!(apply(&mut m, &updates[0]), Applied::Ok);
    assert_eq!(apply(&mut m, &updates[2]), Applied::NeedSnapshot); // 跳过了 seq 1
}

#[test]
fn unknown_delta_op_needs_snapshot() {
    // 一个 ops 里带 DeltaOp { op: None } 的增量
}

#[test]
fn size_mismatch_needs_snapshot() {
    // 增量的 size 与镜像当前尺寸不同 → NeedSnapshot
}

#[test]
fn out_of_range_rows_and_runs_are_clipped() {
    // 快照 10×2 之后：y = 5 的行、x = 8 起长 5 格的 run、宽字符落在最后一列 → Applied::Ok，不 panic，
    // 网格尺寸不变，可写的部分写进去
}
```

（`apply(m, u)` 按 `Update` 变体调 `apply_snapshot` / `apply_delta`；省略号处的测试体按注释写。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-ui-model --test mirror`
Expected: 编译失败（crate / 类型不存在）。

- [ ] **Step 3: 实现** `ScreenMirror`（行替换：先把该行清成默认空白，再按 run 写；光标：`visible` 为 false 时 `RenderGrid.cursor = None`）。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-ui-model`
Expected: 5 个测试通过。

- [ ] **Step 5: 提交**

```bash
git add Cargo.toml Cargo.lock crates/berth-ui-model
git commit -m "feat(ui-model): 屏幕镜像"
```

---

### Task 3: `AppModel`：连接、pane 列表、窗口、选中与未读

**Files:**
- Create: `crates/berth-ui-model/src/model.rs`；Modify: `src/lib.rs`
- Test: `crates/berth-ui-model/tests/model.rs`

**Interfaces:**
- Produces（`berth_ui_model::model`）：
  - `pub type WindowId = u64;`
  - `pub enum ConnState { Connecting, Connected, Disconnected }`
  - `pub struct PaneView { pub id: String, pub name: String /* argv[0] 的文件名 */, pub alive: bool, pub exit_code: Option<i32>, pub attached: bool, pub out_seq: u64, pub cols: u16, pub rows: u16 }`
  - `pub enum Event`（本 Task 用到的变体）：`Connected(Snapshot)`、`Disconnected`、`Patch(StatePatch)`、`Activity(PaneActivity)`、`WindowOpened { window: WindowId, cols: u16, rows: u16 }`、`WindowClosed(WindowId)`、`WindowFocused(WindowId)`、`Select { window: WindowId, pane: String }`
  - `pub enum Effect`：`Send(term_proto::frame_msg::Frame)`、`RedrawCanvas(WindowId)`、`RedrawSidebar`、`Reconnect { after: Duration }`
  - `impl AppModel { pub fn new() -> Self; pub fn handle(&mut self, ev: Event) -> Vec<Effect>; pub fn conn(&self) -> ConnState; pub fn panes(&self) -> &[PaneView] /* 按创建时间 */; pub fn selected(&self, w: WindowId) -> Option<&str>; pub fn is_unread(&self, w: WindowId, pane: &str) -> bool; pub fn resume(&self) -> Option<(String, u64)> /* (instance, epoch)，给握手 */ }`

- [ ] **Step 1: 写失败的测试**（帮手 `snap(panes: &[(&str, u64 /*out_seq*/)]) -> Snapshot`、`upsert(id)` / `remove(id)` 生成 `StatePatch`）：

```rust
#[test]
fn snapshot_and_patches_build_the_pane_list() {
    let mut m = AppModel::new();
    m.handle(Event::Connected(snap(&[("p1", 0), ("p2", 0)])));
    assert_eq!(m.conn(), ConnState::Connected);
    assert_eq!(ids(&m), ["p1", "p2"]);
    let fx = m.handle(Event::Patch(remove("p1")));
    assert_eq!(ids(&m), ["p2"]);
    assert!(fx.contains(&Effect::RedrawSidebar));
}

#[test]
fn opening_a_window_selects_the_first_pane() {
    let mut m = connected(&["p1", "p2"]);
    m.handle(Event::WindowOpened { window: 1, cols: 80, rows: 24 });
    assert_eq!(m.selected(1), Some("p1"));
}

#[test]
fn empty_window_selects_the_first_pane_that_appears() {
    let mut m = connected(&[]);
    m.handle(Event::WindowOpened { window: 1, cols: 80, rows: 24 });
    assert_eq!(m.selected(1), None);
    m.handle(Event::Patch(upsert("p9")));
    assert_eq!(m.selected(1), Some("p9"));
}

#[test]
fn activity_on_a_hidden_pane_is_unread_until_selected() {
    let mut m = connected(&["p1", "p2"]);
    m.handle(Event::WindowOpened { window: 1, cols: 80, rows: 24 }); // 显示 p1
    assert!(!m.is_unread(1, "p2"));
    m.handle(Event::Activity(PaneActivity { pane: "p2".into(), out_seq: 3 }));
    assert!(m.is_unread(1, "p2"));
    m.handle(Event::Activity(PaneActivity { pane: "p1".into(), out_seq: 5 }));
    assert!(!m.is_unread(1, "p1")); // 正在显示
    m.handle(Event::Select { window: 1, pane: "p2".into() });
    assert!(!m.is_unread(1, "p2"));
}

#[test]
fn unread_is_per_window_and_survives_reconnect() {
    // 窗口 1 显示 p1，窗口 2 显示 p2；p2 有输出 → 窗口 1 里未读、窗口 2 里不是
    // 断开后重连，新的握手快照里 p1 的 out_seq 更大 → 窗口 2 里 p1 未读
}

#[test]
fn stale_out_seq_from_patch_does_not_lower_it() {
    // Activity 给到 7 之后，一个 out_seq = 0 的 UpsertPane 补丁不会让它回到 0（未读状态不变）
}
```

（`connected(ids)` = `new` + `Connected(snap(...))`；`ids(&m)` 取 `panes()` 的 id。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-ui-model --test model`
Expected: 编译失败。

- [ ] **Step 3: 实现**本 Task 的变体（订阅、尺寸、输入的效果在 Task 4 加；本 Task 的 `handle` 对它们先不产生 `Send`）。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-ui-model`
Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-ui-model
git commit -m "feat(ui-model): 连接、pane 列表、窗口选中与未读"
```

---

### Task 4: 订阅、屏幕路由、尺寸、输入、新建 / 关闭、重连

**Files:**
- Modify: `crates/berth-ui-model/src/model.rs`
- Test: `crates/berth-ui-model/tests/model.rs`（追加）

**Interfaces:**
- Consumes：Task 2 的 `ScreenMirror`；Task 3 的 `AppModel`。
- Produces（新增 `Event` 变体）：`Screen(ScreenFrameIn)`（`pub enum ScreenFrameIn { Snapshot(ScreenSnapshot), Delta(ScreenDelta) }`）、`CanvasResized { window: WindowId, cols: u16, rows: u16 }`、`Key { window: WindowId, key: KeyInput }`、`Text { window: WindowId, text: String }`、`Paste { window: WindowId, text: String }`、`NewPane { window: WindowId, argv: Vec<String>, cwd: String }`、`ClosePane(String)`、`CommandAck { cmd_id: u64, pane: String }`、`ReconnectFailed`
- Produces（`AppModel` 新增）：`pub fn grid(&self, w: WindowId) -> Option<&RenderGrid>`（该窗口显示的 pane 的镜像）
- 行为（按 Global Constraints）：
  - 订阅：某 pane 第一次被某个窗口显示 → `Send(Subscribe { pane })`；最后一个显示它的窗口离开（改选、关窗、pane 消失）→ `Send(Subscribe { pane, unsubscribe: true })`（pane 已消失时不发）并丢掉镜像。
  - 屏幕帧：交给该 pane 的镜像；`Applied::NeedSnapshot` → `Send(Subscribe { pane })`；应用后对每个显示它的窗口 `RedrawCanvas`。
  - 尺寸：见 Global Constraints；只在 `Connected` 时发。
  - 输入：只在 `Connected` 且选中的 pane `alive` 时发 `PaneInput`（`Key` / `Text` / `Paste`）；否则丢弃。
  - 新建：`Send(Command(NewPane { argv, cwd, cols, rows = 该窗口画布尺寸 }))`，记下 `cmd_id → window`；`CommandAck` 时在那个窗口选中新 pane（pane 可能已经通过补丁出现）。
  - 关闭：`Send(Command(ClosePane { pane }))`。
  - 断开：`ConnState::Disconnected`，`Reconnect { after: 100 ms }`；`ReconnectFailed` 退避翻倍到 2 s；所有镜像 `reset`（不再接受增量），画面保留到新快照到来之前由窗口层决定怎么显示（计划 3）。
  - 重连（`Connected` 在断开之后）：按 Global Constraints 重建并重新订阅。

- [ ] **Step 1: 写失败的测试**（帮手 `sent(&fx) -> Vec<Frame>` 取出所有 `Send`；`subs(&fx)` / `unsubs(&fx)` 取订阅、退订的 pane 名；`resizes(&fx) -> Vec<(String, u32, u32)>`）：

```rust
#[test]
fn selecting_subscribes_and_resizes_to_the_canvas() {
    let mut m = connected(&["p1", "p2"]);
    let fx = m.handle(Event::WindowOpened { window: 1, cols: 100, rows: 30 });
    assert_eq!(subs(&fx), ["p1"]);
    assert_eq!(resizes(&fx), [("p1".to_string(), 100, 30)]);
    let fx = m.handle(Event::Select { window: 1, pane: "p2".into() });
    assert_eq!((subs(&fx), unsubs(&fx)), (vec!["p2".to_string()], vec!["p1".to_string()]));
}

#[test]
fn subscription_is_refcounted_across_windows() {
    let mut m = connected(&["p1"]);
    m.handle(Event::WindowOpened { window: 1, cols: 80, rows: 24 });
    let fx = m.handle(Event::WindowOpened { window: 2, cols: 80, rows: 24 });
    assert!(subs(&fx).is_empty()); // 已经订阅过
    let fx = m.handle(Event::WindowClosed(2));
    assert!(unsubs(&fx).is_empty());
    let fx = m.handle(Event::WindowClosed(1));
    assert_eq!(unsubs(&fx), ["p1"]);
}

#[test]
fn only_the_focused_window_resizes() {
    // 两个窗口都显示 p1，尺寸不同；窗口 2 有焦点时窗口 1 的 CanvasResized 不发 PaneResize；
    // WindowFocused(1) 时发一次窗口 1 的尺寸
}

#[test]
fn screen_frames_reach_the_mirror_and_gaps_resubscribe() {
    // 快照 → grid(1) 有内容且效果含 RedrawCanvas(1)；跳号的增量 → 效果含对 p1 的 Subscribe
}

#[test]
fn removed_pane_is_deselected_and_unsubscribed() {
    let mut m = connected(&["p1", "p2"]);
    m.handle(Event::WindowOpened { window: 1, cols: 80, rows: 24 }); // 显示 p1
    let fx = m.handle(Event::Patch(remove("p1")));
    assert_eq!(m.selected(1), Some("p2"));
    assert_eq!(subs(&fx), ["p2"]);
    assert!(unsubs(&fx).is_empty()); // pane 已不在，不发退订
}

#[test]
fn input_goes_to_the_selected_live_pane() {
    // Key / Text / Paste 变成对 p1 的 PaneInput；p1 已退出（alive = false）时不发
}

#[test]
fn input_while_disconnected_is_dropped() {
    let mut m = connected(&["p1"]);
    m.handle(Event::WindowOpened { window: 1, cols: 80, rows: 24 });
    m.handle(Event::Disconnected);
    let fx = m.handle(Event::Text { window: 1, text: "x".into() });
    assert!(sent(&fx).is_empty());
}

#[test]
fn new_pane_uses_canvas_size_and_ack_selects_it() {
    // NewPane → Command(NewPane { cols: 100, rows: 30, .. })；CommandAck { 同一 cmd_id, pane: "p9" } → selected(1) == p9
}

#[test]
fn disconnect_backs_off_and_caps_at_two_seconds() {
    // Disconnected → Reconnect{100ms}；ReconnectFailed 依次 200、400、800、1600、2000、2000 ms
}

#[test]
fn reconnect_resubscribes_and_drops_stale_mirrors() {
    let mut m = connected(&["p1"]);
    m.handle(Event::WindowOpened { window: 1, cols: 80, rows: 24 });
    // 收到 seq 0 的快照、seq 1 的增量
    m.handle(Event::Disconnected);
    let fx = m.handle(Event::Connected(snap(&[("p1", 0)])));
    assert_eq!(subs(&fx), ["p1"]);
    // 新流上的 seq 2 增量（旧镜像会接受）→ NeedSnapshot（再次 Subscribe），grid 仍为空
}
```

（省略号处的测试体按注释写。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-ui-model --test model`
Expected: 新测试失败或编译失败（变体不存在）。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-ui-model`
Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-ui-model
git commit -m "feat(ui-model): 订阅、屏幕路由、尺寸归属、输入、新建关闭、重连"
```

---

### Task 5: 三平台 CI

- [ ] **Step 1: 本地全量检查**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo clippy --workspace --exclude berthd --exclude berth-cli --all-targets --target x86_64-pc-windows-msvc -- -D warnings && cargo test --workspace`
Expected: 全部通过。

- [ ] **Step 2: 推送并跑 CI**

```bash
git push && gh workflow run ci --ref main -R jay-jasper/berth
```

Expected: 四个作业全绿。

---

## 计划 2 完成标准

- `ScreenMirror` 对任意输出的还原结果与 term-core 直接解析一致；跳号、未知操作、尺寸不符一律要快照。
- `AppModel` 覆盖规格 5.4 的选择、未读、订阅、尺寸、输入、新建 / 关闭、断开与重连，全部是单元测试。
- 三平台 CI 全绿。
