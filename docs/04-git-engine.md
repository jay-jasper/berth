# 04 Git 引擎

状态：设计。运行在 daemon 内（crate `berth-git`）。原方案中三处被纠正，这份文档按纠正后的写：

1. **「零 git exec，全 gix」不成立**：gitoxide 的 crate-status 里 `apply`、`stash`、`rebase` 都还没实现，hook 执行也没完成（已确认）。→ **读路径走 gix，写路径走 git CLI。**
2. **「游离 tree 写进 `.git/objects`、过期后被 `git gc` 自动回收，零侵入」是错的**：`gc.pruneExpire` 默认 `2.weeks.ago`，没被引用的对象两周后会被删，baseline 就悬空；用户手动 `git gc --prune=now` 会立刻删掉；把整个工作区写成 blob 还会把未跟踪的 `.env`、大文件写进用户的 `.git/objects`（已确认）。→ **baseline 用 ref 钉住，并存在影子仓库里。**
3. **「CoW 秒级拷贝 node_modules」要分平台讲**：见第 4 节。

> **S3a 的实际做法**（2026-12-11，[规格](superpowers/specs/2026-12-11-s3a-last-turn-diff-design.md)）：先**全部用 git 命令行**（crate `berth-git`），实测慢了再把读路径换成 gix，对外数据格式不变。快照 = 对影子仓库用专用 index 做 `git add -A` + `write-tree` + `commit-tree`（`GIT_DIR` 指向影子仓库、`GIT_WORK_TREE` 指向用户的工作区，所以用户仓库的本地配置不被读取，只导入 `core.autocrlf` / `core.eol`）。捕获集的三条实现规则：用户强制跟踪的被忽略文件要显式 `add -f`；密钥类、超过 1 MiB 的文件与嵌套仓库不捕获，且一旦不捕获就从专用 index 移除；不捕获的路径在 diff 两端都排除，只列在 `uncaptured` 里。`repo-id` 是对仓库 common dir 路径执行 `git hash-object` 的前 16 位。回合的 ref 是 `refs/berth/turns/<pane>/<n>/base|head`，元数据在 commit message 的一行 JSON 里。没有做静止快照与文件监听。

## 1. 分工：gix 读，git CLI 写

| 操作 | 实现 | 说明 |
|---|---|---|
| status、diff、读对象、读 ref、遍历 tree | gix | 读路径可行（已确认） |
| 写 tree/blob 到影子仓库 | gix 或 git CLI | 影子仓库是 Berth 自己的，不触发用户 hook |
| `worktree add/remove/prune/list` | git CLI | `git worktree list --porcelain -z` 解析（`-z` 的最低 git 版本待验证） |
| `apply`（回滚 hunk） | git CLI | gix 没有 apply |
| commit、checkout、merge、会触发 hooks 的操作 | git CLI | 保证用户的 hooks 行为正常 |

```rust
pub trait GitRead {
    fn status(&self, wt: &Path) -> Result<Vec<StatusEntry>>;
    fn diff_trees(&self, a: TreeRef, b: TreeRef, opts: DiffOpts) -> Result<DiffSet>;
    fn read_blob(&self, id: ObjectId) -> Result<Vec<u8>>;
}
pub trait GitWrite {
    fn worktree_add(&self, repo: &Path, path: &Path, branch: &str, start: &str) -> Result<()>;
    fn worktree_remove(&self, path: &Path, force: bool) -> Result<()>;
    fn apply_reverse(&self, wt: &Path, patch: &str, check_only: bool) -> Result<ApplyOutcome>;
}
```

`git` 可执行文件的最低版本在启动时探测并写入 `berth doctor`（待定）。

## 2. worktree 生命周期（设计，参考 Orca 的做法，见 [14](14-references.md)）

> **S3c 的实际做法**（2026-12-14，[规格](superpowers/specs/2026-12-14-s3c-worktree-design.md)）：worktree 清单以 `git worktree list` 为准，Berth 只在 daemon 的 SQLite 里存元数据（状态、备注、是否由 Berth 新建、新建进行到哪一步）；仓库是用户添加的、或任何 pane 的 cwd 所在的。新 worktree 默认放在主 checkout 旁边的 `<仓库>.worktrees/<分支>`。新建在后台分步进行（`git worktree add` → 复制 `.worktreeinclude` 里被忽略的文件 → 链接 `shared_dirs` → 审批 → 在「准备」pane 里跑 `setup` → 默认 pane），失败停在那一步，`berth worktree retry` 继续；daemon 重启后没做完的标「被打断」。删除先跑 `archive`（要已批准；失败阻止删除），有未提交改动或未跟踪文件时拒绝，关掉这个 worktree 的 pane 再 `git worktree remove`，分支默认保留。只读主 checkout 的 `berth.toml`，批准与删除前都重新读一次；仓库命令的批准记录在 `data_dir/approvals.json`，绑定命令文本的哈希；批准请求点名要批准的哈希（用户看过的那几条），执行前重新读文件、逐条核对，只执行核对过的原文。批准只接受窗口、或用户自己在 Berth 之外的终端里运行的命令行：pane 里的程序不能批准（`berth` 命令行如实上报环境里的 `BERTH_PANE_ID`，daemon 再按父进程链、控制终端、Linux 上按对方的环境变量判断——macOS 不让读别的进程的环境），没有控制终端的进程要 daemon 设了 `BERTH_APPROVE_WITHOUT_TTY=1` 才行——这是防误伤的护栏，不是对抗同用户恶意进程的安全边界。删除前还会拦住 `.worktreeinclude` 管着的、在这个 worktree 里改过或新加的本地文件（git 不拦被忽略的文件；和新建时复制过来的内容比，记在 `data_dir/worktrees/<id>.json`），`--discard-local` 放弃它们。`.worktreeinclude` 的文件用 `std::fs::copy`（macOS 上就是 `clonefile`，Linux 上 `copy_file_range`，btrfs、XFS 上是 reflink）；`clone_dirs` 整目录写时复制（2026-12-22：macOS `clonefile`、Linux 逐文件 `FICLONE`），不支持时跳过并提示，不退化成普通复制，Windows 先一律跳过。`[capture]` 可以追加密钥模式、调整单文件上限。

```mermaid
stateDiagram-v2
  [*] --> Creating: berth worktree new
  Creating --> Ready: git worktree add + 复制 .worktreeinclude + 克隆依赖 + setup 命令
  Creating --> Failed: 任一步失败（保留现场，给出原因）
  Ready --> Active: 有 agent pane 运行
  Active --> Ready: 全部 pane 结束
  Ready --> Removing: berth worktree rm
  Active --> Removing: 强制删除：先回收 pane 进程树（03）
  Removing --> [*]: git worktree remove；分支默认保留（未合并时必须保留）
```

- 创建在后台进行，UI 不阻塞；每一步有进度事件；可取消，失败可重试（参考 Orca，已确认）。
- 起点（设计，P3 补齐）：仓库默认 base ref（通常 `origin/main`）、本地分支（便于堆叠 PR）、commit SHA、远程分支、GitHub PR；可关联 issue（GitHub、Linear 等，只存链接与标题，不做双向同步）；分支名默认从任务名派生。
- worktree 可以挂在另一个 worktree 下（只影响侧栏嵌套），侧栏按仓库分组（参考 Orca、herdr、cmux Workspace Groups）。
- 删除前运行 `archive` 脚本（失败则阻止删除，可强制）；删除默认保留分支；分支有未合并提交时不允许连同分支一起删，除非用户明确选择（设计）。
- 工作区状态（P1）：`todo / in-progress / in-review / completed` 加一句备注，可由用户或 agent（`berth worktree set --status`，校验调用方）设置，显示在侧栏（参考 Orca worktree checkpoint，已确认）。
- 强制删除前先回收该 worktree 下所有 pane 的进程树（[03](03-daemon.md) 第 5 节），再删目录，避免文件占用（Windows 上尤其重要，待验证）。

### 2.1 `.worktreeinclude`

约定（已确认，多个工具的文档一致，包括 CCManager、Kepler、herdr 插件，沿用 Claude Code 的约定）：

- 文件放在主 checkout 根目录，**用 gitignore 语法**列出要带进新 worktree 的、被 git 忽略的文件（`.env`、本地证书等）；
- 一个文件只有**同时**匹配 `.worktreeinclude` 的模式**并且**被 git 忽略才会被复制；已跟踪的文件永不复制；不覆盖 worktree 里已存在的文件。

Berth 照此实现，复制用 CoW 优先（第 4 节），复制前后都记录清单，便于 UI 展示「从哪里带来了哪些文件」。注意 Orca 的 `.worktreeinclude` 只接受字面路径、不支持 glob（已确认），与上述 gitignore 语法不同；Berth 沿用 gitignore 语法，并设复制预算（默认每个 worktree 2 GiB、5 万个条目，参考 Orca）。

`node_modules` 之类的大目录**不走** `.worktreeinclude`（有的实现对它直接跳过，已确认），而是单独的配置项。`berth.toml` 的 worktree 部分（设计，参考 Orca `orca.yaml`，已确认）：

```toml
# berth.toml（仓库根，可提交）
[worktree]
clone_dirs = ["node_modules"]           # 可用 CoW 才克隆，否则跳过并提示改为执行安装命令
shared_dirs = [".cache/huggingface"]    # 链接（symlink；Windows 先试 junction），只接受已存在且被 gitignore 的目录
setup = ["pnpm install --offline"]      # worktree 创建后在专门的 Setup pane 里运行
archive = ["docker compose down"]       # 删除 worktree 前运行；失败阻止删除
agent_start = "wait-for-setup"          # 或 "immediately"：agent pane 是否等 setup 完成再启动

[[worktree.default_tabs]]               # 新 worktree 默认打开的 pane
title = "dev"
command = "pnpm dev"
```

**仓库命令审批**（设计）：`berth.toml` 来自仓库，可能被任何提交者修改，所以其中的 `setup`、`archive`、`default_tabs.command`、`[[commands]]`（[ADR-0016](decisions/ADR-0016-extension-model.md)）首次执行前要用户审批；审批记录绑定命令文本的哈希，命令变化后重新审批（参考 cmux 项目级配置的信任提示、Orca 共享命令的审批，均已确认）。用户级配置里的同名项不需要审批。

pnpm 的硬链接和绝对路径拷过去后可能失效（待验证），克隆后要跑一次离线校验，失败则回退到 `setup` 命令。

## 3. Last-Turn Diff 与 baseline

**目标**：回答「agent 刚才这一轮改了什么」，不依赖用户有没有 commit。

### 3.1 baseline 的保存位置：影子仓库 + ref 钉住（设计，决定见 [ADR-0007](decisions/ADR-0007-baseline-shadow-repo.md)）

```text
~/.local/share/berth/shadow/<repo-id>.git     # Linux
~/Library/Application Support/Berth/shadow/…  # macOS
%LOCALAPPDATA%\Berth\shadow\…                 # Windows
```

- 影子仓库目录权限 0700（Windows 用仅当前用户的 ACL），因为里面会有未提交修改和未跟踪文件的内容。
- 影子仓库是一个独立的 bare 仓库，`objects/info/alternates` 指向用户仓库的对象库：用户仓库里已有的 blob 不重复存；Berth 新写入的对象只落在影子仓库，**不污染用户的 `.git/objects`**。
- 每个 baseline 是影子仓库里的一个 commit（或 tree），用 `refs/berth/turns/<turn-id>` 钉住，永不被 gc 误回收；过期由 Berth 自己管理（默认保留最近 N 轮或 T 天，值待定）。
- 用户仓库里不创建任何 ref（零侵入），也不改用户的 gc 配置。
- 对象归属规则（设计）：捕获时，已存在于用户对象库（经 alternates 可见）的 blob 不重复写；工作区里**未提交的修改内容和未跟踪文件**是用户库里没有的对象，只写进影子仓库。
- 残留风险：被 alternates 引用的、用户库里本来就可达的对象，如果用户之后改写历史并 gc，可能消失，导致旧 baseline 缺对象。处理：算 diff 时先检查对象是否存在，缺失就明确提示「此轮 baseline 已失效」，而不是显示错误的 diff；是否改为把所有被引用的 blob 都复制进影子仓库（空间换安全）待 spike 评估。

### 3.2 捕获哪些文件（设计）

```text
捕获集 = 已跟踪文件（工作区当前内容）
       ∪ 未跟踪且未被 .gitignore 忽略的文件
       − 密钥类文件（.env*、*.pem、*.key、id_rsa* 等，模式可配置）
       − 超过大小上限的文件（默认 1 MiB，可配置；值为设计选择）
```

被排除的文件在 diff 里显示为「未捕获（原因）」，不假装没有变化。**排除 `.gitignore` 里的文件**，因此 `node_modules`、构建产物不进 baseline。

### 3.3 turn 的边界与 baseline 的取法（设计）

> **S3a 的实际做法**（2026-12-11）：回合边界只认 hook——Claude Code `UserPromptSubmit` 开始，`Stop` / `StopFailure` 结束，`SessionEnd` 与 pane 退出把开着的回合收尾；上一轮没等到结束又来了开始（按 Esc 打断）时，用新一轮的基准快照同时收尾上一轮并标「被打断」。快照在 hook 调用内由 daemon 的 git 线程拍，最多让 hook 等 1 秒，基准没赶上的那一轮标「精度低」。Codex 只有完成信号：每次完成算一轮结束，基准是上一轮的结束快照（这个 pane 第一次完成时只记一张快照、不产生 diff），一律标「精度低」。**没有做静止快照**。工作区根依次取 hook 载荷的 `cwd`、pane 根进程的当前目录、pane 创建时的 cwd；回合开始后 agent `cd` 走也仍记在原来的工作区。回合的编号与开闭状态每次都从影子仓库的 ref 读出，daemon 重启不丢。

回合边界默认只认 hook（[ADR-0011](decisions/ADR-0011-agent-signal-trust.md)）；OSC 7501 的 `working`/`done` 边沿默认不触发捕获，用户可按 app 开启；没有 hook 时以用户在 agent pane 里按回车的时刻兜底，UI 标注「精度低」。各 agent 的 hook 见 [15](15-agent-signals.md)。

baseline 的取法分两种情况，目的是避免「回合开始信号到达时 agent 已经动手」的竞态：

1. **回合开始的 hook 同步阻塞**（hook 返回前 agent 不继续）：在 hook 调用里完成捕获，竞态消除。是否阻塞由信号调研确认。
2. **hook 异步或没有 hook**：用**静止快照**。worktree 没有活跃回合、且文件静止一段时间（默认 2 s，估算）后，daemon 自动拍一张快照；回合开始时取最近一张静止快照作 baseline。这样回合之间用户自己的修改不算进 agent 的回合，agent 的修改也不会混进 baseline。

两种情况下，回合结束时都拍一张快照作 head，它同时是下一轮的候选 baseline。

```mermaid
sequenceDiagram
  participant A as agent（hook）
  participant D as berthd
  participant G as 影子仓库
  participant U as 客户端
  Note over D,G: 空闲时：文件静止 2 s → 静止快照 S0
  A->>D: berth hook turn-start（同步时阻塞等待）
  alt hook 同步
    D->>G: 增量捕获 → refs/berth/turns/T1
  else hook 异步 / 无 hook
    D->>G: 以最近的静止快照 S0 作为 T1
  end
  D-->>A: 返回（agent 继续）
  A->>D: berth hook turn-end
  D->>G: 增量捕获 → T1'
  D-->>U: LastTurnDiff{ base: T1, head: T1' }（只读 gix 算 diff）
```

**归属如实说明**（设计）：Last-Turn Diff 是「本轮期间工作区的变化」，不是「agent 改了什么」。同一 worktree 里 dev server、构建工具写出的文件也会出现在里面；精确到「哪个进程写了哪个文件」需要 Linux fanotify（要 root）或 macOS Endpoint Security（要特殊授权），三平台做不到同等，不承诺。降噪：`.gitignore` 排除、`berth.toml` 的排除路径、在 UI 里把文件标为「不属于 agent」并记住。同一 worktree 里两个 agent 的回合时间重叠时照常计算，但标注「与另一轮重叠，结果包含其他 agent 的修改」。

### 3.4 diff 与大文件

diff 在 daemon 里用 gix 算 tree-to-tree，输出结构化的 `DiffSet`（文件列表 + hunk + 行内范围），客户端按需拉取 hunk 内容；二进制文件只给元数据。

```rust
pub struct DiffSet { pub base: TreeId, pub head: TreeId, pub files: Vec<FileDiff>, pub uncaptured: Vec<Uncaptured> }
pub struct FileDiff { pub path: PathBuf, pub old_path: Option<PathBuf>, pub status: FileStatus, pub hunks: Vec<HunkMeta>, pub binary: bool }
pub struct HunkMeta { pub id: HunkId, pub old_start: u32, pub old_lines: u32, pub new_start: u32, pub new_lines: u32 }
```

**审查基准可切换**（设计，P1；参考 Warp Code Review panel 的三种基准，已确认）：

```rust
pub enum DiffBase {
    Turn(TurnId),               // 默认：本轮（影子仓库里的 baseline）
    Turns { from: TurnId },     // 从某一轮到现在（跨多轮）
    Uncommitted,                // 用户仓库的 HEAD 对比当前工作区
    Ref(String),                // 对比 main 或任意分支 / commit（只读 gix，取 merge-base）
}
```

`DiffBase::Ref` 与 `Uncommitted` 只读用户仓库；head 一律是当前工作区的最新快照。

### 3.5 AI attribution（2026-12-22 落地）

> **落地的做法**（[规格](superpowers/specs/2026-12-22-p3-wrapup-design.md) H）：`Shadow::blame`（`berth-git/src/blame.rs`）按时间取这个 pane 各轮开始、结束时的版本，
> 相邻两版在影子仓库里 `git diff -U0`，把每一行的来历往后传：轮内的变化算那一轮，两轮之间的算回合之外，还开着的一轮算到现在。
> 最多往回看 50 轮，超过 2 万行的文件不标；最早那一版之前的轮次被清掉了的行标「?」。请求 `Blame`；Review 窗口在行号左边标「本轮」「#N」「?」，
> 命令行 `berth review blame FILE`。


影子仓库保存了每一轮的 baseline 与 head，所以可以对当前文件做「按轮的 blame」：每一行最后是在哪一轮被改动的，Review 的 gutter 据此标出「本轮 / 第 N 轮 / 回合之外（用户或其他进程）」（参考 Orca 的 AI Attribution，它只存在本地、不进 git，已确认）。只在本地计算，不写入用户仓库；轮次被保留策略清理后，对应的行显示为「未知」。

### 3.6 PR 状态（S6d 计划 2 落地）

**落地的做法**（[S6d 规格](superpowers/specs/2026-12-18-s6d-ports-pr-design.md)，决定 2、3）：不自己发请求、不读令牌，在 worktree 目录里跑用户登录好的
`gh pr view --json number,state,isDraft,url,statusCheckRollup`（`berthd/src/prs.rs`；`BERTH_GH` 可指定 `gh` 的位置）。有窗口连着时每个 worktree 60 秒问一次，
没有时 5 分钟，PR 合并或关闭后 30 分钟，±10%；`git push`、`gh pr …` 结束后几秒内再问。找不到 `gh` 或没登录时不显示，30 分钟后再看。
结果是 `WorktreeState.pr`。侧栏的「交给 agent」把失败的 check 名字（像密钥的隐去）预填进这个 worktree 里 agent 的 Compose 框，用户确认才发。
与下面原设计的差别：不区分侧栏里看不看得到（daemon 不知道），按有没有窗口连着算。

下面是原设计：

侧栏显示 worktree 分支对应的 PR 编号、状态和 checks（参考 cmux，已确认）：

- 凭据依次取 `GH_TOKEN`、`GITHUB_TOKEN`、`gh auth token`；拿不到就不请求，绝不匿名访问；
- 轮询：可见的 worktree 每 10 s，后台每 60 s，加 ±10% 抖动；已结束的 PR 每 15 min 复查；
- 检测到 `gh pr merge`、`gh pr create` 等命令结束（OSC 133 D）时立即刷新一次；
- 失败的 check 可以一键作为输入交给 agent（[09](09-ui-blocks.md) 第 3.2 节）。

GitLab 等其他托管平台之后按需添加。

## 4. CoW 拷贝（三平台）

| 平台 | 机制 | 限制 |
|---|---|---|
| macOS | APFS `clonefile`，可以克隆整个目录（已确认） | 仅 APFS；跨卷不行 |
| Linux | `ioctl(FICLONE)`：btrfs、XFS（reflink）、bcachefs（已确认） | ext4 不支持，会退化成全量复制；逐文件调用 |
| Windows | ReFS 块克隆 `FSCTL_DUPLICATE_EXTENTS_TO_FILE`：Windows Server 2016 起，起止偏移按簇对齐，默认簇 4 KB（可设 64 KB）（已确认，Microsoft Learn）；Windows 11 24H2 起 Dev Drive 也支持块克隆（已确认） | NTFS 不支持；克隆需要同一 ReFS 卷；Windows 11 Moment 5 起系统复制操作在支持时原生块克隆（已确认，对 Berth 自己的逐文件调用无影响） |

统一回退顺序（设计）：**整目录克隆 → 逐文件克隆 → 普通复制**（并发、可取消、显示进度）。

```rust
pub enum CopyStrategy { CloneDir, CloneFile, PlainCopy }
pub trait Cow {
    fn probe(&self, src: &Path, dst_parent: &Path) -> CopyStrategy;          // 看文件系统类型与是否同卷
    fn copy_tree(&self, src: &Path, dst: &Path, s: CopyStrategy, p: &mut dyn Progress) -> Result<CopyReport>;
}
```

## 5. hunk 回滚

**不能用 gix 逆向应用补丁**（没有 apply，已确认）。做法（设计）：

1. UI 选中一个 hunk（`HunkId`），daemon 从 `DiffSet` 重新生成只含该 hunk 的统一 diff 补丁；
2. 先 `git apply --check -R --recount`（针对工作区文件）验证补丁仍能干净地反向应用；失败（用户或 agent 之后又改了这几行）就返回 `Conflict`，UI 提示并提供「打开该文件」，不强行覆盖；
3. 通过后执行 `git apply -R`，然后重新捕获并更新当前 diff；
4. 回滚本身记录成一个可撤销的操作：回滚前把被改文件的当前内容存进影子仓库（`refs/berth/undo/<id>`），UI 提供撤销（设计）。

回滚后建议把动作回传给 agent：「用户回滚了 `path:Lstart-Lend`」，避免 agent 下一轮把它又加回来（回传格式见 [09](09-ui-blocks.md)）。

## 6. 排除、安全与性能

- 捕获前先查 `.gitignore`（gix 的 excludes 栈）和 Berth 自己的排除模式；符号链接不跟随；仓库外的路径永不读取。
- **增量捕获**（设计）：新快照 = 上一张快照 + 脏文件集合，第一次之后代价接近 O(改动量)。
  - 文件监听（`notify` 一类的库，不属于终端或 UI 库，可以用）只作加速器，不作为正确性依据：inotify 队列溢出、FSEvents 合并事件、`ReadDirectoryChangesW` 缓冲区溢出都可能丢事件。
  - 正确性靠 stat 缓存扫描（与 git index 同一思路）：mtime、size、inode（Windows 用文件 ID）都没变的文件不重新哈希。
  - 已跟踪文件直接用 gix 只读用户的 index：stat 与 index 条目一致时，直接用 index 里的 blob id，不读文件内容。
- 影子仓库定期 `gc`（只针对影子仓库），按保留策略删 ref 后清理。
- 所有路径比较在 Windows 上注意大小写不敏感与长路径（待验证）。
