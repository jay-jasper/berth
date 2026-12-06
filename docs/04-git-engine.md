# 04 Git 引擎

状态：设计。运行在 daemon 内（crate `berth-git`）。原方案中三处被纠正，这份文档按纠正后的写：

1. **「零 git exec，全 gix」不成立**：gitoxide 的 crate-status 里 `apply`、`stash`、`rebase` 都还没实现，hook 执行也没完成（已确认）。→ **读路径走 gix，写路径走 git CLI。**
2. **「游离 tree 写进 `.git/objects`、过期后被 `git gc` 自动回收，零侵入」是错的**：`gc.pruneExpire` 默认 `2.weeks.ago`，没被引用的对象两周后会被删，baseline 就悬空；用户手动 `git gc --prune=now` 会立刻删掉；把整个工作区写成 blob 还会把未跟踪的 `.env`、大文件写进用户的 `.git/objects`（已确认）。→ **baseline 用 ref 钉住，并存在影子仓库里。**
3. **「CoW 秒级拷贝 node_modules」要分平台讲**：见第 4 节。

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

- 创建在后台进行，UI 不阻塞；每一步有进度事件。
- 删除默认保留分支；分支有未合并提交时不允许连同分支一起删，除非用户明确选择（设计）。
- 强制删除前先回收该 worktree 下所有 pane 的进程树（[03](03-daemon.md) 第 5 节），再删目录，避免文件占用（Windows 上尤其重要，待验证）。

### 2.1 `.worktreeinclude`

约定（已确认，多个工具的文档一致，包括 CCManager、Kepler、herdr 插件，沿用 Claude Code 的约定）：

- 文件放在主 checkout 根目录，**用 gitignore 语法**列出要带进新 worktree 的、被 git 忽略的文件（`.env`、本地证书等）；
- 一个文件只有**同时**匹配 `.worktreeinclude` 的模式**并且**被 git 忽略才会被复制；已跟踪的文件永不复制；不覆盖 worktree 里已存在的文件。

Berth 照此实现，复制用 CoW 优先（第 4 节），复制前后都记录清单，便于 UI 展示「从哪里带来了哪些文件」。

`node_modules` 之类的大目录**不走** `.worktreeinclude`（有的实现对它直接跳过，已确认），而是单独的配置项（设计）：

```toml
# berth.toml（仓库根，可提交）
[worktree]
clone_dirs = ["node_modules"]       # 可用 CoW 才克隆，否则跳过并提示改为执行安装命令
setup = ["pnpm install --offline"]  # worktree 创建后运行
```

pnpm 的硬链接和绝对路径拷过去后可能失效（已确认，原方案审核），克隆后要跑一次离线校验，失败则回退到 `setup` 命令。

## 3. Last-Turn Diff 与 baseline

**目标**：回答「agent 刚才这一轮改了什么」，不依赖用户有没有 commit。

### 3.1 baseline 的保存位置：影子仓库 + ref 钉住（设计，决定见 [ADR-0007](decisions/ADR-0007-baseline-shadow-repo.md)）

```text
~/.local/share/berth/shadow/<repo-id>.git     # Linux
~/Library/Application Support/Berth/shadow/…  # macOS
%LOCALAPPDATA%\Berth\shadow\…                 # Windows
```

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

### 3.3 turn 的边界

```mermaid
sequenceDiagram
  participant U as 用户 / 外壳
  participant D as berthd
  participant G as 影子仓库
  participant A as agent pane
  U->>D: 发出提示（SendPrompt）或 agent 的 hook 报告 turn_start
  D->>G: 捕获工作区 → tree → commit → refs/berth/turns/T1
  D->>A: 转发输入
  A-->>D: OSC 7501 state=working … state=done（或 hook turn_end）
  D->>G: 捕获工作区 → tree T1'
  D-->>U: LastTurnDiff{ base: T1, head: T1' }（只读 gix 算 diff）
```

turn 起止的信号来源，可信度从高到低：agent hook → OSC 7501 的 `working`/`done` 边沿 → 用户在 Berth 里发送输入的时刻（兜底，精度低）。hook 的事件名要逐个 agent 核对（待验证）。

### 3.4 diff 与大文件

diff 在 daemon 里用 gix 算 tree-to-tree，输出结构化的 `DiffSet`（文件列表 + hunk + 行内范围），客户端按需拉取 hunk 内容；二进制文件只给元数据。

```rust
pub struct DiffSet { pub base: TreeId, pub head: TreeId, pub files: Vec<FileDiff>, pub uncaptured: Vec<Uncaptured> }
pub struct FileDiff { pub path: PathBuf, pub old_path: Option<PathBuf>, pub status: FileStatus, pub hunks: Vec<HunkMeta>, pub binary: bool }
pub struct HunkMeta { pub id: HunkId, pub old_start: u32, pub old_lines: u32, pub new_start: u32, pub new_lines: u32 }
```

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
- 大仓库：用文件系统事件加 mtime/size 缓存做增量捕获，避免每轮全量哈希（设计；跨平台文件监听库的选择待定，不属于「终端或 UI 库」，可以用）。
- 影子仓库定期 `gc`（只针对影子仓库），按保留策略删 ref 后清理。
- 所有路径比较在 Windows 上注意大小写不敏感与长路径（待验证）。
