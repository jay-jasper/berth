# S3b 计划 1：审查后端（批注、回传、回滚）与 `berth review` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** daemon 能保存批注、把批注组装成一段文字安全地交给 pane 里的 agent、按块回滚与撤销；`berth review` 命令行可用。窗口在计划 2。

**Architecture:** `berth-git` 补按文件 diff、单块补丁、往工作区应用补丁、撤销用的 ref 与读文件；`berthd::review` 是批注与回滚记录的存储与回传文本（纯逻辑 + JSON 文件）；所有审查操作在 git 线程上执行（要定位工作区、读快照）；发送的投递（agent 状态、括号粘贴、排队、超时、取消）在 daemon 的状态线程里。

**Tech Stack:** Rust、git CLI、serde_json、tokio（排队超时）。

**Spec:** `docs/superpowers/specs/2026-12-11-s3b-review-design.md`（§4、§5.2–5.5、§5.7、§6）。

## Global Constraints

- 批注与回滚记录按工作区保存在 `data_dir/review/<repo-id>-<tree-key>.json`（0600，写临时文件再改名）；每个工作区最多 `MAX_ANNOTATIONS = 500` 条批注、`MAX_REVERTS = 20` 条回滚记录（超过的回滚记录丢最旧的）；JSON 坏了当作空，并把坏文件改名为 `<名字>.bad-<unix_ms>` 保留。
- 批注字段：`id`（工作区内递增）、`path`、`scope`（`Line(n)` / `Lines(a, b)` / `File`）、`text`、`snippet`（最多 20 行、每行 200 字符）、`base_label`、`state`（`Draft` / `Sent { at_ms }` / `Resolved`）、`created_ms`、`pane`。`snippet` 从批注所针对的那一端取（基准是已结束的回合时取它的结束快照，否则取工作区文件）。
- 回滚记录：`id`、`path`、`old_start`、`old_lines`、`new_start`、`new_lines`、`at_ms`、`after_hash`（回滚后文件内容的 `git hash-object`，文件被删为空串）、`reported`、`undone`（撤销过；撤销且已报告过的下一批要说一句「用户撤销了…」，说过之后删除）。撤销用的快照只保留最近一次：`refs/berth/undo/latest`。
- 回传文本（确定性，黄金样例）：

  ```text
  以下是对本轮改动的审查意见，请逐条处理：

  File: <path>
  Line: <n>            | Lines: <a>-<b> | Scope: file
  Code:                （snippet 非空时；每行前加 4 个空格）
      <snippet>
  User comment: "<text>"      （text 里的 `"` 写成 `\"`，换行写成 `\n`）

  用户回滚了 <path>:<new_start>-<new_start + new_lines - 1>   （new_lines 为 0 时写 <path>:<new_start>）
  用户撤销了对 <path>:<…> 的回滚
  ```

  各条之间空一行；顺序：批注按 (path, 行号) 升序（整个文件的排在该文件最前），然后回滚、撤销按时间。包含全部草稿、全部未解决的已发送批注、未报告的回滚、已报告过的撤销。
- 投递规则（规格 5.4）：pane 不在或没活着 → 拒绝；没有 agent 状态（`PaneStatus` 为 None 或 state None）→ 拒绝；终端没开括号粘贴 → 拒绝；`Blocked` → 拒绝；`Working` → 排队（10 分钟、pane 退出、`CancelSend` 取消；投递时才组装内容）；`Idle` / `Done` / `Error` → 立即。投递：一次写入括号粘贴（`term.encode_paste`），然后另一次写入 `\r`（`no_submit` 时不写）。投递后：发出的草稿与未解决批注变为 `Sent { at_ms }`（已发送的更新时间），回滚记录标 `reported`，已报告的撤销删除。
- 拒绝文案：「这个 pane 里没有检测到 agent」「这个程序没有开启括号粘贴，没法安全地粘贴多行文字」「agent 正在等你回答，先处理它」「没有要发送的批注」「pane 已经不在了」。
- 回滚规则（规格 5.5）：agent 在跑时拒绝（「agent 还在跑，等这一轮结束再回滚」），撤销同理；只支持普通文本文件的新增 / 修改 / 删除里的块（改名、类型变化、二进制拒绝：「这类改动不能按块回滚」）；找不到完全相同的块 → 冲突「这一块已经变了，刷新后再试」；`git apply -R --check --whitespace=nowarn` 不过 → 冲突「这一块和工作区里的内容对不上了」；否则先钉撤销快照再 `git apply -R --whitespace=nowarn`（工作区根、带换行设置、不加 `--index`）。撤销：文件内容哈希与 `after_hash` 不同 → 拒绝「回滚之后这个文件又改过了，不能撤销」；否则从撤销快照恢复该文件（快照里没有则删除）。
- 退出码：冲突 / 被拒 3；找不到 4；用法 2。
- 协议只加不改；新消息进黄金样例并更新基准。

## Review Focus

1. 批注文字里有引号、换行、反斜杠、非 ASCII、很长：回传文本仍是确定的、可读的（Task 2 `batch_text_escapes`）。
2. 回滚一个新增文件的整块（文件被删）、一个删除文件的整块（文件被重建），再撤销（Task 1 `revert_added_and_deleted_files`、Task 4 `revert_and_undo_end_to_end`）。
3. 用户手改了那几行之后回滚：冲突、文件不变（Task 1 `conflicting_revert_leaves_file_untouched`）。
4. agent 在跑时发送、然后 pane 退出：排队被取消、批注仍是草稿、没有往已经不在的 pane 写东西（Task 4 `queued_send_is_dropped_when_pane_exits`）。
5. daemon 重启：批注与回滚记录还在；重启前排队的发送不会在重启后突然发出（Task 2 `store_survives_reload`；排队只在内存里——规格允许）。

---

### Task 1: `berth-git` 补的能力

**Files:**
- Modify: `crates/berth-git/src/diff.rs`、`src/turns.rs`（撤销 ref）、`src/lib.rs`
- Create: `crates/berth-git/src/hunk.rs`、`src/worktree.rs`、`tests/hunk.rs`

**Interfaces:**
- Produces:
  - `Shadow::file_diff(&self, base, head, path: &str) -> Result<Diff, GitError>`（只这一个路径，`-M` 关掉，按路径比较）。
  - `pub struct Hunk { pub old_start: u32, pub old_lines: u32, pub new_start: u32, pub new_lines: u32, pub text: String }`（`text` 是 `@@` 行起到下一个 `@@` 或文件结束为止的原文，含 `\ No newline at end of file`）。
  - `pub struct FilePatch { pub header: String, pub hunks: Vec<Hunk>, pub kind: PatchKind }`；`pub enum PatchKind { Modified, Added, Deleted, Other }`（`Other` = 改名、模式 / 类型变化、二进制）。
  - `pub fn parse_file_patch(patch: &str) -> Option<FilePatch>`：一个文件的统一 diff（`diff --git` 开头）。
  - `pub fn single_hunk_patch(fp: &FilePatch, index: usize) -> Option<String>`：header + 第 index 块。
  - `Shadow::apply_to_worktree(&self, patch: &str, reverse: bool, check_only: bool) -> Result<(), GitError>`：在工作区根执行 `git apply [-R] [--check] --whitespace=nowarn -`（补丁经 stdin），环境与 `shadow()` 相同（GIT_DIR 指影子仓库，所以用户 `.git` 不被碰，且有换行设置）。
  - `Shadow::pin_undo(&self, commit: &str) -> Result<(), GitError>`（写 `refs/berth/undo/latest`）、`Shadow::undo_commit(&self) -> Option<String>`。
  - `Shadow::read_file(&self, treeish: &str, path: &str) -> Result<Option<Vec<u8>>, GitError>`（不存在 → None；按换行设置把 blob 转回工作区格式：`git cat-file --filters <treeish>:<path>`）。
  - `Shadow::restore_file(&self, treeish: &str, path: &str) -> Result<(), GitError>`：内容写回工作区（不存在则删除工作区文件）；保留可执行位（tree 里模式是 100755 时 Unix 上设 0755）。
  - `Shadow::worktree_hash(&self, path: &str) -> Result<String, GitError>`（`git hash-object --no-filters`；文件不存在 → 空串）。
  - `Shadow::default_branch(&self) -> String`（`git symbolic-ref --short refs/remotes/origin/HEAD` 去掉 `origin/`；失败时有 `main` 用 `main`、否则 `master`、否则 `main`）。

- [ ] **Step 1: 写失败的测试**（`tests/hunk.rs`）
  - `parses_hunks`：一个三块的修改（含一个文件末尾无换行的块）→ 三个 `Hunk` 的四个数与 git 的 `@@` 行一致；`kind == Modified`；新增文件 → `Added` 一块 `-0,0 +1,N`；删除 → `Deleted`；改名（开启 -M 的 diff）与二进制 → `Other`。
  - `single_hunk_reverts_cleanly`：三块的改动只回滚第 2 块 → 工作区文件里第 1、3 块的改动还在、第 2 块恢复原样；用户 `.git` 的 fingerprint 不变。
  - `conflicting_revert_leaves_file_untouched`：拿到补丁后用户改了那几行 → `apply_to_worktree(…, true, true)` 是 `Failed`，文件内容不变。
  - `revert_added_and_deleted_files`：新增文件的整块回滚 → 文件被删；删除文件的整块回滚 → 文件被重建且内容正确。
  - `crlf_worktree_reverts`：用户本地 `core.autocrlf=true`、CRLF 文件 → 回滚成功，文件仍是 CRLF。
  - `undo_ref_and_restore`：`pin_undo(snapshot)` → `undo_commit()` 是它；改文件后 `restore_file(undo, path)` 恢复；快照里没有的路径 `restore_file` 删除工作区文件；`gc()` 之后 `undo_commit` 仍可读。
  - `worktree_hash_and_read_file`：`worktree_hash` 与 `git hash-object` 一致、不存在为空；`read_file` 读出快照里的内容、不存在为 None。
  - `default_branch_fallbacks`：没有远端、分支叫 `main` → `main`；只有 `master` → `master`。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berth-git --test hunk`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：`cargo test -p berth-git && cargo clippy -p berth-git --all-targets -- -D warnings`
- [ ] **Step 5: 提交** `feat(berth-git): 单块补丁、应用到工作区、撤销快照与读文件`

### Task 2: `berthd::review`（存储与回传文本）

**Files:**
- Create: `crates/berthd/src/review.rs`（`lib.rs` 加 `pub mod review;`）
- Test: 同文件 `mod tests`

**Interfaces:**
- Produces:
  - `#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)] pub enum Scope { Line(u32), Lines(u32, u32), File }`、`pub enum AnnState { Draft, Sent { at_ms: u64 }, Resolved }`、`pub struct Annotation { … }`、`pub struct RevertRecord { … }`（字段见 Global Constraints）。
  - `pub struct Store { path: PathBuf, pub annotations: Vec<Annotation>, pub reverts: Vec<RevertRecord>, next_id: u64 }`：`Store::load(path) -> Store`、`save(&self) -> io::Result<()>`、`annotate(…) -> Result<&Annotation, String>`（超过上限 → `Err("批注太多了（最多 500 条）")`）、`edit(id, text)`（已发送 / 已解决回到草稿）、`remove(id)`、`resolve(id, resolved)`（`resolved == false` 回到已发送；从没发送过的回到草稿）、`record_revert(rec)`、`latest_revert_mut()`。
  - `pub struct Batch { pub text: String, pub annotation_ids: Vec<u64>, pub revert_ids: Vec<u64> }`；`pub fn compose(store: &Store) -> Option<Batch>`（没有内容 → None）；`pub fn mark_sent(store: &mut Store, batch: &Batch, at_ms: u64)`。
  - `pub fn store_path(data_dir: &Path, repo_id: &str, tree_key: &str) -> PathBuf`。

- [ ] **Step 1: 写失败的测试**
  - `annotate_edit_remove_resolve`：状态转换按 Global Constraints；id 递增且删除后不复用。
  - `limit_is_enforced`：第 501 条是 `Err`。
  - `store_survives_reload`：存两条批注一条回滚记录 → `load` 回来相等；坏 JSON → 空 store、`.bad-*` 备份文件存在；Unix 上文件权限 0600。
  - `batch_text_golden`：两条行批注（一条 `Lines`）、一条整个文件、一条已解决（不出现）、一条已发送未解决（出现）、一条未报告的回滚（`new_lines` 为 0 与非 0 各一）、一条已报告且撤销的 → 文本与写死的黄金字符串逐字相等。
  - `batch_text_escapes`：text 含 `"`、换行、`\`、中文 → `User comment: "a \"b\"\nc \\ 中"`。
  - `mark_sent_updates_states`：发送后草稿变 `Sent`、回滚 `reported`、撤销过且已报告的记录被删除；再 `compose` → None（只剩已发送未解决的批注时仍会再发——规格要求「未解决的已发送批注在下一次发送时带上」，所以这里 `compose` 返回 Some；测试断言这一点）。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berthd --lib review`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：同上；clippy。
- [ ] **Step 5: 提交** `feat(berthd): 批注存储与回传文本`

### Task 3: 协议

**Files:**
- Modify: `crates/term-proto/src/msg.rs`、`src/samples.rs`、`schema/baseline.txt`；`crates/berth-client/src/client.rs`（`apply_patch` 忽略新 op）；ui-model 先忽略新 op。
- Test: `crates/term-proto/tests/msg.rs`

**Interfaces:**
- Produces:
  - `message ReviewScope { oneof kind { uint32 line = 1; LineRange lines = 2; bool file = 3; } }`、`message LineRange { uint32 start = 1; uint32 end = 2; }`
  - `message HunkRef { uint32 old_start = 1; uint32 old_lines = 2; uint32 new_start = 3; uint32 new_lines = 4; }`
  - `message ReviewRequest { string pane = 1; string dir = 2; oneof op { ReviewList list = 3; ReviewAnnotate annotate = 4; ReviewEdit edit = 5; ReviewRemove remove = 6; ReviewResolve resolve = 7; ReviewSend send = 8; ReviewCancelSend cancel_send = 9; ReviewRevert revert = 10; ReviewUndo undo = 11; } }`
    - `ReviewList {}`；`ReviewAnnotate { string path = 1; ReviewScope scope = 2; string text = 3; DiffRequest base = 4; }`（`base` 只用它的基准字段，决定 snippet 从哪一端取）；`ReviewEdit { uint64 id = 1; string text = 2; }`；`ReviewRemove { uint64 id = 1; }`；`ReviewResolve { uint64 id = 1; bool resolved = 2; }`；`ReviewSend { bool no_submit = 1; }`；`ReviewCancelSend {}`；`ReviewRevert { DiffRequest base = 1; string path = 2; HunkRef hunk = 3; bool check_only = 4; }`；`ReviewUndo {}`
  - `enum AnnotationState { Draft = 0; Sent = 1; Resolved = 2; }`
  - `message ReviewAnnotation { uint64 id = 1; string path = 2; ReviewScope scope = 3; string text = 4; string snippet = 5; string base_label = 6; AnnotationState state = 7; uint64 sent_ms = 8; uint64 created_ms = 9; string pane = 10; }`
  - `message ReviewRevertRecord { uint64 id = 1; string path = 2; HunkRef hunk = 3; uint64 at_ms = 4; bool reported = 5; bool undone = 6; }`
  - `message ReviewReply { repeated ReviewAnnotation annotations = 1; repeated ReviewRevertRecord reverts = 2; bool pending_send = 3; string message = 4; string root = 5; }`
  - `request::Req::Review(ReviewRequest)` tag 13；`response::Resp::Review(ReviewReply)` tag 14；`message ReviewChanged { string root = 1; }`，`state_op::Op::ReviewChanged` tag 8（不进快照）。
- [ ] **Step 1: 写失败的测试**：`review_roundtrip`（每种 op 各一个请求、带两种批注与回滚记录的回复、`ReviewChanged` 补丁）；samples 加 `Request.Review.*`（每种 op 一个）、`Response.Review`、`StatePatch.review_changed`。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p term-proto`
- [ ] **Step 3: 实现**（daemon 先回 `Unsupported`；`BERTH_UPDATE_SCHEMA=1` 更新基准）
- [ ] **Step 4: 运行通过**：`cargo test -p term-proto -p berth-client && cargo build --workspace --all-targets`
- [ ] **Step 5: 提交** `feat(proto): 审查请求与批注消息`

### Task 4: daemon 接线与 `berth review`

**Files:**
- Modify: `crates/berthd/src/turns.rs`（`Engine` 里的审查操作）、`src/gitwork.rs`、`src/daemon.rs`
- Modify: `crates/berth-cli/src/cli.rs`、`commands.rs`；Create: `crates/berth-cli/src/review.rs`
- Test: `crates/berthd/tests/turns.rs`（引擎层）、`crates/berth-cli/tests/review.rs`（新，Unix 端到端）

**Interfaces:**
- Consumes: Task 1–3。
- Produces:
  - `Engine`：`review(&mut self, pane: Option<&str>, dir: &Path, explicit_dir: bool, op: ReviewOp, now_ms: u64) -> Result<ReviewOutcome, TurnsError>`；`ReviewOp` 是协议 op 去掉 `Send` / `CancelSend` 之外的部分加 `Compose`（组装要发的一批）与 `MarkSent(Batch, at_ms)`；`ReviewOutcome { reply: ReviewReply, batch: Option<Batch>, changed: bool }`。工作区：回合类基准沿用 `berth diff` 的规则，`List` / `Annotate` 等用（explicit dir → pane 记住的工作区 → dir）。`Revert`：解析该文件的 diff（`Engine` 已有的基准逻辑 + `file_diff`），按四个数找块，按 Global Constraints 检查、钉撤销快照（现拍一张）、应用、记录（`after_hash`）。`Undo`：按 Global Constraints。
  - 新增 `TurnsError::Conflict(String)`（映射 `Reason::Busy` → 退出码 3）与 `TurnsError::NotFound(String)`。
  - git 线程：`GitJob::Review { conn: Option<u64>, req_id, pane, dir, explicit_dir, op, agent_working: bool }`——`agent_working` 由 daemon 在投递任务时填（回滚 / 撤销据此拒绝）；结果 `ToDaemon::ReviewDone { conn, req_id, outcome, intent }`（`intent`：普通回复 / 要投递的一批 / 投递后的标记）。
  - daemon：
    - `Send`：按 Global Constraints 判断；立即投递 → 排一个 `Compose` 任务，`ReviewDone` 带回 batch 后写进 pane，再排 `MarkSent`，最后回复请求方（`message`：「已发送」）；排队 → 记 `pending_sends[pane] = { root_dir, no_submit, deadline }`、回复「已排队，等 agent 空闲后发送」、起 10 分钟定时；`agent_signal` 的状态变化（`important` 分支）与 `agent_tick` 里 pane 的 agent 进入 Idle / Done / Error 时，有排队的就走一次立即投递（不再回复请求方）；变成 Blocked 时保留排队；pane 退出 / 移除时丢弃。
    - `CancelSend`：删掉排队，回复。
    - 其余 op 原样排到 git 线程。
    - 任何 `changed == true` 的结果：发一个 `StateOp::ReviewChanged { root }` 补丁。
  - CLI：`berth review annotate|ls|rm|resolve|send|revert|undo`（规格 5.7）；`revert --hunk K` 由 CLI 先发 `DiffRequest`（同基准、`stat_only = false`），用 `berth_git::parse_file_patch` 解析该文件的补丁取第 K 块的四个数，再发 `Revert`；`ls` 人读一行一条 `#id  状态  path:范围  正文前 60 字`，`--json` 为 `ReviewReply` 直译。
- [ ] **Step 1: 写失败的测试**
  - 引擎层（`crates/berthd/tests/turns.rs`）：`annotate_takes_snippet_from_the_right_side`（已结束回合的基准取结束快照里的行，回合之后工作区再改那行不影响 snippet）；`revert_then_undo`；`revert_refused_while_agent_working`（`agent_working = true` → `Conflict`）；`revert_refuses_renames_and_binaries`；`undo_refused_after_file_changed`；`compose_and_mark_sent`。
  - 端到端（`crates/berth-cli/tests/review.rs`，Unix；临时 git 仓库）：
    - `send_reaches_the_agent`：pane 里是一个「假 agent」脚本：先 `printf '\033[?2004h'`（开括号粘贴），再用 `berth hook SessionStart` 与 `berth hook Stop` 让状态变成 Done，然后 `cat > received.txt`；`berth review annotate --file README.md --line 1 --text '改掉"hello"' --pane <id>` → `berth review ls --json` 一条草稿 → `berth review send --pane <id>` 退出 0 → 10 秒内 `received.txt` 里有括号粘贴的起止序列（`\x1b[200~` / `\x1b[201~`）、黄金文本里的 `User comment: "改掉\"hello\""` 与末尾的 `\r`；`ls --json` 里状态是 `sent`。
    - `send_is_refused_without_an_agent`：普通 `sleep 30` 的 pane → `send` 退出码 3、stderr 含「没有检测到 agent」。
    - `send_is_refused_without_bracketed_paste`：假 agent 不开 2004 → 退出码 3、相应文案。
    - `queued_send_waits_for_idle`：假 agent 状态停在 Working（只发 `UserPromptSubmit`），`send` 退出 0 且提示已排队；之后脚本发 `Stop` → 10 秒内 `received.txt` 出现文本。
    - `queued_send_is_dropped_when_pane_exits`：Working 时 `send` 排队，然后 pane 退出 → 批注仍是 `draft`；（daemon 日志里没有写入错误不作要求）。
    - `revert_and_undo_end_to_end`：提交一个三行文件，pane 里一轮改第 2 行（hook 包住），`berth review revert --pane <id> --file f.txt --hunk 1` → 工作区文件回到原样、`ls --json` 的 reverts 一条；`berth review undo --pane <id>` → 改动回来；手改第 2 行后再 `revert` → 退出码 3、文件不变。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berthd --test turns && cargo test -p berth-cli --test review`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：同上；`cargo test -p berthd -p berth-cli`；clippy。
- [ ] **Step 5: 提交** `feat: 批注回传与按块回滚，berth review`

### Task 5: 文档与全量检查

**Files:**
- Modify: `docs/09-ui-blocks.md` 第 3 节（S3b 的实际做法：nsh 文字行、发送规则、回滚规则）、`docs/10-agent-cli.md`（`berth review` 的实际子命令）、`crates/berth-cli/src/skill.rs`（agent 可以用 `berth review annotate` 留言）。

- [ ] **Step 1: 写文档**
- [ ] **Step 2: 全量检查**：`cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
- [ ] **Step 3: 提交并推送** `docs: S3b 审查后端`；触发 CI，三平台结果（失败就修）。
