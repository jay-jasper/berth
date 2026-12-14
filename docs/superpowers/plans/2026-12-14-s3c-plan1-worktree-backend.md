# S3c 计划 1：worktree 后端与 `berth worktree` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** daemon 认识仓库与 worktree（以 git 为准、Berth 存元数据），能在后台新建（含 `.worktreeinclude`、`shared_dirs`、经审批的 `setup` 与默认 pane）与删除（含 `archive`、关 pane、保留分支），有工作区状态与仓库命令审批，读 `berth.toml`（含捕获配置）；`berth worktree` / `berth repo` 与 `--worktree` 选项可用。窗口在计划 2。

**Architecture:** `berth-git` 加 `worktrees.rs`（列表 / 新建 / 删除 / 分支 / 状态）与 `include.rs`（`.worktreeinclude` 计划与复制、共享目录链接），`Shadow` 的捕获参数可配置。`berthd` 加 `repoconf.rs`（`berth.toml`）、`approvals.rs`（审批记录）、`worktrees.rs`（仓库与 worktree 的元数据、SQLite、状态镜像与新建 / 删除的步骤机）。所有 git 与文件操作在 git 线程上；新建 / 删除的每一步完成后回到状态线程更新 `WorktreeState`（补丁），需要开 pane、关 pane 的步骤在状态线程做。

**Tech Stack:** Rust、git CLI、`toml`（新依赖，MIT/Apache-2.0）、`sha2`（若工作区还没有）、rusqlite。

**Spec:** `docs/superpowers/specs/2026-12-14-s3c-worktree-design.md`（§2–§5.7、§5.9、§6 自动化）。

## Global Constraints

- worktree 清单以 `git worktree list --porcelain -z` 为准（`-z` 不可用时按行解析）；Berth 的元数据（状态、备注、创建者、进度）存在 SQLite 表 `worktrees (repo TEXT, path TEXT, status TEXT, comment TEXT, by_berth INTEGER, created_ms INTEGER, PRIMARY KEY(repo, path))`；仓库存在 `repos (root TEXT PRIMARY KEY, hidden INTEGER)`。git 里已没有的 worktree 在刷新时删掉其元数据。
- worktree id：`<repo-id>:<tree-key>`（S3a 的两个哈希）；命令行也接受路径或分支名（同仓库内唯一时）。
- 默认路径：`<主 checkout 父目录>/<仓库目录名>.worktrees/<分支名里 / 换成 ->`；已存在 → 冲突（退出码 3）。
- 新建步骤（规格 5.3）：校验 → `git worktree add -b B P BASE` → 读主 checkout 的 `berth.toml` 与 `.worktreeinclude` → 复制被忽略且匹配的文件（不覆盖、不复制已跟踪的，预算 2 GiB / 5 万个条目）→ 链接 `shared_dirs` → 审批检查 → `setup`（「准备」pane）→ 默认 pane。进度 `{step, done, total, error}`；失败停下并保留现场，`retry` 从失败的那一步继续。
- 删除步骤（规格 5.4）：主 checkout 拒绝 → `archive`（需已批准，5 分钟上限，失败拒绝；`force` 跳过）→ 未提交改动 / 未跟踪文件拒绝（列前 20 个；`force` 照删）→ 关闭这个 worktree 的全部 pane（最多等 10 秒）→ `git worktree remove [--force]` → 分支：`delete_branch` 用 `-d`、`force_delete_branch` 用 `-D` → 清理批注存储与影子仓库里这个工作区的 ref / index。
- 仓库命令 = (仓库, 种类 `setup` / `archive` / `tab:<title>`, 文本)；批准记录 `data_dir/approvals.json`（0600，tmp+rename）：`repo_id → kind → [sha256 hex]`。批准只接受窗口连接或不在任何 pane 进程树里的命令行；pane 里的 → 拒绝「agent 不能批准仓库命令」（3）。
- 工作区状态 `todo|in-progress|in-review|completed`，备注最多 200 字符；pane 里的调用方只能设自己 pane 所属的 worktree（3）。
- `berth.toml` 解析失败当作空并给出「berth.toml 第 N 行：…」；未知键忽略（记日志）；`clone_dirs` 认得但不执行；`[capture] extra_secret_patterns` 只支持内置的三种写法（`*后缀`、`前缀*`、全名），`max_file_bytes` ≤ 16 MiB。
- pane 的 `worktree`：新建时按 cwd 定位工作区根，等于某个已知 worktree 的路径（或在其下）就归它；之后不变。daemon 重启后对存活的 pane 重新计算一次。
- 不在 pane 里自动执行任何仓库命令，除非已批准。
- 协议只加不改；新消息进黄金样例并更新基准。

## Review Focus

1. `berth.toml` 被改（`setup` 换了一条命令）之后新建：不运行，出审批；批准后才运行。
2. 在一个 agent pane 里 `berth worktree approve`、`berth worktree rm` 另一个 worktree、`berth worktree set` 另一个 worktree：全部拒绝。
3. 删除时 worktree 里有未提交改动、未跟踪文件、未合并的分支：不丢任何东西（除非明确强制）。
4. `.worktreeinclude` 写了 `*`：只复制被忽略的文件、不超过预算、不覆盖。
5. 新建到一半（复制时）daemon 被杀：重启后这个 worktree 显示失败并可重试或删除。

---

### Task 1: `berth-git` 的 worktree 操作

**Files:** Create `crates/berth-git/src/worktrees.rs`；Modify `lib.rs`；Test `crates/berth-git/tests/worktrees.rs`。

```rust
pub struct WorktreeInfo { pub path: PathBuf, pub head: String, pub branch: Option<String>, pub main: bool, pub prunable: bool }
pub fn list_worktrees(repo: &Path) -> Result<Vec<WorktreeInfo>, GitError>;
pub fn check_branch_name(repo: &Path, branch: &str) -> Result<(), GitError>;      // git check-ref-format --branch
pub fn branch_exists(repo: &Path, branch: &str) -> Result<bool, GitError>;
pub fn add_worktree(repo: &Path, path: &Path, branch: &str, base: &str) -> Result<(), GitError>;
pub fn dirty_files(worktree: &Path, limit: usize) -> Result<Vec<String>, GitError>; // status --porcelain -z，不含被忽略的
pub fn remove_worktree(repo: &Path, path: &Path, force: bool) -> Result<(), GitError>;
pub fn delete_branch(repo: &Path, branch: &str, force: bool) -> Result<(), GitError>;
pub fn main_root(any_worktree: &Path) -> Result<PathBuf, GitError>;               // 主 checkout 根
pub fn default_worktree_path(main: &Path, branch: &str) -> PathBuf;
```

- 所有调用走 `user()`（不碰影子环境），只读命令之外的（add / remove / branch -d）也直接作用于用户仓库——这是用户要求的操作。
- [ ] 测试：列出主 checkout 与新加的；`add` 后分支与路径正确；分支名非法拒绝；`dirty_files` 有未跟踪 / 修改时非空、只有被忽略的文件时为空；`remove` 脏的拒绝、`force` 成功；`delete_branch` 未合并拒绝、`force` 成功；外部 `git worktree add` 能被列出；默认路径的 `/` 替换。
- [ ] 实现；`cargo test -p berth-git --test worktrees`；提交 `feat(berth-git): worktree 列表、新建与删除`。

### Task 2: `.worktreeinclude`、共享目录、可配置的捕获

**Files:** Create `crates/berth-git/src/include.rs`；Modify `snapshot.rs`（`Capture`）、`shadow.rs`、`lib.rs`；Test `crates/berth-git/tests/include.rs`、`tests/snapshot.rs` 加一条。

```rust
pub struct IncludePlan { pub files: Vec<PathBuf> /* 相对主 checkout */, pub bytes: u64, pub truncated: bool }
pub const INCLUDE_MAX_BYTES: u64 = 2 << 30; pub const INCLUDE_MAX_ENTRIES: usize = 50_000;
/// 匹配 `.worktreeinclude`（gitignore 语法）且被 git 忽略、未被跟踪的文件。
pub fn include_plan(main: &Path) -> Result<IncludePlan, GitError>;   // ls-files -o -i --exclude-from=.worktreeinclude -z，再 check-ignore --stdin -z
pub fn copy_included(main: &Path, dst: &Path, plan: &IncludePlan, progress: &mut dyn FnMut(usize)) -> std::io::Result<Vec<PathBuf> /* 实际复制的 */>;
pub fn link_shared(main: &Path, dst: &Path, dir: &str) -> Result<(), String>;   // 只接受已存在、被忽略的目录
pub struct Capture { pub extra_secret_patterns: Vec<String>, pub max_file: u64 }
impl Shadow { pub fn with_capture(self, c: Capture) -> Self; }
```

- [ ] 测试：只复制被忽略且匹配的；已跟踪的、未忽略的不复制；目标已存在不覆盖；`!` 否定模式；超过条目预算时 `truncated`；共享目录：不存在 / 未忽略的拒绝，成功时是链接；捕获：追加的模式生效、`max_file` 调小后大文件进 `uncaptured`。
- [ ] 实现；提交 `feat(berth-git): .worktreeinclude 复制、共享目录与可配置的捕获`。

### Task 3: `berth.toml` 与审批记录

**Files:** Create `crates/berthd/src/repoconf.rs`、`crates/berthd/src/approvals.rs`；Modify `crates/berthd/Cargo.toml`（`toml`、`sha2`）、`Cargo.toml`（workspace 依赖）、`lib.rs`。

```rust
pub struct RepoConf { pub setup: Vec<String>, pub archive: Vec<String>, pub shared_dirs: Vec<String>,
    pub agent_start_immediately: bool, pub tabs: Vec<Tab { title, command }>, pub clone_dirs: Vec<String>,
    pub capture: berth_git::Capture, pub warnings: Vec<String> }
pub fn load(main: &Path) -> RepoConf;                     // 没有文件 = 默认；错误进 warnings
pub struct RepoCommand { pub kind: String, pub text: String, pub hash: String }
impl RepoConf { pub fn commands_for_new(&self) -> Vec<RepoCommand>; pub fn archive_commands(&self) -> Vec<RepoCommand>; }
pub struct Approvals { /* path, map */ }
impl Approvals { pub fn load(data_dir) -> Self; pub fn approved(&self, repo_id, &RepoCommand) -> bool;
    pub fn approve(&mut self, repo_id, &[RepoCommand]) -> io::Result<()>; pub fn revoke(&mut self, repo_id) -> io::Result<()>; }
```

- [ ] 单测：全字段解析；缺文件；语法错误给行号；未知键警告；`max_file_bytes` 超限截到 16 MiB 并警告；哈希随文本变化；批准 / 撤销 / 重新加载；文件权限 0600（Unix）。
- [ ] 实现；提交 `feat(berthd): berth.toml 与仓库命令审批记录`。

### Task 4: 协议

**Files:** Modify `crates/term-proto/src/msg.rs`、`src/samples.rs`、`tests/msg.rs`、`schema/baseline.txt`；客户端忽略新 op（`berth-client` `apply_patch` 维护 `repos` / `worktrees`；`berth-ui-model` 先忽略）。

- `RepoState { root, id, hidden, warnings }`；`WorktreeState { id, repo, path, branch, head, main, status, comment, by_berth, progress: Option<WorktreeProgress { step, done, total, error }>, pending: Vec<RepoCommandProto { kind, text, hash }> }`；`Snapshot.repos`、`Snapshot.worktrees`；`StateOp` 加 `UpsertRepo`、`RemoveRepo { root }`、`UpsertWorktree`、`RemoveWorktree { id }`；`PaneState.worktree`；`NewPane.worktree`（可选：给了就以它的路径为 cwd）。
- 请求：`WorktreeNew { repo, branch, base, no_setup }`、`WorktreeRetry { id }`、`WorktreeRemove { id, force, delete_branch, force_delete_branch }`、`WorktreeSet { id, status, comment, has_status, has_comment }`、`WorktreeApprove { repo, revoke, list }`、`RepoAdd { path }`、`RepoRemove { root }`、`WorktreeList { repo }`；响应 `WorktreeReply { message, worktree: Option<WorktreeState>, dirty: Vec<String>, commands: Vec<RepoCommandProto> }`。
- [ ] 样例覆盖全部新消息；基准更新；提交 `feat(proto): 仓库与 worktree`。

### Task 5: daemon 的仓库与 worktree 状态

**Files:** Create `crates/berthd/src/worktrees.rs`；Modify `state.rs`（`repos` / `worktrees` 镜像、`upsert_repo` 等）、`store.rs`（两张表、迁移）、`gitwork.rs`（`GitJob::Worktrees`）、`daemon.rs`（刷新时机、pane 的 `worktree`）。

- 刷新：启动、`RepoAdd`、新建 / 删除之后、pane 的工作区根落在新仓库时、窗口 `SetFocus`（节流 5 秒）。刷新在 git 线程上跑 `list_worktrees` + 读 `berth.toml`，结果回状态线程与 SQLite 合并成 `WorktreeState`。
- [ ] 测试（`crates/berthd/tests/worktrees.rs`，引擎层，不起 daemon）：加仓库 → 列出主 checkout；外部 `git worktree add` 后刷新出现、`remove` 后消失且元数据被删；pane 的 cwd 在 worktree 里 → 归属正确。
- [ ] 实现；提交 `feat(berthd): 仓库与 worktree 状态`。

### Task 6: 新建、删除、状态、审批

**Files:** Modify `crates/berthd/src/worktrees.rs`、`daemon.rs`、`gitwork.rs`。

- 新建的步骤机：git 线程上做 校验 / add / 复制 / 链接；状态线程做审批判断、开「准备」pane（`sh -c 'cmd1 && cmd2'`，Windows `cmd /c`；pane 的标题「准备」）、`agent_start = wait-for-setup` 时在准备 pane 退出码为 0 之后开默认 pane（非 0 不开，进度标错）。daemon 重启时，进度停在中间的 worktree 标「新建被打断」。
- 删除：git 线程上跑 `archive`（`sh -c`，5 分钟超时，输出前 4 KB 进回复）、`dirty_files`；状态线程关 pane 并等待；再回 git 线程 `remove_worktree` / `delete_branch` / 清理影子 ref 与批注文件。
- `WorktreeSet`、`WorktreeApprove` 的调用方检查用 `procs::owner_pane`（S2 已有）。
- [ ] 测试（`crates/berthd/tests/worktrees.rs` 继续）：新建 → 进度依次走完、`.env` 被复制；未批准时 `pending` 非空、不开准备 pane；批准后运行；删除：主 checkout 拒绝、脏的拒绝列出文件、`force` 成功、archive 失败拒绝、批注文件被删；状态 / 审批的调用方限制（单测 `owner_pane` 的判断函数）。
- [ ] 实现；提交 `feat(berthd): worktree 的新建、删除、状态与审批`。

### Task 7: 命令行

**Files:** Create `crates/berth-cli/src/worktree.rs`；Modify `cli.rs`、`commands.rs`（`pane new --worktree`、`ls --worktree`、`diff --worktree`）；Test `crates/berth-cli/tests/worktree.rs`。

- [ ] 端到端：`repo add` → `worktree new --branch x --wait` → `ls --json` 有它、路径正确、`.env` 在 → `pane new --worktree` 的 cwd 是它 → `worktree set --status in-review` → `rm` 有未提交改动时 3 并列出 → `rm --force` → 目录不在、分支还在；pane 里的 `berth worktree approve` 3；`berth.toml` 的 setup 未批准时 `new --wait` 返回并提示要审批，`approve` 后 `retry`（`berth worktree new` 对同名重试）跑完。
- [ ] 实现；提交 `feat(cli): berth worktree 与 berth repo`。

### Task 8: 文档与全量检查

- [ ] docs/04 第 2 节加 S3c 的实际做法；docs/10 标出已实现的命令；`skill.rs` 加 `berth worktree set --status`。
- [ ] fmt、clippy（含 Windows 交叉）、`cargo test --workspace`、冒烟；提交 `docs: S3c worktree 后端`，推送，CI 三平台（失败就修）。
