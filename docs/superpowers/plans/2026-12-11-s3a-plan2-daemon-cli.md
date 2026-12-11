# S3a 计划 2：回合接线与 `berth diff` / `berth turns` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** agent 的回合边界 hook 到来时 daemon 让 `berth-git` 拍快照、记录回合；`berth diff` 看本轮 / 指定一轮 / 未提交 / 相对分支的改动，`berth turns` 列出回合。

**Architecture:** `berthd::turns::Engine` 是同步、无 daemon 状态的一层（给 pane、目录、时间，调 `berth-git`；回合的编号与开闭状态每次都从影子仓库的 ref 读出，所以 daemon 重启不丢）。daemon 起一个专用的 git 工作线程，所有 git 操作排队在上面执行（天然串行），结果作为消息回到状态线程；回合边界的 hook 回复延后到快照完成或 1 秒。协议加两个请求（diff、turns），CLI 加两个命令。

**Tech Stack:** Rust、`berth-git`、tokio（定时）、std 线程 + mpsc。

**Spec:** `docs/superpowers/specs/2026-12-11-s3a-last-turn-diff-design.md`（§2、§5.4–5.6、§6）。

## Global Constraints

- 回合边界只认 hook：Claude Code `UserPromptSubmit` 开始；`Stop`、`StopFailure` 结束；`SessionEnd` 与 pane 退出把开着的回合收尾。上一轮还开着又来 `UserPromptSubmit`：用这次的快照同时收尾上一轮（标 `interrupted`）并作为新一轮的基准。
- Codex（`notify` 的 `agent-turn-complete`）：每次完成算一轮结束，基准是这个 pane 上一轮的结束快照，标 `low_precision`；这个 pane 还没有任何回合时，这次只拍一张快照记为第 0 轮的结束（之后的回合以它为基准），不产生 diff（规格写的是「第一次出现 agent 状态时拍」；简化为第一次完成时拍，记为 ruling）。
- 工作区根：依次取 hook 载荷里的 `cwd`、pane 根进程的当前目录、pane 创建时的 cwd。
- 快照在 hook 调用内完成：拍完再回复 hook；超过 `SNAPSHOT_WAIT = 1 s` 先回复，这一轮标 `low_precision`。快照失败或不在 git 仓库里：不记录，hook 照常成功、无额外输出。`berth hook` 现有的输出（SessionStart 的上下文）不受影响。
- 不捕获的路径在 diff 两端都排除：`Engine` 调 `Shadow::diff` 时必须把两端 `uncaptured` 的并集作为 `exclude` 传入（计划 1 审查的提醒）。
- 保留：每次回合结束后 `prune(pane, 50)`；每个影子仓库至多每小时 `gc` 一次；pane 已不存在且最后一轮结束超过 7 天的，回合删除（每小时检查一次，只针对本次运行打开过的影子仓库）。
- git 不可用（没有或版本太旧）：回合功能整体关闭，`berth diff` / `berth turns` 报 `git 不可用：<原因>`（`Reason::Unsupported`）。
- 协议只加不改；新消息进黄金样例并更新基准。
- CLI：`berth diff [--pane P] [--turn N | --since-turn N | --uncommitted | --base REF] [--stat] [--json]`；`berth turns [--pane P] [--json]`。`--pane` 缺省取 `BERTH_PANE_ID`；都没有时 `--uncommitted` / `--base` 用当前目录，回合类请求报「要指定 --pane」（退出码 2）。不在 git 仓库里：退出码 4，文案「不在 git 仓库里」。
- 人读输出第一行说明两端与标注：`本轮（第 N 轮）期间工作区的变化` / `未提交的改动` / `相对 <REF> 的改动`，后面按需跟 `· 精度低`、`· 与另一轮重叠，结果包含其他 agent 的修改`、`· 被打断`、`· 未捕获 K 个文件`、`· 已截断`；`stale` 时只输出「此轮的基准已失效」并以退出码 3 结束。然后是 patch（stdout 是终端时 `+` 行绿、`-` 行红、`@@` 行青）；`--stat` 每个文件一行 `+a -d path`（改名 `old → new`，二进制 `bin path`）。

## Review Focus

1. daemon 重启后：之前的回合还能列出与 diff；重启时开着的回合在下一个事件到来时正确收尾（Task 2 `state_is_rebuilt_from_refs`）。
2. agent 在回合中途 `cd` 到别的目录、或 hook 的 `cwd` 在仓库的子目录里：回合仍记在同一个工作区根上（Task 2 `subdirectory_cwd_maps_to_the_same_root`）。
3. 快照很慢：hook 在 2 秒内返回，回合仍被记录并标精度低（Task 3 `slow_snapshot_does_not_block_the_hook`）。
4. pane 不在 git 仓库里：hook 照常，`berth diff` 给出明确的报错而不是空结果（Task 3 `outside_a_repo_is_reported`）。
5. 两个 pane 在同一工作区同时跑：各自的回合互不串号，结果带重叠标注（Task 2 `two_panes_overlap`）。

---

### Task 1: 协议与客户端请求

**Files:**
- Modify: `crates/term-proto/src/msg.rs`、`src/samples.rs`、`schema/baseline.txt`
- Modify: `crates/berth-client/src/client.rs`
- Test: `crates/term-proto/tests/msg.rs`

**Interfaces:**
- Produces（term-proto）：
  - `message DiffRequest { string pane = 1; string dir = 2; oneof base { uint64 turn = 3; uint64 since_turn = 4; bool latest_turn = 5; bool uncommitted = 6; string reference = 7; } bool stat_only = 8; }`
  - `enum DiffFileStatus { Unspecified = 0, Added = 1, Modified = 2, Deleted = 3, Renamed = 4, TypeChanged = 5 }`
  - `message DiffFile { string path = 1; string old_path = 2; DiffFileStatus status = 3; uint32 insertions = 4; uint32 deletions = 5; bool binary = 6; }`
  - `message UncapturedFile { string path = 1; string reason = 2; uint64 size = 3; }`（`reason`：`secret` / `too_large` / `nested_repo`）
  - `message DiffReply { string base_label = 1; string head_label = 2; repeated DiffFile files = 3; string patch = 4; bool truncated = 5; repeated UncapturedFile uncaptured = 6; bool low_precision = 7; bool overlaps = 8; bool stale = 9; bool interrupted = 10; uint64 turn = 11; }`
  - `message TurnsRequest { string pane = 1; }`；`message TurnInfo { uint64 n = 1; string agent = 2; string root = 3; uint64 started_ms = 4; uint64 ended_ms = 5; bool open = 6; bool low_precision = 7; bool interrupted = 8; bool overlaps = 9; uint32 files_changed = 10; }`；`message TurnsReply { repeated TurnInfo turns = 1; }`
  - `request::Req::Diff(DiffRequest)` tag 11、`request::Req::Turns(TurnsRequest)` tag 12；`response::Resp::Diff(DiffReply)` tag 12、`response::Resp::Turns(TurnsReply)` tag 13。
- Produces（berth-client）：`Client::request(&mut self, req: request::Req, timeout: Duration) -> Result<response::Resp, ClientError>`（`Error` 响应转成 `ClientError::Rejected`；`capture` 改为用它）。

- [ ] **Step 1: 写失败的测试**：`diff_request_roundtrip`（每种 base 各一个 `Request`、一个带文件 / 未捕获 / 全部标志的 `DiffReply`、`TurnsReply` 编解码相等）；samples 加 `Request.Diff`、`Request.Turns`、`Response.Diff`、`Response.Turns`。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p term-proto`
- [ ] **Step 3: 实现**（daemon 对新请求先回 `Unsupported`）；`BERTH_UPDATE_SCHEMA=1 cargo test -p term-proto --test compat`
- [ ] **Step 4: 运行通过**：`cargo test -p term-proto -p berth-client && cargo build --workspace --all-targets`
- [ ] **Step 5: 提交** `feat(proto): diff 与 turns 请求`

### Task 2: `berthd::turns::Engine`

**Files:**
- Create: `crates/berthd/src/turns.rs`（`lib.rs` 加 `pub mod turns;`；`Cargo.toml` 加 `berth-git`）
- Test: `crates/berthd/tests/turns.rs`（真实 git；测试辅助从 `berth-git/tests/common` 复制需要的几个函数）

**Interfaces:**
- Consumes: `berth-git` 的 `Git`、`locate`、`Shadow`、`TurnMeta`、`Turn`、`overlapping`、`EMPTY_TREE`、`KEEP_TURNS`。
- Produces:
  - `pub enum TurnsError { Unavailable(String), NotARepo, NoSuchTurn, NeedPane, Git(String) }`（`Display` 即给用户看的文案）
  - `pub enum Base { Turn(u64), SinceTurn(u64), LatestTurn, Uncommitted, Ref(String) }`
  - `pub struct Engine`：`Engine::new(data_dir: PathBuf) -> Engine`（内部 `Git::probe()`，失败记住原因）；`Engine::with_git(data_dir, git)`（测试用）。
    - `pub fn begin(&mut self, pane: &str, agent: &str, dir: &Path, now_ms: u64) -> Result<Turn, TurnsError>`：`locate(dir)`；从 ref 读这个 pane 的回合；有开着的 → 新一轮 `begin_turn`，再对旧的 `end_turn_at(…, 新 base)` 且 `interrupted = true`；编号 = 已有最大 n + 1（从 1 开始）。记住 pane → 工作区根。
    - `pub fn end(&mut self, pane: &str, dir: &Path, now_ms: u64, late: bool) -> Result<Option<Turn>, TurnsError>`：工作区根优先用记住的（没有才 `locate(dir)`）；没有开着的回合 → `Ok(None)`；`end_turn`，`low_precision |= late`；之后 `prune(pane, KEEP_TURNS)`。
    - `pub fn complete(&mut self, pane: &str, agent: &str, dir: &Path, now_ms: u64) -> Result<Option<Turn>, TurnsError>`（Codex）：按 Global Constraints；第 0 轮只有 head（用 `begin_turn` + `end_turn_at` 同一张，`started_ms == ended_ms`）。
    - `pub fn mark_late(&mut self, pane: &str)`：这个 pane 开着的回合的基准没赶上 hook 回复 → `end` 时标精度低。
    - `pub fn turns(&mut self, pane: &str, dir: &Path) -> Result<Vec<TurnInfo>, TurnsError>`（`term_proto::msg::TurnInfo`；`overlaps` 用同一影子仓库里所有 pane 的回合算；`files_changed` 是 `diff(..., stat_only)` 的文件数，开着的回合为 0；第 0 轮不列出）。
    - `pub fn diff(&mut self, pane: Option<&str>, dir: &Path, base: &Base, stat_only: bool) -> Result<DiffReply, TurnsError>`：按规格 5.5；head 需要「现拍」时用 `Shadow::snapshot`；`exclude` 传两端未捕获的并集；任一端 `!is_complete` → `stale = true`、无 files / patch。`pane` 为 None 时只支持 `Uncommitted` / `Ref`，否则 `NeedPane`。
    - `pub fn forget_pane(&mut self, pane: &str)`；`pub fn maintain(&mut self, alive: &[String], now_ms: u64)`：每小时一次的 gc 与 7 天清理。
  - `pub const SNAPSHOT_WAIT: Duration = Duration::from_secs(1);`

- [ ] **Step 1: 写失败的测试**（`crates/berthd/tests/turns.rs`）
  - `begin_end_then_latest_diff`：`begin` → 改文件 → `end` → `diff(LatestTurn)` 的 files 正好是改动，`turn == 1`，`base_label` / `head_label` 非空；`turns()` 一条、`files_changed == 1`、`open == false`。
  - `between_turn_edits_are_excluded`：两轮之间改 `user.txt` → 第 2 轮的 diff 没有它；`diff(SinceTurn(1))` 有两轮的改动与 `user.txt`。
  - `open_turn_diffs_against_live_worktree`：`begin` → 改文件（不 `end`）→ `diff(LatestTurn)` 有改动；`turns()` 里 `open == true`。
  - `interrupted_turn_is_closed_by_the_next_begin`：`begin`、改 a、`begin`、改 b、`end` → 两轮；第 1 轮 `interrupted`、diff 只有 a；第 2 轮只有 b。
  - `codex_completions_chain`：`complete`（第一次，不产生回合）→ 改 a → `complete` → `turns()` 一条、`low_precision`、diff 有 a。
  - `late_base_marks_low_precision`：`begin`、`mark_late`、`end(…, false)` → `low_precision`。
  - `state_is_rebuilt_from_refs`：`begin` 后丢掉 `Engine`、新建一个（同一 data_dir）→ `end` 成功收尾；`begin` 编号接着走。
  - `subdirectory_cwd_maps_to_the_same_root`：`begin(dir = root/sub)`、`end(dir = 另一个不相干的目录)` → 仍然收尾在 `root`（用记住的根）。
  - `two_panes_overlap`：p1、p2 在同一工作区交错 `begin` / `end` → 两者的回合都 `overlaps`，编号各自从 1 开始。
  - `uncommitted_and_ref`：`diff(None, dir, Uncommitted)` 与 `diff(None, dir, Ref("main"))`；`diff(None, dir, LatestTurn)` → `NeedPane`；`Ref("nope")` → `Git(_)`。
  - `uncaptured_paths_never_show`：仓库里提交过 `.env` → `diff(Uncommitted)` 的 files 不含它、`uncaptured` 里有它。
  - `stale_base_is_flagged`：记一轮后清空影子的 alternates → `diff(Turn(1))` 的 `stale == true`、files 为空。
  - `not_a_repo_and_no_turn`：临时目录 → `begin` 是 `NotARepo`；仓库里 `diff(Turn(9))` 是 `NoSuchTurn`；`end` 没有开着的回合 → `Ok(None)`。
  - `retention_prunes_old_turns`：记 52 轮 → `turns()` 是 50 条（n = 3..=52）。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berthd --test turns`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：`cargo test -p berthd --test turns && cargo clippy -p berthd --all-targets -- -D warnings`
- [ ] **Step 5: 提交** `feat(berthd): 回合引擎（begin / end / complete / diff / turns）`

### Task 3: daemon 接线与 CLI

**Files:**
- Modify: `crates/berthd/src/daemon.rs`、`crates/berthd/src/server.rs`、`crates/berthd/src/procs.rs`（`pub fn cwd_of(pid: u32) -> Option<PathBuf>`：macOS `proc_pidinfo(PROC_PIDVNODEPATHINFO)`、Linux `/proc/<pid>/cwd`、Windows None）
- Modify: `crates/berth-cli/src/cli.rs`、`commands.rs`；Create: `crates/berth-cli/src/diff.rs`
- Test: `crates/berth-cli/tests/diff.rs`（新，Unix）、`crates/berthd/src/procs.rs` 的 tests

**Interfaces:**
- Consumes: Task 1 的协议、Task 2 的 `Engine`。
- Produces:
  - daemon：一个专用线程拥有 `Engine`，经 `std::sync::mpsc` 收 `GitJob { Begin, End, Complete, MarkLate, Diff, Turns, ForgetPane, Maintain }`，结果以 `ToDaemon::GitDone { … }` 回到状态线程。
  - `on_hook`：`claude` 的 `UserPromptSubmit` → `Begin`；`Stop` / `StopFailure` → `End`；`SessionEnd` → `End`；`codex` 的 `notify` 且载荷 `type == "agent-turn-complete"` → `Complete`。前两类的 hook 回复延后：返回 `None`（同 Feed 的机制），`GitDone` 到来或 `SNAPSHOT_WAIT` 定时到时（先到者）ack；定时先到则发 `MarkLate`。`--wait` 的 Feed 请求与回合 hook 互不影响（事件不同）。
  - pane 退出 / 移除：`End`（不延后任何回复）与 `ForgetPane`。每小时一个 `Maintain`（带当前存活的 pane id）。
  - `on_request`：`Diff` / `Turns` 排进工作线程，结果到来时回 `Response`；pane 用 `find` 解析（前缀也行）；目录 = pane 根进程的 `cwd_of`，取不到用 pane 记录的 cwd；`dir` 请求原样用。
  - CLI：`berth diff`、`berth turns`，输出格式按 Global Constraints；`--json` 是 `DiffReply` / `TurnsReply` 的直译（字段名同协议，`status` 为小写单词）。
  - 测试调节：环境变量 `BERTH_GIT_EXE`（`Git::probe` 已支持）指向一个包装脚本可以让 git 变慢。

- [ ] **Step 1: 写失败的测试**
  - procs：`cwd_of_self`（Unix）：`cwd_of(std::process::id())` 等于当前目录的规范路径。
  - `tests/diff.rs`（Unix；用 `common` 的 daemon 辅助；在临时目录里 `git init` 一个仓库，pane 的 cwd 设为它——`berth pane new --cwd <repo> -- sh -c '…'`）：
    - `turn_diff_end_to_end`：pane 脚本 `berth hook UserPromptSubmit --agent claude </dev/null; echo changed > f.txt; berth hook Stop --agent claude </dev/null; sleep 30` → `berth turns --pane <id> --json` 10 秒内有一条 `open == false`；`berth diff --pane <id> --json` 的 files 是 `f.txt`、`turn == 1`；`berth diff --pane <id>` 的输出第一行含「本轮（第 1 轮）期间工作区的变化」且有 `+changed`；`--stat` 输出 `+1 -0 f.txt`。
    - `uncommitted_from_cwd`：不经 pane，`berth diff --uncommitted` 在仓库目录里运行（`current_dir`）→ 列出改动；`--base main` 同理。
    - `outside_a_repo_is_reported`：pane 的 cwd 是普通临时目录，跑同样的 hook → `berth diff --pane <id>` 退出码 4、stderr 含「不在 git 仓库里」；hook 本身退出 0（脚本里把 `$?` 写进文件）。
    - `slow_snapshot_does_not_block_the_hook`：daemon 以 `BERTH_GIT_EXE=<睡 3 秒再 exec 真 git 的脚本>` 启动（`start_daemon_with`）；pane 脚本记录 `berth hook UserPromptSubmit` 的耗时（`date +%s` 前后差）→ 小于 3；之后 `Stop`、等回合出现 → `low_precision == true`。
    - `turns_requires_a_pane`：没有 `--pane` 也没有 `BERTH_PANE_ID` 时 `berth turns` 退出码 2。
    - `daemon_restart_keeps_turns`：记一轮后 `berth daemon stop`，再 `berth turns --pane <id>`（自动拉起 daemon；pane 已不在，所以用 `--dir <repo>` 定位——给 `berth turns` / `berth diff` 加 `--dir`，与 `--pane` 配合时表示「这个 pane 在这个目录的仓库里的回合」）→ 仍有那一条。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berthd --lib procs && cargo test -p berth-cli --test diff`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：同上；`cargo test -p berthd -p berth-cli` 全绿；`cargo clippy --workspace --all-targets -- -D warnings`。
- [ ] **Step 5: 提交** `feat: 回合边界接线，berth diff 与 berth turns`

### Task 4: 文档与全量检查

**Files:**
- Modify: `docs/10-agent-cli.md`（`berth diff`、`berth turns` 标注已实现与实际参数）
- Modify: `docs/04-git-engine.md` 第 3.3 节（S3a 实际的回合边界与 Codex 的简化）
- Modify: `docs/spike-report.md`「S2 验收（待做）」改为「S2 / S3a 验收（待做）」，加规格 §6 的三项手动验收。
- Modify: `crates/berth-cli/src/skill.rs` 的 SKILL 文本：加一行 `berth diff`（agent 可以自查本轮改动）。

- [ ] **Step 1: 写文档**
- [ ] **Step 2: 全量检查**：`cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
- [ ] **Step 3: 提交并推送** `docs: S3a 回合与 diff`；触发 CI 并看三平台结果（失败就修）。
