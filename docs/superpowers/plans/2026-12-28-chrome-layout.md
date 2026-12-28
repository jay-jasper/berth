# 窗口布局与控件改版 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 照 Rex / AgentTerm 的交互重排主窗口：红绿灯悬停才出、侧栏即标签栏、收起后胶囊与贴边偷看、细标题行。

**Architecture:** 悬停逻辑放进 berth-shell 的纯函数状态机（`nsh/hover.rs`），视图只读它的输出；红绿灯用 nsh 的 `TitleBarControls::App` + `window_control` 自己画；侧栏与顶栏在 `sidebar_view.rs`、`mod.rs::window_body` 里重排；标题规则在 berth-app `sidebar.rs::label`；默认值在 berth-theme `form.rs`。

**Tech Stack:** Rust，nsh 76eabc8（不升级），berth-theme 风格文件。

**Spec:** `docs/superpowers/specs/2026-12-28-chrome-layout-design.md`

## Global Constraints

- 只在 macOS 藏系统窗口按钮；Windows、Linux 保留系统的（spec「不做」）。
- 数值：红绿灯直径 12pt、间距 8pt、起点 (16,14)；A 区 120×40；淡入淡出 150ms、离开等 250ms；胶囊 左10 上7 高30；贴边条 8pt 宽、从 48pt 往下、停 120ms 浮出、离开 200ms 收；侧栏动画 0.18s；pane 行 30pt；标题行 40pt；顶栏右侧图标平时 35% 不透明。
- `form.motion == false` 时不做任何动画（时长取 0）。
- 用户自己的风格文件里写过的值不改；只改内置默认。
- 所有新文案走 `tr!`，英文进 `crates/berth-i18n/en.toml`，`cargo test -q -p berth-i18n --test complete` 要过。
- 标题永远不出 pane 内部编号。
- 不碰用户的 daemon / 配置；测试用临时目录。

## Review Focus

1. 鼠标从 A 区挪到胶囊或标题行按钮时不闪（离开延迟内又进入要取消收起）——`hover.rs` 测试 `reenter_cancels_hide`。
2. 偷看浮出时按 Esc、点了侧栏里的 pane 行，侧栏收回且焦点回终端——`hover.rs` 测试 `escape_and_select_end_peek`。
3. 没有名字、没有 OSC 标题、目录为空时标题不为空也不带编号——`sidebar.rs` 测试 `label_never_shows_id`。
4. 选了 `tabs.place = bar/title` 的用户：横向标签栏照旧出现，红绿灯照旧悬停才出——`sidebar_view.rs` 测试 `tab_placement` 扩充。
5. 断开连接时底部出现警告行，连上时没有「已连接」——`sidebar.rs` 测试 `footer_is_empty_when_connected`。

---

### Task 1: 标题规则

**Files:**
- Modify: `crates/berth-ui-model/src/model.rs`（`PaneView` 加 `named: bool`：given/summary/title 有一个非空）
- Modify: `crates/berth-app/src/sidebar.rs:186`（`label`）
- Test: `crates/berth-app/src/sidebar.rs` tests

**Interfaces:**
- Produces: `pub fn label(p: &PaneView) -> String`（签名不变，行为变）；`pub fn short_dir(dir: &str, home: &str) -> String`。

- [ ] Step 1: 写测试 `label_never_shows_id`：`named=false, name="zsh", dir="/home/u/code/berth"`、home `/home/u` → `"~/code/berth · zsh"`；`dir=""` → `"zsh"`；`named=true, name="改侧栏"` → `"改侧栏"`；任何情况结果不含 `p.id` 前 6 位。`short_dir("/home/u", "/home/u") == "~"`，超过 32 字从头截成 `"…/末尾"`。
- [ ] Step 2: `cargo test -q -p berth-app label_never_shows_id` → FAIL（还带编号）。
- [ ] Step 3: 实现。`named` 在 `from_state` 里算；`label` 用 `dirs`/`HOME` 环境变量取家目录（照现有 `hint` 的清洗），`named` 时只用 name。
- [ ] Step 4: 同命令 → PASS；`cargo test -q -p berth-app` 全过（旧测试里断言带编号的改掉）。
- [ ] Step 5: 提交 `feat: 标题不再显示 pane 编号，没名字时用目录 · 程序`。

### Task 2: 悬停状态机

**Files:**
- Create: `crates/berth-shell/src/nsh/hover.rs`
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`mod hover;`）

**Interfaces:**
- Produces:
  - `pub(crate) struct Hover { pub corner: bool, pub peek: bool }`（corner = 显示红绿灯/胶囊/标题行按钮；peek = 浮出侧栏）
  - `pub(crate) enum HoverIn { EnterCorner, LeaveCorner, EnterEdge, LeaveSide, EnterSide, Timer(u64), Escape, Select, Toggle }`
  - `pub(crate) struct HoverMachine` 带 `fn feed(&mut self, ev: HoverIn, now_ms: u64) -> Option<(u64, u64)>`（返回要排的计时器：(token, 到期 ms)）与 `fn state(&self) -> Hover`。
  - 常量 `HIDE_MS = 250`、`PEEK_MS = 120`、`UNPEEK_MS = 200`、`FADE_MS = 150`。

- [ ] Step 1: 测试：`corner_shows_on_enter_and_hides_after_delay`（Enter→corner；Leave 后 Timer 到期前仍 true，到期后 false）；`reenter_cancels_hide`（Leave→Enter→旧 Timer 到期，仍 true）；`edge_peeks_after_dwell`（EnterEdge，Timer(PEEK) 后 peek；EnterEdge 后立刻 LeaveSide 再旧 Timer 到期不 peek）；`escape_and_select_end_peek`；`toggle_clears_both`。
- [ ] Step 2: `cargo test -q -p berth-shell hover` → FAIL（没有模块）。
- [ ] Step 3: 实现：每次排计时器递增 token，只认最新 token。
- [ ] Step 4: PASS。
- [ ] Step 5: 提交 `feat: 窗口悬停（左上角、贴边偷看）的状态机`。

### Task 3: 自己画红绿灯（macOS）

**Files:**
- Modify: `crates/berth-shell/src/nsh/chrome.rs`（`window_attributes`：非 System 标题栏且 macOS → `t.controls = TitleBarControls::App`，去掉 `controls_offset`）
- Create: `crates/berth-shell/src/nsh/lights.rs`（`pub(super) fn lights(shown: impl Fn() -> bool + 'static) -> AnyElement`）
- Test: `chrome.rs` tests

**Interfaces:**
- Consumes: `Hover.corner`（Task 2）。
- Produces: `lights(shown)`：三颗 12pt 圆，8pt 间距，`window_control(Close/Minimize/Maximize)`；组悬停显示 × − + 符号；`window_state()` 非前台时灰色（`fg.tertiary`）；全屏时返回空；`shown()` 为假时 opacity 0 且不接点击，透明度过渡 `FADE_MS`（motion 关时 0）。`pub(super) fn app_lights() -> bool`（macOS 且标题栏非 System）。

- [ ] Step 1: 测试 `macos_hides_system_controls`：`window_attributes(TitleBar::Unified)` 在 macOS 上 `title_bar.controls == App`；`TitleBar::System` 不改。（`#[cfg(target_os = "macos")]`）
- [ ] Step 2: `cargo test -q -p berth-shell macos_hides_system_controls` → FAIL。
- [ ] Step 3: 实现 `chrome.rs` 改动与 `lights.rs`。
- [ ] Step 4: PASS；`cargo clippy -p berth-shell -- -D warnings` 过。
- [ ] Step 5: 提交 `feat: macOS 自己画红绿灯，悬停才显示`。

### Task 4: 侧栏标题行、搜索、底部

**Files:**
- Modify: `crates/berth-shell/src/nsh/sidebar_view.rs`（`sidebar_view` 顶部与底部、新建菜单）
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`window_body` 去掉侧栏顶上的拖动空条，换成标题行；`Sidebar` 加 `workspace: String`；`set_sidebar` 多传一个参数；`SidebarAction::Filter(String)` 不需要——过滤在视图内做）
- Modify: `crates/berth-app/src/sidebar.rs`（`footer`：连上时返回空串）与调用 `set_sidebar` 处
- Test: `sidebar.rs` 的 `footer_is_empty_when_connected`；`sidebar_view.rs` 的 `filter_rows`

**Interfaces:**
- Consumes: `lights`（Task 3）、`HoverMachine`（Task 2）。
- Produces: `pub(super) fn sidebar_title(handle: u32, name: String, hover: Signal<Hover>) -> AnyElement`（40pt，`window_drag(true)`；左：名字 ⇄ 红绿灯；右：◧ 收起、＋ 新建菜单，corner 时才显示）；`pub(super) fn new_menu(handle: u32) -> Vec<MenuItem>`（新建 pane ⌘T、用命令新建…、添加仓库…）；`pub(super) fn filter_rows(entries: &[SidebarEntry], q: &str) -> Vec<SidebarEntry>`（按 label 不分大小写包含；分组头只在组里还有行时保留）。底部：收件箱图标（角标=未读数，来自 `inbox_title` 改成 `inbox_unread: usize`）、文件右栏开关（`RailToggle(Files)`）、设置；`footer` 非空时在底部上方显示一行警告。

- [ ] Step 1: 测试 `footer_is_empty_when_connected`（Connected、无放大、无更新 → `""`；Disconnected → 含「已断开」）；`filter_rows` 测试（两个仓库各一行，查一个名字只剩那组；空查询原样）。
- [ ] Step 2: 两个测试 FAIL。
- [ ] Step 3: 实现。Windows/Linux 标题行左边不画红绿灯，只有名字。
- [ ] Step 4: PASS；`cargo test -q -p berth-i18n --test complete` 过（新增文案进 en.toml、删掉不用的）。
- [ ] Step 5: 提交 `feat: 侧栏标题行悬停出红绿灯，底部只留图标，连上时不显示状态`。

### Task 5: pane 行与分组头

**Files:**
- Modify: `crates/berth-shell/src/nsh/sidebar_view.rs`（pane 行、仓库组头）

**Interfaces:**
- Produces: pane 行 30pt 单行：图标（agent 图标或终端）、标题、状态点（Ring 的颜色，Plain 不画）、`⌘N`（前 9 行，按出现顺序）；`group_hover` 时 `⌘N` 隐去、出现「⋯」（原行菜单）「✕」（`SidebarAction::Close`）。选中 = `tok("selected")` 浅底，无描边、无彩条（`RowStyle::Filled`；`Stripe` 仍可选）。消息、端口、卡片照旧挂在行下面。仓库组头的 ＋ 与 ⋯ 悬停才出。`pub(super) fn row_hint(index: usize) -> Option<String>`（0..9 → `⌘1`…`⌘9`；非 macOS `Ctrl+1`）。

- [ ] Step 1: 测试 `row_hint`：0→`⌘1`（macOS），8→`⌘9`，9→None。
- [ ] Step 2: FAIL。
- [ ] Step 3: 实现。⌘1…⌘9 已有切换快捷键就复用（`keys.rs` 查 `select_pane_N`）；没有就只显示 hint 不加键——ruling 写进账本。
- [ ] Step 4: PASS。
- [ ] Step 5: 提交 `feat: 侧栏 pane 行改成一行，悬停出更多与关闭`。

### Task 6: 收起后的胶囊与贴边偷看

**Files:**
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`window_body`：侧栏收起时根视图叠两层：A 区胶囊、左边缘 8pt 条；peek 时侧栏绝对定位浮出，内缩 8pt、圆角、阴影）
- Create: `crates/berth-shell/src/nsh/pill.rs`（`pub(super) fn pill(handle: u32, hover: Signal<Hover>) -> AnyElement`）

**Interfaces:**
- Consumes: `HoverMachine`（每个窗口一个，`Signal` 存在根视图），`lights`、`new_menu`、`sidebar_view`。
- Produces: 胶囊（红绿灯 + ◧ `ToggleSidebar` + ＋ 新建菜单）；Esc 在 peek 时 `HoverIn::Escape`；点了行 `HoverIn::Select`；⌘B 走现有 `ToggleSidebar` 并 `HoverIn::Toggle`。

- [ ] Step 1: 状态机已在 Task 2 测过；这里补 `pill_is_hidden_when_sidebar_shown` 纯函数测试：`fn pill_visible(sidebar_shown: bool, h: Hover) -> bool`（展开时永远 false；收起 & corner & !peek 才 true）。
- [ ] Step 2: FAIL。
- [ ] Step 3: 实现。计时器用 nsh 的定时（`post_ui` + `std::thread::sleep` 不可；用 nsh 的 `set_timeout`/`after` 接口，查 `nsh_core::time`）。
- [ ] Step 4: PASS；全量 `full.sh`。
- [ ] Step 5: 提交 `feat: 侧栏收起后左上角浮出胶囊，贴左边缘浮出侧栏`。

### Task 7: 内容区细标题行

**Files:**
- Modify: `crates/berth-shell/src/nsh/sidebar_view.rs`（`pane_header`）

**Interfaces:**
- Produces: 40pt；左：程序图标 + `PaneHeader.label`；右：左右分屏、上下分屏、右栏开关，`opacity(0.35)`，`group_hover` → 1.0；侧栏收起时左内边距 = 胶囊宽度（`PILL_WIDTH = 120.0`）；去掉原顶栏里别的按钮挤进「…」的逻辑之外不动（分支名、状态字保留在标题后面，次要色）。

- [ ] Step 1: 测试 `header_left_pad`：`fn header_left_pad(sidebar_shown: bool) -> f32`（true→16，false→`PILL_WIDTH`+8）。
- [ ] Step 2: FAIL。
- [ ] Step 3: 实现。
- [ ] Step 4: PASS。
- [ ] Step 5: 提交 `feat: 内容区顶部改成细标题行，右边图标悬停才清楚`。

### Task 8: 新默认值

**Files:**
- Modify: `crates/berth-theme/src/form.rs:353-390`（默认 `tabs_place = Sidebar`、`tab_bar_show = Multiple`、`row_style = Filled`）
- Modify: `crates/berth-theme/styles/*.toml`（内置风格里写死了 `tabs.place`/`row_style` 的，跟新默认；水墨等有意不同的保留并在账本记）
- Test: `crates/berth-theme` tests、`sidebar_view.rs` `tab_placement`

**Interfaces:**
- Produces: 单个标签时不显示标签条（侧栏行就是标签）；两个以上（文件、改动标签）在侧栏顶部竖排。

- [ ] Step 1: 测试 `default_layout_is_sidebar_rows`（`Form::default()` 三个值）；`tab_placement` 加：默认 form、1 个标签 → (false,false,false)；`tabs_place=Bar` 2 个 → (false,true,false)。
- [ ] Step 2: FAIL。
- [ ] Step 3: 实现；外观页的选项列表不用改（选项已有）。
- [ ] Step 4: PASS；`cargo test -q -p berth-theme`、golden 截图测试若因默认变化失败，`BERTH_UPDATE_GOLDEN` 之类的更新方式照仓库现有做法。
- [ ] Step 5: 提交 `feat: 新布局作为内置风格的默认`。

### Task 9: 收尾

- [ ] 全量 `full.sh`（fmt、clippy、测试）。
- [ ] opus 审阅整轮（Agent，model opus），修 Critical/Important，小问题进账本。
- [ ] 推送，手动触发 CI，绿了为止。
- [ ] 开一个隔离实例给用户看（临时 BERTH_RUN_DIR/DATA_DIR/CONFIG）。
