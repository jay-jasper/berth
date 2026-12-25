# 工作区与标签页、原生质感、界面收尾 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 工作区（worktree / 目录）→ 标签（终端 / 改动 / 文件）存在 daemon；Mac 质感的标签栏、侧栏、菜单栏、设置窗口与控件；收掉上一轮剩下的界面项。

**Architecture:** daemon 新增工作区与标签的状态（替换窗口布局），通过快照与 StateOp 下发；一个终端标签的布局就是现在的 `WindowLayout`，
app 里窗口的分屏（`splits.rs`）始终显示「当前标签」，切标签 = 用 `Splits::restore` 换成另一份，分屏一变就上报 `TabSetLayout`。
改动 / 文件标签在内容区换成 nsh 视图（改动复用审查窗口的视图，按窗口 handle 取页）。原生质感用 nsh 的窗口种类、材质、菜单与 nsh-base 组件。

**Tech Stack:** Rust 2024；prost 协议；nsh / nsh-base；wgpu。

**Spec:** `docs/superpowers/specs/2026-12-23-workspaces-tabs-design.md`

## Global Constraints

- 不兼容旧数据：去掉 `SaveLayout` / `OpenLayout` 命令与 `Snapshot.layouts`；daemon 读到旧的布局记录直接丢弃并写日志。协议号只新增、不复用：
  删掉的字段 / 命令号写进 `reserved`（prost 用注释记），`BERTH_UPDATE_SCHEMA=1 cargo test -p term-proto --test compat` 更新样例。
- 新增依赖只有 `zune-jpeg`（背景模糊读 JPEG）；高亮器自己写。
- 所有新文字走 `tr!`，en.toml / en-cli.toml 补齐；命令行参考重新生成（`BERTH_UPDATE_DOCS=1 cargo test -p berth-cli --test cli_reference`）。
- 文件标签：> 20 MB 不打开；含 NUL 或替换字符超过 1% 当二进制；行超过 2000 字截断显示。
- 在 pane 里运行的 `berth tab …` 只能动自己所在工作区的标签。
- 每步（spec §7 的六步）结束：`full.sh` 全量、三平台 CI、一次 opus 审查，修 Critical / Important；本机不开窗口（用户验收）。
- 提交：中文 conventional，`git -c user.name=lee -c user.email=lee@local.dev commit`，尾行 `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`。

## Review Focus

1. pane 进程退出、机器重启后：标签都在，退出的 pane 留在树里（不是被拿掉），恢复提示里「丢掉」才拿掉（Task 2 测试）。
2. 两个窗口看同一个工作区的不同标签、在其中一个里分屏：另一个窗口不跳、不丢 pane（Task 5 测试）。
3. 在子目录里开 pane：归到上级工作区，不新建 Folder 工作区（Task 1 测试）。
4. 文件标签打开 30 MB 文件 / 二进制文件 / 一行 1 MB 的 minified JS：不卡、按规则提示（Task 9 测试）。
5. agent 在 pane 里 `berth tab close` 别的工作区的标签：拒绝（Task 3 测试）。

---

## 第 1 步：模型与协议

### Task 1: 协议与 daemon 的工作区模型

**Files:**
- Modify: `crates/term-proto/src/msg.rs`（消息、命令、StateOp、Snapshot）、`crates/term-proto/tests/compat.rs` 样例
- Create: `crates/berthd/src/workspaces.rs`
- Modify: `crates/berthd/src/daemon.rs`、`crates/berthd/src/state.rs`、`crates/berthd/src/store.rs`、`crates/berthd/src/layouts.rs`（只留校验树的函数）

**Interfaces:**
- Produces（proto）：
  - `Workspace { id: String /*1*/, worktree: String /*2，空=目录工作区*/, path: String /*3*/, tabs: Vec<Tab> /*4*/, active: String /*5*/ }`
  - `Tab { id /*1*/, title /*2，空=自动*/, kind: oneof tab::Kind { Terminal(WindowLayout) /*3*/, Review(ReviewTab{pane}) /*4*/, File(FileTab{path, line}) /*5*/ } }`
  - `WindowView { workspace /*1*/, tab /*2*/ }`；`Snapshot.workspaces` = tag 9、`Snapshot.windows: Vec<WindowView>` = tag 10；删 `Snapshot.layouts`（tag 8 保留不用）
  - `StateOp::UpsertWorkspace(Workspace)` = 14、`RemoveWorkspace{id}` = 15、`Windows(SaveWindows)` = 16
  - 命令：`TabNew{workspace, kind: Tab 的 kind, after: String}` = 30、`TabClose{tab}` = 31、`TabSelect{workspace, tab}` = 32、`TabMove{tab, index}` = 33、
    `TabSetLayout{tab, layout: WindowLayout}` = 34、`TabRename{tab, title}` = 35、`SaveWindows{windows: Vec<WindowView>}` = 36；删 `SaveLayout`(24)、`OpenLayout`(29)
  - `NewPane` 加 `tab: String`（tag 取下一个空号）：给了且是终端标签 → 放进它（在 focused 右边分）；空 → 新开一个终端标签
- Produces（berthd `workspaces.rs`）：`pub struct Workspaces { list: Vec<Workspace>, next_tab: u64 }`；
  `fn workspace_for(&self, worktree: &str, cwd: &str, worktrees: &[WorktreeState], repo_root_of: impl Fn(&str) -> Option<String>) -> WorkspaceKey`；
  `fn add_pane(&mut self, pane: &str, ws: WorkspaceKey, tab: &str) -> Result<(String /*ws id*/, String /*tab id*/), String>`；
  `fn remove_pane(&mut self, pane: &str) -> Vec<String /*变了的 ws id*/>`；`fn set_layout(&mut self, tab, layout, alive: &dyn Fn(&str)->bool) -> Result<Vec<String /*被挤出、要新开标签的 pane*/>, String>`；
  `fn new_tab / close_tab / select / move_tab / rename`；`fn workspace_of_pane(&self, pane) -> Option<&Workspace>`。
- [x] **Step 1: 测试**（`workspaces.rs` 的 `mod tests`）：
  - `pane_goes_to_its_worktree_workspace`：worktree "w1" 的 pane → 工作区 `wt:w1`，新开一个终端标签，active 是它。
  - `subdirectory_joins_the_ancestor_folder_workspace`（Review Focus 3）：已有目录工作区 `/r`，cwd `/r/src/a` → 同一个；cwd `/other`、repo_root_of 给 `/other` 的仓库根 → 新建，路径是仓库根。
  - `tab_pane_split_right`：`add_pane(p2, ws, tab1)` → tab1 的树是 [p1 | p2]。
  - `closing_the_last_pane_closes_the_tab_but_keeps_the_workspace`。
  - `set_layout_rejects_foreign_or_duplicate_panes`；`set_layout_returns_dropped_live_panes`（挤出的活 pane 返回，调用方给它们开新标签）。
  - `tab_ids_are_never_reused`。
- [x] **Step 2: 确认失败**（编译失败）。
- [x] **Step 3: 实现** 协议、`Workspaces`、daemon 接线：NewPane 时定工作区并 `add_pane`；pane 被关掉 / 恢复时选丢掉才 `remove_pane`（进程退出不拿掉）；
  命令处理；变了就发 `UpsertWorkspace`；快照带 `workspaces`、`windows`；存储：`store` 加 `save_workspaces(&[u8])` / `load_workspaces`、`save_windows` / `load_windows`
  （整份 protobuf，像 `save_layouts`），旧的 layouts 表读到就清空。
- [x] **Step 4: 通过** `cargo test -p berthd workspaces` 与 `BERTH_UPDATE_SCHEMA=1 cargo test -p term-proto --test compat`。
- [x] **Step 5: 提交** `feat: daemon 的工作区与标签（替换窗口布局）`

### Task 2: daemon 的标签与 pane 生命周期（重启、恢复、范围）

**Files:** Modify `crates/berthd/src/daemon.rs`、`crates/berthd/src/recover.rs`；Test `crates/berth-cli/tests/tabs.rs`（新，起临时 daemon）

**Interfaces:** Consumes Task 1。Produces：daemon 重启后 `workspaces` 照旧（restorable 的 pane 留在树里）；`Restore` 里丢掉的 pane 从树里拿掉。
- [x] **Step 1: 测试**（`tests/tabs.rs`，用 `common::start_daemon`）：`tabs_survive_a_daemon_restart`；`exited_panes_stay_in_their_tab`（Review Focus 1：pane 跑 `true` 退出后，`berth tab ls --json` 里它的标签还在）；
  `discarding_a_restorable_pane_removes_it`（用现有恢复测试的做法造 restorable pane）。
- [x] **Step 2–4: 失败 → 实现 → 通过** `cargo test -p berth-cli --test tabs`（先 `cargo build -p berthd -p berth-pty`）。
- [x] **Step 5: 提交** `feat: 标签跨 daemon 重启，退出的 pane 留在标签里`

### Task 3: 命令行 `berth tab` / `berth workspace` 与客户端

**Files:** Modify `crates/berth-client/src/client.rs`（`tab_new/close/select/move/rename/set_layout`）、`crates/berth-cli/src/cli.rs`、`commands.rs`、新 `crates/berth-cli/src/tab.rs`；en-cli.toml；cli.md 重新生成

**Interfaces:** `berth tab ls [--workspace W] [--json]`、`berth tab new [--workspace W] [-- cmd…]`（经 NewPane，打印 `tab pane`）、`berth tab new --review <pane>`、
`berth tab open <文件>[:<行>]`、`berth tab select|close <tab>`、`berth tab rename <tab> <名字>`、`berth workspace ls [--json]`、`berth pane new --tab <tab>`。
`--workspace` 缺省：有 `BERTH_PANE_ID` → 那个 pane 的工作区；否则按 cwd（daemon 的 `workspace_for`，不新建，找不到报错）。
daemon 端：命令来自 pane 内（请求带 `from_pane`，像 worktree 命令那样）时，只许动 `from_pane` 所在工作区的标签。
- [x] **Step 1: 测试**（`tests/tabs.rs` 追加）：`tab_new_and_ls`；`tab_open_file_with_line`；`agents_cannot_touch_other_workspaces`（Review Focus 5：带 `BERTH_PANE_ID=p1` 关别的工作区的标签 → 非 0 退出、stderr 说明）。
- [x] **Step 2–4.**
- [x] **Step 5: 全量、提交、推送、CI、opus 审查第 1 步并修复。** 提交 `feat: berth tab / berth workspace`

## 第 2 步：标签栏与窗口

### Task 4: 模型里的工作区与标签、侧栏按工作区

**Files:** Modify `crates/berth-ui-model/src/model.rs`（`workspaces()`、`workspace(id)`、`workspace_of_pane(pane)`、处理 Upsert/RemoveWorkspace、`Windows`）、
`crates/berth-ui-model/src/wtree.rs`（「其他」下按目录工作区分组）、`crates/berth-app/src/sidebar.rs`

**Interfaces:** `AppModel::workspaces(&self) -> &[Workspace]`；`fn tab_of_pane(&self, pane: &str) -> Option<(&Workspace, &Tab)>`；
`SidebarEntry::Folder { id, path }`（新，取代「其他」下直接列 pane）；`WorktreeLine` 加 `pub workspace: String`。
- [x] **Step 1: 测试** `wtree.rs`：`folder_workspaces_group_their_panes`；`model.rs`：`upsert_workspace_replaces_it`、`tab_of_pane_finds_it`。
- [x] **Step 2–4.**
- [x] **Step 5: 提交** `feat: 模型与侧栏按工作区`

### Task 5: 窗口显示当前工作区的当前标签；切换

**Files:** Modify `crates/berth-app/src/app.rs`、`crates/berth-app/src/splits.rs`；Create `crates/berth-app/src/tabs.rs`

**Interfaces:**
- `tabs.rs`：`pub struct WindowTabs { by_window: HashMap<WindowId, (String /*ws*/, String /*tab*/)> }`；`fn show(&mut self, w, ws, tab)`；`fn current(&self, w) -> Option<(&str, &str)>`；
  `pub fn layout_of(tab: &Tab) -> Option<WindowLayout>`；`pub fn after_close(ws: &Workspace, closed: &str) -> Option<String>`（关掉当前标签后切到右边的，没有就左边的）。
- app：`fn show_tab(&self, w, ws, tab)`：终端标签 → `splits.restore(w, layout, known)` 后 `apply_layout`；改动 / 文件标签 → 内容区换视图（Task 7、9）。
  分屏变化（split、collapse、关栏、拖分隔条、swap）后 `send TabSetLayout(current tab, splits.save_one(w))`（`Splits::save_one(&self, w, pane_of) -> WindowLayout`，新）；
  「收起一栏」改成：这一栏的 pane 用 `TabNew{Terminal 只有它}` 挪成新标签。
  侧栏点 pane → `tab_of_pane` → `show_tab` 并 `splits.focus(那一栏)`；点 worktree / 目录 → 切到它的 `active` 标签。
  窗口列表变了 / 切标签 → `SaveWindows`；启动时按 `Snapshot.windows` 开回窗口（取代 `restore_layouts`）。
- [x] **Step 1: 测试**（`tabs.rs` 单元）：`after_close_prefers_the_right_neighbour`；`layout_of_terminal_tab`；app 侧 `splits.rs`：`save_one_round_trips_restore`；
  两窗口（Review Focus 2）：`WindowTabs` 两个窗口看同一工作区不同标签，`show` 其一不改另一个。
- [x] **Step 2–4.**
- [x] **Step 5: 提交** `feat: 窗口显示工作区的当前标签，切标签换分屏`

### Task 6: 标签栏视图与快捷键

**Files:** Modify `crates/berth-shell/src/nsh/sidebar_view.rs`（`pane_header` 换成 `tab_bar`）、`crates/berth-shell/src/nsh/mod.rs`（`set_tabs(w, TabBar)` 取代 `set_header`）、`crates/berth-app/src/app.rs`（快捷键）、`crates/berth-client/src/config.rs`（`KEY_ACTIONS` 加 new_tab、close_tab、next_tab、prev_tab、tab_1…tab_9、open_file）

**Interfaces:** `pub struct TabBar { pub tabs: Vec<TabChip>, pub active: String }`；`pub struct TabChip { pub id, pub title, pub icon: TabIcon /*Terminal{agent, ring} | Review | File*/, pub status: String }`；
`SidebarAction::TabSelect(String)`、`TabClose(String)`、`TabNew`、`TabMenu(String)`、`TabMove{tab, index}`。
标题自动：终端 = focused pane 的名字（`sidebar::label`）；改动 = 「改动 · <pane 名>」；文件 = 文件名（工作区外加「外部 ·」）。
快捷键：macOS `Cmd+T` new_tab、`Cmd+W` close_tab、`Cmd+Shift+]/[` next/prev、`Cmd+1…9`、`Cmd+O` open_file；
别的平台 `Ctrl+Shift+T`、`Ctrl+Shift+W`、`Ctrl+Shift+PageDown/PageUp`、`Alt+1…9`、`Ctrl+Shift+O`（与 COPY_OUTPUT 冲突时 COPY_OUTPUT 改 `Ctrl+Shift+Y`）。
原 `new_pane` 动作并入 `new_tab`（`[keys]` 里写 new_pane 照旧认，当 new_tab）。
- [x] **Step 1: 测试** `sidebar_view.rs`：`tab_titles_follow_kind`；`app.rs`：现有 `every_shortcut_registers` 覆盖新键；`keys_can_be_changed` 加 `new_tab`。
- [x] **Step 2–4.**
- [x] **Step 5: 全量、提交、推送、CI、opus 审查第 2 步并修复。** 提交 `feat: 标签栏与标签快捷键`

## 第 3 步：改动标签

### Task 7: 审查搬进标签

**Files:** Modify `crates/berth-shell/src/nsh/mod.rs`（`review_window` 拆成 `review_view(handle)`，`window_body` 在当前标签是改动时显示它；删 `open_review_window` 等）、`crates/berth-app/src/review.rs`、`crates/berth-app/src/app.rs`（`open_review` 改成「开 / 切到改动标签」）

**Interfaces:** 审查页仍按窗口 handle 存（`set_review(w, page)`），一个窗口同时只显示一个改动标签：切到改动标签时 `open_review(w, pane)` 重新拉取。
`fn review_tab(&self, w, pane)`：当前工作区已有这个 pane 的改动标签就切过去，否则 `TabNew{Review{pane}}`。审查里文件行的「打开」→ `TabNew{File{path, line}}`。
- [x] **Step 1: 测试** `review.rs`：`opening_review_reuses_the_tab`（同一 pane 第二次不新建）。
- [x] **Step 2–4.**
- [x] **Step 5: 全量、提交、推送、CI、opus 审查第 3 步并修复。** 提交 `feat: 改动标签（审查不再单独开窗口）`

## 第 4 步：文件标签

### Task 8: 高亮器

**Files:** Create `crates/berth-ui-model/src/highlight.rs`

**Interfaces:** `pub enum Token { Plain, Keyword, String, Comment, Number, Type, Heading, Code }`；`pub enum Lang { Rust, Ts, Py, Go, Sh, Toml, Json, Yaml, Md, C, Swift, Plain }`；
`pub fn lang_of(path: &str) -> Lang`；`pub struct State`（跨行：块注释、多行字符串）；`pub fn line(lang: Lang, state: &mut State, text: &str) -> Vec<(usize, usize, Token)>`（字节区间）。
- [x] **Step 1: 测试**：每种语言一条典型行的期望（`fn main() { let x = 1; // c }` → Keyword、Number、Comment）；`block_comment_spans_lines`（Rust `/*` 跨行）；`python_triple_quote_spans_lines`；
  `markdown_heading_and_fence`；`long_line_is_linear`（1 MB 一行 < 200 ms）。
- [x] **Step 2–4.**
- [x] **Step 5: 提交** `feat: 文件标签的高亮器`

### Task 9: 文件标签的读取、视图与入口

**Files:** Create `crates/berth-app/src/file_tab.rs`；Modify `crates/berth-shell/src/nsh/mod.rs`（`set_file(w, FileView)`、文件视图：虚拟列表、行号、跳到行、查找）、`crates/berth-app/src/app.rs`（入口：`Cmd+O` 选文件框、终端里点本机文件路径（Alt 点仍「在文件管理器里显示」）、审查里的「打开」、`berth tab open`）

**Interfaces:** `pub enum Loaded { Text { lines: Vec<String>, truncated: Vec<usize> }, TooLarge(u64), Binary, Missing, Error(String) }`；
`pub fn load(path: &Path) -> Loaded`（20 MB、NUL / 1% 替换字符、2000 字截断）；`pub struct FileView { pub path, pub lines: Vec<Vec<(String, u32 /*0xRRGGBB*/)>>, pub scroll_to: Option<u32>, pub note: Option<String> }`；
颜色：Keyword = ansi[5]、String = ansi[2]、Comment = ansi[8]、Number = ansi[3]、Type = ansi[6]、Heading = accent。
高亮在后台线程算，算好前先发不着色的；窗口得到焦点时比较修改时间重读，保留滚动位置。
- [x] **Step 1: 测试** `file_tab.rs`（Review Focus 4）：`large_file_is_refused`（造 21 MB 稀疏文件）；`binary_is_detected`；`long_lines_are_truncated`（一行 1 MB → 截到 2000 字，`truncated` 有它）；`missing_file_says_so`。
- [x] **Step 2–4.**
- [x] **Step 5: 全量、提交、推送、CI、opus 审查第 4 步并修复。** 提交 `feat: 只看的文件标签`

## 第 5 步：原生质感

### Task 10: 平台规范表与默认值

**Files:** Modify `crates/berth-theme/src/form.rs`（`preset_for(name, os) -> Option<Form>`：按 spec §5.9 的表给 ui_font、ui_font_size、density 行高、border）、`resolve.rs`（用 `preset_for`）、`crates/berth-theme/src/form.rs` 的 `Density::row_height` 改成 `row_height(self, os)`

**Interfaces:** `pub fn preset_for(name: &str, os: Os) -> Option<Form>`；`impl Density { pub fn row_height(self, os: Os) -> f32 }`（macOS 22/26/30、Windows 28/32/36、Linux 24/28/32）。默认造型改成 `flat`（所有主题；晚霞仍默认 floating、纸面 paper）。
- [x] **Step 1: 测试** `row_heights_follow_the_platform_table`；`user_values_beat_the_table`。
- [x] **Step 2–4. Step 5: 提交** `feat: 按平台的外观默认值`

### Task 11: 系统菜单栏

**Files:** Create `crates/berth-shell/src/nsh/menus.rs`；Modify `crates/berth-shell/src/nsh/mod.rs`（Windows / Linux 画 nsh-base `MenuBar`）、`crates/berth-app/src/app.rs`（`fn menu_items(&self) -> Vec<MenuSpec>` 与动作接到现有快捷键处理）

**Interfaces:** `pub struct MenuSpec { pub title: String, pub items: Vec<MenuEntry> }`；`pub enum MenuEntry { Item { label, action: ShortcutId, keystroke: Option<String> }, Role(MenuRole), Separator }`；
`berth_shell::nsh::set_menus(Vec<MenuSpec>)`；按下走 `shortcut_handler(id)`（与快捷键同一入口）。菜单项照 spec §5.9；keystroke 从当前快捷键表取（`[keys]` 改了跟着变）。
- [x] **Step 1: 测试** `menus.rs`：`every_menu_item_has_a_shortcut_action`；`keystrokes_follow_keys_table`（改 new_tab 后菜单显示新键）。
- [x] **Step 2–4. Step 5: 提交** `feat: 系统菜单栏`

### Task 12: 设置窗口（分页、即改即存、快捷键录制）

**Files:** Create `crates/berth-shell/src/nsh/prefs.rs`（`WindowKind::Dialog` 的窗口，顶部分页）、`crates/berth-app/src/prefs.rs`（通用 / 外观 / 快捷键 / Agent / 远端 五页的表单与保存）；Modify `crates/berth-app/src/settings_form.rs`、`appearance_page.rs`（并入，去掉保存 / 取消，改即改即存，加「恢复默认」）、`crates/berth-shell/src/form.rs`（`Item::Slider { key, min, max, step, value }`、`Item::Select { key, options, selected }`、`Item::KeyRecorder { action, current }`）

**Interfaces:** `berth_shell::nsh::open_prefs(page: PrefsPage)`、`set_prefs(PrefsState)`；`PrefsPage { General, Appearance, Keys, Agent, Remotes }`；
改动发 `SidebarAction::PrefChanged { page, values }`，app 用现有 `write_settings` 写（外观用 `Page::edits`，每次改一项写一次）；
快捷键页：`KeyRecorder` 按下组合键 → `PrefChanged`，冲突（`shortcuts(&keys)` 有 problem）当场写在那一行。`Cmd+,` 打开设置窗口（不再是弹层）。
- [x] **Step 1: 测试** `berth-app/src/prefs.rs`：`changing_a_value_writes_only_that_key`；`recording_a_conflicting_key_reports_it`；`reset_defaults_removes_the_keys`。
- [x] **Step 2–4. Step 5: 提交** `feat: 设置窗口（分页、即改即存、录快捷键）`

### Task 13: 系统风格的控件与确认框

**Files:** Modify `crates/berth-shell/src/nsh/mod.rs`（`form_popup` 的 Toggle / Choice / 新 Slider / Select 用 nsh-base `Switch`、`Slider`、`Select`、分段按钮画，外观照 spec：胶囊开关、细轨道滑块、带 ⌃⌄ 的下拉）、`crates/berth-app/src/ask.rs`（是 / 否确认：粘贴、剪贴板、链接、关闭 / 删除确认在 macOS 走 nsh 系统 alert sheet）

**Interfaces:** `fn confirm_sheet(w, title, message, buttons) `（macOS 用 nsh 的系统 alert，别的平台照旧对话框）；表单视图里控件的键盘与读屏由 nsh-base 给。
- [x] **Step 1: 测试** `ask.rs`：`yes_no_asks_use_the_sheet_and_forms_do_not`（`Ask::Paste/Clipboard/Link` → sheet；`Rename` → 表单）。
- [x] **Step 2–4. Step 5: 提交** `feat: 系统风格的开关、滑块、下拉与确认框`

### Task 14: 系统材质、真半透明、背景模糊、标签栏与侧栏按规范重画

**Files:** Modify `crates/berth-shell/src/nsh/chrome.rs`（`window_attributes` 加 `backdrop` / `transparent`）、`mod.rs`、`sidebar_view.rs`（侧栏、标签栏按规范：行高、分组标题、选中、0.5 pt 线、悬停 / 按下 / 焦点框）、
`crates/berth-host-macos/src/view.rs`（Metal 层非不透明，清屏色带透明度）、`crates/berth-theme/src/resolve.rs`（`supports_window_opacity`：macOS true，别的平台验证后再开）、
Create `crates/berth-app/src/backdrop_blur.rs`；Modify `crates/berth-app/Cargo.toml`（`zune-jpeg`）、`deny.toml` 不用动（许可证在白名单）

**Interfaces:** `pub fn blurred(path: &Path, blur: f32, cache: &Path) -> Result<PathBuf, String>`（PNG / JPEG 读入、长边缩到 ≤ 2048、三遍盒式模糊（半径 = blur）、写 PNG 到 `cache/backdrop/<哈希>.png`，已有就直接返回）；
后台线程做，做完 `set_appearance` 换成模糊后的路径。窗口：平铺 / 锐利 / 紧凑 → `backdrop = Sidebar`、侧栏底色 alpha 0.7；`window_opacity < 1` 且平台支持 → `transparent = true`、各面板底色乘透明度、终端清屏色乘透明度。
- [x] **Step 1: 测试** `backdrop_blur.rs`：`blur_is_cached_and_reused`（第二次不重算：文件修改时间不变）；`blur_spreads_a_dot`（中心一个白点模糊后周围非 0）；`jpeg_and_png_both_load`（自造小图）。
  `resolve.rs`：`opacity_supported_on_macos`。
- [x] **Step 2–4.** CI 冒烟三平台各开一次（冒烟配置改成 `form = "flat"`、`window_opacity = 0.9`，看能开出窗口）。
- [x] **Step 5: 全量、提交、推送、CI、opus 审查第 5 步并修复。** 提交 `feat: 系统材质、窗口半透明、背景模糊，标签栏与侧栏按平台规范`

## 第 6 步：界面收尾与文档

### Task 15: 光标闪烁、主题文件重读、侧栏信息、读屏、小问题

**Files:** Modify `crates/berth-app/src/app.rs`（530 ms 闪烁定时器，只在有要闪的画布时开）、`crates/berth-render/src/batch.rs`（`Decor.cursor_visible: bool`）、`crates/berth-app/src/settings.rs`（`changed()` 加 themes 目录签名）、
`crates/berth-app/src/sidebar.rs`、`sidebar_view.rs`（网页地址行、标签状态「休眠」「已退出 N」、读屏标签、悬停按钮不悬停时 `pointer_events(None)`）、`truncate_for_width`（不拆组合字符与 ZWJ）、`cursor_shape`（闪烁时也照外观样式）；外观页加回「光标闪烁」

**Interfaces:** `fn blink_due(&self) -> Option<Duration>`；`Settings::themes_signature(&self) -> Vec<(String, u64, SystemTime)>`。
- [x] **Step 1: 测试**：`settings.rs`：`editing_a_theme_file_triggers_reload`；`sidebar_view.rs`：`truncate_keeps_zwj_sequences`（👨‍👩‍👧 不被拆）；`app.rs`：`cursor_style_applies_with_blink`；`sidebar.rs`：`browser_line_shows_the_address`、`asleep_and_exited_status`。
- [x] **Step 2–4. Step 5: 提交** `feat: 光标闪烁、主题文件重读与侧栏的几处补全`

### Task 16: 文档与收尾

**Files:** `docs/user/{zh,en}/README.md`（「工作区与标签页」「文件标签」「设置窗口」三节；快捷键表更新）、`README.md`、`docs/06-shell-nsh.md`（材质 / 半透明在各平台的结论）、spec 状态改为已实现并记实现时的改动
- [x] **Step 1: 写文档**，命令行参考重新生成。
- [x] **Step 2: 全量、提交、推送、CI、opus 审查第 6 步与整体，修复。** 提交 `docs: 工作区与标签页、设置窗口`
