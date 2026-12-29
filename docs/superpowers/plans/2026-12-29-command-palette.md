# 全能命令面板 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** ⌘⇧P 打开一个搜索框，能搜到操作、pane、工作区、风格、主题和快捷命令；模糊匹配、分组、键盘选择、记住最近用过的。

**Architecture:**
- **界面层（berth-shell）**：
  - 纯函数 `palette::fuzzy` 和 `palette::arrange`，负责匹配、排序、分组；
  - 一个视图，挂在第 1 段的 `dialog::frame` 里；
  - 状态驱动：应用层 `set_palette(w, Some(data))` 就显示，`None` 就收起。
- **应用层（berth-app）**：
  - 打开时一次算好所有条目，交给界面层；
  - 执行时按条目 id 分派；
  - 快捷命令仍由 `Palette`（`Ask::Commands`）管。它在列表页时显示新面板，到了填参数 / 批准页时照旧显示表单。

**Tech Stack:** Rust、nsh 76eabc8。

**Spec:** `docs/superpowers/specs/2026-12-29-command-palette-design.md`

## Global Constraints

- nsh 76eabc8：只有 transform、透明度、颜色能做动画；`motion_on()` 为假时不做位移。
- 每条新文案都要有英文：`cargo test -q -p berth-i18n --test complete` 要过。
- pane 名字、目录只在本机显示，不写日志。
- 每次提交前跑 `git diff --cached | grep "^+" | grep -nE "/Users/[a-z]|li563"`，必须没有输出。
- 不用 osascript 操作用户的键盘或窗口焦点；真窗口里的交互请用户亲手做（memory: no-focus-stealing）。
- 区块低对比、无缝（memory: ui-seamless-low-contrast）。
- 全量检查：`bash /private/tmp/claude-502/s/082725191294/scratchpad/full.sh`。

## Review Focus

1. 快捷命令还没从 daemon 取回来时就打字：先显示其他三类，取回后补进来，选中的那条不跳（Task 4 测 `commands_arrive_without_moving_selection`）。
2. 进了快捷命令的填参数页再点「返回」：回到面板，刚才的查询还在（Task 4 测 `back_returns_to_palette`）。
3. 「最近」里的条目对应的 pane 已经关了，或者风格被删了：跳过，不报错（Task 3 测 `recent_skips_missing`）。
4. 输入 CJK 字符、或者用输入法拼字时：匹配照常工作，拼字期间上下键和回车仍交给输入法（Task 1 测 `fuzzy_matches_cjk`；拼字由 nsh 保证，真窗口验收时看）。
5. 面板开着时，按 ⌘1–9 执行条目，不切标签（Task 2 测 `cmd_digit_picks_visible_row`）。

---

### Task 1: 匹配与排列（纯函数）

**Files:**
- Create: `crates/berth-shell/src/nsh/palette.rs`

**Interfaces:**
- Produces:
  - `pub enum PaletteGroup { Recent, Action, Jump, Look, Command }`
  - `pub struct PaletteItem { pub id: String, pub group: PaletteGroup, pub title: String, pub subtitle: String, pub key: String, pub icon: Icon }`（Clone、PartialEq、Debug）
  - `pub(super) fn fuzzy(query: &str, text: &str) -> Option<(i32, Vec<usize>)>`：
    - 按字符（`char`）匹配，不分大小写，query 的字符按顺序都要在 text 里找到；
    - 返回的位置是 `char` 下标；
    - 分数：开头命中 +8、词首命中（前一个字符是空格、`-`、`_`、`/`、`·`、`：`）+6、连续命中 +5、每个命中 +1、每跳过一个字符 −1；
    - 空 query 返回 `Some((0, vec![]))`。
  - `pub(super) struct Row { pub item: PaletteItem, pub hits: Vec<usize>, pub group: PaletteGroup }`
  - `pub(super) fn arrange(items: &[PaletteItem], recent: &[String], query: &str) -> Vec<Row>`：
    - 空 query：先「最近」（按 `recent` 的顺序取存在的条目，最多 8 条），再按 Action、Jump、Look、Command 各最多 6 条，「最近」里出现过的不再出现；
    - 有 query：每组内按分数从高到低，分数相同时最近用过的在前，再按原顺序；每组不限条数；组的顺序照旧；没有「最近」组；
    - 匹配看 title，title 没中时看 subtitle（命中 subtitle 时分数减 3，hits 为空）。

- [ ] **Step 1: 写失败的测试**（palette.rs 的 tests）

```rust
fn it(id: &str, g: PaletteGroup, title: &str) -> PaletteItem {
    PaletteItem { id: id.into(), group: g, title: title.into(), subtitle: String::new(), key: String::new(), icon: Icon::Plus }
}

#[test]
fn fuzzy_prefers_word_starts() {
    let a = fuzzy("sr", "Split Right").unwrap();
    let b = fuzzy("sr", "Search results").unwrap();
    assert_eq!(a.1, vec![0, 6]);
    assert!(a.0 > b.0 || b.1 != vec![0, 7]);
    assert!(fuzzy("xyz", "Split Right").is_none());
}

#[test]
fn fuzzy_matches_cjk() {
    assert_eq!(fuzzy("分屏", "分屏到右边").unwrap().1, vec![0, 1]);
    assert_eq!(fuzzy("右", "分屏到右边").unwrap().1, vec![3]);
}

#[test]
fn empty_query_groups_and_caps() {
    let mut items: Vec<_> = (0..10).map(|i| it(&format!("action:{i}"), PaletteGroup::Action, &format!("A{i}"))).collect();
    items.push(it("pane:p", PaletteGroup::Jump, "api"));
    let rows = arrange(&items, &["pane:p".into(), "gone".into()], "");
    assert_eq!(rows[0].group, PaletteGroup::Recent);
    assert_eq!(rows[0].item.id, "pane:p");
    assert_eq!(rows.iter().filter(|r| r.group == PaletteGroup::Action).count(), 6);
    assert_eq!(rows.iter().filter(|r| r.item.id == "pane:p").count(), 1);
}

#[test]
fn query_ranks_inside_groups() {
    let items = vec![it("a", PaletteGroup::Action, "Search results"), it("b", PaletteGroup::Action, "Split Right")];
    let rows = arrange(&items, &[], "sr");
    assert_eq!(rows[0].item.id, "b");
}
```

- [ ] **Step 2:** 在 `nsh/mod.rs` 加上 `mod palette;`，跑 `cargo test -q -p berth-shell --lib palette`。Expected：编译失败（找不到 `fuzzy`）。
- [ ] **Step 3:** 按 Interfaces 实现。
- [ ] **Step 4:** `cargo test -q -p berth-shell --lib palette`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 命令面板的模糊匹配与分组排列`。

### Task 2: 面板视图与接口

**Files:**
- Modify: `crates/berth-shell/src/nsh/palette.rs`（视图）
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`set_palette`、View 字段、在主窗口和其他窗口的 content 里挂 dynamic、`SidebarAction` 新变体）

**Interfaces:**
- Consumes：Task 1，以及第 1 段的 `dialog::{frame, staged, card}`。
- Produces：
  - `pub struct PaletteData { pub session: u64, pub items: Vec<PaletteItem>, pub recent: Vec<String>, pub loading: bool }`（PartialEq）
  - `pub fn set_palette(w: WindowHandle, d: Option<PaletteData>)`（照 `set_landing` 的写法：静态表、去重、`wake_engine`）
  - `SidebarAction::PaletteRun(String)`（条目 id）、`SidebarAction::PaletteClose`
  - `pub(super) fn visible_index(rows: &[Row], digit: usize) -> Option<usize>`：⌘1–9 对应第几行（屏幕上的顺序，从 1 数）
- 视图（`palette::view(handle, data, stage)`）：
  - 卡片宽 520，`p(6)`；
  - 搜索框：高 40、字号 14、左边放大镜、`auto_focus`，默认值取 `PALETTE_QUERY` 线程本地表里这个窗口同一 session 的那份；
  - 一条 1px、`tok_alpha("fg.primary", 0.06)` 的分隔线；
  - 可以滚的列表，最高 360：组名 10.5pt `fg.tertiary`，行高 28，图标 16，title（命中的字用 accent 色、半粗），subtitle `fg.tertiary` 11.5，右边键帽（复用落地页的 `keycap`，抽到 palette 或 landing 里 `pub(super)`）；
  - 选中底：绝对定位，`row_fill(look().form.row_style, true, 28.0)` 的颜色和圆角，`translate_y` 到选中行，`transition_transform` 150ms；
  - 底部一行 10.5pt 提示：「↑↓ 选择　↩ 执行　esc 关闭」；
  - `loading` 时最后一组下面一行淡字「正在取快捷命令…」；
  - 没有结果时显示「没有找到」。
- 键盘（搜索框上的 `on_key_down`，macOS 再加 `on_key_press`）：
  - ↑↓ 移动选中项，不循环；回车发 `PaletteRun(选中行的 id)`；Esc 发 `PaletteClose`；
  - ⌘1–9 用 `visible_index` 选中并执行。另外加 `on_key_with("cmd-1".."cmd-9", OverFocused::Always)`，在面板开着时先于快捷键表拿到。实现时确认先后：拿不到就去掉 ⌘1–9，记进裁定。
- 鼠标：悬停移动选中项，单击执行。
- 每打一个字更新 `PALETTE_QUERY`，选中项回到第一行。

- [ ] **Step 1: 写失败的测试**

```rust
#[test]
fn cmd_digit_picks_visible_row() {
    let items = vec![it("a", PaletteGroup::Action, "A"), it("b", PaletteGroup::Action, "B")];
    let rows = arrange(&items, &[], "");
    assert_eq!(visible_index(&rows, 2), Some(1));
    assert_eq!(visible_index(&rows, 3), None);
    assert_eq!(visible_index(&rows, 0), None);
}
```

- [ ] **Step 2:** `cargo test -q -p berth-shell --lib cmd_digit`。Expected：FAIL（找不到 `visible_index`）。
- [ ] **Step 3:** 实现视图和接口；`en.toml` 补「没有找到」「正在取快捷命令…」「↑↓ 选择」「↩ 执行」「esc 关闭」。
- [ ] **Step 4:** `cargo test -q -p berth-shell --lib && cargo build -q -p berth-app && cargo test -q -p berth-i18n --test complete`。Expected：全过（应用层还没用新接口，i18n 测试如果因为「未使用」失败，就和 Task 4 一起提交）。
- [ ] **Step 5:** 提交 `feat: 命令面板视图（搜索框、分组列表、滑动选中、键盘）`。

### Task 3: 条目、id 与「最近用过」

**Files:**
- Create: `crates/berth-app/src/palette_items.rs`（在 lib.rs 里声明）
- Modify: `crates/berth-app/src/ui_state.rs`（`pub palette_recent: Vec<String>`，带 serde default）

**Interfaces:**
- Produces：
  - `pub enum Target { Action(&'static str), Pane(String), Workspace(String), Style(String), Theme(String), Command(usize) }`
  - `pub fn parse(id: &str) -> Option<Target>`：解析 `action:<名>`、`pane:<id>`、`ws:<id>`、`style:<名>`、`theme:<名>`、`cmd:<下标>`；`<名>` 必须在 `NAMED` 里（由调用方传入名字表）。
  - `pub fn action_title(name: &str) -> &'static str`：菜单上的名字（`tr!`）。`remote`、`hand_off`、`bookmark` 新写：「连接远端机器…」「交给另一个 agent…」「加书签」，同时补英文。
  - `pub const EXCLUDED: [&str; 12]`：`commands`、`copy`、`paste`、`tab_1`…`tab_9`。
  - `pub fn push_recent(list: &mut Vec<String>, id: &str)`：放到最前、去重，最多 20 条。
  - `pub fn items(actions: &[(&'static str, String)], panes: &[(String, String, String)], workspaces: &[(String, String)], styles: &[String], themes: &[String], commands: Option<&[(String, String)]>) -> Vec<PaletteItem>`
    - `actions` 是（名字, 键帽），`panes` 是（id, 标题, 目录），`workspaces` 是（id, 显示路径），`commands` 是（名字, 来源说明）；
    - 风格条目的 title 是「切换风格：{名}」，主题条目是「切换主题：{名}」，group 为 Look。

- [ ] **Step 1: 写失败的测试**

```rust
#[test]
fn ids_round_trip() {
    assert_eq!(parse("action:split_right"), Some(Target::Action("split_right")));
    assert_eq!(parse("pane:p1"), Some(Target::Pane("p1".into())));
    assert_eq!(parse("cmd:3"), Some(Target::Command(3)));
    assert_eq!(parse("action:nope"), None);
    assert_eq!(parse("junk"), None);
}

#[test]
fn recent_is_deduped_and_capped() {
    let mut r = Vec::new();
    for i in 0..25 { push_recent(&mut r, &format!("pane:{i}")); }
    push_recent(&mut r, "pane:10");
    assert_eq!(r.len(), 20);
    assert_eq!(r[0], "pane:10");
    assert_eq!(r.iter().filter(|x| *x == "pane:10").count(), 1);
}

#[test]
fn recent_skips_missing() {
    let items = items(&[("split_right", "⌘D".into())], &[], &[], &[], &[], None);
    assert!(items.iter().all(|i| i.id != "pane:gone"));
    assert!(items.iter().any(|i| i.id == "action:split_right" && i.key == "⌘D"));
}

#[test]
fn excluded_actions_are_not_listed() {
    let items = items(&[("copy", String::new()), ("commands", String::new())], &[], &[], &[], &[], None);
    assert!(items.is_empty());
}
```

- [ ] **Step 2:** `cargo test -q -p berth-app palette_items`。Expected：FAIL（模块不存在）。
- [ ] **Step 3:** 实现。`parse` 用的名字表来自 `app.rs` 的 `NAMED`：把 `NAMED` 改成 `pub(crate)`，在 palette_items 里引用它。
- [ ] **Step 4:** `cargo test -q -p berth-app palette_items && cargo test -q -p berth-app ui_state`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 命令面板的条目、id 与最近用过`。

### Task 4: 接线（打开、显示、执行、快捷命令、返回）

**Files:**
- Modify: `crates/berth-app/src/palette.rs`
  - `pub fn picking(&self) -> bool`：在列表页（还没选命令、没在等应答、没在批准）为真；
  - `pub fn commands(&self) -> Option<Vec<(String, String)>>`：`None` 表示还在取；
  - `pub fn pick(&mut self, n: usize) -> Option<Step>`：等于提交 `command.pick.<n>`。
- Modify: `crates/berth-app/src/app.rs`：
  - `update_sidebar`：
    - 当前栏的 ask 是 `Ask::Commands(p)` 而且 `p.picking()` 时，调用 `set_palette(Some(PaletteData { session: p.id, items, recent, loading: p.commands().is_none() }))`，这个窗口不发表单（`set_form(None)`）；
    - 其余情况调用 `set_palette(None)`，表单照旧。
  - 新方法 `fn palette_items(&self, model, win) -> Vec<PaletteItem>`：
    - actions：`NAMED` 去掉 `EXCLUDED`，键帽用 `landing::key_label(table.chord_of(id), mac)`；
    - panes：用 `sidebar::label`；
    - workspaces：`model.workspaces()`，显示路径用 `sidebar::short_dir`；
    - styles：`list_styles(themes_dir)`；themes：`list_themes(themes_dir)`；
    - commands：`p.commands()`。
  - `SidebarAction::PaletteRun(id)`：用 `parse` 解析，然后：
    - Action：先 `answer(w, false)` 关掉面板，再 `run_shortcut(a, id, w)`；
    - Pane：`select_pane(win, pane)`；
    - Workspace：`show_tab(win, ws, 它的 active_tab)`；
    - Style / Theme：用 `write_settings` 写 `appearance.style` / `appearance.theme`，然后 `reload` 设置。这条路径和外观页一样，可以在外观页里撤销；
    - Command(n)：`p.pick(n)`，结果照现在 `Form` 分支里处理 `Step` 的方式处理。
    - 除 Command 外都要关掉面板，并 `push_recent` 后存 `ui_state`。Command 在它真正跑起来（`Next::Started`）时再记。
  - `SidebarAction::PaletteClose`：`answer(w, false)`，焦点还给终端。
  - 「返回」：`Palette` 的 BACK 会回到 `picking()`，`update_sidebar` 自然改显示面板；`PALETTE_QUERY` 按 session 保留，所以查询还在。

- [ ] **Step 1: 写失败的测试**（palette.rs）

```rust
#[test]
fn back_returns_to_palette() {
    let mut p = Palette::new(1, "p".into());
    p.reply(Ok(CommandsReply { commands: vec![saved("deploy", &["env"])], ..Default::default() }));
    assert!(p.picking());
    assert_eq!(p.pick(0), Some(Step::Redraw));
    assert!(!p.picking());
    p.submit(&Submit { action: BACK.into(), values: Default::default() });
    assert!(p.picking());
}

#[test]
fn commands_arrive_without_moving_selection() {
    let mut p = Palette::new(1, "p".into());
    assert!(p.picking() && p.commands().is_none());
    p.reply(Ok(CommandsReply { commands: vec![saved("a", &[])], ..Default::default() }));
    assert_eq!(p.commands().map(|c| c.len()), Some(1));
}
```

`saved(name, args)` 是 palette.rs 测试里现成的构造器。没有的话就在测试里补一个，按现有测试构造 `SavedCommand` 的写法。选中项不跳由界面层保证：选中项按 id 记，不按下标记，在 Task 2 的实现里保证。

- [ ] **Step 2:** `cargo test -q -p berth-app back_returns commands_arrive`。Expected：FAIL（找不到 `picking`）。
- [ ] **Step 3:** 实现接线。界面层的选中项按 id 记（第一次打开时选第一行）：条目补进来时，选中的 id 还在，就跟着那条走。
- [ ] **Step 4:** `cargo test -q -p berth-app && cargo test -q -p berth-shell --lib && cargo test -q -p berth-i18n --test complete && cargo clippy -q -p berth-app -p berth-shell --all-targets -- -D warnings`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 全能命令面板接上操作、跳转、外观、快捷命令`。

### Task 5: 验收

- [ ] **Step 1:** 跑 `full.sh`。Expected：`full-done`，没有失败。
- [ ] **Step 2:** 推到 main，手动触发 CI `gh workflow run ci --ref main -R jay-jasper/berth`，要全绿。
- [ ] **Step 3:** 请用户亲手在测试窗口里按 ⌘⇧P、打几个字、上下键、回车、⌘2、Esc，各试一次，再进一个带参数的快捷命令点「返回」。重启测试窗口要先征得用户同意。
- [ ] **Step 4:** 截图，和 `mock5` 命令面板那一栏对比；差别修掉。
- [ ] **Step 5:** 派 opus 审查整个分支；严重和重要的修掉，次要的记进台账。
