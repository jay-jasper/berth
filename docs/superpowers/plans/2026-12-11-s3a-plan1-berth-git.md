# S3a 计划 1：`berth-git`（影子仓库、快照、diff、回合记录） Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 一个不依赖 daemon 的库：给一个目录，找到它的 git 工作区，往 Berth 自己的影子仓库里拍快照、记录回合、算 diff；用户的 `.git` 一个字节都不动。

**Architecture:** 新 crate `berth-git`，全部通过 `git` 命令行（`std::process::Command`），同步阻塞 API（调用方放进阻塞线程池）。四个模块：`cmd`（找 git、统一的调用环境）、`shadow`（定位工作区、影子仓库）、`snapshot`（捕获集）、`diff`、`turns`（ref 与元数据、保留）。测试在临时目录里用真实的 git 建仓库。

**Tech Stack:** Rust、git CLI（≥ 2.30）、serde / serde_json、thiserror。

**Spec:** `docs/superpowers/specs/2026-12-11-s3a-last-turn-diff-design.md`（§4、§5.2–5.6、§6）。

## Global Constraints

- 用户仓库零改动：不建 ref、不写对象、不改配置、不触发 hooks；测试用「快照前后 `.git` 下所有文件的路径与内容哈希相同」证明。
- 影子仓库：`<data_dir>/shadow/<repo-id>.git`，bare，目录 0700（Unix）；`objects/info/alternates` 写用户仓库 `objects` 的绝对路径。`repo-id` = 对用户仓库 git common dir 的规范路径字符串执行 `git hash-object --stdin` 的前 16 个十六进制字符（规格写的是 SHA-256；不为一个标识引入哈希依赖，记为 ruling）。
- 对影子仓库的每次调用：环境 `GIT_DIR=<影子>`、`GIT_WORK_TREE=<工作区根>`、`GIT_INDEX_FILE=<影子>/index-<工作区根路径的 hash-object 前 16 位>`、`GIT_OPTIONAL_LOCKS=0`、`GIT_TERMINAL_PROMPT=0`、`GIT_ADVICE=0`，清掉继承来的 `GIT_*`；参数 `-c core.hooksPath=<影子>/no-hooks`（空目录）、`-c core.fsmonitor=false`、`-c gc.auto=0`、`-c core.excludesFile=<影子>/excludes-<同上哈希>`、从用户本地配置读到的 `core.autocrlf` / `core.eol`（有才传）；工作目录设为工作区根。
- 在用户仓库里只执行只读命令（`rev-parse`、`merge-base`、`ls-files`、`config --get`、`hash-object --stdin`），都加 `-c core.fsmonitor=false -c core.hooksPath=<影子>/no-hooks`、`GIT_OPTIONAL_LOCKS=0`。
- 捕获集（规格 5.3）：已跟踪（用户 index）∪ 未跟踪未忽略 − 密钥类 − 超过 `MAX_FILE = 1 MiB` − 嵌套仓库。密钥模式：`.env`、`.env.*`、`*.pem`、`*.key`、`id_rsa*`、`id_ed25519*`、`*.p12`、`*.pfx`。原因文案：`secret`、`too_large`、`nested_repo`。
- 不捕获的路径：不在快照里、不在 diff 里，只在 `uncaptured` 列表里；一旦不捕获要从专用 index 移除。
- diff：`git diff --no-color --no-ext-diff --no-textconv -M`，加 `-c diff.noprefix=false -c diff.mnemonicPrefix=false`；patch 超过 `MAX_PATCH = 4 MiB` 截断。
- 回合 ref：`refs/berth/turns/<pane>/<n>/base`、`…/head`；元数据是 commit message 里的一行 JSON。保留每个 pane 最近 `KEEP_TURNS = 50` 轮。
- git 最低版本 2.30；探测不到或太旧 → `GitError::Unavailable(原因)`。
- 路径一律用 `-z` 输出解析；传给 git 的路径列表用 `--pathspec-from-file=- --pathspec-file-nul`（经 stdin），不拼进命令行。

## Review Focus

1. 文件名带空格、换行、引号、非 UTF-8、以 `-` 开头：快照与 diff 都正确（Task 2 `odd_file_names`）。
2. 工作区路径本身带空格或非 ASCII（Task 1 `locate_handles_odd_paths`）。
3. 用户正在 rebase / merge 中、index 有冲突、detached HEAD、还没有任何提交的仓库：快照不失败；`--uncommitted` 在没有 HEAD 时把全部文件算作新增（Task 2 `unborn_and_conflicted_repos`，Task 3 `uncommitted_without_head`）。
4. 两个线程同时对同一个影子仓库拍快照：不损坏（调用方负责串行，库里用锁文件兜底；Task 2 `concurrent_snapshots_do_not_corrupt`）。
5. 用户仓库被删、alternates 失效：返回 `stale`，不 panic（Task 4 `missing_objects_are_reported_stale`）。

---

### Task 1: crate、git 调用、定位与影子仓库

**Files:**
- Create: `crates/berth-git/Cargo.toml`、`src/lib.rs`、`src/cmd.rs`、`src/shadow.rs`、`tests/common/mod.rs`、`tests/shadow.rs`

**Interfaces:**
- Produces:
  - `pub enum GitError { Unavailable(String), NotARepo, Failed { cmd: String, code: Option<i32>, stderr: String }, Io(std::io::Error) }`（thiserror）
  - `pub struct Git { /* exe、版本 */ }`；`Git::probe() -> Result<Git, GitError>`（`PATH` 里的 `git`，环境变量 `BERTH_GIT_EXE` 优先；解析 `git version X.Y…`）；`pub fn version(&self) -> (u32, u32)`
  - `pub struct Worktree { pub root: PathBuf, pub common_dir: PathBuf, pub repo_id: String, pub tree_key: String }`（`tree_key` = 工作区根路径的 hash 前 16 位）
  - `pub fn locate(git: &Git, dir: &Path) -> Result<Worktree, GitError>`：`git -C dir rev-parse --show-toplevel --git-common-dir`（相对路径按 `dir` 解析后规范化）；不在仓库里 → `NotARepo`
  - `pub struct Shadow { /* git、worktree、dir */ }`；`Shadow::open(git: &Git, data_dir: &Path, wt: &Worktree) -> Result<Shadow, GitError>`：不存在则 `git init --bare`、写 alternates、建 `no-hooks` 目录、设权限；已存在则核对 alternates（用户仓库搬了位置就重写）。`pub fn dir(&self) -> &Path`
  - `pub(crate) fn Shadow::git(&self, args) -> Command` / `run(...) -> Result<Vec<u8>, GitError>`、`run_stdin(...)`：按 Global Constraints 设环境与 `-c`；`pub(crate) fn Shadow::user(&self, args)`：在用户仓库里跑只读命令。
  - 测试辅助（`tests/common/mod.rs`）：`pub fn repo(name) -> (TempDir 路径, Git)`（`git init`、设 `user.name` / `user.email`、初始提交）、`pub fn write(root, rel, content)`、`pub fn commit_all(root, msg)`、`pub fn fingerprint(git_dir) -> BTreeMap<String, u64>`（`.git` 下每个文件的相对路径 → 内容哈希，用 `std::hash`）。

- [ ] **Step 1: 写失败的测试**（`tests/shadow.rs`）
  - `probe_finds_git`：`Git::probe()` 成功且版本 ≥ (2, 30)；`BERTH_GIT_EXE` 指向不存在的文件时是 `Unavailable`（用子进程环境或直接测内部的 `probe_at(path)`）。
  - `locate_finds_root_from_subdir`：在 `root/a/b` 里 `locate` → `root` 是仓库根的规范路径；临时目录本身（不是仓库）→ `NotARepo`。
  - `linked_worktree_shares_repo_id`：`git worktree add` 出的第二个工作区 `repo_id` 相同、`root` 与 `tree_key` 不同。
  - `locate_handles_odd_paths`：仓库目录名 `我的 repo` → 成功。
  - `shadow_is_bare_with_alternates`：`Shadow::open` 后 `<data>/shadow/<repo-id>.git/objects/info/alternates` 的内容是用户 `objects` 的绝对路径；Unix 上目录权限 `0o700`；再 `open` 一次不报错；用户 `.git` 的 `fingerprint` 不变。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berth-git` → 编译失败（crate 是空的）。
- [ ] **Step 3: 实现**
- [ ] **Step 4: 运行通过**：`cargo test -p berth-git && cargo clippy -p berth-git --all-targets -- -D warnings`
- [ ] **Step 5: 提交** `feat(berth-git): git 调用、工作区定位与影子仓库`

### Task 2: 快照

**Files:**
- Create: `crates/berth-git/src/snapshot.rs`、`tests/snapshot.rs`

**Interfaces:**
- Consumes: Task 1 的 `Shadow`。
- Produces:
  - `pub enum Reason { Secret, TooLarge, NestedRepo }`（serde：`secret` / `too_large` / `nested_repo`）
  - `pub struct Uncaptured { pub path: String, pub reason: Reason, pub size: u64 }`（路径用 `/`，非 UTF-8 时 lossy）
  - `pub struct Snapshot { pub commit: String, pub tree: String, pub uncaptured: Vec<Uncaptured> }`
  - `impl Shadow { pub fn snapshot(&self, message: &str) -> Result<Snapshot, GitError> }`：拍一张，`message` 原样作为 commit message（Task 4 放 JSON）。commit 没有 parent。
  - `pub fn Shadow::tree_files(&self, treeish: &str) -> Result<Vec<String>, GitError>`（`git ls-tree -r -z --name-only`；测试与计划 2 用）

- [ ] **Step 1: 写失败的测试**（`tests/snapshot.rs`；每个用例末尾都断言用户 `.git` 的 `fingerprint` 没变）
  - `captures_tracked_untracked_and_deletions`：改一个已跟踪文件、加一个未跟踪文件、删一个已跟踪文件 → 快照的文件列表正好如此。
  - `ignored_files_stay_out_but_forced_ones_stay_in`：`.gitignore` 里 `*.gen`；`a.gen` 未跟踪 → 不在；`forced.gen` 用 `git add -f` 提交过 → 在。用户 `.git/info/exclude` 里的模式同样生效。
  - `secrets_and_large_files_are_uncaptured`：未跟踪的 `.env`、已提交的 `config/.env.local`、`big.bin`（1 MiB + 1 字节）→ 都不在快照的文件列表里，`uncaptured` 里各一条且原因、大小正确；影子仓库的对象库里没有它们的内容（`git cat-file --batch-all-objects` 的对象里找不到那段特征字符串）。
  - `file_growing_past_limit_leaves_the_index`：先拍一张（`grow.txt` 小）；把它写到超过上限再拍 → 第二张里没有它、`uncaptured` 有它，且新内容不在影子对象库里。
  - `nested_repos_are_skipped_and_listed`：子目录里 `git init` 且没有提交的仓库、另一个有提交的仓库 → 快照成功，两者都不在，`uncaptured` 里原因 `nested_repo`。
  - `symlinks_are_not_followed`（Unix）：指向工作区外文件的符号链接 → 快照里是模式 `120000` 的条目，外面文件的内容不在影子对象库。
  - `odd_file_names`（Unix）：`sp ace.txt`、`-dash.txt`、`quo"te.txt`、`new\nline.txt` → 都在。
  - `unborn_and_conflicted_repos`：还没有提交的仓库（只有未跟踪文件）→ 成功；制造一次合并冲突后 → 成功（冲突文件按工作区内容进快照）。
  - `local_repo_config_commands_never_run`：用户仓库本地配置 `core.fsmonitor=<一个会创建标记文件的脚本>`、`core.hooksPath=<带 pre-commit 的目录>` → 拍快照后标记文件不存在。
  - `crlf_checkout_is_clean`：用户本地 `core.autocrlf=true`、文件以 CRLF 在工作区 → 快照的 tree 与用户 HEAD 的 tree 相同（`git diff --quiet` 无差异）。
  - `second_snapshot_is_incremental_and_deduplicated`：没改动时两张快照的 `tree` 相同；未改动的已提交文件的 blob 不在影子自己的 `objects` 里（只在 alternates）。
  - `concurrent_snapshots_do_not_corrupt`：两个线程各拍 5 张 → 都成功，最后 `git fsck` 影子仓库通过。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berth-git --test snapshot` → 编译失败。
- [ ] **Step 3: 实现 `Shadow::snapshot`**，按这个顺序（各步为什么必要见规格 5.2、5.3 的「已验证」）：

```text
0. 取影子仓库目录下的锁文件（create_new，带超时重试；拍完删除），串行化同一影子仓库的快照。
1. 生成 excludes 文件 = 用户 info/exclude + 用户全局 excludes 文件（`git config --global --get core.excludesFile`，
   没有则 $XDG_CONFIG_HOME/git/ignore 或 ~/.config/git/ignore）+ 密钥模式。
2. 嵌套仓库 = `git ls-files -o --exclude-standard -z` 里以 `/` 结尾的条目（git 不进入内嵌仓库，
   把它们列成目录）∪ 专用 index 里模式 160000 的条目。
3. 强制捕获 = 用户仓库里 `git ls-files -c -i --exclude-standard -z`（已跟踪但被忽略）。
4. 密钥 = 专用 index 里与未跟踪文件里匹配密钥模式的路径
   （`ls-files -c -i --exclude-from=<密钥模式文件> -z` 与 `ls-files -o -i --exclude-from=… -z`）∪ 第 3 步里匹配密钥模式的。
5. 超大 = 候选文件（`ls-files -o -m -z --exclude-standard` ∪ 第 3 步）里 symlink_metadata 是普通文件且长度 > MAX_FILE 的。
6. 不捕获 = 2 ∪ 4 ∪ 5。`git rm --cached -r -q --ignore-unmatch --pathspec-from-file=-`（不捕获的路径）。
7. `git add -A --pathspec-from-file=-`：路径规格是 `.` 加上每个不捕获路径的 `:(exclude,literal)<path>`。
8. `git add -f --pathspec-from-file=-`：第 3 步减去不捕获的（空集则跳过）。
9. `git write-tree`；`git commit-tree <tree> -m <message>`（`GIT_AUTHOR_*` / `GIT_COMMITTER_*` 设为固定的 Berth 身份）。
```

- [ ] **Step 4: 运行通过**：`cargo test -p berth-git && cargo clippy -p berth-git --all-targets -- -D warnings`
- [ ] **Step 5: 提交** `feat(berth-git): 工作区快照与捕获集`

### Task 3: diff

**Files:**
- Create: `crates/berth-git/src/diff.rs`、`tests/diff.rs`

**Interfaces:**
- Consumes: Task 2 的 `Snapshot`、`Uncaptured`。
- Produces:
  - `pub enum FileStatus { Added, Modified, Deleted, Renamed, TypeChanged }`
  - `pub struct FileDiff { pub path: String, pub old_path: Option<String>, pub status: FileStatus, pub insertions: u32, pub deletions: u32, pub binary: bool }`
  - `pub struct Diff { pub files: Vec<FileDiff>, pub patch: String, pub truncated: bool }`
  - `impl Shadow { pub fn diff(&self, base: &str, head: &str, exclude: &[String], stat_only: bool) -> Result<Diff, GitError> }`：`base` / `head` 是 commit 或 tree；`exclude` 里的路径两端都排除；`stat_only` 时 `patch` 为空。`base` 为 `EMPTY_TREE`（`pub const`，git 的空 tree id）时全部算新增。
  - `pub fn Shadow::user_head_tree(&self) -> Result<Option<String>, GitError>`（没有提交 → None）
  - `pub fn Shadow::merge_base_tree(&self, reference: &str) -> Result<String, GitError>`（`git merge-base <ref> HEAD` 再取它的 tree；ref 不存在 → `Failed`）

- [ ] **Step 1: 写失败的测试**（`tests/diff.rs`）
  - `diff_lists_files_and_counts`：两张快照之间改一个文件（+2 −1）、加一个、删一个 → `files` 三条，状态与增删行数正确；`patch` 以 `diff --git a/` 开头并包含改动的行。
  - `renames_are_detected`：`git mv` 式的改名（内容不变）→ 一条 `Renamed`，`old_path` 正确。
  - `binary_files_have_no_patch_body`：含 NUL 的文件变化 → `binary == true`，增删为 0，`patch` 里是 `Binary files … differ`。
  - `excluded_paths_do_not_appear`：`exclude = ["secret.txt"]` → 它不在 `files` 也不在 `patch` 里。
  - `stat_only_skips_patch`；`patch_is_truncated_at_limit`（造一个 > 4 MiB 的文本改动：多个 < 1 MiB 的文件）→ `truncated == true` 且 `patch.len() <= MAX_PATCH`，截断点在行边界。
  - `uncommitted_matches_git_status`：提交后改一个文件、加一个未跟踪文件 → `diff(user_head_tree, snapshot)` 正好两条；干净工作区 → 空。
  - `uncommitted_without_head`：没有提交的仓库 → `user_head_tree() == None`，用 `EMPTY_TREE` 作 base 时全部是 `Added`。
  - `merge_base_diff`：`main` 上一个提交后开分支再提交再改工作区；`merge_base_tree("main")` 对快照 → 包含分支上的提交与未提交的改动，不包含 `main` 之后的提交。
  - `user_diff_config_does_not_change_format`：全局配置 `diff.noprefix=true`（用 `GIT_CONFIG_GLOBAL` 指向测试文件；git < 2.32 时跳过）→ patch 仍是 `a/`、`b/` 前缀。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berth-git --test diff`
- [ ] **Step 3: 实现**（`git diff --raw -z --numstat -M` 解析文件列表；需要 patch 时再跑一次 `-p`）
- [ ] **Step 4: 运行通过**：`cargo test -p berth-git && cargo clippy -p berth-git --all-targets -- -D warnings`
- [ ] **Step 5: 提交** `feat(berth-git): 快照之间、未提交与相对分支的 diff`

### Task 4: 回合记录、失效检查与保留

**Files:**
- Create: `crates/berth-git/src/turns.rs`、`tests/turns.rs`
- Modify: `docs/04-git-engine.md`、`docs/decisions/ADR-0007-baseline-shadow-repo.md`（加「S3a 的实际做法」附注：全用 git CLI、专用 index、捕获集的三条实现规则、repo-id 的算法）

**Interfaces:**
- Consumes: Task 2、Task 3。
- Produces:
  - `#[derive(Serialize, Deserialize)] pub struct TurnMeta { pub pane: String, pub n: u64, pub agent: String, pub root: String, pub started_ms: u64, pub ended_ms: Option<u64>, pub low_precision: bool, pub interrupted: bool }`
  - `pub struct Turn { pub meta: TurnMeta, pub base: String, pub head: Option<String>, pub uncaptured: Vec<Uncaptured> }`（`meta` 取 head 的，没有 head 取 base 的；`uncaptured` 是两端的并集，按路径去重）
  - `impl Shadow`：
    - `pub fn begin_turn(&self, meta: &TurnMeta) -> Result<Turn, GitError>`：拍快照（message = `{"turn": meta, "uncaptured": […]}` 的一行 JSON），写 `refs/berth/turns/<pane>/<n>/base`。
    - `pub fn begin_turn_at(&self, meta: &TurnMeta, base_commit: &str) -> Result<Turn, GitError>`：不拍新快照，用已有的 commit 作基准（Codex 用上一轮的 head；被打断时用同一张）。
    - `pub fn end_turn(&self, meta: &TurnMeta) -> Result<Turn, GitError>`：拍快照写 `…/head`；`end_turn_at(meta, head_commit)` 同理。base 不存在 → `Failed`。
    - `pub fn turns(&self, pane: Option<&str>) -> Result<Vec<Turn>, GitError>`：`git for-each-ref` 读出（`pane` 为 None 时所有 pane），按 `(pane, n)` 升序。message 解析失败的 ref 跳过。
    - `pub fn prune(&self, pane: &str, keep: usize) -> Result<usize, GitError>`：删掉该 pane 最旧的、超出 `keep` 的回合的 ref，返回删掉的回合数。
    - `pub fn drop_pane(&self, pane: &str) -> Result<(), GitError>`；`pub fn gc(&self) -> Result<(), GitError>`（`git gc --prune=now --quiet`）。
    - `pub fn is_complete(&self, commit: &str) -> Result<bool, GitError>`：`git rev-list --objects --missing=print <commit>` 没有以 `?` 开头的行。
  - `pub fn overlapping(turns: &[Turn], t: &Turn) -> bool`：`turns` 里有别的 pane、同一个 `root`、时间区间与 `t` 相交（没结束的区间到正无穷）。
  - pane id 进 ref 名之前校验：只允许 `[A-Za-z0-9_-]`，否则 `Failed`（防止 ref 注入）。

- [ ] **Step 1: 写失败的测试**（`tests/turns.rs`）
  - `begin_and_end_record_a_turn`：`begin_turn` → 改文件 → `end_turn` → `turns(Some(pane))` 一条，`head` 有值，`diff(base, head)` 正好是改动；元数据来回一致。
  - `changes_between_turns_are_not_in_the_next_turn`：第 1 轮结束后改 `user.txt`，第 2 轮 `begin_turn` → 改 `agent.txt` → `end_turn`；第 2 轮的 diff 只有 `agent.txt`。
  - `begin_turn_at_reuses_a_commit`：用第 1 轮的 head 作第 2 轮的 base → 第 2 轮的 diff 包含两轮之间的改动。
  - `open_turn_has_no_head`：只 `begin_turn` → `head == None`。
  - `turns_survive_reopen`：重新 `Shadow::open` 后 `turns` 还在。
  - `prune_keeps_the_newest`：记 5 轮、`prune(pane, 3)` → 返回 2，剩下 n = 3、4、5；别的 pane 不受影响。
  - `uncaptured_union_is_reported`：base 时有 `.env`，head 时多了一个超大文件 → `Turn.uncaptured` 两条。
  - `overlap_is_detected`：同一 root 两个 pane 区间相交 → true；不同 root 或不相交 → false；没结束的回合与之后开始的相交。
  - `bad_pane_ids_are_rejected`：`"a/../b"`、`"x y"` → `Failed`。
  - `missing_objects_are_reported_stale`：记一轮（base 引用了只在用户对象库里的 blob）→ 把影子的 alternates 文件清空 → `is_complete(base) == false`，不 panic。
  - `gc_keeps_referenced_snapshots`：`prune` 后 `gc()`，保留的回合 `is_complete` 仍为 true、diff 仍可算。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p berth-git --test turns`
- [ ] **Step 3: 实现**
- [ ] **Step 4: 写文档附注**
- [ ] **Step 5: 全量检查**：`cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
- [ ] **Step 6: 提交并推送** `feat(berth-git): 回合记录、保留与失效检查；docs: S3a 的 git 做法`；触发 CI 并看三平台结果。
