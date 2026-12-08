# S1b 计划 1：屏幕推送（协议增量与 daemon 编码）实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** daemon 能把任何 pane 的屏幕以 docs/08 格式的最小子集推给订阅它的客户端（快照 + 逐行增量，前沿节流、DEC 2026、背压），并向所有客户端广播 pane 的输出计数；粘贴按 bracketed paste 模式包裹。

**Architecture:** `term-proto` 加消息与帧种类；`term-core` 跟踪 DEC 2026；`berthd::screen` 是纯逻辑（把 `RenderCell` 行编码成 `RowPatch`、按订阅比较出变化的行、节流与背压的决策函数），单元测试；`daemon.rs` 只做接线（订阅表、定时器、发送），用进程内 daemon 做集成测试；`berthd::client` 加订阅与收屏幕帧的阻塞 API 供测试（S1b 计划 3 的窗口再做非阻塞客户端）。

**Tech Stack:** Rust 2024；prost；tokio（daemon actor 与定时器）；term-core。

**Spec:** [docs/superpowers/specs/2026-12-08-s1b-client-skeleton-design.md](../specs/2026-12-08-s1b-client-skeleton-design.md) 第 5.1–5.3 节；[docs/08](../../08-protocol-transport.md) 第 3.4 节。

S1b 共 4 个计划：**1 屏幕推送（本计划）** → 2 `berth-ui-model` 与屏幕镜像 → 3 窗口接入 daemon 与侧栏 → 4 弹层、多窗口与按键延迟。

## Global Constraints

- 协议只加不改：新消息、新字段、新帧种类；`samples::v1()` 与 `golden/v1` 不动，新样本放 `after_v1()`；schema 基线用 `BERTH_UPDATE_SCHEMA=1` 更新，`schema::check` 不得报破坏性变更。
- 线上格式照 docs/08 第 3.4 节；S1b 只发 `Rows` 与 `Cursor` 两种 `DeltaOp`，其余操作的 oneof 标签预留不用。
- 宽度由 daemon 决定：宽字符、组合字符用 `Clusters` 布局写明字节数与格宽。
- 节流：前沿触发，间隔 16 ms（`FRAME_INTERVAL`）；DEC 2026 同步输出期间不发，最长 150 ms（`SYNC_TIMEOUT`）；`PaneActivity` 每个 pane 最多每 250 ms 一次（`ACTIVITY_INTERVAL`）。
- 背压：屏幕帧只在连接队列剩余容量多于 `CONN_QUEUE / 4` 时发送；发不出去时该连接上所有订阅一起落后；剩余容量回到 `CONN_QUEUE / 2` 以上时每个订阅补发一份快照。状态补丁不受影响。
- `seq` 按订阅单调递增、永不回退；同一连接对同一 pane 再次 `Subscribe` 不重置 `seq`，只是下一帧改为快照。客户端规则：快照总是接受；增量只在 `seq == 上一帧 + 1` 时接受。
- 订阅本身不改 pane 尺寸（尺寸只由 `PaneResize` 改，S1 的 attach 规则不变）。

## Review Focus

1. **宽字符与组合字符**（中文、emoji、`e` + U+0301）：客户端按 `Clusters` 能还原到与 daemon 一致的列位置。→ Task 2 `encode_row_uses_clusters_for_wide_and_combining`。
2. **订阅中的 pane 退出**：退出前最后的输出仍要送到（之后状态里标退出）。→ Task 3 `last_output_before_exit_is_delivered`。
3. **带着订阅断开的客户端**：daemon 清掉它的订阅，之后的输出不报错，其他客户端照常。→ Task 3 `disconnected_subscriber_is_forgotten`。
4. **订阅不存在的 pane、重复订阅、对未订阅的 pane 退订**：忽略，不崩；重复订阅得到新快照且 `seq` 继续递增。→ Task 3 `subscribe_edge_cases`。
5. **全屏切换（备用屏、清屏）**：一次变化很多行时增量里包含所有变了的行，镜像结果与 daemon 屏幕一致。→ Task 2 `diff_reports_every_changed_row_after_clear`。

---

### Task 1: 协议增量（term-proto）

**Files:**
- Modify: `crates/term-proto/src/msg.rs`、`crates/term-proto/src/frame.rs`、`crates/term-proto/src/frame_msg.rs`、`crates/term-proto/src/samples.rs`
- Modify: `crates/term-proto/schema/baseline.txt`（由测试在更新模式下生成）
- Test: `crates/term-proto/tests/msg.rs`、`tests/compat.rs`（已有的全样本往返与 schema 检查自动覆盖新样本）

**Interfaces:**
- Produces（`term_proto::msg`，prost 消息，标签如下）：
  - `ScreenColor { oneof v { uint32 indexed = 1; uint32 rgb = 2 /* 0xRRGGBB */ } }`；字段缺省 = 默认色
  - `ScreenStyle { ScreenColor fg = 1; ScreenColor bg = 2; bool bold = 3; bool inverse = 4 }`
  - `Cluster { uint32 bytes = 1; uint32 cells = 2 }`
  - `Run { uint32 x = 1; string text = 2; uint32 style_id = 3; ScreenStyle style = 4 /* 内联，有则优先 */; uint32 link = 5 /* 预留 */; repeated Cluster clusters = 6 /* 空 = Narrow */ }`
  - `RowPatch { uint32 y = 1; bool wrapped = 2; repeated Run runs = 3; bool trailing_spacer = 4 }`
  - `CursorShape` 枚举：`Block = 0, Underline = 1, Bar = 2`
  - `ScreenCursor { uint32 x = 1; uint32 y = 2; CursorShape shape = 3; bool visible = 4 }`
  - `GridSize { uint32 cols = 1; uint32 rows = 2 }`
  - `RowsOp { repeated RowPatch rows = 1 }`
  - `DeltaOp { oneof op { RowsOp rows = 2; ScreenCursor cursor = 3 } }`（1 = ScrollRegion、4 = Mode、5 = Title、6 = Bell、7 = SemanticMarks 预留，注释写明）
  - `ScreenSnapshot { string pane = 1; uint64 seq = 2; GridSize size = 3; repeated RowPatch rows = 4; ScreenCursor cursor = 5 }`
  - `ScreenDelta { string pane = 1; uint64 seq = 2; GridSize size = 3; /* 4 styles、5 links 预留 */ repeated DeltaOp ops = 6 }`
  - `Subscribe { string pane = 1; bool unsubscribe = 2 }`
  - `PaneActivity { string pane = 1; uint64 out_seq = 2 }`
  - `PaneInput.event` 加 `string paste = 13`（`pane_input::Event::Paste`）
  - `PaneState` 加 `uint64 out_seq = 12`
- Produces（`term_proto::frame::FrameKind`）：新增 `PaneActivity = 25`（数据流类）；`ScreenDelta = 6`、`ScreenSnapshot = 7`、`Subscribe = 16` 已有，改为真正解码
- Produces（`term_proto::frame_msg::Frame`）：新增变体 `ScreenSnapshot(ScreenSnapshot)`、`ScreenDelta(ScreenDelta)`、`Subscribe(Subscribe)`、`PaneActivity(PaneActivity)`

- [ ] **Step 1: 写失败的测试**：在 `samples::after_v1()` 里加样本 `"ScreenSnapshot"`（一行含一个 Narrow run 与一个带 `clusters` 的 run、内联样式 fg = indexed 1、光标可见）、`"ScreenDelta"`（一个 `RowsOp` + 一个 `ScreenCursor`）、`"Subscribe"`、`"Subscribe.unsubscribe"`、`"PaneActivity"`、`"PaneInput.Paste"`，并在 `variant()` 里登记新变体；`tests/msg.rs` 追加：

```rust
#[test]
fn screen_frames_are_data_stream() {
    for k in [FrameKind::ScreenSnapshot, FrameKind::ScreenDelta, FrameKind::Subscribe, FrameKind::PaneActivity] {
        assert!(k.is_data_stream(), "{k:?}");
    }
    assert_eq!(FrameKind::from_u8(25), Some(FrameKind::PaneActivity));
}

#[test]
fn old_pane_state_decodes_with_zero_out_seq() {
    // S1 的 PaneState 字节（没有 out_seq）：新代码读出 0。
    let old = PaneState { id: "p1".into(), ..Default::default() }.encode_to_vec();
    assert_eq!(PaneState::decode(&*old).unwrap().out_seq, 0);
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-proto`
Expected: 编译失败（类型与变体不存在）。

- [ ] **Step 3: 实现**消息、帧种类与 `Frame` 编解码。

- [ ] **Step 4: 更新 schema 基线并运行**

Run: `BERTH_UPDATE_SCHEMA=1 cargo test -p term-proto && cargo test -p term-proto`
Expected: 第一遍更新 `baseline.txt`（只有新增行）；第二遍全部通过，黄金字节测试不变。`git diff crates/term-proto/schema/baseline.txt` 只有 `+` 行。

- [ ] **Step 5: 提交**

```bash
git add crates/term-proto
git commit -m "feat(proto): 屏幕快照与增量、订阅、PaneActivity、粘贴"
```

---

### Task 2: 屏幕编码与决策函数（term-core DEC 2026 + `berthd::screen`）

**Files:**
- Modify: `crates/term-core/src/engine.rs`（`Modes.synchronized_output`）、`crates/term-core/src/screen.rs`（`?2026`）
- Create: `crates/berthd/src/screen.rs`；Modify: `crates/berthd/src/lib.rs`
- Test: `crates/term-core/tests/modes.rs`；`crates/berthd/src/screen.rs` 内的 `#[cfg(test)] mod tests`

**Interfaces:**
- Produces（term-core）：`Modes { …, pub synchronized_output: bool }`，`CSI ? 2026 h/l` 置位 / 清除；`attach_sequence` 不输出它。
- Produces（`berthd::screen`）：
  - `pub const FRAME_INTERVAL: Duration = 16 ms; pub const SYNC_TIMEOUT: Duration = 150 ms; pub const ACTIVITY_INTERVAL: Duration = 250 ms;`
  - `pub fn encode_row(y: u16, cells: &[term_core::RenderCell]) -> RowPatch`：相邻同样式的格合成一个 run；空白格写成空格；行尾默认样式的空白不写；宽字符头格的文本占两格、尾格跳过；整个 run 每格都是单个窄字符时 `clusters` 为空，否则每格一个 `Cluster { bytes, cells }`；`wrapped`、`trailing_spacer` 恒为 false（term-core 尚不跟踪，Ruling 记入）。
  - `pub fn cursor_of(term: &term_core::Terminal) -> ScreenCursor`（形状恒为 `Block`，可见性取 `!modes().cursor_hidden`）
  - `pub struct Subscription { pub seq: u64 /* 下一帧的 seq */, pub lagging: bool, … }`，`Subscription::new() -> Self`，`fn force_snapshot(&mut self)`
  - `pub enum Update { Snapshot(ScreenSnapshot), Delta(ScreenDelta) }`
  - `pub fn next_update(pane: &str, term: &term_core::Terminal, sub: &mut Subscription) -> Option<Update>`：需要快照（新订阅、`force_snapshot`、尺寸变了）时返回快照；否则逐行与上次发出的比较，只把变了的行与（变了的）光标放进增量，什么都没变返回 `None`；返回 `Some` 时 `seq` 加 1 并记下这次发出的内容。
  - `pub enum FlushAt { Now, At(Instant) }`；`pub fn flush_at(now: Instant, last_flush: Option<Instant>, sync_since: Option<Instant>) -> FlushAt`：同步输出中且未满 `SYNC_TIMEOUT` → `At(sync_since + SYNC_TIMEOUT)`；否则距上次发送不足 `FRAME_INTERVAL` → `At(last + FRAME_INTERVAL)`；否则 `Now`。
  - `pub enum SendPolicy { Delta, Lag, Recover }`；`pub fn send_policy(capacity: usize, max: usize, lagging: bool) -> SendPolicy`：落后中且 `capacity >= max / 2` → `Recover`（发快照并清落后）；落后中否则 `Lag`；不落后且 `capacity > max / 4` → `Delta`；否则 `Lag`（进入落后）。

- [ ] **Step 1: 写失败的测试**

`crates/term-core/tests/modes.rs` 追加：

```rust
#[test]
fn synchronized_output_is_tracked() {
    assert!(fed("\x1b[?2026h").synchronized_output);
    assert!(!fed("\x1b[?2026h\x1b[?2026l").synchronized_output);
}
```

`crates/berthd/src/screen.rs` 的测试（用 `term_core::Terminal::new(20, 3)` 喂字节、`snapshot_row` 取格）：

```rust
#[test]
fn encode_row_merges_same_style_and_trims_trailing_blanks() {
    // "ab" 默认样式 + "cd" 红色，之后全是空白
    let row = encode(b"ab\x1b[31mcd\x1b[0m", 0);
    assert_eq!(row.runs.len(), 2);
    assert_eq!((row.runs[0].x, row.runs[0].text.as_str()), (0, "ab"));
    assert_eq!((row.runs[1].x, row.runs[1].text.as_str()), (2, "cd"));
    assert_eq!(row.runs[1].style.as_ref().unwrap().fg.as_ref().unwrap().v, Some(screen_color::V::Indexed(1)));
    assert!(row.runs.iter().all(|r| r.clusters.is_empty()));
}

#[test]
fn encode_row_uses_clusters_for_wide_and_combining() {
    let row = encode("中a e\u{301}".as_bytes(), 0);
    let run = &row.runs[0];
    assert_eq!(run.text, "中a e\u{301}");
    let cl: Vec<(u32, u32)> = run.clusters.iter().map(|c| (c.bytes, c.cells)).collect();
    assert_eq!(cl, vec![(3, 2), (1, 1), (1, 1), (3, 1)]);
}

#[test]
fn first_update_is_snapshot_then_only_changed_rows() {
    let mut t = Terminal::new(20, 3);
    let mut sub = Subscription::new();
    t.feed(b"one\r\ntwo", &mut Vec::new());
    assert!(matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 0 && s.rows.len() == 3));
    assert!(next_update("p", &t, &mut sub).is_none());
    t.feed(b"!", &mut Vec::new());
    let Some(Update::Delta(d)) = next_update("p", &t, &mut sub) else { panic!() };
    assert_eq!(d.seq, 1);
    let ys: Vec<u32> = rows_of(&d).iter().map(|r| r.y).collect();
    assert_eq!(ys, vec![1]);
}

#[test]
fn diff_reports_every_changed_row_after_clear() {
    let mut t = Terminal::new(10, 3);
    let mut sub = Subscription::new();
    t.feed(b"a\r\nb\r\nc", &mut Vec::new());
    next_update("p", &t, &mut sub);
    t.feed(b"\x1b[2J", &mut Vec::new());
    let Some(Update::Delta(d)) = next_update("p", &t, &mut sub) else { panic!() };
    assert_eq!(rows_of(&d).len(), 3);
}

#[test]
fn resize_and_force_produce_snapshots_with_increasing_seq() {
    let mut t = Terminal::new(10, 3);
    let mut sub = Subscription::new();
    next_update("p", &t, &mut sub); // seq 0
    t.resize(12, 4);
    assert!(matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 1));
    sub.force_snapshot();
    assert!(matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 2));
}

#[test]
fn flush_is_immediate_after_idle_and_coalesced_in_bursts() {
    let now = Instant::now();
    assert_eq!(flush_at(now, None, None), FlushAt::Now);
    assert_eq!(flush_at(now, Some(now - Duration::from_millis(40)), None), FlushAt::Now);
    let last = now - Duration::from_millis(5);
    assert_eq!(flush_at(now, Some(last), None), FlushAt::At(last + FRAME_INTERVAL));
    let since = now - Duration::from_millis(10);
    assert_eq!(flush_at(now, None, Some(since)), FlushAt::At(since + SYNC_TIMEOUT));
    assert_eq!(flush_at(now, None, Some(now - Duration::from_millis(200))), FlushAt::Now);
}

#[test]
fn send_policy_reserves_a_quarter_and_recovers_at_half() {
    assert_eq!(send_policy(1100, 4096, false), SendPolicy::Delta);
    assert_eq!(send_policy(1024, 4096, false), SendPolicy::Lag);
    assert_eq!(send_policy(2047, 4096, true), SendPolicy::Lag);
    assert_eq!(send_policy(2048, 4096, true), SendPolicy::Recover);
}
```

（`encode(bytes, y)` 与 `rows_of(&ScreenDelta) -> Vec<RowPatch>` 是测试模块里的小帮手。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-core --test modes && cargo test -p berthd --lib screen`
Expected: 编译失败（字段与模块不存在）。

- [ ] **Step 3: 实现** term-core 的模式与 `berthd::screen`。`Subscription` 记上次发出的每一行（`Vec<RowPatch>`，按行比较 `RowPatch` 的相等性即可）、上次的光标与尺寸。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p term-core && cargo test -p berthd --lib`
Expected: 全部通过（term-core 的 attach 测试不变）。

- [ ] **Step 5: 提交**

```bash
git add crates/term-core crates/berthd
git commit -m "feat(berthd): 屏幕行编码、按订阅比较、节流与背压决策；term-core 跟踪 DEC 2026"
```

---

### Task 3: daemon 接线与客户端 API

**Files:**
- Modify: `crates/berthd/src/daemon.rs`（订阅表、定时器、发送、`out_seq`、`Paste`、断开清理）、`crates/berthd/src/client.rs`（订阅 API）
- Test: `crates/berthd/tests/screen.rs`（新建，进程内 daemon，`common::start_in_process`）

**Interfaces:**
- Consumes：Task 1 的消息；Task 2 的 `screen::{next_update, Subscription, Update, flush_at, FlushAt, send_policy, SendPolicy, ACTIVITY_INTERVAL}`。
- Produces（`berthd::client::Client`）：
  - `pub fn subscribe(&mut self, pane: &str) -> Result<(), ClientError>`、`pub fn unsubscribe(&mut self, pane: &str) -> Result<(), ClientError>`
  - `pub enum ScreenFrame { Snapshot(ScreenSnapshot), Delta(ScreenDelta), Activity(PaneActivity) }`
  - `pub fn next_screen(&mut self, timeout: Duration) -> Result<Option<ScreenFrame>, ClientError>`：屏幕帧与 `PaneActivity` 在客户端内排队（`wait` 等其他读帧路径遇到它们也放进这个队列，不丢）；超时返回 `Ok(None)`。
- Daemon 内部（Ruling 可调整命名）：`PaneRt` 加 `subs: HashMap<u64, Subscription>`、`out_seq: u64`、`last_flush: Option<Instant>`、`sync_since: Option<Instant>`、`last_activity: Option<Instant>`、`tick_scheduled: bool`；`ToDaemon::Tick { pane: String }` 由 `tokio::time::sleep_until` 之后发回 actor。
- 行为：
  - `Subscribe { unsubscribe: false }`：pane 不存在 → 忽略；已有订阅 → `force_snapshot`；否则新建。随后立即对这个订阅发一次（快照）。
  - 每块输出：`out_seq += 1`；`PaneActivity` 按 `ACTIVITY_INTERVAL` 节流广播给所有连接（非 attach 连接）；屏幕按 `flush_at` 立即发或排一个 `Tick`。`Tick` 到时重新求 `flush_at`。
  - 发送：对每个订阅按 `send_policy(out.capacity(), CONN_QUEUE, sub.lagging)`：`Delta` → `next_update` 并发送；`Lag` → 该连接的所有订阅标落后；`Recover` → `force_snapshot` 后发送并清落后。
  - `PaneResize` 生效后对该 pane 立即走一次发送（尺寸变了 → 快照）。
  - pane 退出：在标记退出前先对所有订阅发送一次（最后的输出送到）。
  - 连接断开（`Disconnect`、`Bye`、慢连接被断开）：从所有 pane 删除它的订阅。
  - `Hello` 回的 `Snapshot` 与补丁里的 `PaneState.out_seq` 取自 `PaneRt.out_seq`（补丁里的值可能落后，客户端取最大值；Ruling 记入）。
  - `PaneInput::Paste(t)` → `term.encode_paste(&t)` 写入 pane。

- [ ] **Step 1: 写失败的测试**（`crates/berthd/tests/screen.rs`；帮手 `row_text(&RowPatch, cols) -> String` 按 run 的 x 与 clusters 拼回一行文本；`next_matching(&mut Client, pred)` 循环 `next_screen` 直到满足，10 秒超时）：

```rust
#[test]
fn subscribe_sends_snapshot_with_screen_text() {
    // pane 打印 "hello 中文"（Unix 用 printf，Windows 用 cmd echo）后睡眠
    // 订阅后第一帧是 seq 0 的快照，某一行的文本含 "hello 中文"
}

#[test]
fn output_sends_only_changed_rows() {
    // pane：先打印两行，再 read 一行后回显
    // 拿到快照后发 PaneInput::Text("x\n")：下一个增量的行号集合不含第 0 行，且 seq == 快照 seq + 1
}

#[test]
fn activity_reaches_clients_that_did_not_subscribe() {
    // 客户端 A 不订阅；pane 有输出后 A 收到 PaneActivity，out_seq > 0
    // 再连一个客户端 B：它握手得到的 Snapshot 里该 pane 的 out_seq > 0
}

#[test]
fn resize_sends_snapshot_with_new_size() {
    // 订阅后 PaneResize(30, 7)：随后收到 size == 30×7 的快照
}

#[test]
fn unsubscribe_stops_screen_frames() {
    // 退订后 pane 继续输出：500 ms 内不再收到该 pane 的快照或增量（PaneActivity 照常）
}

#[test]
fn subscribe_edge_cases() {
    // 订阅 "nope"、退订未订阅的 pane：之后连接仍可用（Ping 能回 Pong / capture 正常）
    // 对同一 pane 订阅两次：第二次得到快照，其 seq 大于第一次快照的 seq
}

#[test]
fn last_output_before_exit_is_delivered() {
    // pane：read 一行后打印 "bye-marker" 并立即退出；订阅后发输入
    // 收到的某帧（快照或增量）里有含 "bye-marker" 的行
}

#[test]
fn disconnected_subscriber_is_forgotten() {
    // 客户端 A 订阅后被丢弃；pane 继续输出；客户端 B 订阅仍收到快照与增量
}

#[cfg(unix)]
#[test]
fn paste_is_bracketed_when_the_mode_is_on() {
    // pane：printf '\033[?2004h'; stty -echo; od -c（或 cat -v）
    // PaneInput::Paste("hi\n")：capture 里能看到 "200~" 与 "201~"
}
```

（测试体按注释写；断言用上面 `next_matching` 与 `row_text`。Windows 上 pane 脚本用 `cmd /v:on` 与 `ping -n` 等待，参照 `tests/attach.rs`。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty && cargo test -p berthd --test screen`
Expected: 编译失败（`subscribe`、`next_screen`、`ScreenFrame` 不存在）。

- [ ] **Step 3: 实现** daemon 接线与客户端 API。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berthd && cargo test -p berth-cli`
Expected: 全部通过（S1 的 attach / cli 测试不受影响）。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd
git commit -m "feat(berthd): 屏幕订阅、节流推送、PaneActivity、粘贴"
```

---

### Task 4: 文档与三平台 CI

**Files:**
- Modify: `docs/08-protocol-transport.md` 第 3.4 节（标注 S1b 实现的子集：`Rows`、`Cursor`；内联 `ScreenStyle` 的约定；`seq` 不回退与客户端接受规则；`PaneActivity` 与 `out_seq`；`Subscribe.unsubscribe`；`Paste`）

- [ ] **Step 1: 更新 docs/08**（只增补说明，不改原设计）。

- [ ] **Step 2: 本地全量检查**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo clippy --workspace --exclude berthd --exclude berth-cli --all-targets --target x86_64-pc-windows-msvc -- -D warnings && cargo test --workspace`
Expected: 全部通过，无警告。

- [ ] **Step 3: 提交、推送、跑 CI**

```bash
git add docs/08-protocol-transport.md
git commit -m "docs(08): S1b 实现的屏幕同步子集"
git push && gh workflow run ci --ref main -R jay-jasper/berth
```

Expected: 四个作业全绿（Windows 上 `tests/screen.rs` 的非 `cfg(unix)` 测试也跑）。

---

## 计划 1 完成标准

- 订阅后收到快照，之后只收到变化的行；节流与 DEC 2026 按规格；慢连接跳帧后补快照（决策函数单测）。
- 所有客户端收到 `PaneActivity`，握手快照带 `out_seq`。
- `Paste` 按 bracketed paste 包裹。
- schema 只有新增；三平台 CI 全绿。
