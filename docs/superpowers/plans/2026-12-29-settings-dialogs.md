# 设置窗口、欢迎页与弹窗重做 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 按 AgentTerm 的样子重做设置窗口（卡片、左标签右控件、自己画的开关、分段、平铺方块）、欢迎页（不弹窗、铺在内容区）和弹窗的排版。

**Architecture:**
- 表单加三种结构化条目：`Section`、`Row`、`Heading`。设置页改发这三种，`form_popup` 的设置分支按卡片和行画。
- 新控件放在 `nsh/controls.rs`，设置窗口和弹窗共用。
- 欢迎页的表单 id 带 `page-` 前缀，渲染时铺在内容区，不放进弹窗框。
- 不给 `Form` 加字段：47 处构造不用改。

**Tech Stack:** Rust、nsh 76eabc8。

**Spec:** `docs/superpowers/specs/2026-12-29-settings-dialogs-design.md`

## Global Constraints

- 尺寸都从 `metrics()`、`look()` 取，16 套风格都要能用。
- 区块低对比、无缝：卡片是 `fg.primary` 叠 1.6% 的底，加 0.5pt `stroke.subtle` 细线。
- 每条新文案都要有英文；自己画的控件要能聚焦、带读屏标签。
- 不用 osascript 抢焦点；真窗口里的交互请用户亲手做。
- 每次提交前跑隐私检查；全量检查用 `full.sh`。

## Review Focus

1. 搜索设置时，结果页照样按卡片和行显示，每项能改、能存（Task 2 测 `search_results_use_rows`）。
2. 下拉选项超过 6 个时仍用下拉；不超过 6 个时用平铺方块（Task 2 测 `tiles_threshold`）。
3. 欢迎页点「开始」之后，下次启动不再出现，选的语言生效（Task 4 测 `welcome_is_a_page`，外加现有的欢迎测试）。
4. 弹窗里输入框的标签放在框上方以后，读屏标签不丢（Task 3）。
5. 键盘：Tab 能走到每个新控件（`focusable(true)`）。

---

### Task 1: 结构化条目，设置页改发它们

**Files:**
- Modify: `crates/berth-shell/src/form.rs`
  - 新增 `Item::Section(String)`；
  - 新增 `Item::Row { label: String, help: String, tag: String, control: Box<Item> }`；
  - 新增 `Item::Heading { title: String, summary: String }`。
- Modify: `crates/berth-app/src/settings_pages.rs`
  - `items_of` 返回一个 `Row`，control 是原来的控件；Choice / Select 前面原来那行 `Text` 不要了，标签就是 Row 的 label；
  - `form()`：开头发 `Heading { title: 页名, summary: "{n} 项 · {m} 组" }`（搜索时 title 是「搜索结果」），每节发 `Section(title)`。
- Modify: `crates/berth-shell/src/nsh/mod.rs`：`form_popup` 里所有 `match item` 都补上新变体。这一步先画成最简单的样子：Section 当灰字标题，Row 画成标签加控件，Heading 画成标题；Task 2 再画好。

- [ ] **Step 1: 写失败的测试**（settings_pages.rs）

```rust
#[test]
fn settings_items_are_rows() {
    let f = form("general", &Config::default(), None, None, "");
    assert!(matches!(f.items.first(), Some(Item::Heading { .. })));
    assert!(f.items.iter().any(|i| matches!(i, Item::Section(_))));
    let rows = f.items.iter().filter(|i| matches!(i, Item::Row { .. })).count();
    let fields: usize = sections("general", &Config::default()).iter().map(|s| s.fields.len()).sum();
    assert_eq!(rows, fields);
    assert!(f.items.iter().all(|i| !matches!(i, Item::Toggle { .. } | Item::Choice { .. } | Item::Input { .. })));
}
```

- [ ] **Step 2:** `cargo test -q -p berth-app settings_items_are_rows`。Expected：编译失败（找不到 `Item::Heading`）。
- [ ] **Step 3:** 实现。设置的保存、搜索靠的是控件的 key，Row 里的控件 key 不变，所以保存照常。
- [ ] **Step 4:** `cargo test -q -p berth-app && cargo test -q -p berth-shell --lib`。Expected：全过。现有测试里按 `Item::Toggle` 等找控件的，改成先拆开 Row 再找。
- [ ] **Step 5:** 提交 `feat: 表单加节、设置行、页头三种条目，设置页改用它们`。

### Task 2: 设置窗口的新画法

**Files:**
- Create: `crates/berth-shell/src/nsh/controls.rs`
  - `pub(super) fn switch(on: bool, label: &str, on_flip: impl Fn(bool) + 'static) -> AnyElement`：36×20，开的时候 accent 底，圆钮 16，150ms ease-out；
  - `pub(super) fn segmented(options: &[(String, String)], selected: &str, on_pick: impl Fn(String) + 'static) -> AnyElement`：外框 2pt 内边距，`hover` 底，0.5pt 细线，胶囊；每段高 22、左右 12，选中的段是 `accent.soft` 底、`accent` 字、半粗；
  - `pub(super) fn tiles(options: &[(String, String)], selected: &str, on_pick: impl Fn(String) + 'static) -> AnyElement`：每块宽 96–180，换行排，间距 4，圆角 `metrics().button_radius.min(10)`，选中的是 `accent.soft` 底加 1.5pt `accent` 边；
  - `pub(super) fn use_tiles(options: &[(String, String)]) -> bool`：选项不超过 6 个就用平铺方块。
- Modify: `crates/berth-shell/src/nsh/mod.rs`
  - `form_popup` 的设置分支：
    - Heading：一行，页名（24、半粗）在左，原来底部的按钮挪到右边、改成次要胶囊；下面 11pt 灰字概要；
    - Section：收起上一张卡片，写组名（15、半粗，上面留 18），开一张新卡（`tok_alpha("fg.primary", 0.016)` 底、0.5pt `stroke.subtle`、圆角 `metrics().card_radius.max(14)`）；
    - Row：内边距 11 / 18，标签（13 半粗）在左、控件在右；help 在下一行（11.5 `fg.secondary`，最宽 430）；同一张卡里的第二行起，上面加一条左缩进 18 的细线。
    - Row 里的控件：Toggle 用 `switch`；Choice 在选项不超过 4 个、文字总长不超过 24 时用 `segmented`，否则用 `tiles`；Select 在 `use_tiles` 时用 `tiles`，否则照旧下拉；Input 用高 26、最宽 260 的胶囊框。
  - `prefs_nav`：宽 230，左右内边距 8，搜索框是胶囊；行高 28，当前页是 `accent.soft` 底、`accent` 字；导航和页面之间一条 1pt `stroke.subtle`，两边底色相同。
  - 页面：内边距 35，最大宽 760。
  - 分组跳转一排：nsh 能做滚动定位（`element_ref` 的 `scroll_into_view` 之类）就做；不能就不做，记进裁定。

- [ ] **Step 1: 写失败的测试**（controls.rs）

```rust
#[test]
fn tiles_threshold() {
    let opts = |n: usize| (0..n).map(|i| (i.to_string(), format!("o{i}"))).collect::<Vec<_>>();
    assert!(use_tiles(&opts(6)));
    assert!(!use_tiles(&opts(7)));
}
```

settings_pages.rs 加 `search_results_use_rows`：用一个必定命中的词搜索（比如「语言」），断言结果里有 `Item::Row`、第一项是 `Heading`。

- [ ] **Step 2:** `cargo test -q -p berth-shell --lib tiles_threshold`。Expected：FAIL。
- [ ] **Step 3:** 实现。
- [ ] **Step 4:** `cargo test -q -p berth-shell --lib && cargo test -q -p berth-app && cargo build -q -p berth-app && cargo clippy -q -p berth-shell -p berth-app --all-targets -- -D warnings`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 设置窗口照 AgentTerm 重画（卡片、左标签右控件、开关、分段、平铺方块）`。

### Task 3: 弹窗排版

**Files:**
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`form_popup` 的居中卡片分支）、`dialog.rs`
  - 标题 15 半粗；
  - `Item::Input` 在弹窗里：label 放到框上方（10.5、`fg.secondary`，间距 3），框用高 `metrics().input_height` 的胶囊；
  - 卡片宽度：表单有多行输入框的 520；有 3 个以上输入框的 480；其余 420。新增 `dialog::width_for(items: &[Item]) -> f32`。

- [ ] **Step 1: 写失败的测试**（dialog.rs）

```rust
#[test]
fn dialog_width_follows_content() {
    use crate::form::Item;
    let input = |k: &str| Item::Input { key: k.into(), label: k.into(), initial: String::new() };
    assert_eq!(width_for(&[Item::Text("x".into())]), 420.0);
    assert_eq!(width_for(&[input("a"), input("b"), input("c")]), 480.0);
}
```

Item::Input 的字段以 form.rs 里的定义为准。Area 的情况再加一条断言，期望 520。

- [ ] **Step 2:** `cargo test -q -p berth-shell --lib dialog_width`。Expected：FAIL。
- [ ] **Step 3:** 实现。
- [ ] **Step 4:** `cargo test -q -p berth-shell --lib && cargo build -q -p berth-app`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 弹窗排版照 AgentTerm（标题、字段标签在上、宽度按内容）`。

### Task 4: 欢迎页

**Files:**
- Modify: `crates/berth-app/src/welcome.rs`
  - 表单 id 改成 `page-welcome`；
  - items：Heading（「欢迎使用 Berth」、副标题「泊于此，行于远。终端，也是 agent 的工作台。」）、三个操作按钮的动作、`Section(开始之前)`、语言 Row、技能 Row、`Section(常用快捷键)`、快捷键的 Text 行。
  - 新增按钮动作：`welcome.new`、`welcome.repo`、`welcome.palette`，app 里接到 `SidebarAction::New` / `AddRepo` / 打开命令面板，处理时照「开始」一样先写欢迎标记再做事。
- Modify: `crates/berth-shell/src/nsh/mod.rs`：表单 id 以 `page-` 开头时，不进 `dialog::frame`，铺在内容区的覆盖层里（左边让开侧栏宽度，和落地页一样）：
  - 页头：64pt 的 `Icon::Berth`（白色，画在 accent→accent2 渐变的圆角方块上），标题 24，副标题；
  - 前三个按钮画成 200 宽的操作块，第一个用主色，其余按钮（开始、打开设置）照旧放在底部右边；
  - 每个 Section 画成一张卡片，卡片之间横排，窄的时候换行。
- Modify: `crates/berth-i18n/en.toml`

- [ ] **Step 1: 写失败的测试**（welcome.rs）

```rust
#[test]
fn welcome_is_a_page() {
    let f = form("system");
    assert!(f.id.starts_with("page-"));
    assert!(matches!(f.items.first(), Some(Item::Heading { .. })));
    assert!(f.buttons.iter().any(|b| b.action == "welcome.new"));
}
```

`form` 的签名照 welcome.rs 现有的写。

- [ ] **Step 2:** `cargo test -q -p berth-app welcome_is_a_page`。Expected：FAIL。
- [ ] **Step 3:** 实现。
- [ ] **Step 4:** `cargo test -q -p berth-app && cargo test -q -p berth-shell --lib && cargo test -q -p berth-i18n --test complete`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 欢迎页铺在内容区（不再弹窗）`。

### Task 5: 验收

- [ ] **Step 1:** 跑 `full.sh`，推到 main，触发 CI，要全绿。
- [ ] **Step 2:** 派 opus 审查整个分支；严重和重要的修掉，次要的记进台账。
- [ ] **Step 3:** 编译后重启测试实例：用户已经说过「重启应用」，这一轮可以重启。删掉测试数据目录里的 `welcomed` 标记，截欢迎页。设置窗口请用户亲手打开（⌘,），我截图。
- [ ] **Step 4:** 对照 mock6 一、二部分，差别修掉，再推一次。
