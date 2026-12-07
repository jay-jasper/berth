# P0a 计划 4：输入法、终端会话与验收 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把 berth-app 的两栏从「本地回显」接成真正的终端：每栏经 `berth-pty` 持有进程跑一个 shell（关掉 berth-app 再打开能重连并补回输出），term-core 解析输出、渲染器画出来；三平台输入法（macOS 完整、Windows IMM32 与 Linux GTK IM 最小）把预编辑画在光标处、把提交的文字写进 PTY；加上按键到上屏的延迟埋点与 macOS 最小无障碍；最后按 docs/12 第 2 节做 macOS 验收，定稿 `docs/spike-report.md` 并列出 S1 要冻结的接口。

**Architecture:** 新 crate `berth-session` 是「一个 pane 的终端会话」，不含界面：持有 term-core 的 `Terminal` 与 `berth-pty` 的连接，负责启动或重连持有进程、把持有进程的输出喂给终端（重放的历史字节产生的查询应答**不**写回）、把按键 / 文字编码后写进 PTY、同步尺寸。读连接是一个后台线程，事件经通道交给 UI 线程，UI 线程由 `berth_shell::nsh::post_ui` 唤醒后取出事件、喂终端、要求重画。输入法在各宿主视图里实现，经 `InputHandler` 新增的 `preedit` 回调把预编辑交给应用；预编辑由渲染器作为覆盖层画在光标处，不进 term-core、不进 PTY（docs/07 第 1 节规则 3）。

**Tech Stack:** Rust 1.100.0；计划 1–3 已有的全部 crate；objc2-app-kit 0.3.2（`NSTextInputClient`、`NSTextInputContext`、`NSAccessibility`）；windows-sys 0.61（`Win32_UI_Input_Ime`）；gtk4 0.11（`IMMulticontext`，经 `nsh_platform_linux::gtk4`）。

**Spec:** [docs/superpowers/specs/2026-12-06-berth-plan-and-p0a-spike-design.md](../specs/2026-12-06-berth-plan-and-p0a-spike-design.md)（下称「规格」）第 2.1 目标 3、4、6，2.4 持有进程的行为要求，2.5 M2 / M3，2.7，2.8 G2 出口标准。设计依据：[docs/07](../../07-input-ime-a11y.md)（输入模型、三平台 IME、无障碍）、[docs/12](../../12-roadmap.md) 第 2 节（验收清单）、[docs/05](../../05-renderer.md) 第 7 节（延迟口径）。执行者需要同时读规格与本计划。

**与其他计划的关系：** 依赖计划 1（term-core、`berth-pty`，全部已完成）、计划 2（宿主视图、`NshShellHost`）、计划 3（`Renderer`、字体后端）。计划 1 的 Task 10（agent 信号调研）、Task 11（nsh 许可证入档）与计划 2 的 Task 8（Windows / Linux 虚拟机检查）是独立的人工任务，不在本计划内；本计划的 Task 9 定稿 spike-report 时把它们的状态如实写进去。

## Global Constraints

- 工具链 `1.100.0`，edition 2024；新 crate `publish.workspace = true`、`[lints] workspace = true`；新增 workspace 依赖由第一个用到它的 Task 追加。
- 依赖边界不变：不引入第三方终端 / UI 库与文字栈；`berth-session` 只依赖 `term-core` 与 `berth-pty`，不依赖任何界面 crate（S1 的 daemon 直接复用它）。
- 持有进程协议 v0 的约定（规格 2.4）：**重放的历史字节（偏移小于 `HolderInfo::history_end`）产生的终端应答一律丢弃**；输出事件的偏移出现缺口时照常喂入（缓冲已覆盖的部分无法补回），并记一条日志。
- 预编辑只在客户端画，不进 term-core、不写 PTY；组合期间回车、退格、空格、方向键归输入法，外壳快捷键不触发（docs/07 第 1 节规则 3、5）。
- 「未在 Windows / Linux 上运行，以 CI 为准」的步骤按调研写成；输入法的实际效果在虚拟机里人工验证（计划 2 Task 8 一并做），CI 只证明能编译、冒烟能跑。
- CI 只手动触发：`gh workflow run ci --ref <分支>`；合并前手动跑一次且三平台全绿。
- 依赖库的签名以锁定版本的源码为准；与本计划不一致时按源码调整，行为与测试不变。

## Review Focus

规格隐含、各 Task 的测试最容易漏掉的五类情形（从最可能起），每条都已在负责它的 Task 里加了测试：

1. **重连后重放历史**：历史里有 `ESC [ 6 n`（DSR）、`ESC [ c`（DA）这类查询。预期不把应答写回 PTY（当初的终端已经应答过），实时输出里的查询照常应答。→ Task 1 `history_queries_are_not_answered`、`live_queries_are_answered`；Task 2 `reconnect_replays_without_answering_again`。
2. **shell 退出或持有进程消失**：用户在 shell 里输入 `exit`，或持有进程被杀。预期 pane 显示退出码、不 panic、不再写 PTY；按回车重新启动一个 shell。→ Task 2 `exited_shell_reports_its_code`、`input_after_exit_is_ignored`；Task 7 人工项。
3. **输入法组合中的按键**：组合中按回车 / 退格 / 方向键 / Cmd+K。预期全部交给输入法，不写 PTY、不触发外壳快捷键；组合结束后的提交文字整段写入 PTY（UTF-8，不经键盘编码）。→ Task 3 `composing_keys_go_to_the_ime`、`committed_text_is_written_verbatim`。
4. **预编辑跨行或贴近右边界**：光标在最后一列时开始组合，或预编辑比剩余列宽。预期覆盖层被裁在行内、不越界、不画到下一栏。→ Task 4 `preedit_is_clipped_at_the_right_edge`、`wide_preedit_chars_take_two_cells`。
5. **启动时找不到 `berth-pty` 或 shell**：只用 `cargo run -p berth-app` 而没构建 `berth-pty`，或 `$SHELL` 指向不存在的程序。预期侧栏显示原因（含要执行的命令），不 panic。→ Task 2 `missing_holder_exe_is_reported`、`missing_shell_is_reported`。

---

## 文件结构

```text
crates/berth-session/                 # 新：一个 pane 的终端会话（不含界面）
  Cargo.toml
  src/lib.rs
  src/gate.rs                         # ReplyGate：历史与实时输出的应答取舍（Task 1）
  src/latency.rs                      # 按键到上屏的延迟统计（Task 1）
  src/session.rs                      # Session：启动 / 重连持有进程、喂终端、写输入、尺寸、退出（Task 2）
  src/locate.rs                       # 找 berth-pty 可执行文件与默认 shell（Task 2）
  tests/gate.rs tests/latency.rs tests/session.rs tests/locate.rs
crates/berth-shell/src/keys.rs        # 追加 ime_route（Task 3）
crates/berth-shell/src/host.rs        # InputHandler 追加 preedit（Task 3）
crates/berth-render/src/batch.rs      # 追加 PreeditOverlay（Task 4）
crates/berth-render/src/renderer.rs   # render 接受覆盖层（Task 4）
crates/berth-host-macos/src/view.rs   # NSTextInputClient、无障碍（Task 5）
crates/berth-host-windows/src/window.rs # IMM32（Task 6）
crates/berth-host-linux/src/widget.rs # GtkIMMulticontext（Task 6）
crates/berth-app/src/spike.rs         # 两栏接 Session（Task 7）
crates/berth-app/src/input.rs         # Option 当 Alt（Task 3）
.github/workflows/ci.yml              # 冒烟前构建 berth-pty（Task 7）
docs/spike-report.md docs/06 docs/12  # 定稿（Task 9）
```

---

### Task 1: `berth-session` 骨架：应答取舍与延迟统计

**Files:**
- Create: `crates/berth-session/Cargo.toml`、`src/lib.rs`、`src/gate.rs`、`src/latency.rs`、`tests/gate.rs`、`tests/latency.rs`

**Interfaces:**
- Consumes: `term_core::{Terminal, TermEngine}`
- Produces（Task 2、7 依赖）：
  ```rust
  // berth_session::gate
  /// 决定持有进程的一段输出喂进终端后，终端产生的应答要不要写回 PTY。
  pub struct ReplyGate { history_end: u64 }
  impl ReplyGate {
      pub fn new(history_end: u64) -> ReplyGate;
      /// 喂一段输出：`offset` 是 `bytes[0]` 的绝对偏移。返回要写回 PTY 的应答（可能为空）。
      /// 整段都在 history_end 之前：应答丢弃；跨越边界：先喂历史部分并丢弃它的应答，再喂实时部分并保留应答。
      pub fn feed(&mut self, term: &mut dyn TermEngine, offset: u64, bytes: &[u8]) -> Vec<u8>;
  }
  // berth_session::latency
  pub struct LatencyStats { /* 最近 N 个样本 */ }
  impl LatencyStats {
      pub fn new(capacity: usize) -> LatencyStats;
      pub fn record(&mut self, sample: std::time::Duration);
      pub fn len(&self) -> usize;
      /// 第 p 百分位（0.0–1.0，最近邻法）；没有样本时 None。
      pub fn percentile(&self, p: f64) -> Option<std::time::Duration>;
  }
  /// 一次按键从宿主视图收到到对应帧提交：按键时 `pressed`，下一次「输出之后的上屏」时 `presented` 取出样本。
  pub struct KeyToPresent { pending: Option<std::time::Instant> }
  impl KeyToPresent {
      pub fn new() -> KeyToPresent;
      pub fn pressed(&mut self, at: std::time::Instant);        // 已有未完成的按键时保留更早的那个
      pub fn output_arrived(&mut self);                         // 标记「按键之后有输出到达」
      pub fn presented(&mut self, at: std::time::Instant) -> Option<std::time::Duration>; // 有按键且有输出才返回样本
  }
  ```
- 口径（docs/05 第 7 节）：「按键事件到达宿主视图」到「对应帧提交给 GPU / 合成器」。P0a 的路径是 宿主 → PTY 回显 → 持有进程 → 客户端 → term-core → 渲染，不含 daemon 一跳（规格 2.2：报告里按 1 ms 补）。

- [ ] **Step 1: 写失败的测试**

`crates/berth-session/tests/gate.rs`：

```rust
use berth_session::gate::ReplyGate;
use term_core::{TermEngine, Terminal};

const DSR: &[u8] = b"\x1b[6n";

#[test]
fn history_queries_are_not_answered() {
    let mut term = Terminal::new(80, 24);
    let mut gate = ReplyGate::new(100);
    assert!(gate.feed(&mut term, 0, DSR).is_empty());
    assert!(gate.feed(&mut term, 96, DSR).is_empty(), "ends exactly at history_end");
}

#[test]
fn live_queries_are_answered() {
    let mut term = Terminal::new(80, 24);
    let mut gate = ReplyGate::new(0);
    assert_eq!(gate.feed(&mut term, 0, DSR), b"\x1b[1;1R");
}

#[test]
fn a_chunk_spanning_the_boundary_answers_only_its_live_part() {
    let mut term = Terminal::new(80, 24);
    let mut gate = ReplyGate::new(4);
    let mut bytes = DSR.to_vec();
    bytes.extend_from_slice(b"ab");
    bytes.extend_from_slice(DSR);
    // 0..4 是历史（第一个 DSR），4.. 是实时（"ab" 与第二个 DSR）。
    assert_eq!(gate.feed(&mut term, 0, &bytes), b"\x1b[1;3R");
}

#[test]
fn history_still_reaches_the_screen() {
    let mut term = Terminal::new(10, 2);
    let mut gate = ReplyGate::new(1000);
    gate.feed(&mut term, 0, b"hi");
    let grid = term.snapshot();
    assert_eq!(grid.cell(0, 0).text(), "h");
    assert_eq!(grid.cell(1, 0).text(), "i");
}
```

`crates/berth-session/tests/latency.rs`：

```rust
use std::time::{Duration, Instant};

use berth_session::latency::{KeyToPresent, LatencyStats};

#[test]
fn percentiles_use_nearest_rank() {
    let mut s = LatencyStats::new(100);
    assert_eq!(s.percentile(0.5), None);
    for ms in 1..=10 {
        s.record(Duration::from_millis(ms));
    }
    assert_eq!(s.percentile(0.5), Some(Duration::from_millis(5)));
    assert_eq!(s.percentile(0.99), Some(Duration::from_millis(10)));
    assert_eq!(s.percentile(0.0), Some(Duration::from_millis(1)));
}

#[test]
fn capacity_keeps_the_most_recent_samples() {
    let mut s = LatencyStats::new(3);
    for ms in [100, 1, 2, 3] {
        s.record(Duration::from_millis(ms));
    }
    assert_eq!(s.len(), 3);
    assert_eq!(s.percentile(1.0), Some(Duration::from_millis(3)));
}

#[test]
fn a_sample_needs_a_key_and_output_before_the_frame() {
    let t0 = Instant::now();
    let mut k = KeyToPresent::new();
    assert_eq!(k.presented(t0), None, "no key");
    k.pressed(t0);
    assert_eq!(k.presented(t0 + Duration::from_millis(1)), None, "no output yet: cursor blink or resize");
    k.output_arrived();
    assert_eq!(k.presented(t0 + Duration::from_millis(7)), Some(Duration::from_millis(7)));
    assert_eq!(k.presented(t0 + Duration::from_millis(9)), None, "consumed");
}

#[test]
fn a_second_key_before_the_frame_keeps_the_first() {
    let t0 = Instant::now();
    let mut k = KeyToPresent::new();
    k.pressed(t0);
    k.pressed(t0 + Duration::from_millis(3));
    k.output_arrived();
    assert_eq!(k.presented(t0 + Duration::from_millis(5)), Some(Duration::from_millis(5)));
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p berth-session`
Expected: 编译失败（crate 不存在）。

- [ ] **Step 3: 实现**

`Cargo.toml` 依赖 `term-core = { path = "../term-core" }`（`berth-pty` 在 Task 2 加）。`ReplyGate::feed`：`end = offset + bytes.len()`；历史部分是 `bytes[..min(len, history_end.saturating_sub(offset))]`；喂完历史部分后 `term.take_replies()` 丢弃，喂完实时部分后 `take_replies()` 返回；每次调用前先 `take_replies()` 清空（防止上次遗留）。`feed` 的 `TermEvent` 输出用一个临时 `Vec` 接住后丢弃（标题与响铃在 P0a 不处理）。`LatencyStats` 用 `VecDeque<Duration>`，`percentile` 复制排序后取 `ceil(p · n) − 1`（`p = 0` 时取第 0 个）。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p berth-session`
Expected: gate 4 个、latency 4 个 PASS。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-session Cargo.lock
git commit -m "feat(session): 重放应答取舍与按键到上屏的延迟统计"
```

---

### Task 2: `Session`：启动 / 重连持有进程，喂终端，写输入

**Files:**
- Create: `crates/berth-session/src/session.rs`、`src/locate.rs`、`tests/session.rs`、`tests/locate.rs`
- Modify: `crates/berth-session/Cargo.toml`（追加 `berth-pty.workspace = true`、`thiserror.workspace = true`、`log.workspace = true`）、`src/lib.rs`

**Interfaces:**
- Consumes: `berth_pty::{client::{PtyHolder, HolderEvent, HolderInfo, HolderInput, HolderOutput, spawn_holder}, spawn::SpawnSpec, socket::default_socket, protocol::RESUME_OLDEST}`（已核对模块路径）；`PtyHolder::connect_with_retry(socket, RESUME_OLDEST, Duration::from_secs(5))`；Task 1 的 `ReplyGate`
- Produces（Task 7 依赖）：
  ```rust
  // berth_session::locate
  /// `berth-pty` 可执行文件：环境变量 BERTH_PTY_EXE；否则与当前可执行文件同目录；
  /// 否则当前可执行文件上一级目录（cargo 的测试二进制在 target/<profile>/deps/ 下）。都没有时 Err 说明怎么构建。
  pub fn holder_exe() -> Result<std::path::PathBuf, String>;
  pub fn holder_exe_in(current_exe: &std::path::Path, env: Option<&std::ffi::OsStr>) -> Result<std::path::PathBuf, String>; // 可测试的核心
  /// 默认 shell：Unix 取 $SHELL，没有时 /bin/sh；Windows 取 %COMSPEC%，没有时 cmd.exe。
  pub fn default_shell() -> Vec<std::ffi::OsString>;
  // berth_session::session
  #[derive(Clone, Debug)]
  pub struct SessionConfig { pub id: String, pub argv: Vec<std::ffi::OsString>, pub cwd: std::path::PathBuf, pub cols: u16, pub rows: u16 }
  #[derive(Debug, thiserror::Error)]
  pub enum SessionError {
      #[error("berth-pty not found: {0}")] HolderMissing(String),
      #[error("could not start {argv}: {reason}")] Spawn { argv: String, reason: String },
      #[error("connection: {0}")] Connect(String),
  }
  /// UI 线程拿到的事件（读线程从 HolderOutput 收到后转发）。
  pub enum SessionEvent { Output { offset: u64, bytes: Vec<u8> }, Exited(i32), Lost(String) }
  pub struct Session { /* Terminal、ReplyGate、Option<HolderInput>、状态 */ }
  impl Session {
      /// 先按 `cfg.id` 尝试连上已存在的持有进程（RESUME_OLDEST，重放缓冲里的全部历史）；
      /// 没有时启动一个新的。`notify` 在读线程每收到一个事件后被调用一次（任意线程；UI 层用它 post_ui）。
      pub fn open(cfg: &SessionConfig, notify: Box<dyn Fn() + Send>) -> Result<Session, SessionError>;
      /// 是否是重连上的（`open` 时持有进程已存在）。
      pub fn reconnected(&self) -> bool;
      /// 取出读线程攒下的全部事件并应用到终端；返回是否有变化（需要重画）。
      pub fn pump(&mut self) -> bool;
      pub fn terminal(&self) -> &term_core::Terminal;
      /// 按键：按 term-core 当前模式编码后写入；shell 已退出时忽略。
      pub fn key(&mut self, ev: &term_core::keys::KeyEvent);
      /// 输入法提交或粘贴的文字：UTF-8 原样写入。
      pub fn text(&mut self, text: &str);
      /// 终端与 PTY 一起改尺寸；尺寸没变时什么也不做。
      pub fn resize(&mut self, cols: u16, rows: u16);
      /// shell 的退出码（还在运行时 None）。
      pub fn exit_code(&self) -> Option<i32>;
      /// 结束 shell 及其进程树（经持有进程的 `kill_tree`，宽限 2 秒）：关闭 pane 时用；
      /// 只是丢弃 `Session` 不会结束 shell。
      pub fn shutdown(&mut self);
  }
  ```
- 规则：
  - 启动时 `SpawnSpec.env` = `SpawnSpec::current_env()` 再覆盖 `TERM=xterm-256color`、`COLORTERM=truecolor`、`TERM_PROGRAM=Berth`。
  - 读线程：`loop { match output.recv() { Ok(ev) => { 送进通道; notify(); if Exited/Error/Detached { break } } Err(e) => { 送 Lost(e); notify(); break } } }`。
  - `pump`：`Output` 经 `ReplyGate::feed` 喂终端，返回的应答写回 PTY；偏移与上一段结尾不连续时 `log::warn!` 一次缺口；`Exited(code)` 记下退出码，并往终端喂一行 `\r\n[process exited {code}]\r\n`；`Lost(reason)` 同样喂一行 `[connection lost: {reason}]`。退出或断开后 `key` / `text` / `resize` 什么也不做。
  - `Session` 被丢弃时**不**结束 shell（持有进程的设计目标：客户端退出后 shell 继续运行）。
- 与设计文档的差异：P0a 由客户端直接启动持有进程（S1 改由 daemon 启动，规格 2.8 的 Job Object 一条）；持有进程的会话 id 由调用方给出（spike 用 `berth-spike-<slot>`）。

- [ ] **Step 1: 写失败的测试**

`crates/berth-session/tests/locate.rs`：

```rust
use std::path::PathBuf;

use berth_session::locate::holder_exe_in;

fn exe_name() -> &'static str {
    if cfg!(windows) { "berth-pty.exe" } else { "berth-pty" }
}

#[test]
fn env_var_wins() {
    let dir = tempdir();
    let exe = dir.join("custom-holder");
    std::fs::write(&exe, b"").unwrap();
    assert_eq!(holder_exe_in(&dir.join("app"), Some(exe.as_os_str())).unwrap(), exe);
}

#[test]
fn sibling_and_parent_of_current_exe_are_searched() {
    let dir = tempdir();
    let deps = dir.join("deps");
    std::fs::create_dir_all(&deps).unwrap();
    std::fs::write(dir.join(exe_name()), b"").unwrap();
    assert_eq!(holder_exe_in(&deps.join("test-bin"), None).unwrap(), dir.join(exe_name()));
    std::fs::write(deps.join(exe_name()), b"").unwrap();
    assert_eq!(holder_exe_in(&deps.join("test-bin"), None).unwrap(), deps.join(exe_name()));
}

#[test]
fn missing_holder_exe_is_reported() {
    let dir = tempdir();
    let err = holder_exe_in(&dir.join("app"), None).unwrap_err();
    assert!(err.contains("cargo build -p berth-pty"), "{err}");
}

fn tempdir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("berth-locate-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
}
```

`crates/berth-session/tests/session.rs`（需要先 `cargo build -p berth-pty`；CI 在测试步骤之前构建它，见 Task 7）：

```rust
use std::ffi::OsString;
use std::time::{Duration, Instant};

use berth_session::session::{Session, SessionConfig, SessionError};
use term_core::TermEngine;

fn unique(name: &str) -> String {
    format!("t{}-{name}", std::process::id())
}

fn sh(script: &str) -> Vec<OsString> {
    if cfg!(windows) {
        vec!["cmd.exe".into(), "/c".into(), script.into()]
    } else {
        vec!["/bin/sh".into(), "-c".into(), script.into()]
    }
}

fn config(id: &str, argv: Vec<OsString>) -> SessionConfig {
    SessionConfig { id: unique(id), argv, cwd: std::env::temp_dir(), cols: 40, rows: 5 }
}

/// 反复 pump，直到 `done` 为真或超时。
fn pump_until(s: &mut Session, done: impl Fn(&Session) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(s) {
        assert!(Instant::now() < deadline, "timed out; screen: {:?}", screen(s));
        s.pump();
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn screen(s: &Session) -> String {
    let g = s.terminal().snapshot();
    (0..g.rows)
        .map(|y| (0..g.cols).map(|x| g.cell(x, y).text().to_string()).collect::<String>().trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn output_reaches_the_terminal() {
    let mut s = Session::open(&config("out", sh("echo hello-berth")), Box::new(|| {})).unwrap();
    pump_until(&mut s, |s| screen(s).contains("hello-berth"));
}

#[test]
fn exited_shell_reports_its_code() {
    let mut s = Session::open(&config("exit", sh("exit 7")), Box::new(|| {})).unwrap();
    pump_until(&mut s, |s| s.exit_code().is_some());
    assert_eq!(s.exit_code(), Some(7));
    assert!(screen(&s).contains("[process exited 7]"), "{}", screen(&s));
}

#[test]
fn input_after_exit_is_ignored() {
    let mut s = Session::open(&config("after", sh("exit 0")), Box::new(|| {})).unwrap();
    pump_until(&mut s, |s| s.exit_code().is_some());
    s.text("ignored");
    s.resize(50, 6);
    assert_eq!(s.terminal().size(), (40, 5));
}

#[cfg(unix)]
#[test]
fn typed_text_is_echoed_by_the_shell() {
    let mut s = Session::open(&config("echo", sh("read line; echo got:$line")), Box::new(|| {})).unwrap();
    s.text("abc\r");
    pump_until(&mut s, |s| screen(s).contains("got:abc"));
}

#[cfg(unix)]
#[test]
fn reconnect_replays_without_answering_again() {
    // 第一个会话：shell 发出 DSR 查询并等应答，收到后打印它的长度。
    let cfg = config("replay", sh("printf '\\033[6n'; IFS= read -rs -d R ans; echo len=${#ans}; sleep 30"));
    let mut first = Session::open(&cfg, Box::new(|| {})).unwrap();
    pump_until(&mut first, |s| screen(s).contains("len="));
    drop(first);
    // 第二个会话重连：历史里的 DSR 不得再次应答，否则 shell 会收到一段多余的 ESC[..R。
    let mut second = Session::open(&cfg, Box::new(|| {})).unwrap();
    assert!(second.reconnected());
    pump_until(&mut second, |s| screen(s).contains("len="));
    std::thread::sleep(Duration::from_millis(300));
    second.pump();
    assert_eq!(screen(&second).matches("len=").count(), 1, "{}", screen(&second));
    second.shutdown();
}

#[test]
fn missing_shell_is_reported() {
    let argv = vec![OsString::from("/no/such/shell-berth")];
    match Session::open(&config("missing", argv), Box::new(|| {})) {
        Err(SessionError::Spawn { argv, reason }) => {
            assert!(argv.contains("/no/such/shell-berth"), "{argv}");
            assert!(!reason.is_empty());
        }
        Err(other) => panic!("unexpected error {other}"),
        Ok(_) => panic!("started a shell that does not exist"),
    }
}

#[test]
fn notify_is_called_for_output() {
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let h = hits.clone();
    let mut s = Session::open(&config("notify", sh("echo x")), Box::new(move || {
        h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }))
    .unwrap();
    pump_until(&mut s, |s| s.exit_code().is_some());
    assert!(hits.load(std::sync::atomic::Ordering::SeqCst) >= 2, "output + exit");
}
```

Run: `cargo build -p berth-pty && cargo test -p berth-session`
Expected: 编译失败（`session`、`locate` 模块不存在）。

- [ ] **Step 2: 实现 `locate.rs` 与 `session.rs`**

按 Interfaces 实现。`open` 的顺序：`default_socket(&cfg.id)`；`PtyHolder::connect(&socket, RESUME_OLDEST)` 成功即重连（`reconnected = true`），用 `HolderInfo` 的尺寸新建 `Terminal`，然后 `resize` 到 `cfg` 的尺寸；连不上时 `holder_exe()` → `spawn_holder(&exe, &spec, &socket)`（错误转成 `SessionError::Spawn`，`argv` 是空格连接的 `to_string_lossy`）→ `connect_with_retry`。`ReplyGate::new(info.history_end)`。`split()` 后读端交给读线程（线程名 `berth-session-<id>`），写端留在 `Session`。

- [ ] **Step 3: 运行测试，确认通过**

Run: `cargo build -p berth-pty && cargo test -p berth-session`
Expected: locate 3 个、session 8 个（Windows 上 6 个）、加 Task 1 的 8 个，全部 PASS；结束后没有残留的 `berth-pty` 进程（`exit` 类测试的 shell 自己退出，`reconnect_replays_without_answering_again` 末尾调用 `shutdown()`）。

- [ ] **Step 4: 提交**

```bash
git add Cargo.toml Cargo.lock crates/berth-session
git commit -m "feat(session): 启动 / 重连持有进程、喂终端、写输入与退出处理"
```

---

### Task 3: 输入法的按键路由、`InputHandler::preedit` 与 Option 当 Alt

**Files:**
- Modify: `crates/berth-shell/src/keys.rs`、`crates/berth-shell/src/host.rs`、`crates/berth-app/src/input.rs`
- Test: `crates/berth-shell/tests/keys.rs`（追加）、`crates/berth-app/tests/input.rs`（追加）

**Interfaces:**
- Produces：
  ```rust
  // berth_shell::keys
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum ImeRoute {
      /// 交给系统输入法（它决定组合、提交或回调 doCommandBySelector）。
      Ime,
      /// 不经输入法，直接按键编码写进终端（Ctrl / Alt 组合、没有文字的特殊键）。
      Raw,
  }
  /// 外壳快捷键（route_key）之后、写终端之前的第二道分发。组合中一律 Ime。
  pub fn ime_route(key: &KeyInput, composing: bool, option_as_alt: bool) -> ImeRoute;
  // berth_shell::host
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct Preedit { pub text: String, /// 光标在 text 里的 char 下标
                       pub cursor: usize }
  pub trait InputHandler {
      // 已有：key、focus、text
      /// 预编辑更新；None 表示组合结束（提交或取消）。返回 true 表示要重画。
      fn preedit(&mut self, _p: Option<Preedit>) -> bool { false }
  }
  // berth_app::input
  pub fn to_term_key_with(key: &KeyInput, option_as_alt: bool) -> Option<term_core::keys::KeyEvent>;
  ```
- `ime_route` 规则：`composing` → `Ime`；`ctrl` → `Raw`；`alt && option_as_alt` → `Raw`；`text` 为空（特殊键、F 键）→ `Raw`；其余 → `Ime`。
- Option 当 Alt（docs/07 第 2 节，默认开）：`to_term_key_with(key, true)` 在 `alt` 时用键位字符（`code`）而不是 Option 组合出的文字；`to_term_key` 改为 `to_term_key_with(key, cfg!(target_os = "macos"))`。

- [ ] **Step 1: 写失败的测试**

`crates/berth-shell/tests/keys.rs` 追加：

```rust
#[test]
fn composing_keys_go_to_the_ime() {
    for code in [KeyCode::Enter, KeyCode::Backspace, KeyCode::Left, KeyCode::Char('a')] {
        assert_eq!(ime_route(&key(code, NONE, None), true, true), ImeRoute::Ime, "{code:?}");
    }
    assert_eq!(ime_route(&key(KeyCode::Char('k'), CMD, Some("k")), true, true), ImeRoute::Ime);
}

#[test]
fn control_chords_and_special_keys_skip_the_ime() {
    assert_eq!(ime_route(&key(KeyCode::Char('c'), CTRL, None), false, true), ImeRoute::Raw);
    assert_eq!(ime_route(&key(KeyCode::Enter, NONE, None), false, true), ImeRoute::Raw);
    assert_eq!(ime_route(&key(KeyCode::F(5), NONE, None), false, true), ImeRoute::Raw);
}

#[test]
fn typing_goes_through_the_ime() {
    assert_eq!(ime_route(&key(KeyCode::Char('n'), NONE, Some("n")), false, true), ImeRoute::Ime);
}

#[test]
fn option_follows_the_option_as_alt_setting() {
    let opt = Mods { alt: true, ..NONE };
    assert_eq!(ime_route(&key(KeyCode::Char('a'), opt, Some("å")), false, true), ImeRoute::Raw);
    assert_eq!(ime_route(&key(KeyCode::Char('a'), opt, Some("å")), false, false), ImeRoute::Ime);
}
```

（`use berth_shell::keys::*` 已导入 `ime_route` 与 `ImeRoute`。）

`crates/berth-app/tests/input.rs` 追加：

```rust
#[test]
fn option_as_alt_sends_the_key_position_with_alt() {
    use berth_app::input::to_term_key_with;
    let opt = Mods { alt: true, ..Mods::default() };
    let k = to_term_key_with(&key(KeyCode::Char('a'), opt, Some("å")), true).unwrap();
    assert_eq!(k.key, Key::Char('a'));
    assert!(k.mods.alt);
    let k = to_term_key_with(&key(KeyCode::Char('a'), opt, Some("å")), false).unwrap();
    assert_eq!(k.key, Key::Char('å'));
}
```

Run: `cargo test -p berth-shell --test keys && cargo test -p berth-app --test input`
Expected: 编译失败（`ime_route`、`to_term_key_with` 不存在）。

- [ ] **Step 2: 实现并确认通过**

Run: 同上
Expected: keys 新增 4 个、input 新增 1 个 PASS，原有测试不变。

- [ ] **Step 3: 提交**

```bash
git add crates/berth-shell crates/berth-app
git commit -m "feat(shell): 输入法按键路由、预编辑回调与 Option 当 Alt"
```

---

### Task 4: 预编辑覆盖层

**Files:**
- Modify: `crates/berth-render/src/batch.rs`、`crates/berth-render/src/renderer.rs`
- Test: `crates/berth-render/tests/batch.rs`（追加）、`crates/berth-render/tests/renderer.rs`（追加）

**Interfaces:**
- Produces：
  ```rust
  // berth_render::batch
  /// 画在光标处的输入法预编辑：从 (x, y) 起逐个字符占 1 或 2 格（按 term_core::width），
  /// 超出行尾的部分不画。背景用 theme.cursor 的 35% 不透明度，字形用 theme.fg，最后一个可见格之后不画光标块。
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct PreeditOverlay { pub x: u16, pub y: u16, pub text: String }
  pub fn build_instances_with(grid: &RenderGrid, cell: CellMetrics, theme: &Theme, glyphs: &mut dyn GlyphLookup,
                              overlay: Option<&PreeditOverlay>, out: &mut Vec<Instance>);
  // build_instances 改为 build_instances_with(.., None, ..)
  // berth_render::renderer
  impl Renderer { pub fn render_with(&mut self, grid: &RenderGrid, overlay: Option<&PreeditOverlay>, target: &FrameTarget) -> wgpu::CommandBuffer; }
  // render 改为 render_with(grid, None, target)
  ```
- 规则：有覆盖层时，网格自己的光标块不画（光标位置被预编辑占了）；覆盖层的背景与字形实例排在所有网格实例之后（盖在上面）；字形查找沿用 `GlyphLookup`（`FontStyle::Regular`）。

- [ ] **Step 1: 写失败的测试**

`crates/berth-render/tests/batch.rs` 追加（沿用该文件的 `Fake`、`grid`、`CELL`）：

```rust
use berth_render::batch::{PreeditOverlay, build_instances_with};

fn with_overlay(g: &term_core::RenderGrid, o: &PreeditOverlay) -> Vec<Instance> {
    let mut fake = Fake::default();
    let mut out = Vec::new();
    build_instances_with(g, CELL, &Theme::default(), &mut fake, Some(o), &mut out);
    out
}

#[test]
fn preedit_draws_after_the_grid_and_hides_the_cursor_block() {
    let mut g = grid(b"ab", 6, 1);
    g.cursor = Some((2, 0));
    let out = with_overlay(&g, &PreeditOverlay { x: 2, y: 0, text: "ni".into() });
    let t = Theme::default();
    assert!(!out.iter().any(|i| i.kind == KIND_SOLID && i.color == t.cursor), "grid cursor block");
    let tail = &out[out.len() - 4..];
    assert_eq!(tail[0].kind, KIND_SOLID);
    assert_eq!(tail[0].rect, [16.0, 0.0, 8.0, 16.0]);
    assert_eq!(tail[1].kind, KIND_SOLID);
    assert_eq!(tail[1].rect, [24.0, 0.0, 8.0, 16.0]);
    assert_eq!(tail[2].kind, KIND_GRAY);
    assert_eq!(tail[3].kind, KIND_GRAY);
}

#[test]
fn wide_preedit_chars_take_two_cells() {
    let g = grid(b"", 6, 1);
    let out = with_overlay(&g, &PreeditOverlay { x: 0, y: 0, text: "中a".into() });
    let solids: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(solids[0].rect, [0.0, 0.0, 16.0, 16.0]);
    assert_eq!(solids[1].rect, [16.0, 0.0, 8.0, 16.0]);
}

#[test]
fn preedit_is_clipped_at_the_right_edge() {
    let g = grid(b"", 4, 1);
    let out = with_overlay(&g, &PreeditOverlay { x: 3, y: 0, text: "x中y".into() });
    // 只有 'x' 放得下（第 3 列）；'中' 要两格、放不下，于是它与之后的都不画。
    let solids: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(solids.len(), 1);
    assert_eq!(solids[0].rect, [24.0, 0.0, 8.0, 16.0]);
}
```

`crates/berth-render/tests/renderer.rs` 追加：

```rust
#[test]
fn preedit_overlay_reaches_the_pixels() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let mut t = Terminal::new(2, 1);
    let mut ev = Vec::new();
    t.feed(b"", &mut ev);
    let grid = t.snapshot();
    let size = (16, 16);
    let mut rb = Readback::new(&gpu, size);
    let target = FrameTarget::offscreen(rb.view().clone(), size, OFFSCREEN_FORMAT);
    let overlay = berth_render::batch::PreeditOverlay { x: 0, y: 0, text: "A".into() };
    gpu.queue.submit([r.render_with(&grid, Some(&overlay), &target)]);
    let f = rb.read_blocking(&gpu, gpu.device.create_command_encoder(&Default::default()));
    let theme = Theme::default();
    assert_eq!(f.pixel(3, 6), theme.fg, "glyph");
    assert_ne!(f.pixel(0, 0), theme.bg, "overlay background");
    assert_eq!(f.pixel(12, 8), theme.bg, "second cell untouched");
}
```

Run: `cargo test -p berth-render --test batch --test renderer`
Expected: 编译失败（新函数不存在）。

- [ ] **Step 2: 实现并确认通过**

覆盖层背景色：`[cursor.r, cursor.g, cursor.b, 90]`（预乘由着色器完成：着色器的 SOLID 分支输出 `rgb * a`）。

Run: 同上
Expected: batch 新增 3 个、renderer 新增 1 个 PASS，原有测试不变。

- [ ] **Step 3: 提交**

```bash
git add crates/berth-render
git commit -m "feat(render): 输入法预编辑覆盖层"
```

---

### Task 5: macOS 输入法（`NSTextInputClient`）与最小无障碍

**Files:**
- Modify: `crates/berth-host-macos/src/view.rs`、`Cargo.toml`（objc2-app-kit 追加 features `NSTextInputClient`、`NSTextInputContext`、`NSAccessibility`、`NSAccessibilityConstants`、`NSAttributedString`；objc2-foundation 追加 `NSRange`、`NSArray`、`NSAttributedString`）
- Test: 无自动化测试（AppKit 的输入法回调需要真实的输入法会话）；按键路由的决策已在 Task 3 测过

**Interfaces:**
- Consumes: Task 3 的 `ime_route`、`Preedit`、`InputHandler::preedit`
- 行为（docs/07 第 3 节 macOS 一列；参考 winit `winit-appkit/src/view.rs`、Ghostty `SurfaceView_AppKit.swift`，只读）：
  - `keyDown:`：`map_key` →（不在组合中时）快捷键回调 → `ime_route(key, has_marked, option_as_alt = true)`：`Raw` 时照旧 `handler.key`；`Ime` 时记下这个 `KeyInput` 为「当前按键」，调用 `self.inputContext().handleEvent(event)`（返回 false 时退回 `handler.key`）。
  - `insertText:replacementRange:`：取字符串（`NSString` 或 `NSAttributedString` 的 `string`），清掉 marked 状态，`handler.preedit(None)`，`handler.text(s)`。
  - `setMarkedText:selectedRange:replacementRange:`：记下 marked 文本与选中位置，`handler.preedit(Some(Preedit { text, cursor: selectedRange.location（按 UTF-16 转成 char 下标）}))`；空串等同 `unmarkText`。
  - `unmarkText`：清空，`handler.preedit(None)`。
  - `hasMarkedText` / `markedRange` / `selectedRange`：按记下的状态返回（没有 marked 时 `markedRange` 为 `{NSNotFound, 0}`）。
  - `doCommandBySelector:`：输入法没消费、也没产出文字的按键（回车、退格、方向键……）：用「当前按键」调用 `handler.key`。
  - `firstRectForCharacterRange:actualRange:`：返回 `set_ime_cursor_rect` 记下的矩形（视图坐标 → 窗口 → 屏幕：`convertRect:toView:nil` 后 `window.convertRectToScreen:`）。
  - `validAttributesForMarkedText` 空数组；`attributedSubstringForProposedRange:actualRange:` 返回 nil；`characterIndexForPoint:` 返回 0。
  - 组合中 nsh 的快捷键表会跳过（docs/06 第 2.1 节：第一响应者是 NSTextInputClient 且 `hasMarkedText`），本视图的快捷键回调在组合中也不调用。
  - 无障碍：`isAccessibilityElement` → true；`accessibilityRole` → `NSAccessibilityTextAreaRole`；`accessibilityValue` → `set_accessible_text` 记下的 `AccessibleSnapshot.line`（Task 7 每次重画后传当前行）。
- 与设计文档的差异：只读出当前行（规格 2.1：macOS 最小验证），不做选区与新输出播报（P3）

- [ ] **Step 1: 实现**

`define_class!` 里追加 `unsafe impl NSTextInputClient for CanvasView { .. }`（方法签名照 `crates/nsh-platform-macos/tests/native/keymap_ime.rs` 的写法，已在计划 2 的源码核对里确认可用）；`CanvasShared` 追加 `marked: Option<(String, usize)>`、`ime_rect: RectPx`、`current_key: Option<KeyInput>`、`accessible: String`。`set_ime_cursor_rect` 与 `set_accessible_text` 写进这些字段。

- [ ] **Step 2: 检查**

Run: `cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 无警告，全部 PASS。

- [ ] **Step 3: 提交**

```bash
git add crates/berth-host-macos
git commit -m "feat(host-macos): NSTextInputClient 输入法与最小无障碍"
```

---

### Task 6: Windows IMM32 与 Linux GTK 输入法（最小）

**Files:**
- Modify: `crates/berth-host-windows/src/window.rs`、`crates/berth-host-windows/Cargo.toml`（windows-sys 追加 `Win32_UI_Input_Ime`）
- Modify: `crates/berth-host-linux/src/widget.rs`

**Interfaces:**
- Consumes: Task 3 的 `ime_route`、`Preedit`
- Windows（docs/07 第 3 节 Windows 一列；未在 Windows 上运行，以 CI 与虚拟机为准）：
  - `WM_KEYDOWN` 的 `wparam == VK_PROCESSKEY (0xE5)`：输入法在处理，什么也不做（交给 `DefWindowProcW`）。
  - `WM_IME_STARTCOMPOSITION`：用 `ImmGetContext` / `ImmSetCompositionWindow(CFS_POINT)` / `ImmSetCandidateWindow(CFS_CANDIDATEPOS)` 把组合窗与候选窗移到光标格（客户区坐标，来自 `set_ime_cursor_rect`），`ImmReleaseContext`；返回 0（不画系统默认的组合窗）。
  - `WM_IME_COMPOSITION`：`lparam & GCS_RESULTSTR` → `ImmGetCompositionStringW(GCS_RESULTSTR)` 读出（UTF-16，处理代理对）→ `handler.preedit(None)` + `handler.text(s)`；`lparam & GCS_COMPSTR` → 读组合串与 `GCS_CURSORPOS` → `handler.preedit(Some(..))`；返回 0。
  - `WM_IME_ENDCOMPOSITION`：`handler.preedit(None)`。
  - `WM_IME_CHAR`：吞掉（结果已在 `GCS_RESULTSTR` 里处理）。
  - 普通打字：`WM_KEYDOWN` 里 `ime_route` 为 `Ime` 且不是 `VK_PROCESSKEY` 时，不调 `handler.key`，等随后的 `WM_CHAR` 把字符作为 `handler.text` 提交（改掉计划 2 里「`WM_CHAR` 返回 0、不处理」）。
- Linux（docs/07 第 3 节 Linux 一列；未在 Linux 上运行）：
  - 构造时 `let im = gtk::IMMulticontext::new(); im.set_client_widget(Some(&widget)); keys.set_im_context(Some(&im));`（按键先过滤给输入法，没消费的才进 `connect_key_pressed`）。
  - `im.connect_preedit_changed`：`get_preedit_string()` → `handler.preedit(Some(..))`（空串为 None）；`connect_commit` → `handler.text(s)`；`connect_preedit_end` → `handler.preedit(None)`。
  - 焦点 enter / leave 里 `im.focus_in()` / `im.focus_out()`。
  - `set_ime_cursor_rect` → `im.set_cursor_location(&gdk::Rectangle::new(x, y, w, h))`（逻辑像素，控件坐标）。
  - `connect_key_pressed` 里 `ime_route` 为 `Ime` 且按键产生文字时返回 `Proceed`（让输入法 / commit 处理）；`Raw` 时照旧。
- 与设计文档的差异：Windows 不做 TSF（P4）；Linux 不做 XIM（docs/07 第 3 节，待验证）

- [ ] **Step 1: 实现 Windows 部分**

- [ ] **Step 2: 交叉检查**

Run: `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
Expected: 无警告。

- [ ] **Step 3: 实现 Linux 部分**（本机无法编译 Linux 目标，以 CI 为准）

- [ ] **Step 4: 提交并跑 CI**

```bash
git add Cargo.toml Cargo.lock crates/berth-host-windows crates/berth-host-linux
git commit -m "feat(host): Windows IMM32 与 Linux GTK 输入法（最小）"
git push && gh workflow run ci --ref main
```

Expected: 四个作业全绿。排查：Linux 编译报 `set_im_context` 签名不符 → 按 gtk4 0.11 的源码调整；Windows 报 `ImmGetCompositionStringW` 返回值类型 → 按 windows-sys 0.61 的签名调整。

---

### Task 7: berth-app 接上终端会话

**Files:**
- Modify: `crates/berth-app/Cargo.toml`（追加 `berth-session`）、`src/spike.rs`
- Modify: `.github/workflows/ci.yml`（测试与冒烟之前 `cargo build -p berth-pty --locked`）

**Interfaces:**
- Consumes: Task 1–4 的全部接口；`berth_shell::nsh::{post_ui, set_status}`
- 行为：
  - 每栏一个 `Session`（`id = "berth-spike-<slot>"`、`argv = default_shell()`、`cwd = $HOME`、初始 80×24）。`open` 失败时 `set_status` 显示错误（含命令），该栏只画背景。
  - `notify` 闭包：`post_ui(Box::new(move || pump(slot)))`；`pump(slot)` 在 UI 线程从 thread-local 的 pane 表取出该栏，`session.pump()` 为真时**先释放 pane 的借用**，再经 `NshShellHost` 新增的 `pub fn redraw(&self, slot: SlotId)`（取注册表里该画布的 `frame_sink().request_redraw()`）要一帧。
  - 按键：`InputHandler::key` → 记 `KeyToPresent::pressed(now)` → `to_term_key` → `session.key`；`text` → `session.text`；`preedit` → 存进 pane，返回 true。`session` 已退出时按回车：丢弃旧 `Session`，用同一 id 重新 `open`（启动新 shell）。
  - 重画：`set_scale` → `grid_size` → `terminal_size`（计划 3 Task 9 的零尺寸保护）→ `session.resize` → `render_with(grid, overlay, frame)`（overlay 来自 pane 的预编辑与终端光标位置）→ present → `KeyToPresent::presented(now)` 得到样本就 `LatencyStats::record`，每 50 个样本打印一行 `berth: latency key→present n=… p50=…ms p99=…ms`。
  - 每次重画后：`canvas.set_ime_cursor_rect(光标格的像素矩形)`、`canvas.set_accessible_text(AccessibleSnapshot { line: 光标所在行的文本 })`（只在变化时调用）。
  - 侧栏状态：`reconnected()` 为真时 `set_status("slot N: reconnected")`。
- 删除计划 3 的本地回显与示例内容。

- [ ] **Step 1: 实现**

- [ ] **Step 2: 本机冒烟**

Run: `cargo build -p berth-pty -p berth-app && ./target/debug/berth-app --smoke`
Expected: `berth: smoke ok`。

- [ ] **Step 3（人工）: Mac 上的基本检查**

`./target/debug/berth-app`，从程序坞切到前台：两栏都出现 shell 提示符；`ls`、`vim`、`htop`（或 `top`）能用；Cmd+Q 退出后再启动，侧栏显示 `reconnected`，两栏补回之前的内容；在一栏输入 `exit` 显示 `[process exited 0]`，按回车重新出现提示符。

- [ ] **Step 4: CI**

`.github/workflows/ci.yml` 的 `Test` 步骤之前加：

```yaml
      - name: Build berth-pty
        run: cargo build -p berth-pty --locked
```

```bash
git add crates/berth-app .github/workflows/ci.yml Cargo.lock
git commit -m "feat(app): 两栏接上 berth-pty 终端会话"
git push && gh workflow run ci --ref main
```

Expected: 四个作业全绿（`berth-session` 的集成测试与三平台冒烟都跑真 shell：macOS zsh、Linux bash / sh、Windows cmd）。

---

### Task 8（人工）: macOS 验收清单

按 docs/12 第 2 节「共用」中能在 Mac 上验的项与「macOS」全部项逐条检查，结果写进 `docs/spike-report.md` 新增的「macOS 验收（G2）」一节（状态只用「已确认」「不支持」「待 P0b」，附现象）：

1. Retina ↔ 1x 外接屏：字形按新倍率重建、清晰。
2. 点击成为第一响应者；Tab、Shift+Tab 送进 shell（终端里补全可用）；焦点切换用 Cmd+]。
3. Cmd 快捷键归外壳（Cmd+K 交换两栏）；Ctrl+C、Ctrl+R（shell 历史搜索）、Option 组合（Option+B / F 在 zsh 里按词移动）、Esc 送到 PTY。
4. 拼音、双拼、日文假名、emoji 面板（Ctrl+Cmd+Space）能输入；预编辑画在光标处，候选窗跟随光标；组合期间退格、回车、空格归输入法。
5. VoiceOver（Cmd+F5）把终端读成文本区域并读出当前行。
6. 空闲 0 帧（活动监视器里 berth-app 的 GPU 时间不涨）；`yes` 或 `cat` 大文件时画面跟得上。
7. 拖动窗口与分隔条不拉伸、不闪黑。
8. 按键到帧提交：在一栏里连续打字 1 分钟，读 `berth: latency` 的 p99（目标 8 ms，含持有进程往返；报告里按规格 2.2 补 1 ms 的 daemon 一跳）。
9. 存活：Cmd+Q 退出 berth-app，shell 继续运行（`ps` 可见 `berth-pty` 与 shell）；重开后重连并补回输出。
10. nsh 弹层盖在视图上方、第二个窗口挂终端：P0a 没有弹层与副窗口，记「未验证，S1b」。

不通过的项按规格 2.8 处理：记录现象，需要改 nsh 的记为 fork 补丁或上游 PR。

---

### Task 9: spike-report 定稿与 S1 冻结清单

**Files:**
- Modify: `docs/spike-report.md`、`docs/06-shell-nsh.md`（第 3 节状态表按 spike 结论更新）、`docs/12-roadmap.md`（第 2 节勾选已通过的项；P0 拆为 P0a / P0b，规格 2.9 最后一项）

- [ ] **Step 1: 把每个「待验证」项改标为「已确认」「不支持」或「待 P0b」**（规格 2.8 G2 第 5 条）。依据：计划 1–4 的 CI 结果、两轮整体审查、Mac 人工检查、Task 8；Windows / Linux 虚拟机检查（计划 2 Task 8）与 agent 信号调研（计划 1 Task 10）还没做的，如实写「未做」与原因，不写结论。

- [ ] **Step 2: 写「S1 冻结的接口」一节**（规格 2.8 G2 第 6 条）：逐个列出 `ShellHost`、`CanvasHost`、`InputHandler`、`FrameSink`、`FontBackend`、`TermEngine`、`PtyHolder` 与持有进程协议 v0、`Session`，每个写：P0a 的实际形态、与设计文档的差异（汇总各计划 Interfaces 里的「与设计文档的差异」）、S1 打算怎么改或保持。

- [ ] **Step 3: 写「已知问题与 S1 必修」一节**：Windows Named Pipe 的 DACL、Unix 对端 uid 校验（计划 1 Global Constraints）；ConPTY 关闭后客户端不退出（计划 1 Task 7）；`setsid` 逃逸（计划 1 Task 6）；三个计划的「Deferred minors」。

- [ ] **Step 4: 提交**

```bash
git add docs/spike-report.md docs/06-shell-nsh.md docs/12-roadmap.md
git commit -m "docs: P0a spike-report 定稿与 S1 冻结接口清单"
git push
```

---

## 计划 4 完成标准

1. Task 1–7 的自动化检查全部通过；手动触发的 CI 四个作业全绿（`berth-session` 的集成测试在三平台跑真 shell）。
2. Task 7 Step 3 与 Task 8 的 Mac 人工检查有记录。
3. `docs/spike-report.md` 定稿：G1、文字管线、`berth-pty`、macOS 验收各节齐全；每个「待验证」项都有结论或「未做」的原因；S1 冻结接口清单与已知问题清单写好。
4. 规格 2.8 的 G2 出口标准逐条对照，没满足的（Windows / Linux 虚拟机检查、agent 信号矩阵）列为 P0a 剩余项。
