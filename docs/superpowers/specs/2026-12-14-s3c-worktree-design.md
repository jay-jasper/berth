# S3c：worktree 管理与 `berth.toml` 设计

- 日期：2026-12-14
- 状态：待负责人批准
- 范围：S3 的第三段。S3a（本轮改动）、S3b（审查窗口）已完成。负责人选定「命令行 + 完整界面」（做法 B，2026-12-14）。

## 1. 为什么做

Berth 的层级是 worktree → pane（[00](../../00-overview.md)、[03](../../03-daemon.md)）：一个任务一个 git worktree，里面跑 agent、dev server、shell。到 S3b 为止，daemon 只认识 pane 与「工作区根」（S3a 的影子仓库按它分），用户要自己 `git worktree add`、自己复制 `.env`、自己装依赖，侧栏也只是一列平铺的 pane。S3c 补上这一层：新建与删除 worktree、带进被忽略的本地文件、跑仓库约定的准备与收尾命令、按 worktree 分组显示，并且让仓库里的命令在第一次执行前经过用户审批。

## 2. 目标

1. `berth worktree new | ls | set | rm | approve`，与窗口里的同等操作。
2. 新建：`git worktree add` 新分支（起点默认仓库默认分支），按 `.worktreeinclude` 复制被忽略的本地文件，按 `berth.toml` 链接共享目录、在一个「准备」pane 里运行 `setup`、打开默认 pane。每一步有进度，失败保留现场并说明原因，可重试。
3. 删除：先运行 `archive`（失败阻止删除，可强制），关闭并回收这个 worktree 的全部 pane，`git worktree remove`；分支默认保留，只有已合并的分支才能连同删除（未合并需要明确的「强制删除分支」）。
4. 工作区状态：`待办 / 进行中 / 待审查 / 已完成` 加一句备注，用户或 agent 都能设，侧栏显示。
5. 仓库命令审批：`berth.toml` 里的命令（`setup`、`archive`、默认 pane 的命令）第一次执行前要用户批准；批准记录绑定命令文本的哈希，命令改了要重新批准；在 pane 里运行的程序（agent）不能批准。
6. 侧栏按 仓库 → worktree → pane 分组；worktree 行显示分支、状态、备注、未审批提示；每个仓库组有「+ worktree」，每个 worktree 行有「新 pane」「状态」「删除」。
7. `berth.toml` 的捕获配置：S3a 内置的密钥模式可追加、单文件上限可调。
8. `berth diff --worktree W`、`berth pane new --worktree W`、`berth ls --worktree W`。

## 3. 不做（S3c）

- CoW 克隆依赖目录（`clone_dirs`，[04](../../04-git-engine.md) 第 4 节，P3）：`.worktreeinclude` 先用普通复制。
- 从 PR / 远程分支 / 指定 SHA 创建、关联 issue（P3）；worktree 嵌套显示（P3）；PR 状态、ahead/behind（P3）。
- `[[commands]]` 参数化命令与 `berth run`（ADR-0016，P3）；签名批准（ADR-0014，P3）——S3c 的批准是 daemon 数据目录里的记录。
- 远端 daemon 的 worktree；Undo Close（P2）。

## 4. 反目标

- 删掉用户的工作：未提交的改动、未合并的分支、未跟踪的文件被悄悄删除。
- 仓库里的一条命令在用户不知情时被执行（克隆一个陌生仓库、拉到别人改过的 `berth.toml`）。
- agent 自己批准仓库命令，或删除别的 worktree。
- 复制 `.worktreeinclude` 时覆盖 worktree 里已有的文件、复制已跟踪的文件、或把整个 `node_modules` 拷一遍把磁盘写满。
- 新建卡住窗口：`git worktree add`、复制、setup 都在后台。

## 5. 做法

### 5.1 worktree 是什么、存在哪

- **事实来自 git**：一个仓库有哪些 worktree，以 `git worktree list --porcelain -z` 为准（新建、删除、外部 `git worktree add` 都能对上）。daemon 记住**仓库**（主 checkout 的路径），不另存一份 worktree 清单。
- **Berth 自己的元数据**存在 daemon 的 SQLite（新表 `worktrees`）：`(repo_root, path)` → 状态、备注、创建者（Berth / 外部）、创建时间、最近一次新建的进度与错误。`git worktree list` 里没有的记录在下一次刷新时删掉。
- **仓库从哪来**：用户在窗口里「添加仓库」（选一个目录）或 `berth worktree new --repo R`；以及任何 pane 的工作区根所在的仓库（自动加入，可在侧栏移除，移除只是不显示）。
- **id**：worktree 的 id 是 `<repo-id>:<tree-key>`（S3a 已有的两个哈希），CLI 也接受路径或分支名（同一仓库内唯一时）。
- **默认路径**：`<主 checkout 的父目录>/<仓库目录名>.worktrees/<分支名，/ 换成 ->`（与主 checkout 同盘，便于以后 CoW）；路径已存在则拒绝（退出码 3）。用户级配置 `worktree_dir` 可覆盖（模板 `{repo}`、`{branch}`）。
- **pane 归属**：pane 新建时按它的 cwd 定位工作区根，落在某个已知 worktree 里就归它；`PaneState` 加 `worktree` 字段（id，可空）。之后 pane 里 `cd` 走不影响归属。

### 5.2 协议（只加不改）

- `Snapshot` 加 `repos: Vec<RepoState>`、`worktrees: Vec<WorktreeState>`；`StateOp` 加 `UpsertRepo` / `RemoveRepo` / `UpsertWorktree` / `RemoveWorktree`；`PaneState` 加 `worktree`。
- `WorktreeState { id, repo, path, branch, head, main: bool, status, comment, progress: Option<Progress { step, done, total, error }>, pending_approval: Vec<RepoCommand>, created_by_berth }`。
- 请求：`WorktreeNew { repo, branch, base, run_setup }` → 立即回 id，进度走 `UpsertWorktree`；`WorktreeRemove { id, force, delete_branch, force_delete_branch }`；`WorktreeSet { id, status, comment }`；`Approve { repo, commands: Vec<hash> }`；`RepoAdd { path }` / `RepoRemove`。
- 刷新时机：daemon 启动、新建 / 删除之后、收到 pane 的工作区根是新仓库时、窗口每次获得焦点时（节流 5 秒）跑一次 `git worktree list`；不轮询。

### 5.3 新建的步骤

1. 校验：分支名合法（`git check-ref-format --branch`）、分支不存在、路径不存在。
2. `git worktree add -b <branch> <path> <base>`（`base` 默认仓库默认分支，取法同 S3b 的 `default_branch`）。
3. 读主 checkout 的 `berth.toml`（不是新 worktree 的：起点可能是别的分支）与 `.worktreeinclude`。
4. 复制 `.worktreeinclude`：gitignore 语法；只复制**同时**匹配模式**并且**被 git 忽略（`git check-ignore`）、**没有**被跟踪的文件；不覆盖已存在的文件；预算 2 GiB / 5 万个条目，超了停在那里并标出；记录复制清单（侧栏可看）。
5. `shared_dirs`：只接受主 checkout 里已存在、被 git 忽略的目录；在新 worktree 里建符号链接（Windows 先试 junction，再试符号链接，都不行就跳过并提示）。
6. 仓库命令：`setup` 与默认 pane 的命令逐条比对批准记录；全部已批准 → 打开一个标题为「准备」的 pane 依次运行 `setup`（`sh -c` / `cmd /c`，失败的那一条之后不再运行，pane 留着给用户看），`agent_start = "wait-for-setup"` 时默认 pane 等它结束再开；有未批准的 → worktree 照常建好，`pending_approval` 列出来，侧栏出审批卡片，批准后再运行。
7. 打开 `default_tabs` 里的 pane（同样受审批约束）。

每一步更新 `progress`；任一步失败：停下、保留已经做完的部分、`progress.error` 写原因；「重试」从失败的那一步继续，「删除」按 5.4 清理。

### 5.4 删除的步骤

1. 主 checkout 不能删（拒绝）。
2. 有 `archive` 命令：需要已批准（未批准 → 拒绝并提示先批准或 `--force` 跳过）；在 worktree 目录里依次运行，最多 5 分钟，输出写进 daemon 日志与回复；失败 → 拒绝删除（`--force` 跳过）。
3. 未提交的改动或未跟踪的文件（`git status --porcelain`，不含被忽略的）：拒绝并列出前 20 个（`--force` 时照删，与 `git worktree remove --force` 一致）。
4. 关闭这个 worktree 的全部 pane 并回收进程树（S1 已有的关闭流程），等它们退出（最多 10 秒）。
5. `git worktree remove [--force] <path>`；`delete_branch` → `git branch -d`（未合并时 git 拒绝，原样报告）；`force_delete_branch` → `git branch -D`。
6. 删掉这个 worktree 的批注存储与影子仓库里它的 ref（S3a/S3b 的 `index-<key>`、`refs/berth/*/<key>`）。

### 5.5 `berth.toml`

```toml
# 仓库根，可提交。只读主 checkout 里的这一份。
[worktree]
setup = ["pnpm install --offline"]      # 新建后在「准备」pane 里依次运行
archive = ["docker compose down"]       # 删除前运行；失败阻止删除
shared_dirs = [".cache/huggingface"]    # 链接到新 worktree；只接受已存在且被 git 忽略的目录
agent_start = "wait-for-setup"          # 或 "immediately"

[[worktree.default_tabs]]               # 新 worktree 默认打开的 pane
title = "dev"
command = "pnpm dev"

[capture]                               # S3a 本轮改动的捕获
extra_secret_patterns = ["*.p12"]       # 追加到内置模式（不能删内置的）
max_file_bytes = 2097152                # 默认 1 MiB，上限 16 MiB
```

- 解析失败：整份当作空并在侧栏 / 回复里说明哪一行错了；未知的键忽略并提示（为以后的 `[[commands]]` 留位）。
- `clone_dirs` 认得但不执行（提示「需要 CoW，P3」）。

### 5.6 仓库命令审批

- 一条「仓库命令」= (仓库, 种类 `setup` / `archive` / `tab:<title>`, 命令文本)；批准记录存 `data_dir/approvals.json`（0600）：`仓库 id → 种类 → sha256(命令文本)`。用户级配置里的命令不需要批准（S3c 还没有用户级的这几项）。
- 批准只能来自窗口（`ClientKind::App`）或不在任何 pane 进程树里的 `berth` 命令行（daemon 用对端 pid 判断，S2 已有）；在 pane 里运行的 `berth worktree approve` 拒绝（「agent 不能批准仓库命令」，退出码 3）。
- 展示：审批卡片 / `berth worktree approve --list` 显示每条命令的全文与来源文件；「批准」批准卡片上列出的全部（不能只批准一部分以外的新命令：哈希不同就是另一条）。
- 撤销批准：`berth worktree approve --revoke --repo R`（清空这个仓库的全部批准）。

### 5.7 工作区状态

- `todo / in-progress / in-review / completed`，默认 `todo`；备注最多 200 字符。
- 谁能设：窗口、命令行；在 pane 里运行时只能设**自己所在 worktree** 的（按对端 pid 判断 pane，再看 pane 的 `worktree`），设别的拒绝（退出码 3）。

### 5.8 窗口

- 侧栏三级：仓库标题（「+ worktree」「移除」）→ worktree 行（`分支 · 状态 · 备注`，主 checkout 标「主」，有进度时显示「新建中：复制文件 12/40」，失败标红显示原因与「重试」「删除」）→ 它的 pane 行（S2 的状态环、未读、S3b 的「审」照旧）。不属于任何 worktree 的 pane 列在最后的「其他」组。
- 底部「添加仓库…」：nsh 的目录选择框（没有时用输入框填路径）。
- 「+ worktree」弹层：分支名（必填）、起点（默认分支，可改为任意 ref）、「运行 setup」勾选；确定后弹层关闭，侧栏出现新 worktree 行及进度。
- worktree 行的操作：「新 pane」（cwd = worktree 路径，命令默认登录 shell）、「状态」（四个状态 + 备注输入框的小弹层）、「删除」。
- 删除确认弹层：列出将被关闭的 pane、未提交的文件（前 20 个）、`archive` 命令、分支是否已合并；按钮「删除（保留分支）」「删除并删分支」（只在已合并时可点）「强制删除」（有未提交改动或 archive 失败时出现，红色）。
- 审批卡片（与 S2b 的 Feed 卡片同一种样式，挂在 worktree 行下）：「仓库要运行以下命令：」+ 每条全文；按钮「批准并运行」「不运行」。

### 5.9 命令行

```text
berth worktree new  --branch B [--repo R] [--base REF] [--no-setup] [--wait]
berth worktree ls   [--repo R] [--json]
berth worktree set  W [--status todo|in-progress|in-review|completed] [--comment C]
berth worktree rm   W [--force] [--delete-branch | --force-delete-branch]
berth worktree approve [--repo R] [--list | --revoke]
berth repo add PATH | rm PATH | ls
berth pane new --worktree W [-- CMD...]
berth ls --worktree W
berth diff --worktree W ...
```

`--repo` 缺省取当前目录所在的仓库；`W` 是 id、路径或分支名。退出码：冲突（路径已存在、有未提交改动、archive 失败、未合并、未批准、agent 批准）3；找不到 4；用法 2。`--wait` 等新建完成（含 setup 结束），否则立即返回 id。

## 6. 测试与验收

**自动化（CI，三平台）**

- `berth.toml` 解析：全字段、缺省、语法错误、未知键、`max_file_bytes` 上限。
- `.worktreeinclude`：只复制被忽略且匹配的、不复制已跟踪的、不覆盖、预算截断、gitignore 否定模式。
- 新建：分支已存在 / 路径已存在拒绝；起点默认分支；进度事件顺序；中途失败后重试；未批准时不运行 setup、批准后运行；`agent_start` 两种。
- 删除：主 checkout 拒绝；未提交改动拒绝、`--force` 删除；archive 失败阻止、`--force` 跳过；pane 被关闭；`--delete-branch` 未合并时报告 git 的拒绝；批注存储与影子 ref 被清理。
- 审批：哈希变化需要重新批准；pane 里的 `berth worktree approve` 被拒；撤销。
- 工作区状态：pane 里只能设自己的 worktree。
- 外部 `git worktree add` / `remove` 后刷新能对上。
- ui-model：侧栏分组（仓库 → worktree → pane、「其他」）、进度与失败的显示、审批卡片、删除确认里按钮的可用性。
- 端到端（berth-cli）：`worktree new --wait` → `ls` 看到 → `pane new --worktree` → `rm` 拒绝（有未提交改动）→ `rm --force`。

**手动验收（与之前的合并）**

1. 侧栏「添加仓库」选 Berth 自己的仓库；「+ worktree」新建 `try-s3c`：进度走完，`.env` 被带过去，`setup` 卡片出现，批准后「准备」pane 跑完。
2. 在新 worktree 里开 Claude Code 改文件；`berth worktree set --status in-review` 从 agent 里设，侧栏更新。
3. 删除：有未提交改动时确认弹层列出文件；「强制删除」后目录不在、分支还在。
4. 改 `berth.toml` 的 `setup` 再新建：重新出审批卡片。

## 7. 已做的决定（负责人可推翻）

- worktree 清单以 git 为准，Berth 只存元数据；不在 Berth 里「导入」worktree。
- 默认路径是主 checkout 旁边的 `<仓库>.worktrees/<分支>`。
- 只读主 checkout 的 `berth.toml`。
- `.worktreeinclude` 先普通复制；CoW 在 P3。
- 批准记录在 daemon 数据目录，绑定命令文本哈希；agent 不能批准；不做签名（P3）。
- 删除默认保留分支；未合并的分支只能用「强制删除分支」。

## 8. 留给实现方

- SQLite 表结构与迁移；协议字段编号。
- `git worktree list --porcelain -z` 的最低 git 版本（[04](../../04-git-engine.md) 第 1 节「待验证」）；不支持 `-z` 时退回按行解析。
- Windows 上 junction 的创建方式与权限；删除前回收进程的等待时间。
- nsh 是否有目录选择框（没有就用输入框）。
- 侧栏分组后 S2 的键盘导航与选中行为保持不变的方式。

## 9. 交付物

- 代码：berth-git 的 worktree 列表 / 新建 / 删除 / 复制 / 链接；daemon 的仓库与 worktree 状态、新建与删除的流程、审批、`berth.toml`；协议增量；`berth worktree` / `berth repo` 与 `--worktree` 选项；ui-model 的侧栏分组与弹层；外壳的弹层与卡片。
- 文档：docs/04 第 2 节加 S3c 的实际做法；docs/10 标出已实现的命令；验收清单加上面四项。
