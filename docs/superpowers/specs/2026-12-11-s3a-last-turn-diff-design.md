# S3a：本轮改动（Last-Turn Diff）设计

- 日期：2026-12-11
- 状态：待负责人批准
- 范围：S3 分三段——**S3a 本轮改动**（本文）、S3b 审查窗口（批注、回传、hunk 回滚）、S3c worktree 管理与 `berth.toml`。负责人选定顺序 a → b → c，S3a 的实现方式选定「全部用 git 命令行」（2026-12-11）。

## 1. 为什么做

多个 agent 并行时，第二个卡住人的问题是「它刚才这一轮改了什么」。S3a 让 Berth 在每一轮开始和结束时给工作区各拍一张快照，`berth diff` 就能回答这个问题，不依赖用户有没有 commit，也不往用户的仓库里写任何东西。S3b 的审查窗口直接用这里的数据。

## 2. 目标

1. Claude Code 在一个 git 仓库里的 pane 中跑一轮：`UserPromptSubmit` 时拍基准快照，`Stop` / `StopFailure` 时拍结束快照；`berth diff` 默认显示最近一轮期间工作区的变化（统一 diff），`--stat` 只给文件与增删行数，`--json` 给结构化结果。
2. `berth diff --uncommitted`（仓库 HEAD 对比当前工作区）与 `berth diff --base REF`（与 REF 的 merge-base 对比当前工作区）。
3. `berth turns [--pane P] [--json]` 列出某个 pane 的回合（编号、开始与结束时间、改动文件数、是否精度低、是否与其他回合重叠）；`berth diff --turn N` 看指定一轮，`--since-turn N` 看从第 N 轮开始到现在。
4. 用户的仓库零改动：不建 ref、不写对象、不改配置、不触发它的 hooks。
5. 没被捕获的文件如实列出（原因：密钥类、超过大小上限），不假装没变化。

## 3. 不做（S3a）

- 任何窗口界面（S3b）；批注、回传、hunk 回滚（S3b）；worktree 管理、`berth.toml`（S3c）。
- 「文件静止 2 秒自动快照」（docs/04 第 3.3 节的静止快照）：没有回合开始信号的 agent 改用上一轮结束时的快照作基准，并标注精度低。
- 文件监听、gix、AI attribution、PR 状态。
- 非 git 目录：没有回合记录，`berth diff` 明确报「不在 git 仓库里」。

## 4. 反目标

- 往用户仓库的 `.git` 写任何东西，或把未跟踪文件、密钥写进用户的对象库。
- 让 agent 因为快照慢或失败而卡住、失败。
- 把「本轮期间工作区的变化」说成「agent 改了什么」：同目录里别的进程、用户自己的修改也在里面，文案与标注要如实。
- 显示一个其实已经失效的 diff（基准对象丢了）而不提示。

## 5. 做法

### 5.1 选定的实现方式

| 做法 | 说明 | 取舍 |
|---|---|---|
| **A. 全部用 git 命令行（选定）** | 快照 = 对影子仓库用一个专用 index 做 `git add -A` + `git write-tree` + `git commit-tree`；diff = `git diff` | 代码少；忽略规则、增量（index 的 stat 缓存）、对象去重都是 git 自己的行为；每次快照要起几个 git 进程，大仓库上可能几百毫秒 |
| B. gix 读 + git CLI 写（docs/04 原设计） | 用 gix 读 index、算 tree、算 diff | 不起进程；要引入很大的依赖，忽略规则与增量扫描自己拼，出错面大 |
| C. 用户仓库里 `git stash create` | 依赖用户仓库状态 | 往用户对象库写东西，违反反目标 |

选 A。与 docs/04「读走 gix」不一致：docs/04 与 ADR-0007 加注「S3a 先全用 git CLI，实测慢了再把读路径换成 gix，对外数据格式不变」。

### 5.2 影子仓库

- 位置：`data_dir/shadow/<repo-id>.git`（bare，目录 0700）。`repo-id` = 用户仓库 git common dir 规范路径的 SHA-256 前 16 个十六进制字符。同一仓库的多个 worktree 共用一个影子仓库。
- `objects/info/alternates` 指向用户仓库的 `objects` 目录：用户库里已有的对象不重复存，新对象只落在影子仓库。
- 所有 git 调用都带 `GIT_DIR=<影子仓库>`、`GIT_WORK_TREE=<工作区根>`、`GIT_INDEX_FILE=<影子仓库>/index-<工作区根的哈希>`，因此**用户仓库的本地配置不被读取**（仓库里的 `core.fsmonitor`、`core.hooksPath` 之类不会让 Berth 执行任何东西）；另加 `-c core.hooksPath=<空目录>`、`-c core.fsmonitor=false`、`-c gc.auto=0`、`GIT_OPTIONAL_LOCKS=0`、`GIT_TERMINAL_PROMPT=0`。
- 忽略规则：工作区里的 `.gitignore` 由 git 照常读取；用户仓库的 `info/exclude` 与 Berth 的密钥模式写进一个生成的排除文件，经 `-c core.excludesFile=` 传入（它会**取代**用户全局的 excludes 文件，所以全局文件的内容也要并进去；已验证）。
- 换行规范化：从用户仓库的本地配置里只读取 `core.autocrlf` 与 `core.eol` 两项的值，作为 `-c` 传给影子仓库的 git（否则 CRLF 检出的仓库里 `--uncommitted` 会把没改的文件报成改了；已验证）。`filter.*` 不导入（导入就等于执行仓库指定的命令）：只在仓库本地配置了 clean/smudge 过滤器的文件（git-crypt、`git lfs install --local`）在 `--uncommitted` / `--base` 里可能显示为有差异，这是已知限制；回合之间的 diff 不受影响。
- 用户的全局 git 配置照常生效（与用户自己用 git 时一致，包括全局的 LFS 过滤器）；diff 的输出格式不受它影响：显式传 `-c diff.noprefix=false -c diff.mnemonicPrefix=false --no-textconv --no-ext-diff`。
- 在用户仓库里执行的只读命令（`rev-parse`、`merge-base`、`ls-files`、`config --get`）一律加 `-c core.fsmonitor=false -c core.hooksPath=<空目录>`。
- 嵌套的 git 仓库（子模块、内嵌仓库、主工作区下面的其他 worktree）：不进入、不记录，列进 `uncaptured`（原因「嵌套仓库」）——里面的改动 S3a 看不到，要如实标出。没有任何提交的嵌套仓库会让 `git add -A` 整个失败（已验证）：实现必须先把嵌套仓库的目录排除掉再 add。

### 5.3 捕获集

```text
捕获集 = 已跟踪文件（工作区当前内容）
       ∪ 未跟踪且未被忽略的文件
       − 密钥类文件（默认模式：.env、.env.*、*.pem、*.key、id_rsa*、id_ed25519*、*.p12、*.pfx）
       − 超过 1 MiB 的文件
```

被排除的进 `uncaptured` 列表（路径、原因、大小），随快照保存；符号链接按链接本身记录，不跟随（已验证）；工作区之外的路径永不读取。

「已跟踪」指用户仓库 index 里的文件（`git ls-files`，只读）。专用 index 不知道用户跟踪了什么、排除规则只对它没见过的路径生效，所以实现要显式处理两件事（均已验证为必要）：

- 用户已跟踪、但匹配忽略规则的文件（`git add -f` 进去的）：强制加进快照，否则 `--uncommitted` 会把它们报成删除。
- 密钥类与超大文件：即使用户已跟踪也不捕获；一个路径一旦变成不捕获（文件长过了上限、模式变了），要从专用 index 里显式移除，否则它的新内容仍会被写进影子仓库。
- 任何一端的 `uncaptured` 路径在 diff 里一律不出现（两端都用路径排除），只出现在 `uncaptured` 列表里：既不显示成删除，也不显示内容。

### 5.4 回合

- 回合边界只认 hook（ADR-0011），不复用 S2 的 `turn`（那个只服务未读）：
  - Claude Code：`UserPromptSubmit` 开始；`Stop`、`StopFailure` 结束；`SessionEnd` 或 pane 退出时把没结束的回合按当时的工作区收尾。
  - Codex（只有 `notify` 的 `agent-turn-complete`）：每次完成算一轮结束，基准是这个 pane 上一轮的结束快照（没有就是这个 pane 第一次出现 agent 状态时拍的快照，仍没有则这一轮不记录）；标 `low_precision`。
- 开始时的快照在 hook 调用内完成（`UserPromptSubmit` 是同步的，agent 等它返回）：daemon 在后台线程拍快照，拍完再回复 hook；超过 1 秒还没拍完就先回复（agent 继续；`berth hook` 自己的上限是 2 秒，留出进程启动与排队的余量），这一轮标 `low_precision`。快照失败（git 不在、仓库损坏）：这一轮不记录，hook 照常成功。
- 工作区根：依次取 hook 载荷里的 `cwd`（Claude Code 会带，agent 可能不在 shell 所在的目录）、pane 根进程的当前目录、pane 创建时的 cwd，对它执行 `git rev-parse --show-toplevel`。
- 回合没正常结束的情况：上一轮还开着时又来了 `UserPromptSubmit`（用户按 Esc 中断不会触发 `Stop`）——用这次拍的快照同时作为上一轮的结束与新一轮的基准，上一轮标 `interrupted`。daemon 重启时开着的回合保持「开着」（有 base 没有 head），看它时 head 现拍，下一个事件到来时按同样的规则收尾。
- 结束快照同样在 `Stop` 的 hook 调用内拍，等待上限与开始时相同。
- 回合记录（易失数据之外要跨 daemon 重启保留）：每张快照是影子仓库里的一个 commit，ref 为 `refs/berth/turns/<pane-id>/<n>/base` 与 `…/head`；回合的元数据（开始结束时间、工作区根、agent、`low_precision`、`uncaptured`）以 JSON 写在 commit message 里。回合列表从 ref 读出，不另建表。
- 重叠：同一工作区根上两个回合的时间区间相交时，两者在结果里都带 `overlaps: true`（文案：「与另一轮重叠，结果包含其他 agent 的修改」）。
- 保留：每个 pane 最近 50 轮；更早的 ref 删除。pane 关闭后它的回合保留 7 天。影子仓库在删除 ref 后跑 `git gc --prune=now`（只针对影子仓库，后台，至多每小时一次）。

### 5.5 diff

- 请求（新的 `Request` 变体）：`DiffRequest { pane, dir, base: Turn(n) | SinceTurn(n) | LatestTurn | Uncommitted | Ref(name), stat_only }`。`pane` 与 `dir` 二选一：`berth diff` 默认用 `--pane`，没给就用环境变量 `BERTH_PANE_ID`；都没有时，`--uncommitted` / `--base` 用命令行的当前目录（`dir`），回合类的请求报「要指定 --pane」。pane 没有回合记录时，`--uncommitted` / `--base` 用它当前目录所在的工作区。
- `LatestTurn` / `Turn(n)`：`base` 快照对 `head` 快照；回合还没结束时 head 现拍一张。`SinceTurn(n)`：第 n 轮的 base 对现拍的快照。`Uncommitted`：用户仓库 HEAD 的 tree 对现拍的快照。`Ref(name)`：`git merge-base <name> HEAD`（在用户仓库里只读执行）的 tree 对现拍的快照。
- 结果 `DiffReply { base_label, head_label, files: [FileDiff { path, old_path, status: Added|Modified|Deleted|Renamed|TypeChanged, insertions, deletions, binary }], patch, truncated, uncaptured: [Uncaptured { path, reason, size }], low_precision, overlaps, stale }`。`patch` 是统一 diff 文本（`git diff --no-color --no-ext-diff -M`），超过 4 MiB 截断并置 `truncated`；二进制文件只有元数据。
- 失效：基准或结束快照缺对象（用户改写历史后 gc；用 `git rev-list --objects --missing=print` 检查）时 `stale = true`、不给 patch，文案「此轮的基准已失效」。
- `berth diff` 人读输出：第一行说明比较的两端与标注（精度低、重叠、未捕获 N 个文件），然后是 patch（终端是 tty 时着色）；`--stat` 每个文件一行 `+a -d path`。

### 5.6 并发与性能

- 同一个影子仓库的 git 操作串行（每个仓库一把锁）；在 daemon 的阻塞线程池里执行，不占状态线程。
- 第一次快照是全量（git 要哈希工作区里所有未忽略的文件），之后靠专用 index 的 stat 缓存只重读改过的文件。
- git 可执行文件：`PATH` 里的 `git`，最低版本 2.30（启动时探测，不满足则 S3a 的功能整体不可用，`berth diff` 报明原因）。

## 6. 测试与验收

**自动化（CI，三平台，用真实的 git）**

- 快照：已跟踪修改、未跟踪新增、删除、被忽略的文件不进、用户强制跟踪的被忽略文件照常进、密钥与超大文件进 `uncaptured`（含用户已跟踪的 `.env`，以及回合中途长过上限的文件：新内容不进影子仓库）、符号链接不跟随、嵌套仓库（含没有提交的）不进入且不让快照失败、CRLF 检出的仓库里 `--uncommitted` 在干净工作区上为空；用户仓库的 `.git` 在快照前后逐字节不变（对象数、refs、index 的哈希）；仓库本地配置里的 `core.fsmonitor=<会留下痕迹的命令>` 不被执行。
- 回合：`UserPromptSubmit` → 改文件 → `Stop` 之后 `berth diff` 正好是这些改动；回合之间用户自己的修改不算进下一轮；Codex 式（只有完成信号）回合标 `low_precision`；两个 pane 同一工作区的重叠标注；50 轮保留；daemon 重启后回合仍在。
- diff：`--uncommitted`、`--base`、`--turn`、`--since-turn`、`--stat`、`--json`；重命名；二进制；patch 截断；基准失效时的提示；不在 git 仓库里时的报错。
- 快照慢（用一个睡眠的假 `git`）：hook 在 2 秒内返回，回合标 `low_precision`。

**手动验收（与 S1b、S2 的验收合并做）**

1. 在 Berth 的 pane 里让 Claude Code 改几个文件：`berth diff` 显示这一轮的改动；再跑一轮只显示新的一轮。
2. 两轮之间自己手改一个文件：它不出现在下一轮的 diff 里。
3. 仓库里放一个 `.env` 并让 agent 改它：diff 里标「未捕获（密钥类）」，影子仓库里没有它的内容。

## 7. 已做的决定（负责人可推翻）

- 实现方式 A（全部 git CLI）；不做静止快照；Codex 的回合标精度低。
- 回合记录存在影子仓库的 ref 与 commit message 里，不另建数据库表。
- 密钥模式与 1 MiB 上限是内置默认值，S3c 的 `berth.toml` 再做成可配置。
- 保留每 pane 50 轮、关闭后 7 天。
- 快照最多让 hook 等 1 秒。
- 审查后补的决定：「已跟踪」按用户的 index；已跟踪的被忽略文件照常捕获，密钥与超大文件即使已跟踪也不捕获；不捕获的路径在 diff 两端都不出现；嵌套仓库不进入并标出；只导入 `core.autocrlf` / `core.eol`，不导入过滤器；工作区根优先用 hook 载荷里的 `cwd`；被打断的回合用下一轮的基准收尾。

## 8. 留给实现方

- 协议消息的字段编号（只加不改）；`berth-git` 作为独立 crate 还是 `berthd` 的模块。
- 找「超过大小上限的文件」的具体办法（先列候选再排除，或其他）。
- 取 pane 根进程当前目录的平台实现（macOS `proc_pidinfo`、Linux `/proc/<pid>/cwd`、Windows 取不到时回退到创建时的 cwd）。
- 着色输出的配色。

## 9. 交付物

- 代码：git 快照与 diff（影子仓库、捕获集、回合记录、保留策略）；daemon 的回合边界接线；协议的 diff 请求；`berth diff`、`berth turns`。
- 文档：docs/04 与 ADR-0007 加 S3a 的实际做法；docs/10 标出已实现的命令；spike-report 的验收清单加 S3a 三项。
