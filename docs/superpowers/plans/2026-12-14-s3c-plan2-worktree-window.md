# S3c 计划 2：worktree 的窗口界面 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 侧栏按 仓库 → worktree → pane 三级显示；窗口里能添加 / 移除仓库、新建 worktree（弹层）、在 worktree 里开 pane、设工作区状态、删除（确认弹层列出会丢的东西）、批准或跳过仓库命令（卡片）、失败后重试。后端（计划 1）已经就绪；本计划补两个窗口要用的后端操作（删除前的检查、跳过仓库命令）。

**Architecture:** 与 S3b 的审查窗口同一个分工。`berth-ui-model`：`AppModel` 记住快照与补丁里的 `repos` / `worktrees`；`wtree`（纯函数）把它们与 pane 组织成侧栏的树；`wtui`（每个窗口一个的小状态机）管弹层（新建、状态、删除确认、添加仓库）与请求（输入事件 → 请求 / 重画）。`berth-shell`：侧栏行从「一列 pane」改成「条目」（仓库标题、worktree 行、pane 行、其他），新增 worktree 的操作按钮、审批卡片与一个通用的表单弹层。`berth-app`：把动作交给模型，请求走后台线程的短连接——**用 `ClientKind::App` 握手**（daemon 只接受窗口或终端里的命令行批准仓库命令；窗口进程没有控制终端）。

**Tech Stack:** Rust、nsh、term-proto。

**Spec:** `docs/superpowers/specs/2026-12-14-s3c-worktree-design.md`（§5.8、§6 的 ui-model 与手动验收）。

## Global Constraints

- 侧栏的树：每个仓库一组（标题 = 主 checkout 目录名；`berth.toml` 有问题时标「!」并在标题下列出）；组内 worktree 按 主 checkout 在前、其余按分支名；worktree 行 `分支 · 状态`（主 checkout 标「主」，备注非空时接在后面）；它的 pane 行缩进在下面（S2 的状态环 / 未读 / Feed 卡片、S3b 的「审」照旧）。不属于任何已知 worktree 的 pane 在最后的「其他」组（没有这样的 pane 就不显示这一组）。一个仓库也没有时不显示任何分组（与现在一样是一列 pane）。
- worktree 行的进度：`progress` 有 `error` → 红色一行「✗ <step>：<error>」与「重试」「删除」；没有 `error` → 灰色「… <step>」；`notes` 各一行灰色「! …」。
- 审批卡片（挂在 worktree 行下，样式同 Feed 卡片）：标题「仓库要运行这些命令」，每条 `[种类] 命令全文`；按钮「批准并运行」（发 `Approve { repo, hashes = 卡片上这几条的哈希 }`）与「不运行」（发 `Skip { id }`）。
- 操作：仓库标题上「+ worktree」「移除」；worktree 行上「+ pane」「状态」「删除」（主 checkout 没有「删除」）；侧栏底部「添加仓库…」。
- 弹层（同一时刻每个窗口最多一个；Esc / 「取消」关闭；与现有的「新建 pane」弹层互斥）：
  - 添加仓库：路径输入框。
  - 新建 worktree：分支名（必填）、起点（留空 = 默认分支）、「运行 setup」开关（默认开）。
  - 状态：四个状态按钮（当前的高亮）+ 备注输入框 + 「保存」。
  - 删除确认：打开时先发 `RemoveCheck { id }`，显示「检查中…」；回来后列出：会被关闭的 pane（模型里这个 worktree 的 pane）、未提交 / 未跟踪的文件（前 20）、改过的本地文件、archive 命令（未批准的标出）、分支是否已合并。按钮：「删除（保留分支）」「删除并删分支」（只在已合并时可用）；有未提交改动、或 archive 未批准时这两个换成红色的「强制删除」（`force`）；只有本地文件改过时是「放弃本地文件并删除」（`discard_local`）。
- 请求失败、被拒：结果一句话显示在弹层里（弹层开着时）或侧栏底部的提示行（弹层已关），不弹窗；3 条以内，新的顶掉旧的；用户做下一个动作时清掉。
- 新建成功后弹层关闭；新 worktree 由状态补丁出现在侧栏里（不等请求的回复去插入）。
- 协议只加不改：`WorktreeRequest` 的 `RemoveCheck`、`Skip`；`WorktreeReply` 的 `local`、`merged`、`panes`（daemon 也给一份会被关闭的 pane，命令行的 `--check` 用）。

## Review Focus

1. 窗口里点「批准并运行」之后文件被改：只批准卡片上那几条（哈希），新的仍然等批准。
2. 删除确认弹层开着时 worktree 的状态变了（agent 又改了文件）：点删除时 daemon 仍然会拒绝并说明，窗口显示原因，不会按弹层里过时的信息强删。
3. 新建弹层里输入到一半，daemon 推来状态补丁（别的 worktree 的进度）：输入框与文字不丢。
4. 一个仓库 30 个 worktree、每个 3 个 pane：侧栏仍然可用（不整体卡顿）。
5. 断线重连后侧栏的树与 daemon 一致；开着的弹层不留下过时的「检查中…」。

---

### Task 1: 后端补两个操作

**Files:** `crates/term-proto/src/msg.rs`（+ samples、baseline）、`crates/berthd/src/worktrees.rs`、`crates/berth-cli/src/{cli,worktree}.rs`、`crates/berth-cli/tests/worktree.rs`。

- `RemoveCheck { id }` → `WorktreeReply { dirty, local, commands = archive 命令（message 里说明有几条没批准）, merged, panes }`：只读，不改任何东西；目录不在了时全空。
- `Skip { id }`：不运行这次新建剩下的仓库命令——`pending` 清空、`stage` 置空、进度清掉；只对停在 `approve` / `setup`（失败）/ `tabs` 的 worktree 有效；pane 里只能对自己的 worktree 用。
- 命令行：`berth worktree rm W --check`、`berth worktree skip W`。
- [ ] 端到端测试：`rm --check` 列出未提交文件 / 改过的本地文件 / archive 命令 / 是否合并，且不删除、不运行 archive；`skip` 之后 `pending` 为空、进度为空、命令没有运行。
- [ ] 提交 `feat: worktree 删除前的检查与跳过仓库命令`。

### Task 2: `berth-ui-model`：仓库与 worktree 进模型，侧栏的树

**Files:** `crates/berth-ui-model/src/model.rs`（`repos()` / `worktrees()`，补丁与快照）、Create `crates/berth-ui-model/src/wtree.rs`。

```rust
pub enum Node { Repo { root, name, warnings }, Worktree(WorktreeRow), Pane { id: String }, Others }
pub struct WorktreeRow { pub id, pub repo, pub title /* 「feat/x · 待审查 — 备注」 */, pub main: bool,
    pub progress: Option<(String /* 文字 */, bool /* 是错误 */)>, pub notes: Vec<String>,
    pub pending: Vec<RepoCommand>, pub can_retry: bool }
pub fn tree(repos: &[RepoState], worktrees: &[WorktreeState], panes: &[PaneView]) -> Vec<Node>;
```

- [ ] 测试：分组与排序、「其他」组的出现条件、没有仓库时只有 pane、进度 / 错误 / 提示 / 待批准的呈现、快照与四种补丁后模型里的内容、重连换快照。
- [ ] 提交 `feat(ui-model): 仓库与 worktree 的侧栏树`。

### Task 3: `berth-ui-model::wtui`（弹层与请求）

**Files:** Create `crates/berth-ui-model/src/wtui.rs`。

```rust
pub enum Popup { AddRepo, NewWorktree { repo }, Status { id, status, comment }, Remove { id, check: Option<RemoveInfo>, checking: bool } }
pub enum Input { OpenAddRepo, OpenNew { repo }, OpenStatus { id }, OpenRemove { id }, Close,
    SubmitAddRepo { path }, SubmitNew { branch, base, setup: bool }, SubmitStatus { status, comment },
    Remove { delete_branch, force, discard_local }, ForgetRepo { root }, Approve { id }, Skip { id }, Retry { id },
    Reply { req_id, result: Result<WorktreeReply, String> }, Reconnected }
pub enum Output { Request { req_id, req: WorktreeRequest }, Render }
pub struct WtUi { /* popup、notices、在途请求（req_id → 是哪种） */ }
impl WtUi { pub fn handle(&mut self, input: Input, worktrees: &[WorktreeState]) -> Vec<Output>;
    pub fn popup(&self) -> Option<&Popup>; pub fn notices(&self) -> &[String]; }
```

- [ ] 测试：每个提交产生的请求（`Approve` 带卡片上的哈希、`SubmitNew` 的 `no_setup`）；`OpenRemove` 发 `RemoveCheck` 并在回复后填 `check`；过时的检查回复（弹层已换）被丢弃；成功关弹层、失败把原因留在弹层里；弹层关着时失败进提示行；`Reconnected` 清掉在途请求与「检查中」；空分支名不发请求。
- [ ] 提交 `feat(ui-model): worktree 的弹层与请求`。

### Task 4: `berth-shell`：侧栏条目与表单弹层

**Files:** `crates/berth-shell/src/nsh/mod.rs`（`SidebarEntry`、`WorktreeLine`、`SidebarAction` 的新变体、`set_sidebar` 的签名、渲染）、Create `crates/berth-shell/src/form.rs`（与平台无关的弹层描述：标题、文字行、输入框（key、标签、初值）、开关、按钮（文字、动作、是否危险、是否可用）、状态文字）。

- 表单弹层的输入框文字存在外壳的表里（同 S3b 的批注输入框），页面重建不丢；按钮按下时把各输入框的当前值随动作一起交出。
- [ ] `cargo clippy` 三平台干净；`form.rs` 的纯逻辑（取值、默认值）有单测。
- [ ] 提交 `feat(shell): 侧栏的仓库 / worktree 条目与表单弹层`。

### Task 5: `berth-app` 接线

**Files:** `crates/berth-app/src/sidebar.rs`（由 `wtree::tree` 生成条目）、Create `crates/berth-app/src/worktree.rs`（弹层 → 表单描述、表单动作 → `wtui::Input`、请求线程）、`app.rs`。

- 请求线程：`Client::connect(paths, ClientKind::App)` → `request` → 结果 `post_ui` 回来交给窗口的 `WtUi`。
- 「+ pane」：`Event::NewPane` 带 `worktree`（模型里的 `NewPane` 加这个字段，cwd 留空）。
- 冒烟：加一个仓库（冒烟自己的临时目录里 `git init` 的）并等它出现在模型里（或 5 秒），不作为通过条件，只打印 `smoke worktree tree`。
- [ ] 单测：条目映射、表单动作映射；冒烟（CI）。
- [ ] 提交 `feat(app): worktree 的侧栏与弹层`。

### Task 6: 文档与全量检查

- [ ] docs/09（侧栏的实际做法）、docs/10（`rm --check`、`skip`）、spike-report（规格 §6 的四项手动验收）。
- [ ] fmt、clippy（含 Windows 交叉）、`cargo test --workspace`、冒烟；提交 `docs: S3c worktree 窗口`，推送，CI 三平台（失败就修）。
