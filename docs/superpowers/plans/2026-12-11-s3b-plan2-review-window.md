# S3b 计划 2：审查窗口 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 侧栏每个 pane 行有「审」按钮，打开一个没有画布的审查窗口：左边改动文件列表，右边选中文件的 diff（nsh 文字行），可以切基准、单行 / 整个文件批注、编辑 / 删除 / 已解决、发送给 agent（含排队与取消）、按块回滚与撤销。后端（计划 1）已经全部就绪。

**Architecture:** 逻辑全在 `berth-ui-model`：`diffview`（解析统一 diff、2000 行上限）与 `review`（每个审查窗口一个 `ReviewModel`：基准、选中的文件、展开的输入框、批注归位、要发的请求；输入事件 → 效果；`page()` 生成要画的纯数据）。`berth-shell` 的 nsh 加一种窗口：没有画布、没有布局，内容由它自己的信号驱动（头部、文件列表、diff 各一个，互不牵连）；输入框的文字存在外壳自己的表里，不随页面重建丢失。`berth-app` 把模型接上：「审」按钮、请求走后台线程的短连接（与 `berth` 命令行一样用 `Client::request`，不动长连接）、响应送回 UI 线程交给模型、`ReviewChanged` 与重连时重新拉取。

**Tech Stack:** Rust、nsh、term-proto（`Request::Diff` / `Request::Review`）。

**Spec:** `docs/superpowers/specs/2026-12-11-s3b-review-design.md`（§2、§4、§5.6、§6 的 ui-model 与手动验收）。

## Global Constraints

- 窗口标题「审查 — <pane 短 id> <命令名>」；同一个 pane 再点「审」把已有窗口提到前面（nsh 窗口自己的 `focus()`），不开第二个。窗口关闭即丢弃它的模型（批注在 daemon 里，不丢）。
- 基准：「本轮」（`LatestTurn`；回复里的 `turn` 是第几轮，可切「上一轮 / 下一轮」= `Turn(n∓1)`，n ≥ 1）、「未提交」（`Uncommitted`）、「相对 <默认分支>」（`Reference(default_branch)`，默认分支由 daemon 在 `ReviewReply.default_branch` 里给，取不到时 `main`）。
- 每次拉取 = 一个 `Diff` 请求 + 一个 `Review(List)` 请求，各自带递增的 `req_id`；只接受每类最新一次请求的响应（旧响应丢弃）。动作（批注、编辑、删除、已解决、发送、取消、回滚、撤销）各发一个 `Review` 请求；回复里带全部批注 / 回滚记录，直接替换；回滚与撤销成功后再拉一次 diff。
- 头部一行：基准按钮、「刷新」、「发送给 agent (K)」（K = 草稿 + 未解决的已发送；`pending_send` 时换成「等 agent 空闲后发送…」与「取消」）、「撤销回滚」（有未撤销的回滚记录时）；第二行是标注：diff 的 `low_precision` / `overlaps` / `interrupted` / `stale` / `truncated` / 未捕获 N 个 的说明，以及最近一次动作的结果或错误（一句话，不弹窗）。
- 左栏每行 `状态字母 路径 +a −d`，有批注的加 `💬 n`（不含已解决）；选中的行高亮；未捕获的文件灰色列在最后（「路径 — 密钥类 / 超过大小上限 / 嵌套仓库」）。默认选中第一个文件；重新拉取后若原选中的文件还在就保持。
- 右栏：文件标题（路径、「批注整个文件」）；二进制只显示「二进制文件」；每个改动块标题 `@@ -a,b +c,d @@` 与「回滚」（这一块与某条未撤销的回滚记录的路径和四个数完全相同时显示「已回滚」，不显示按钮）；行 = `旧行号 新行号 符号 内容`，增行绿底 `0xe6ffec`、删行红底 `0xffebe9`；单个文件最多画 2000 行 diff，多出的显示「还有 N 行没显示，用 `berth diff` 查看」。
- 批注：点增行或上下文行（有新行号的行）在它下面展开输入框（回车保存、Esc 取消；保存空白 = 取消）；整个文件的批注输入框在文件标题下。卡片：正文、状态（草稿 / 已发送 / 已解决）、「编辑」「删除」「已解决」/「重新打开」。编辑已有批注 = 展开预填它正文的输入框，保存发 `Edit`。
- 批注归位：`Line(n)` / `Lines(a, _)` 的 `a` 在当前选中文件 diff 的某个可见行的新行号里 → 显示在该行下；`File` → 文件标题下；否则（行不在可见行里、或被 2000 行截掉）列在文件末尾「其他批注」里，附 `snippet`。只显示 `path` 等于该文件的批注。
- 切基准、重新拉取、选别的文件时，正在编辑的输入框：同一文件同一位置还在就保留（文字也保留），否则关掉；输入框里的文字由外壳保存在 `REVIEW_INPUTS` 表里，页面重建不丢。
- 断线：重连成功（`Connected`）后每个审查窗口重新拉取一次；收到 `ReviewChanged { root }` 且 `root` 等于窗口最近一次回复里的 `root` 时重新拉取批注（`List`），不重拉 diff。
- 请求失败（daemon 拒绝、连不上、超时 10 秒）→ 标注行显示原因；不重试。
- 协议只加不改：`ReviewReply.default_branch`（新 tag）；基准更新。

## Review Focus

1. 一个很长的 diff（单文件 5 万行）：窗口不卡死（2000 行上限生效，其余用提示代替）。
2. 正在输入批注时，daemon 推来 `ReviewChanged`（另一个客户端加了批注）：输入框和里面的文字不丢。
3. 慢响应：快速切三次基准，最终显示的是最后一次的结果。
4. 批注的行在切基准后不见了：批注出现在「其他批注」里，没丢。
5. 窗口开着时 daemon 重启：重连后窗口内容恢复。

---

### Task 1: 协议与 daemon 的默认分支

**Files:**
- Modify: `crates/term-proto/src/msg.rs`（`ReviewReply` 加 `#[prost(string, tag = "6")] pub default_branch: String`）、`src/samples.rs`、`schema/baseline.txt`（`BERTH_UPDATE_SCHEMA=1`）。
- Modify: `crates/berthd/src/reviewops.rs`（`reply_of` 填 `default_branch`：工作区的 `Shadow::default_branch()`）。
- Test: `crates/berthd/tests/turns.rs` 加 `review_reply_carries_default_branch`（仓库里只有 `main` 分支 → `"main"`）。

- [ ] Step 1: 写测试（失败）。
- [ ] Step 2: 实现；`cargo test -p term-proto -p berthd --test turns` 通过。
- [ ] Step 3: 提交 `feat: 审查回复带仓库默认分支`。

### Task 2: `berth-ui-model::diffview`（解析统一 diff）

**Files:**
- Create: `crates/berth-ui-model/src/diffview.rs`；`lib.rs` 加 `pub mod diffview;`。

**Interface:**

```rust
pub const MAX_LINES: usize = 2000;
pub enum LineKind { Add, Del, Ctx, NoNewline }
pub struct Line { pub kind: LineKind, pub old: Option<u32>, pub new: Option<u32>, pub text: String }
pub struct Hunk { pub header: String, pub old_start: u32, pub old_lines: u32, pub new_start: u32, pub new_lines: u32, pub lines: Vec<Line> }
pub struct FileView { pub path: String, pub old_path: String, pub binary: bool, pub hunks: Vec<Hunk>, /// 被上限截掉的行数
    pub hidden: usize }
/// 把整段统一 diff 切成每个文件的视图（按 `diff --git` 分段；路径取 `+++ b/` / `--- a/`，`/dev/null` 时取另一边；
/// git 加了引号的路径按 C 风格反转义）。每个文件最多保留 `MAX_LINES` 行（含块标题），多的计入 `hidden`。
pub fn parse(patch: &str) -> Vec<FileView>;
```

- 行号：块内从 `old_start` / `new_start` 起算；`-` 只有旧行号、`+` 只有新行号、上下文两个都有；`\ No newline at end of file` → `NoNewline`，没有行号。
- `@@ -a +c @@`（省略行数）按 1 处理；`Binary files … differ` / `GIT binary patch` → `binary = true`。

- [ ] Step 1: 测试：多文件多块、新增文件（`/dev/null`）、删除文件、改名（`rename from/to`，无块）、二进制、`\ No newline`、`@@ -0,0 +1 @@`、带引号的中文路径 `"a/\344\270\255.txt"`、超过 2000 行时 `hidden` 正确且块标题计入。
- [ ] Step 2: 实现到测试通过；clippy 干净。
- [ ] Step 3: 提交 `feat(ui-model): 解析统一 diff`。

### Task 3: `berth-ui-model::review`（审查窗口的模型）

**Files:**
- Create: `crates/berth-ui-model/src/review.rs`；`lib.rs` 加 `pub mod review;`。

**Interface（要点）：**

```rust
pub enum BaseChoice { Latest, Turn(u64), Uncommitted, Branch }
pub enum Spot { File, Line(u32) }               // 输入框 / 批注挂的位置
pub struct Editing { pub path: String, pub spot: Spot, pub id: Option<u64> /* 编辑已有 */, pub seed: String }
pub enum Input {
    Open, Reconnected, Changed { root: String },
    Reply { req_id: u64, result: Result<response::Resp, String> },
    SelectFile(String), SetBase(BaseChoice), PrevTurn, NextTurn, Refresh,
    ClickLine { path: String, new_line: u32 }, AnnotateFile(String),
    EditAnnotation(u64), Save(String), Cancel,
    Remove(u64), Resolve(u64, bool), Send, CancelSend, Revert { path: String, hunk: usize /* 从 1 开始 */ }, Undo,
}
pub enum Output { Request { req_id: u64, req: request::Req }, Render }
pub struct ReviewModel { /* pane、base、diff、files、selected、annotations、reverts、pending、root、default_branch、notice、editing、最新的 diff/list 请求 id、next_id */ }
impl ReviewModel {
    pub fn new(pane: String, first_req_id: u64) -> Self;
    pub fn handle(&mut self, input: Input) -> Vec<Output>;
    pub fn page(&self) -> Page;                 // 纯数据，见下
}
pub struct Page { pub header: Header, pub files: Vec<FileRow>, pub body: Vec<BodyRow> }
pub struct Header { pub base: String /* 「本轮 第 3 轮」等 */, pub can_prev: bool, pub can_next: bool, pub branch: String,
    pub send: SendButton, pub can_undo: bool, pub notes: Vec<String> }
pub enum SendButton { Send(usize), Pending, Nothing }
pub struct FileRow { pub path: String, pub label: String /* "M src/a.rs +3 −1 💬 2" */, pub selected: bool, pub uncaptured: bool }
pub enum BodyRow {
    FileTitle { path: String }, Binary,
    HunkTitle { index: usize, header: String, reverted: bool },
    Line { key: String, old: String, new: String, sign: char, text: String, kind: LineKind, new_line: Option<u32> },
    Input { key: String, seed: String },     // key 稳定：`<path>#file` / `<path>#L<n>` / `edit#<id>`
    Card { id: u64, text: String, state: String, resolved: bool },
    Others,                                   // 「其他批注」标题
    Snippet(String), Hidden(usize),
}
```

- 请求构造：`Diff(DiffRequest { pane, base })`、`Review(ReviewRequest { pane, op })`；`Annotate` 的 `base` 与当前基准相同；`Revert` 用 `hunk_index`（`hunk` 为 None）。
- 只接受最新的 diff / list 请求的响应；动作的回复（`ReviewReply`）总是接受并替换批注；`Revert` / `Undo` 成功后再发一次 diff 请求；回复里的 `message` 进标注行。
- `Save` 成功的判定：发出请求即关掉输入框（失败时标注行显示原因，文字不保留——简单起见）。

- [ ] Step 1: 测试（全部纯逻辑）：`Open` 发出 diff + list 两个请求；旧响应被丢弃；选中文件保持 / 回退到第一个；批注归位（可见行、整个文件、其他批注）；2000 行之外的批注进「其他批注」；切基准时同一位置的输入框保留、别的关掉；`ClickLine` 只对有新行号的行生效；发送按钮计数（草稿 + 未解决的已发送）与 `pending`；已回滚的块标记；`Revert` 请求带 `hunk_index`；`Revert` 回复后再拉 diff；`Changed` 只在 root 相同时拉 list；`Reconnected` 两个都拉；`Turn` 上一轮 / 下一轮的边界（n ≥ 1；最新一轮之后不能再下一轮）。
- [ ] Step 2: 实现到测试通过。
- [ ] Step 3: 提交 `feat(ui-model): 审查窗口的模型`。

### Task 4: `berth-shell` 的审查窗口

**Files:**
- Create: `crates/berth-shell/src/review_page.rs`（与平台无关的页面数据：和 `berth_ui_model::review::Page` 同形的结构体，外壳不依赖 ui-model）；`lib.rs` 导出。
- Modify: `crates/berth-shell/src/nsh/mod.rs`：
  - `pub fn open_review_window(title: String) -> WindowHandle`（与普通窗口共用编号，但单独登记在 `REVIEW_WINDOWS`）、`pub fn close_review_window(h)`、`pub fn raise_review_window(h)`、`pub fn set_review(h, Page)`（三部分分别比较，只唤醒变化的那部分）、`pub fn set_review_handler(Box<dyn Fn(WindowHandle, ReviewAction) + Send + Sync>)`。
  - `ReviewAction`：与 `berth_ui_model::review::Input` 中用户动作一一对应（`SelectFile`、`SetBase`、`PrevTurn`、`NextTurn`、`Refresh`、`ClickLine`、`AnnotateFile`、`EditAnnotation`、`Save(String)`、`Cancel`、`Remove`、`Resolve`、`Send`、`CancelSend`、`Revert`、`Undo`）。
  - 根组件里审查窗口用自己的 `each` 与信号（头部 / 文件列表 / 正文各一个信号）；窗口关闭（`on_open_change`）走现有的 `window_closed` 回调。
  - 输入框：`input().default_value(REVIEW_INPUTS[h][key] 或 seed).auto_focus(true)`，`on_change` 写 `REVIEW_INPUTS`，`on_submit` → `Save(text)` 并清掉这一项，`Escape` → `Cancel` 并清掉。
  - 「提到前面」：每个审查窗口一个 `raise` 计数信号，变化时在窗口内容里调 `current_window().focus()`。
- Test: `review_page.rs` 里没有逻辑可测时不加测试；nsh 部分靠冒烟（Task 5）与手动验收。

- [ ] Step 1: 实现；`cargo clippy` 三平台（Windows 交叉检查）干净。
- [ ] Step 2: 提交 `feat(shell): 审查窗口`。

### Task 5: `berth-app` 接线

**Files:**
- Create: `crates/berth-app/src/review.rs`（`fn to_page(&berth_ui_model::review::Page) -> berth_shell::review_page::Page`；`fn to_input(ReviewAction) -> Input`；后台请求线程 `spawn_request(paths, handle, req_id, req, deliver)`：`Client::connect(paths, ClientKind::Cli)` → `request(req, 10s)` → `Result<Resp, String>`）。
- Modify: `crates/berth-shell/src/nsh/mod.rs` 的侧栏行加「审」按钮 → `SidebarAction::Review(pane)`。
- Modify: `crates/berth-app/src/app.rs`：`reviews: RefCell<HashMap<u32 /* handle */, ReviewWin { pane, model }>>`；`SidebarAction::Review(pane)`：已有窗口 → `raise_review_window`，否则 `open_review_window`（标题按规格）+ `Input::Open`；处理 `Output::Request`（后台线程，结果 `post_ui` 回来交给对应窗口的模型，窗口已关则丢弃）与 `Output::Render`（`set_review`）；`on_conn` 里 `Connected`（非首次）→ 每个窗口 `Reconnected`；`Event::Patch` 里的 `ReviewChanged { root }` → 每个窗口 `Changed`；`window_closed` 里是审查窗口就移除。
- Modify: `crates/berth-app/src/smoke.rs` / `app.rs`：冒烟在第二个窗口之后为第一个 pane 打开一个审查窗口，等它收到第一次回复（或 5 秒）再继续；冒烟结束前关掉。
- Test: `review.rs` 的 `to_page` / `to_input` 映射单测；冒烟（三平台 CI）。

- [ ] Step 1: 实现；`timeout 120 cargo run -q -p berth-app -- --smoke` 打印 `smoke ok`（本机显示环境不可用时以 CI 为准，并在报告里说明）。
- [ ] Step 2: 提交 `feat(app): 侧栏「审」按钮与审查窗口`。

### Task 6: 文档与全量检查

**Files:**
- Modify: `docs/09-ui-blocks.md`（S3b 注里补窗口：入口、布局、请求走短连接）、`docs/spike-report.md`（手动验收加规格 §6 的四项）。

- [ ] Step 1: `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、Windows 交叉 clippy、`cargo test --workspace`、冒烟。
- [ ] Step 2: 提交 `docs: S3b 审查窗口`，推送，触发 CI，三平台通过（失败就修）。
