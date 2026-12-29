# 第 2 段：16 套风格 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 新增夜航、宣纸、素白、极光、新剪纸、玻璃拟态 6 套风格，现有 9 套按新规范重做，每套配自己的配色。选风格时带上配色；另加一套深色水滴。

**Architecture:**
- 选风格时带上配色：在 `resolve` 的回退顺序里加一层「风格的 `pairs_with`」。
- 四个新的风格值：`controls = compact`、`shape.depth`、`shape.decor`、`shape.gradient_buttons`。界面层按这些值画。
- 极光、玻璃拟态的光晕：用主题现有的 `[backdrop] kind = "gradient"` 加 `glows`，配合风格的 `surface_opacity`，不加新键。

**Tech Stack:** Rust、TOML、nsh 76eabc8。

**Spec:** `docs/superpowers/specs/2026-12-29-styles-round2-design.md`

## Global Constraints

- `glass()` 不改。新值在 `glass()` 里的默认值不能改变任何已有风格的解析结果。
- 原创主题要过 `originals_need_no_contrast_fixes`，靠推导调对比度的不算过。
- 区块之间低对比、无缝（memory: ui-seamless-low-contrast）。只有「锐利」可以高对比。
- 每条新文案都要有英文；`motion_on()` 为假时不做位移。
- 不用 osascript 操作用户的键盘或焦点。验收时只改独立实例的配置文件，然后截图。
- 每次提交前跑隐私检查：`git diff --cached | grep "^+" | grep -nE "/Users/[a-z]|li563"`。
- 全量检查：`bash /private/tmp/claude-502/s/082725191294/scratchpad/full.sh`。

## Review Focus

1. 用户写了 `style = "新剪纸"`、没写 theme，系统是深色：显示的是新剪纸的浅色配色，不是暮色，也不是系统深色（Task 1 测 `light_style_stays_light_in_dark`）。
2. 用户选了「玻璃」（配对是「系统」）：跟着系统深浅切换，运行中切换也跟（Task 1 测 `glass_style_follows_system`）。
3. 旧配置里的风格名（中文、英文、文件名 `sharp` / `flat`）都还能解析（Task 5 测 `every_old_name_resolves`）。
4. 16 套里不能有两套解析出相同的关键外观（Task 5 测 `styles_are_distinct`：圆角、材质、选中样式、弹窗材质、配对主题这五项组合两两不同）。
5. `shape.gradient_buttons` 在 nsh 画不出渐变的平台上退回纯色，不崩。

---

### Task 1: 选风格带上配色；深色水滴

**Files:**
- Modify: `crates/berth-theme/src/resolve.rs`（回退顺序、`default_look` 深色时用深色水滴）
- Create: `crates/berth-theme/themes/liquid-dark.toml`（name「深色水滴」/「Liquid Dark」，family「Berth 原创」，`appearance = "dark"`，`pairs_with_icon = "night"`，强调色和水滴同一个青绿色调，提亮到对比度合格）
- Modify: `crates/berth-theme/src/builtin.rs`（加进列表，`ORIGINAL` 加一项）
- Modify: `crates/berth-app/src/settings.rs`（`set_system` 判断「跟着系统」：配置写的是「系统」、默认外观、或者风格配对的主题是「系统」）

**Interfaces:**
- 回退顺序：写了的主题 → 风格带的主题（`StyleFile::theme`）→ 风格的 `pairs_with` → 默认外观的规则（浅色水滴 / 深色水滴）→ `DEFAULT_THEME`。
- `pub const LIQUID_DARK_THEME: &str = "深色水滴";`

- [ ] **Step 1: 写失败的测试**（resolve.rs）

```rust
#[test]
fn style_brings_paired_theme() {
    let cfg = AppearanceConfig { style: Some("锐利".into()), ..Default::default() };
    let r = resolve(&cfg, None, Os::MacOs).0;
    let pair = crate::style::find_style("锐利", None).unwrap().pairs_with.unwrap();
    assert_eq!(r.theme.name, pair);
}

#[test]
fn light_style_stays_light_in_dark() {
    let cfg = AppearanceConfig { style: Some("水墨".into()), system: Some(SystemLook { dark: true, ..Default::default() }), ..Default::default() };
    let r = resolve(&cfg, None, Os::MacOs).0;
    assert_eq!(Some(r.theme.name.clone()), crate::style::find_style("水墨", None).unwrap().pairs_with);
}
```

把 `default_theme_follows_system_dark` 改成断言 `"深色水滴"`。settings.rs 加 `glass_style_follows_system`：配置 `style = "玻璃"`，`set_system(dark)` 返回 true，主题是「系统」；把 `default_look_follows_system_dark` 也改成断言「深色水滴」。

- [ ] **Step 2:** `cargo test -q -p berth-theme && cargo test -q -p berth-app settings`。Expected：新测试 FAIL。
- [ ] **Step 3:** 实现。
- [ ] **Step 4:** 同一条命令再跑，Expected：全过。CLI 测试（`berth-cli` 的 `style` / `theme`）里写死的当前主题、风格名，按需要跟着改。
- [ ] **Step 5:** 提交 `feat: 选风格带上配对配色；新增深色水滴`。

### Task 2: 四个新的风格值

**Files:**
- Modify: `crates/berth-theme/src/form.rs`
  - `Controls::Compact`；
  - `pub enum Depth { Flat, Paper }`；
  - `Form.depth: Depth`、`Form.decor: String`（空，或者 `"chuanghua"`）、`Form.gradient_buttons: bool`；
  - 在 `glass()` 里的默认值：Flat、空、false。
- Modify: `crates/berth-theme/src/resolve.rs`（键 `shape.controls` 加 `compact`；新键 `shape.depth = "flat"|"paper"`、`shape.decor`、`shape.gradient_buttons`；`STYLE_ONLY` 和导出表都加上）
- Modify: `crates/berth-theme/src/metrics.rs`（Compact：按钮 22、行 22、输入框 24、`button_pad_x` 10、`button_min_w` 56）
- Modify: `crates/berth-app/src/appearance_page.rs`（三个新开关 / 选项，外加 controls 的「最紧」）
- Modify: `crates/berth-i18n/en.toml`

- [ ] **Step 1: 写失败的测试**：
  - resolve.rs 的 `new_style_keys_parse` 补上三个新键和 `compact`；
  - `old_styles_unchanged_by_new_keys` 补上 `depth == Flat && decor.is_empty() && !gradient_buttons`；
  - metrics.rs 加：

```rust
#[test]
fn compact_metrics() {
    let mut f = crate::form::glass();
    f.controls = crate::form::Controls::Compact;
    let m = for_form(Os::MacOs, &f);
    assert_eq!((m.button_height, m.sidebar_row, m.input_height, m.button_min_w), (22.0, 22.0, 24.0, 56.0));
}
```

- [ ] **Step 2:** `cargo test -q -p berth-theme`。Expected：编译失败。
- [ ] **Step 3:** 实现；`the_form_offers_every_value` 要过。
- [ ] **Step 4:** `cargo test -q -p berth-theme && cargo test -q -p berth-app && cargo test -q -p berth-i18n --test complete`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 风格新增最紧控件、纸片投影、窗花装饰、渐变按钮`。

### Task 3: 界面画新值

**Files:**
- Modify: `crates/berth-shell/src/nsh/dialog.rs`
  - `card()`：`Depth::Paper` 时阴影换成两层（贴近 `0 1 0` 用 10% 的 `shadow` 令牌，远一层 `0 6 16 -6` 用 25%），下面垫一层纸边（一个绝对定位、`translate_y(4)`、`bg.raised` 色的圆角块，放在卡片后面）；
  - `button()`：主按钮在 `gradient_buttons` 为真时用 `bg_linear_to_b` 从 accent 渐变到 accent2。
- Modify: `crates/berth-shell/src/nsh/sidebar_view.rs`：`Depth::Paper` 时选中行的阴影用同样的两层；侧栏和内容区之间用 3pt 的柔和投影代替分隔线。
- Modify: `crates/berth-shell/src/nsh/landing.rs`：`decor == "chuanghua"` 时，落地页右下角画一朵窗花，96pt，透明度 0.12，accent 色。
- Create: `crates/berth-shell/icons/chuanghua.svg`：原创的八瓣对称窗花，24 网格；用 `scripts/gen-icons.py` 重新生成，`Icon::Chuanghua` 跟着加上。

**Interfaces:**
- Produces：`pub(super) fn paper_shadow() -> Vec<BoxShadow>`（dialog.rs），侧栏和卡片共用。

- [ ] **Step 1: 写失败的测试**（dialog.rs）

```rust
#[test]
fn paper_shadow_has_two_layers() {
    assert_eq!(paper_shadow().len(), 2);
}
```

`every_icon_has_paths` 会覆盖 `Icon::Chuanghua`。

- [ ] **Step 2:** `cargo test -q -p berth-shell --lib paper_shadow`。Expected：FAIL。
- [ ] **Step 3:** 实现（`BoxShadow` 的字段照 nsh 76eabc8 的定义写）。
- [ ] **Step 4:** `cargo test -q -p berth-shell --lib && cargo build -q -p berth-app`。Expected：全过。
- [ ] **Step 5:** 提交 `feat: 画纸片投影、窗花、渐变主按钮`。

### Task 4: 6 套新风格与配色

**Files:**
- Create: `crates/berth-theme/styles/{night,xuan,plain,aurora,papercut,glassmorph}.toml`
- Create: `crates/berth-theme/themes/{night,xuan,plain,aurora,papercut,glassmorph}.toml`（family「Berth 风格」）
- Modify: `crates/berth-theme/src/style.rs`、`builtin.rs`（列表、计数、`ORIGINAL`）

各套的关键值（色值是起点，要过对比度测试、守低对比）：

| 风格 | 风格文件 | 配色要点 |
|---|---|---|
| 夜航 Night | radius 6；controls tight；Solid / Pop；row_style filled | 深色：底 #141517，字 #ECECEE，强调 #6E6FF3 |
| 宣纸 Xuan | radius 4；heading_font serif-cjk；row_style stripe；Solid / Pop | 底 #F3EEE4，字 #2A2520，强调 #A8412F |
| 素白 Plain | radius 6；shadow none；row_style filled；Solid / Pop | 底 #FFFFFF，字 #111111，强调 #111111（accent2 用 #5A5A60） |
| 极光 Aurora | radius 9；surface_opacity 0.55；Glass / Drop | 浅：底 #F3F1F8，强调 #7A5AF5；backdrop 渐变：粉 / 蓝两团淡光晕（alpha ≤ 0x40） |
| 新剪纸 Papercut | radius 10；depth paper；decor chuanghua；pills false；Solid / Pop | 底 #F6F1E9，侧栏 #EFE8DC，强调 #C8372D |
| 玻璃拟态 Glassmorph | radius 16；pills true；surface_opacity 0.32；Glass / Drop；gradient_buttons | 浅：底 #E0E7FF，强调 #6366F1，accent2 #8B5CF6；backdrop 三团饱和光晕（天蓝、紫、粉，alpha 0xA0） |

「Pop / 滑入」就用现有的 `dialog.motion = "pop"`，滑入不新加。

- [ ] **Step 1: 写失败的测试**（style.rs）

```rust
#[test]
fn round_two_styles_exist() {
    for n in ["夜航", "宣纸", "素白", "极光", "新剪纸", "玻璃拟态"] {
        let s = find_style(n, None).unwrap_or_else(|| panic!("{n}"));
        let pair = s.pairs_with.clone().unwrap();
        assert!(crate::find_builtin(&pair).is_some(), "{n}: {pair}");
    }
}
```

- [ ] **Step 2:** `cargo test -q -p berth-theme round_two`。Expected：FAIL。
- [ ] **Step 3:** 写 12 个文件，加进列表。
- [ ] **Step 4:** `cargo test -q -p berth-theme && cargo test -q -p berth-app && cargo test -q -p berth-cli`。Expected：全过（对比度测试过不了就调色值，不靠推导调）。
- [ ] **Step 5:** 提交 `feat: 新增夜航、宣纸、素白、极光、新剪纸、玻璃拟态六套风格`。

### Task 5: 9 套旧风格重做

**Files:**
- Modify: `crates/berth-theme/styles/{glass,ink-wash,paper,organic,floating,flat,modernist,sharp,compact}.toml`
- Create: 给没有自己配色、或者原来配的是能单独选的主题的风格，各新建一份配色：`themes/style-{paper,organic,floating,flat,modernist,sharp,compact,ink-wash}.toml`（family「Berth 风格」）。玻璃配「系统」，不变。

各套定位照 spec 的表。要点：
- **纸面**：行高 30，Solid，无边框，暖白；
- **圆润**：radius 16，pills；
- **浮起**：panels floating，Pop；
- **扁平**：radius 4，细线；
- **锐利**：radius 0，粗线，高对比（唯一例外）；
- **锐角**：radius 0，细线，柔和；
- **紧凑**：controls compact；
- **水墨**：保留晕染和印章，配色改成新的那份；
- **玻璃**：material true，配「系统」，controls tight。

- [ ] **Step 1: 写失败的测试**（style.rs）

```rust
#[test]
fn every_old_name_resolves() {
    for n in ["玻璃", "Glass", "glass", "水墨", "圆润", "锐利", "扁平", "flat", "浮起", "纸面", "锐角", "sharp", "紧凑"] {
        assert!(find_style(n, None).is_some(), "{n}");
    }
}

#[test]
fn styles_are_distinct() {
    let looks: Vec<_> = builtin_styles().iter().map(|s| {
        let f = resolve(&AppearanceConfig { style: Some(s.name.clone()), ..Default::default() }, None, Os::MacOs).0;
        (format!("{:?}", (f.form.radius as i32, f.form.material, f.form.row_style, f.form.dialog_look)), f.theme.name)
    }).collect();
    for (i, a) in looks.iter().enumerate() {
        for b in &looks[i + 1..] {
            assert_ne!(a, b);
        }
    }
}
```

- [ ] **Step 2:** `cargo test -q -p berth-theme -- every_old_name styles_are_distinct`。Expected：`styles_are_distinct` FAIL（现在好几套共用暮色和相同的形状）。
- [ ] **Step 3:** 改 9 个风格文件，新建配色文件。
- [ ] **Step 4:** `cargo test -q -p berth-theme && cargo test -q -p berth-app && cargo test -q -p berth-cli`。Expected：全过。`old_styles_unchanged_by_new_keys` 只断言「没写新键就等于默认值」：风格文件现在写了新键的，从它的列表里拿掉。
- [ ] **Step 5:** 提交 `feat: 九套旧风格按新规范重做，各配自己的配色`。

### Task 6: 验收

- [ ] **Step 1:** 跑 `full.sh`，推到 main，触发 CI，要全绿。
- [ ] **Step 2:** 重启独立测试实例要先征得用户同意。同意后，在实例里把 `appearance.style` 依次改成 16 套（只改实例的配置文件，app 自己会重读），每套截一张落地页，拼成一张总览图。
- [ ] **Step 3:** 自己先对照 spec 的表看一遍：哪两套分不出来就调。然后把总览图给用户看。
- [ ] **Step 4:** 派 opus 审查整个分支；严重和重要的修掉，次要的记进台账。
- [ ] **Step 5:** 等用户点头。
