# S1 计划 2：berthd 核心 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 新建 `berthd`：单写者状态机、SQLite 持久化、本机 IPC 服务、每 pane 一个持有进程（由 daemon 拉起）、daemon 重启后重新发现并连上所有存活的持有进程，并用自动化测试证明「杀掉 daemon 不丢进程」。

**Architecture:** 一个 tokio 进程。所有状态由一个 actor 任务（`Daemon`）独占，连接任务与 pane 读线程只通过 mpsc 消息与它交互（单写者，ADR-0008）。每个 pane：持有进程的同步客户端（`berth-pty::client`）跑在两个普通线程里——读线程把 `HolderEvent` 送进 actor，写线程从 std 通道取输入 / 尺寸 / 结束请求；term-core 的 `Terminal` 与 `ReplyGate` 在 actor 里。IPC 用 `interprocess` 的 tokio 本地套接字（Unix socket / Windows 命名管道同一套 API），帧用计划 1 的 `term-proto`。

**Tech Stack:** Rust 2024；tokio 1（rt-multi-thread、macros、sync、time）；interprocess 2.4（feature `tokio`）；rusqlite 0.43（feature `bundled`）；term-proto；berth-pty；berth-session（`ReplyGate`、`default_shell`）；term-core。

**Spec:** [docs/superpowers/specs/2026-12-07-s1-daemon-core-design.md](../specs/2026-12-07-s1-daemon-core-design.md)（第 5.1–5.4、5.8 节）；状态与 epoch 见 [docs/03](../../03-daemon.md) 第 2–3 节；ADR-0008、0009。

S1 共 5 个计划：1 term-proto（已完成）→ **2 berthd 核心（本计划）** → 3 term-core 模式跟踪与 attach 画面 → 4 berth CLI、attach、daemon 拉起 → 5 S1 必修项。

## Global Constraints

- 所有对 `State` 的修改经 actor 串行应用；每个成功的修改 epoch + 1 并产生一个 `StatePatch`；补丁环形缓冲默认 4096，只在内存（ADR-0008）。
- 持久层只存 pane 的持久字段（id、持有进程会话 id、argv、cwd、创建时间）；**输入、尺寸、输出、标题永不写盘**（ADR-0008 反目标：密码不落盘）。SQLite 用 `journal_mode=WAL`。
- `Hello` 的 `resume.instance` 与当前实例不同、或补丁不覆盖时一律发 `Snapshot`（docs/03 第 3 节）。
- daemon 退出（正常或被杀）**不结束任何持有进程**（ADR-0009）。
- 持有进程会话 id：`berthd-<运行目录哈希 8 位十六进制>-<PaneId>`（规格 5.3 的 `berthd-` 前缀，加哈希让不同运行目录——包括测试——互不干扰）。daemon 只接管这个前缀的持有进程。
- 持有进程程序先复制到 `<数据目录>/holders/<内容哈希>/berth-pty[.exe]` 再启动（规格 5.3）。
- 新 pane 的环境：`NewPane.env` 非空时用它（全量），为空时用 daemon 自己的环境；然后覆盖 `TERM=xterm-256color`、`COLORTERM=truecolor`，设 `BERTH_PANE_ID=<PaneId>`（规格 5.3）。
- 本计划不做：daemon 脱离调用方（计划 4）、attach（计划 3、4）、安全校验（计划 5）。

## Review Focus

1. **持有进程在 daemon 下线期间退出了**：daemon 重启时连不上它。预期该 pane 标为已退出、保留在列表里（`alive = false`），其他 pane 正常恢复，daemon 不因此启动失败。→ Task 6 `dead_holder_is_kept_as_exited`。
2. **两个 daemon 同时启动**（用户连敲两次命令、或 CLI 并发拉起）：预期只有一个运行，另一个以明确的退出码立即退出，不抢 socket、不重复连持有进程。→ Task 6 `second_daemon_exits`。
3. **客户端在命令执行中途断开**（例如 `NewPane` 时 CTRL-C）：预期 pane 照常创建、状态一致，daemon 不 panic，其他客户端仍收到补丁。→ Task 5 `client_disconnect_mid_command`。
4. **重放的历史里有终端查询**：daemon 重启后重放持有进程缓冲。预期不把应答再写回 PTY（P0a 的 `ReplyGate`）。→ Task 4 `history_replay_does_not_answer_queries`。
5. **`ClosePane` 一个 shell 已经退出的 pane**：预期立刻移除，不等一个永远不会来的 `Exited`。→ Task 5 `close_dead_pane_removes_it`。

---

### Task 1: crate 骨架、路径、id 与持有进程安装

**Files:**
- Create: `crates/berthd/Cargo.toml`、`src/lib.rs`、`src/paths.rs`、`src/ids.rs`、`src/holder_exe.rs`
- Modify: 根 `Cargo.toml`（`[workspace.dependencies]` 加 `tokio = { version = "1", features = ["rt-multi-thread", "macros", "sync", "time", "io-util"] }`、`rusqlite = { version = "0.43", features = ["bundled"] }`；`interprocess` 加 `features = ["tokio"]`）
- Test: `crates/berthd/tests/paths.rs`

**Interfaces:**
- Produces:
  - `berthd::paths::Paths { pub run_dir: PathBuf, pub data_dir: PathBuf }`；`Paths::from_env() -> Paths`：`BERTH_RUN_DIR`、`BERTH_DATA_DIR` 优先；否则 run_dir = Unix `berth_pty::socket::default_dir()`、Windows `%LOCALAPPDATA%\Berth\run`；data_dir = macOS `~/Library/Application Support/Berth`、Linux `$XDG_DATA_HOME/berth`（缺省 `~/.local/share/berth`）、Windows `%LOCALAPPDATA%\Berth`
  - `Paths::tag(&self) -> String`：run_dir 路径字节的 FNV-1a 64 位哈希取低 32 位，8 位小写十六进制
  - `Paths::daemon_socket(&self) -> io::Result<String>`：Unix `berth_pty::socket::socket_in(run_dir, "berthd")`；Windows 管道名 `berthd-<tag>`
  - `Paths::holder_id(&self, pane: &str) -> String` = `format!("berthd-{}-{pane}", self.tag())`
  - `Paths::holder_socket(&self, pane: &str) -> io::Result<String>`：Unix `socket_in(run_dir, &holder_id)`；Windows `berth_pty::socket::default_socket(&holder_id)`
  - `Paths::db(&self) -> PathBuf` = `data_dir/berthd.sqlite3`；`Paths::lock_file(&self) -> PathBuf` = `run_dir/berthd.lock`；`Paths::ensure(&self) -> io::Result<()>`（建目录；Unix run_dir 0700）
  - `berthd::ids::new_pane_id() -> String`：8 个字符，Crockford base32 小写（`0-9a-hjkmnp-tv-z`），随机源用 `std::hash::RandomState` 的哈希输出混入时间；`new_instance_id() -> String`：16 位十六进制
  - `berthd::holder_exe::source() -> Result<PathBuf, String>`：`BERTH_PTY_EXE` 优先，否则与当前可执行文件同目录的 `berth-pty[.exe]`
  - `berthd::holder_exe::install(src: &Path, data_dir: &Path) -> io::Result<PathBuf>`：读 src 内容求 FNV-1a 64 哈希，复制到 `data_dir/holders/<16 位十六进制>/berth-pty[.exe]`（已存在且大小相同则跳过；先写临时文件再改名；Unix 设 0755）

- [ ] **Step 1: 写失败的测试** `crates/berthd/tests/paths.rs`：

```rust
use berthd::holder_exe::install;
use berthd::ids::{new_instance_id, new_pane_id};
use berthd::paths::Paths;

fn temp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("berthd-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn ids_are_short_and_distinct() {
    let a = new_pane_id();
    let b = new_pane_id();
    assert_eq!(a.len(), 8);
    assert!(a.chars().all(|c| "0123456789abcdefghjkmnpqrstvwxyz".contains(c)), "{a}");
    assert_ne!(a, b);
    assert_eq!(new_instance_id().len(), 16);
}

#[test]
fn holder_ids_carry_the_run_dir_tag() {
    let p = Paths { run_dir: temp("run-a"), data_dir: temp("data-a") };
    let q = Paths { run_dir: temp("run-b"), data_dir: temp("data-a") };
    assert_eq!(p.tag().len(), 8);
    assert_ne!(p.tag(), q.tag());
    assert_eq!(p.holder_id("abc12345"), format!("berthd-{}-abc12345", p.tag()));
}

#[test]
fn install_copies_once_per_content() {
    let data = temp("data-install");
    let src_dir = temp("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    let src = src_dir.join("berth-pty");
    std::fs::write(&src, b"v1").unwrap();
    let a = install(&src, &data).unwrap();
    assert!(a.starts_with(data.join("holders")));
    assert_eq!(std::fs::read(&a).unwrap(), b"v1");
    assert_eq!(install(&src, &data).unwrap(), a);
    std::fs::write(&src, b"v2").unwrap();
    let b = install(&src, &data).unwrap();
    assert_ne!(a, b, "new content goes to a new directory; the old copy stays for old panes");
    assert_eq!(std::fs::read(&a).unwrap(), b"v1");
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berthd --test paths`
Expected: 编译失败（`berthd` 不存在）。

- [ ] **Step 3: 实现** 上述三个模块；`Cargo.toml` 依赖 `term-proto`、`berth-pty`、`berth-session`、`term-core`（path）与 `tokio`、`interprocess`、`rusqlite`、`thiserror`、`log`、`env_logger`（workspace）；`[[bin]] name = "berthd"` 先放一个只打印用法的 `src/main.rs`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berthd --test paths`
Expected: 3 个测试通过。

- [ ] **Step 5: 提交**

```bash
git add Cargo.toml Cargo.lock crates/berthd
git commit -m "feat(berthd): crate 骨架、路径、id 与持有进程版本化安装"
```

---

### Task 2: 状态机与补丁环形缓冲

**Files:**
- Create: `crates/berthd/src/state.rs`
- Test: `crates/berthd/tests/state.rs`

**Interfaces:**
- Consumes: `term_proto::msg::{PaneState, StatePatch, StateOp, state_op, Snapshot, Resume}`
- Produces（`berthd::state`）：
  - `#[derive(Clone, Debug, PartialEq)] pub struct PaneRec { pub id: String, pub holder: String, pub argv: Vec<String>, pub cwd: String, pub created_unix_ms: u64, pub cols: u16, pub rows: u16, pub title: String, pub exit_code: Option<i32>, pub alive: bool, pub attached: bool, pub size_owner: Option<u64> }`（前 5 个字段是持久层，其余易失）
  - `#[derive(Clone, Debug, PartialEq, Eq)] pub struct DurablePane { pub id: String, pub holder: String, pub argv: Vec<String>, pub cwd: String, pub created_unix_ms: u64 }`
  - `PaneRec::durable(&self) -> DurablePane`、`PaneRec::to_proto(&self) -> PaneState`、`PaneRec::from_durable(d: DurablePane) -> PaneRec`（易失字段取默认，`alive = false`）
  - `pub enum Persist { None, Save(DurablePane), Delete(String) }`
  - `pub struct Change { pub patch: StatePatch, pub persist: Persist }`
  - `pub enum CatchUp { Patches(Vec<StatePatch>), Snapshot(Snapshot) }`
  - `pub enum FindError { NotFound, Ambiguous(Vec<String>) }`
  - `pub struct State`：`new(instance: String, ring_cap: usize) -> State`、`instance(&self) -> &str`、`epoch(&self) -> u64`、`pane(&self, id: &str) -> Option<&PaneRec>`、`panes(&self) -> impl Iterator<Item = &PaneRec>`、`find(&self, id_or_prefix: &str) -> Result<String, FindError>`（完整 id 或唯一前缀）、`upsert(&mut self, rec: PaneRec) -> Option<Change>`（与现值相同返回 None，不占 epoch）、`remove(&mut self, id: &str) -> Option<Change>`、`snapshot(&self) -> Snapshot`、`catch_up(&self, resume: Option<&Resume>) -> CatchUp`
  - `upsert` 的 `persist`：新 pane 或持久字段变了 → `Save`；只有易失字段变了 → `None`。`remove` → `Delete(id)`

- [ ] **Step 1: 写失败的测试** `crates/berthd/tests/state.rs`：

```rust
use berthd::state::*;
use term_proto::msg::{state_op, Resume};

fn rec(id: &str) -> PaneRec {
    PaneRec {
        id: id.into(), holder: format!("berthd-x-{id}"), argv: vec!["sh".into()], cwd: "/tmp".into(),
        created_unix_ms: 1, cols: 80, rows: 24, title: String::new(), exit_code: None,
        alive: true, attached: false, size_owner: None,
    }
}

#[test]
fn each_change_bumps_epoch_and_yields_a_patch() {
    let mut s = State::new("i1".into(), 16);
    let c = s.upsert(rec("aaaa1111")).unwrap();
    assert_eq!((s.epoch(), c.patch.epoch), (1, 1));
    assert!(matches!(c.persist, Persist::Save(ref d) if d.id == "aaaa1111"));
    assert!(matches!(c.patch.ops[0].op, Some(state_op::Op::UpsertPane(ref p)) if p.id == "aaaa1111"));
    assert!(s.upsert(rec("aaaa1111")).is_none(), "no-op does not take an epoch");
    assert_eq!(s.epoch(), 1);
}

#[test]
fn volatile_changes_are_not_persisted() {
    let mut s = State::new("i1".into(), 16);
    s.upsert(rec("aaaa1111"));
    let mut r = rec("aaaa1111");
    r.title = "vim".into();
    r.cols = 120;
    let c = s.upsert(r).unwrap();
    assert!(matches!(c.persist, Persist::None));
    assert_eq!(s.epoch(), 2);
}

#[test]
fn remove_deletes_and_patches() {
    let mut s = State::new("i1".into(), 16);
    s.upsert(rec("aaaa1111"));
    let c = s.remove("aaaa1111").unwrap();
    assert!(matches!(c.persist, Persist::Delete(ref id) if id == "aaaa1111"));
    assert!(s.remove("aaaa1111").is_none());
}

#[test]
fn catch_up_replays_or_snapshots() {
    let mut s = State::new("i1".into(), 3);
    for id in ["a0000001", "a0000002", "a0000003", "a0000004", "a0000005"] {
        s.upsert(rec(id));
    }
    // 环形缓冲保留 epoch 3..=5
    match s.catch_up(Some(&Resume { instance: "i1".into(), epoch: 3 })) {
        CatchUp::Patches(p) => assert_eq!(p.iter().map(|p| p.epoch).collect::<Vec<_>>(), vec![4, 5]),
        CatchUp::Snapshot(_) => panic!("expected patches"),
    }
    assert!(matches!(s.catch_up(Some(&Resume { instance: "i1".into(), epoch: 1 })), CatchUp::Snapshot(_)));
    assert!(matches!(s.catch_up(Some(&Resume { instance: "other".into(), epoch: 4 })), CatchUp::Snapshot(_)));
    assert!(matches!(s.catch_up(None), CatchUp::Snapshot(ref snap) if snap.panes.len() == 5 && snap.epoch == 5));
    match s.catch_up(Some(&Resume { instance: "i1".into(), epoch: 5 })) {
        CatchUp::Patches(p) => assert!(p.is_empty()),
        CatchUp::Snapshot(_) => panic!("up to date"),
    }
}

#[test]
fn find_by_unique_prefix() {
    let mut s = State::new("i1".into(), 16);
    s.upsert(rec("abcd1111"));
    s.upsert(rec("abce2222"));
    assert_eq!(s.find("abcd").ok(), Some("abcd1111".to_string()));
    assert!(matches!(s.find("abc"), Err(FindError::Ambiguous(ref v)) if v.len() == 2));
    assert!(matches!(s.find("zzz"), Err(FindError::NotFound)));
    assert_eq!(s.find("abce2222").ok(), Some("abce2222".to_string()));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berthd --test state`
Expected: 编译失败（`state` 模块不存在）。

- [ ] **Step 3: 实现** `src/state.rs`。panes 用 `BTreeMap<String, PaneRec>`（`snapshot` 的顺序因此稳定）；环形缓冲用 `VecDeque<StatePatch>`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berthd --test state`
Expected: 5 个测试通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd
git commit -m "feat(berthd): 单写者状态、补丁环形缓冲与追平决策"
```

---

### Task 3: SQLite 持久化

**Files:**
- Create: `crates/berthd/src/store.rs`
- Test: `crates/berthd/tests/store.rs`

**Interfaces:**
- Consumes: Task 2 的 `DurablePane`、`Persist`
- Produces（`berthd::store`）：
  - `pub struct Store`；`Store::open(path: &Path) -> Result<Store, StoreError>`（建表、`PRAGMA journal_mode=WAL`、`meta` 表写 `schema_version = 1`；版本更高时拒绝打开）
  - `Store::apply(&mut self, p: &Persist) -> Result<(), StoreError>`（`None` 什么也不做）
  - `Store::load(&self) -> Result<Vec<DurablePane>, StoreError>`（按 `created_unix_ms`、id 排序）
  - `#[derive(Debug, thiserror::Error)] pub enum StoreError { Sqlite(#[from] rusqlite::Error), Newer(i64), Corrupt(String) }`
  - 表 `panes(id TEXT PRIMARY KEY, holder TEXT NOT NULL, argv TEXT NOT NULL, cwd TEXT NOT NULL, created_unix_ms INTEGER NOT NULL)`；argv 存为以 `\0` 分隔的文本（不引入 JSON 依赖）；读出的 schema 版本不是数字时 `Corrupt`

- [ ] **Step 1: 写失败的测试** `crates/berthd/tests/store.rs`：

```rust
use berthd::state::{DurablePane, Persist};
use berthd::store::Store;

fn pane(id: &str, t: u64) -> DurablePane {
    DurablePane { id: id.into(), holder: format!("h-{id}"), argv: vec!["sh".into(), "-c".into(), "echo a b".into()], cwd: "/tmp/x y".into(), created_unix_ms: t }
}

#[test]
fn save_load_delete_survive_reopen() {
    let dir = std::env::temp_dir().join(format!("berthd-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("t.sqlite3");
    {
        let mut s = Store::open(&db).unwrap();
        s.apply(&Persist::Save(pane("b", 2))).unwrap();
        s.apply(&Persist::Save(pane("a", 1))).unwrap();
        s.apply(&Persist::Save(DurablePane { cwd: "/new".into(), ..pane("b", 2) })).unwrap();
        s.apply(&Persist::None).unwrap();
    }
    let mut s = Store::open(&db).unwrap();
    let all = s.load().unwrap();
    assert_eq!(all, vec![pane("a", 1), DurablePane { cwd: "/new".into(), ..pane("b", 2) }]);
    s.apply(&Persist::Delete("a".into())).unwrap();
    assert_eq!(s.load().unwrap().len(), 1);
}

#[test]
fn newer_schema_is_refused() {
    let dir = std::env::temp_dir().join(format!("berthd-store-new-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("t.sqlite3");
    drop(Store::open(&db).unwrap());
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute("UPDATE meta SET value = '99' WHERE key = 'schema_version'", []).unwrap();
    drop(c);
    assert!(Store::open(&db).is_err());
}
```

（测试直接用 `rusqlite`：`crates/berthd/Cargo.toml` 的 `[dev-dependencies]` 加 `rusqlite.workspace = true`。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berthd --test store`
Expected: 编译失败（`store` 不存在）。

- [ ] **Step 3: 实现** `src/store.rs`。`Save` 用 `INSERT ... ON CONFLICT(id) DO UPDATE`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berthd --test store`
Expected: 2 个测试通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd
git commit -m "feat(berthd): pane 记录的 SQLite 持久化"
```

---

### Task 4: pane 运行时

**Files:**
- Create: `crates/berthd/src/pane.rs`
- Test: `crates/berthd/tests/pane.rs`

**Interfaces:**
- Consumes: `berth_pty::client::{PtyHolder, HolderEvent, HolderInfo, spawn_holder}`、`berth_pty::spawn::SpawnSpec`、`berth_pty::protocol::RESUME_OLDEST`、`berth_session::gate::ReplyGate`、`term_core::{Terminal, TermEngine, TermEvent}`；Task 1 的 `Paths`、`holder_exe`
- Produces（`berthd::pane`）：
  - `#[derive(Debug)] pub enum PaneEvent { Output { offset: u64, bytes: Vec<u8> }, Exited(i32), Lost(String) }`
  - `pub struct PaneSpawn { pub argv: Vec<OsString>, pub cwd: PathBuf, pub env: Vec<(OsString, OsString)>, pub cols: u16, pub rows: u16 }`
  - `pub fn build_env(requested: Vec<(OsString, OsString)>, pane_id: &str) -> Vec<(OsString, OsString)>`：为空时取 `SpawnSpec::current_env()`；去掉 `TERM`、`COLORTERM`、`BERTH_PANE_ID` 后追加 `TERM=xterm-256color`、`COLORTERM=truecolor`、`BERTH_PANE_ID=<pane_id>`
  - `pub fn spawn(paths: &Paths, pane_id: &str, s: PaneSpawn) -> Result<(), String>`：`holder_exe::install(source()?)`，`spawn_holder` 后 `detach()`（阻塞，调用方放进 `spawn_blocking`）
  - `pub struct PaneIo`：`connect(socket: &str, timeout: Duration, events: impl Fn(PaneEvent) + Send + 'static) -> Result<(HolderInfo, PaneIo), String>`（`connect_with_retry(socket, RESUME_OLDEST, timeout)`；起读线程，把 `HolderEvent::Output` / `Exited` / `Error` / `Detached` / 读错误转成 `PaneEvent` 调 `events`，`Exited`、`Lost` 后线程结束；起写线程）、`write(&self, bytes: Vec<u8>)`、`resize(&self, cols: u16, rows: u16)`、`kill(&self, grace: Duration)`（全部非阻塞：送进写线程的通道）。丢弃 `PaneIo` 时写线程丢弃 `HolderInput`（发 `Bye`，持有进程继续运行）
  - `pub struct PaneTerm { pub term: Terminal, gate: ReplyGate }`：`new(info: &HolderInfo) -> PaneTerm`（终端尺寸取 `info.cols/rows`）、`feed(&mut self, offset: u64, bytes: &[u8]) -> (Vec<u8>, Vec<TermEvent>)`（返回要写回 PTY 的应答与事件）、`capture(&self, lines: u32) -> String`（当前屏幕逐行文本，去掉行尾空白与末尾空行；`lines > 0` 时只取最后 `lines` 行）

- [ ] **Step 1: 写失败的测试** `crates/berthd/tests/pane.rs`（集成：需要先 `cargo build -p berth-pty`；测试里 `std::env::set_var("BERTH_PTY_EXE", berth_session::locate::holder_exe().unwrap())` 一次）：

```rust
// 共用：临时 Paths、等事件的辅助函数 recv_until(rx, pred, 10s)。
#[test]
fn spawned_shell_output_reaches_the_terminal() {
    // spawn 运行 `sh -c 'printf hello; sleep 30'`（Windows：`cmd /c "echo hello & ping -n 30 127.0.0.1 >nul"`）
    // PaneIo::connect，PaneTerm::new，把 Output 喂进 PaneTerm，直到 capture(0) 含 "hello"
}

#[test]
fn input_is_written_to_the_pty() {
    // spawn `cat`（Windows：`cmd /q`），write(b"ping-input\r".to_vec())，直到 capture 含 "ping-input"
}

#[test]
fn history_replay_does_not_answer_queries() {
    // spawn `sh -c 'printf "\033[6n"; sleep 30'`（仅 Unix），等 300 ms 让查询进入持有进程缓冲；
    // 第一次连接后立刻丢弃（不喂终端），第二次 connect：把 Output 喂进 PaneTerm::new(&info)，
    // 断言 feed 对 offset < info.history_end 的字节返回的应答为空
}

#[test]
fn env_overrides_term_and_sets_pane_id() {
    let env = berthd::pane::build_env(vec![("TERM".into(), "dumb".into()), ("FOO".into(), "1".into())], "abcd1234");
    let get = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
    assert_eq!(get("TERM"), Some("xterm-256color".into()));
    assert_eq!(get("COLORTERM"), Some("truecolor".into()));
    assert_eq!(get("BERTH_PANE_ID"), Some("abcd1234".into()));
    assert_eq!(get("FOO"), Some("1".into()));
    assert_eq!(env.iter().filter(|(k, _)| k == "TERM").count(), 1);
}

#[test]
fn dropping_paneio_leaves_the_shell_running() {
    // spawn `sh -c 'while :; do printf x; sleep 0.1; done'`，connect 后 drop(PaneIo)，
    // 再 connect 一次：仍能收到新的 Output（offset 大于第一次见到的）
}
```

（`#[cfg(unix)]` 标注 `history_replay_does_not_answer_queries`；其余三平台跑。每个测试结束时用 `PaneIo::kill(Duration::from_secs(1))` 清理。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty && cargo test -p berthd --test pane`
Expected: 编译失败（`pane` 不存在）。

- [ ] **Step 3: 实现** `src/pane.rs`。写线程用 `std::sync::mpsc::Receiver<WriteOp>`（`Input(Vec<u8>)`、`Resize(u16, u16)`、`Kill(Duration)`），通道关闭时结束并丢弃 `HolderInput`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo build -p berth-pty && cargo test -p berthd --test pane`
Expected: 5 个测试通过（Windows 上 4 个）。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd
git commit -m "feat(berthd): pane 运行时：拉起、连接、读写线程与终端"
```

---

### Task 5: daemon actor 与 IPC 服务

**Files:**
- Create: `crates/berthd/src/daemon.rs`（actor）、`crates/berthd/src/server.rs`（监听与连接）、`crates/berthd/src/client.rs`（阻塞客户端，测试与计划 4 的 CLI 用）
- Modify: `crates/term-proto/src/msg.rs`（`command_envelope::Command` 追加 `StopDaemon(StopDaemon {})`，oneof 标签 14）、`crates/term-proto/src/samples.rs`（`all()` = `v1()` 加 `"Command.StopDaemon"` 样本；`v1()` 不动）、`crates/term-proto/schema/baseline.txt`（重新生成，只新增行）
- Test: `crates/berthd/tests/server.rs`

**Interfaces:**
- Consumes: Task 2–4；term-proto 全部；`interprocess::local_socket::tokio`
- Produces：
  - `berthd::server::serve(paths: Paths, opts: ServeOptions) -> impl Future<Output = Result<(), DaemonError>>`；`pub struct ServeOptions { pub ring_cap: usize }`（默认 4096）。`serve` 依次：`paths.ensure()`、取单实例锁（Task 6）、打开 `Store`、恢复 pane（Task 6）、监听 `daemon_socket()`，直到收到 `StopDaemon`
  - `berthd::client::Client`（阻塞）：`connect(paths: &Paths, kind: ClientKind) -> Result<Client, ClientError>`（发 `Hello`，读 `HelloAck`——`rejected` 非空返回错误——再读 `Snapshot`）、`snapshot(&self) -> &Snapshot`、`command(&mut self, cmd: command_envelope::Command) -> Result<CommandReply, ClientError>`（中途收到的 `StatePatch` 应用到本地快照）、`capture(&mut self, pane: &str, lines: u32) -> Result<String, ClientError>`、`input(&mut self, pane: &str, ev: pane_input::Event) -> Result<(), ClientError>`、`resize(&mut self, pane: &str, cols: u16, rows: u16) -> Result<(), ClientError>`、`into_stream(self) -> FrameStream<...>`（计划 4 的 attach 接管连接）
  - 握手：`check_version` 失败 → `HelloAck { rejected }` 后关闭；成功 → `HelloAck { instance, epoch, daemon_version, proto_minor }`，随后按 `State::catch_up` 发一个 `Snapshot` 或若干 `StatePatch`
  - 命令语义（规格 5.3、5.8）：
    - `NewPane`：argv 空 → `berth_session::locate::default_shell()`；cwd 空 → `HOME`（Windows `USERPROFILE`）；cols/rows 为 0 → 80×24；`env` 经 `build_env`；`spawn` 与 `connect` 在 `spawn_blocking` 里做；成功后 upsert（`alive = true`）+ 持久化 + `Ack { pane }`；失败 `Rejected { SpawnFailed, message }`
    - `ClosePane`：pane 已退出（`alive == false`）→ 立即 remove；否则 `kill(grace)`（`grace_ms` 为 0 时 2000），收到 `Exited` / `Lost` 时 remove。立即回 `Ack`
    - `SetTitle`：易失 upsert；`ClaimSizeOwner`：`size_owner = 连接 id`
    - `StopDaemon`：回 `Ack`，所有连接发 `Bye`，丢弃所有 `PaneIo`（持有进程继续运行），`serve` 返回 `Ok`
    - `command == None` → `Rejected { Unsupported }`；找不到 pane → `Rejected { NotFound }`（支持唯一前缀；歧义 → `Invalid`，message 列出候选）
  - 数据流：`PaneInput` 的 `Text` / `Raw` 直接写入；`Key` 转成 `term_core::keys::KeyEvent` 后 `term.encode_key`；已退出的 pane 忽略。`PaneResize`：终端与持有进程一起改，易失 upsert 尺寸
  - pane 输出：`PaneTerm::feed` 的应答写回；`TermEvent::Title` → 易失 upsert 标题；`Exited(code)` → `alive = false`、`exit_code`；`Lost` → `alive = false`
  - 每个 `Change` 的补丁广播给所有已完成握手的连接；`Persist` 交给 `Store`（写盘失败记日志，不让 daemon 退出）
  - `Ping` → `Pong`；`Bye` 或读到 EOF → 清理该连接
  - 未知或保留种类的帧跳过并记 `debug` 日志（docs/08 第 1.1 节；计划 1 审查推迟项）

- [ ] **Step 1: 写失败的测试** `crates/berthd/tests/server.rs`（在测试进程里用 `std::thread` 起一个 tokio 运行时跑 `serve`，临时 `Paths`；`BERTH_PTY_EXE` 同 Task 4）：

```rust
// 测试名与断言（实现方补齐辅助函数）：
#[test] fn hello_gets_ack_then_snapshot()            // Client::connect 成功，snapshot.panes 为空，instance 非空
#[test] fn major_version_mismatch_is_refused()      // 手工发 Hello{proto_major: 99}，收到 HelloAck.rejected 非空，随后连接关闭
#[test] fn new_pane_capture_close()                 // NewPane(sh -c 'echo ready; sleep 30') → Ack.pane 非空；capture 直到含 "ready"；
                                                    // ClosePane → 最终快照里没有该 pane
#[test] fn patches_reach_other_clients()            // 两个 Client；A 发 NewPane；B 随后 capture 前能在 snapshot 里看到该 pane（B 读到 StatePatch）
#[test] fn unknown_command_is_unsupported()         // 发 CommandEnvelope{command: None} → Rejected{reason: Unsupported}
#[test] fn pane_prefix_lookup()                     // 用 pane id 的前 4 个字符 capture 成功；用 "zzzz" → NotFound
#[test] fn client_disconnect_mid_command()          // 发 NewPane 后不读回复直接 drop 连接；新连接的快照里有这个 pane（alive），daemon 仍在服务
#[test] fn close_dead_pane_removes_it()             // NewPane(sh -c 'exit 3') → 等快照里 alive == false 且 exit_code == Some(3)；ClosePane → 很快消失
#[test] fn stop_daemon_leaves_holders_running()     // NewPane(sh -c 'sleep 30') → StopDaemon → serve 返回 Ok；该 pane 的持有进程 socket 仍可连（PtyHolder::connect 成功）
```

（Windows 上把 `sh -c '...'` 换成等价的 `cmd /c ...`；`sleep 30` 用 `ping -n 30 127.0.0.1 >nul`。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty && cargo test -p berthd --test server`
Expected: 编译失败（`server`、`client` 不存在）。

- [ ] **Step 3: 实现** actor：`tokio::sync::mpsc::UnboundedReceiver<ToDaemon>` 单任务循环；连接任务读帧（`FrameReader` + `AsyncReadExt::read`）后发 `ToDaemon`，写端从各自的 `mpsc::UnboundedReceiver<Frame>` 取帧写出；pane 读线程的回调用 `UnboundedSender::send(ToDaemon::Pane { id, ev })`。term-proto 加 `StopDaemon` 后运行 `BERTH_UPDATE_SCHEMA=1 cargo test -p term-proto --test compat`，确认 `baseline.txt` 只有新增行（`git diff` 无 `-` 行）。

- [ ] **Step 4: 运行确认通过**

Run: `cargo build -p berth-pty && cargo test -p berthd --test server && cargo test -p term-proto`
Expected: server 9 个测试通过；term-proto 全绿（golden v1 不变）。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd crates/term-proto
git commit -m "feat(berthd): actor、IPC 服务、命令与阻塞客户端；协议加 StopDaemon"
```

---

### Task 6: 单实例、启动恢复与可执行文件

**Files:**
- Create: `crates/berthd/src/recover.rs`、`crates/berthd/src/lock.rs`
- Modify: `crates/berthd/src/main.rs`、`src/server.rs`
- Test: `crates/berthd/tests/recover.rs`

**Interfaces:**
- Consumes: Task 1–5
- Produces：
  - `berthd::lock::InstanceLock::acquire(paths: &Paths) -> Result<InstanceLock, DaemonError>`：`File::try_lock()` 锁 `lock_file()`；已被锁 → `DaemonError::AlreadyRunning`；锁随 `InstanceLock` 丢弃释放（进程被杀时由系统释放）
  - `berthd::recover::recover(paths: &Paths, records: Vec<DurablePane>, sink: &dyn Fn(&str) -> Box<dyn Fn(PaneEvent) + Send>) -> Vec<RecoveredPane>`；`pub struct RecoveredPane { pub rec: PaneRec, pub live: Option<(HolderInfo, PaneIo)>, pub adopted: bool }`。对每条记录 `PaneIo::connect(holder_socket, 2 s, sink(id))`：成功 → `live = Some`、`rec.alive = true`、尺寸取 `HolderInfo`（daemon 随后用 `PaneTerm::new(&info)` 建终端，历史经 `ReplyGate` 重放）；失败 → `live = None`、`alive = false`。Unix 另扫 `run_dir` 下 `berthd-<tag>-*.sock` 中不在记录里的，连得上就补一条（argv 空、cwd 空、`created_unix_ms` 取当前时间、`adopted = true`，daemon 随后持久化）
  - `berthd` 可执行文件：`berthd [--foreground]`（S1 计划 4 加脱离）；`DaemonError::AlreadyRunning` → 退出码 3 并打印「berthd 已在运行」；其他错误退出码 1；`StopDaemon` 后退出码 0。日志用 `env_logger`（`RUST_LOG` 缺省 `info`）

- [ ] **Step 1: 写失败的测试** `crates/berthd/tests/recover.rs`（用 `env!("CARGO_BIN_EXE_berthd")` 起真实 daemon 进程，临时 `BERTH_RUN_DIR` / `BERTH_DATA_DIR`）：

```rust
#[test] fn daemon_restart_keeps_panes_and_processes()
// 起 berthd → NewPane(Unix: sh -c 'i=0; while :; do echo tick$i; i=$((i+1)); sleep 0.2; done'；
//   Windows: cmd /c "for /l %i in (0,1,100000) do @(echo tick%i & ping -n 1 -w 200 127.0.0.1 >nul)")
// → capture 直到含 "tick3" → child.kill()（Unix SIGKILL / Windows TerminateProcess）并 wait
// → 再起 berthd → Client::connect 成功且 snapshot 里有同一个 pane id、alive == true
// → capture 直到出现一个比杀掉前见过的最大 tick 更大的编号（进程一直在跑）
// → ClosePane，StopDaemon

#[test] fn dead_holder_is_kept_as_exited()
// 起 berthd → NewPane(sh -c 'sleep 1')（Windows: ping -n 2）→ StopDaemon → 等 3 秒（shell 退出，持有进程交付不出 Exited，
//   但因无客户端会 linger；用 PtyHolder::connect + kill_tree 结束它，确保它真的不在了）
// → 再起 berthd → snapshot 里该 pane alive == false；daemon 正常服务（NewPane 仍可用）

#[test] fn second_daemon_exits()
// 起 berthd → 等 socket 就绪 → 再起一个 berthd：3 秒内以退出码 3 结束；第一个仍可连接

#[cfg(unix)]
#[test] fn unrecorded_holder_with_our_prefix_is_adopted()
// 直接用 berth_pty::client::spawn_holder 以 paths.holder_socket("orphan01") 起一个持有进程（不经 daemon）→ 起 berthd
// → snapshot 里出现 id "orphan01" 且 alive == true；另一个前缀为 "berth-spike-1" 的持有进程不出现
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty -p berthd && cargo test -p berthd --test recover`
Expected: 失败（`recover`、`lock` 不存在，或可执行文件只打印用法）。

- [ ] **Step 3: 实现** 两个模块与 `main.rs`；`serve` 在监听前调用 `InstanceLock::acquire` 与 `recover`。测试里起 daemon 的辅助函数等 `daemon_socket()` 可连（最多 10 秒）。

- [ ] **Step 4: 运行确认通过**

Run: `cargo build -p berth-pty -p berthd && cargo test -p berthd`
Expected: berthd 全部测试通过（recover 4 个，Windows 上 3 个）。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd
git commit -m "feat(berthd): 单实例锁、启动恢复与 berthd 可执行文件"
```

---

### Task 7: CI 与文档

**Files:**
- Modify: `.github/workflows/ci.yml`（`Build berth-pty` 步骤改为 `cargo build -p berth-pty -p berthd --locked`）、`docs/03-daemon.md`（第 1 节加「S1 实现状态」：生命周期、pane 记录、恢复流程的实际形态与规格 5.3 的出处）

- [ ] **Step 1: 全量验证**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings && cargo deny check bans`
Expected: 全部通过，无警告；`cargo deny` 接受 tokio、rusqlite（bundled 的 `libsqlite3-sys`）。

- [ ] **Step 2: 本机冒烟**

Run: `BERTH_RUN_DIR=$TMPDIR/bd-run BERTH_DATA_DIR=$TMPDIR/bd-data ./target/debug/berthd --foreground &`，然后 `kill -9 %1`，再启动一次，`ls $TMPDIR/bd-run`。
Expected: 第二次启动成功（锁随进程释放），运行目录里有 `berthd.sock`；最后 `kill %1`。

- [ ] **Step 3: 提交并跑 CI**

```bash
git add .github/workflows/ci.yml docs/03-daemon.md
git commit -m "ci: 构建 berthd；docs/03 记录 S1 daemon 的实际形态"
git push && gh workflow run ci --ref main
```

Expected: 四个作业全绿；`daemon_restart_keeps_panes_and_processes` 在三个平台都通过。

---

## 计划 2 完成标准

- `cargo test -p berthd` 三平台全绿：路径 3、状态 5、存储 2、pane 5（Windows 4）、服务 9、恢复 4（Windows 3）。
- 自动化测试证明：杀掉 daemon（SIGKILL / TerminateProcess）后重启，pane 与其中的进程都还在，输出持续。
- 输入、尺寸、标题、输出从不进入 SQLite（`volatile_changes_are_not_persisted` 与 `Persist` 的类型约束）。
