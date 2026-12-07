# P0a 计划 3：渲染器与字体后端 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把 term-core 的 `RenderGrid` 画到 wgpu 纹理上：自研的字形图集、背景与字形实例化绘制、box drawing 的 CPU sprite，加三个平台的字体后端（CoreText 完整、DirectWrite 与 fontconfig + FreeType 最小），三平台 CI 上有像素级测试与金样比对；berth-app 的两栏改为显示真实的终端网格（本地回显，不接 PTY）。

**Architecture:** 渲染器不认识窗口（docs/05 第 2 节）：`Renderer::render(grid, target)` 只往计划 2 的 `FrameTarget` 里画。一帧是一条管线、一次 draw：先清成主题背景色，再按「背景矩形 → 字形矩形」的顺序画实例，每个实例是一个矩形（`rect` + 图集 `uv` + 颜色 + 种类），种类决定片元着色器取纯色、取灰度图集还是取彩色图集。网格到实例的转换（`batch`）是纯函数，字形来源抽象成 `GlyphLookup`，所以绝大部分逻辑不需要 GPU 就能测试。字体后端只负责发现、回退、度量与光栅化；P0a 不做塑形（每格取字素簇的第一个码点）。

**Tech Stack:** Rust 1.100.0（edition 2024）；wgpu 29；bytemuck 1（实例与 uniform 的字节视图）；objc2-core-text / -core-graphics / -core-foundation 0.3.2（CoreText）；windows 0.62 + windows-core 0.62（DirectWrite）；fontconfig 0.11 + yeslogic-fontconfig-sys 6 + freetype-rs 0.38（Linux）；png 0.18（只作 dev-dependency，读写金样）。

**Spec:** [docs/superpowers/specs/2026-12-06-berth-plan-and-p0a-spike-design.md](../specs/2026-12-06-berth-plan-and-p0a-spike-design.md)（下称「规格」）第 2.3、2.4（`FontBackend` 一行）、2.5（M2「文字管线」）、2.7（渲染金样）节。设计依据：[docs/05](../../05-renderer.md) 第 2–6 节。执行者需要同时读规格与本计划。

**依据的原型（2026-12-07，macOS）：**
- CoreText（`objc2-core-text` 0.3.2）：Menlo 28 px 的度量为 ascent 25.99、descent 6.60、leading 0、M 的 advance 16.86，格子 17×33；粗体用 `copy_with_symbolic_traits` 可得；`中` 经 `for_string` 回退到 PingFang SC，`😀` 回退到 Apple Color Emoji。灰度位图用 `CGBitmapContextCreate`（DeviceGray、8 bpc、`CGImageAlphaInfo::None`）画白字得到，内存首行是位图顶行；彩色字形用 DeviceRGB + `PremultipliedLast`。
- 渲染管线：本计划 Task 5 的 WGSL 与管线配置在 Metal 上实际渲染、回读，纯色矩形与灰度字形的像素值与预期完全一致。
- DirectWrite：调研 agent 写的完整调用路径已对 `windows` 0.62.2 做过 `cargo check --target x86_64-pc-windows-msvc`（未运行）。
- fontconfig + FreeType：调研 agent 的原型在 macOS（Homebrew 的 freetype 2.15、fontconfig 2.18）上编译运行通过；Ubuntu 24.04 上未运行。

**与其他计划的关系：** 依赖计划 1 Task 1–4（term-core，已完成）与计划 2 Task 2–4（`GpuContext`、`FrameSink` / `FrameTarget`、`Readback`、berth-app 的两栏 spike，已完成）。计划 4 在此基础上接输入法、`berth-pty` 与 macOS 验收清单。

## Global Constraints

- 工具链 `1.100.0`，edition 2024；每个新 crate `publish.workspace = true`、`[lints] workspace = true`；新增的 workspace 依赖由第一个用到它的 Task 追加（没人用的 workspace 依赖会触发 cargo 警告）。
- 依赖边界（docs/05 开头、ADR-0002）：渲染器、图集、shader、box drawing 全部自研；只允许图形与系统 API 的薄封装和字体 API。不得引入 cosmic-text、font-kit、fontdue、swash、glyphon、wgpu_glyph 一类文字栈；`deny.toml` 的禁止清单不变。`png` 只出现在 `[dev-dependencies]`。
- `berth-render` 只依赖 term-core 的 `RenderGrid` / `RenderCell` / `Color` / `CellWidth` 访问器（规格 2.3），不依赖 term-core 的其他类型。
- 字体后端 crate 依赖 `berth-render`（取 `FontBackend` trait），不反向依赖；每个字体 crate 只在自己的平台编译实现，其他平台只是一个空 crate，**测试在其他平台上编译为空**。
- 只做灰度抗锯齿（R8 图集）；彩色 emoji 走 RGBA8 图集（docs/05 第 4 节）。不做亚像素抗锯齿。
- 所有颜色在 CPU 侧都是 sRGB 编码的 `[u8; 4]`；目标纹理是 `*Srgb` 格式时由 shader 解码到线性再输出，保证同一颜色在 macOS 的 `Bgra8UnormSrgb` 交换链与 Linux 的 `Rgba8Unorm` 回读纹理上得到相同的字节。
- CI 只手动触发：`gh workflow run ci --ref <分支>`；合并前手动跑一次且三平台全绿。提交信息用 conventional commits。
- 标注「未在 Windows / Linux 上运行，以 CI 为准」的步骤按调研结果写成；CI 结果不符时先看排查说明再改代码，不改测试意图。依赖库签名以锁定版本的源码为准。

## Review Focus

规格隐含、但各 Task 的测试最容易漏掉的五类情形（从最可能起）；每条都已在负责它的 Task 里加了测试：

1. **字形在任何字体里都找不到**（私用区字符、未分配码点、虚拟机里缺 CJK 字体）：预期该格只画背景、不画字形，不 panic，不反复重试光栅化。→ Task 4 `missing_glyph_draws_background_only`，Task 5 `unknown_char_renders_nothing`。
2. **图集写满**（大字号、成百上千个 CJK 字形）：预期清空图集后重建本帧，不 panic、不丢字。→ Task 5 `atlas_overflow_rebuilds_and_still_draws`（用 64×64 的小图集）。
3. **缩放变化**（Retina ↔ 1x 外接屏、Linux 分数缩放）：预期按新像素尺寸重新解析字体，格子尺寸随之变化，终端的行列数随之更新。→ Task 5 `scale_change_rescales_cells`，Task 9 `grid_size_*`。
4. **目标像素尺寸不是格子的整数倍、或小于一个格子**：预期行列数向下取整且至少 1×1，多出来的像素是背景色，不越界。→ Task 5 `grid_size_floors_and_is_at_least_one`、`partial_cells_are_background`。
5. **sRGB 与线性目标格式**：预期同一颜色在两种目标上读回的字节相同（±1）。→ Task 5 `srgb_target_matches_linear_target`。

---

## 文件结构

```text
crates/berth-render/
  Cargo.toml                      # 追加 bytemuck、term-core；dev: png（Task 8）
  src/lib.rs                      # 追加模块导出
  src/font.rs                     # FontBackend trait 与类型（Task 1）
  src/testing.rs                  # TestFont：可预测的合成字体，供测试（Task 1）
  src/palette.rs                  # Theme 与颜色解析（Task 2）
  src/atlas.rs                    # ShelfPacker（Task 2）、GlyphAtlas（Task 5）
  src/sprite.rs                   # box drawing 与块元素的 CPU sprite（Task 3）
  src/batch.rs                    # Instance、GlyphLookup、build_instances（Task 4）
  src/renderer.rs                 # Renderer：管线、图集上传、绘制（Task 5）
  src/shader.wgsl                 # 实例化着色器（Task 5）
  tests/font.rs tests/palette.rs tests/atlas.rs tests/sprite.rs tests/batch.rs tests/renderer.rs
crates/berth-font-coretext/       # macOS：完整实现（Task 6）
  Cargo.toml src/lib.rs src/backend.rs tests/coretext.rs
crates/berth-font-directwrite/    # Windows：最小实现（Task 7）
  Cargo.toml src/lib.rs src/backend.rs tests/directwrite.rs
crates/berth-font-fontconfig/     # Linux：最小实现（Task 8）
  Cargo.toml src/lib.rs src/backend.rs tests/fontconfig.rs
crates/berth-app/
  src/fonts.rs                    # 按平台选字体后端（Task 9）
  src/input.rs                    # berth_shell::KeyInput → term_core::keys::KeyEvent（Task 9）
  src/spike.rs                    # 两栏改为渲染终端网格（Task 9）
  tests/input.rs tests/golden.rs  # 键位转换；三平台金样（Task 9、10）
  tests/golden/{macos,windows,linux}.png
.github/workflows/ci.yml          # Linux 字体包；金样失败时上传实际图（Task 8、10）
```

---

### Task 1: `FontBackend` trait 与测试字体

**Files:**
- Create: `crates/berth-render/src/font.rs`、`crates/berth-render/src/testing.rs`
- Modify: `crates/berth-render/src/lib.rs`
- Test: `crates/berth-render/tests/font.rs`

**Interfaces:**
- Consumes: 无
- Produces（后续所有 Task 依赖）：
  ```rust
  // berth_render::font
  #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub struct FontId(pub u32);
  #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum FontStyle { Regular, Bold }
  #[derive(Clone, Debug, PartialEq)] pub struct FontQuery { pub families: Vec<String>, pub size_px: f32 }
  /// 像素单位；descent 为正，从基线向下。
  #[derive(Clone, Copy, Debug, PartialEq)] pub struct FontMetrics { pub ascent: f32, pub descent: f32, pub leading: f32, pub advance: f32 }
  #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct CellMetrics { pub width: u32, pub height: u32, pub baseline: u32 }
  impl FontMetrics { pub fn cell(&self) -> CellMetrics }
  #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub struct GlyphId { pub font: FontId, pub index: u32 }
  #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum GlyphFormat { Gray, Color }
  /// `left`：位图左缘相对笔位置的水平偏移；`top`：基线到位图顶行的距离（向上为正）；行从上到下。
  /// `Gray` 每像素 1 字节覆盖率；`Color` 每像素 RGBA8（预乘、sRGB 编码）。
  #[derive(Clone, Debug, PartialEq, Eq)] pub struct RasterGlyph { pub width: u32, pub height: u32, pub left: i32, pub top: i32, pub format: GlyphFormat, pub pixels: Vec<u8> }
  #[derive(Debug, thiserror::Error)] pub enum FontError {
      #[error("no font found for {0}")] NotFound(String),
      #[error("rasterize: {0}")] Raster(String),
  }
  pub trait FontBackend {
      /// 主字体（常规体）：按 `families` 依次找第一个存在的；`size_px` 已乘过显示缩放。
      fn resolve(&mut self, query: &FontQuery) -> Result<FontId, FontError>;
      /// 同一字号的粗体；没有粗体时返回 `base` 自己。
      fn styled(&mut self, base: FontId, style: FontStyle) -> FontId;
      fn metrics(&self, font: FontId) -> FontMetrics;
      /// 0 号字形（.notdef）视为没有，返回 None。
      fn glyph_index(&mut self, font: FontId, c: char) -> Option<u32>;
      /// 同字号、包含 `c` 的回退字体；返回的字体保证 `glyph_index(.., c)` 为 Some。
      fn fallback_for(&mut self, base: FontId, c: char) -> Option<FontId>;
      fn rasterize(&mut self, glyph: GlyphId) -> Result<RasterGlyph, FontError>;
  }
  // berth_render::testing
  pub struct TestFont { /* 见 Step 3 */ }
  impl TestFont { pub fn new() -> TestFont }
  impl FontBackend for TestFont
  ```
- 与设计文档的差异（docs/05 第 4 节，spike-report 决定 S5 形态）：
  - 不做塑形（没有 `font_bytes`，不用 rustybuzz）：每格取字素簇的第一个码点查字形；组合符号、ZWJ 序列只画第一个码点，连字不做。塑形在 S5
  - 字号放进 `FontId`（每个 `FontId` 是「某字体 × 某像素字号」），所以 `metrics` 与 `rasterize` 不再带字号参数；缩放变化时重新 `resolve`
  - trait 不要求 `Send`：渲染与字体都在 UI 线程上（FreeType 的 `Face` 本身是 `!Send`）
  - 新增 `styled` 与 `glyph_index`：docs/05 的 `FontQuery` / `GlyphRequest` 把它们隐含在参数里，P0a 拆成显式方法便于测试

- [ ] **Step 1: 写失败的测试**

`crates/berth-render/tests/font.rs`：

```rust
use berth_render::font::{CellMetrics, FontBackend, FontMetrics, FontQuery, FontStyle, GlyphFormat, GlyphId};
use berth_render::testing::TestFont;

fn query(px: f32) -> FontQuery {
    FontQuery { families: vec!["Test Mono".into()], size_px: px }
}

#[test]
fn cell_rounds_up_and_puts_baseline_at_ceil_ascent() {
    let m = FontMetrics { ascent: 25.99, descent: 6.6, leading: 0.0, advance: 16.86 };
    assert_eq!(m.cell(), CellMetrics { width: 17, height: 33, baseline: 26 });
    let tiny = FontMetrics { ascent: 0.0, descent: 0.0, leading: 0.0, advance: 0.0 };
    assert_eq!(tiny.cell(), CellMetrics { width: 1, height: 1, baseline: 0 });
}

#[test]
fn test_font_scales_with_size() {
    let mut f = TestFont::new();
    let a = f.resolve(&query(16.0)).unwrap();
    let b = f.resolve(&query(32.0)).unwrap();
    assert_eq!(f.metrics(a).cell(), CellMetrics { width: 8, height: 16, baseline: 12 });
    assert_eq!(f.metrics(b).cell(), CellMetrics { width: 16, height: 32, baseline: 24 });
}

#[test]
fn test_font_unknown_family_is_not_found() {
    let mut f = TestFont::new();
    assert!(f.resolve(&FontQuery { families: vec!["Nope".into()], size_px: 16.0 }).is_err());
}

#[test]
fn test_font_covers_ascii_and_falls_back_for_cjk_and_emoji() {
    let mut f = TestFont::new();
    let base = f.resolve(&query(16.0)).unwrap();
    assert!(f.glyph_index(base, 'A').is_some());
    assert_eq!(f.glyph_index(base, '中'), None);
    let cjk = f.fallback_for(base, '中').expect("cjk fallback");
    assert_ne!(cjk, base);
    assert!(f.glyph_index(cjk, '中').is_some());
    let emoji = f.fallback_for(base, '😀').expect("emoji fallback");
    assert!(f.glyph_index(emoji, '😀').is_some());
    assert_eq!(f.fallback_for(base, '\u{E000}'), None);
}

#[test]
fn test_font_rasterizes_predictable_rectangles() {
    let mut f = TestFont::new();
    let base = f.resolve(&query(16.0)).unwrap();
    let a = f.glyph_index(base, 'A').unwrap();
    let g = f.rasterize(GlyphId { font: base, index: a }).unwrap();
    assert_eq!((g.width, g.height, g.left, g.top, g.format), (6, 10, 1, 10, GlyphFormat::Gray));
    assert!(g.pixels.iter().all(|&p| p == 255));
    let bold = f.styled(base, FontStyle::Bold);
    let gb = f.rasterize(GlyphId { font: bold, index: f.glyph_index(bold, 'A').unwrap() }).unwrap();
    assert_eq!((gb.width, gb.height), (8, 10));
    let emoji = f.fallback_for(base, '😀').unwrap();
    let ge = f.rasterize(GlyphId { font: emoji, index: f.glyph_index(emoji, '😀').unwrap() }).unwrap();
    assert_eq!((ge.width, ge.height, ge.format), (14, 12, GlyphFormat::Color));
    assert_eq!(&ge.pixels[..4], &[200, 0, 0, 255]);
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p berth-render --test font`
Expected: 编译失败，`unresolved import berth_render::font`。

- [ ] **Step 3: 实现 `font.rs` 与 `testing.rs`**

`FontMetrics::cell`：`width = max(1, ceil(advance))`，`height = max(1, ceil(ascent + descent + leading))`，`baseline = ceil(ascent)`。

`TestFont`（全部是整数，便于精确断言；所有尺寸按 `s = size_px / 16` 缩放并四舍五入）：
- 只认 family `"Test Mono"`；每次 `resolve` 新建一个 `FontId`（主字体），另外为它登记三个派生字体：粗体、CJK 回退、emoji 回退（`FontId` 从 1 开始递增分配）。
- 度量（16 px 时）：主字体与粗体 `ascent 12, descent 4, leading 0, advance 8`；CJK 回退与 emoji 回退同上（回退字体用主字体的格子）。
- 字形覆盖：主字体与粗体覆盖 `' '..='~'`，字形号 = 码点；CJK 回退只覆盖 `'中'`（字形号 1）；emoji 回退只覆盖 `'😀'`（字形号 1）；其余字符没有任何字体覆盖。
- 光栅（16 px 时）：主字体 ASCII → 灰度 `6×10, left 1, top 10`，全 255；空格 → `0×0`；粗体 ASCII → `8×10, left 0, top 10`；`中` → 灰度 `14×12, left 1, top 11`；`😀` → 彩色 `14×12, left 1, top 11`，每像素 `[200, 0, 0, 255]`。

`lib.rs` 追加 `pub mod font; pub mod testing;`；`berth-render/Cargo.toml` 不需要新依赖。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p berth-render --test font`
Expected: 5 个测试 PASS。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-render
git commit -m "feat(render): FontBackend trait 与测试字体"
```

---

### Task 2: 主题颜色与图集装箱

**Files:**
- Create: `crates/berth-render/src/palette.rs`、`crates/berth-render/src/atlas.rs`
- Modify: `crates/berth-render/Cargo.toml`（追加 `term-core = { path = "../term-core" }`）、`src/lib.rs`
- Test: `crates/berth-render/tests/palette.rs`、`crates/berth-render/tests/atlas.rs`

**Interfaces:**
- Consumes: `term_core::Color`
- Produces：
  ```rust
  // berth_render::palette
  pub type Rgba8 = [u8; 4];
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct Theme { pub fg: Rgba8, pub bg: Rgba8, pub cursor: Rgba8, pub ansi: [Rgba8; 16] }
  impl Default for Theme { /* 见 Step 3 */ }
  /// `fg` 为 true 时 `Color::Default` 解析成前景色，否则成背景色。
  pub fn resolve(theme: &Theme, color: term_core::Color, fg: bool) -> Rgba8;
  // berth_render::atlas
  pub struct ShelfPacker { /* width, height, shelves */ }
  impl ShelfPacker {
      pub fn new(width: u32, height: u32) -> ShelfPacker;
      /// 放一个 w×h 的矩形（四周各留 1 像素间隙）；返回左上角。放不下返回 None。
      pub fn insert(&mut self, w: u32, h: u32) -> Option<(u32, u32)>;
      pub fn clear(&mut self);
  }
  ```

- [ ] **Step 1: 写失败的测试**

`crates/berth-render/tests/palette.rs`：

```rust
use berth_render::palette::{Theme, resolve};
use term_core::Color;

#[test]
fn defaults_resolve_to_theme_fg_and_bg() {
    let t = Theme::default();
    assert_eq!(resolve(&t, Color::Default, true), t.fg);
    assert_eq!(resolve(&t, Color::Default, false), t.bg);
}

#[test]
fn first_sixteen_come_from_the_theme() {
    let t = Theme::default();
    for i in 0..16u8 {
        assert_eq!(resolve(&t, Color::Indexed(i), true), t.ansi[i as usize]);
    }
}

#[test]
fn xterm_color_cube_and_gray_ramp() {
    let t = Theme::default();
    assert_eq!(resolve(&t, Color::Indexed(16), true), [0, 0, 0, 255]);
    assert_eq!(resolve(&t, Color::Indexed(21), true), [0, 0, 255, 255]);
    assert_eq!(resolve(&t, Color::Indexed(196), true), [255, 0, 0, 255]);
    assert_eq!(resolve(&t, Color::Indexed(110), true), [135, 175, 215, 255]);
    assert_eq!(resolve(&t, Color::Indexed(232), true), [8, 8, 8, 255]);
    assert_eq!(resolve(&t, Color::Indexed(255), true), [238, 238, 238, 255]);
}

#[test]
fn rgb_passes_through() {
    let t = Theme::default();
    assert_eq!(resolve(&t, Color::Rgb(1, 2, 3), false), [1, 2, 3, 255]);
}
```

`crates/berth-render/tests/atlas.rs`：

```rust
use berth_render::atlas::ShelfPacker;

#[test]
fn packs_along_a_shelf_with_one_pixel_gaps() {
    let mut p = ShelfPacker::new(32, 32);
    assert_eq!(p.insert(10, 8), Some((1, 1)));
    assert_eq!(p.insert(10, 6), Some((12, 1)));
}

#[test]
fn opens_a_new_shelf_when_the_row_is_full() {
    let mut p = ShelfPacker::new(32, 32);
    assert_eq!(p.insert(20, 8), Some((1, 1)));
    assert_eq!(p.insert(20, 8), Some((1, 10)));
}

#[test]
fn reuses_a_shelf_that_is_tall_enough() {
    let mut p = ShelfPacker::new(64, 64);
    assert_eq!(p.insert(10, 12), Some((1, 1)));
    assert_eq!(p.insert(50, 4), Some((1, 14)));
    assert_eq!(p.insert(10, 10), Some((12, 1)));
}

#[test]
fn rejects_what_does_not_fit_and_clear_resets() {
    let mut p = ShelfPacker::new(16, 16);
    assert_eq!(p.insert(15, 4), None);
    assert_eq!(p.insert(14, 14), Some((1, 1)));
    assert_eq!(p.insert(2, 2), None);
    p.clear();
    assert_eq!(p.insert(14, 14), Some((1, 1)));
}

#[test]
fn zero_sized_rects_take_no_space() {
    let mut p = ShelfPacker::new(16, 16);
    assert_eq!(p.insert(0, 0), Some((0, 0)));
    assert_eq!(p.insert(14, 14), Some((1, 1)));
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p berth-render --test palette --test atlas`
Expected: 编译失败（模块不存在）。

- [ ] **Step 3: 实现**

`Theme::default()`：`fg [0xd8, 0xd8, 0xd8, 255]`、`bg [0x1e, 0x1e, 0x1e, 255]`、`cursor [0xe0, 0xa0, 0x30, 255]`；`ansi` 依次为 xterm 的 16 色：`000000, cd0000, 00cd00, cdcd00, 0000ee, cd00cd, 00cdcd, e5e5e5, 7f7f7f, ff0000, 00ff00, ffff00, 5c5cff, ff00ff, 00ffff, ffffff`（alpha 255）。

`resolve`：`Indexed(16..=231)`：`i = n - 16`，`r = i / 36, g = (i / 6) % 6, b = i % 6`，分量 `v == 0 ? 0 : 55 + 40 * v`；`Indexed(232..=255)`：`8 + 10 * (n - 232)`。

`ShelfPacker`：间隙 1 像素（放置位置 = 架子游标 + 1，占用宽 `w + 1`，架子高 `h + 1`，第一个架子从 y = 0 开始、第一个矩形从 x = 0 开始，所以首个矩形落在 (1, 1)）。插入时先找第一个「高度够、剩余宽度够」的已有架子（按创建顺序）；没有就在最下面开新架子（高度 = 这次的 `h + 1`）；新架子超出底边则返回 None。`w == 0 || h == 0` 直接返回 `Some((0, 0))`。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p berth-render --test palette --test atlas`
Expected: palette 4 个、atlas 5 个 PASS。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-render Cargo.lock
git commit -m "feat(render): 主题颜色解析与图集装箱"
```

---

### Task 3: box drawing 与块元素的 CPU sprite

**Files:**
- Create: `crates/berth-render/src/sprite.rs`
- Modify: `crates/berth-render/src/lib.rs`
- Test: `crates/berth-render/tests/sprite.rs`

**Interfaces:**
- Consumes: Task 1 的 `CellMetrics`、`RasterGlyph`、`GlyphFormat`
- Produces: `pub fn sprite(c: char, cell: CellMetrics) -> Option<RasterGlyph>`：返回覆盖整格的灰度位图（`width = cell.width`、`height = cell.height`、`left = 0`、`top = cell.baseline as i32`，放在格子原点），不认识的字符返回 `None`（交给字体）。
- 覆盖范围（P0a）：
  - 线段：`─ ━ │ ┃ ┌ ┐ └ ┘ ├ ┤ ┬ ┴ ┼ ┏ ┓ ┗ ┛ ┣ ┫ ┳ ┻ ╋`；圆角 `╭ ╮ ╯ ╰` 按对应的直角画（近似）
  - 块元素：`█ ▀ ▄ ▌ ▐`
- 与设计文档的差异：docs/05 第 5 节的首版方案就是 CPU sprite；P0a 只覆盖上面这些，其余（双线、虚线、斜线、阴影、盲文、Legacy Computing）走字体，留到 S5
- 理由：字体里的 box drawing 字形在格子之间常有缝隙或错位，终端的表格与边框靠 sprite 才能严丝合缝

- [ ] **Step 1: 写失败的测试**

`crates/berth-render/tests/sprite.rs`：

```rust
use berth_render::font::{CellMetrics, GlyphFormat};
use berth_render::sprite::sprite;

const CELL: CellMetrics = CellMetrics { width: 10, height: 20, baseline: 15 };

fn at(g: &berth_render::font::RasterGlyph, x: u32, y: u32) -> u8 {
    g.pixels[(y * g.width + x) as usize]
}

#[test]
fn sprites_cover_the_whole_cell_at_its_origin() {
    let g = sprite('─', CELL).unwrap();
    assert_eq!((g.width, g.height, g.left, g.top, g.format), (10, 20, 0, 15, GlyphFormat::Gray));
}

#[test]
fn light_horizontal_spans_the_full_width_through_the_middle() {
    let g = sprite('─', CELL).unwrap();
    for x in 0..10 {
        assert_eq!(at(&g, x, 10), 255, "x={x}");
    }
    assert_eq!(at(&g, 5, 0), 0);
    assert_eq!(at(&g, 5, 19), 0);
}

#[test]
fn light_vertical_spans_the_full_height_through_the_middle() {
    let g = sprite('│', CELL).unwrap();
    for y in 0..20 {
        assert_eq!(at(&g, 5, y), 255, "y={y}");
    }
    assert_eq!(at(&g, 0, 10), 0);
}

#[test]
fn heavy_is_thicker_than_light() {
    let ink = |c| sprite(c, CELL).unwrap().pixels.iter().filter(|&&p| p == 255).count();
    assert!(ink('━') > ink('─'));
    assert!(ink('┃') > ink('│'));
}

#[test]
fn corner_has_only_the_arms_it_names() {
    let g = sprite('┌', CELL).unwrap();
    assert_eq!(at(&g, 9, 10), 255, "right arm");
    assert_eq!(at(&g, 5, 19), 255, "down arm");
    assert_eq!(at(&g, 0, 10), 0, "no left arm");
    assert_eq!(at(&g, 5, 0), 0, "no up arm");
}

#[test]
fn cross_has_all_four_arms() {
    let g = sprite('┼', CELL).unwrap();
    for (x, y) in [(0, 10), (9, 10), (5, 0), (5, 19)] {
        assert_eq!(at(&g, x, y), 255, "({x},{y})");
    }
}

#[test]
fn rounded_corners_are_drawn_as_square_ones() {
    assert_eq!(sprite('╭', CELL), sprite('┌', CELL));
}

#[test]
fn blocks() {
    assert!(sprite('█', CELL).unwrap().pixels.iter().all(|&p| p == 255));
    let upper = sprite('▀', CELL).unwrap();
    assert_eq!(at(&upper, 3, 0), 255);
    assert_eq!(at(&upper, 3, 9), 255);
    assert_eq!(at(&upper, 3, 10), 0);
    let lower = sprite('▄', CELL).unwrap();
    assert_eq!(at(&lower, 3, 9), 0);
    assert_eq!(at(&lower, 3, 10), 255);
    let left = sprite('▌', CELL).unwrap();
    assert_eq!(at(&left, 4, 7), 255);
    assert_eq!(at(&left, 5, 7), 0);
    let right = sprite('▐', CELL).unwrap();
    assert_eq!(at(&right, 4, 7), 0);
    assert_eq!(at(&right, 5, 7), 255);
}

#[test]
fn other_characters_are_left_to_the_font() {
    assert_eq!(sprite('A', CELL), None);
    assert_eq!(sprite('═', CELL), None);
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p berth-render --test sprite`
Expected: 编译失败（模块不存在）。

- [ ] **Step 3: 实现**

线段字符用一张表映射到四个方向的粗细 `(left, right, up, down)`，每项 0（无）、1（细）、2（粗）。笔画粗细：`light = max(1, round(cell.width / 8))`，`heavy = 2 * light`。水平笔画的纵向范围是以 `cell.height / 2` 为中心、厚度为该方向粗细的行带（`y0 = cell.height / 2 - t / 2`）；竖直笔画同理以 `cell.width / 2` 为中心。某方向有臂时，从格子中心画到该方向的边缘（含中心带），这样相邻格子的笔画首尾相接。块元素：上半 `y < cell.height / 2`、下半 `y >= cell.height / 2`、左半 `x < cell.width / 2`、右半 `x >= cell.width / 2`。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p berth-render --test sprite`
Expected: 9 个测试 PASS。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-render
git commit -m "feat(render): box drawing 与块元素的 CPU sprite"
```

---

### Task 4: 网格到实例的转换（`batch`）

**Files:**
- Create: `crates/berth-render/src/batch.rs`
- Modify: `crates/berth-render/Cargo.toml`（追加 workspace 依赖 `bytemuck = { version = "1", features = ["derive"] }`）、`src/lib.rs`
- Test: `crates/berth-render/tests/batch.rs`

**Interfaces:**
- Consumes: `term_core::{RenderGrid, RenderCell, CellWidth}`；Task 1 的 `CellMetrics`、`FontStyle`；Task 2 的 `Theme`、`resolve`
- Produces（Task 5 依赖）：
  ```rust
  pub const KIND_SOLID: u32 = 0;
  pub const KIND_GRAY: u32 = 1;
  pub const KIND_COLOR: u32 = 2;
  /// 着色器的实例：像素矩形 (x, y, w, h)、图集纹素矩形 (x0, y0, x1, y1)、sRGB 颜色、种类。
  #[repr(C)]
  #[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
  pub struct Instance { pub rect: [f32; 4], pub uv: [f32; 4], pub color: [u8; 4], pub kind: u32 }
  /// 已放进图集的字形：纹素矩形与相对笔位置 / 基线的偏移。
  #[derive(Clone, Copy, Debug, PartialEq)]
  pub struct PlacedGlyph { pub uv: [f32; 4], pub left: i32, pub top: i32, pub width: u32, pub height: u32, pub color: bool }
  pub trait GlyphLookup {
      /// `text` 是一格的字素簇；返回 None 表示这一格不画字形。
      fn lookup(&mut self, text: &str, style: FontStyle) -> Option<PlacedGlyph>;
  }
  /// 把网格转成实例，追加到 `out`：先全部背景矩形，再全部字形矩形。
  pub fn build_instances(grid: &RenderGrid, cell: CellMetrics, theme: &Theme, glyphs: &mut dyn GlyphLookup, out: &mut Vec<Instance>);
  ```
- 规则：
  - 每格的前景 / 背景先按 `Theme` 解析；`inverse` 时两者互换。
  - 背景：解析后的背景色不等于 `theme.bg` 的格子生成一个 `KIND_SOLID` 矩形；宽字符头占两格宽，尾（`WideTail`）整格跳过（背景与字形都由头负责）。
  - 光标：`grid.cursor` 所在格（是宽字符尾时归到头）生成一个 `theme.cursor` 颜色的 `KIND_SOLID`（排在背景之后），该格字形的颜色改为 `theme.bg`。
  - 字形：`text()` 为空或只有空格的格子不画；其余调用 `lookup(text, bold ? Bold : Regular)`，得到的矩形是 `(x·cw + left, y·ch + baseline − top, width, height)`，种类 `KIND_COLOR`（`color` 为真）或 `KIND_GRAY`，颜色是前景色。

- [ ] **Step 1: 写失败的测试**

`crates/berth-render/tests/batch.rs`：

```rust
use berth_render::batch::{GlyphLookup, Instance, KIND_COLOR, KIND_GRAY, KIND_SOLID, PlacedGlyph, build_instances};
use berth_render::font::{CellMetrics, FontStyle};
use berth_render::palette::Theme;
use term_core::{TermEngine, Terminal};

const CELL: CellMetrics = CellMetrics { width: 8, height: 16, baseline: 12 };

/// 每个非空格的字形都是 6×10、left 1、top 10；'X' 视为找不到；'E' 是彩色。
#[derive(Default)]
struct Fake {
    calls: Vec<(String, FontStyle)>,
}

impl GlyphLookup for Fake {
    fn lookup(&mut self, text: &str, style: FontStyle) -> Option<PlacedGlyph> {
        self.calls.push((text.to_owned(), style));
        if text == "X" {
            return None;
        }
        Some(PlacedGlyph { uv: [0.0, 0.0, 6.0, 10.0], left: 1, top: 10, width: 6, height: 10, color: text == "E" })
    }
}

fn grid(bytes: &[u8], cols: u16, rows: u16) -> term_core::RenderGrid {
    let mut t = Terminal::new(cols, rows);
    let mut ev = Vec::new();
    t.feed(bytes, &mut ev);
    t.snapshot()
}

fn build(g: &term_core::RenderGrid) -> (Vec<Instance>, Fake) {
    let mut fake = Fake::default();
    let mut out = Vec::new();
    build_instances(g, CELL, &Theme::default(), &mut fake, &mut out);
    (out, fake)
}

fn no_cursor(mut g: term_core::RenderGrid) -> term_core::RenderGrid {
    g.cursor = None;
    g
}

#[test]
fn default_background_cells_produce_no_background_instances() {
    let (out, _) = build(&no_cursor(grid(b"A", 4, 1)));
    assert!(out.iter().all(|i| i.kind != KIND_SOLID));
}

#[test]
fn glyph_sits_on_the_baseline_in_the_foreground_color() {
    let (out, fake) = build(&no_cursor(grid(b"\x1b[31mA", 4, 2)));
    assert_eq!(fake.calls, vec![("A".to_owned(), FontStyle::Regular)]);
    assert_eq!(out.len(), 1);
    let g = out[0];
    assert_eq!(g.kind, KIND_GRAY);
    assert_eq!(g.rect, [1.0, 2.0, 6.0, 10.0]);
    assert_eq!(g.color, Theme::default().ansi[1]);
}

#[test]
fn colored_background_becomes_a_solid_rect() {
    let (out, _) = build(&no_cursor(grid(b" \x1b[44m \x1b[0m", 4, 1)));
    let bg: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(bg.len(), 1);
    assert_eq!(bg[0].rect, [8.0, 0.0, 8.0, 16.0]);
    assert_eq!(bg[0].color, Theme::default().ansi[4]);
}

#[test]
fn inverse_swaps_colors() {
    let (out, _) = build(&no_cursor(grid(b"\x1b[7mA", 4, 1)));
    let t = Theme::default();
    assert_eq!(out[0].kind, KIND_SOLID);
    assert_eq!(out[0].color, t.fg);
    assert_eq!(out[1].kind, KIND_GRAY);
    assert_eq!(out[1].color, t.bg);
}

#[test]
fn wide_char_background_spans_two_cells_and_tail_is_skipped() {
    let (out, fake) = build(&no_cursor(grid("\x1b[42m中".as_bytes(), 4, 1)));
    let bg: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(bg.len(), 1);
    assert_eq!(bg[0].rect, [0.0, 0.0, 16.0, 16.0]);
    assert_eq!(fake.calls.len(), 1);
}

#[test]
fn bold_asks_for_the_bold_style() {
    let (_, fake) = build(&no_cursor(grid(b"\x1b[1mA", 4, 1)));
    assert_eq!(fake.calls, vec![("A".to_owned(), FontStyle::Bold)]);
}

#[test]
fn spaces_are_not_looked_up() {
    let (out, fake) = build(&no_cursor(grid(b"  ", 4, 1)));
    assert!(out.is_empty());
    assert!(fake.calls.is_empty());
}

#[test]
fn missing_glyph_draws_background_only() {
    let (out, fake) = build(&no_cursor(grid(b"\x1b[41mX", 4, 1)));
    assert_eq!(fake.calls.len(), 1);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].kind, KIND_SOLID);
}

#[test]
fn color_glyph_uses_the_color_kind() {
    let (out, _) = build(&no_cursor(grid(b"E", 4, 1)));
    assert_eq!(out[0].kind, KIND_COLOR);
}

#[test]
fn cursor_cell_gets_a_cursor_block_and_background_colored_glyph() {
    let mut g = grid(b"AB", 4, 1);
    g.cursor = Some((1, 0));
    let (out, _) = build(&g);
    let t = Theme::default();
    let solids: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(solids.len(), 1);
    assert_eq!(solids[0].rect, [8.0, 0.0, 8.0, 16.0]);
    assert_eq!(solids[0].color, t.cursor);
    let glyphs: Vec<_> = out.iter().filter(|i| i.kind == KIND_GRAY).collect();
    assert_eq!(glyphs[0].color, t.fg);
    assert_eq!(glyphs[1].color, t.bg);
}

#[test]
fn all_backgrounds_come_before_all_glyphs() {
    let (out, _) = build(&no_cursor(grid(b"\x1b[41mA\x1b[42mB", 4, 1)));
    let kinds: Vec<u32> = out.iter().map(|i| i.kind).collect();
    assert_eq!(kinds, vec![KIND_SOLID, KIND_SOLID, KIND_GRAY, KIND_GRAY]);
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p berth-render --test batch`
Expected: 编译失败（`berth-render` 还没有 `batch` 模块，也还没有 term-core 的 dev 依赖——term-core 已在 Task 2 加为普通依赖，测试直接可用）。

- [ ] **Step 3: 实现 `batch.rs`**

按 Interfaces 的规则实现；背景与字形分两个临时 `Vec` 收集，最后依次追加到 `out`（光标块追加在背景之后）。`Instance` 的 `uv` 对 `KIND_SOLID` 全为 0。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p berth-render --test batch`
Expected: 11 个测试 PASS。

- [ ] **Step 5: 提交**

```bash
git add Cargo.toml Cargo.lock crates/berth-render
git commit -m "feat(render): 网格到实例的转换"
```

---

### Task 5: `Renderer`：管线、字形图集与绘制

**Files:**
- Create: `crates/berth-render/src/renderer.rs`、`crates/berth-render/src/shader.wgsl`
- Modify: `crates/berth-render/src/atlas.rs`（追加 `GlyphAtlas`）、`src/lib.rs`
- Test: `crates/berth-render/tests/renderer.rs`

**Interfaces:**
- Consumes: Task 1–4 的全部接口；计划 2 的 `GpuContext`、`FrameTarget`、`Readback`、`OFFSCREEN_FORMAT`
- Produces（Task 9 依赖）：
  ```rust
  #[derive(Clone, Debug)]
  pub struct RendererConfig { pub families: Vec<String>, pub size_pt: f32, pub theme: Theme, pub atlas_size: u32 }
  impl RendererConfig { pub fn with_families(families: Vec<String>) -> RendererConfig }  // size_pt 14、默认主题、atlas_size 1024
  pub struct Renderer { /* 见 Step 3 */ }
  impl Renderer {
      pub fn new(gpu: Rc<GpuContext>, fonts: Box<dyn FontBackend>, cfg: RendererConfig, scale: f64) -> Result<Renderer, FontError>;
      /// 缩放变了才重新解析字体并清空图集；没变时什么也不做。
      pub fn set_scale(&mut self, scale: f64) -> Result<(), FontError>;
      pub fn cell(&self) -> CellMetrics;
      /// 给定像素尺寸能放下的行列数：向下取整，至少 1×1，分别不超过 term-core 的 MAX_COLS / MAX_ROWS。
      pub fn grid_size(&self, size_px: (u32, u32)) -> (u16, u16);
      /// 把网格画进 `target`（先清成主题背景色）；返回待提交的命令。
      pub fn render(&mut self, grid: &RenderGrid, target: &FrameTarget) -> wgpu::CommandBuffer;
  }
  // berth_render::atlas
  pub struct GlyphAtlas { /* R8 与 RGBA8 两张 atlas_size² 纹理、各自的 ShelfPacker */ }
  ```
- 着色器（已在 Metal 上验证，原样使用）：

`crates/berth-render/src/shader.wgsl`：

```wgsl
struct Globals {
    viewport: vec2<f32>,
    atlas: vec2<f32>,
    srgb: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var gray_atlas: texture_2d<f32>;
@group(0) @binding(2) var color_atlas: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct Inst {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) kind: u32,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) kind: u32,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> VsOut {
    let corner = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
    let px = inst.rect.xy + corner * inst.rect.zw;
    var o: VsOut;
    o.pos = vec4<f32>(px.x / g.viewport.x * 2.0 - 1.0, 1.0 - px.y / g.viewport.y * 2.0, 0.0, 1.0);
    o.uv = (inst.uv.xy + corner * (inst.uv.zw - inst.uv.xy)) / g.atlas;
    o.color = inst.color;
    o.kind = inst.kind;
    return o;
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

@fragment
fn fs(i: VsOut) -> @location(0) vec4<f32> {
    var rgb = i.color.rgb;
    if (g.srgb == 1u) {
        rgb = to_linear(rgb);
    }
    if (i.kind == 0u) {
        return vec4<f32>(rgb * i.color.a, i.color.a);
    }
    if (i.kind == 1u) {
        let a = textureSampleLevel(gray_atlas, samp, i.uv, 0.0).r * i.color.a;
        return vec4<f32>(rgb * a, a);
    }
    var c = textureSampleLevel(color_atlas, samp, i.uv, 0.0);
    if (g.srgb == 1u && c.a > 0.0) {
        c = vec4<f32>(to_linear(c.rgb / c.a) * c.a, c.a);
    }
    return c;
}
```

  管线配置（已验证）：一个顶点缓冲，`step_mode: Instance`，`array_stride = size_of::<Instance>()`，属性 `vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Unorm8x4, 3 => Uint32]`；拓扑 `TriangleStrip`，每个实例 `draw(0..4, 0..n)`；混合 `BlendState::PREMULTIPLIED_ALPHA_BLENDING`；采样器 `Nearest`；`textureSampleLevel`（片元里按 `kind` 分支，`textureSample` 会被 naga 的一致性检查拒绝）。wgpu 29 的字段名：`PipelineLayoutDescriptor { bind_group_layouts: &[Some(&bgl)], immediate_size: 0 }`、`RenderPipelineDescriptor { multiview_mask: None, cache: None, .. }`。`Globals` 在 Rust 侧是 `#[repr(C)] { viewport: [f32; 2], atlas: [f32; 2], srgb: u32, pad: [u32; 3] }`（32 字节）。
- 与设计文档的差异（docs/05 第 2–3 节）：
  - 一条管线、一次 draw，背景与字形是同一种实例（docs/05 是两个 pass、两种实例结构）；P0a 不做「只上传脏行」，每帧重建全部实例（spike-report 里记录实测耗时，决定 S5 是否改）
  - 下划线、删除线不画：term-core 的最小 SGR 没有这些属性（规格 2.3）。规格 2.7 的「下划线金样」顺延到 S4 / S5
  - 不做光标闪烁（`FrameParams::time` 不实现）；`render` 不返回 `NeedNextFrame`

- [ ] **Step 1: 写失败的测试**

`crates/berth-render/tests/renderer.rs`（GPU 测试；拿不到适配器时按计划 2 的约定以 `BERTH_ALLOW_NO_GPU` 跳过）：

```rust
use std::rc::Rc;

use berth_render::font::CellMetrics;
use berth_render::gpu::{GpuContext, GpuOptions};
use berth_render::palette::Theme;
use berth_render::readback::{CpuFrame, OFFSCREEN_FORMAT, Readback};
use berth_render::renderer::{Renderer, RendererConfig};
use berth_render::sink::FrameTarget;
use berth_render::testing::TestFont;
use term_core::{TermEngine, Terminal};

fn gpu() -> Option<Rc<GpuContext>> {
    match GpuContext::new(&GpuOptions::platform_default()) {
        Ok(g) => Some(Rc::new(g)),
        Err(e) if std::env::var_os("BERTH_ALLOW_NO_GPU").is_some() => {
            eprintln!("SKIP: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn config(atlas_size: u32) -> RendererConfig {
    RendererConfig { atlas_size, ..RendererConfig::with_families(vec!["Test Mono".into()]) }
}

/// 字号 16 px（14 pt × 8/7 不好算，所以测试直接用 size_pt 16、scale 1）。
fn renderer(gpu: &Rc<GpuContext>, atlas_size: u32) -> Renderer {
    let cfg = RendererConfig { size_pt: 16.0, ..config(atlas_size) };
    Renderer::new(gpu.clone(), Box::new(TestFont::new()), cfg, 1.0).unwrap()
}

fn draw(gpu: &Rc<GpuContext>, r: &mut Renderer, bytes: &[u8], cols: u16, rows: u16, size: (u32, u32)) -> CpuFrame {
    let mut t = Terminal::new(cols, rows);
    let mut ev = Vec::new();
    t.feed(bytes, &mut ev);
    let mut grid = t.snapshot();
    grid.cursor = None;
    let mut rb = Readback::new(gpu, size);
    let target = FrameTarget::offscreen(rb.view().clone(), size, OFFSCREEN_FORMAT);
    let cmd = r.render(&grid, &target);
    gpu.queue.submit([cmd]);
    let enc = gpu.device.create_command_encoder(&Default::default());
    rb.read_blocking(gpu, enc)
}

#[test]
fn cell_metrics_come_from_the_font() {
    let Some(gpu) = gpu() else { return };
    let r = renderer(&gpu, 1024);
    assert_eq!(r.cell(), CellMetrics { width: 8, height: 16, baseline: 12 });
}

#[test]
fn grid_size_floors_and_is_at_least_one() {
    let Some(gpu) = gpu() else { return };
    let r = renderer(&gpu, 1024);
    assert_eq!(r.grid_size((7, 15)), (1, 1));
    assert_eq!(r.grid_size((8 * 10 + 5, 16 * 3 + 15)), (10, 3));
}

#[test]
fn glyph_pixels_are_foreground_and_the_rest_is_background() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, b"\x1b[31mA", 2, 1, (16, 16));
    // TestFont 的 'A'：6×10、left 1、top 10，基线 12 → 覆盖 x 1..7、y 2..12。
    assert_eq!(f.pixel(1, 2), (t.ansi[1]));
    assert_eq!(f.pixel(6, 11), (t.ansi[1]));
    assert_eq!(f.pixel(0, 2), (t.bg));
    assert_eq!(f.pixel(7, 2), (t.bg));
    assert_eq!(f.pixel(3, 12), (t.bg));
    assert_eq!(f.pixel(12, 8), (t.bg), "second cell is empty");
}

#[test]
fn background_color_fills_its_cell() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, b" \x1b[44m \x1b[0m", 3, 1, (24, 16));
    assert_eq!(f.pixel(8, 0), (t.ansi[4]));
    assert_eq!(f.pixel(15, 15), (t.ansi[4]));
    assert_eq!(f.pixel(7, 0), (t.bg));
    assert_eq!(f.pixel(16, 0), (t.bg));
}

#[test]
fn wide_cjk_glyph_comes_from_the_fallback_font() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, "中".as_bytes(), 2, 1, (16, 16));
    // '中'：14×12、left 1、top 11 → x 1..15、y 1..13。
    assert_eq!(f.pixel(1, 1), (t.fg));
    assert_eq!(f.pixel(14, 12), (t.fg));
    assert_eq!(f.pixel(15, 1), (t.bg));
}

#[test]
fn color_emoji_keeps_its_own_color() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let f = draw(&gpu, &mut r, "😀".as_bytes(), 2, 1, (16, 16));
    assert_eq!(f.pixel(5, 5), [200, 0, 0, 255]);
}

#[test]
fn box_drawing_comes_from_sprites() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, "──".as_bytes(), 2, 1, (16, 16));
    for x in 0..16 {
        assert_eq!(f.pixel(x, 8), (t.fg), "x={x}: no gap between cells");
    }
}

#[test]
fn unknown_char_renders_nothing() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, "\u{E000}".as_bytes(), 1, 1, (8, 16));
    for y in 0..16 {
        for x in 0..8 {
            assert_eq!(f.pixel(x, y), (t.bg));
        }
    }
}

#[test]
fn partial_cells_are_background() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, b"\x1b[41m\x1b[2J", 1, 1, (13, 21));
    assert_eq!(f.pixel(0, 0), (t.ansi[1]));
    assert_eq!(f.pixel(10, 5), (t.bg));
    assert_eq!(f.pixel(3, 18), (t.bg));
}

#[test]
fn atlas_overflow_rebuilds_and_still_draws() {
    let Some(gpu) = gpu() else { return };
    // 64×64 的灰度图集放得下 45 个 6×10 的字形（每个连间隙占 7×11）。两帧各用 30 个不同的字形：
    // 第二帧中途图集写满，必须清空重建，第二帧照样完整。
    let mut r = renderer(&gpu, 64);
    let t = Theme::default();
    for range in ['!'..='>', '?'..='\\'] {
        let text: String = range.collect();
        assert_eq!(text.chars().count(), 30);
        let f = draw(&gpu, &mut r, text.as_bytes(), 30, 1, (240, 16));
        for i in 0..30u32 {
            assert_eq!(f.pixel(i * 8 + 3, 6), (t.fg), "glyph {i} of {text}");
        }
    }
}

#[test]
fn scale_change_rescales_cells() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    r.set_scale(2.0).unwrap();
    assert_eq!(r.cell(), CellMetrics { width: 16, height: 32, baseline: 24 });
    r.set_scale(1.0).unwrap();
    assert_eq!(r.cell(), CellMetrics { width: 8, height: 16, baseline: 12 });
}

#[test]
fn srgb_target_matches_linear_target() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let linear = draw(&gpu, &mut r, b"\x1b[38;2;200;100;50m\x1b[48;2;10;120;240mA", 1, 1, (8, 16));
    // 同一网格画进 Rgba8UnormSrgb 纹理再读回。
    let size = (8, 16);
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 8, height: 16, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    let mut t = Terminal::new(1, 1);
    let mut ev = Vec::new();
    t.feed(b"\x1b[38;2;200;100;50m\x1b[48;2;10;120;240mA", &mut ev);
    let mut grid = t.snapshot();
    grid.cursor = None;
    let target = FrameTarget::offscreen(view, size, wgpu::TextureFormat::Rgba8UnormSrgb);
    gpu.queue.submit([r.render(&grid, &target)]);
    let srgb = berth_render::readback::read_texture(&gpu, &tex, size);
    for (x, y) in [(0, 0), (3, 6)] {
        let (a, b) = (linear.pixel(x, y), srgb.pixel(x, y));
        for c in 0..4 {
            assert!(a[c].abs_diff(b[c]) <= 1, "({x},{y}) {a:?} vs {b:?}");
        }
    }
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p berth-render --test renderer`
Expected: 编译失败（`renderer` 模块与 `readback::read_texture` 不存在）。

- [ ] **Step 3: 实现**

- `readback.rs` 追加 `pub fn read_texture(gpu: &GpuContext, texture: &wgpu::Texture, size_px: (u32, u32)) -> CpuFrame`：建一个临时回读缓冲，拷贝、等待、交出（测试用，任何 4 字节格式）。
- `GlyphAtlas`（`atlas.rs`）：两张 `atlas_size × atlas_size` 纹理（`R8Unorm` 与 `Rgba8Unorm`，`TEXTURE_BINDING | COPY_DST`）及各自的 `ShelfPacker`。`insert(&mut self, queue, glyph: &RasterGlyph) -> Option<[f32; 4]>`：按格式选纹理与装箱器，放下后 `queue.write_texture`（`bytes_per_row = width × 每像素字节数`，`write_texture` 不要求 256 对齐），返回纹素矩形；放不下返回 None。`clear()` 只清装箱器（纹理内容会被覆盖，不必清零）。
- `Renderer` 的字段：`gpu`、`fonts: Box<dyn FontBackend>`、`cfg`、`scale`、`base: FontId`（常规）、`bold: FontId`、`cell: CellMetrics`、`atlas: GlyphAtlas`、`cache: HashMap<(String, FontStyle), Option<PlacedGlyph>>`、`pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>`、bind group 布局、uniform 缓冲、采样器、实例缓冲（容量不够时按 2 倍重建）、复用的 `Vec<Instance>`。
- `new` / `set_scale`：`size_px = size_pt × scale`，`resolve(FontQuery { families, size_px })`，`bold = styled(base, Bold)`，`cell = metrics(base).cell()`；`set_scale` 在缩放变化时清空 `cache` 与图集。
- 字形查找（实现 `GlyphLookup` 的内部结构，借用 `Renderer` 的字体、图集、缓存与 `cell`）：取 `text` 的第一个 `char`；先 `sprite(c, cell)`；否则字体 = `style` 对应的 `base` / `bold`，`glyph_index` 为 None 时 `fallback_for(base, c)`（回退字体按常规体，P0a 不给回退字体找粗体）；都没有就缓存 `None`。`rasterize` 之后 `atlas.insert`；结果存进缓存。宽度为 0 的光栅（空格之类）缓存为 `None`。
- 图集写满：`build_instances` 期间若 `insert` 返回 None，记一个标志并让本格返回 None；`build_instances` 结束后若标志被置，清空图集与缓存，重新 `build_instances` 一次（第二次仍满就接受缺字，并 `log::warn!`）。
- `render`：
  1. 按目标格式取（或建）管线；`srgb = target.format.is_srgb()`。
  2. 重建实例（上面的图集重试逻辑）。
  3. 写 uniform：`viewport = target.size_px`、`atlas = (atlas_size, atlas_size)`、`srgb`。
  4. 写实例缓冲。
  5. 编码一个 render pass：`LoadOp::Clear(背景色)`，背景色在 sRGB 目标上先转成线性（`((c/255 + 0.055)/1.055)^2.4`，`c/255 <= 0.04045` 时 `c/255/12.92`）；有实例时 `set_pipeline` / `set_bind_group` / `set_vertex_buffer` / `draw(0..4, 0..n)`。
  6. 返回 `encoder.finish()`。
- `grid_size`：`cols = clamp(size_px.0 / cell.width, 1, term_core::MAX_COLS)`，`rows` 同理。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p berth-render`
Expected: 本 Task 新增 12 个测试与之前全部测试 PASS。

- [ ] **Step 5: 提交**

```bash
git add Cargo.lock crates/berth-render
git commit -m "feat(render): 实例化渲染器与字形图集"
```

---

### Task 6: CoreText 字体后端（macOS，完整）

**Files:**
- Create: `crates/berth-font-coretext/Cargo.toml`、`src/lib.rs`、`src/backend.rs`、`tests/coretext.rs`
- Modify: 根 `Cargo.toml`（追加 workspace 依赖 `objc2-core-text`、`objc2-core-graphics`、`objc2-core-foundation`）

**Interfaces:**
- Consumes: Task 1 的 `FontBackend` 及其类型
- Produces: `berth_font_coretext::CoreTextFonts`（仅 macOS）：`pub fn new() -> CoreTextFonts`，实现 `FontBackend`；`pub const DEFAULT_FAMILIES: &[&str] = &["SF Mono", "Menlo"]`
- workspace 依赖（已在原型里验证 feature 名）：
  ```toml
  objc2-core-foundation = { version = "0.3.2", default-features = false, features = ["std", "CFString", "CFCGTypes"] }
  objc2-core-graphics = { version = "0.3.2", default-features = false, features = ["std", "CGContext", "CGBitmapContext", "CGColorSpace", "CGImage"] }
  objc2-core-text = { version = "0.3.2", default-features = false, features = ["std", "CTFont", "CTFontDescriptor", "CTFontTraits", "objc2-core-graphics"] }
  ```

- [ ] **Step 1: 写失败的测试**

`crates/berth-font-coretext/tests/coretext.rs`（整个文件 `#![cfg(target_os = "macos")]`）：

```rust
#![cfg(target_os = "macos")]

use berth_font_coretext::{CoreTextFonts, DEFAULT_FAMILIES};
use berth_render::font::{FontBackend, FontQuery, FontStyle, GlyphFormat, GlyphId};

fn query(px: f32) -> FontQuery {
    FontQuery { families: DEFAULT_FAMILIES.iter().map(|s| s.to_string()).collect(), size_px: px }
}

#[test]
fn resolves_a_monospace_font_with_sane_metrics() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    let cell = f.metrics(id).cell();
    assert!((14..=20).contains(&cell.width), "{cell:?}");
    assert!((28..=40).contains(&cell.height), "{cell:?}");
    assert!(cell.baseline > 0 && cell.baseline < cell.height);
}

#[test]
fn unknown_families_fall_through_to_the_next() {
    let mut f = CoreTextFonts::new();
    let q = FontQuery { families: vec!["No Such Font 123".into(), "Menlo".into()], size_px: 16.0 };
    assert!(f.resolve(&q).is_ok());
    let none = FontQuery { families: vec!["No Such Font 123".into()], size_px: 16.0 };
    assert!(f.resolve(&none).is_err());
}

#[test]
fn ascii_glyph_rasterizes_to_gray_coverage() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    let g = f.glyph_index(id, 'A').unwrap();
    let r = f.rasterize(GlyphId { font: id, index: g }).unwrap();
    assert_eq!(r.format, GlyphFormat::Gray);
    assert_eq!(r.pixels.len(), (r.width * r.height) as usize);
    assert!(r.pixels.iter().filter(|&&p| p > 128).count() > 50);
    assert!(r.top > 0 && r.top <= 30);
}

#[test]
fn bold_is_a_different_font() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    assert_ne!(f.styled(id, FontStyle::Bold), id);
    assert_eq!(f.styled(id, FontStyle::Regular), id);
}

#[test]
fn cjk_falls_back_to_a_font_that_has_it() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    assert_eq!(f.glyph_index(id, '中'), None);
    let fb = f.fallback_for(id, '中').expect("CJK fallback");
    let g = f.glyph_index(fb, '中').expect("fallback covers it");
    let r = f.rasterize(GlyphId { font: fb, index: g }).unwrap();
    assert_eq!(r.format, GlyphFormat::Gray);
    assert!(r.width > 16);
}

#[test]
fn emoji_falls_back_to_a_color_font() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    let fb = f.fallback_for(id, '😀').expect("emoji fallback");
    let g = f.glyph_index(fb, '😀').unwrap();
    let r = f.rasterize(GlyphId { font: fb, index: g }).unwrap();
    assert_eq!(r.format, GlyphFormat::Color);
    assert_eq!(r.pixels.len(), (r.width * r.height * 4) as usize);
    assert!(r.pixels.chunks(4).any(|p| p[3] == 255));
}

#[test]
fn private_use_char_has_no_fallback() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(16.0)).unwrap();
    assert_eq!(f.fallback_for(id, '\u{10FFFD}'), None);
}
```

Run: `cargo test -p berth-font-coretext`
Expected: 编译失败（crate 不存在）。

- [ ] **Step 2: 实现 `backend.rs`（已在 macOS 原型验证的调用以 ✓ 标出）**

- 每个 `FontId` 对应一个 `CFRetained<CTFont>`（`Vec` 下标 = id − 1）。`resolve`：依次 `CTFont::with_name(&CFString::from_str(family), size_px, null())` ✓，**CoreText 对不存在的名字会返回替代字体（通常是 Helvetica）**，所以要比较 `family_name()` 与请求的名字（不区分大小写），不同就算没找到；全部没找到返回 `NotFound`。
- `styled(Bold)`：`copy_with_symbolic_traits(size, null(), CTFontSymbolicTraits::TraitBold, CTFontSymbolicTraits::TraitBold)` ✓，`None` 时返回 `base`；结果按 `(base, style)` 缓存。
- `metrics`：`ascent()`、`descent()`、`leading()` ✓；`advance` 取 `'M'` 的 `advances_for_glyphs(Horizontal, ..)` ✓。
- `glyph_index`：`c.encode_utf16` 后 `glyphs_for_characters` ✓（代理对的两个 UTF-16 单元对应两个字形位，取第一个）；返回 false 或字形为 0 时 `None`。
- `fallback_for`：`for_string(&CFString::from_str(&c.to_string()), CFRange { location: 0, length: c.len_utf16() })` ✓；**返回的字体可能就是 base 自己或不含该字**，所以再验证 `glyph_index(新字体, c).is_some()` 且家族名不等于 base；结果按 `(base, c)` 缓存（包括 None）。
- `rasterize` ✓：`bounding_rects_for_glyphs(Horizontal, ..)` 取边界，四周各放 1 像素；彩色判定为家族名包含 `"Emoji"`（P0a 近似；更准确的 `kCTFontTraitColorGlyphs` 留到 S5）。灰度用 `CGColorSpace::new_device_gray()` + `CGImageAlphaInfo::None`、彩色用 `new_device_rgb()` + `CGImageAlphaInfo::PremultipliedLast`，`CGBitmapContextCreate(data, w, h, 8, w × bpp, space, info)`；`set_should_antialias(true)`、`set_allows_font_smoothing(false)`、`set_should_smooth_fonts(false)`、`set_gray_fill_color(1.0, 1.0)`；在 `(−left, −bottom)` 处 `draw_glyphs`。`left = floor(origin.x − 1)`，`top = bottom + height`（`bottom = floor(origin.y − 1)`）。内存首行是位图顶行，不用翻转。
- `lib.rs`：`#[cfg(target_os = "macos")] mod backend; #[cfg(target_os = "macos")] pub use backend::{CoreTextFonts, DEFAULT_FAMILIES};`。`Cargo.toml` 的 objc2 依赖放在 `[target.'cfg(target_os = "macos")'.dependencies]`，`berth-render` 放在普通依赖。

- [ ] **Step 3: 运行测试，确认通过**

Run: `cargo test -p berth-font-coretext`
Expected: 7 个测试 PASS（在 macOS 上）。

- [ ] **Step 4: 提交**

```bash
git add Cargo.toml Cargo.lock crates/berth-font-coretext
git commit -m "feat(font-coretext): CoreText 字体后端（发现、回退、度量、灰度与彩色光栅化）"
```

---

### Task 7: DirectWrite 字体后端（Windows，最小）

**Files:**
- Create: `crates/berth-font-directwrite/Cargo.toml`、`src/lib.rs`、`src/backend.rs`、`tests/directwrite.rs`
- Modify: 根 `Cargo.toml`（追加 workspace 依赖 `windows = { version = "0.62", features = ["Win32_Graphics_DirectWrite"] }`、`windows-core = "0.62"`）

**Interfaces:**
- Consumes: Task 1 的 `FontBackend`
- Produces: `berth_font_directwrite::DirectWriteFonts`（仅 Windows）：`pub fn new() -> Result<DirectWriteFonts, FontError>`；`pub const DEFAULT_FAMILIES: &[&str] = &["Cascadia Mono", "Consolas"]`；`pub const FALLBACK_FAMILIES: &[&str] = &["Microsoft YaHei", "SimSun", "MS Gothic", "Malgun Gothic", "Segoe UI Symbol", "Segoe UI Emoji"]`
- 与设计文档的差异：回退用固定字体清单逐个 `HasCharacter`，不实现 `IDWriteTextAnalysisSource` + `MapCharacters`（规格 2.3「基础回退」；`MapCharacters` 需要自己实现 COM 接口，留到 S5）；彩色 emoji 不做（`Segoe UI Emoji` 按灰度画出轮廓）

- [ ] **Step 1: 写失败的测试**

`crates/berth-font-directwrite/tests/directwrite.rs`（`#![cfg(target_os = "windows")]`）：与 Task 6 的测试同构，改动如下——用 `DirectWriteFonts::new().unwrap()` 与本 crate 的 `DEFAULT_FAMILIES`；`size_px` 用 16，`cell.width` 断言 `(6..=12)`、`cell.height` 断言 `(14..=24)`；`bold_is_a_different_font` 保留；`cjk_falls_back_to_a_font_that_has_it` 改为：`fallback_for` 返回 None 时 `eprintln!("SKIP: no CJK font installed")` 并返回（runner 上是否装了 CJK 字体以 CI 为准，结论写进 spike-report）；删除 emoji 测试；`private_use_char_has_no_fallback` 保留。

- [ ] **Step 2: 实现（未在 Windows 上运行，以 CI 为准；调用路径已对 windows 0.62.2 类型检查）**

- `new`：`DWriteCreateFactory::<IDWriteFactory2>(DWRITE_FACTORY_TYPE_SHARED)`（不需要 COM 初始化），`factory.cast::<IDWriteFactory>()`，`GetSystemFontCollection(&mut coll, false)`。
- `resolve`：逐个 `FindFamilyName(&HSTRING::from(name), &mut idx, &mut exists)`，**检查 `exists`**（找不到不是错误）；`GetFontFamily(idx)?.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?.CreateFontFace()`。每个 `FontId` 记 `(IDWriteFont, IDWriteFontFace, size_px)`。
- `styled(Bold)`：同一家族 `GetFirstMatchingFont(DWRITE_FONT_WEIGHT_BOLD, ..)`；没有真粗体时 DirectWrite 返回带 `DWRITE_FONT_SIMULATIONS_BOLD` 的字体，`CreateFontFace` 保留模拟，直接用。
- `metrics`：`GetMetrics(&mut DWRITE_FONT_METRICS)`，`s = size_px / designUnitsPerEm`；`ascent·s`、`descent·s`、`lineGap·s`（可能为负，取 `max(0)`）；`advance` 取 `'M'` 的 `GetDesignGlyphMetrics(..).advanceWidth · s`。
- `glyph_index`：`GetGlyphIndices(&(c as u32), 1, &mut gid)`，0 为 None。
- `fallback_for`：对 `FALLBACK_FAMILIES` 逐个找家族，`GetFirstMatchingFont(REGULAR)`，`HasCharacter(c as u32)` 为真即用（同字号）；结果按 `(base, c)` 缓存。
- `rasterize`：`DWRITE_GLYPH_RUN { fontFace: ManuallyDrop::new(Some(face.clone())), fontEmSize: size_px, glyphCount: 1, glyphIndices: &gid, glyphAdvances: &0.0, glyphOffsets: &DWRITE_GLYPH_OFFSET::default(), isSideways: BOOL(0), bidiLevel: 0 }`；`factory2.CreateGlyphRunAnalysis(&run, None, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_MEASURING_MODE_NATURAL, DWRITE_GRID_FIT_MODE_DEFAULT, DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, 0.0, 0.0)`；之后 **`ManuallyDrop::into_inner(run.fontFace)`**（否则引用泄漏）；`GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1)` 得 `RECT`（相对基线原点，`top` 通常为负）；空矩形直接返回 0×0；否则 `CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &rect, &mut buf)`，每像素 1 字节。`left = rect.left`，`top = −rect.top`。
- `lib.rs` 与依赖的平台门控同 Task 6（`cfg(target_os = "windows")`）。

- [ ] **Step 3: 本机交叉检查**

Run: `cargo clippy -p berth-font-directwrite --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
Expected: 无警告。

- [ ] **Step 4: 提交**

```bash
git add Cargo.toml Cargo.lock crates/berth-font-directwrite
git commit -m "feat(font-directwrite): DirectWrite 字体后端（最小实现）"
```

---

### Task 8: fontconfig + FreeType 字体后端（Linux，最小）与 CI 字体包

**Files:**
- Create: `crates/berth-font-fontconfig/Cargo.toml`、`src/lib.rs`、`src/backend.rs`、`tests/fontconfig.rs`
- Modify: 根 `Cargo.toml`（追加 workspace 依赖 `fontconfig = "0.11"`、`yeslogic-fontconfig-sys = "6"`、`freetype-rs = "0.38"`）、`.github/workflows/ci.yml`

**Interfaces:**
- Consumes: Task 1 的 `FontBackend`
- Produces: `berth_font_fontconfig::FontconfigFonts`（仅 Linux）：`pub fn new() -> Result<FontconfigFonts, FontError>`；`pub const DEFAULT_FAMILIES: &[&str] = &["monospace"]`
- 与设计文档的差异：只出灰度；彩色（`PixelMode::Bgra`）与只有固定字号的位图字体跳过（`rasterize` 返回 `FontError::Raster`，该格不画）；粗体在 fontconfig 返回的仍是常规体时不做合成加粗（S5）

- [ ] **Step 1: 写失败的测试**

`crates/berth-font-fontconfig/tests/fontconfig.rs`（`#![cfg(target_os = "linux")]`）：与 Task 6 同构，改动——`FontconfigFonts::new().unwrap()` 与本 crate 的 `DEFAULT_FAMILIES`；`size_px` 16，`cell.width` 断言 `(6..=12)`、`cell.height` 断言 `(14..=24)`；`unknown_families_fall_through_to_the_next` 改为只断言 `["No Such Font 123", "monospace"]` 能解析（fontconfig 对任何名字都会返回最接近的字体，所以「找不到」的断言删掉）；`bold_is_a_different_font` 改为 `styled(id, Regular) == id`（粗体是否不同取决于装了什么字体）；CJK 测试保留为必须通过（CI 会装 `fonts-wqy-zenhei`）；删除 emoji 测试。

- [ ] **Step 2: 实现（未在 Linux 上运行，以 CI 为准；原型在 macOS + Homebrew 上跑通）**

- 依赖放在 `[target.'cfg(target_os = "linux")'.dependencies]`：`fontconfig`、`yeslogic-fontconfig-sys`（直接依赖：`fontconfig` 不再导出它，需要 `FcPatternGetBool`、`FcPatternGetCharSet`、`FcCharSetHasChar`、`FcFontRenderPrepare`）、`freetype-rs`（lib 名 `freetype`）。
- `new`：`Fontconfig::new()`（`None` 时 `NotFound("fontconfig")`），`freetype::Library::init()`。两者与所有 `Face` 只在 UI 线程上用（`Face` 是 `!Send`）。
- `resolve`：对每个 family 建 `Pattern`，`add_string(FC_FAMILY, name)`、`add_integer(FC_WEIGHT, FC_WEIGHT_REGULAR)`、`FcPatternAddDouble(FC_PIXEL_SIZE, size_px)`；`font_match()` 得到文件路径与 `face_index`；`lib.new_face(path, index)`、`set_pixel_sizes(0, round(size_px))`。**`Pattern<'fc>` 借用 `Fontconfig`，不能放进缓存**：只取出路径、索引与 load flags（hinting 设置：`FC_HINTING` 为假或 `FC_HINT_STYLE == FC_HINT_NONE` → `NO_HINTING`；`FC_HINT_SLIGHT` → `TARGET_LIGHT`；其余 `TARGET_NORMAL`；`FC_AUTOHINT` 为真 → `FORCE_AUTOHINT`；总是带 `RENDER`）。
- `styled(Bold)`：同上但 `FC_WEIGHT_BOLD`；匹配到的文件与常规体相同则返回 `base`。
- `metrics`：`size_metrics()` 的 `ascender`、`−descender`、`height − ascender + descender`（作为 leading，取 `max(0)`），全部 26.6 定点 `/ 64`；`advance` 取 `load_char('M', DEFAULT)` 后 `glyph().advance().x / 64`。
- `glyph_index`：`get_char_index(c as usize)`（0 已被转成 None）。
- `fallback_for`：`Pattern` 加 family、`add_string(FC_LANG, c"zh-cn")`（不加的话「中」会落到韩文字体）、`CharSet::new` + `add_char(c)` + `add_charset`；`sort_fonts(UnicodeCoverage::Trim)` 后逐个候选：**`FcPatternGetCharSet` + `FcCharSetHasChar` 核对真的包含该字**（排序结果不保证覆盖），再 `FcFontRenderPrepare` 取 hinting 设置（返回的新模式引用计数为 1，`Pattern::from_pattern` 再加一次，所以随后 `FcPatternDestroy` 一次）；打开 face 后再用 `get_char_index` 确认。结果按 `(base, c)` 缓存。
- `rasterize`：`load_glyph(index, flags)`；`pixel_mode()` 不是 `Gray` 时返回 `Raster("non-gray glyph")`；位图**立即复制**（下一次 `load_glyph` 会覆盖槽位），按 `pitch` 的符号决定行序（负数时内存末行是顶行），行宽是 `|pitch|` 不是 `width`；`left = bitmap_left()`、`top = bitmap_top()`。
- `lib.rs` 门控同 Task 6（`cfg(target_os = "linux")`）。

- [ ] **Step 3: CI 装字体与库**

`.github/workflows/ci.yml` 的「Linux system packages」一步，`apt-get install` 的包列表追加 `libfontconfig1-dev libfreetype-dev fonts-dejavu-core fonts-wqy-zenhei`。

- [ ] **Step 4: 提交并跑 CI**

```bash
git add Cargo.toml Cargo.lock crates/berth-font-fontconfig .github/workflows/ci.yml
git commit -m "feat(font-fontconfig): fontconfig + FreeType 字体后端（最小实现）"
git push
gh workflow run ci --ref main && sleep 5 && gh run watch "$(gh run list -w ci -L 1 --json databaseId -q '.[0].databaseId')" --exit-status
```

Expected: 四个作业全绿；Linux 作业里 `berth-font-fontconfig` 的测试全部 PASS，Windows 作业里 `berth-font-directwrite` 的测试 PASS（CJK 可能 SKIP，记下）。排查：Linux 编译报 `freetype2` 版本不够 → runner 不是 24.04；`fallback_for('中')` 为 None → `fonts-wqy-zenhei` 没装上或 `FC_LANG` 没加。

---

### Task 9: berth-app 的两栏显示终端网格

**Files:**
- Create: `crates/berth-app/src/fonts.rs`、`crates/berth-app/src/input.rs`、`crates/berth-app/tests/input.rs`
- Modify: `crates/berth-app/Cargo.toml`（追加 `term-core` 与按平台的三个字体 crate）、`src/lib.rs`、`src/spike.rs`

**Interfaces:**
- Consumes: Task 5 的 `Renderer`；Task 6–8 的字体后端；计划 2 的全部外壳与宿主接口；`term_core::{Terminal, TermEngine, keys::{Key, KeyEvent, Modifiers}}`
- Produces：
  - `berth_app::fonts::platform_fonts() -> Result<(Box<dyn FontBackend>, Vec<String>), FontError>`：按平台返回字体后端与默认家族清单
  - `berth_app::input::to_term_key(key: &berth_shell::keys::KeyInput) -> Option<term_core::keys::KeyEvent>`：`Char(c)` 有 `text` 且没有 Ctrl 时用 `text` 的第一个字符（保留 Shift 后的大写与符号），否则用 `c`；`Enter/Tab/Backspace/Escape/方向/Home/End/PageUp/PageDown/Insert/Delete/F(n)` 一一对应；`Other(_)` → None；`Mods { shift, alt, ctrl }` 照抄，`logo` 丢弃（Cmd 组合在第一道分发里已经被外壳截走或不该送终端）
- 行为：每栏一个 `Terminal`（初始 80×24）；两栏共用一个 `Rc<RefCell<Renderer>>`；每次重画：`renderer.set_scale(scale)`，`renderer.grid_size(size)` 与终端尺寸不同就 `resize`，`snapshot`，`render`，`submit`，`present`。初始内容（喂给终端）：一行 ASCII、一行 `中文 宽字符`、一个 box drawing 小表格、一行 16 色背景、一行 `😀`（macOS），并把光标留在提示符 `$ ` 后面。按键：`to_term_key` 成功时把「本地回显」的字节喂回终端——有 `text` 就喂 `text`，Enter 喂 `"\r\n$ "`，Backspace 喂 `"\x08 \x08"`——然后重画。GPU 或字体初始化失败时与计划 2 一样 `set_status` 显示原因，不 panic。
- 与设计文档的差异：不接 PTY（计划 4）；两栏共用一个渲染器与图集

- [ ] **Step 1: 写失败的测试**

`crates/berth-app/tests/input.rs`：

```rust
use berth_app::input::to_term_key;
use berth_shell::keys::{KeyCode, KeyInput, Mods};
use term_core::keys::{Key, Modifiers};

fn key(code: KeyCode, mods: Mods, text: Option<&str>) -> KeyInput {
    KeyInput { code, mods, text: text.map(str::to_owned), repeat: false }
}

#[test]
fn text_wins_for_plain_and_shifted_chars() {
    let k = to_term_key(&key(KeyCode::Char('a'), Mods { shift: true, ..Mods::default() }, Some("A"))).unwrap();
    assert_eq!(k.key, Key::Char('A'));
    assert_eq!(k.mods, Modifiers { shift: true, alt: false, ctrl: false });
    let k = to_term_key(&key(KeyCode::Char('1'), Mods { shift: true, ..Mods::default() }, Some("!"))).unwrap();
    assert_eq!(k.key, Key::Char('!'));
}

#[test]
fn ctrl_uses_the_key_position() {
    let k = to_term_key(&key(KeyCode::Char('c'), Mods { ctrl: true, ..Mods::default() }, None)).unwrap();
    assert_eq!(k.key, Key::Char('c'));
    assert!(k.mods.ctrl);
}

#[test]
fn special_keys_map_one_to_one() {
    for (code, want) in [
        (KeyCode::Enter, Key::Enter),
        (KeyCode::Escape, Key::Escape),
        (KeyCode::Up, Key::Up),
        (KeyCode::Delete, Key::Delete),
        (KeyCode::F(5), Key::F(5)),
    ] {
        assert_eq!(to_term_key(&key(code, Mods::default(), None)).unwrap().key, want);
    }
}

#[test]
fn logo_is_dropped_and_unknown_keys_are_none() {
    let k = to_term_key(&key(KeyCode::Char('k'), Mods { logo: true, ..Mods::default() }, Some("k"))).unwrap();
    assert_eq!(k.mods, Modifiers::default());
    assert_eq!(to_term_key(&key(KeyCode::Other(0xAD), Mods::default(), None)), None);
}
```

Run: `cargo test -p berth-app --test input`
Expected: 编译失败（`input` 模块不存在）。

- [ ] **Step 2: 实现 `input.rs`、`fonts.rs`、改 `spike.rs`，测试通过**

Run: `cargo test -p berth-app`
Expected: input 4 个与 smoke 2 个 PASS。

- [ ] **Step 3: macOS 冒烟与截图**

Run: `cargo run -p berth-app -- --smoke`
Expected: `berth: smoke ok`。再用 `cargo run -p berth-app` 打开窗口，截取窗口图（`screencapture -l <窗口号>`）确认两栏显示文字、中文、表格边框、颜色行与 emoji。

- [ ] **Step 4（人工）: Mac 上检查**

把窗口切到前台：1）文字清晰、不糊、基线对齐，表格边框首尾相接；2）在一栏里打字会回显，Enter 换行并出现新提示符，Backspace 删字；3）拖动分隔条与窗口，行列数跟着变（内容按 term-core 的不重排规则截断）；4）拖到 1x 外接屏再拖回，字形清晰（没有外接屏记「未检查」）。结果写进 `docs/spike-report.md`（新增「文字管线」一节）。

- [ ] **Step 5: 提交**

```bash
git add Cargo.lock crates/berth-app docs/spike-report.md
git commit -m "feat(app): 两栏显示终端网格（本地回显）"
```

---

### Task 10: 三平台渲染金样

**Files:**
- Create: `crates/berth-app/tests/golden.rs`、`crates/berth-app/tests/golden/{macos,windows,linux}.png`
- Modify: `crates/berth-app/Cargo.toml`（`[dev-dependencies] png = "0.18"`）、`.github/workflows/ci.yml`

**Interfaces:**
- Consumes: Task 5 的 `Renderer`、Task 9 的 `platform_fonts`、计划 2 的 `Readback`
- Produces: 测试 `golden_matches_this_platform`：用本平台字体后端、`size_pt 14`、`scale 1.0` 把一张固定网格渲染进 `Readback`，与 `tests/golden/<os>.png` 比较
- 固定网格（40×6）：`Hello, Berth! 0123456789`、`中文 宽字符`、`┌──┬──┐`、`│ab│cd│`、`└──┴──┘`、一行 `ESC[4Xm` 的 8 种背景色块；不含 emoji（Windows / Linux 不出彩色字形）
- 比较：尺寸必须相同；逐像素各通道差 ≤ 8 视为相同；不同的像素不超过总数的 0.5% 即通过
- 金样不存在或 `BERTH_BLESS=1`：把实际图写到 `tests/golden/<os>.png`（bless）并通过；比较失败：把实际图写到 `target/golden/<os>-actual.png` 再失败，失败信息给出差异像素数与第一个差异坐标

- [ ] **Step 1: 写测试并在 macOS 上生成金样**

写 `crates/berth-app/tests/golden.rs`。`BERTH_BLESS=1 cargo test -p berth-app --test golden` 生成 `tests/golden/macos.png`；打开图片人工确认（文字、中文、表格、色块都在，表格线连续），然后不带 `BERTH_BLESS` 再跑一次。
Expected: 第二次 PASS。

- [ ] **Step 2: CI 在失败时上传实际图**

`.github/workflows/ci.yml` 的 `test` 作业，在 `Test` 步骤之后追加：

```yaml
      - name: Upload golden actuals
        if: failure()
        uses: actions/upload-artifact@v7
        with:
          name: golden-${{ runner.os }}
          path: target/golden/
          if-no-files-found: ignore
```

（`actions/upload-artifact@v7` 是 `node24`，2026-12-07 核对。）

- [ ] **Step 3: 生成 Windows 与 Linux 的金样**

还没有 `windows.png` / `linux.png` 时测试会 bless 并通过，但 CI 的工作目录用完即弃，所以要拿回来：先在测试里加一条规则——`CI` 环境变量存在且金样不存在时，把实际图写进 `target/golden/<os>-actual.png` 并**失败**（不 bless），这样第一次 CI 会失败并上传实际图。然后：

```bash
git add crates/berth-app .github/workflows/ci.yml && git commit -m "test(app): 三平台渲染金样" && git push
gh workflow run ci --ref main   # 预期 Windows、Linux 失败并上传 golden-Windows / golden-Linux
gh run download <run-id> -n golden-Windows -D /tmp/gw && gh run download <run-id> -n golden-Linux -D /tmp/gl
cp /tmp/gw/windows-actual.png crates/berth-app/tests/golden/windows.png
cp /tmp/gl/linux-actual.png crates/berth-app/tests/golden/linux.png
```

打开两张图人工确认后提交，再跑一次 CI。
Expected: 四个作业全绿。macOS CI（Paravirtual Metal）与本机（M3）用同一张金样，若差异超过容差，说明 Metal 在两台机器上的输出不同：把 macOS 的金样改为由 CI 生成（同 Windows / Linux 的流程），本机只跑像素级测试，写进 spike-report。

- [ ] **Step 4: 提交**

```bash
git add crates/berth-app/tests/golden
git commit -m "test(app): Windows 与 Linux 渲染金样"
git push
```

---

## 计划 3 完成标准

1. Task 1–10 的自动化检查全部通过；手动触发的 CI 四个作业全绿（包括三平台金样与 `berth-render` 的 GPU 像素测试）。
2. 依赖图里没有 `deny.toml` 禁止的 crate，也没有 Global Constraints 里列出的文字栈；`png` 只在 dev-dependencies。
3. Task 9 Step 4 的 Mac 人工检查有记录，`docs/spike-report.md` 新增「文字管线」一节：三个字体后端各自的实现范围、CI 上实际用到的字体、每帧重建实例的耗时（在 macOS 上用 `Instant` 打印一次即可，标「待 P0b」的除外）。
