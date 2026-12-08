# S1b 计划 3：窗口接入 daemon 与侧栏实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Berth 窗口改连 daemon：侧栏列出所有 pane（状态点、未读点、连接状态），画布显示选中 pane 的镜像并能输入；Cmd+T 新建（默认 shell）、Cmd+Shift+W 关闭；daemon 不在时自动拉起，断开后自动重连。P0a 的两栏 spike 退役，`--smoke` 改走 daemon。

**Architecture:** 客户端代码（`client`、`paths`、`ids`、拉起 daemon 的 `launch`）从 `berthd` / `berth-cli` 挪到新 crate `berth-client`，窗口与 CLI 都只依赖它（不链接 SQLite 与 tokio）；`berthd` 用 `pub use` 保留原路径。窗口进程里：一个连接线程读帧，把帧翻译成 `berth_ui_model::model::Event` 经 `post_ui` 交给 UI 线程；UI 线程持有 `AppModel`，把 `Effect` 落地（写帧、重画画布、更新侧栏、排重连）。侧栏是 `berth-shell` 里的 nsh 视图，只读一份「侧栏行」快照，点击经 `post_ui` 回到 UI 线程。

**Tech Stack:** Rust 2024；nsh（`view().on_press`）；berth-render；berth-ui-model；interprocess。

**Spec:** [docs/superpowers/specs/2026-12-08-s1b-client-skeleton-design.md](../specs/2026-12-08-s1b-client-skeleton-design.md) 第 2 节目标 1–5、第 4.2、5.4 节。

S1b 共 4 个计划：1 屏幕推送（已完成）→ 2 界面模型与镜像（已完成）→ **3 窗口接入 daemon 与侧栏（本计划）** → 4 弹层、多窗口与按键延迟。

## Global Constraints

- 窗口与 CLI 拉起 daemon 用同一份代码（`berth_client::launch::ensure_daemon`），行为与 S1 相同（`BERTH_NO_AUTOSTART`、`BERTH_RUN_DIR` / `BERTH_DATA_DIR`、`BERTHD_EXE`）。
- 连接：一个应用进程一条连接；握手带 `(instance, epoch)`（来自 `AppModel::resume()` 与上次的快照），同一实例时 daemon 只补发补丁。
- 线程：`AppModel`、画布、外壳都在 UI 线程；连接线程只读帧并 `post_ui`；写帧在 UI 线程直接写（本地 socket，帧小），写失败按断开处理。
- 侧栏每行：`<id 前 6 位> <命令名>`，状态点：运行中「●」、已退出「✕ <退出码>」，未读另加「•」；选中行高亮；底部一行连接状态：「已连接」/「已断开，正在重连…」/「正在连接…」。
- 画布没有内容可画时画一个文字网格：没有 pane 时「没有 pane。按 Cmd+T 新建」（Windows / Linux 显示 Ctrl+Shift+T）；断开时「daemon 已断开，正在重连…」；已订阅但还没收到快照时什么都不写（空白）。
- 快捷键：Cmd+T（Windows / Linux：Ctrl+Shift+T）新建默认 shell 的 pane，cwd 为用户主目录；Cmd+Shift+W（Ctrl+Shift+W）关闭当前 pane。P0a 的 Cmd+K、Cmd+] 去掉。
- `--smoke`：在临时的 `BERTH_RUN_DIR` / `BERTH_DATA_DIR` 下拉起 daemon，新建一个 pane，画出第一份快照后关掉 pane、停掉 daemon，再退出；超时 30 秒为失败。三平台 CI 的冒烟步骤不变（`cargo run -p berth-app -- --smoke`）。
- 保留 spike 的按键延迟分段计时与打印（计划 4 用它复测），第一段改为「按键 → UI 线程收到屏幕帧」。

## Review Focus

1. **daemon 被杀时窗口还在画**：连接线程报断开，画布换成断开提示，输入被丢弃，不 panic、不卡死 UI 线程。→ Task 2 `lost_connection_reports_once`；Task 4 由 `AppModel` 已有测试覆盖输入丢弃。
2. **写帧失败**（daemon 刚好退出）：当作断开处理一次，不重复排多个重连。→ Task 2 `write_failure_is_reported_as_lost`。
3. **重连时 daemon 已是新实例**：握手拿到全量快照，旧的补丁不被重放。→ Task 1 `resume_with_unknown_instance_gets_snapshot`。
4. **pane 很多**（几十个）：侧栏可滚动、点击仍落在正确的行上。→ Task 4 `sidebar_rows_follow_model_order`（行与 pane 一一对应、按创建时间）；滚动靠 nsh 的滚动容器，手动验收第 1 项检查。
5. **命令行名字很长或含路径**：侧栏只显示文件名，过长截断不撑破侧栏。→ Task 4 `sidebar_label_is_short`。

---

### Task 1: `berth-client` crate

**Files:**
- Create: `crates/berth-client/Cargo.toml`（依赖 term-proto、berth-pty、interprocess；Windows 上 windows-sys 同 berth-cli 的 launch 所需特性）、`src/lib.rs`
- Move: `crates/berthd/src/{client.rs, paths.rs, ids.rs}` → `crates/berth-client/src/`；`crates/berth-cli/src/launch.rs` → `crates/berth-client/src/launch.rs`
- Modify: `crates/berthd/src/lib.rs`（`pub use berth_client::{client, ids, paths};`）、`crates/berthd/Cargo.toml`、`crates/berth-cli/Cargo.toml`（改依赖 berth-client；berthd 只留作 dev-dependency 若测试需要）、`crates/berth-cli/src/*.rs` 的 `use`
- Test: `crates/berthd/tests/server.rs`（追加）

**Interfaces:**
- Produces（`berth_client::client::Client`，新增）：
  - `pub fn connect_resume(paths: &Paths, kind: ClientKind, base: Snapshot) -> Result<Client, ClientError>`：`Hello.resume = (base.instance, base.epoch)`；daemon 回补丁时应用到 `base` 上，回快照时替换它。
  - `pub fn split(self) -> (Snapshot, ClientWriter, std::sync::mpsc::Receiver<Result<Frame, ClientError>>)`：之后读帧由调用方负责（握手之后排队的屏幕帧也在 Receiver 前面按顺序交出）；`ClientWriter: Clone + Send`，`pub fn send(&self, f: &Frame) -> Result<(), ClientError>`（内部加锁，一帧整块写完）。丢弃最后一个 `ClientWriter` 时发 `Bye`。
- 其余（`Client`、`Paths`、`launch::{ensure_daemon, spawn_detached, LaunchMode, launch_file, log_file}`）签名不变，只换 crate。

- [ ] **Step 1: 写失败的测试**（`crates/berthd/tests/server.rs` 追加；用 `berthd::client` 路径，验证重导出）：

```rust
#[test]
fn resume_replays_missed_patches() {
    let d = start_in_process("res1");
    let mut a = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let base = a.snapshot().clone();
    let id = new_pane(&mut a, sh(&sleep_cmd(30)));
    let b = Client::connect_resume(&d.paths, ClientKind::Cli, base).unwrap();
    assert!(b.snapshot().panes.iter().any(|p| p.id == id));
    d.finish();
}

#[test]
fn resume_with_unknown_instance_gets_snapshot() {
    let d = start_in_process("res2");
    let mut a = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut a, sh(&sleep_cmd(30)));
    let stale = Snapshot { instance: "gone".into(), epoch: 99, panes: vec![] };
    let b = Client::connect_resume(&d.paths, ClientKind::Cli, stale).unwrap();
    assert_eq!(b.snapshot().instance, a.snapshot().instance);
    assert!(b.snapshot().panes.iter().any(|p| p.id == id));
    d.finish();
}

#[test]
fn split_client_reads_and_writes() {
    let d = start_in_process("res3");
    let mut a = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut a, sh(&sleep_cmd(30)));
    let (snap, writer, frames) = Client::connect(&d.paths, ClientKind::Cli).unwrap().split();
    assert!(snap.panes.iter().any(|p| p.id == id));
    writer.send(&Frame::Subscribe(Subscribe { pane: id.clone(), unsubscribe: false })).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let f = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap().unwrap();
        if matches!(f, Frame::ScreenSnapshot(ref s) if s.pane == id) { break; }
    }
    d.finish();
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berthd --test server`
Expected: 编译失败（`connect_resume`、`split` 不存在）。

- [ ] **Step 3: 实现**：先整体挪文件并改依赖（`cargo test -p berthd -p berth-cli` 保持全绿），再加两个方法。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-client && cargo test -p berthd && cargo test -p berth-cli`
Expected: 全部通过；`cargo tree -p berth-cli | grep -c rusqlite` 为 0。

- [ ] **Step 5: 提交**

```bash
git add Cargo.lock crates/berth-client crates/berthd crates/berth-cli
git commit -m "refactor: 客户端代码挪到 berth-client；加 connect_resume 与 split"
```

---

### Task 2: 窗口的连接线程（`berth-app/src/conn.rs`）

**Files:**
- Create: `crates/berth-app/src/conn.rs`；Modify: `crates/berth-app/src/lib.rs`、`crates/berth-app/Cargo.toml`（加 berth-client、berth-ui-model、term-proto；dev-dependencies 加 berthd、tokio）
- Test: `conn.rs` 内单元测试；`crates/berth-app/tests/conn.rs`（进程内 daemon，帮手照抄 `crates/berthd/tests/common/mod.rs` 的 `start_in_process` / `new_pane`）

**Interfaces:**
- Consumes：Task 1 的 `Client::connect_resume`、`split`、`ClientWriter`、`launch::ensure_daemon`。
- Produces：
  - `pub fn frame_to_event(f: Frame) -> Option<berth_ui_model::model::Event>`：`StatePatch → Patch`、`ScreenSnapshot / ScreenDelta → Screen(ScreenFrameIn::…)`、`PaneActivity → Activity`、`CommandReply::Ack { cmd_id, pane } → CommandAck`；`CommandReply::Rejected` 记日志返回 None；其余 None。
  - `pub enum ConnMsg { Connected { snapshot: Snapshot, writer: ClientWriter }, Event(Event), Lost, Failed(String) }`
  - `pub fn spawn_connect(generation: u64, paths: Paths, base: Option<Snapshot>, autostart: bool, deliver: impl Fn(u64, ConnMsg) + Send + 'static)`：在新线程里（`autostart` 时先 `ensure_daemon`）连接；失败投递一次 `Failed`；成功投递 `Connected`，之后每帧投递 `Event`（`frame_to_event` 为 None 的跳过），连接结束投递一次 `Lost`。每条消息都带发起时的 `generation`：UI 线程每次发起连接把代次加 1，**丢弃代次不是当前值的消息**（旧连接排队里剩下的帧不能落到新连接的镜像上；计划 2 整体审查 I3 的另一半，模型侧只保证断开期间丢弃屏幕帧）。
  - `pub struct Link { writer: Option<ClientWriter>, lost_reported: bool }`，`pub fn send(&mut self, f: &Frame) -> bool`：写失败时丢掉 writer 并返回 false（调用方把它当断开）；之后的 `send` 直接返回 false，不再报。

- [ ] **Step 1: 写失败的测试**

`conn.rs` 单元测试：

```rust
#[test]
fn frames_map_to_model_events() {
    assert!(matches!(frame_to_event(Frame::StatePatch(StatePatch::default())), Some(Event::Patch(_))));
    assert!(matches!(frame_to_event(Frame::ScreenDelta(ScreenDelta::default())), Some(Event::Screen(ScreenFrameIn::Delta(_)))));
    assert!(matches!(frame_to_event(Frame::PaneActivity(PaneActivity::default())), Some(Event::Activity(_))));
    let ack = Frame::CommandReply(CommandReply { reply: Some(command_reply::Reply::Ack(Ack { cmd_id: 4, epoch: 1, pane: "p".into() })) });
    assert_eq!(frame_to_event(ack), Some(Event::CommandAck { cmd_id: 4, pane: "p".into() }));
    assert_eq!(frame_to_event(Frame::Pong(Pong { nonce: 1 })), None);
}
```

`tests/conn.rs`：

```rust
#[test]
fn connect_delivers_snapshot_then_screen_events() {
    // 进程内 daemon + 一个 pane；spawn_connect(autostart = false) 的投递经 mpsc 收集；
    // 先收到 Connected（快照含该 pane）；用 writer 发 Subscribe，之后收到 Event(Screen(Snapshot))
}

#[test]
fn lost_connection_reports_once() {
    // 连上后停掉 daemon（d.finish()）：恰好收到一次 Lost，之后 1 秒内没有别的消息
}

#[test]
fn failed_connect_is_reported() {
    // 不存在的 run 目录、autostart = false：收到一次 Failed
}

#[test]
fn write_failure_is_reported_as_lost() {
    // 连上后停掉 daemon，Link::send 返回 false；再次 send 仍返回 false 且不 panic
}
```

（测试体按注释写。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty -p berthd && cargo test -p berth-app --lib conn && cargo test -p berth-app --test conn`
Expected: 编译失败。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-app`
Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git add Cargo.lock crates/berth-app
git commit -m "feat(app): 连接线程：帧翻译成界面事件、断开与写失败上报"
```

---

### Task 3: 按键转换与文字网格

**Files:**
- Modify: `crates/berth-app/src/input.rs`；Create: `crates/berth-app/src/message.rs`
- Test: 两个文件内的单元测试

**Interfaces:**
- Produces：
  - `pub fn to_proto_key(key: &berth_shell::keys::KeyInput) -> Option<term_proto::msg::KeyInput>`：先用已有的 `to_term_key`，再把 term-core 的 `KeyEvent` 映射成协议的 `NamedKey` / `ch` / `f` / 修饰键（与 `berthd` 里 `to_term_key(&proto)` 互逆）。
  - `pub fn message_grid(cols: u16, rows: u16, lines: &[&str]) -> term_core::RenderGrid`：文字行垂直居中、每行水平居中、默认样式、无光标；宽字符按 term-core 的宽度表占两格（用 `term_core::width`）。

- [ ] **Step 1: 写失败的测试**

```rust
// input.rs
#[test]
fn proto_key_round_trips_through_the_daemon_mapping() {
    // Ctrl+C、Enter、Up、F5、Alt+b、Shift+Tab、普通字符 'é'：to_proto_key 的结果的字段
    // （key、ch、f、shift、alt、ctrl）与预期一致；Cmd+T（logo）返回 None
}

// message.rs
#[test]
fn message_is_centered() {
    let g = message_grid(20, 5, &["hi"]);
    let row: String = (0..20).map(|x| g.cell(x, 2).text()).collect();
    assert_eq!(row.trim(), "hi");
    assert_eq!(row.find('h'), Some(9));
    assert!(g.cursor.is_none());
}

#[test]
fn wide_text_takes_two_cells_and_long_lines_are_cut() {
    let g = message_grid(6, 1, &["没有 pane"]);
    assert_eq!(g.cell(0, 0).width(), term_core::CellWidth::WideHead);
    assert_eq!((g.cols, g.rows), (6, 1));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-app --lib`
Expected: 编译失败。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-app --lib`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-app
git commit -m "feat(app): 按键转成协议键、文字提示网格"
```

---

### Task 4: 侧栏视图（`berth-shell`）与窗口组装（`berth-app/src/app.rs`），spike 退役

**Files:**
- Modify: `crates/berth-shell/src/nsh/mod.rs`（侧栏：`SidebarRow`、`set_sidebar`、`set_sidebar_handler`、`SidebarAction`；渲染替换现在的「Berth + 状态」占位）
- Create: `crates/berth-app/src/app.rs`、`crates/berth-app/src/sidebar.rs`；Delete: `crates/berth-app/src/spike.rs`；Modify: `crates/berth-app/src/main.rs`、`lib.rs`
- Test: `crates/berth-app/src/sidebar.rs` 内单元测试

**Interfaces:**
- Produces（`berth_shell::nsh`）：
  - `pub struct SidebarRow { pub id: String, pub label: String, pub status: String /* "●" 或 "✕ 3" */, pub unread: bool, pub selected: bool }`
  - `pub fn set_sidebar(rows: Vec<SidebarRow>, footer: String)`（任意线程，唤醒 engine 重画）
  - `pub enum SidebarAction { Select(String), Close(String), New }`；`pub fn set_sidebar_handler(h: Box<dyn Fn(SidebarAction) + Send + Sync>)`：engine 线程上的点击回调里调用它，实现方在回调里 `post_ui` 回 UI 线程。行可点（`on_press` → `Select`），行尾「×」（→ `Close`），列表下方「+ 新建」（→ `New`）；列表放在可滚动容器里。
- Produces（`berth_app::sidebar`）：`pub fn rows(model: &AppModel, window: WindowId) -> Vec<SidebarRow>`、`pub fn footer(conn: ConnState) -> String`、`pub fn label(p: &PaneView) -> String`（`<id 前 6 位> <name>`，name 超过 24 个字符截断加「…」）。
- `app.rs`：`pub fn setup(shell: &NshShellHost)`：建 GPU、渲染器、一个画布（`SlotId(1)`、窗口 id 1）、快捷键；`AppModel` 放在 UI 线程的 thread_local；`spawn_connect` 的投递 `post_ui` 回 UI 线程后（先按代次过滤）：`Connected` → 存 `Link`、`handle(Event::Connected)`；`Event(e)` → `handle(e)`；`Lost` / 写失败 → `handle(Disconnected)`；`Failed` → `handle(ReconnectFailed)`（第一次连接失败先 `Disconnected`）。`Effect::Reconnect { after }` → 后台线程睡 `after` 后 `post_ui` 再 `spawn_connect(base = 当前快照)`；`RedrawCanvas` → `shell.redraw`；`RedrawSidebar` → `set_sidebar`；`Send` → `Link::send`。画布绘制：`model.grid(1)`（`model.is_stale(1)` 时调暗：前景色换成暗灰，断开时底部叠一行断开提示），否则按 Global Constraints 画文字网格；画布网格尺寸变化时 `handle(CanvasResized)`；焦点变化 → `WindowFocused(1)`（获得焦点时）；按键 → `Key` / 文本 → `Text`（预编辑只在客户端画，同 spike）。

- [ ] **Step 1: 写失败的测试**（`sidebar.rs`）：

```rust
#[test]
fn sidebar_rows_follow_model_order() {
    // AppModel：Connected(p1 运行中、p2 退出码 3)，窗口 1 打开（选 p1），p2 有 Activity
    // rows(&m, 1) 依次为 p1（status "●"、selected、未读 false）、p2（status "✕ 3"、未读 true）
}

#[test]
fn sidebar_label_is_short() {
    // argv[0] = "/usr/local/bin/a-very-long-command-name-that-goes-on" → label 以 id 前 6 位开头、
    // 只含文件名、总长不超过 6 + 1 + 25 个字符、以「…」结尾
}

#[test]
fn footer_reflects_connection() {
    assert_eq!(footer(ConnState::Connected), "已连接");
    assert_eq!(footer(ConnState::Disconnected), "已断开，正在重连…");
    assert_eq!(footer(ConnState::Connecting), "正在连接…");
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-app --lib sidebar`
Expected: 编译失败。

- [ ] **Step 3: 实现**侧栏视图、`sidebar.rs`、`app.rs`，删掉 `spike.rs`，`main.rs` 改调 `app::setup`（窗口标题「Berth」）。

- [ ] **Step 4: 运行确认通过并本机试跑**

Run: `cargo test -p berth-app && cargo build -p berth-pty -p berthd -p berth-app && cargo run -p berth-app`
Expected: 单元测试通过；窗口打开后侧栏出现 pane（没有就按 Cmd+T），能在画布里打字看到回显（实现者自查，结果写进 ledger）。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-shell crates/berth-app
git commit -m "feat(app): 窗口连 daemon：侧栏、画布镜像、新建关闭；两栏 spike 退役"
```

---

### Task 5: 冒烟走 daemon，三平台 CI

**Files:**
- Modify: `crates/berth-app/src/smoke.rs`、`crates/berth-app/src/main.rs`、`crates/berth-app/src/app.rs`

**Interfaces:**
- `--smoke`：`main` 在启动外壳前设 `BERTH_RUN_DIR` / `BERTH_DATA_DIR` 为新建的临时目录（`std::env::temp_dir()/berth-smoke-<pid>`，用完删掉）；`app::setup` 看到 smoke 模式时，首次 `Connected` 若没有 pane 就发 `NewPane`（默认 shell）；画出第一帧非空的镜像后 `smoke::presented(SlotId(1))`；看门狗结束前在 UI 线程发 `ClosePane` 与 `StopDaemon`，等最多 2 秒后退出（不留下 daemon 与持有进程）。
- `smoke::{mask, all_presented}` 的已有单元测试保留。

- [ ] **Step 1: 本机冒烟**

Run: `cargo build -p berth-pty -p berthd && cargo run -p berth-app -- --smoke; echo exit=$?; pgrep -fl 'berthd|berth-pty' | grep -v pgrep || echo none-left`
Expected: 打印 `berth: smoke ok`，`exit=0`，`none-left`。

- [ ] **Step 2: 本地全量检查**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo clippy --workspace --exclude berthd --exclude berth-cli --exclude berth-app --all-targets --target x86_64-pc-windows-msvc -- -D warnings && cargo test --workspace`
Expected: 全部通过。（berth-app 的 dev-dependency 含 berthd，Windows 交叉检查一并排除；记 Ruling。）

- [ ] **Step 3: 提交、推送、跑 CI**

```bash
git add crates/berth-app
git commit -m "feat(app): 冒烟改走 daemon"
git push && gh workflow run ci --ref main -R jay-jasper/berth
```

Expected: 四个作业全绿（三平台冒烟都通过）。

---

## 计划 3 完成标准

- 窗口连 daemon：侧栏、画布、输入、新建 / 关闭、断开重连可用（计划 4 结束时统一手动验收）。
- CLI 不再链接 SQLite；`berthd::client` 等旧路径仍可用。
- 三平台 CI（含冒烟）全绿。
