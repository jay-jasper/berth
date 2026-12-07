# S1 计划 4：berth 命令行、attach 与 daemon 拉起 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用户在自己的终端里用 `berth` 命令管理 daemon 里的 pane，并用 `berth attach` 直接使用它们；daemon 不在时由命令自动拉起，且与调用方完全脱离（关掉终端窗口不影响 daemon 与 shell）。

**Architecture:** daemon 侧（berthd）新增 attach 处理：接受 attach 后先发 `term_core::attach::attach_sequence` 生成的画面，再把持有进程的原始输出逐块转发；attach 期间 daemon 不应答终端查询（由用户的终端应答）。新 crate `berth-cli`（可执行文件 `berth`）：命令解析、daemon 拉起器、阻塞客户端（复用 `berthd::client`），以及 attach 的终端处理（raw 模式、尺寸轮询、脱离键）——raw 模式在 Unix 用 rustix termios、在 Windows 用控制台 API，不引入第三方终端库。

**Tech Stack:** Rust 2024；clap 4（derive）；serde_json；rustix（termios）；windows-sys（Console、Threading）；berthd（lib）、term-proto、term-core。

**Spec:** [docs/superpowers/specs/2026-12-07-s1-daemon-core-design.md](../specs/2026-12-07-s1-daemon-core-design.md) 第 5.2、5.5、5.7 节与第 6 节的人工验收；`--json` 与退出码见 [docs/10](../../10-agent-cli.md) 第 3–4 节。

S1 共 5 个计划：1 term-proto（完成）→ 2 berthd 核心（完成）→ 3 term-core 模式与 attach 画面（完成）→ **4 CLI、attach、daemon 拉起（本计划）** → 5 S1 必修项。

## Global Constraints

- 同一 pane 同时只有一个 attach 端；第二个默认失败（`Reason::Busy`），`--force` 接管（旧端收到 `Detached { TakenOver }`）（规格 5.5）。
- attach 时：先发画面（`attach_sequence`），再转发实时字节；抖动一次 PTY 尺寸触发全屏程序重绘；attach 端成为 `size_owner`；**attach 期间 daemon 不把终端查询的应答写回 PTY**，脱离后恢复（规格 5.5）。
- 脱离：默认 `Ctrl+\` 在 1 秒内连按两次；`--detach-key` 可改成别的 `Ctrl+<字母>`。脱离时向用户的终端写 `detach_sequence(当前模式)`（规格 5.6）。终端模式在正常退出、panic、SIGINT / SIGTERM / SIGHUP 路径上都恢复。
- daemon 断开时 attach 打印「daemon 连接已断开，pane 仍在运行」并以退出码 1 结束（规格 5.5）。
- daemon 拉起（规格 5.2）：Linux 上有 `systemd-run` 且 `systemctl --user` 可用时用 `systemd-run --user --collect --quiet --unit berthd-<tag>` 拉起（瞬态服务，离开启动它的终端所在的 cgroup），否则 `setsid`；macOS 用 `setsid`；Windows 用 `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`，**脱离失败时报错退出，不降级**。拉起后等 socket 可连，最多 5 秒。
- daemon 的标准输出与错误重定向到 `<数据目录>/logs/berthd.log`；拉起前该文件超过 10 MiB 时改名为 `berthd.log.1`（只留一份旧日志）。拉起方式写入 `<运行目录>/berthd.launch`（`systemd` / `setsid` / `windows`），`berth daemon status` 显示它与日志路径；`setsid` 模式在 Linux 上提示「随登录会话结束」。
- `NewPane.env` 由 `berth pane new` 填入它所在 shell 的完整环境（规格 5.3）。
- 退出码（docs/10 第 4 节的 S1 子集）：0 成功；1 一般错误（含 daemon 不可达）；2 用法错误（clap 默认）；4 找不到 pane；5 pane 正被别人 attach（`Busy`）。
- 可执行文件查找：`berth` 找 `berthd` 时 `BERTHD_EXE` 优先，否则与自身同目录；`berthd` 找 `berth-pty` 沿用计划 2（`BERTH_PTY_EXE` 或同目录）。

## Review Focus

1. **用户的终端在 attach 时就是窄的或很小**（例如 40×10 的分屏）：预期 pane 跟着变小，画面重画在小窗口里，不越界。→ Task 1 `attach_resizes_pane_to_client`。
2. **attach 中途 daemon 被杀**：预期 `berth attach` 恢复终端模式、打印提示、退出码 1，用户的终端可正常使用。→ Task 4 `daemon_death_restores_terminal`。
3. **在 attach 里按一次 `Ctrl+\`**（用户本来就想把它发给程序，比如 `quit` 信号）：预期 1 秒后照常送给 pane，不吞键。→ Task 4 `single_detach_key_is_forwarded`。
4. **pane 在 attach 期间退出**（用户在 shell 里输入 `exit`）：预期 attach 收到 `Detached { PaneExited }`，复原终端并以退出码 0 结束，提示退出码。→ Task 1 `pane_exit_detaches`；Task 4 由同一路径覆盖。
5. **从一个即将关闭的终端窗口里首次拉起 daemon**：预期 daemon 与该窗口无关（关窗不影响）。→ Task 3 `autostarted_daemon_outlives_the_cli`（CLI 进程退出后 daemon 仍在；Unix 上 daemon 的会话 id 与 CLI 不同）。

---

### Task 1: daemon 侧的 attach

**Files:**
- Modify: `crates/berthd/src/daemon.rs`（attach 状态与转发）、`crates/berthd/src/client.rs`（`Client::attach`）
- Test: `crates/berthd/tests/attach.rs`

**Interfaces:**
- Consumes: `term_core::attach::{attach_sequence}`、term-proto 的 `Attach` / `AttachReply` / `AttachOutput` / `Detach` / `Detached`
- daemon 行为：
  - `PaneRt` 增加 `attach: Option<u64>`（attach 端的连接 id）
  - 收到 `Attach { pane, cols, rows, force }`：找不到 → `AttachReply { accepted: false, reason: NotFound }`；已有 attach 端且 `!force` → `Busy`；`force` → 给旧端发 `Detached { TakenOver }` 并清掉；pane 已退出 → `Invalid`（message「pane 已退出」）。接受：`AttachReply { accepted: true }`，然后：终端与持有进程改成 `cols×rows`（尺寸没变时先改成 `rows - 1` 再改回，即「抖动」），`AttachOutput { attach_sequence(term) }`，记 `attach = Some(conn)`、`rec.attached = true`、`size_owner = Some(conn)`
  - pane 的每块 `Output`：照常喂终端；有 attach 端时把同一份字节作为 `AttachOutput` 发给它，**丢弃终端产生的应答**；没有时照常写回应答
  - 收到 `Detach` 或 attach 端断开：`attach = None`、`attached = false`、`size_owner = None`；对 `Detach` 回 `Detached { ClientRequest }`
  - pane `Exited` / `Lost` 时有 attach 端：先发 `Detached { PaneExited }` 再按原逻辑处理
  - `StopDaemon`：给所有 attach 端发 `Detached { DaemonStopping }`
- Produces（`berthd::client`）：`Client::attach(self, pane: &str, cols: u16, rows: u16, force: bool) -> Result<AttachSession, ClientError>`；`pub struct AttachSession { stream: FrameStream<Stream> }`，方法 `recv(&mut self) -> Result<AttachEvent, ClientError>`（`AttachEvent::Output(Vec<u8>)`、`AttachEvent::Detached(DetachReason)`、`AttachEvent::Closed`；其余帧如补丁跳过）、`send_input(&mut self, bytes: &[u8])`、`resize(&mut self, cols: u16, rows: u16)`、`detach(&mut self)`、`try_clone_writer(&self) -> io::Result<AttachWriter>`（读写分到两个线程用；Unix / Windows 上 `interprocess` 的同步 `Stream` 用 `try_clone` 或共享引用实现，二选一记 Ruling）。拒绝时 `ClientError::Rejected { reason, message }`

- [ ] **Step 1: 写失败的测试** `crates/berthd/tests/attach.rs`（用 `tests/common` 的进程内 daemon）：

```rust
// 测试名与断言（实现方补齐辅助代码）：
#[test] fn attach_sends_screen_then_live_bytes()
// NewPane(sh -c 'echo before; read x; echo "after:$x"; sleep 30') → wait_capture "before"
// → client.attach(id, 80, 24, false)：第一个 Output 含 "before"（由 attach_sequence 生成）
// → send_input(b"zz\r") → 之后的 Output 累积里出现 "after:zz"

#[test] fn second_attach_is_busy_unless_forced()
// A attach 成功；B attach(force=false) → Err(Rejected{reason: Busy})；
// C attach(force=true) 成功，A 的 recv 得到 Detached(TakenOver)

#[test] fn attach_resizes_pane_to_client()
// NewPane 80×24 → attach(40, 10) → 另一个 Client 的快照里该 pane cols==40、rows==10、attached==true

#[test] fn detach_clears_attached()
// attach → detach() → recv 得到 Detached(ClientRequest) → 另一个 Client wait 到 attached==false

#[test] fn pane_exit_detaches()
// NewPane(sh -c 'read x; exit 7') → attach → send_input(b"\r") → recv 依次得到若干 Output 后 Detached(PaneExited)

#[cfg(unix)]
#[test] fn queries_are_not_answered_while_attached()
// NewPane(sh -c 'stty raw -echo; read -r go; printf "\033[c"; dd bs=1 count=4 2>/dev/null | od -An -c; sleep 30')
// attach → send_input(b"go\r") → 再 send_input(b"WXYZ")（模拟用户终端的应答）
// → Output 累积里出现 "W   X   Y   Z"，且不出现 "?   6   2"（daemon 自己的 DA 应答没有写进 PTY）
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty && cargo test -p berthd --test attach`
Expected: 编译失败（`Client::attach` 不存在）。

- [ ] **Step 3: 实现**。抖动尺寸与改尺寸都经 `PaneIo::resize`，终端经 `term.resize`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo build -p berth-pty && cargo test -p berthd`
Expected: attach 6 个（Windows 5 个）通过；berthd 原有测试全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd
git commit -m "feat(berthd): attach：画面、原始字节转发、独占与接管、attach 期间不应答查询"
```

---

### Task 2: `berth` 命令骨架与 pane 子命令

**Files:**
- Create: `crates/berth-cli/Cargo.toml`（`[[bin]] name = "berth"`）、`src/main.rs`、`src/cli.rs`（clap 定义）、`src/commands.rs`
- Modify: 根 `Cargo.toml`（`clap = { version = "4", features = ["derive"] }`）
- Test: `crates/berth-cli/tests/cli.rs`

**Interfaces:**
- Consumes: `berthd::{client::Client, paths::Paths}`、term-proto
- 子命令（规格 5.7）：

```text
berth daemon start | stop | status [--json]
berth ls [--json]
berth pane new [--cwd D] [--size COLSxROWS] [-- CMD...]   # 打印 PaneId
berth pane close PANE [--grace 2s]
berth pane send PANE (--text T | --stdin | --raw HEX) [--enter]
berth pane capture PANE [--lines N]
berth pane resize PANE COLSxROWS
berth attach PANE [--force] [--detach-key KEY]              # Task 4
```

- 本 Task 中「连接 daemon」= `Client::connect`，daemon 不在时报错退出码 1（自动拉起在 Task 3 接入）
- `ls` 的文本输出：每 pane 一行 `<id>  <alive|exited N>  <cols>x<rows>  <attached?>  <argv 用空格连接>`；`--json`：`{"panes":[{"id","alive","exit_code","cols","rows","attached","argv","cwd","title"}]}`
- `pane new`：`env` = `std::env::vars_os()` 全量；`--size` 缺省时取当前终端尺寸（取不到用 80×24）；成功打印 id 一行
- `pane send`：`--text` 发 `Text`，`--raw` 发十六进制解码后的 `Raw`，`--stdin` 读完标准输入发 `Raw`；`--enter` 追加 `\r`
- `--grace` 接受 `500ms`、`2s` 形式
- `Rejected { NotFound }` → 退出码 4；`Busy` → 5；其他 → 1；错误信息写标准错误，形如 `berth: <message>`

- [ ] **Step 1: 写失败的测试** `crates/berth-cli/tests/cli.rs`（用 `env!("CARGO_BIN_EXE_berth")` 跑真实二进制；每个测试自己用 `berthd` 可执行文件起 daemon——`BERTHD_EXE` 由测试从 `berth_session::locate` 同样的方式找到 `target/<profile>/berthd`，并设 `BERTH_RUN_DIR` / `BERTH_DATA_DIR` / `BERTH_PTY_EXE`）：

```rust
#[test] fn ls_is_empty_then_lists_a_new_pane()
// berth ls --json → {"panes":[]}；berth pane new -- sh -c 'sleep 30' → stdout 一行 id；
// berth ls --json → panes[0].id == id，alive == true

#[test] fn send_and_capture()
// pane new -- sh -c 'read x; echo "got:$x"; sleep 30'（Windows：cmd /c "set /p x= & echo got:%x% & ping -n 30 127.0.0.1 >nul"）
// pane send <id> --text hello --enter；pane capture <id> 重试到含 "got:hello"

#[test] fn missing_pane_exits_4()
// pane capture nosuch → 退出码 4，stderr 含 "berth:"

#[test] fn daemon_unreachable_exits_1()
// 不起 daemon，设 BERTH_NO_AUTOSTART=1（Task 3 起才有自动拉起；这个变量让测试在 Task 3 之后仍然有效）：berth ls → 退出码 1

#[test] fn close_removes_the_pane()
// pane new → pane close <id> --grace 500ms → ls --json 最终为空
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty -p berthd && cargo test -p berth-cli`
Expected: 编译失败（crate 不存在）。

- [ ] **Step 3: 实现**。`BERTH_NO_AUTOSTART` 在 Task 2 只是被读取（无自动拉起时它没有区别）。

- [ ] **Step 4: 运行确认通过**

Run: `cargo build -p berth-pty -p berthd && cargo test -p berth-cli`
Expected: 5 个测试通过。

- [ ] **Step 5: 提交**

```bash
git add Cargo.toml Cargo.lock crates/berth-cli
git commit -m "feat(cli): berth 命令骨架与 pane 子命令"
```

---

### Task 3: daemon 拉起器与 `daemon` 子命令

**Files:**
- Create: `crates/berth-cli/src/launch.rs`
- Modify: `crates/berth-cli/src/commands.rs`、`crates/berthd/src/main.rs`（无参数运行与 `--foreground` 等价；拉起时由 launcher 传 `--foreground`）
- Test: `crates/berth-cli/tests/daemon.rs`

**Interfaces:**
- Produces（`berth_cli::launch`，crate 内 `pub(crate)`）：
  - `fn berthd_exe() -> Result<PathBuf, String>`：`BERTHD_EXE` 或与 `berth` 同目录
  - `enum LaunchMode { Systemd, Setsid, Windows }`，写入 `<run_dir>/berthd.launch`
  - `fn spawn_detached(paths: &Paths) -> Result<LaunchMode, String>`：日志轮转、按 Global Constraints 选方式拉起、写 `berthd.launch`；Windows 上 `CreateProcess` 带 `CREATE_BREAKAWAY_FROM_JOB` 失败（`ERROR_ACCESS_DENIED`）时返回错误「当前终端的作业对象不允许子进程脱离（常见于 Windows Terminal / VS Code 的某些配置）；daemon 会随终端关闭而结束，已放弃启动」
  - `fn ensure_daemon(paths: &Paths) -> Result<Client, String>`：先 `Client::connect`；失败且未设 `BERTH_NO_AUTOSTART` 时 `spawn_detached` 后每 50 ms 重试，5 秒内连不上返回错误（附日志路径）
- 子命令：`daemon start`（已在运行时打印「已在运行」退出 0）；`daemon stop`（发 `StopDaemon`，等 socket 不可连，最多 5 秒）；`daemon status [--json]`（运行与否、instance、pane 数、socket、日志路径、拉起方式；不在运行时退出码 1）
- 除 `daemon stop` / `daemon status` 外的所有子命令改用 `ensure_daemon`

- [ ] **Step 1: 写失败的测试** `crates/berth-cli/tests/daemon.rs`：

```rust
#[test] fn autostarted_daemon_outlives_the_cli()
// 不预先起 daemon：berth pane new -- sh -c 'sleep 30' 成功（自动拉起）；CLI 进程已结束后
// berth daemon status --json → running == true；
// Unix：读 berthd.launch 得到 setsid（macOS）或 systemd / setsid（Linux）；用 `ps -o sid= -p <daemon pid>` 与测试进程的会话 id 比较，不同
// （daemon pid：status 的 JSON 里给出——HelloAck 没有 pid，status 从 `<run_dir>/berthd.pid` 读，daemon 启动时写入）

#[test] fn stop_then_status_reports_not_running()
// 自动拉起 → daemon stop → status 退出码 1、JSON running == false

#[test] fn start_twice_is_fine()
// daemon start；daemon start → 都退出 0，第二次输出含「已在运行」

#[test] fn log_is_rotated_when_large()
// 预先写一个 11 MiB 的 <data_dir>/logs/berthd.log → daemon start → 存在 berthd.log.1 且 berthd.log 小于 1 MiB
```

（因此 `berthd` 启动时把自己的 pid 写进 `<run_dir>/berthd.pid`，这一行加到 `crates/berthd/src/server.rs` 的 `serve` 里、拿到锁之后；`daemon status --json` 输出 `{"running","pid","instance","panes","socket","log","launch"}`。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty -p berthd && cargo test -p berth-cli --test daemon`
Expected: 失败（没有自动拉起与 `daemon` 子命令）。

- [ ] **Step 3: 实现**。Unix `setsid`：`Command` 的 `pre_exec` 里调 `setsid()`，标准输入接 `/dev/null`，标准输出与错误接日志文件；`spawn` 后不等待（父进程退出后由 init 回收）。Linux 的 `systemd-run`：先运行 `systemctl --user is-system-running --quiet` 判断可用（退出码 0 或 1 都算可用，命令不存在或连不上用户实例算不可用），再 `systemd-run --user --collect --quiet --unit berthd-<tag> --setenv=BERTH_RUN_DIR=… --setenv=BERTH_DATA_DIR=… --setenv=BERTH_PTY_EXE=…（若调用方设置了） -p StandardOutput=append:<log> -p StandardError=append:<log> -- <berthd> --foreground`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo build -p berth-pty -p berthd && cargo test -p berth-cli`
Expected: daemon 4 个、cli 5 个通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-cli crates/berthd
git commit -m "feat(cli): daemon 拉起（setsid / systemd-run / Windows 脱离 Job）与 daemon 子命令"
```

---

### Task 4: `berth attach`

**Files:**
- Create: `crates/berth-cli/src/attach.rs`、`src/tty.rs`（raw 模式与尺寸：`#[cfg(unix)]` rustix termios，`#[cfg(windows)]` 控制台 API）
- Modify: `src/commands.rs`
- Test: `crates/berth-cli/tests/attach.rs`

**Interfaces:**
- Consumes: Task 1 的 `Client::attach` / `AttachSession`；`term_core::attach::detach_sequence`；Task 3 的 `ensure_daemon`
- Produces（crate 内）：
  - `tty::RawMode::enter() -> io::Result<RawMode>`（Drop 恢复）；Unix：`tcgetattr` 保存、`make_raw`、`tcsetattr`；SIGINT / SIGTERM / SIGHUP 与 panic hook 也恢复（同 `tools/berth-rec` 的做法）。Windows：保存并设置输入 `ENABLE_VIRTUAL_TERMINAL_INPUT`（去掉行输入、回显、处理输入）与输出 `ENABLE_VIRTUAL_TERMINAL_PROCESSING`
  - `tty::size() -> Option<(u16, u16)>`
  - `attach::run(pane: &str, force: bool, detach_key: u8) -> i32`（返回退出码）：进入 raw 模式；`Client::attach(pane, size)`；输出线程把 `AttachEvent::Output` 原样写到标准输出；输入线程读标准输入：遇到脱离键时等它在 1 秒内再出现一次——再出现就脱离，否则把挂起的那个字节照常发出；尺寸线程每 250 ms 比较 `tty::size()`，变化时 `resize`。退出路径：
    - 脱离：发 `Detach`，写 `detach_sequence(当前模式)`，恢复 raw，打印「已脱离 <pane>」，退出码 0
    - `Detached { PaneExited }`：写复原序列，恢复，打印「pane <id> 已退出」，退出码 0
    - `Detached { TakenOver }`：同上，提示「被另一个 attach 接管」，退出码 0
    - 连接断开（`Closed`）：复原、打印「daemon 连接已断开，pane 仍在运行」，退出码 1
  - 「当前模式」：attach 端在本地用一个 `term_core::Terminal` 喂同样的输出字节来跟踪模式（输出量与 pane 相同，解析成本可接受），脱离时 `detach_sequence(local.modes())`
  - `--detach-key`：接受 `^\`（默认）或 `^<字母>`，换算成控制字节

- [ ] **Step 1: 写失败的测试** `crates/berth-cli/tests/attach.rs`（`#![cfg(unix)]`：在 `berth_pty::pty::Pty` 里运行 `berth attach`，测试从主端读写，扮演用户的终端）：

```rust
#[test] fn attach_shows_pane_and_forwards_input()
// pane new -- sh -c 'echo ready; read x; echo "got:$x"; sleep 30'
// 在 PTY 里 spawn `berth attach <id>`；主端输出里出现 "ready"；向主端写 "hi\r"；出现 "got:hi"
// 写 0x1c 0x1c → 进程退出码 0；输出末尾含 "\x1b[?2004l"（复原序列）与 "已脱离"

#[test] fn single_detach_key_is_forwarded()
// pane new -- sh -c 'stty raw -echo; dd bs=1 count=1 2>/dev/null | od -An -tx1; sleep 30'
// attach；写一个 0x1c；1.5 秒内主端输出出现 "1c"（单个脱离键在 1 秒后被转发）；attach 仍在运行；再写 0x1c 0x1c 脱离

#[test] fn daemon_death_restores_terminal()
// attach 后 kill -9 daemon（pid 从 berthd.pid）→ attach 退出码 1；输出含 "daemon 连接已断开"；
// 退出后主端 tcgetattr 的 lflag 含 ICANON 与 ECHO（raw 模式已恢复）

#[test] fn attach_to_missing_pane_exits_4()
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty -p berthd -p berth-cli && cargo test -p berth-cli --test attach`
Expected: 失败（`attach` 未实现）。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过**

Run: `cargo build -p berth-pty -p berthd -p berth-cli && cargo test -p berth-cli`
Expected: attach 4 个通过（仅 Unix）；其余通过。Windows 上 `cargo clippy` 通过（attach 的 Windows 分支只验证编译）。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-cli
git commit -m "feat(cli): berth attach（raw 模式、脱离键、尺寸跟随、终端复原）"
```

---

### Task 5: CI、文档与 Mac 真机验收

**Files:**
- Modify: `.github/workflows/ci.yml`（`Build berth-pty` 步骤改为 `cargo build -p berth-pty -p berthd -p berth-cli --locked`）、`docs/10-agent-cli.md`（第 2 节标出 S1 已实现的子命令与退出码）、`docs/spike-report.md`（新增「S1 验收」一节，结论由 Step 3 填写）

- [ ] **Step 1: 全量验证**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo clippy --workspace --exclude berthd --exclude berth-cli --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
Expected: 全部通过、无警告（berth-cli 依赖 berthd → rusqlite bundled，本机交叉检查同样排除，由 CI 覆盖）。

- [ ] **Step 2: 提交并跑 CI**

```bash
git add .github/workflows/ci.yml docs/10-agent-cli.md
git commit -m "ci: 构建 berth-cli；docs/10 标出 S1 已实现的命令"
git push && gh workflow run ci --ref main
```

Expected: 四个作业全绿。

- [ ] **Step 3（人工）: Mac 真机验收**（规格第 6 节）

`cargo build --release -p berth-pty -p berthd -p berth-cli`，把 `target/release` 加进 PATH：
1. 在 Rex 里 `berth pane new -- claude`，`berth attach <id>`，正常使用 Claude Code（打字、多行粘贴、Esc、权限确认）。
2. `Ctrl+\ Ctrl+\` 脱离，再 attach：画面恢复，多行粘贴不会被提前提交。
3. 在 attach 中另开一个终端 `kill -9 $(cat <run_dir>/berthd.pid)`：attach 退出并提示；`berth daemon start` 后再 attach：Claude Code 仍在、画面恢复。
4. 在 pane 里开 vim，脱离再 attach，画面正确；脱离后终端没有残留的鼠标上报或备用屏。
5. 在 iTerm2 或 Terminal.app 里重复 1–2。

结果写进 `docs/spike-report.md` 的「S1 验收」一节并提交。

---

## 计划 4 完成标准

- `berth` 命令三平台编译通过、CI 全绿；Unix 上 attach 的 PTY 测试通过。
- 自动化测试证明：自动拉起的 daemon 与 CLI 脱离；attach 显示画面、转发输入、单个脱离键不被吞、daemon 被杀时终端复原。
- Mac 真机：在 Rex 里通过 `berth attach` 使用 Claude Code，`kill -9` daemon 后重新 attach，agent 仍在、画面与粘贴正常（S1 验收标准）。
