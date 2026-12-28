# 界面重做：新布局、风格文件、中国风配色 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 照 AgentTerm 重做 Berth 主窗口布局，加「风格」文件（四套新风格 + 五个旧预设）、中国风配色家族、右栏四个面板，八项布局都能自定义并存成 / 导出风格。

**Architecture:** `berth-theme` 的 `Form` 扩成完整的「风格」（新增布局键），风格文件是 TOML，节.键 映射到 `Form` 字段，内置风格 `include_str!` 编进去；`resolve` 先套风格、再套 `[appearance]` 逐项覆盖、最后平台数值。界面（`berth-shell/src/nsh`）按 `look().form` 摆放；终端画布（`berth-render`）的命令块按 `BlockDecor` 新字段画。设置的外观页（`berth-app/src/appearance_page.rs`）重排。

**Tech Stack:** Rust、nsh（界面）、wgpu（`berth-render`）、AppKit（`native_controls.rs`）、`png`（水墨纹理）、TOML。

**Spec:** `docs/superpowers/specs/2026-12-28-ui-redesign-styles-design.md`

## Global Constraints

- 用户给的色卡图片不打包、不描摹；只用颜色值。水墨晕染程序生成。
- 打包字体只能 SIL OFL（或同等可商用可再分发），单文件 ≤ 300 KB，写进 `packaging/about` 的第三方声明。
- 不打包中文字体；宋体回落：macOS `Songti SC` → Windows `SimSun` → Linux `Noto Serif CJK SC` → 系统衬线。
- 字与底对比度 ≥ 7:1，强调色在底上 ≥ 3:1（内置配色的单测检查）。
- 范围：`shape.radius` 0–20、`shape.border` 0–2、`shape.ui_font_size` 11–16、`sidebar.width` 160–360、`sidebar.row_lines` 1–5、`rail.width` 220–520、`terminal.padding` 0–24、`terminal.line_height` 1.0–1.6、`terminal.inactive_dim` 0–0.6、`window.opacity` 0.6–1.0、`window.surface_opacity` 0.5–1.0、`window.wash_strength` 0–1。超范围夹值并警告。
- 认不出的键：一条配置警告，不阻止加载。旧键（`form`、`radius`、`tab_bar`、`sidebar_rows`…）照旧有效。
- 默认风格「玻璃」；默认配色不变。升级后所有人是新布局，旧预设名只管造型。
- 所有界面文字双语：新字符串进 `crates/berth-i18n/en.toml`（CLI 进 `en-cli.toml`），`cargo test -q -p berth-i18n --test complete` 要过。
- 公开仓库：样例只用合成内容；提交前 `git diff --cached | grep "^+" | grep -nE "/Users/[a-z]|li563"` 为空。
- 不跑 `berth-app --smoke`；测试用临时 `BERTH_RUN_DIR / DATA_DIR / CONFIG`。
- 每个任务结束跑：`cargo fmt --all --check`、`cargo clippy -q --workspace --all-targets -- -D warnings`、相关包测试。

## Review Focus

1. **用户自己的风格文件写坏了**（缺节、类型错、数值越界、名字和内置重名）：照样加载，缺的用玻璃的值、坏的警告、内置名优先。→ Task 1 `user_style_with_bad_values_still_loads`、`builtin_name_wins_over_user_file`。
2. **老配置升级**（只有 `form = "paper"`、`tab_bar = "bar"`、`sidebar_rows = [...]`）：打开就是新布局，旧键照旧生效不报错。→ Task 1 `old_appearance_keys_still_apply`。
3. **窄窗口**（宽 < 700pt）标题栏放不下标签 + 按钮 + 右栏图标：标签可横滚、按钮收进「…」，不重叠。→ Task 4 `title_bar_overflow_folds_buttons`。
4. **换风格后撤销**：清掉的覆盖键原样写回（包括数组键 `sidebar.rows`）。→ Task 10 `undo_restores_cleared_overrides`。
5. **右栏在非 git 目录 / 远端窗口 / 目录上万文件**：改动面板说「不是 git 仓库」，文件面板只列前 2000 项并提示。→ Task 9 `files_panel_caps_large_dirs`、`changes_panel_outside_git`。

---

### Task 1: 风格文件：模型、内置风格、解析、兼容

**Files:**
- Modify: `crates/berth-theme/src/form.rs`（`Form` 加字段、新枚举、`PRESETS` 换成风格表）
- Create: `crates/berth-theme/src/style.rs`
- Create: `crates/berth-theme/styles/{glass,organic,modernist,ink-wash,flat,floating,paper,sharp,compact}.toml`
- Modify: `crates/berth-theme/src/resolve.rs`（`AppearanceConfig.style`、`apply` 认 `节.键`、旧键映射、`resolve` 用风格）
- Modify: `crates/berth-theme/src/lib.rs`（导出）
- Test: `crates/berth-theme/src/style.rs` 内 `mod tests`、`resolve.rs` 内 tests

**Interfaces:**
- Produces（后面所有任务用）：
  - `Form` 新字段：`material: bool`、`surface_opacity: f32`、`background: Background`、`heading_font: String`、`separators: Separators`、`tabs_place: TabsPlace`、`tabs_shape: TabsShape`、`tabs_accent: Edge`、`row_style: RowStyle`、`row_lines: u8`、`rail_enabled: bool`、`rail_panels: Vec<RailPanel>`、`rail_icons: RailIcons`、`rail_width: f32`、`composer_style: ComposerStyle`、`composer_chips: Vec<String>`、`composer_hints: bool`、`blocks_style: BlocksStyle`、`blocks_meta: BlocksMeta`、`agent_mark: bool`、`seal: bool`。旧字段保留（`tab_bar` 改由 `tabs_place` 推出、留作兼容读）。
  - 枚举：`TabsPlace { Title, Bar, Sidebar, Hidden }`、`TabsShape { Flush, Pill, Underline }`、`Edge { Top, Bottom }`、`RowStyle { Stripe, Filled, Plain }`、`RailPanel { Changes, Files, Ports, Sessions }`、`RailIcons { Title, Edge }`、`ComposerStyle { Warp, Card, Bare }`、`BlocksStyle { Edge, Card, Line }`、`BlocksMeta { Hover, Always }`、`Separators { Hairline, Rule, None }`、`Background { Theme, Solid, Gradient, Wash { colors: Vec<String>, strength: f32 }, Image { path, fit, opacity, blur } }`；`Density` 加 `Roomy`。
  - `pub struct StyleFile { pub name: String, pub name_en: Option<String>, pub pairs_with: Option<String>, pub theme: Option<String>, pub values: Vec<(String, toml::Value)> }`
  - `pub fn parse_style(text: &str) -> Result<StyleFile, String>`（把各节摊平成 `"节.键"`）
  - `pub fn builtin_styles() -> Vec<StyleFile>`、`pub fn find_style(name: &str, dir: Option<&Path>) -> Option<StyleFile>`（内置名优先、再 `styles/` 下按 `name`/`name_en`/文件名）、`pub fn list_styles(dir: Option<&Path>) -> Vec<(String, Option<String>, bool /*builtin*/)>`
  - `pub fn style_text(name: &str, name_en: Option<&str>, form: &Form, theme: Option<&str>) -> String`（存为 / 导出用，只写和玻璃不同的键 + `theme`）
  - `pub const DEFAULT_STYLE: &str = "玻璃";`
  - `AppearanceConfig` 加 `pub style: Option<String>`；`form` 视为 `style` 的旧名。
  - `Resolved` 加 `pub style: String`（实际用的风格名）、`pub pairs_with: Option<String>`。
- 旧键映射（`apply` 里）：`tab_bar = "bar"|"title_row"|"hidden"` → `tabs.place = bar|title|hidden`；`tab_bar_show` → `tabs.show`；`sidebar_position` → `sidebar.side`；`sidebar_width` → `sidebar.width`；`sidebar_rows` → `sidebar.rows`；`radius/border/density/shadow/ui_font/ui_font_size/motion` → `shape.*`；`terminal_padding/line_height/cursor_style/cursor_blink/inactive_dim` → `terminal.*`；`window_opacity/title_bar/panels/gap` → `window.*`。
- `sidebar.rows` 合法值：`branch`、`dir`、`latest`、`agent`、`port`（旧的四个 + `agent`）。

- [x] **Step 1: 写失败的测试**（`style.rs`）

```rust
#[test] fn builtin_styles_parse_and_cover_the_spec() {
    let names: Vec<_> = builtin_styles().into_iter().map(|s| s.name).collect();
    for n in ["玻璃","圆润","锐利","水墨","扁平","浮起","纸面","锐角","紧凑"] { assert!(names.contains(&n.to_string()), "{n}"); }
}
#[test] fn glass_is_the_default_layout() {
    let (r, w) = resolve(&AppearanceConfig::default(), None, Os::MacOs);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.style, "玻璃");
    assert_eq!(r.form.tabs_place, TabsPlace::Title);
    assert!(r.form.rail_enabled && r.form.material);
    assert_eq!(r.form.row_style, RowStyle::Stripe);
    assert_eq!(r.form.composer_style, ComposerStyle::Warp);
}
#[test] fn four_new_styles_match_the_spec_table() {
    let f = |n| resolve(&cfg_style(n), None, Os::MacOs).0.form;
    assert_eq!(f("圆润").radius, 16.0); assert_eq!(f("圆润").tabs_shape, TabsShape::Pill); assert_eq!(f("圆润").blocks_style, BlocksStyle::Card); assert_eq!(f("圆润").composer_style, ComposerStyle::Card);
    assert_eq!(f("锐利").radius, 0.0); assert_eq!(f("锐利").separators, Separators::Rule); assert_eq!(f("锐利").composer_style, ComposerStyle::Bare);
    assert_eq!(f("水墨").radius, 6.0); assert!(matches!(f("水墨").background, Background::Wash { .. })); assert!(f("水墨").seal);
    assert_eq!(f("玻璃").radius, 8.0);
}
#[test] fn old_appearance_keys_still_apply() {
    let c = cfg_kv(Some("paper"), &[("tab_bar", "bar".into()), ("sidebar_rows", toml::Value::Array(vec!["dir".into()]))]);
    let (r, w) = resolve(&c, None, Os::MacOs);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.form.tabs_place, TabsPlace::Bar);
    assert_eq!(r.form.sidebar_rows, ["dir"]);
    assert!(r.form.rail_enabled); // 旧预设名只管造型，布局取新默认
}
#[test] fn dotted_overrides_win_over_the_style() {
    let c = cfg_kv(None, &[("shape.radius", 12.into()), ("tabs.place", "sidebar".into())]);
    let r = resolve(&c, None, Os::MacOs).0;
    assert_eq!(r.form.radius, 12.0); assert_eq!(r.form.tabs_place, TabsPlace::Sidebar);
}
#[test] fn user_style_with_bad_values_still_loads() {
    let d = tempdir_with("styles/mine.toml", "name = \"我的\"\n[shape]\nradius = 99\nbogus = 1\n[tabs]\nplace = 3\n");
    let (r, w) = resolve(&cfg_style("我的"), Some(d.path()), Os::MacOs);
    assert_eq!(r.style, "我的"); assert_eq!(r.form.radius, 20.0);
    assert_eq!(r.form.tabs_place, TabsPlace::Title);
    assert_eq!(w.len(), 3, "{w:?}");
}
#[test] fn builtin_name_wins_over_user_file() {
    let d = tempdir_with("styles/x.toml", "name = \"玻璃\"\n[shape]\nradius = 3\n");
    assert_eq!(resolve(&cfg_style("玻璃"), Some(d.path()), Os::MacOs).0.form.radius, 8.0);
}
#[test] fn style_text_round_trips() {
    let mut f = resolve(&AppearanceConfig::default(), None, Os::MacOs).0.form;
    f.radius = 14.0; f.tabs_place = TabsPlace::Hidden;
    let s = parse_style(&style_text("我的", None, &f, Some("墨"))).unwrap();
    assert_eq!(s.theme.as_deref(), Some("墨"));
    assert!(s.values.iter().any(|(k, _)| k == "shape.radius"));
    assert!(!s.values.iter().any(|(k, _)| k == "rail.enabled")); // 和玻璃一样的不写
}
```
（`cfg_style`、`cfg_kv`、`tempdir_with` 是 tests 里的小助手：唯一名字的临时目录。）

- [x] **Step 2: 跑，确认失败**　Run: `cargo test -q -p berth-theme` 　Expected: 编译失败（`builtin_styles`、`TabsPlace` 不存在）。

- [x] **Step 3: 实现**：照 Interfaces 加类型与函数；九个风格文件的值照 spec §5.2–5.3 的表（玻璃 = §5.2 示例里的值；五个旧预设只写原 `preset()` 里不同的造型键，`sharp` 的中文名改「锐角」避免和「锐利」撞；`compact` 写 `shape.density = "compact"`）；`preset_for` 改成先 `find_style` 再套平台调整；`resolve` 顺序：风格 → `overrides` → 平台；`warnings` 文案沿用现有格式 `appearance.<键>: …`。

- [x] **Step 4: 跑，确认通过**　Run: `cargo test -q -p berth-theme` 　Expected: 全过（含原有测试；原 `presets_match_the_spec_table` 改成对风格文件）。

- [x] **Step 5: 提交**　`git commit -m "feat(theme): 风格文件——四套新风格与五个旧预设、节.键 覆盖、旧键兼容"`

### Task 2: 配置与 `berth style` 命令

**Files:**
- Modify: `crates/berth-client/src/config.rs:659-690`（`style` 键；`form` 当旧名；带点的键原样进 `overrides`）
- Modify: `crates/berth-cli/src/cli.rs`（`Style { action: StyleCmd }`，`StyleCmd::{Ls, Import { file }, Export { name, file: Option<PathBuf> }}`）、`crates/berth-cli/src/commands.rs`
- Create: `crates/berth-cli/src/style.rs`（照 `theme.rs`）
- Modify: `crates/berth-i18n/en-cli.toml`、CLI 文档（`BERTH_UPDATE_DOCS=1 cargo test -p berth-cli --test cli_reference`）
- Test: `crates/berth-client/src/config.rs` tests、`crates/berth-cli/tests/style.rs`

**Interfaces:**
- Consumes: Task 1 的 `parse_style`、`list_styles`、`find_style`、`style_text`。
- Produces: `berth_client::config::styles_dir(paths: &Paths) -> PathBuf`（配置目录下 `styles/`）；`import` 校验能 `parse_style`、按 `name` 取文件名（`slug`），重名加 `-2`；`export` 写出 `style_text`（内置风格也能导出）。

- [x] **Step 1: 失败测试**：`config.rs` `appearance_style_and_dotted_keys`：`[appearance]\nstyle = "水墨"\n"tabs.place" = "bar"` → `c.appearance.style == Some("水墨")`、`overrides` 含 `("tabs.place", "bar")`、无警告；`form = "paper"` → `style == Some("paper")`。`tests/style.rs`：临时 `BERTH_CONFIG`，`berth style import <合成文件>` 后 `berth style ls` 输出含它的名字；`berth style export 玻璃 out.toml` 生成的文件 `parse_style` 成功；导入坏文件退出码非 0、提示含「风格文件」。
- [x] **Step 2: 跑，确认失败**　`cargo test -q -p berth-client appearance_style; cargo test -q -p berth-cli --test style` → 失败。
- [x] **Step 3: 实现**（照 `theme ls / import` 的写法与输出格式）。
- [x] **Step 4: 跑通过**；更新 CLI 文档与 i18n；`cargo test -q -p berth-i18n --test complete` 过。
- [x] **Step 5: 提交** `feat(cli): berth style ls / import / export；配置认 [appearance] style`

### Task 3: 配色家族与中国风、「陶」

**Files:**
- Modify: `crates/berth-theme/src/model.rs`（`ThemeFile.family: Option<String>`，解析 `family = "…"`）
- Create: `crates/berth-theme/themes/{xiangcheng-muzi,yeqing-tuifei,qiujin-mozi,dianqing-haitang,xingye,tao}.toml`
- Modify: 现有 `themes/*.toml` 加 `family`（Berth 原创：墨、纸、港、薄荷、樱、葡萄、暮、余晖、海；经典：其余）、`crates/berth-theme/src/builtin.rs`（登记新文件）、`resolve.rs`（`list_themes` 带家族：返回 `(name, name_en, builtin, family)`）
- Test: `crates/berth-theme/src/builtin.rs` tests

**Interfaces:**
- Produces: `pub fn families() -> Vec<&'static str>` = `["Berth 原创", "中国风", "经典", "导入的"]`（设置页按这个顺序分组）；`list_themes` 第四项 `String`（没写 family 的用户主题归「导入的」）。
- 颜色（spec §5.4，种子原值）：

| 文件 | name / name_en | appearance | background | text | accent | accent2 | 其余 |
|---|---|---|---|---|---|---|---|
| xiangcheng-muzi | 香橙·暮紫 / Orange & Dusk | light | #f6f1e7 | #3a3058 | #dc8f20 | #5f4e90 | |
| yeqing-tuifei | 夜青·褪绯 / Night Blue & Faded Rose | dark | #152236 | #e9e2dc | #c09497 | #4a6a96 | |
| qiujin-mozi | 秋金·墨紫 / Autumn Gold & Ink Plum | dark | #2a1d2b | #efe6dc | #e4b550 | #8a6a8c | |
| dianqing-haitang | 靛青·海棠 / Indigo & Begonia | light | #f4efe6 | #223653 | #3d6b9b | #df778a | |
| xingye | 星夜 / Starry Night | dark | #00231f | #e8efe9 | #ea6097 | #9a4fd6 | success #6fba2c、danger #c8404f、终端 blue 由 #182876 提亮 |
| tao | 陶 / Terracotta | light | #fbf8f3 | #2b2622 | #e9692c | #7b5ea7 | family = "Berth 原创" |

  终端 16 色：从种子按现有 `derive` 规则生成后，`ansi[4]/[12]`（蓝）、`[5]/[13]`（品红）的色相向 accent2、靛青、晶石紫靠；具体值由实现者调到过对比度检查。每个中国风配色 `[backdrop] kind = "gradient"`，两团光晕用 accent 与 accent2（alpha 0.25），给不用水墨的风格也有一点意思。

- [x] **Step 1: 失败测试**：`chinese_family_has_five_themes`（`family == "中国风"` 的内置主题恰好 5 个，名字如上表）；`builtin_contrast_floors`（所有内置主题：`contrast(text, background) >= 7.0`、`contrast(accent, background) >= 3.0`，用 `color.rs` 现有对比度函数）；`every_builtin_has_a_family`。
- [x] **Step 2: 跑失败**　`cargo test -q -p berth-theme`。
- [x] **Step 3: 实现**（表里加深 / 提亮的底色若过不了 7:1，按对比度再调深 / 浅，在文件里注释最终值来源「色卡原值 → 为对比度调整」）。
- [x] **Step 4: 跑通过**。
- [x] **Step 5: 提交** `feat(theme): 配色家族；中国风五套（香橙·暮紫、夜青·褪绯、秋金·墨紫、靛青·海棠、星夜）与「陶」`

### Task 4: 标题栏 = 标签栏（四种标签位置）与顶栏按钮

**Files:**
- Modify: `crates/berth-shell/src/nsh/sidebar_view.rs:1000-1250`（`header_height`、`tab_strip`、`pane_header`）
- Modify: `crates/berth-shell/src/nsh/mod.rs:2848-2960`（`window_body`：标签放标题行 / 独立一条 / 侧栏顶部 / 不显示；标题行不再重复写 pane 名）
- Modify: `crates/berth-shell/src/nsh/chrome.rs`（红绿灯居中到 28pt；Windows 右上按钮避让）
- Test: `crates/berth-shell/tests/sidebar.rs`（或现有 `tests/` 下界面纯函数测试）

**Interfaces:**
- Consumes: `Form.tabs_place/tabs_shape/tabs_accent`、`metrics().title_area`。
- Produces: `pub(super) fn title_row(handle: u32, h: Option<PaneHeader>, form: &Form, width: f32) -> AnyElement`（标签 + 右侧按钮组 + 右栏图标位）；`pub fn fold_buttons(width: f32, tabs: usize) -> usize`（纯函数：返回标题栏里还能直接显示的按钮数，其余进「…」）。
- 顶栏原有按钮（分屏左右、分屏上下、看改动、写长消息）挪到标题栏右边、右栏图标左边；`fold_buttons` 决定折叠。

- [x] **Step 1: 失败测试**：`title_bar_overflow_folds_buttons`：`fold_buttons(1200.0, 3) == 4`、`fold_buttons(640.0, 3) < 4`、`fold_buttons(400.0, 8) == 0`；`header_height_is_one_row_when_tabs_in_title`（`tabs_place == Title` 时 `header_height` 等于 `title_area`，`Bar` 时多一行）。
- [x] **Step 2: 跑失败**　`cargo test -q -p berth-shell`。
- [x] **Step 3: 实现**：`Title`：一条 28pt（取 `metrics().title_area`）里红绿灯区 + 侧栏开关 + 标签（可横滚）+ 按钮组 + 右栏图标；`Bar`：现在的铺满一排；`Sidebar`：标签竖排列在侧栏顶部（每个一行，图标 + 标题 + ×）；`Hidden`：不画。选中标签：`Flush` 底色 `tok("bg.hover")` 的一层 + 2pt `accent` 条（`tabs_accent` 顶 / 底）；`Pill`：选中填 `accent`、字 `fg.on_accent`；`Underline`：只有 2pt 下划线。未选中之间 1px `stroke.subtle`，选中两侧不画。右键菜单、拖动换顺序、双击空白新建照旧（复用现有 handler）。
- [x] **Step 4: 跑通过**；`cargo build -q -p berth-app`。
- [x] **Step 5: 提交** `feat(ui): 标题栏就是标签栏；标签可放标题栏 / 独立一条 / 侧栏 / 不显示`

### Task 5: 侧栏任务行、工作区颜色、配置警告小标

**Files:**
- Modify: `crates/berth-shell/src/nsh/sidebar_view.rs`（`pane_lines`、`worktree_lines`、`sidebar_view` 底部）
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`SidebarRow` 加 `color: u8`；`SidebarAction::SetRowColor { id: String, color: u8 }`、`ShowConfigWarnings`）
- Modify: `crates/berth-app/src/app.rs`（行颜色：没设过的按名字散列取 0–5；右键「颜色」子菜单写进窗口状态；状态文字里的配置警告改成小标）
- Modify: `crates/berth-theme/src/derive.rs`（`row_colors(tokens) -> [Rgba; 6]`：按配色深浅给六色；配色文件可用 `[overrides] "row.0" … "row.5"` 覆盖）
- Test: `crates/berth-shell/tests/sidebar.rs`、`crates/berth-app` 内 tests

**Interfaces:**
- Produces: `pub fn row_color_index(name: &str) -> u8`（FNV 散列 % 6，纯函数）；`pub fn row_detail_lines(row: &SidebarRow, rows: &[String], max: u8) -> Vec<String>`（取代 `detail_line`：按 `sidebar.rows` 顺序出多行，最多 `row_lines - 1` 行；`agent` 行 = 「⟳ 运行」/「● 等你」/ 空）。
- 行样式：`Stripe` 左 3pt 圆角竖条（`row_colors[i]`，选中 alpha 1.0，否则 0.35）；`Filled` 选中整行 `row_colors[i]` alpha 0.15 底；`Plain` 无。
- 配置警告：侧栏底部「⚠ 配置 N」小标（`N` = 警告条数），点了 `ShowConfigWarnings` → 打开设置窗口「通用」页并显示警告列表；侧栏状态文字不再含配置警告。

- [x] **Step 1: 失败测试**：`row_color_is_stable`（`row_color_index("berth") == row_color_index("berth")`、六个不同名字至少三种颜色）；`detail_lines_follow_order_and_cap`（`rows = ["agent","branch","dir"]`、`max = 2` → 两行，第一行是 agent）；`config_warnings_leave_the_status_line`（app 侧：有两条配置警告时侧栏状态不含「配置」，小标计数为 2）。
- [x] **Step 2: 跑失败**。
- [x] **Step 3: 实现**。
- [x] **Step 4: 跑通过**（`cargo test -q -p berth-shell -p berth-app`）。
- [x] **Step 5: 提交** `feat(ui): 侧栏任务行——彩条、多行字段、工作区颜色；配置警告收进小标`

### Task 6: 输入框样式、上下文胶囊、失败条

**Files:**
- Modify: `crates/berth-shell/src/form.rs`（`Item::Chips(Vec<(String /*icon*/, String /*label*/)>)`）、`crates/berth-shell/src/nsh/mod.rs`（画 `Chips`；输入框容器按 `composer_style`：`Warp` 贴边 + 顶部细线、`Card` 圆角卡片 + 阴影 + 四周留 8pt、`Bare` 无框无线）
- Modify: `crates/berth-app/src/ask.rs:750-800`（`shell_form` 收 `chips` 与 `hints`）、`crates/berth-app/src/app.rs`（胶囊数据：目录 = pane cwd 末段、分支、改动数 = 现有 git 状态；失败条）
- Test: `crates/berth-app/src/ask.rs` tests、`crates/berth-shell/src/form.rs` tests

**Interfaces:**
- Produces: `pub fn shell_form(pane: &str, v: View, chips: &[(String, String)], hints: bool) -> Form`；`pub fn failure_shelf(exit: i32, command: &str) -> Form`（一行：「失败：exit N · 命令 · [交给 agent] ×」，按钮动作走现有 `CommandKey` 的「交给 agent」）。
- 失败条：上一条命令失败且输入框出现时显示在输入框上方；× 或下一条命令开始就收起；`composer_chips` 为空时不出胶囊行；`hints = false` 时不出按键提示行。

- [x] **Step 1: 失败测试**：`shell_form_has_chips_and_hints`（`chips` 两个 → items 第一项是 `Item::Chips` 且长度 2；`hints=false` → 没有提示行 Muted 文本）；`failure_shelf_names_exit_and_command`（`failure_shelf(1, "cargo test")` 文本含 `exit 1`、`cargo test`，有一个动作是交给 agent）。
- [x] **Step 2: 跑失败**。 - [ ] **Step 3: 实现**。 - [ ] **Step 4: 跑通过**。
- [x] **Step 5: 提交** `feat(term): 输入框三种样式、上下文胶囊、失败条`

### Task 7: 命令块三种外观、用时显示方式、agent 记号

**Files:**
- Modify: `crates/berth-render/src/batch.rs`（`BlockDecor` 加 `style: BlockLook`、`meta_always: bool`、`hovered: bool`、`agent: bool`；按样式画）
- Modify: `crates/berth-ui-model/src/model.rs`（`BlockSpan.agent: bool`；`#` 让 agent 写的命令原样执行时标记）、`crates/berth-ui-model/src/shell_input.rs`（`Output::Run { text, from_agent: bool }`）
- Modify: `crates/berth-app/src/app.rs:6221`（`block_decor` 传风格；悬停行 → `hovered`）
- Test: `crates/berth-render/tests/batch.rs`、`crates/berth-ui-model/src/shell_input.rs` tests

**Interfaces:**
- Produces: `pub enum BlockLook { Edge, Card, Line }`（render 侧，和 `BlocksStyle` 一一对应，app 里转换）。
- 画法：`Edge` = 现在的左边条 + 块间线；`Card` = 每块一层 `toward(bg, fg, 0.04)` 的底、上下各留半行、四角按 `radii().0`；`Line` = 只有块间 1px 线、无左边条。用时 / 退出码：`meta_always` 或 `hovered` 才画（失败的退出码始终画）。`agent` 时提示符行最左画「✦」（accent 色）。
- `from_agent`：`AskAgent` 回填后用户没改动就 `Send` → `true`；改过一个字就 `false`。

- [x] **Step 1: 失败测试**：`line_style_has_no_edge_bar`（`BlockLook::Line` 时 `KIND_SOLID` 实例里没有宽 2px 的竖条）；`card_style_paints_a_plate`（`Card` 比 `Edge` 多一个铺满块的实例）；`meta_only_on_hover_unless_always`（成功 3.2s 的块：`hovered=false, meta_always=false` 不画用时字形，`hovered=true` 画）；`agent_mark_glyph`（`agent=true` 多一个字形）；`run_from_agent_only_when_unchanged`（ShellInput：Fill 后直接 Send → `from_agent=true`；Fill 后 Typed 再 Send → `false`）。
- [x] **Step 2: 跑失败**。 - [ ] **Step 3: 实现**。 - [ ] **Step 4: 跑通过**（`cargo test -q -p berth-render --test batch -p berth-ui-model`）。
- [x] **Step 5: 提交** `feat(term): 命令块三种外观；用时悬停显示；agent 写的命令带 ✦`

### Task 8: 四套风格落地——染色毛玻璃、水墨晕染、字体、印章、分隔线

**Files:**
- Modify: `crates/berth-shell/src/nsh/appearance.rs:172`（`material()`：`look().form.material && 平台支持`；不再看「系统」主题）、`chrome.rs`（染色层；`Background::Wash` 层）
- Modify: `crates/berth-shell/src/nsh/native_controls.rs` / macOS 视效视图（染色层叠在 NSVisualEffectView 上）；Windows Mica 同理
- Create: `crates/berth-theme/src/wash.rs`（`pub fn wash_rgba(w: u32, h: u32, colors: &[Rgba], paper: Rgba, strength: f32, seed: u64) -> Vec<u8>`）
- Modify: `crates/berth-app/src/app.rs`（外观变了时生成 1024×640 的晕染 PNG 到运行目录 `wash-<hash>.png`，交给界面当背景图）
- Create: `crates/berth-shell/fonts/<OFL 字体>.ttf` + `packaging/about` 声明；注册字体（照现有字体加载路径）
- Modify: `crates/berth-shell/src/nsh/sidebar_view.rs`（`seal` 时侧栏底部画「泊」印章：1px `danger` 描边方框、宋体）；分隔线按 `separators`（`Rule` = 2px `fg` 线、`None` = 不画）；标题用 `heading_font`
- Test: `crates/berth-theme/src/wash.rs` tests、`appearance.rs` 的纯函数 tests

**Interfaces:**
- Produces: `pub fn tint_alpha(appearance: Appearance) -> f32`（浅色 0.6、深色 0.7）；`pub fn heading_family(form: &Form, os: Os) -> String`（`heading_font` 为空用 `ui_font`；值为 `"serif-cjk"` 时按 Global Constraints 的宋体回落链取第一个系统里有的）。
- 水墨：`wash_rgba` 在纸色上画 `colors.len().min(4)` 团色（锚点：左下 (0.15,0.85)、右上 (0.85,0.2)、可选中下、左上），每团半径 0.35–0.5（相对短边），边缘用 2 层值噪声扰动半径，再叠 0.03 强度的纸纹噪声；`strength` 乘色团不透明度。同输入同输出（`seed` 固定）。
- 透明面：`surface_opacity < 1` 时侧栏、内容区、终端背景（`term_bg`）的 alpha 取它，背景层透上来。

- [x] **Step 1: 失败测试**：`wash_is_deterministic_and_tinted`（同参数两次结果相等；左下角像素比纸色更接近 colors[0]）；`wash_strength_zero_is_paper`（`strength=0` 全图等于纸色 ±2）；`material_follows_the_style`（玻璃风格 + 「墨」配色 → `material()` 为真；锐利 → 假）；`heading_family_falls_back`（`"serif-cjk"` 在 macOS → `"Songti SC"`）。
- [x] **Step 2: 跑失败**。 - [ ] **Step 3: 实现**（选字体：OFL、≤300 KB、粗体可读，写进声明）。 - [ ] **Step 4: 跑通过**；`cargo deny check` 干净。
- [x] **Step 5: 提交** `feat(ui): 四套风格——染色毛玻璃、水墨晕染、个性标题字体、印章与粗线`

### Task 9: 右栏四个面板

**Files:**
- Create: `crates/berth-shell/src/nsh/rail_view.rs`（右栏容器、图标条、四个面板的视图）
- Modify: `crates/berth-shell/src/nsh/mod.rs`（`window_body` 放右栏；`RailState { open: Option<RailPanel>, width: f32 }` 每窗口；`SidebarAction::{RailToggle(RailPanel), RailOpenFile(String), RailOpenReview(String), RailOpenPort(u16), RailJumpPane(String)}`）
- Create: `crates/berth-app/src/rail.rs`（四个面板的数据：改动 = 审查窗口用的同一份 diff 摘要；文件 = 列目录；端口 = `SidebarRow.ports`；会话 = 收件箱 / agent 状态）
- Modify: `crates/berth-app/src/app.rs`（接线；宽度与开关记进窗口状态）
- Test: `crates/berth-app/src/rail.rs` tests

**Interfaces:**
- Produces: `pub fn list_dir(dir: &Path, show_ignored: bool, cap: usize) -> (Vec<FileEntry>, bool /*truncated*/)`，`pub struct FileEntry { pub name: String, pub dir: bool, pub depth: u8 }`（只列一层，展开时再列；隐藏 `.git`；`show_ignored=false` 时用 berth-git 现有的忽略判定）；`pub fn changes_rows(summary: &DiffSummary) -> Vec<ChangeRow>`（`ChangeRow { path, added, removed }`）；`RAIL_FILE_CAP: usize = 2000`。
- 远端窗口：文件面板走现有远端读目录请求（没有就显示「远端窗口暂不支持文件面板」，不报错）。

- [x] **Step 1: 失败测试**：`files_panel_caps_large_dirs`（临时目录 2100 个文件 → 2000 项、`truncated = true`）；`files_panel_hides_git_dir`；`changes_panel_outside_git`（非仓库目录 → 空列表 + 说明文字「这个目录不是 git 仓库」）；`ports_and_sessions_rows`（给两个端口、一个等回答 → 行数正确）。
- [x] **Step 2: 跑失败**。 - [ ] **Step 3: 实现**（图标：改动 = GitCompare、文件 = Folder、端口 = Server、会话 = Inbox；`rail_icons = Title` 放标题栏右边，`Edge` 放右栏自己的竖条；再点当前图标收起）。 - [ ] **Step 4: 跑通过**。
- [x] **Step 5: 提交** `feat(ui): 右栏——改动、文件、端口、会话`

### Task 10: 外观设置页重排、换风格规则、存为 / 导出 / 导入

**Files:**
- Modify: `crates/berth-app/src/appearance_page.rs`（整页重排）
- Modify: `crates/berth-shell/src/form.rs`（`Item::StyleCards { key, cards: Vec<StyleCard>, selected }`，`StyleCard { name, label, preview: StylePreview }`；`StylePreview` 是画缩略图需要的几项：radius、tabs_shape、composer_style、material、四个颜色）、`nsh/mod.rs`（用代码画缩略图）
- Modify: `crates/berth-app/src/app.rs`（换风格清覆盖 + 撤销提示；「用推荐配色」；存为 / 导出 / 导入的文件对话框）
- Modify: `crates/berth-client/src/config.rs`（`clear_style_overrides(cfg) -> Vec<(String, toml::Value)>`、`restore_overrides(Vec<…>)`）
- Test: `crates/berth-app/src/appearance_page.rs` tests、`config.rs` tests

**Interfaces:**
- Consumes: Task 1 `list_styles`、`style_text`、`find_style`；Task 3 `families()`、`list_themes`。
- Produces: 页面顺序：风格卡片 → 「用推荐配色」按钮 → 按家族分组的配色色板 → 自定义（折叠组：窗口与背景、造型、标签、侧栏、右栏、输入框、命令块、终端；每项和风格值不同时旁边「↺」）→「存为我的风格…」（勾选「连配色一起存」）、「导出…」、「导入…」、「全部恢复为风格默认」。
- 换风格：写 `style = 新名`，`clear_style_overrides` 删掉所有属于风格的覆盖键（Task 1 的 `节.键` 与旧键名都算；`theme`、`icon_follows_theme` 不算），返回删掉的；界面底部提示「已恢复为「X」的值 · 撤销」6 秒，撤销 = `restore_overrides`。

- [x] **Step 1: 失败测试**：`undo_restores_cleared_overrides`（配置含 `"shape.radius" = 12`、`sidebar_rows = ["dir"]`、`theme = "墨"` → 清掉两个、`theme` 还在；`restore` 后文本与原来一致，包括数组）；`page_groups_themes_by_family`（色板分组标题顺序 = `families()` 里有主题的那些）；`reset_marks_only_changed_keys`（只改了 `shape.radius` → 只有它旁边有 ↺）；`save_style_with_theme_writes_theme_key`。
- [x] **Step 2: 跑失败**。 - [ ] **Step 3: 实现**。 - [ ] **Step 4: 跑通过**（`cargo test -q -p berth-app -p berth-client`）。
- [x] **Step 5: 提交** `feat(ui): 外观页重排——风格卡片、配色家族、分组自定义、存为 / 导出 / 导入`

### Task 11: 现有功能核对、文档、收尾

**Files:**
- Modify: `docs/user/zh/*.md`、`docs/user/en/*.md`（外观一页：风格、配色家族、自定义、`berth style`；升级说明「界面布局换新了，设置 → 外观可以调回标签独立一条、关掉右栏」）
- Modify: `crates/berth-i18n/en.toml`（补齐）
- Test: 全量

- [x] **Step 1**：照 spec §6 清单逐项在代码里确认入口还在（侧栏新建 / 用命令新建 / 文件夹 / 设置、右键菜单、收件箱、远端分组、标签菜单与拖动、分屏、看改动、写长消息、命令块菜单与 ⌘↑↓、输入框四件、Chat / 浏览器 / 文件标签、设置各页、窗口透明度、减少动态效果、读屏标签）；缺的补上，结果写进 ledger。
- [x] **Step 2**：`cargo fmt --all --check && cargo clippy -q --workspace --all-targets -- -D warnings && cargo test -q --workspace`　Expected: 全过（已知偶发：term-core 吞吐、cli attach 计时）。
- [x] **Step 3**：`cargo test -q -p berth-i18n --test complete`、`cargo deny check`、`cargo metadata -q --format-version 1 --manifest-path fuzz/Cargo.toml` 过。
- [x] **Step 4**：提交 `docs: 外观——风格、配色家族、自定义与 berth style`；push；`gh workflow run ci --ref main -R jay-jasper/berth`。
