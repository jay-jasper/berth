# 设计基础第 1 段 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把规范（尺寸、胶囊、玻璃、动画）做成风格的值，新增「水滴」风格和主题并设为默认，重做落地页、弹窗，加三个应用图标。

**Architecture:**
- **风格层（berth-theme）**：`Form` 新增 4 个可以写进风格文件的值。`metrics::for_form` 按风格调整各平台的尺寸，界面只从这一个出口取尺寸。
- **界面层（berth-shell）**：抽出一个通用的弹窗框，负责压暗层、玻璃卡片和进出动画，三种弹窗都用它。落地页做成一层视图，盖在内容区上面。
- **应用层（berth-app）**：算出落地页的内容（状态、实际绑定的键），交给界面层去画。

**Tech Stack:** Rust、nsh 76eabc8、TOML 风格 / 主题文件。

**Spec:** `docs/superpowers/specs/2026-12-29-design-foundation-design.md`

## Global Constraints

- nsh 停在 76eabc8。只有 transform、透明度、颜色、阴影能做动画；缓动用 `ease_out`、`ease_bezier`、`ease_spring`。
- `glass()` 不能改（`glass_base_is_frozen`）。新字段在 `glass()` 里的默认值要让现有 9 套解析出的外观不变。
- `motion_on()` 为假时，不做位移和缩放。
- 每条新文案在 `crates/berth-i18n/en.toml` 里都要有英文；`cargo test -q -p berth-i18n --test complete` 要过。
- 只用系统字体；Rex 只参考看得见的样子。
- 每次提交前跑 `git diff --cached | grep "^+" | grep -nE "/Users/[a-z]|li563"`，必须没有输出。
- 测试一律用临时的 `BERTH_RUN_DIR` / `DATA_DIR` / `CONFIG`，不碰用户的 daemon 和配置。
- 全量检查：`bash /private/tmp/claude-502/s/082725191294/scratchpad/full.sh`（fmt、clippy -D warnings、workspace 测试）。

## Review Focus

1. 系统深色模式、没写 style 也没写 theme 的用户：形状是水滴，颜色是系统深色，不能出现浅色水滴主题（Task 2 测 `default_theme_follows_system_dark`）。
2. 用户改过新建 pane 的键：落地页键帽写的是用户的键，不是 ⌘T（Task 6 测 `landing_uses_rebound_key`）。
3. 弹窗正在退场时又弹出一个新的：新弹窗正常出现，不被旧的退场盖住（Task 4 测 `dialog_pose_restarts_on_new_id`）。
4. 危险操作的弹窗按回车：行为和改前一样，主按钮规则沿用 `kind_of`（Task 4 测 `return_presses_primary_like_before`）。
5. 旧风格的 TOML 没写新键：解析结果和改前完全一样（Task 1 测 `old_styles_unchanged_by_new_keys`）。

---

### Task 1: 风格的新值与 `metrics::for_form`

**Files:**
- Modify: `crates/berth-theme/src/form.rs`（`Form` 加字段、`glass()` 填默认值、`RowStyle::Pill`）
- Modify: `crates/berth-theme/src/resolve.rs`（`apply` 认新键，`DOTTED` 加映射，导出风格键那张表 ~L636 加上新键）
- Modify: `crates/berth-theme/src/metrics.rs`（新增 `for_form`）

**Interfaces:**
- Produces（form.rs）：
  - `pub enum Controls { Native, Tight }`
  - `pub enum DialogLook { Solid, Glass }`
  - `pub enum DialogMotion { Pop, Drop }`
  - `Form` 新增 `pub controls: Controls`、`pub pills: bool`、`pub dialog_look: DialogLook`、`pub dialog_motion: DialogMotion`
  - `RowStyle::Pill`
  - TOML 键：`shape.controls = "native"|"tight"`、`shape.pills = bool`、`dialog.look = "solid"|"glass"`、`dialog.motion = "pop"|"drop"`、`sidebar.row_style = "pill"`
  - `glass()` 的默认值：`Native`、`false`、`Solid`、`Pop`
- Produces（metrics.rs）：`pub fn for_form(os: Os, form: &Form) -> Metrics`，还有 `pub const DIALOG_WIDTH: f32 = 400.0`。
  - `Tight` 时：`button_height = 24`、`button_pad_x = 12`、`input_height = 28`、`sidebar_row = 26`。
  - `pills` 为真时：`button_radius = button_height / 2`、`input_radius = input_height / 2`、`sidebar_radius = sidebar_row / 2`、`card_radius = 18`。
  - 其余值照 `for_os(os)`。
  - 新增 `pub button_min_w: f32`：`Tight` 时 64，`Native` 时 0。

- [ ] **Step 1: 写失败的测试**（`resolve.rs` 的 tests）

```rust
#[test]
fn new_style_keys_parse() {
    let mut f = crate::form::glass();
    for (k, v) in [("shape.controls", "tight"), ("dialog.look", "glass"), ("dialog.motion", "drop"), ("sidebar.row_style", "pill")] {
        apply_key(&mut f, k, &toml::Value::String(v.into())).unwrap();
    }
    apply_key(&mut f, "shape.pills", &toml::Value::Boolean(true)).unwrap();
    assert_eq!((f.controls, f.pills, f.dialog_look, f.dialog_motion, f.row_style),
        (Controls::Tight, true, DialogLook::Glass, DialogMotion::Drop, RowStyle::Pill));
}

#[test]
fn old_styles_unchanged_by_new_keys() {
    for name in ["玻璃", "圆润", "锐利", "水墨", "扁平", "浮起", "纸面", "锐角", "紧凑"] {
        let cfg = AppearanceConfig { style: Some(name.into()), ..Default::default() };
        let f = resolve(&cfg, None, Os::MacOs).0.form;
        assert_eq!((f.controls, f.pills, f.dialog_look, f.dialog_motion), (Controls::Native, false, DialogLook::Solid, DialogMotion::Pop), "{name}");
    }
}
```

`metrics.rs` 的 tests：

```rust
#[test]
fn tight_pills_metrics() {
    let mut f = crate::form::glass();
    f.controls = crate::form::Controls::Tight;
    f.pills = true;
    let m = for_form(Os::MacOs, &f);
    assert_eq!((m.button_height, m.button_min_w, m.button_pad_x, m.input_height, m.sidebar_row), (24.0, 64.0, 12.0, 28.0, 26.0));
    assert_eq!((m.button_radius, m.input_radius, m.sidebar_radius, m.card_radius), (12.0, 14.0, 13.0, 18.0));
}

#[test]
fn native_form_keeps_os_metrics() {
    let f = crate::form::glass();
    assert_eq!(for_form(Os::MacOs, &f), for_os(Os::MacOs));
}
```

- [ ] **Step 2:** `cargo test -q -p berth-theme`。Expected：编译失败，提示找不到 `Controls`、`for_form`。
- [ ] **Step 3:** 按 Interfaces 实现。导出风格键时把 4 个新键和 `pill` 写出去，保证存风格再读回来值不变（已有的往返测试会管）。所有 `match RowStyle` 的地方补上 `Pill`，在 berth-shell 里先当 `Filled` 画（Task 3 再换）。
- [ ] **Step 4:** `cargo test -q -p berth-theme && cargo build -q -p berth-shell`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 风格新增 controls、pills、弹窗材质与动画四个值`。

### Task 2: 「水滴」主题与风格，设为默认

**Files:**
- Create: `crates/berth-theme/themes/liquid.toml`、`crates/berth-theme/styles/liquid.toml`
- Modify: `crates/berth-theme/src/builtin.rs`（`include_str!` 加 liquid 主题，排第一）
- Modify: `crates/berth-theme/src/style.rs`（`("liquid", …)` 排第一，`DEFAULT_STYLE = "水滴"`）
- Modify: `crates/berth-theme/src/resolve.rs`（默认主题规则）
- Modify: 断言默认值是玻璃的测试（`glass_is_the_default_layout` 等）

**Interfaces:**
- Consumes: Task 1 的键。
- Produces: 主题「水滴」/ Liquid，`appearance = "light"`，`pairs_with_icon = "bay"`。种子色：background `#F5F7F5`、text `#1D211F`、accent `#2F7D6B`，其余（accent2、success、warning、danger、ANSI 16 色）自己配，要过对比度测试；`[ui]` 里写 sidebar `#EAEEEB`、次要字 `#5C6460`、淡字 `#9AA19D`，用主题文件现有的键名。
- 风格 liquid.toml：`name = "水滴"`，`name_en = "Liquid"`，`pairs_with = "水滴"`，加上：

```toml
[window]
material = true
[shape]
controls = "tight"
pills = true
[dialog]
look = "glass"
motion = "drop"
[tabs]
place = "sidebar"
show = "multiple"
[sidebar]
row_style = "pill"
row_lines = 1
```

- 默认主题规则（resolve）：`cfg.theme` 为空、`style_theme` 也为空、而且最后用的风格是 `DEFAULT_STYLE` 时：系统深色（`cfg.system.map(|s| s.dark)` 为真）用 `system_theme(sys)`，否则用「水滴」主题。其余情况照旧回退到 `DEFAULT_THEME`。

- [ ] **Step 1: 写失败的测试**（resolve.rs）

```rust
#[test]
fn liquid_is_the_default() {
    let (r, w) = resolve(&AppearanceConfig::default(), None, Os::MacOs);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!((r.form.row_style, r.form.dialog_look, r.theme.name.as_str()), (RowStyle::Pill, DialogLook::Glass, "水滴"));
}

#[test]
fn default_theme_follows_system_dark() {
    let cfg = AppearanceConfig { system: Some(SystemLook { dark: true, ..Default::default() }), ..Default::default() };
    let r = resolve(&cfg, None, Os::MacOs).0;
    assert_eq!((r.form.pills, r.theme.name.as_str()), (true, "系统"));
}

#[test]
fn chosen_theme_keeps_liquid_shape() {
    let cfg = AppearanceConfig { theme: Some("墨".into()), ..Default::default() };
    let r = resolve(&cfg, None, Os::MacOs).0;
    assert_eq!((r.form.pills, r.theme.name.as_str()), (true, "墨"));
}
```

- [ ] **Step 2:** `cargo test -q -p berth-theme liquid default_theme chosen_theme`。Expected：FAIL。
- [ ] **Step 3:** 实现两个文件和默认主题规则。把旧的默认测试改成断言水滴；`glass_is_the_default_layout` 改名为 `glass_keeps_sidebar_layout`，改成显式选「玻璃」。
- [ ] **Step 4:** `cargo test -q -p berth-theme && cargo test -q -p berth-app && cargo test -q -p berth-client`。Expected：全过。主题列表、风格列表的计数断言要跟着 +1。
- [ ] **Step 5:** 提交 `feat: 新增水滴风格与主题，设为默认`。

### Task 3: 界面吃新尺寸，胶囊选中行

**Files:**
- Modify: `crates/berth-shell/src/nsh/appearance.rs:146`（`metrics()` 改为 `berth_theme::metrics::for_form(Os::current(), &look().form)`）
- Modify: `crates/berth-shell/src/nsh/sidebar_view.rs`（`RowStyle::Pill`：选中行是 `bg.panel` 白底、圆角 `sidebar_radius`、阴影 `0 1 2 rgba(0,0,0,.08)` 加 0.5pt 细线；不选中的行透明）
- Modify: `crates/berth-shell/src/nsh/icons.rs`（`icon_button` 用 `metrics().button_height - 2` 而不是写死 22；`Icon::Berth` 新图形）
- Create: `crates/berth-shell/icons/berth.svg`（24×24 网格：U 形 `M6 4 V12 a6 6 0 0 0 12 0 V4`，描边 2.2、圆头；横线 `M9.5 14.5 h5`）

**Interfaces:**
- Produces：`Icon::Berth`，以后落地页用。

- [ ] **Step 1: 写失败的测试**（sidebar_view.rs 的 tests）

```rust
#[test]
fn pill_row_is_selected_capsule() {
    let (bg, radius) = row_fill(berth_theme::form::RowStyle::Pill, true, 26.0);
    assert_eq!((bg, radius), (Some("bg.panel"), 13.0));
    assert_eq!(row_fill(berth_theme::form::RowStyle::Pill, false, 26.0).0, None);
}
```

`row_fill(style, selected, row_h) -> (Option<&'static str>, f32)` 是新抽出来的纯函数，给出选中底色的令牌名和圆角。`Filled` / `Stripe` / `Plain` 返回现在用的值。`every_icon_has_paths` 测试会自动覆盖 `Icon::Berth`。

- [ ] **Step 2:** `cargo test -q -p berth-shell --lib pill_row`。Expected：FAIL（找不到 `row_fill`）。
- [ ] **Step 3:** 实现。`fs_small` / `fs_caption` 现在通过 `metrics()` 拿到同一份新值，不用改。
- [ ] **Step 4:** `cargo test -q -p berth-shell --lib`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 界面按风格取尺寸；水滴的胶囊选中行`。

### Task 4: 通用弹窗框，表单弹窗用它

**Files:**
- Create: `crates/berth-shell/src/nsh/dialog.rs`
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`form_popup` 的居中卡片分支 `(false,false)` 改用 `dialog::frame`；删掉 macOS 原生按钮那一支，`native` 标志只在设置窗口里还用；按钮改用 `dialog::button`）

**Interfaces:**
- Produces（dialog.rs）：
  - `pub(super) enum Stage { Enter, Shown, Leave }`
  - `pub(super) fn pose(stage: Stage, motion: DialogMotion, motion_on: bool) -> Pose`，其中 `pub(super) struct Pose { pub dy: f32, pub sx: f32, pub sy: f32, pub alpha: f32 }`。
    - Drop + Enter → `(-6, 0.94, 0.90, 0)`
    - Pop + Enter → `(-4, 0.97, 0.97, 0)`
    - Leave（两种）→ `(0, 0.97, 0.97, 0)`
    - Shown → `(0, 1, 1, 1)`
    - `motion_on` 为假时，位移和缩放一律是 `(0, 1, 1)`，只有 alpha 变。
  - `pub(super) fn frame(id: &str, card: View, on_escape: impl Fn() + 'static) -> AnyElement`：
    - 压暗层用 `tok_alpha("bg.window", 0.35)`，150ms 淡入。
    - 卡片宽 `DIALOG_WIDTH`，圆角 `card_radius`，内边距 16。
    - Glass：`tok_alpha("bg.overlay", 0.62)` 加 `backdrop_blur(30)`，顶边内侧白色高光、0.5pt 细线、大软阴影。Solid：现在的 `bg.overlay` 加阴影。
    - 进场：先以 `pose(Enter)` 渲染，`set_timeout(ZERO)` 后切到 `Shown`。Drop 用 `ease_spring`（阻尼比 0.8、约 0.32s），Pop 用 180ms `ease_out`。
    - 退场：调用方关掉弹窗时，`frame` 把最后一份内容留 140ms，按 `pose(Leave)` 放完再移除。`id` 变了，就直接用新内容重新进场。
  - `pub(super) fn button(label: &str, kind: ButtonKind, enabled: bool, on_press: impl Fn() + 'static) -> AnyElement`：高 `button_height`，最小宽 `button_min_w`，圆角 `button_radius`，字号 12.5、中粗，按下时缩到 0.96（100ms）。带读屏标签，可以聚焦（Tab 能走到）。
- 回车、Esc 照旧走 `form.submit` 和 `form.keys`，不变。

- [ ] **Step 1: 写失败的测试**（dialog.rs 的 tests）

```rust
#[test]
fn drop_enters_squashed_and_settles() {
    let p = pose(Stage::Enter, DialogMotion::Drop, true);
    assert_eq!((p.dy, p.sx, p.sy, p.alpha), (-6.0, 0.94, 0.90, 0.0));
    let s = pose(Stage::Shown, DialogMotion::Drop, true);
    assert_eq!((s.dy, s.sx, s.sy, s.alpha), (0.0, 1.0, 1.0, 1.0));
}

#[test]
fn no_motion_only_fades() {
    let p = pose(Stage::Enter, DialogMotion::Drop, false);
    assert_eq!((p.dy, p.sx, p.sy, p.alpha), (0.0, 1.0, 1.0, 0.0));
}

#[test]
fn dialog_pose_restarts_on_new_id() {
    assert_eq!(next_stage(Some(("a", Stage::Leave)), "b"), Stage::Enter);
    assert_eq!(next_stage(Some(("a", Stage::Shown)), "a"), Stage::Shown);
}
```

`next_stage(prev: Option<(&str, Stage)>, id: &str) -> Stage` 是纯函数：换了 `id` 就重新进场。另外在 `crate::form` 的测试里补一条 `return_presses_primary_like_before`：危险表单的 `submit` 动作和改前一样，`kind_of` 不变。

- [ ] **Step 2:** `cargo test -q -p berth-shell --lib dialog`。Expected：FAIL（找不到模块）。
- [ ] **Step 3:** 实现 `dialog.rs` 并接进 `form_popup`。快捷命令的选项行（`Item::Pick`）在水滴下用 `row_fill` 画胶囊行（Task 3）。设置窗口和 Compose 框不动。
- [ ] **Step 4:** `cargo test -q -p berth-shell --lib && cargo build -q -p berth-app`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 通用弹窗框（玻璃、压暗、水滴进场、退场动画），表单弹窗改用它`。

### Task 5: 确认框和「用命令新建…」弹层用弹窗框

**Files:**
- Modify: `crates/berth-shell/src/nsh/mod.rs`
  - `start_confirms`：不再用 `nsh_base::alert_dialog`。改成把请求放进 `CONFIRMING: Mutex<BTreeMap<u32, (u64, String, String, String, String)>>`，在 `window_body` 里用 `dialog::frame` 画：标题、说明、取消、确定。确定是主按钮，回车 = 确定，Esc = 取消。两个结果都发 `SidebarAction::Confirmed { token, yes }`。
  - 新建弹层（`POPUPS`）的视图改用 `dialog::frame`，加 `dialog::button`。

**Interfaces:**
- Consumes：Task 4 的 `frame`、`button`。
- Produces：`fn confirm_answer(key: &str) -> Option<bool>`：`"Enter"` 返回 `Some(true)`，`"Escape"` 返回 `Some(false)`，其他返回 `None`。

- [ ] **Step 1: 写失败的测试**

```rust
#[test]
fn confirm_keys_answer() {
    assert_eq!(confirm_answer("Enter"), Some(true));
    assert_eq!(confirm_answer("Escape"), Some(false));
    assert_eq!(confirm_answer("a"), None);
}
```

- [ ] **Step 2:** `cargo test -q -p berth-shell --lib confirm_keys`。Expected：FAIL。
- [ ] **Step 3:** 实现。同一个窗口排着好几个确认请求时，按到达顺序一个个弹（和现在一样）。
- [ ] **Step 4:** `cargo test -q -p berth-shell --lib && cargo build -q -p berth-app`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 确认框与新建弹层改用统一弹窗`。

### Task 6: 落地页

**Files:**
- Create: `crates/berth-app/src/landing.rs`（算落地页内容，纯函数加测试）
- Create: `crates/berth-shell/src/nsh/landing.rs`（视图）
- Modify: `crates/berth-shell/src/nsh/mod.rs`
  - 新增 `pub fn set_landing(w: WindowHandle, l: Option<Landing>)`，以及类型 `pub struct Landing { pub state: LandingState, pub new_key: String, pub palette_key: String, pub settings_key: String, pub notes: Vec<String> }`、`pub enum LandingState { Ready, Connecting, Disconnected, Stopped(String) }`。
  - `window_body` 在内容区上面加一层：用 `overlay()`，左边让开侧栏宽度，只有操作行接收点击。
- Modify: `crates/berth-app/src/app.rs`
  - 没有 pane 或者没连上时，调用 `set_landing(Some(..))`，否则 `set_landing(None)`。
  - `~L6159` 那段：已连接且没有 pane、以及没有 pane 时的三种断线状态，`message_grid` 一律给空网格。有 pane 时底行的重连提示不动。
  - 删掉 `new_pane_hint`，改用 `landing::new_key`。
- Modify: `crates/berth-i18n/en.toml`：「泊于此，行于远。」= "Moor here. Sail far."、「命令面板」= "Command palette"。删掉不再用的「没有 pane。按 … 新建」三条。

**Interfaces:**
- `landing::new_key(keys: &[(String, String)], style: ShortcutStyle) -> String`：读 `[keys]` 里的 `new_tab` 或 `new_pane`。没有就是 `⌘T`（MacCmd）或 `Ctrl+Shift+T`。`palette_key`（`⌘⇧P` / `Ctrl+Shift+P`，读 `command_palette`）和 `settings_key`（`⌘,` / `Ctrl+,`）同理。
  - 动作名用 `app.rs` 绑定表里的实际名字，实现时先 grep 确认。
- 视图（shell landing.rs），宽 240，居中：
  1. `Icon::Berth`，34pt，accent 色。
  2. 标题：17pt 半粗，字距 −0.2。
  3. 中文界面多一行副标题："Moor here. Sail far."，11.5pt，`fg.tertiary`。
  4. 间隔 16，三条操作行，高 `sidebar_row`、圆角 `sidebar_radius`，悬停时 `hover` 底色；分别发 `SidebarAction::New`、`NewWithCommand`、`AddRepo`。新建那行右边是键帽，键帽用 `sidebar_view` 里现成的键帽样子，或者新写一个 `keycap()`：等宽 10.5、高 16。
  5. `notes` 放在操作行下面。
  6. 底部一行淡字："{palette_key} 命令面板 · {settings_key} 设置"。
- 状态不是 Ready 时：图标呼吸（`animate_pulse`，关了动画就不动），标题写状态文字（复用现有的「正在连接 daemon…」等文案），Stopped 的说明行写原因，不画操作行。
- 进场：四块依次 `translate_y` 6 到 0 并淡入，各相差 50ms，500ms ease-out（先以起始状态渲染，再切到终点）。

- [ ] **Step 1: 写失败的测试**（app landing.rs）

```rust
#[test]
fn landing_uses_rebound_key() {
    let keys = vec![("new_pane".to_string(), "Cmd+N".to_string())];
    assert_eq!(new_key(&keys, ShortcutStyle::MacCmd), "Cmd+N");
    assert_eq!(new_key(&[], ShortcutStyle::MacCmd), "⌘T");
    assert_eq!(new_key(&[], ShortcutStyle::CtrlShift), "Ctrl+Shift+T");
}
```

另有 `blank_grid_when_landing_shows`：没有 pane 且已连接时，`message_grid` 那条路径出的网格每格都是空格。

- [ ] **Step 2:** `cargo test -q -p berth-app landing`。Expected：FAIL。
- [ ] **Step 3:** 实现，接线。
- [ ] **Step 4:** `cargo test -q -p berth-app && cargo test -q -p berth-shell --lib && cargo test -q -p berth-i18n --test complete`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 落地页（图形、slogan、常用操作、状态）`。

### Task 7: 三个应用图标

**Files:**
- Create: `packaging/icons/night.svg`、`porcelain.svg`、`bay.svg`（128×128 画布，照 `mock4` 的 B1 / B2 / B3：圆角 26 的方块，底层渐变，顶部 18–22% 白色反光，U 形 `M40 36 V70 a24 24 0 0 0 48 0 V36`，描边 11、圆头，横线 `x52 y74 w24 h7 r3.5`）
- Modify: `crates/berth-client/src/config.rs`（`APP_ICONS` 改成 11 个，新的三个排最前：`"bay","night","porcelain",…`；错误提示文字跟着改）
- Modify: `crates/berth-theme/src/builtin.rs`（`ICONS` 同步改成 11 个）
- Modify: `scripts/bundle-macos.sh`（生成 .icns 的源图从 dusk.svg 改成 bay.svg）
- Modify: `crates/berth-i18n/en.toml`（错误提示的英文）

- [ ] **Step 1: 写失败的测试**（config.rs）

```rust
#[test]
fn new_icons_are_choosable() {
    for n in ["bay", "night", "porcelain"] {
        let c = parse(&format!("[app]\nicon = '{n}'")).0.unwrap();
        assert_eq!(c.app_icon, n);
    }
}
```

- [ ] **Step 2:** `cargo test -q -p berth-client new_icons`。Expected：FAIL（报"只能是 …"）。
- [ ] **Step 3:** 实现。用 `sips -s format png -z 512 512 packaging/icons/bay.svg --out <scratch>/bay.png` 检查三个 SVG 都能被 sips 渲染（打包脚本用的就是 sips）。
- [ ] **Step 4:** `cargo test -q -p berth-client && cargo test -q -p berth-theme && cargo test -q -p berth-i18n --test complete`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 新增夜色、白瓷、海湾三个应用图标，默认海湾`。

### Task 8: 真窗口验收

- [ ] **Step 1:** 跑全量检查 `full.sh`。Expected：`full-done`，0 失败。
- [ ] **Step 2:** 编译 debug 版，在独立实例 `/tmp/bv.Y1FmCI` 重启 app（只杀自己起的 app 进程）。截图：落地页；连接中状态（先停掉自己的 daemon，再截）；粘贴确认弹窗（往 pane 里粘贴多行合成文字）；快捷命令弹层（⌘⇧P）；把风格切到「锐利」再截一次弹窗；系统深色时的落地页（用配置里的 `appearance.system` 覆盖值模拟，不改系统设置）。
- [ ] **Step 3:** 和 `mock4` 水滴那一列逐项比：尺寸、胶囊、玻璃、动画（连拍几张截图看进场）。模糊做不到时退到 92% 不透明，在台账里记 `Ruling:`。
- [ ] **Step 4:** 修完差异，推 main，手动触发 CI：`gh workflow run ci --ref main -R jay-jasper/berth`，要全绿。
- [ ] **Step 5:** 截图给用户看，等用户点头。
