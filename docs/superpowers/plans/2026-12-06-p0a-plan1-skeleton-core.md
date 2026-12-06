# P0a 计划 1：骨架与平台无关核心 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 搭好 Berth 的 Cargo workspace 与三平台 CI，交付 term-core 最小实现、`berth-pty` 持有进程（协议 v0，Unix PTY 与 Windows ConPTY）和 agent 信号录制器 `berth-rec`，并完成 agent 信号调研与 nsh 许可证询问两项人工任务。

**Architecture:** 规格见 [docs/superpowers/specs/2026-12-06-berth-plan-and-p0a-spike-design.md](../specs/2026-12-06-berth-plan-and-p0a-spike-design.md)（下称「规格」）第 2 部分。本计划覆盖规格 2.5 的 M0 全部内容，以及 M1 中与平台 UI 无关的部分：term-core（纯逻辑、无 IO）、`berth-pty`（每个 pane 一个持有进程，客户端断开后 shell 继续运行）、`berth-rec`（PTY 透传 + `.berthrec` 录制）。渲染器、nsh 外壳与宿主视图、集成与验收分别在计划 2、3、4；规格 M0 里的「nsh 空窗口在 Mac 上运行」和 `ShellHost` / `CanvasHost` / `FrameSink` / `FontBackend` 接口草案归入计划 2、3（计划 3 在固定 nsh 版本并阅读其源码后编写）。

**Tech Stack:** Rust 1.100.0（edition 2024）；rustix 1.1.6（Unix PTY）；windows-sys 0.61（ConPTY、Job Object）；interprocess 2.4.11（UDS / Named Pipe 本地套接字）；thiserror 2.0.21；serde_json 1；tempfile 3.27.0；GitHub Actions；cargo-deny。

## Global Constraints

- 工具链锁定 `1.100.0`（`rust-toolchain.toml`），edition 2024，workspace `resolver = "3"`。
- 产品依赖图禁止第三方终端 / UI 库：alacritty_terminal、vte、vtparse、wezterm-term、termwiz、portable-pty、cosmic-text、gpui、libghostty-vt、ghostty-sys（ADR-0002、`deny.toml`）。
- 三平台 CI（macos-15、ubuntu-24.04、windows-2025）每个 PR 必须全绿：`cargo fmt --check`、`cargo clippy -D warnings`、`cargo test --workspace --locked`、`cargo deny check bans`。
- term-core 不依赖任何 crate，不做 IO。
- 持有进程不含解析器、不引入异步运行时（ADR-0009）。
- 持有进程协议 v0 的安全加固（Unix 对端 uid 校验、Windows Named Pipe DACL）留到 S1；P0a 的 Unix 套接字放在 0700 目录。
- 本计划里的接口是规格 2.4 所列接口的 P0a 子集，按设计文档的命名编写；与设计文档的差异（同步 API、`SpawnSpec` 用 `cols/rows`）写在各 Task 的 Interfaces 中，由 spike-report 决定 S1 冻结的形态。
- 依赖库的函数签名以锁定版本的 docs.rs 为准；若与本计划代码不一致，按 docs.rs 调整调用方式，但行为与测试不变。
- 每次提交前运行 `cargo fmt --all`（本计划的代码块不保证与 rustfmt 输出逐字一致）。
- 提交前需要已配置 git 身份（`git config user.name` / `user.email`）。提交信息用 conventional commits。

---

## 文件结构

```text
Cargo.toml                         # workspace
rust-toolchain.toml
deny.toml
.github/workflows/ci.yml
scripts/fetch-conpty.ps1           # 下载随包 ConPTY（Task 7）
crates/term-core/
  Cargo.toml
  src/lib.rs                       # 模块声明与导出
  src/grid.rs                      # Color / Pen / Cell / Grid
  src/width.rs                     # 宽字符与零宽字符判断（P0a 手写区间）
  src/parser.rs                    # VT 状态机 + UTF-8 增量解码 + Perform trait
  src/keys.rs                      # KeyEvent 与 legacy 键盘编码、粘贴编码
  src/engine.rs                    # TermEngine trait、RenderGrid、ScreenDelta、TermEvent
  src/screen.rs                    # Screen：实现 Perform 的屏幕语义（crate 内部）
  src/terminal.rs                  # Terminal：Parser + Screen，实现 TermEngine
  tests/grid.rs  tests/width.rs  tests/parser.rs  tests/keys.rs  tests/terminal.rs
crates/berth-pty/
  Cargo.toml
  src/lib.rs
  src/protocol.rs                  # 持有进程协议 v0 帧编解码
  src/spawn.rs                     # SpawnSpec 与启动参数编解码
  src/cmdline.rs                   # Windows 命令行引用（全平台编译，便于测试）
  src/pty/mod.rs                   # 按平台导出 Pty
  src/pty/unix.rs                  # openpty + setsid/TIOCSCTTY + 进程组回收
  src/pty/windows.rs               # ConPTY（随包优先）+ Job Object
  src/holder.rs                    # 持有进程主循环
  src/client.rs                    # PtyHolder 客户端：连接、输入、事件
  src/socket.rs                    # 本地套接字命名
  src/main.rs                      # berth-pty 可执行文件
  tests/protocol.rs  tests/spawn.rs  tests/pty_unix.rs  tests/pty_windows.rs  tests/survival.rs
tools/berth-rec/
  Cargo.toml
  src/lib.rs                       # .berthrec 读写 + 信号扫描
  src/main.rs                      # 录制（Unix）与 scan 子命令
  tests/rec.rs
```

---

### Task 1: Workspace、CI、依赖检查与 term-core 网格

**Files:**
- Create: `Cargo.toml`、`rust-toolchain.toml`、`deny.toml`、`.github/workflows/ci.yml`
- Create: `crates/term-core/Cargo.toml`、`crates/term-core/src/lib.rs`、`crates/term-core/src/grid.rs`、`crates/term-core/src/width.rs`
- Test: `crates/term-core/tests/grid.rs`、`crates/term-core/tests/width.rs`

**Interfaces:**
- Consumes: 无
- Produces:
  - `term_core::grid::{Color, Attrs, Pen, CellWidth, Cell, Grid}`
  - `Pen::DEFAULT`、`Cell::BLANK`、`Cell::erased(pen: Pen) -> Cell`
  - `Grid::new(cols: u16, rows: u16) -> Grid`、`cols()`、`rows()`、`cell(x, y) -> &Cell`、`cell_mut(x, y) -> &mut Cell`、`row(y) -> &[Cell]`、`row_text(y) -> String`、`erase(y, x0, x1, pen)`、`scroll_up(top, bottom, pen)`、`scroll_down(top, bottom, pen)`、`resize(cols, rows)`
  - `term_core::width::{is_wide(c: char) -> bool, is_zero_width(c: char) -> bool}`

- [ ] **Step 1: 写 workspace 与工具链文件**

`Cargo.toml`：

```toml
[workspace]
resolver = "3"
members = ["crates/*"]

[workspace.package]
edition = "2024"
rust-version = "1.100"
publish = false

[workspace.dependencies]
berth-pty = { path = "crates/berth-pty" }
interprocess = "2.4.11"
rustix = "1.1.6"
windows-sys = "0.61"
thiserror = "2.0.21"
serde_json = "1"
tempfile = "3.27.0"

[workspace.lints.rust]
unsafe_op_in_unsafe_fn = "deny"

[workspace.lints.clippy]
all = { level = "warn", priority = -1 }
```

`tools/berth-rec` 在 Task 9 创建时再加入 `members`。

`rust-toolchain.toml`：

```toml
[toolchain]
channel = "1.100.0"
components = ["rustfmt", "clippy"]
```

`deny.toml`：

```toml
[graph]
all-features = true

[bans]
multiple-versions = "allow"
wildcards = "deny"
allow-wildcard-paths = true
deny = [
  { crate = "alacritty_terminal", reason = "ADR-0002：终端内核自研" },
  { crate = "vte", reason = "ADR-0002：终端内核自研" },
  { crate = "vtparse", reason = "ADR-0002：终端内核自研" },
  { crate = "wezterm-term", reason = "ADR-0002：终端内核自研" },
  { crate = "termwiz", reason = "ADR-0002：终端内核自研" },
  { crate = "libghostty-vt", reason = "ADR-0002：不用 libghostty" },
  { crate = "ghostty-sys", reason = "ADR-0002：不用 libghostty" },
  { crate = "portable-pty", reason = "docs/03：PTY 自研" },
  { crate = "cosmic-text", reason = "ADR-0002 / ADR-0004：渲染自研" },
  { crate = "gpui", reason = "ADR-0002 / ADR-0004：不用 GPUI" },
]
```

- [ ] **Step 2: 写 term-core 的 Cargo.toml 与 lib.rs**

`crates/term-core/Cargo.toml`：

```toml
[package]
name = "term-core"
version = "0.0.0"
edition.workspace = true
rust-version.workspace = true
publish.workspace = true

[lints]
workspace = true
```

`crates/term-core/src/lib.rs`：

```rust
//! Berth 终端内核：输入字节，输出网格状态与事件；不做 IO，不依赖任何 crate（docs/01）。

pub mod grid;
pub mod width;
```

- [ ] **Step 3: 写失败的测试**

`crates/term-core/tests/grid.rs`：

```rust
use term_core::grid::{Cell, CellWidth, Color, Grid, Pen};

#[test]
fn new_grid_is_blank() {
    let g = Grid::new(4, 2);
    assert_eq!((g.cols(), g.rows()), (4, 2));
    assert_eq!(g.row_text(0), "");
    assert_eq!(*g.cell(3, 1), Cell::BLANK);
}

#[test]
fn scroll_up_moves_rows_and_blanks_bottom() {
    let mut g = Grid::new(3, 3);
    g.cell_mut(0, 1).ch = 'b';
    g.cell_mut(0, 2).ch = 'c';
    g.scroll_up(0, 2, Pen::default());
    assert_eq!(g.row_text(0), "b");
    assert_eq!(g.row_text(1), "c");
    assert_eq!(g.row_text(2), "");
}

#[test]
fn scroll_down_within_region() {
    let mut g = Grid::new(2, 3);
    g.cell_mut(0, 0).ch = 'a';
    g.cell_mut(0, 1).ch = 'b';
    g.scroll_down(1, 2, Pen::default());
    assert_eq!(g.row_text(0), "a");
    assert_eq!(g.row_text(1), "");
    assert_eq!(g.row_text(2), "b");
}

#[test]
fn erase_keeps_background_only() {
    let mut g = Grid::new(3, 1);
    let pen = Pen { fg: Color::Indexed(1), bg: Color::Indexed(4), ..Pen::default() };
    g.cell_mut(1, 0).ch = 'x';
    g.erase(0, 0, 3, pen);
    let c = g.cell(1, 0);
    assert_eq!(c.ch, ' ');
    assert_eq!(c.pen.bg, Color::Indexed(4));
    assert_eq!(c.pen.fg, Color::Default);
}

#[test]
fn row_text_skips_wide_tail() {
    let mut g = Grid::new(4, 1);
    *g.cell_mut(0, 0) = Cell { ch: '中', pen: Pen::default(), width: CellWidth::WideHead };
    *g.cell_mut(1, 0) = Cell { ch: ' ', pen: Pen::default(), width: CellWidth::WideTail };
    g.cell_mut(2, 0).ch = 'a';
    assert_eq!(g.row_text(0), "中a");
}

#[test]
fn resize_keeps_top_left() {
    let mut g = Grid::new(3, 2);
    g.cell_mut(0, 0).ch = 'a';
    g.cell_mut(2, 1).ch = 'z';
    g.resize(2, 3);
    assert_eq!(g.rows(), 3);
    assert_eq!(g.row_text(0), "a");
    assert_eq!(g.row_text(1), "");
}
```

`crates/term-core/tests/width.rs`：

```rust
use term_core::width::{is_wide, is_zero_width};

#[test]
fn cjk_and_emoji_are_wide() {
    assert!(is_wide('中'));
    assert!(is_wide('한'));
    assert!(is_wide('😀'));
    assert!(is_wide('Ａ'));
}

#[test]
fn ascii_and_latin_are_narrow() {
    assert!(!is_wide('a'));
    assert!(!is_wide('é'));
    assert!(!is_wide('─'));
}

#[test]
fn combining_marks_are_zero_width() {
    assert!(is_zero_width('\u{0301}'));
    assert!(is_zero_width('\u{200B}'));
    assert!(is_zero_width('\u{FE0F}'));
    assert!(!is_zero_width('a'));
}
```

- [ ] **Step 4: 运行测试，确认失败**

Run: `cargo test -p term-core`
Expected: 编译失败，提示 `file not found for module grid`（或 `unresolved import term_core::grid`）。

- [ ] **Step 5: 实现 grid.rs 与 width.rs**

`crates/term-core/src/grid.rs`：

```rust
//! P0a 的网格：每个 cell 直接存字符与画笔。8 字节 Cell 与每页 style 表在 S4 实现（docs/01 第 3 节）。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attrs {
    pub bold: bool,
    pub inverse: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pen {
    pub fg: Color,
    pub bg: Color,
    pub attrs: Attrs,
}

impl Pen {
    pub const DEFAULT: Pen = Pen {
        fg: Color::Default,
        bg: Color::Default,
        attrs: Attrs { bold: false, inverse: false },
    };
}

impl Default for Pen {
    fn default() -> Self {
        Pen::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellWidth {
    Narrow,
    WideHead,
    WideTail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub pen: Pen,
    pub width: CellWidth,
}

impl Cell {
    pub const BLANK: Cell = Cell { ch: ' ', pen: Pen::DEFAULT, width: CellWidth::Narrow };

    /// 擦除后的空白 cell：保留当前背景色（BCE），其余属性复位。
    pub fn erased(pen: Pen) -> Cell {
        Cell { ch: ' ', pen: Pen { bg: pen.bg, ..Pen::DEFAULT }, width: CellWidth::Narrow }
    }
}

#[derive(Clone, Debug)]
pub struct Grid {
    cols: u16,
    rows: u16,
    cells: Vec<Cell>,
}

impl Grid {
    pub fn new(cols: u16, rows: u16) -> Grid {
        assert!(cols > 0 && rows > 0, "grid must be at least 1x1");
        Grid { cols, rows, cells: vec![Cell::BLANK; cols as usize * rows as usize] }
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    fn index(&self, x: u16, y: u16) -> usize {
        assert!(x < self.cols && y < self.rows, "cell ({x},{y}) out of bounds");
        y as usize * self.cols as usize + x as usize
    }

    pub fn cell(&self, x: u16, y: u16) -> &Cell {
        &self.cells[self.index(x, y)]
    }

    pub fn cell_mut(&mut self, x: u16, y: u16) -> &mut Cell {
        let i = self.index(x, y);
        &mut self.cells[i]
    }

    pub fn row(&self, y: u16) -> &[Cell] {
        let start = self.index(0, y);
        &self.cells[start..start + self.cols as usize]
    }

    /// 一行的可见文本：跳过宽字符尾部占位，裁掉行尾空白。
    pub fn row_text(&self, y: u16) -> String {
        let s: String = self
            .row(y)
            .iter()
            .filter(|c| c.width != CellWidth::WideTail)
            .map(|c| c.ch)
            .collect();
        s.trim_end().to_string()
    }

    /// 把第 y 行的 [x0, x1) 擦成空白。
    pub fn erase(&mut self, y: u16, x0: u16, x1: u16, pen: Pen) {
        let x1 = x1.min(self.cols);
        for x in x0.min(x1)..x1 {
            *self.cell_mut(x, y) = Cell::erased(pen);
        }
    }

    /// 在 [top, bottom] 行区域内上滚一行，底部补空白行。
    pub fn scroll_up(&mut self, top: u16, bottom: u16, pen: Pen) {
        let cols = self.cols as usize;
        let start = top as usize * cols;
        let end = (bottom as usize + 1) * cols;
        self.cells[start..end].rotate_left(cols);
        for c in &mut self.cells[end - cols..end] {
            *c = Cell::erased(pen);
        }
    }

    /// 在 [top, bottom] 行区域内下滚一行，顶部补空白行。
    pub fn scroll_down(&mut self, top: u16, bottom: u16, pen: Pen) {
        let cols = self.cols as usize;
        let start = top as usize * cols;
        let end = (bottom as usize + 1) * cols;
        self.cells[start..end].rotate_right(cols);
        for c in &mut self.cells[start..start + cols] {
            *c = Cell::erased(pen);
        }
    }

    /// 改变尺寸，保留左上角内容（P0a 不重排，重排见 docs/01 第 5 节）。
    pub fn resize(&mut self, cols: u16, rows: u16) {
        assert!(cols > 0 && rows > 0, "grid must be at least 1x1");
        let mut cells = vec![Cell::BLANK; cols as usize * rows as usize];
        for y in 0..rows.min(self.rows) {
            for x in 0..cols.min(self.cols) {
                cells[y as usize * cols as usize + x as usize] = *self.cell(x, y);
            }
        }
        self.cols = cols;
        self.rows = rows;
        self.cells = cells;
    }
}
```

`crates/term-core/src/width.rs`：

```rust
//! P0a 的宽度判断：手写的东亚宽字符与 emoji 区间。
//! 从 UCD 生成并锁定 Unicode 版本的表在 S4 实现（docs/01 第 6 节）。

pub fn is_wide(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F900..=0x1F9FF
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    )
}

pub fn is_zero_width(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x200B..=0x200F | 0xFE00..=0xFE0F)
}
```

- [ ] **Step 6: 运行测试，确认通过**

Run: `cargo test -p term-core`
Expected: `grid.rs` 6 个测试、`width.rs` 3 个测试全部 PASS。

- [ ] **Step 7: 写 CI 工作流**

`.github/workflows/ci.yml`：

```yaml
name: ci

on:
  push:
    branches: [main]
  pull_request:

jobs:
  test:
    strategy:
      fail-fast: false
      matrix:
        os: [macos-15, ubuntu-24.04, windows-2025]
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v4
      - name: Toolchain
        run: rustup toolchain install
      - uses: Swatinem/rust-cache@v2
      - name: Format
        if: runner.os == 'Linux'
        run: cargo fmt --all --check
      - name: Clippy
        run: cargo clippy --workspace --all-targets --locked -- -D warnings
      - name: Test
        run: cargo test --workspace --locked

  deny:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@v4
      - uses: EmbarkStudios/cargo-deny-action@v2
        with:
          command: check bans
```

- [ ] **Step 8: 本地跑完整检查并生成 Cargo.lock**

Run: `cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 无 clippy 警告；测试全部 PASS；仓库根目录生成 `Cargo.lock`。

- [ ] **Step 9: 提交**

```bash
git add Cargo.toml Cargo.lock rust-toolchain.toml deny.toml .github/workflows/ci.yml crates/term-core
git commit -m "build: workspace、三平台 CI、依赖检查与 term-core 网格"
```

- [ ] **Step 10（人工）: 创建 GitHub 仓库并推送，确认 CI 全绿**

Run（需要你本人的 `gh` 登录；默认私有仓库）：

```bash
gh repo create berth --private --source . --push
gh run watch
```

Expected: `ci` 工作流的 `test (macos-15)`、`test (ubuntu-24.04)`、`test (windows-2025)`、`deny` 四个作业全部成功。若 `deny` 作业报 `deny.toml` 字段不被识别，按当时 cargo-deny 版本的文档调整字段名（只改格式，不改禁止清单）。

---

### Task 2: term-core 解析器

**Files:**
- Create: `crates/term-core/src/parser.rs`
- Modify: `crates/term-core/src/lib.rs`
- Test: `crates/term-core/tests/parser.rs`

**Interfaces:**
- Consumes: 无
- Produces:
  - `term_core::parser::Perform` trait：`print(&mut self, c: char)`、`execute(&mut self, byte: u8)`、`csi_dispatch(&mut self, params: &[u16], private: Option<u8>, intermediates: &[u8], action: u8)`、`esc_dispatch(&mut self, intermediates: &[u8], byte: u8)`、`osc_dispatch(&mut self, data: &[u8])`
  - `term_core::parser::Parser`：`Parser::new()`、`feed<P: Perform>(&mut self, p: &mut P, bytes: &[u8])`
  - 常量 `MAX_PARAMS = 32`、`MAX_OSC = 4096`
  - P0a 限制：冒号与分号同样当作参数分隔符（冒号子参数分组在 S4，docs/01 第 2.3 节）

- [ ] **Step 1: 写失败的测试**

`crates/term-core/tests/parser.rs`：

```rust
use term_core::parser::{MAX_OSC, MAX_PARAMS, Parser, Perform};

#[derive(Debug, PartialEq)]
enum Ev {
    Print(char),
    Exec(u8),
    Csi(Vec<u16>, Option<u8>, Vec<u8>, char),
    Esc(Vec<u8>, char),
    Osc(Vec<u8>),
}

#[derive(Default)]
struct Rec(Vec<Ev>);

impl Perform for Rec {
    fn print(&mut self, c: char) {
        self.0.push(Ev::Print(c));
    }
    fn execute(&mut self, byte: u8) {
        self.0.push(Ev::Exec(byte));
    }
    fn csi_dispatch(&mut self, params: &[u16], private: Option<u8>, inter: &[u8], action: u8) {
        self.0.push(Ev::Csi(params.to_vec(), private, inter.to_vec(), action as char));
    }
    fn esc_dispatch(&mut self, inter: &[u8], byte: u8) {
        self.0.push(Ev::Esc(inter.to_vec(), byte as char));
    }
    fn osc_dispatch(&mut self, data: &[u8]) {
        self.0.push(Ev::Osc(data.to_vec()));
    }
}

fn parse(chunks: &[&[u8]]) -> Vec<Ev> {
    let mut p = Parser::new();
    let mut r = Rec::default();
    for c in chunks {
        p.feed(&mut r, c);
    }
    r.0
}

#[test]
fn prints_ascii_and_executes_c0() {
    assert_eq!(parse(&[b"a\r\n"]), vec![Ev::Print('a'), Ev::Exec(b'\r'), Ev::Exec(b'\n')]);
}

#[test]
fn utf8_split_across_chunks() {
    let bytes = "中".as_bytes();
    assert_eq!(parse(&[&bytes[..1], &bytes[1..]]), vec![Ev::Print('中')]);
}

#[test]
fn invalid_utf8_becomes_replacement_char() {
    assert_eq!(parse(&[b"\xff"]), vec![Ev::Print('\u{FFFD}')]);
    assert_eq!(parse(&[b"\xe4\x41"]), vec![Ev::Print('\u{FFFD}'), Ev::Print('A')]);
}

#[test]
fn csi_with_params() {
    assert_eq!(parse(&[b"\x1b[1;22H"]), vec![Ev::Csi(vec![1, 22], None, vec![], 'H')]);
}

#[test]
fn csi_empty_params_are_zero() {
    assert_eq!(parse(&[b"\x1b[;5H"]), vec![Ev::Csi(vec![0, 5], None, vec![], 'H')]);
    assert_eq!(parse(&[b"\x1b[5;H"]), vec![Ev::Csi(vec![5, 0], None, vec![], 'H')]);
    assert_eq!(parse(&[b"\x1b[H"]), vec![Ev::Csi(vec![], None, vec![], 'H')]);
}

#[test]
fn csi_private_marker() {
    assert_eq!(parse(&[b"\x1b[?25l"]), vec![Ev::Csi(vec![25], Some(b'?'), vec![], 'l')]);
}

#[test]
fn colon_is_treated_as_separator_in_p0a() {
    assert_eq!(parse(&[b"\x1b[4:3m"]), vec![Ev::Csi(vec![4, 3], None, vec![], 'm')]);
}

#[test]
fn csi_split_across_chunks() {
    assert_eq!(parse(&[b"\x1b[3", b"1m"]), vec![Ev::Csi(vec![31], None, vec![], 'm')]);
}

#[test]
fn osc_terminated_by_bel_and_st() {
    assert_eq!(parse(&[b"\x1b]2;hi\x07"]), vec![Ev::Osc(b"2;hi".to_vec())]);
    assert_eq!(parse(&[b"\x1b]0;yo\x1b\\"]), vec![Ev::Osc(b"0;yo".to_vec())]);
}

#[test]
fn can_aborts_sequence() {
    assert_eq!(parse(&[b"\x1b[31\x18x"]), vec![Ev::Print('x')]);
}

#[test]
fn c0_inside_csi_is_executed() {
    assert_eq!(
        parse(&[b"\x1b[1\r2H"]),
        vec![Ev::Exec(b'\r'), Ev::Csi(vec![12], None, vec![], 'H')]
    );
}

#[test]
fn esc_dispatch() {
    assert_eq!(parse(&[b"\x1b7"]), vec![Ev::Esc(vec![], '7')]);
    assert_eq!(parse(&[b"\x1b(B"]), vec![Ev::Esc(vec![b'('], 'B')]);
}

#[test]
fn params_are_capped() {
    let mut seq = b"\x1b[".to_vec();
    for _ in 0..40 {
        seq.extend_from_slice(b"1;");
    }
    seq.push(b'm');
    let evs = parse(&[&seq]);
    match &evs[0] {
        Ev::Csi(params, ..) => assert_eq!(params.len(), MAX_PARAMS),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn osc_is_capped() {
    let mut seq = b"\x1b]2;".to_vec();
    seq.extend(std::iter::repeat_n(b'a', MAX_OSC + 100));
    seq.push(0x07);
    match &parse(&[&seq])[0] {
        Ev::Osc(data) => assert_eq!(data.len(), MAX_OSC),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn dcs_and_apc_are_ignored() {
    assert_eq!(parse(&[b"\x1bPq#0;1;2\x1b\\a"]), vec![Ev::Print('a')]);
    assert_eq!(parse(&[b"\x1b_Gf=24\x1b\\b"]), vec![Ev::Print('b')]);
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p term-core --test parser`
Expected: 编译失败，`unresolved import term_core::parser`。

- [ ] **Step 3: 实现解析器**

`crates/term-core/src/lib.rs`：

```rust
//! Berth 终端内核：输入字节，输出网格状态与事件；不做 IO，不依赖任何 crate（docs/01）。

pub mod grid;
pub mod parser;
pub mod width;
```

`crates/term-core/src/parser.rs`：

```rust
//! VT 状态机（Paul Williams DEC 解析器的子集，docs/01 第 2.2 节）+ UTF-8 增量解码。
//! UTF-8 下 0x80–0x9F 不解释为 C1。P0a 把 `:` 当作普通参数分隔符；子参数分组在 S4。

pub const MAX_PARAMS: usize = 32;
pub const MAX_OSC: usize = 4096;

pub trait Perform {
    fn print(&mut self, c: char);
    fn execute(&mut self, byte: u8);
    fn csi_dispatch(&mut self, params: &[u16], private: Option<u8>, intermediates: &[u8], action: u8);
    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8);
    fn osc_dispatch(&mut self, data: &[u8]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    OscString,
    StringIgnore,
}

#[derive(Default)]
struct Utf8Decoder {
    buf: [u8; 4],
    len: u8,
    need: u8,
}

impl Utf8Decoder {
    fn pending(&self) -> bool {
        self.need > 0
    }

    fn reset(&mut self) {
        self.len = 0;
        self.need = 0;
    }

    /// 喂入一个 >= 0x80 的字节；凑齐一个字符时调用 `out`，非法序列输出 U+FFFD。
    fn push(&mut self, b: u8, out: &mut dyn FnMut(char)) {
        if self.need > 0 {
            if b & 0xC0 == 0x80 {
                self.buf[self.len as usize] = b;
                self.len += 1;
                self.need -= 1;
                if self.need == 0 {
                    let bytes = &self.buf[..self.len as usize];
                    let c = std::str::from_utf8(bytes)
                        .ok()
                        .and_then(|s| s.chars().next())
                        .unwrap_or('\u{FFFD}');
                    self.len = 0;
                    out(c);
                }
                return;
            }
            self.reset();
            out('\u{FFFD}');
        }
        let need = match b {
            0xC2..=0xDF => 1,
            0xE0..=0xEF => 2,
            0xF0..=0xF4 => 3,
            _ => {
                out('\u{FFFD}');
                return;
            }
        };
        self.buf[0] = b;
        self.len = 1;
        self.need = need;
    }
}

pub struct Parser {
    state: State,
    params: Vec<u16>,
    cur_param: Option<u32>,
    private: Option<u8>,
    intermediates: Vec<u8>,
    osc: Vec<u8>,
    esc_in_string: bool,
    utf8: Utf8Decoder,
}

impl Default for Parser {
    fn default() -> Self {
        Parser::new()
    }
}

impl Parser {
    pub fn new() -> Parser {
        Parser {
            state: State::Ground,
            params: Vec::with_capacity(MAX_PARAMS),
            cur_param: None,
            private: None,
            intermediates: Vec::new(),
            osc: Vec::new(),
            esc_in_string: false,
            utf8: Utf8Decoder::default(),
        }
    }

    pub fn feed<P: Perform>(&mut self, p: &mut P, bytes: &[u8]) {
        for &b in bytes {
            self.advance(p, b);
        }
    }

    fn clear(&mut self) {
        self.params.clear();
        self.cur_param = None;
        self.private = None;
        self.intermediates.clear();
    }

    fn enter_escape(&mut self) {
        self.clear();
        self.esc_in_string = false;
        self.state = State::Escape;
    }

    fn flush_utf8<P: Perform>(&mut self, p: &mut P) {
        if self.utf8.pending() {
            self.utf8.reset();
            p.print('\u{FFFD}');
        }
    }

    fn push_param(&mut self) {
        let v = self.cur_param.take().unwrap_or(0);
        if self.params.len() < MAX_PARAMS {
            self.params.push(v as u16);
        }
    }

    fn param_byte(&mut self, b: u8) {
        if b.is_ascii_digit() {
            let v = self.cur_param.unwrap_or(0) * 10 + (b - b'0') as u32;
            self.cur_param = Some(v.min(u16::MAX as u32));
        } else {
            self.push_param();
        }
    }

    fn dispatch_csi<P: Perform>(&mut self, p: &mut P, action: u8) {
        if self.cur_param.is_some() || !self.params.is_empty() {
            self.push_param();
        }
        p.csi_dispatch(&self.params, self.private, &self.intermediates, action);
        self.state = State::Ground;
    }

    fn advance<P: Perform>(&mut self, p: &mut P, b: u8) {
        let in_string = matches!(self.state, State::OscString | State::StringIgnore);
        if !in_string {
            match b {
                0x18 | 0x1A if self.state != State::Ground => {
                    self.state = State::Ground;
                    return;
                }
                0x1B => {
                    self.flush_utf8(p);
                    self.enter_escape();
                    return;
                }
                _ => {}
            }
        }
        match self.state {
            State::Ground => self.ground(p, b),
            State::Escape => match b {
                0x20..=0x2F => {
                    self.intermediates.push(b);
                    self.state = State::EscapeIntermediate;
                }
                b'[' => {
                    self.clear();
                    self.state = State::CsiEntry;
                }
                b']' => {
                    self.osc.clear();
                    self.state = State::OscString;
                }
                b'P' | b'X' | b'^' | b'_' => self.state = State::StringIgnore,
                0x30..=0x7E => {
                    p.esc_dispatch(&self.intermediates, b);
                    self.state = State::Ground;
                }
                0x00..=0x1F => p.execute(b),
                _ => self.state = State::Ground,
            },
            State::EscapeIntermediate => match b {
                0x20..=0x2F => self.intermediates.push(b),
                0x30..=0x7E => {
                    p.esc_dispatch(&self.intermediates, b);
                    self.state = State::Ground;
                }
                0x00..=0x1F => p.execute(b),
                _ => self.state = State::Ground,
            },
            State::CsiEntry => match b {
                0x3C..=0x3F => {
                    self.private = Some(b);
                    self.state = State::CsiParam;
                }
                b'0'..=b'9' | b';' | b':' => {
                    self.param_byte(b);
                    self.state = State::CsiParam;
                }
                0x20..=0x2F => {
                    self.intermediates.push(b);
                    self.state = State::CsiIntermediate;
                }
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                _ => self.state = State::CsiIgnore,
            },
            State::CsiParam => match b {
                b'0'..=b'9' | b';' | b':' => self.param_byte(b),
                0x3C..=0x3F => self.state = State::CsiIgnore,
                0x20..=0x2F => {
                    self.intermediates.push(b);
                    self.state = State::CsiIntermediate;
                }
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                _ => self.state = State::CsiIgnore,
            },
            State::CsiIntermediate => match b {
                0x20..=0x2F => self.intermediates.push(b),
                0x30..=0x3F => self.state = State::CsiIgnore,
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                _ => self.state = State::CsiIgnore,
            },
            State::CsiIgnore => match b {
                0x40..=0x7E => self.state = State::Ground,
                0x00..=0x1F => p.execute(b),
                _ => {}
            },
            State::OscString | State::StringIgnore => self.string_byte(p, b),
        }
    }

    fn string_byte<P: Perform>(&mut self, p: &mut P, b: u8) {
        let is_osc = self.state == State::OscString;
        if self.esc_in_string {
            self.esc_in_string = false;
            if b == b'\\' {
                if is_osc {
                    p.osc_dispatch(&self.osc);
                }
                self.state = State::Ground;
            } else {
                self.enter_escape();
                self.advance(p, b);
            }
            return;
        }
        match b {
            0x1B => self.esc_in_string = true,
            0x07 => {
                if is_osc {
                    p.osc_dispatch(&self.osc);
                }
                self.state = State::Ground;
            }
            _ => {
                if is_osc && self.osc.len() < MAX_OSC {
                    self.osc.push(b);
                }
            }
        }
    }

    fn ground<P: Perform>(&mut self, p: &mut P, b: u8) {
        match b {
            0x00..=0x1F | 0x7F => {
                self.flush_utf8(p);
                if b != 0x7F {
                    p.execute(b);
                }
            }
            0x20..=0x7E => {
                self.flush_utf8(p);
                p.print(b as char);
            }
            _ => self.utf8.push(b, &mut |c| p.print(c)),
        }
    }
}
```

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p term-core --test parser`
Expected: 15 个测试全部 PASS。

- [ ] **Step 5: clippy 与提交**

Run: `cargo clippy -p term-core --all-targets -- -D warnings`
Expected: 无警告。

```bash
git add crates/term-core
git commit -m "feat(term-core): VT 状态机与 UTF-8 增量解码"
```

---

### Task 3: term-core 键盘与粘贴编码

**Files:**
- Create: `crates/term-core/src/keys.rs`
- Modify: `crates/term-core/src/lib.rs`
- Test: `crates/term-core/tests/keys.rs`

**Interfaces:**
- Consumes: 无
- Produces:
  - `term_core::keys::{Key, Modifiers, KeyEvent}`：`Key` 为 `Copy`，变体 `Char(char)`、`Enter`、`Tab`、`Backspace`、`Escape`、`Up`、`Down`、`Left`、`Right`、`Home`、`End`、`PageUp`、`PageDown`、`Insert`、`Delete`、`F(u8)`；`Modifiers { shift, alt, ctrl }`；`KeyEvent { key, mods }`
  - `encode_legacy(ev: &KeyEvent, app_cursor: bool) -> Vec<u8>`
  - `encode_paste(text: &str, bracketed: bool) -> Vec<u8>`
  - 与 docs/02 第 5 节 `KeyEvent` 的差异：P0a 没有 `kind`、`text`、`shifted`、`base_layout`（Kitty 协议在 S4）

- [ ] **Step 1: 写失败的测试**

`crates/term-core/tests/keys.rs`：

```rust
use term_core::keys::{Key, KeyEvent, Modifiers, encode_legacy, encode_paste};

fn key(k: Key) -> KeyEvent {
    KeyEvent { key: k, mods: Modifiers::default() }
}

fn with(k: Key, shift: bool, alt: bool, ctrl: bool) -> KeyEvent {
    KeyEvent { key: k, mods: Modifiers { shift, alt, ctrl } }
}

#[test]
fn plain_chars_are_utf8() {
    assert_eq!(encode_legacy(&key(Key::Char('a')), false), b"a");
    assert_eq!(encode_legacy(&key(Key::Char('é')), false), "é".as_bytes());
}

#[test]
fn ctrl_and_alt_chars() {
    assert_eq!(encode_legacy(&with(Key::Char('c'), false, false, true), false), [3]);
    assert_eq!(encode_legacy(&with(Key::Char('x'), false, true, false), false), [0x1b, b'x']);
    assert_eq!(encode_legacy(&with(Key::Char('a'), false, true, true), false), [0x1b, 1]);
    assert_eq!(encode_legacy(&with(Key::Char(' '), false, false, true), false), [0]);
}

#[test]
fn editing_keys() {
    assert_eq!(encode_legacy(&key(Key::Enter), false), b"\r");
    assert_eq!(encode_legacy(&key(Key::Tab), false), b"\t");
    assert_eq!(encode_legacy(&with(Key::Tab, true, false, false), false), b"\x1b[Z");
    assert_eq!(encode_legacy(&key(Key::Backspace), false), [0x7f]);
    assert_eq!(encode_legacy(&with(Key::Backspace, false, false, true), false), [0x08]);
    assert_eq!(encode_legacy(&key(Key::Escape), false), [0x1b]);
}

#[test]
fn cursor_keys_respect_app_mode_and_modifiers() {
    assert_eq!(encode_legacy(&key(Key::Up), false), b"\x1b[A");
    assert_eq!(encode_legacy(&key(Key::Up), true), b"\x1bOA");
    assert_eq!(encode_legacy(&with(Key::Up, false, false, true), true), b"\x1b[1;5A");
    assert_eq!(encode_legacy(&with(Key::Left, true, true, false), false), b"\x1b[1;4D");
    assert_eq!(encode_legacy(&key(Key::Home), false), b"\x1b[H");
    assert_eq!(encode_legacy(&key(Key::End), true), b"\x1bOF");
}

#[test]
fn tilde_keys() {
    assert_eq!(encode_legacy(&key(Key::Delete), false), b"\x1b[3~");
    assert_eq!(encode_legacy(&with(Key::Delete, true, false, false), false), b"\x1b[3;2~");
    assert_eq!(encode_legacy(&key(Key::PageUp), false), b"\x1b[5~");
    assert_eq!(encode_legacy(&key(Key::Insert), false), b"\x1b[2~");
}

#[test]
fn function_keys() {
    assert_eq!(encode_legacy(&key(Key::F(1)), false), b"\x1bOP");
    assert_eq!(encode_legacy(&with(Key::F(4), false, false, true), false), b"\x1b[1;5S");
    assert_eq!(encode_legacy(&key(Key::F(5)), false), b"\x1b[15~");
    assert_eq!(encode_legacy(&key(Key::F(12)), false), b"\x1b[24~");
    assert!(encode_legacy(&key(Key::F(13)), false).is_empty());
}

#[test]
fn bracketed_paste_strips_end_marker() {
    assert_eq!(encode_paste("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~");
}

#[test]
fn plain_paste_converts_newlines() {
    assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc");
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p term-core --test keys`
Expected: 编译失败，`unresolved import term_core::keys`。

- [ ] **Step 3: 实现 keys.rs**

`crates/term-core/src/lib.rs`：

```rust
//! Berth 终端内核：输入字节，输出网格状态与事件；不做 IO，不依赖任何 crate（docs/01）。

pub mod grid;
pub mod keys;
pub mod parser;
pub mod width;
```

`crates/term-core/src/keys.rs`：

```rust
//! legacy 键盘编码与粘贴编码。编码只在 daemon（P0a 为客户端进程内的 term-core）里调用，
//! 依据 term-core 的权威模式状态（docs/08 第 3.2 节）。Kitty 键盘协议在 S4。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Modifiers,
}

pub fn encode_legacy(ev: &KeyEvent, app_cursor: bool) -> Vec<u8> {
    let m = ev.mods;
    let modcode = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let has_mods = modcode > 1;
    let mut out = Vec::new();
    match ev.key {
        Key::Char(c) => {
            if m.alt {
                out.push(0x1b);
            }
            if m.ctrl
                && let Some(b) = ctrl_byte(c)
            {
                out.push(b);
                return out;
            }
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
        Key::Enter => {
            if m.alt {
                out.push(0x1b);
            }
            out.push(b'\r');
        }
        Key::Tab => {
            if m.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                out.push(b'\t');
            }
        }
        Key::Backspace => {
            if m.alt {
                out.push(0x1b);
            }
            out.push(if m.ctrl { 0x08 } else { 0x7f });
        }
        Key::Escape => out.push(0x1b),
        Key::Up | Key::Down | Key::Right | Key::Left | Key::Home | Key::End => {
            let letter = match ev.key {
                Key::Up => b'A',
                Key::Down => b'B',
                Key::Right => b'C',
                Key::Left => b'D',
                Key::Home => b'H',
                _ => b'F',
            };
            if has_mods {
                out.extend_from_slice(format!("\x1b[1;{modcode}{}", letter as char).as_bytes());
            } else if app_cursor {
                out.extend_from_slice(&[0x1b, b'O', letter]);
            } else {
                out.extend_from_slice(&[0x1b, b'[', letter]);
            }
        }
        Key::Insert | Key::Delete | Key::PageUp | Key::PageDown => {
            let n = match ev.key {
                Key::Insert => 2,
                Key::Delete => 3,
                Key::PageUp => 5,
                _ => 6,
            };
            tilde(&mut out, n, has_mods, modcode);
        }
        Key::F(n @ 1..=4) => {
            let letter = b"PQRS"[(n - 1) as usize];
            if has_mods {
                out.extend_from_slice(format!("\x1b[1;{modcode}{}", letter as char).as_bytes());
            } else {
                out.extend_from_slice(&[0x1b, b'O', letter]);
            }
        }
        Key::F(n @ 5..=12) => {
            let code = [15u8, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize];
            tilde(&mut out, code, has_mods, modcode);
        }
        Key::F(_) => {}
    }
    out
}

fn tilde(out: &mut Vec<u8>, n: u8, has_mods: bool, modcode: u8) {
    if has_mods {
        out.extend_from_slice(format!("\x1b[{n};{modcode}~").as_bytes());
    } else {
        out.extend_from_slice(format!("\x1b[{n}~").as_bytes());
    }
}

fn ctrl_byte(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        '@' | ' ' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '7' | '/' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

/// 粘贴编码：bracketed paste 模式下包裹并剥掉内容里的结束标记（docs/02 第 6 节）；
/// 否则把换行统一成回车。
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let mut out = b"\x1b[200~".to_vec();
        out.extend_from_slice(text.replace("\x1b[201~", "").as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}
```

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p term-core --test keys`
Expected: 8 个测试全部 PASS。

- [ ] **Step 5: clippy 与提交**

Run: `cargo clippy -p term-core --all-targets -- -D warnings`
Expected: 无警告。

```bash
git add crates/term-core
git commit -m "feat(term-core): legacy 键盘编码与粘贴编码"
```

---

### Task 4: term-core 屏幕语义与 TermEngine

**Files:**
- Create: `crates/term-core/src/engine.rs`、`crates/term-core/src/screen.rs`、`crates/term-core/src/terminal.rs`
- Modify: `crates/term-core/src/lib.rs`
- Test: `crates/term-core/tests/terminal.rs`

**Interfaces:**
- Consumes: Task 1 的 `grid`、`width`；Task 2 的 `Parser`、`Perform`；Task 3 的 `KeyEvent`、`encode_legacy`、`encode_paste`
- Produces（计划 2 的渲染器与计划 4 的集成依赖这些名字）：
  - `term_core::TermEngine` trait：`feed(&mut self, bytes: &[u8], out: &mut Vec<TermEvent>)`、`take_replies(&mut self) -> Vec<u8>`、`resize(&mut self, cols: u16, rows: u16)`、`snapshot(&self) -> RenderGrid`、`take_delta(&mut self) -> Option<ScreenDelta>`、`encode_key(&self, ev: &KeyEvent) -> Vec<u8>`、`encode_paste(&self, text: &str) -> Vec<u8>`
  - `term_core::TermEvent { Title(String), Bell }`
  - `term_core::RenderGrid { cols: u16, rows: u16, cells: Vec<RenderCell>, cursor: Option<(u16, u16)> }`，方法 `cell(x, y) -> &RenderCell`
  - `term_core::RenderCell { ch: char, fg: Color, bg: Color, bold: bool, inverse: bool, width: CellWidth }`
  - `term_core::ScreenDelta { dirty_rows: Vec<u16>, cursor: Option<(u16, u16)> }`
  - `term_core::Terminal`：`Terminal::new(cols, rows)`、`row_text(y) -> String`、`cursor() -> (u16, u16)`
  - 与 docs/01 第 1 节的差异：`snapshot` 无 `Region` 参数（P0a 返回可见区域全量）；`take_delta` 无 `now` 参数（DEC 2026 在 S4）；`ScreenDelta` 只有脏行号（完整 `DeltaOp` 在 S1）；没有 `encode_mouse`、`mode`、`scrollback_stats`

- [ ] **Step 1: 写失败的测试**

`crates/term-core/tests/terminal.rs`：

```rust
use term_core::grid::{CellWidth, Color};
use term_core::keys::{Key, KeyEvent, Modifiers};
use term_core::{TermEngine, TermEvent, Terminal};

fn feed(t: &mut Terminal, s: &str) -> Vec<TermEvent> {
    let mut ev = Vec::new();
    t.feed(s.as_bytes(), &mut ev);
    ev
}

#[test]
fn prints_and_wraps() {
    let mut t = Terminal::new(4, 3);
    feed(&mut t, "abcde");
    assert_eq!(t.row_text(0), "abcd");
    assert_eq!(t.row_text(1), "e");
    assert_eq!(t.cursor(), (1, 1));
}

#[test]
fn wrap_pending_does_not_add_blank_line() {
    let mut t = Terminal::new(4, 3);
    feed(&mut t, "abcd");
    assert_eq!(t.cursor(), (3, 0));
    feed(&mut t, "\r\nx");
    assert_eq!(t.row_text(1), "x");
    assert_eq!(t.row_text(2), "");
}

#[test]
fn linefeed_at_bottom_scrolls() {
    let mut t = Terminal::new(5, 2);
    feed(&mut t, "a\r\nb\r\nc");
    assert_eq!(t.row_text(0), "b");
    assert_eq!(t.row_text(1), "c");
}

#[test]
fn cursor_position_and_erase_line() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "hello\x1b[1;3H\x1b[K");
    assert_eq!(t.row_text(0), "he");
    assert_eq!(t.cursor(), (2, 0));
}

#[test]
fn erase_display_clears_everything() {
    let mut t = Terminal::new(5, 2);
    feed(&mut t, "ab\r\ncd\x1b[2J");
    assert_eq!(t.row_text(0), "");
    assert_eq!(t.row_text(1), "");
}

#[test]
fn insert_and_delete_chars() {
    let mut t = Terminal::new(6, 1);
    feed(&mut t, "abcd\x1b[1;2H\x1b[P");
    assert_eq!(t.row_text(0), "acd");
    feed(&mut t, "\x1b[2@");
    assert_eq!(t.row_text(0), "a  cd");
}

#[test]
fn sgr_colors_and_attributes() {
    let mut t = Terminal::new(10, 1);
    feed(&mut t, "\x1b[31;1mX\x1b[0m\x1b[38;5;200mY\x1b[48;2;1;2;3mZ\x1b[7mW");
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).fg, Color::Indexed(1));
    assert!(g.cell(0, 0).bold);
    assert_eq!(g.cell(1, 0).fg, Color::Indexed(200));
    assert!(!g.cell(1, 0).bold);
    assert_eq!(g.cell(2, 0).bg, Color::Rgb(1, 2, 3));
    assert!(g.cell(3, 0).inverse);
}

#[test]
fn bright_colors() {
    let mut t = Terminal::new(4, 1);
    feed(&mut t, "\x1b[91;104mA");
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).fg, Color::Indexed(9));
    assert_eq!(g.cell(0, 0).bg, Color::Indexed(12));
}

#[test]
fn device_status_report() {
    let mut t = Terminal::new(10, 5);
    feed(&mut t, "\x1b[2;3H\x1b[6n\x1b[5n");
    assert_eq!(t.take_replies(), b"\x1b[2;3R\x1b[0n");
    assert!(t.take_replies().is_empty());
}

#[test]
fn device_attributes() {
    let mut t = Terminal::new(10, 5);
    feed(&mut t, "\x1b[c\x1b[>c");
    assert_eq!(t.take_replies(), b"\x1b[?62;22c\x1b[>0;0;0c");
}

#[test]
fn wide_char_at_line_end_wraps() {
    let mut t = Terminal::new(3, 2);
    feed(&mut t, "ab中");
    assert_eq!(t.row_text(0), "ab");
    assert_eq!(t.row_text(1), "中");
    let g = t.snapshot();
    assert_eq!(g.cell(0, 1).width, CellWidth::WideHead);
    assert_eq!(g.cell(1, 1).width, CellWidth::WideTail);
}

#[test]
fn title_and_bell_events() {
    let mut t = Terminal::new(10, 2);
    let ev = feed(&mut t, "\x1b]2;hello\x07\x07");
    assert_eq!(ev, vec![TermEvent::Title("hello".into()), TermEvent::Bell]);
}

#[test]
fn shrinking_keeps_cursor_row_visible() {
    let mut t = Terminal::new(5, 3);
    feed(&mut t, "1\r\n2\r\n3");
    t.resize(5, 2);
    assert_eq!(t.row_text(0), "2");
    assert_eq!(t.row_text(1), "3");
    assert_eq!(t.cursor(), (1, 1));
}

#[test]
fn delta_reports_dirty_rows_once() {
    let mut t = Terminal::new(5, 3);
    let _ = t.take_delta();
    feed(&mut t, "\x1b[2;1Hx");
    let d = t.take_delta().expect("delta");
    assert!(d.dirty_rows.contains(&1));
    assert_eq!(d.cursor, Some((1, 1)));
    assert!(t.take_delta().is_none());
}

#[test]
fn modes_affect_encoding() {
    let mut t = Terminal::new(5, 2);
    let up = KeyEvent { key: Key::Up, mods: Modifiers::default() };
    assert_eq!(t.encode_key(&up), b"\x1b[A");
    feed(&mut t, "\x1b[?1h\x1b[?2004h");
    assert_eq!(t.encode_key(&up), b"\x1bOA");
    assert_eq!(t.encode_paste("x"), b"\x1b[200~x\x1b[201~");
    feed(&mut t, "\x1b[?2004l");
    assert_eq!(t.encode_paste("x"), b"x");
}

#[test]
fn hidden_cursor_is_none_in_snapshot() {
    let mut t = Terminal::new(5, 2);
    feed(&mut t, "\x1b[?25l");
    assert_eq!(t.snapshot().cursor, None);
}

#[test]
fn save_restore_cursor_and_reverse_index() {
    let mut t = Terminal::new(5, 3);
    feed(&mut t, "\x1b[2;2H\x1b7\x1b[3;4H\x1b8");
    assert_eq!(t.cursor(), (1, 1));
    feed(&mut t, "\x1b[1;1Htop\x1bM");
    assert_eq!(t.row_text(0), "");
    assert_eq!(t.row_text(1), "top");
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p term-core --test terminal`
Expected: 编译失败，`unresolved imports term_core::TermEngine, term_core::TermEvent, term_core::Terminal`。

- [ ] **Step 3: 实现 engine.rs**

`crates/term-core/src/engine.rs`：

```rust
//! TermEngine：把持有终端状态的一方（S1 起是 daemon，P0a 是客户端进程）与具体内核隔开。
//! P0a 子集，完整形态见 docs/01 第 1 节。

use crate::grid::{CellWidth, Color};
use crate::keys::KeyEvent;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermEvent {
    Title(String),
    Bell,
}

/// 渲染器消费的单元格（计划 2）。颜色未解析：`Default` 与调色板索引由渲染器按主题解析，`inverse` 由渲染器交换前景背景。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderCell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub inverse: bool,
    pub width: CellWidth,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderGrid {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<RenderCell>,
    pub cursor: Option<(u16, u16)>,
}

impl RenderGrid {
    pub fn cell(&self, x: u16, y: u16) -> &RenderCell {
        &self.cells[y as usize * self.cols as usize + x as usize]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenDelta {
    pub dirty_rows: Vec<u16>,
    pub cursor: Option<(u16, u16)>,
}

pub trait TermEngine: Send {
    /// 喂入 PTY 输出，产生的事件追加到 `out`。
    fn feed(&mut self, bytes: &[u8], out: &mut Vec<TermEvent>);
    /// 需要写回 PTY 的应答（DA、DSR……），按产生顺序。
    fn take_replies(&mut self) -> Vec<u8>;
    fn resize(&mut self, cols: u16, rows: u16);
    /// P0a：可见区域全量。
    fn snapshot(&self) -> RenderGrid;
    /// 自上次调用以来的脏行；没有变化时返回 None。
    fn take_delta(&mut self) -> Option<ScreenDelta>;
    fn encode_key(&self, ev: &KeyEvent) -> Vec<u8>;
    fn encode_paste(&self, text: &str) -> Vec<u8>;
}
```

- [ ] **Step 4: 实现 screen.rs**

`crates/term-core/src/screen.rs`：

```rust
//! 屏幕语义：实现 Perform，处理 P0a 需要的 C0、ESC、CSI、SGR、OSC 子集。

use crate::engine::TermEvent;
use crate::grid::{Cell, CellWidth, Color, Grid, Pen};
use crate::parser::Perform;
use crate::width::{is_wide, is_zero_width};

pub(crate) struct Screen {
    pub grid: Grid,
    pub x: u16,
    pub y: u16,
    pub wrap_pending: bool,
    pub cursor_visible: bool,
    pub pen: Pen,
    pub saved: (u16, u16, Pen),
    pub scroll_top: u16,
    pub scroll_bottom: u16,
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub replies: Vec<u8>,
    pub events: Vec<TermEvent>,
    pub dirty: Vec<bool>,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Screen {
        Screen {
            grid: Grid::new(cols, rows),
            x: 0,
            y: 0,
            wrap_pending: false,
            cursor_visible: true,
            pen: Pen::DEFAULT,
            saved: (0, 0, Pen::DEFAULT),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            app_cursor: false,
            bracketed_paste: false,
            replies: Vec::new(),
            events: Vec::new(),
            dirty: vec![true; rows as usize],
        }
    }

    fn cols(&self) -> u16 {
        self.grid.cols()
    }

    fn rows(&self) -> u16 {
        self.grid.rows()
    }

    fn mark(&mut self, y: u16) {
        if let Some(d) = self.dirty.get_mut(y as usize) {
            *d = true;
        }
    }

    fn mark_all(&mut self) {
        self.dirty.iter_mut().for_each(|d| *d = true);
    }

    fn move_to(&mut self, x: u16, y: u16) {
        self.mark(self.y);
        self.x = x.min(self.cols() - 1);
        self.y = y.min(self.rows() - 1);
        self.wrap_pending = false;
        self.mark(self.y);
    }

    fn linefeed(&mut self) {
        self.wrap_pending = false;
        if self.y == self.scroll_bottom {
            self.grid.scroll_up(self.scroll_top, self.scroll_bottom, self.pen);
            self.mark_all();
        } else if self.y < self.rows() - 1 {
            self.move_to(self.x, self.y + 1);
        }
    }

    fn reverse_index(&mut self) {
        if self.y == self.scroll_top {
            self.grid.scroll_down(self.scroll_top, self.scroll_bottom, self.pen);
            self.mark_all();
        } else if self.y > 0 {
            self.move_to(self.x, self.y - 1);
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if self.y >= rows {
            let n = self.y - rows + 1;
            let bottom = self.rows() - 1;
            for _ in 0..n {
                self.grid.scroll_up(0, bottom, Pen::DEFAULT);
            }
            self.y -= n;
        }
        self.grid.resize(cols, rows);
        self.x = self.x.min(cols - 1);
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.wrap_pending = false;
        self.dirty = vec![true; rows as usize];
    }

    fn reset(&mut self) {
        let (cols, rows) = (self.cols(), self.rows());
        let replies = std::mem::take(&mut self.replies);
        let events = std::mem::take(&mut self.events);
        *self = Screen { replies, events, ..Screen::new(cols, rows) };
    }

    fn erase_display(&mut self, mode: u16) {
        let (x, y, pen, cols, rows) = (self.x, self.y, self.pen, self.cols(), self.rows());
        match mode {
            0 => {
                self.grid.erase(y, x, cols, pen);
                for r in y + 1..rows {
                    self.grid.erase(r, 0, cols, pen);
                }
            }
            1 => {
                for r in 0..y {
                    self.grid.erase(r, 0, cols, pen);
                }
                self.grid.erase(y, 0, x + 1, pen);
            }
            2 | 3 => {
                for r in 0..rows {
                    self.grid.erase(r, 0, cols, pen);
                }
            }
            _ => return,
        }
        self.mark_all();
    }

    fn erase_line(&mut self, mode: u16) {
        let (x, y, pen, cols) = (self.x, self.y, self.pen, self.cols());
        match mode {
            0 => self.grid.erase(y, x, cols, pen),
            1 => self.grid.erase(y, 0, x + 1, pen),
            2 => self.grid.erase(y, 0, cols, pen),
            _ => return,
        }
        self.mark(y);
    }

    fn insert_blanks(&mut self, n: u16) {
        let (x, y, pen, cols) = (self.x, self.y, self.pen, self.cols());
        let n = n.min(cols - x);
        for col in (x + n..cols).rev() {
            let c = *self.grid.cell(col - n, y);
            *self.grid.cell_mut(col, y) = c;
        }
        self.grid.erase(y, x, x + n, pen);
        self.mark(y);
    }

    fn delete_chars(&mut self, n: u16) {
        let (x, y, pen, cols) = (self.x, self.y, self.pen, self.cols());
        let n = n.min(cols - x);
        for col in x..cols - n {
            let c = *self.grid.cell(col + n, y);
            *self.grid.cell_mut(col, y) = c;
        }
        self.grid.erase(y, cols - n, cols, pen);
        self.mark(y);
    }

    fn sgr(&mut self, params: &[u16]) {
        if params.is_empty() {
            self.pen = Pen::DEFAULT;
            return;
        }
        let mut i = 0;
        while i < params.len() {
            let p = params[i];
            match p {
                0 => self.pen = Pen::DEFAULT,
                1 => self.pen.attrs.bold = true,
                22 => self.pen.attrs.bold = false,
                7 => self.pen.attrs.inverse = true,
                27 => self.pen.attrs.inverse = false,
                30..=37 => self.pen.fg = Color::Indexed((p - 30) as u8),
                39 => self.pen.fg = Color::Default,
                40..=47 => self.pen.bg = Color::Indexed((p - 40) as u8),
                49 => self.pen.bg = Color::Default,
                90..=97 => self.pen.fg = Color::Indexed((p - 90 + 8) as u8),
                100..=107 => self.pen.bg = Color::Indexed((p - 100 + 8) as u8),
                38 | 48 => {
                    let color = match params.get(i + 1) {
                        Some(5) => {
                            let c = params.get(i + 2).map(|&v| Color::Indexed(v.min(255) as u8));
                            i += 2;
                            c
                        }
                        Some(2) => {
                            let c = match (params.get(i + 2), params.get(i + 3), params.get(i + 4)) {
                                (Some(&r), Some(&g), Some(&b)) => Some(Color::Rgb(
                                    r.min(255) as u8,
                                    g.min(255) as u8,
                                    b.min(255) as u8,
                                )),
                                _ => None,
                            };
                            i += 4;
                            c
                        }
                        _ => None,
                    };
                    if let Some(c) = color {
                        if p == 38 {
                            self.pen.fg = c;
                        } else {
                            self.pen.bg = c;
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

impl Perform for Screen {
    fn print(&mut self, c: char) {
        if is_zero_width(c) {
            return;
        }
        let wide = is_wide(c);
        let cols = self.cols();
        if wide && cols < 2 {
            return;
        }
        if self.wrap_pending {
            self.x = 0;
            self.linefeed();
        }
        if wide && self.x == cols - 1 {
            let (x, y, pen) = (self.x, self.y, self.pen);
            self.grid.erase(y, x, x + 1, pen);
            self.x = 0;
            self.linefeed();
        }
        let (x, y) = (self.x, self.y);
        let width = if wide { CellWidth::WideHead } else { CellWidth::Narrow };
        *self.grid.cell_mut(x, y) = Cell { ch: c, pen: self.pen, width };
        if wide {
            *self.grid.cell_mut(x + 1, y) = Cell { ch: ' ', pen: self.pen, width: CellWidth::WideTail };
        }
        self.mark(y);
        let advance = if wide { 2 } else { 1 };
        if x + advance >= cols {
            self.x = cols - 1;
            self.wrap_pending = true;
        } else {
            self.x = x + advance;
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.events.push(TermEvent::Bell),
            0x08 => {
                if self.x > 0 {
                    let (x, y) = (self.x - 1, self.y);
                    self.move_to(x, y);
                } else {
                    self.wrap_pending = false;
                }
            }
            0x09 => {
                let next = (self.x / 8 + 1) * 8;
                let y = self.y;
                self.move_to(next, y);
            }
            0x0A..=0x0C => self.linefeed(),
            0x0D => {
                let y = self.y;
                self.move_to(0, y);
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &[u16], private: Option<u8>, intermediates: &[u8], action: u8) {
        if !intermediates.is_empty() {
            return;
        }
        let arg = |i: usize, default: u16| params.get(i).copied().filter(|&v| v != 0).unwrap_or(default);
        let raw = |i: usize| params.get(i).copied().unwrap_or(0);
        let (x, y) = (self.x, self.y);
        match (private, action) {
            (None, b'A') => self.move_to(x, y.saturating_sub(arg(0, 1))),
            (None, b'B') => self.move_to(x, y.saturating_add(arg(0, 1))),
            (None, b'C') => self.move_to(x.saturating_add(arg(0, 1)), y),
            (None, b'D') => self.move_to(x.saturating_sub(arg(0, 1)), y),
            (None, b'G') => self.move_to(arg(0, 1) - 1, y),
            (None, b'd') => self.move_to(x, arg(0, 1) - 1),
            (None, b'H') | (None, b'f') => self.move_to(arg(1, 1) - 1, arg(0, 1) - 1),
            (None, b'J') => self.erase_display(raw(0)),
            (None, b'K') => self.erase_line(raw(0)),
            (None, b'X') => {
                let pen = self.pen;
                self.grid.erase(y, x, x.saturating_add(arg(0, 1)), pen);
                self.mark(y);
            }
            (None, b'@') => self.insert_blanks(arg(0, 1)),
            (None, b'P') => self.delete_chars(arg(0, 1)),
            (None, b'r') => {
                let rows = self.rows();
                let top = arg(0, 1) - 1;
                let bottom = arg(1, rows).min(rows) - 1;
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                    self.move_to(0, 0);
                }
            }
            (None, b'm') => self.sgr(params),
            (None, b'n') => match raw(0) {
                5 => self.replies.extend_from_slice(b"\x1b[0n"),
                6 => {
                    let s = format!("\x1b[{};{}R", y + 1, x + 1);
                    self.replies.extend_from_slice(s.as_bytes());
                }
                _ => {}
            },
            (None, b'c') if raw(0) == 0 => self.replies.extend_from_slice(b"\x1b[?62;22c"),
            (Some(b'>'), b'c') => self.replies.extend_from_slice(b"\x1b[>0;0;0c"),
            (Some(b'?'), b'h') | (Some(b'?'), b'l') => {
                let on = action == b'h';
                for &m in params {
                    match m {
                        1 => self.app_cursor = on,
                        25 => {
                            self.cursor_visible = on;
                            self.mark(y);
                        }
                        2004 => self.bracketed_paste = on,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        if !intermediates.is_empty() {
            return;
        }
        match byte {
            b'7' => self.saved = (self.x, self.y, self.pen),
            b'8' => {
                let (x, y, pen) = self.saved;
                self.pen = pen;
                self.move_to(x, y);
            }
            b'M' => self.reverse_index(),
            b'D' => self.linefeed(),
            b'E' => {
                let y = self.y;
                self.move_to(0, y);
                self.linefeed();
            }
            b'c' => {
                self.reset();
                self.mark_all();
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, data: &[u8]) {
        let s = String::from_utf8_lossy(data);
        if let Some((code, rest)) = s.split_once(';')
            && (code == "0" || code == "2")
        {
            self.events.push(TermEvent::Title(rest.to_string()));
        }
    }
}
```

- [ ] **Step 5: 实现 terminal.rs 与 lib.rs**

`crates/term-core/src/terminal.rs`：

```rust
use crate::engine::{RenderCell, RenderGrid, ScreenDelta, TermEngine, TermEvent};
use crate::keys::{KeyEvent, encode_legacy, encode_paste};
use crate::parser::Parser;
use crate::screen::Screen;

pub struct Terminal {
    parser: Parser,
    screen: Screen,
}

impl Terminal {
    pub fn new(cols: u16, rows: u16) -> Terminal {
        Terminal { parser: Parser::new(), screen: Screen::new(cols.max(1), rows.max(1)) }
    }

    pub fn row_text(&self, y: u16) -> String {
        self.screen.grid.row_text(y)
    }

    pub fn cursor(&self) -> (u16, u16) {
        (self.screen.x, self.screen.y)
    }

    fn visible_cursor(&self) -> Option<(u16, u16)> {
        self.screen.cursor_visible.then_some((self.screen.x, self.screen.y))
    }
}

impl TermEngine for Terminal {
    fn feed(&mut self, bytes: &[u8], out: &mut Vec<TermEvent>) {
        self.parser.feed(&mut self.screen, bytes);
        out.append(&mut self.screen.events);
    }

    fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.screen.replies)
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.screen.resize(cols.max(1), rows.max(1));
    }

    fn snapshot(&self) -> RenderGrid {
        let g = &self.screen.grid;
        let mut cells = Vec::with_capacity(g.cols() as usize * g.rows() as usize);
        for y in 0..g.rows() {
            for c in g.row(y) {
                cells.push(RenderCell {
                    ch: c.ch,
                    fg: c.pen.fg,
                    bg: c.pen.bg,
                    bold: c.pen.attrs.bold,
                    inverse: c.pen.attrs.inverse,
                    width: c.width,
                });
            }
        }
        RenderGrid { cols: g.cols(), rows: g.rows(), cells, cursor: self.visible_cursor() }
    }

    fn take_delta(&mut self) -> Option<ScreenDelta> {
        let dirty_rows: Vec<u16> = self
            .screen
            .dirty
            .iter()
            .enumerate()
            .filter(|(_, d)| **d)
            .map(|(i, _)| i as u16)
            .collect();
        if dirty_rows.is_empty() {
            return None;
        }
        self.screen.dirty.iter_mut().for_each(|d| *d = false);
        Some(ScreenDelta { dirty_rows, cursor: self.visible_cursor() })
    }

    fn encode_key(&self, ev: &KeyEvent) -> Vec<u8> {
        encode_legacy(ev, self.screen.app_cursor)
    }

    fn encode_paste(&self, text: &str) -> Vec<u8> {
        encode_paste(text, self.screen.bracketed_paste)
    }
}
```

`crates/term-core/src/lib.rs`：

```rust
//! Berth 终端内核：输入字节，输出网格状态与事件；不做 IO，不依赖任何 crate（docs/01）。

pub mod engine;
pub mod grid;
pub mod keys;
pub mod parser;
mod screen;
pub mod terminal;
pub mod width;

pub use engine::{RenderCell, RenderGrid, ScreenDelta, TermEngine, TermEvent};
pub use terminal::Terminal;
```

- [ ] **Step 6: 运行测试，确认通过**

Run: `cargo test -p term-core`
Expected: `terminal.rs` 17 个测试与之前的测试全部 PASS。

- [ ] **Step 7: clippy 与提交**

Run: `cargo clippy -p term-core --all-targets -- -D warnings`
Expected: 无警告。

```bash
git add crates/term-core
git commit -m "feat(term-core): 屏幕语义子集与 TermEngine"
```

---

### Task 5: berth-pty 协议 v0、启动参数与命令行引用

**Files:**
- Create: `crates/berth-pty/Cargo.toml`、`crates/berth-pty/src/lib.rs`、`crates/berth-pty/src/protocol.rs`、`crates/berth-pty/src/spawn.rs`、`crates/berth-pty/src/cmdline.rs`
- Test: `crates/berth-pty/tests/protocol.rs`、`crates/berth-pty/tests/spawn.rs`

**Interfaces:**
- Consumes: 无
- Produces:
  - `berth_pty::protocol::{Frame, ProtocolError, PROTOCOL_VERSION, MAX_FRAME, read_frame, write_frame}`；`Frame` 变体：`Input(Vec<u8>)`、`Resize { cols: u16, rows: u16 }`、`Kill { grace_ms: u32 }`、`Bye`（客户端主动断开）、`Hello { version: u16, root_pid: u32 }`、`Output(Vec<u8>)`、`Exited { code: i32 }`；`Frame::encode(&self) -> Vec<u8>`
  - `berth_pty::spawn::{SpawnSpec, to_args, parse_args}`：`SpawnSpec { argv: Vec<OsString>, cwd: PathBuf, env: Vec<(OsString, OsString)>, cols: u16, rows: u16 }`；`to_args(spec: &SpawnSpec, socket: &str) -> Vec<OsString>`；`parse_args(args: impl IntoIterator<Item = OsString>) -> Result<(SpawnSpec, String), String>`
  - `berth_pty::cmdline::build_command_line(argv: &[OsString]) -> String`
  - 与 docs/03 第 4 节 `SpawnSpec` 的差异：用 `cols/rows` 代替 `GridSize`，没有 `pane_tag`（S1）

- [ ] **Step 1: 写 Cargo.toml 与 lib.rs**

`crates/berth-pty/Cargo.toml`：

```toml
[package]
name = "berth-pty"
version = "0.0.0"
edition.workspace = true
rust-version.workspace = true
publish.workspace = true

[dependencies]
thiserror = { workspace = true }

[lints]
workspace = true
```

`crates/berth-pty/src/lib.rs`：

```rust
//! berth-pty：每个 pane 一个的 PTY 持有进程（ADR-0009）。不含解析器，不引入异步运行时。

pub mod cmdline;
pub mod protocol;
pub mod spawn;
```

- [ ] **Step 2: 写失败的测试**

`crates/berth-pty/tests/protocol.rs`：

```rust
use berth_pty::protocol::{Frame, MAX_FRAME, ProtocolError, read_frame, write_frame};
use std::io::Cursor;

fn roundtrip(f: Frame) {
    let mut buf = Vec::new();
    write_frame(&mut buf, &f).unwrap();
    let got = read_frame(&mut Cursor::new(buf)).unwrap();
    assert_eq!(got, f);
}

#[test]
fn all_frames_roundtrip() {
    roundtrip(Frame::Input(b"ls\r".to_vec()));
    roundtrip(Frame::Input(Vec::new()));
    roundtrip(Frame::Resize { cols: 120, rows: 40 });
    roundtrip(Frame::Kill { grace_ms: 2000 });
    roundtrip(Frame::Bye);
    roundtrip(Frame::Hello { version: 0, root_pid: 4242 });
    roundtrip(Frame::Output(vec![0x1b, b'[', b'm']));
    roundtrip(Frame::Exited { code: -1 });
}

#[test]
fn frames_are_length_prefixed_little_endian() {
    let bytes = Frame::Resize { cols: 1, rows: 2 }.encode();
    assert_eq!(bytes, vec![5, 0, 0, 0, 0x02, 1, 0, 2, 0]);
}

#[test]
fn oversized_frame_is_rejected() {
    let mut buf = (MAX_FRAME + 1).to_le_bytes().to_vec();
    buf.push(0x01);
    assert!(matches!(read_frame(&mut Cursor::new(buf)), Err(ProtocolError::TooLarge(_))));
}

#[test]
fn unknown_kind_is_rejected() {
    let buf = vec![1, 0, 0, 0, 0x7f];
    assert!(matches!(read_frame(&mut Cursor::new(buf)), Err(ProtocolError::UnknownKind(0x7f))));
}

#[test]
fn malformed_payload_is_rejected() {
    let buf = vec![2, 0, 0, 0, 0x02, 9];
    assert!(matches!(read_frame(&mut Cursor::new(buf)), Err(ProtocolError::Malformed(0x02))));
}

#[test]
fn truncated_stream_is_io_error() {
    let buf = vec![9, 0, 0, 0, 0x82, 1];
    assert!(matches!(read_frame(&mut Cursor::new(buf)), Err(ProtocolError::Io(_))));
}
```

`crates/berth-pty/tests/spawn.rs`：

```rust
use berth_pty::cmdline::build_command_line;
use berth_pty::spawn::{SpawnSpec, parse_args, to_args};
use std::ffi::OsString;
use std::path::PathBuf;

fn os(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}

#[test]
fn spawn_args_roundtrip() {
    let spec = SpawnSpec {
        argv: os(&["/bin/zsh", "-l", "--", "x"]),
        cwd: PathBuf::from("/tmp/work dir"),
        env: vec![(OsString::from("A"), OsString::from("1=2"))],
        cols: 100,
        rows: 30,
    };
    let args = to_args(&spec, "/tmp/s.sock");
    let (got, socket) = parse_args(args).unwrap();
    assert_eq!(socket, "/tmp/s.sock");
    assert_eq!(got.argv, spec.argv);
    assert_eq!(got.cwd, spec.cwd);
    assert_eq!(got.env, spec.env);
    assert_eq!((got.cols, got.rows), (100, 30));
}

#[test]
fn missing_command_is_an_error() {
    let err = parse_args(os(&["--socket", "s", "--cwd", "/", "--cols", "80", "--rows", "24"])).unwrap_err();
    assert!(err.contains("command"), "{err}");
}

#[test]
fn windows_command_line_quoting() {
    assert_eq!(build_command_line(&os(&["cmd.exe", "/c", "echo hi"])), r#"cmd.exe /c "echo hi""#);
    assert_eq!(build_command_line(&os(&["a", ""])), r#"a """#);
    assert_eq!(build_command_line(&os(&[r#"say "x""#])), r#""say \"x\"""#);
    assert_eq!(build_command_line(&os(&[r"C:\dir with space\"])), r#""C:\dir with space\\""#);
}
```

- [ ] **Step 3: 运行测试，确认失败**

Run: `cargo test -p berth-pty`
Expected: 编译失败，找不到 `protocol`、`spawn`、`cmdline` 模块文件。

- [ ] **Step 4: 实现 protocol.rs**

`crates/berth-pty/src/protocol.rs`：

```rust
//! 持有进程协议 v0：客户端（P0a 为 berth-app，S1 起为 berthd）与 berth-pty 之间。
//! 帧格式：len: u32 小端（含 kind，不含自身）| kind: u8 | payload。S1 正式版本化（ADR-0009、R18）。

use std::io::{self, Read, Write};

pub const PROTOCOL_VERSION: u16 = 0;
pub const MAX_FRAME: u32 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    /// 客户端 → 持有进程：写入 PTY 的字节（已由 term-core 编码）。
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Kill { grace_ms: u32 },
    /// 客户端主动断开：持有进程收到后关闭这条连接，进程继续运行。
    Bye,
    /// 持有进程 → 客户端：连接建立后的第一帧。
    Hello { version: u16, root_pid: u32 },
    Output(Vec<u8>),
    Exited { code: i32 },
}

mod kind {
    pub const INPUT: u8 = 0x01;
    pub const RESIZE: u8 = 0x02;
    pub const KILL: u8 = 0x03;
    pub const BYE: u8 = 0x04;
    pub const HELLO: u8 = 0x81;
    pub const OUTPUT: u8 = 0x82;
    pub const EXITED: u8 = 0x83;
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("frame too large: {0} bytes")]
    TooLarge(u32),
    #[error("unknown frame kind 0x{0:02x}")]
    UnknownKind(u8),
    #[error("malformed payload for frame kind 0x{0:02x}")]
    Malformed(u8),
    #[error("unsupported protocol version {0}")]
    Version(u16),
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let (k, payload): (u8, Vec<u8>) = match self {
            Frame::Input(b) => (kind::INPUT, b.clone()),
            Frame::Resize { cols, rows } => (kind::RESIZE, [cols.to_le_bytes(), rows.to_le_bytes()].concat()),
            Frame::Kill { grace_ms } => (kind::KILL, grace_ms.to_le_bytes().to_vec()),
            Frame::Bye => (kind::BYE, Vec::new()),
            Frame::Hello { version, root_pid } => {
                (kind::HELLO, [&version.to_le_bytes()[..], &root_pid.to_le_bytes()[..]].concat())
            }
            Frame::Output(b) => (kind::OUTPUT, b.clone()),
            Frame::Exited { code } => (kind::EXITED, code.to_le_bytes().to_vec()),
        };
        let mut out = Vec::with_capacity(5 + payload.len());
        out.extend_from_slice(&(payload.len() as u32 + 1).to_le_bytes());
        out.push(k);
        out.extend_from_slice(&payload);
        out
    }

    fn decode(k: u8, p: &[u8]) -> Result<Frame, ProtocolError> {
        let bad = || ProtocolError::Malformed(k);
        Ok(match k {
            kind::INPUT => Frame::Input(p.to_vec()),
            kind::OUTPUT => Frame::Output(p.to_vec()),
            kind::RESIZE => {
                let a: [u8; 4] = p.try_into().map_err(|_| bad())?;
                Frame::Resize { cols: u16::from_le_bytes([a[0], a[1]]), rows: u16::from_le_bytes([a[2], a[3]]) }
            }
            kind::KILL => Frame::Kill { grace_ms: u32::from_le_bytes(p.try_into().map_err(|_| bad())?) },
            kind::BYE if p.is_empty() => Frame::Bye,
            kind::BYE => return Err(bad()),
            kind::HELLO => {
                let a: [u8; 6] = p.try_into().map_err(|_| bad())?;
                Frame::Hello {
                    version: u16::from_le_bytes([a[0], a[1]]),
                    root_pid: u32::from_le_bytes([a[2], a[3], a[4], a[5]]),
                }
            }
            kind::EXITED => Frame::Exited { code: i32::from_le_bytes(p.try_into().map_err(|_| bad())?) },
            other => return Err(ProtocolError::UnknownKind(other)),
        })
    }
}

pub fn write_frame(w: &mut impl Write, f: &Frame) -> io::Result<()> {
    w.write_all(&f.encode())?;
    w.flush()
}

pub fn read_frame(r: &mut impl Read) -> Result<Frame, ProtocolError> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len);
    if len == 0 {
        return Err(ProtocolError::Malformed(0));
    }
    if len > MAX_FRAME {
        return Err(ProtocolError::TooLarge(len));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Frame::decode(buf[0], &buf[1..])
}
```

- [ ] **Step 5: 实现 spawn.rs 与 cmdline.rs**

`crates/berth-pty/src/spawn.rs`：

```rust
//! 启动规格与 berth-pty 可执行文件的命令行参数。
//! 参数格式：--socket S --cwd D --cols C --rows R [--env K=V]... -- ARGV...

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnSpec {
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub cols: u16,
    pub rows: u16,
}

pub fn to_args(spec: &SpawnSpec, socket: &str) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec![
        "--socket".into(),
        socket.into(),
        "--cwd".into(),
        spec.cwd.clone().into_os_string(),
        "--cols".into(),
        spec.cols.to_string().into(),
        "--rows".into(),
        spec.rows.to_string().into(),
    ];
    for (k, v) in &spec.env {
        let mut kv = k.clone();
        kv.push("=");
        kv.push(v);
        a.push("--env".into());
        a.push(kv);
    }
    a.push("--".into());
    a.extend(spec.argv.iter().cloned());
    a
}

pub fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<(SpawnSpec, String), String> {
    let mut it = args.into_iter();
    let (mut socket, mut cwd, mut cols, mut rows) = (None, None, None, None);
    let mut env = Vec::new();
    let mut argv = Vec::new();
    while let Some(a) = it.next() {
        let a = a.to_string_lossy().into_owned();
        match a.as_str() {
            "--socket" => socket = Some(next_value(&mut it, "--socket")?.to_string_lossy().into_owned()),
            "--cwd" => cwd = Some(PathBuf::from(next_value(&mut it, "--cwd")?)),
            "--cols" => cols = Some(parse_u16(&next_value(&mut it, "--cols")?)?),
            "--rows" => rows = Some(parse_u16(&next_value(&mut it, "--rows")?)?),
            "--env" => {
                let kv = next_value(&mut it, "--env")?.to_string_lossy().into_owned();
                let (k, v) = kv.split_once('=').ok_or_else(|| format!("bad --env {kv:?}"))?;
                env.push((OsString::from(k), OsString::from(v)));
            }
            "--" => {
                argv.extend(it.by_ref());
                break;
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if argv.is_empty() {
        return Err("missing command after --".into());
    }
    let spec = SpawnSpec {
        argv,
        cwd: cwd.ok_or("missing --cwd")?,
        env,
        cols: cols.ok_or("missing --cols")?,
        rows: rows.ok_or("missing --rows")?,
    };
    Ok((spec, socket.ok_or("missing --socket")?))
}

fn next_value(it: &mut impl Iterator<Item = OsString>, name: &str) -> Result<OsString, String> {
    it.next().ok_or_else(|| format!("missing value for {name}"))
}

fn parse_u16(v: &OsString) -> Result<u16, String> {
    v.to_string_lossy().parse().map_err(|_| format!("not a number: {v:?}"))
}
```

`crates/berth-pty/src/cmdline.rs`：

```rust
//! 按 MSVC 运行时的规则把 argv 拼成 Windows 命令行（CreateProcessW 用）。全平台编译，便于测试。

use std::ffi::OsString;

pub fn build_command_line(argv: &[OsString]) -> String {
    let mut out = String::new();
    for (i, a) in argv.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        quote_arg(&a.to_string_lossy(), &mut out);
    }
    out
}

fn quote_arg(arg: &str, out: &mut String) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}
```

- [ ] **Step 6: 运行测试，确认通过**

Run: `cargo test -p berth-pty`
Expected: `protocol.rs` 6 个、`spawn.rs` 3 个测试全部 PASS。

- [ ] **Step 7: clippy 与提交**

Run: `cargo clippy -p berth-pty --all-targets -- -D warnings`
Expected: 无警告。

```bash
git add crates/berth-pty Cargo.lock
git commit -m "feat(berth-pty): 持有进程协议 v0、启动参数与命令行引用"
```

---

### Task 6: berth-pty Unix PTY 后端

**Files:**
- Create: `crates/berth-pty/src/pty/mod.rs`、`crates/berth-pty/src/pty/unix.rs`
- Modify: `crates/berth-pty/Cargo.toml`、`crates/berth-pty/src/lib.rs`
- Test: `crates/berth-pty/tests/pty_unix.rs`

**Interfaces:**
- Consumes: Task 5 的 `SpawnSpec`
- Produces（Task 7 的 Windows 实现必须提供同名同签名的方法）：
  - `berth_pty::pty::Pty`
  - `Pty::spawn(spec: &SpawnSpec) -> io::Result<Pty>`
  - `reader(&self) -> io::Result<Box<dyn Read + Send>>`、`writer(&self) -> io::Result<Box<dyn Write + Send>>`
  - `resize(&self, cols: u16, rows: u16) -> io::Result<()>`
  - `root_pid(&self) -> u32`
  - `wait(&self) -> io::Result<i32>`：阻塞到根进程退出，返回退出码（Unix 被信号杀死时为 128 + 信号号）
  - `kill_tree(&self, grace: Duration) -> io::Result<()>`：先温和结束，宽限期后强制结束整棵进程树
  - `Pty` 为 `Send + Sync`，可以放进 `Arc` 跨线程共享

- [ ] **Step 1: 加依赖并声明模块**

`crates/berth-pty/Cargo.toml` 追加：

```toml
[target.'cfg(unix)'.dependencies]
rustix = { workspace = true, features = ["pty", "process", "termios", "fs", "stdio"] }
```

`crates/berth-pty/src/lib.rs`：

```rust
//! berth-pty：每个 pane 一个的 PTY 持有进程（ADR-0009）。不含解析器，不引入异步运行时。

pub mod cmdline;
pub mod protocol;
pub mod pty;
pub mod spawn;
```

`crates/berth-pty/src/pty/mod.rs`：

```rust
//! 按平台导出 `Pty`。各平台实现提供相同的方法集（见计划 Task 6 的 Interfaces）。

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::Pty;
```

- [ ] **Step 2: 写失败的测试**

`crates/berth-pty/tests/pty_unix.rs`：

```rust
#![cfg(unix)]

use berth_pty::pty::Pty;
use berth_pty::spawn::SpawnSpec;
use std::ffi::OsString;
use std::io::Read;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

fn sh(script: &str, cols: u16, rows: u16) -> SpawnSpec {
    SpawnSpec {
        argv: vec![OsString::from("/bin/sh"), OsString::from("-c"), OsString::from(script)],
        cwd: std::env::temp_dir(),
        env: vec![],
        cols,
        rows,
    }
}

/// 后台读取直到 EOF 或找到 needle（needle 为空则一直读到 EOF），最长 timeout。
fn read_until(mut r: Box<dyn Read + Send>, needle: &str, timeout: Duration) -> String {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(b) => {
                out.extend(b);
                if !needle.is_empty() && String::from_utf8_lossy(&out).contains(needle) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn runs_command_and_reports_exit_code() {
    let pty = Pty::spawn(&sh("printf hello; exit 3", 80, 24)).unwrap();
    let out = read_until(pty.reader().unwrap(), "", Duration::from_secs(10));
    assert!(out.contains("hello"), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 3);
}

#[test]
fn child_sees_terminal_size_and_resize() {
    let pty = Pty::spawn(&sh("sleep 1; stty size", 80, 24)).unwrap();
    pty.resize(100, 30).unwrap();
    let out = read_until(pty.reader().unwrap(), "30 100", Duration::from_secs(10));
    assert!(out.contains("30 100"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn child_has_controlling_terminal() {
    let pty = Pty::spawn(&sh("tty", 80, 24)).unwrap();
    let out = read_until(pty.reader().unwrap(), "", Duration::from_secs(10));
    assert!(out.contains("/dev/"), "{out:?}");
    assert!(!out.contains("not a tty"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn kill_tree_kills_background_children() {
    let pty = Pty::spawn(&sh("sleep 100 & echo pid=$!; wait", 80, 24)).unwrap();
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let pid: i32 = out
        .split("pid=")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no pid in {out:?}"));
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    let grandchild = rustix::process::Pid::from_raw(pid).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while rustix::process::test_kill_process(grandchild).is_ok() {
        assert!(Instant::now() < deadline, "grandchild {pid} still alive");
        thread::sleep(Duration::from_millis(50));
    }
}
```

- [ ] **Step 3: 运行测试，确认失败**

Run: `cargo test -p berth-pty --test pty_unix`
Expected: 编译失败，`unresolved import berth_pty::pty::Pty`（`unix.rs` 不存在）。

- [ ] **Step 4: 实现 unix.rs**

`crates/berth-pty/src/pty/unix.rs`：

```rust
//! Unix PTY：posix_openpt + 子进程 setsid / TIOCSCTTY；回收整个进程组。
//! P0a 用进程组结束整棵树；cgroup / subreaper / 轮询的完整回收在 S1（docs/03 第 5 节）。

use crate::spawn::SpawnSpec;
use rustix::fs::{Mode, OFlags};
use rustix::process::{Pid, Signal, kill_process_group};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

pub struct Pty {
    master: OwnedFd,
    child: Mutex<Child>,
    pid: u32,
}

fn set_winsize(fd: &OwnedFd, cols: u16, rows: u16) -> io::Result<()> {
    tcsetwinsize(fd, Winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 })?;
    Ok(())
}

impl Pty {
    pub fn spawn(spec: &SpawnSpec) -> io::Result<Pty> {
        let (prog, args) = spec
            .argv
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty argv"))?;
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let name = ptsname(&master, Vec::new())?;
        let slave = rustix::fs::open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        set_winsize(&master, spec.cols, spec.rows)?;

        let mut cmd = Command::new(prog);
        cmd.args(args)
            .current_dir(&spec.cwd)
            .env("TERM", "xterm-256color")
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // SAFETY: 闭包只调用 async-signal-safe 的系统调用。std 在调用闭包前已把 stdio dup2 到从设备。
        unsafe {
            cmd.pre_exec(|| {
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        let pid = child.id();
        Ok(Pty { master, child: Mutex::new(child), pid })
    }

    pub fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(File::from(self.master.try_clone()?)))
    }

    pub fn writer(&self) -> io::Result<Box<dyn Write + Send>> {
        Ok(Box::new(File::from(self.master.try_clone()?)))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        set_winsize(&self.master, cols, rows)
    }

    pub fn root_pid(&self) -> u32 {
        self.pid
    }

    pub fn wait(&self) -> io::Result<i32> {
        let status = self.child.lock().expect("child mutex poisoned").wait()?;
        Ok(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
    }

    pub fn kill_tree(&self, grace: Duration) -> io::Result<()> {
        let pgid = Pid::from_raw(self.pid as i32).ok_or_else(|| io::Error::other("invalid pid"))?;
        let _ = kill_process_group(pgid, Signal::HUP);
        std::thread::sleep(grace);
        let _ = kill_process_group(pgid, Signal::KILL);
        Ok(())
    }
}
```

- [ ] **Step 5: 运行测试，确认通过（macOS 本机与 Linux CI）**

Run: `cargo test -p berth-pty --test pty_unix`
Expected: 4 个测试全部 PASS。若某个 rustix 函数在 1.1.6 中签名或路径不同（例如 `Signal::HUP` 的命名），按 docs.rs 调整，不改测试。

- [ ] **Step 6: 确认 Windows 仍可编译**

Run: `cargo check -p berth-pty --target x86_64-pc-windows-msvc`（若本机未安装该 target，跳过此步，以 CI 的 windows 作业为准）
Expected: 编译通过（`pty` 模块在 Windows 上为空，`pty_unix.rs` 整个文件被 `cfg(unix)` 排除）。

- [ ] **Step 7: clippy 与提交**

Run: `cargo clippy -p berth-pty --all-targets -- -D warnings`
Expected: 无警告。

```bash
git add crates/berth-pty Cargo.lock
git commit -m "feat(berth-pty): Unix PTY 后端"
```

---

### Task 7: berth-pty Windows ConPTY 后端（随包 ConPTY 优先）

**Files:**
- Create: `crates/berth-pty/src/pty/windows.rs`、`scripts/fetch-conpty.ps1`
- Modify: `crates/berth-pty/Cargo.toml`、`crates/berth-pty/src/pty/mod.rs`、`.github/workflows/ci.yml`
- Test: `crates/berth-pty/tests/pty_windows.rs`

**Interfaces:**
- Consumes: Task 5 的 `SpawnSpec`、`build_command_line`；Task 6 定义的 `Pty` 方法集
- Produces:
  - Windows 上的 `berth_pty::pty::Pty`，方法集与 Task 6 完全相同
  - 额外导出 `berth_pty::pty::{ConptySource, conpty_source() -> io::Result<ConptySource>}`（仅 Windows），`ConptySource::{Bundled(PathBuf), System}`，供计划 4 的诊断输出
  - ConPTY 加载顺序：环境变量 `BERTH_CONPTY_DIR` → 可执行文件所在目录（两处都要求 `conpty.dll` 与 `OpenConsole.exe` 同时存在）→ 系统 `kernel32.dll`

- [ ] **Step 1: 加依赖并导出模块**

`crates/berth-pty/Cargo.toml` 追加：

```toml
[target.'cfg(windows)'.dependencies]
windows-sys = { workspace = true, features = [
  "Win32_Foundation",
  "Win32_Security",
  "Win32_System_Console",
  "Win32_System_JobObjects",
  "Win32_System_LibraryLoader",
  "Win32_System_Pipes",
  "Win32_System_Threading",
] }
```

`crates/berth-pty/src/pty/mod.rs`：

```rust
//! 按平台导出 `Pty`。各平台实现提供相同的方法集（见计划 Task 6 的 Interfaces）。

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::Pty;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{ConptySource, Pty, conpty_source};
```

- [ ] **Step 2: 写失败的测试**

`crates/berth-pty/tests/pty_windows.rs`：

```rust
#![cfg(windows)]

use berth_pty::pty::{ConptySource, Pty, conpty_source};
use berth_pty::spawn::SpawnSpec;
use std::ffi::OsString;
use std::io::Read;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

fn cmd(args: &[&str]) -> SpawnSpec {
    SpawnSpec {
        argv: args.iter().map(OsString::from).collect(),
        cwd: std::env::temp_dir(),
        env: vec![],
        cols: 80,
        rows: 24,
    }
}

fn read_until(mut r: Box<dyn Read + Send>, needle: &str, timeout: Duration) -> String {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(b) => {
                out.extend(b);
                if !needle.is_empty() && String::from_utf8_lossy(&out).contains(needle) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn uses_bundled_conpty_when_configured() {
    let source = conpty_source().unwrap();
    if std::env::var_os("BERTH_CONPTY_DIR").is_some() {
        assert!(matches!(source, ConptySource::Bundled(_)), "{source:?}");
    }
}

#[test]
fn runs_command_and_reports_exit_code() {
    let pty = Pty::spawn(&cmd(&["cmd.exe", "/c", "echo hello& exit 3"])).unwrap();
    let out = read_until(pty.reader().unwrap(), "hello", Duration::from_secs(20));
    assert!(out.contains("hello"), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 3);
}

#[test]
fn resize_succeeds() {
    let pty = Pty::spawn(&cmd(&["cmd.exe", "/c", "ping -n 3 127.0.0.1 >NUL"])).unwrap();
    pty.resize(120, 40).unwrap();
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
}

#[test]
fn kill_tree_terminates_process_tree() {
    let pty = Pty::spawn(&cmd(&["cmd.exe", "/c", "ping -n 60 127.0.0.1 >NUL"])).unwrap();
    let start = Instant::now();
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    assert!(start.elapsed() < Duration::from_secs(10));
}
```

- [ ] **Step 3: 运行测试，确认失败（Windows CI）**

把 Step 1–2 推到一个分支并打开 PR（或在 Windows 机器 / 虚拟机上运行 `cargo test -p berth-pty --test pty_windows`）。
Expected: windows 作业编译失败，`file not found for module windows`。

- [ ] **Step 4: 实现 windows.rs**

`crates/berth-pty/src/pty/windows.rs`：

```rust
//! Windows ConPTY：优先加载随包的 conpty.dll（需同目录的 OpenConsole.exe），否则用系统 kernel32。
//! 子进程用 PROC_THREAD_ATTRIBUTE_JOB_LIST 直接放进 KILL_ON_JOB_CLOSE 的 Job Object（docs/03 第 5.3 节）。

use crate::cmdline::build_command_line;
use crate::spawn::SpawnSpec;
use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::Duration;
use windows_sys::Win32::Foundation::{HANDLE, HMODULE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTUPINFOEXW,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> i32;
type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> i32;
type CloseFn = unsafe extern "system" fn(HPCON);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConptySource {
    Bundled(PathBuf),
    System,
}

struct ConptyApi {
    create: CreateFn,
    resize: ResizeFn,
    close: CloseFn,
    source: ConptySource,
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

impl ConptyApi {
    fn load() -> io::Result<ConptyApi> {
        for dir in candidate_dirs() {
            if dir.join("conpty.dll").exists() && dir.join("OpenConsole.exe").exists() {
                // SAFETY: 传入以 NUL 结尾的宽字符串。
                let module = unsafe { LoadLibraryW(wide(dir.join("conpty.dll").as_os_str()).as_ptr()) };
                // SAFETY: module 来自 LoadLibraryW；符号签名与 conpty.dll 导出一致。
                if let Some(api) = unsafe { Self::from_module(module, ConptySource::Bundled(dir.clone())) } {
                    return Ok(api);
                }
            }
        }
        // SAFETY: kernel32 始终已加载。
        let k32 = unsafe { GetModuleHandleW(wide(OsStr::new("kernel32.dll")).as_ptr()) };
        // SAFETY: 同上。
        unsafe { Self::from_module(k32, ConptySource::System) }
            .ok_or_else(|| io::Error::other("CreatePseudoConsole is not available"))
    }

    /// # Safety
    /// `module` 必须是有效模块句柄或空。
    unsafe fn from_module(module: HMODULE, source: ConptySource) -> Option<ConptyApi> {
        if module.is_null() {
            return None;
        }
        // SAFETY: 符号名以 NUL 结尾；transmute 到与导出一致的函数签名。
        unsafe {
            let create = GetProcAddress(module, c"CreatePseudoConsole".as_ptr().cast())?;
            let resize = GetProcAddress(module, c"ResizePseudoConsole".as_ptr().cast())?;
            let close = GetProcAddress(module, c"ClosePseudoConsole".as_ptr().cast())?;
            Some(ConptyApi {
                create: std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateFn>(create),
                resize: std::mem::transmute::<unsafe extern "system" fn() -> isize, ResizeFn>(resize),
                close: std::mem::transmute::<unsafe extern "system" fn() -> isize, CloseFn>(close),
                source,
            })
        }
    }
}

fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("BERTH_CONPTY_DIR") {
        dirs.push(PathBuf::from(d));
    }
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        dirs.push(d);
    }
    dirs
}

pub fn conpty_source() -> io::Result<ConptySource> {
    ConptyApi::load().map(|api| api.source)
}

struct Hpcon(HPCON);
// SAFETY: HPCON 是不透明句柄，ConPTY 允许跨线程调用 Resize/Close；访问由 Mutex 串行化。
unsafe impl Send for Hpcon {}

pub struct Pty {
    api: ConptyApi,
    hpc: Mutex<Option<Hpcon>>,
    input: File,
    output: File,
    process: OwnedHandle,
    job: OwnedHandle,
    pid: u32,
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut r, mut w): (HANDLE, HANDLE) = (null_mut(), null_mut());
    // SAFETY: 输出参数指向本地变量。
    if unsafe { CreatePipe(&mut r, &mut w, null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreatePipe 成功后两个句柄归我们所有。
    Ok(unsafe { (OwnedHandle::from_raw_handle(r as RawHandle), OwnedHandle::from_raw_handle(w as RawHandle)) })
}

fn kill_on_close_job() -> io::Result<OwnedHandle> {
    // SAFETY: 无名 Job，默认安全属性。
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW 成功后句柄归我们所有。
    let job = unsafe { OwnedHandle::from_raw_handle(job as RawHandle) };
    // SAFETY: 结构体全零是合法初值。
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: 指针与长度描述同一个结构体。
    let ok = unsafe {
        SetInformationJobObject(
            job.as_raw_handle() as HANDLE,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

impl Pty {
    pub fn spawn(spec: &SpawnSpec) -> io::Result<Pty> {
        if spec.argv.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty argv"));
        }
        let api = ConptyApi::load()?;
        for (k, v) in &spec.env {
            // SAFETY: 持有进程是该 pane 专用的，修改自身环境发生在创建任何线程之前。
            unsafe { std::env::set_var(k, v) };
        }
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let size = COORD { X: spec.cols as i16, Y: spec.rows as i16 };
        let mut hpc: HPCON = unsafe { zeroed() };
        // SAFETY: 句柄有效；hpc 是输出参数。
        let hr = unsafe {
            (api.create)(size, in_read.as_raw_handle() as HANDLE, out_write.as_raw_handle() as HANDLE, 0, &mut hpc)
        };
        drop(in_read);
        drop(out_write);
        if hr < 0 {
            return Err(io::Error::other(format!("CreatePseudoConsole failed: 0x{:08x}", hr as u32)));
        }
        let job = match kill_on_close_job() {
            Ok(j) => j,
            Err(e) => {
                // SAFETY: hpc 来自成功的 CreatePseudoConsole。
                unsafe { (api.close)(hpc) };
                return Err(e);
            }
        };
        let spawned = spawn_attached(spec, hpc, &job);
        let (process, pid) = match spawned {
            Ok(v) => v,
            Err(e) => {
                // SAFETY: 同上。
                unsafe { (api.close)(hpc) };
                return Err(e);
            }
        };
        Ok(Pty {
            api,
            hpc: Mutex::new(Some(Hpcon(hpc))),
            input: File::from(in_write),
            output: File::from(out_read),
            process,
            job,
            pid,
        })
    }

    pub fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(self.output.try_clone()?))
    }

    pub fn writer(&self) -> io::Result<Box<dyn Write + Send>> {
        Ok(Box::new(self.input.try_clone()?))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let guard = self.hpc.lock().expect("hpc mutex poisoned");
        let Some(h) = guard.as_ref() else { return Ok(()) };
        // SAFETY: h 来自成功的 CreatePseudoConsole 且尚未关闭。
        let hr = unsafe { (self.api.resize)(h.0, COORD { X: cols as i16, Y: rows as i16 }) };
        if hr < 0 {
            return Err(io::Error::other(format!("ResizePseudoConsole failed: 0x{:08x}", hr as u32)));
        }
        Ok(())
    }

    pub fn root_pid(&self) -> u32 {
        self.pid
    }

    /// 阻塞到根进程退出，然后关闭伪控制台，让输出管道得到 EOF。
    pub fn wait(&self) -> io::Result<i32> {
        let h = self.process.as_raw_handle() as HANDLE;
        // SAFETY: 进程句柄在 self 生命周期内有效。
        if unsafe { WaitForSingleObject(h, INFINITE) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0u32;
        // SAFETY: 同上。
        if unsafe { GetExitCodeProcess(h, &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        self.close_console();
        Ok(code as i32)
    }

    pub fn kill_tree(&self, grace: Duration) -> io::Result<()> {
        self.close_console();
        std::thread::sleep(grace);
        // SAFETY: Job 句柄在 self 生命周期内有效。
        if unsafe { TerminateJobObject(self.job.as_raw_handle() as HANDLE, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn close_console(&self) {
        if let Some(h) = self.hpc.lock().expect("hpc mutex poisoned").take() {
            // SAFETY: 只关闭一次。
            unsafe { (self.api.close)(h.0) };
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.close_console();
    }
}

fn spawn_attached(spec: &SpawnSpec, hpc: HPCON, job: &OwnedHandle) -> io::Result<(OwnedHandle, u32)> {
    let mut size = 0usize;
    // SAFETY: 第一次调用只查询所需大小，预期返回失败。
    unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size) };
    let mut buf = vec![0u8; size];
    let attrs = buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
    // SAFETY: buf 大小由上一步给出。
    if unsafe { InitializeProcThreadAttributeList(attrs, 2, 0, &mut size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let jobs = [job.as_raw_handle() as HANDLE];
    // SAFETY: 伪控制台属性按 ConPTY 文档直接传 HPCON 值；Job 列表传句柄数组指针。
    let ok = unsafe {
        UpdateProcThreadAttribute(
            attrs,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            hpc as *const c_void,
            size_of::<HPCON>(),
            null_mut(),
            null(),
        ) != 0
            && UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                jobs.as_ptr() as *const c_void,
                size_of::<HANDLE>(),
                null_mut(),
                null(),
            ) != 0
    };
    if !ok {
        let e = io::Error::last_os_error();
        // SAFETY: attrs 已初始化。
        unsafe { DeleteProcThreadAttributeList(attrs) };
        return Err(e);
    }
    // SAFETY: 全零是合法初值。
    let mut si: STARTUPINFOEXW = unsafe { zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.lpAttributeList = attrs;
    let mut cmdline: Vec<u16> = wide(OsStr::new(&build_command_line(&spec.argv)));
    let cwd = wide(spec.cwd.as_os_str());
    // SAFETY: 全零是合法初值。
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: 所有指针在调用期间有效；不继承句柄（伪控制台经属性传入）。
    let created = unsafe {
        CreateProcessW(
            null(),
            cmdline.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            null(),
            cwd.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        )
    };
    let err = io::Error::last_os_error();
    // SAFETY: attrs 已初始化。
    unsafe { DeleteProcThreadAttributeList(attrs) };
    if created == 0 {
        return Err(err);
    }
    // SAFETY: CreateProcessW 成功后两个句柄归我们所有。
    let process = unsafe { OwnedHandle::from_raw_handle(pi.hProcess as RawHandle) };
    drop(unsafe { OwnedHandle::from_raw_handle(pi.hThread as RawHandle) });
    Ok((process, pi.dwProcessId))
}
```

- [ ] **Step 5: 写随包 ConPTY 下载脚本**

`scripts/fetch-conpty.ps1`（CRLF 行尾，见 `.editorconfig`）：

```powershell
param(
  [string]$Version = "1.25.261109001",
  [string]$Dest = "target/conpty"
)
$ErrorActionPreference = "Stop"
$arch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "arm64" } else { "x64" }
$tmp = Join-Path ([IO.Path]::GetTempPath()) "berth-conpty-$Version"
New-Item -ItemType Directory -Force -Path $tmp, $Dest | Out-Null
$zip = Join-Path $tmp "conpty.zip"
Invoke-WebRequest "https://www.nuget.org/api/v2/package/Microsoft.Windows.Console.ConPTY/$Version" -OutFile $zip
$pkg = Join-Path $tmp "pkg"
Expand-Archive -Force $zip $pkg
foreach ($name in "conpty.dll", "OpenConsole.exe") {
  $file = Get-ChildItem -Recurse $pkg -Filter $name |
    Where-Object { $_.FullName -match "[\\/](win-)?$arch[\\/]" } |
    Select-Object -First 1
  if (-not $file) { throw "$name for $arch not found in package $Version" }
  Copy-Item $file.FullName $Dest -Force
}
(Resolve-Path $Dest).Path
```

- [ ] **Step 6: CI 在 Windows 上先下载 ConPTY**

`.github/workflows/ci.yml` 的 `test` 作业，在 `Swatinem/rust-cache@v2` 之后插入：

```yaml
      - name: Fetch bundled ConPTY
        if: runner.os == 'Windows'
        shell: pwsh
        run: |
          $dir = ./scripts/fetch-conpty.ps1 -Dest target/conpty
          "BERTH_CONPTY_DIR=$dir" | Out-File -FilePath $env:GITHUB_ENV -Append
```

- [ ] **Step 7: 运行测试，确认通过（Windows CI）**

推送分支，查看 PR 的 `test (windows-2025)` 作业。
Expected: `pty_windows.rs` 4 个测试 PASS，`uses_bundled_conpty_when_configured` 确认加载的是随包 ConPTY。若 NuGet 包内目录结构与脚本的正则不符，按实际结构修正正则（保持「同时找到 conpty.dll 与 OpenConsole.exe」的要求）。若 windows-sys 0.61 的符号路径或 `HANDLE` / `HMODULE` 类型不同（例如是 `isize` 而不是指针），按 docs.rs 调整空值判断与类型转换。

- [ ] **Step 8: 提交**

```bash
git add crates/berth-pty scripts/fetch-conpty.ps1 .github/workflows/ci.yml Cargo.lock
git commit -m "feat(berth-pty): Windows ConPTY 后端与随包 ConPTY"
```

---

### Task 8: 持有进程、客户端与存活测试

**Files:**
- Create: `crates/berth-pty/src/socket.rs`、`crates/berth-pty/src/holder.rs`、`crates/berth-pty/src/client.rs`、`crates/berth-pty/src/main.rs`
- Modify: `crates/berth-pty/Cargo.toml`、`crates/berth-pty/src/lib.rs`
- Test: `crates/berth-pty/tests/survival.rs`

**Interfaces:**
- Consumes: Task 5 的 `Frame`、`read_frame`、`write_frame`、`PROTOCOL_VERSION`、`SpawnSpec`、`to_args`、`parse_args`；Task 6/7 的 `Pty`
- Produces（计划 4 的 `berth-app` 依赖）：
  - `berth_pty::socket::{default_socket(id: &str) -> io::Result<String>}`：Unix 返回 `$TMPDIR/berth-<uid>/<id>.sock`（目录 0700）；Windows 返回 `berth-pty-<id>`（Named Pipe 名）
  - `berth_pty::holder::run(spec: SpawnSpec, socket: &str) -> io::Result<()>`
  - `berth_pty::client::{PtyHolder, HolderOutput, HolderInput, HolderEvent, spawn_holder}`：
    - `spawn_holder(exe: &Path, spec: &SpawnSpec, socket: &str) -> io::Result<std::process::Child>`：以脱离会话的方式启动持有进程
    - `PtyHolder::connect(socket: &str) -> Result<PtyHolder, ProtocolError>`、`PtyHolder::connect_with_retry(socket: &str, timeout: Duration) -> Result<PtyHolder, ProtocolError>`、`root_pid(&self) -> u32`、`split(self) -> (HolderOutput, HolderInput)`
    - `HolderOutput::recv(&mut self) -> Result<HolderEvent, ProtocolError>`；`HolderEvent::{Output(Vec<u8>), Exited(i32)}`
    - `HolderInput::send_input(&mut self, bytes: &[u8]) -> io::Result<()>`、`resize(&mut self, cols: u16, rows: u16) -> io::Result<()>`、`kill_tree(&mut self, grace: Duration) -> io::Result<()>`、`replay_buffer(&mut self) -> io::Result<Vec<u8>>`（P0a 返回 `ErrorKind::Unsupported`）
  - 断开语义：丢弃 `HolderInput` 时发送 `Frame::Bye`，持有进程关闭这条连接（shell 继续运行），`HolderOutput::recv` 随后返回错误
  - 与 docs/03 第 4 节 `PtyHolder` trait 的差异：P0a 为同步 API（无 tokio），读写拆成 `HolderOutput` / `HolderInput` 两个句柄供不同线程使用（共享同一个 `Arc<Stream>`；interprocess 2.4 已废弃 `Stream::split`）；S1 加异步适配

- [ ] **Step 1: 加依赖、声明模块**

`crates/berth-pty/Cargo.toml` 的 `[dependencies]` 追加：

```toml
interprocess = { workspace = true }
```

并追加可执行文件声明：

```toml
[[bin]]
name = "berth-pty"
path = "src/main.rs"
```

`crates/berth-pty/src/lib.rs`：

```rust
//! berth-pty：每个 pane 一个的 PTY 持有进程（ADR-0009）。不含解析器，不引入异步运行时。

pub mod client;
pub mod cmdline;
pub mod holder;
pub mod protocol;
pub mod pty;
pub mod socket;
pub mod spawn;
```

- [ ] **Step 2: 写失败的存活测试**

`crates/berth-pty/tests/survival.rs`：

```rust
use berth_pty::client::{HolderEvent, HolderOutput, PtyHolder, spawn_holder};
use berth_pty::socket::default_socket;
use berth_pty::spawn::SpawnSpec;
use std::ffi::OsString;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
const SHELL: &[&str] = &["/bin/sh"];
#[cfg(windows)]
const SHELL: &[&str] = &["cmd.exe"];

#[cfg(unix)]
const FIRST: (&[u8], &str) = (b"echo $((40+2))\r", "42");
#[cfg(windows)]
const FIRST: (&[u8], &str) = (b"set /a 40+2\r", "42");

#[cfg(unix)]
const SECOND: (&[u8], &str) = (b"echo $((50+7))\r", "57");
#[cfg(windows)]
const SECOND: (&[u8], &str) = (b"set /a 50+7\r", "57");

fn pump(mut out: HolderOutput) -> Receiver<HolderEvent> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(ev) = out.recv() {
            if tx.send(ev).is_err() {
                break;
            }
        }
    });
    rx
}

fn wait_output(rx: &Receiver<HolderEvent>, needle: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut acc = String::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(HolderEvent::Output(b)) => {
                acc.push_str(&String::from_utf8_lossy(&b));
                if acc.contains(needle) {
                    return true;
                }
            }
            Ok(HolderEvent::Exited(_)) | Err(_) => return false,
        }
    }
    false
}

fn wait_exit(rx: &Receiver<HolderEvent>, timeout: Duration) -> Option<i32> {
    let deadline = Instant::now() + timeout;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(HolderEvent::Exited(code)) => return Some(code),
            Ok(HolderEvent::Output(_)) => {}
            Err(_) => return None,
        }
    }
    None
}

#[test]
fn shell_survives_client_disconnect_and_reconnect() {
    let socket = default_socket(&format!("test-{}", std::process::id())).unwrap();
    let spec = SpawnSpec {
        argv: SHELL.iter().map(OsString::from).collect(),
        cwd: std::env::temp_dir(),
        env: vec![],
        cols: 80,
        rows: 24,
    };
    let mut holder = spawn_holder(Path::new(env!("CARGO_BIN_EXE_berth-pty")), &spec, &socket).unwrap();

    {
        let client = PtyHolder::connect_with_retry(&socket, Duration::from_secs(10)).unwrap();
        assert!(client.root_pid() > 0);
        let (out, mut input) = client.split();
        let rx = pump(out);
        input.send_input(FIRST.0).unwrap();
        assert!(wait_output(&rx, FIRST.1, Duration::from_secs(20)), "first command produced no output");
    }

    {
        let client = PtyHolder::connect_with_retry(&socket, Duration::from_secs(10)).unwrap();
        let (out, mut input) = client.split();
        let rx = pump(out);
        input.resize(100, 30).unwrap();
        input.send_input(SECOND.0).unwrap();
        assert!(wait_output(&rx, SECOND.1, Duration::from_secs(20)), "shell did not survive disconnect");
        input.send_input(b"exit\r").unwrap();
        assert_eq!(wait_exit(&rx, Duration::from_secs(20)), Some(0));
    }

    let status = holder.wait().unwrap();
    assert!(status.success(), "holder exited with {status:?}");
}

#[test]
fn replay_buffer_is_not_supported_in_p0a() {
    let socket = default_socket(&format!("test-replay-{}", std::process::id())).unwrap();
    let spec = SpawnSpec {
        argv: SHELL.iter().map(OsString::from).collect(),
        cwd: std::env::temp_dir(),
        env: vec![],
        cols: 80,
        rows: 24,
    };
    let mut holder = spawn_holder(Path::new(env!("CARGO_BIN_EXE_berth-pty")), &spec, &socket).unwrap();
    let client = PtyHolder::connect_with_retry(&socket, Duration::from_secs(10)).unwrap();
    let (out, mut input) = client.split();
    let rx = pump(out);
    assert_eq!(input.replay_buffer().unwrap_err().kind(), std::io::ErrorKind::Unsupported);
    input.kill_tree(Duration::from_millis(100)).unwrap();
    assert!(wait_exit(&rx, Duration::from_secs(20)).is_some());
    let _ = holder.wait();
}
```

- [ ] **Step 3: 运行测试，确认失败**

Run: `cargo test -p berth-pty --test survival`
Expected: 编译失败，找不到 `client`、`holder`、`socket` 模块文件。

- [ ] **Step 4: 实现 socket.rs**

`crates/berth-pty/src/socket.rs`：

```rust
//! 持有进程的本地套接字：Unix 为 0700 目录下的 UDS 文件，Windows 为 Named Pipe。
//! 对端身份校验与 Named Pipe DACL 在 S1（docs/03 第 6 节）。

use interprocess::local_socket::Name;
#[cfg(unix)]
use interprocess::local_socket::{GenericFilePath, ToFsName};
#[cfg(windows)]
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use std::io;

pub fn to_name(socket: &str) -> io::Result<Name<'_>> {
    #[cfg(unix)]
    {
        socket.to_fs_name::<GenericFilePath>()
    }
    #[cfg(windows)]
    {
        socket.to_ns_name::<GenericNamespaced>()
    }
}

pub fn default_socket(id: &str) -> io::Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let uid = rustix::process::getuid().as_raw();
        let dir = std::env::temp_dir().join(format!("berth-{uid}"));
        std::fs::create_dir_all(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(dir.join(format!("{id}.sock")).to_string_lossy().into_owned())
    }
    #[cfg(windows)]
    {
        Ok(format!("berth-pty-{id}"))
    }
}
```

- [ ] **Step 5: 实现 holder.rs**

`crates/berth-pty/src/holder.rs`：

```rust
//! 持有进程主循环：同一时间最多一个客户端；客户端断开后进程继续运行，等待下一个客户端。
//! 根进程退出后把 Exited 交给当前（或下一个）客户端，然后退出。P0a 不保留输出字节（ADR-0009：P3）。

use crate::protocol::{Frame, PROTOCOL_VERSION, read_frame, write_frame};
use crate::pty::Pty;
use crate::socket::to_name;
use crate::spawn::SpawnSpec;
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Stream};
use std::io::{self, Read, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// 当前客户端连接。`&Stream` 同时实现 Read 与 Write，读写两个线程共享同一个 Arc。
type Client = Arc<Mutex<Option<Arc<Stream>>>>;

/// 把一帧发给当前客户端；没有客户端或发送失败时返回 false（失败时清掉客户端）。
fn send(client: &Mutex<Option<Arc<Stream>>>, f: &Frame) -> bool {
    let mut guard = client.lock().expect("client mutex poisoned");
    match guard.as_ref() {
        Some(stream) => {
            if write_frame(&mut &**stream, f).is_ok() {
                true
            } else {
                *guard = None;
                false
            }
        }
        None => false,
    }
}

pub fn run(spec: SpawnSpec, socket: &str) -> io::Result<()> {
    #[cfg(unix)]
    let _ = std::fs::remove_file(socket);
    let pty = Arc::new(Pty::spawn(&spec)?);
    let listener = ListenerOptions::new().name(to_name(socket)?).create_sync()?;
    let client: Client = Arc::new(Mutex::new(None));
    let exited: Arc<Mutex<Option<i32>>> = Arc::new(Mutex::new(None));

    let (reader_done_tx, reader_done_rx) = mpsc::channel::<()>();
    {
        let mut reader = pty.reader()?;
        let client = client.clone();
        thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        send(&client, &Frame::Output(buf[..n].to_vec()));
                    }
                }
            }
            let _ = reader_done_tx.send(());
        });
    }

    {
        let pty = pty.clone();
        let client = client.clone();
        let exited = exited.clone();
        thread::spawn(move || {
            let code = pty.wait().unwrap_or(-1);
            // 等最后的输出转发完（后台进程可能一直占着 PTY，所以只等一小会儿）。
            let _ = reader_done_rx.recv_timeout(Duration::from_millis(500));
            let guard = client.lock().expect("client mutex poisoned");
            *exited.lock().expect("exited mutex poisoned") = Some(code);
            if let Some(stream) = guard.as_ref()
                && write_frame(&mut &**stream, &Frame::Exited { code }).is_ok()
            {
                std::process::exit(0);
            }
        });
    }

    let mut writer = pty.writer()?;
    for conn in listener.incoming() {
        let Ok(conn) = conn else { continue };
        let conn = Arc::new(conn);
        let hello = Frame::Hello { version: PROTOCOL_VERSION, root_pid: pty.root_pid() };
        if write_frame(&mut &*conn, &hello).is_err() {
            continue;
        }
        {
            let mut guard = client.lock().expect("client mutex poisoned");
            if let Some(code) = *exited.lock().expect("exited mutex poisoned") {
                let _ = write_frame(&mut &*conn, &Frame::Exited { code });
                std::process::exit(0);
            }
            *guard = Some(conn.clone());
        }
        loop {
            match read_frame(&mut &*conn) {
                Ok(Frame::Input(bytes)) => {
                    if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                        break;
                    }
                }
                Ok(Frame::Resize { cols, rows }) => {
                    let _ = pty.resize(cols, rows);
                }
                Ok(Frame::Kill { grace_ms }) => {
                    let _ = pty.kill_tree(Duration::from_millis(grace_ms as u64));
                }
                Ok(Frame::Bye) | Err(_) => break,
                Ok(_) => {}
            }
        }
        *client.lock().expect("client mutex poisoned") = None;
    }
    Ok(())
}
```

- [ ] **Step 6: 实现 client.rs**

`crates/berth-pty/src/client.rs`：

```rust
//! 持有进程的客户端句柄（docs/03 第 4 节 `PtyHolder` 的 P0a 同步版本）。

use crate::protocol::{Frame, PROTOCOL_VERSION, ProtocolError, read_frame, write_frame};
use crate::socket::to_name;
use crate::spawn::{SpawnSpec, to_args};
use interprocess::local_socket::Stream;
use interprocess::local_socket::prelude::*;
use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HolderEvent {
    Output(Vec<u8>),
    Exited(i32),
}

/// 一条到持有进程的连接。`split` 后读写两端共享同一个 `Arc<Stream>`；
/// 丢弃 `HolderInput` 时发送 `Bye`，持有进程随即关闭连接，`HolderOutput::recv` 随后返回错误。
pub struct PtyHolder {
    stream: Arc<Stream>,
    root_pid: u32,
}

pub struct HolderOutput {
    stream: Arc<Stream>,
}

pub struct HolderInput {
    stream: Arc<Stream>,
}

impl PtyHolder {
    pub fn connect(socket: &str) -> Result<PtyHolder, ProtocolError> {
        let stream = Stream::connect(to_name(socket)?)?;
        match read_frame(&mut &stream)? {
            Frame::Hello { version, root_pid } if version == PROTOCOL_VERSION => {
                Ok(PtyHolder { stream: Arc::new(stream), root_pid })
            }
            Frame::Hello { version, .. } => Err(ProtocolError::Version(version)),
            _ => Err(ProtocolError::Malformed(0x81)),
        }
    }

    /// 持有进程刚启动时套接字可能还没就绪：重试到超时。
    pub fn connect_with_retry(socket: &str, timeout: Duration) -> Result<PtyHolder, ProtocolError> {
        let deadline = Instant::now() + timeout;
        loop {
            match PtyHolder::connect(socket) {
                Ok(c) => return Ok(c),
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    pub fn root_pid(&self) -> u32 {
        self.root_pid
    }

    pub fn split(self) -> (HolderOutput, HolderInput) {
        (HolderOutput { stream: self.stream.clone() }, HolderInput { stream: self.stream })
    }
}

impl HolderOutput {
    pub fn recv(&mut self) -> Result<HolderEvent, ProtocolError> {
        loop {
            match read_frame(&mut &*self.stream)? {
                Frame::Output(b) => return Ok(HolderEvent::Output(b)),
                Frame::Exited { code } => return Ok(HolderEvent::Exited(code)),
                _ => {}
            }
        }
    }
}

impl HolderInput {
    pub fn send_input(&mut self, bytes: &[u8]) -> io::Result<()> {
        write_frame(&mut &*self.stream, &Frame::Input(bytes.to_vec()))
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        write_frame(&mut &*self.stream, &Frame::Resize { cols, rows })
    }

    pub fn kill_tree(&mut self, grace: Duration) -> io::Result<()> {
        let grace_ms = grace.as_millis().min(u32::MAX as u128) as u32;
        write_frame(&mut &*self.stream, &Frame::Kill { grace_ms })
    }

    /// 持有进程的输出字节缓冲在 P3 实现（ADR-0009）。
    pub fn replay_buffer(&mut self) -> io::Result<Vec<u8>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "P0a holder keeps no replay buffer"))
    }
}

impl Drop for HolderInput {
    fn drop(&mut self) {
        let _ = write_frame(&mut &*self.stream, &Frame::Bye);
    }
}

/// 以脱离会话的方式启动持有进程：调用方退出不影响它。
pub fn spawn_holder(exe: &Path, spec: &SpawnSpec, socket: &str) -> io::Result<Child> {
    let mut cmd = Command::new(exe);
    cmd.args(to_args(spec, socket)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: 闭包只调用 async-signal-safe 的 setsid。
        unsafe {
            cmd.pre_exec(|| {
                rustix::process::setsid()?;
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn()
}
```

- [ ] **Step 7: 实现 main.rs**

`crates/berth-pty/src/main.rs`：

```rust
use std::process::ExitCode;

const USAGE: &str = "usage: berth-pty --socket S --cwd D --cols C --rows R [--env K=V]... -- COMMAND [ARGS]...";

fn main() -> ExitCode {
    match berth_pty::spawn::parse_args(std::env::args_os().skip(1)) {
        Ok((spec, socket)) => match berth_pty::holder::run(spec, &socket) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("berth-pty: {e}");
                ExitCode::FAILURE
            }
        },
        Err(msg) => {
            eprintln!("berth-pty: {msg}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
```

- [ ] **Step 8: 运行测试，确认通过（本机与三平台 CI）**

Run: `cargo test -p berth-pty`
Expected: 本机（macOS）全部 PASS，包括 `survival.rs` 的 2 个测试。推送后三平台 CI 全绿。若 Windows 上同一个 Named Pipe 连接的并发读写被串行化、导致存活测试挂起（一个线程阻塞在读，另一个线程的写被卡住），把协议改为每个客户端两条连接（输入一条、输出一条，用 Hello 里的同一个连接 ID 配对），并在 spike-report 中记录。

- [ ] **Step 9: clippy 与提交**

Run: `cargo clippy --workspace --all-targets -- -D warnings`
Expected: 无警告。

```bash
git add crates/berth-pty Cargo.lock
git commit -m "feat(berth-pty): 持有进程主循环、客户端与存活测试"
```

---

### Task 9: berth-rec 录制器与信号扫描

**Files:**
- Create: `tools/berth-rec/Cargo.toml`、`tools/berth-rec/src/lib.rs`、`tools/berth-rec/src/main.rs`
- Modify: `Cargo.toml`（workspace members 加 `tools/berth-rec`）
- Test: `tools/berth-rec/tests/rec.rs`

**Interfaces:**
- Consumes: Task 6 的 `Pty`（Unix）、Task 5 的 `SpawnSpec`
- Produces（计划 4 与 S4 的回放测试依赖 `.berthrec` 格式）：
  - `berth_rec::{Header, Record, RecWriter, read_all, scan, Finding, DIR_OUTPUT, DIR_INPUT, DIR_RESIZE}`
  - `.berthrec` = 一行 JSON 头 `{"v":1,"app","version","cols","rows","platform"}` + 记录流 `[t_ms: u32 LE][dir: u8][len: u32 LE][bytes]`（docs/11 第 1.1 节）；resize 记录的 bytes 为 `cols: u16 LE + rows: u16 LE`
  - `scan(records: &[Record]) -> Vec<Finding>`：从输出方向的字节里找出 OSC 7501 / 9 / 777 / 99 / 133 / 0 / 2 与 DEC 2026 的开关
  - 可执行文件：`berth-rec record --app NAME [--app-version V] [--out FILE] -- CMD...`（仅 Unix）；`berth-rec scan FILE`（全平台）

- [ ] **Step 1: 建 crate，加入 workspace**

`Cargo.toml` 的 `members` 改为：

```toml
members = ["crates/*", "tools/berth-rec"]
```

`tools/berth-rec/Cargo.toml`：

```toml
[package]
name = "berth-rec"
version = "0.0.0"
edition.workspace = true
rust-version.workspace = true
publish.workspace = true

[dependencies]
serde_json = { workspace = true }

[target.'cfg(unix)'.dependencies]
berth-pty = { workspace = true }
rustix = { workspace = true, features = ["termios", "stdio"] }

[dev-dependencies]
tempfile = { workspace = true }

[lints]
workspace = true
```

- [ ] **Step 2: 写失败的测试**

`tools/berth-rec/tests/rec.rs`：

```rust
use berth_rec::{DIR_INPUT, DIR_OUTPUT, DIR_RESIZE, Finding, Header, Record, RecWriter, read_all, scan};
use std::io::{BufReader, Cursor};

fn header() -> Header {
    Header { app: "claude-code".into(), version: "1.2.3".into(), cols: 120, rows: 40, platform: "macos".into() }
}

#[test]
fn write_then_read_roundtrip() {
    let mut buf = Vec::new();
    {
        let mut w = RecWriter::new(&mut buf, &header()).unwrap();
        w.record(DIR_OUTPUT, b"hello").unwrap();
        w.record(DIR_INPUT, b"\r").unwrap();
        w.record(DIR_RESIZE, &[100, 0, 30, 0]).unwrap();
    }
    let (head, records) = read_all(BufReader::new(Cursor::new(buf))).unwrap();
    assert_eq!(head["v"], 1);
    assert_eq!(head["app"], "claude-code");
    assert_eq!(head["cols"], 120);
    assert_eq!(records.len(), 3);
    assert_eq!(records[0].dir, DIR_OUTPUT);
    assert_eq!(records[0].bytes, b"hello");
    assert_eq!(records[2].bytes, vec![100, 0, 30, 0]);
    assert!(records[0].t_ms <= records[2].t_ms);
}

#[test]
fn truncated_record_is_an_error() {
    let mut buf = Vec::new();
    {
        let mut w = RecWriter::new(&mut buf, &header()).unwrap();
        w.record(DIR_OUTPUT, b"hello").unwrap();
    }
    buf.truncate(buf.len() - 2);
    assert!(read_all(BufReader::new(Cursor::new(buf))).is_err());
}

#[test]
fn scan_finds_agent_signals_in_output_only() {
    let out = |b: &[u8]| Record { t_ms: 0, dir: DIR_OUTPUT, bytes: b.to_vec() };
    let records = vec![
        out(b"\x1b]7501;state=working:app=claude\x1b\\"),
        out(b"\x1b]9;Task done\x07"),
        out(b"\x1b]777;notify;Title;Body\x07\x1b]99;i=1;hi\x1b\\"),
        out(b"\x1b]133;A\x07\x1b]2;my title\x07"),
        out(b"\x1b[?2026h...\x1b[?2026l"),
        Record { t_ms: 0, dir: DIR_INPUT, bytes: b"\x1b]9;typed by user\x07".to_vec() },
    ];
    let found = scan(&records);
    assert!(found.contains(&Finding::Osc { code: "7501".into(), body: "state=working:app=claude".into() }));
    assert!(found.contains(&Finding::Osc { code: "9".into(), body: "Task done".into() }));
    assert!(found.contains(&Finding::Osc { code: "777".into(), body: "notify;Title;Body".into() }));
    assert!(found.contains(&Finding::Osc { code: "99".into(), body: "i=1;hi".into() }));
    assert!(found.contains(&Finding::Osc { code: "133".into(), body: "A".into() }));
    assert!(found.contains(&Finding::Osc { code: "2".into(), body: "my title".into() }));
    assert!(found.contains(&Finding::SyncOutput { on: true }));
    assert!(found.contains(&Finding::SyncOutput { on: false }));
    assert!(!found.iter().any(|f| matches!(f, Finding::Osc { body, .. } if body.contains("typed by user"))));
}

#[test]
fn scan_handles_sequences_split_across_records() {
    let out = |b: &[u8]| Record { t_ms: 0, dir: DIR_OUTPUT, bytes: b.to_vec() };
    let records = vec![out(b"\x1b]75"), out(b"01;state=done\x07")];
    assert_eq!(scan(&records), vec![Finding::Osc { code: "7501".into(), body: "state=done".into() }]);
}
```

- [ ] **Step 3: 运行测试，确认失败**

Run: `cargo test -p berth-rec`
Expected: 编译失败，`src/lib.rs` 不存在。

- [ ] **Step 4: 实现 lib.rs**

`tools/berth-rec/src/lib.rs`：

```rust
//! `.berthrec` 录制格式（docs/11 第 1.1 节）与 agent 信号扫描（docs/15 第 2 节）。

use std::io::{self, BufRead, Write};
use std::time::Instant;

pub const DIR_OUTPUT: u8 = 0;
pub const DIR_INPUT: u8 = 1;
pub const DIR_RESIZE: u8 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub app: String,
    pub version: String,
    pub cols: u16,
    pub rows: u16,
    pub platform: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub t_ms: u32,
    pub dir: u8,
    pub bytes: Vec<u8>,
}

pub struct RecWriter<W: Write> {
    w: W,
    start: Instant,
}

impl<W: Write> RecWriter<W> {
    pub fn new(mut w: W, h: &Header) -> io::Result<RecWriter<W>> {
        let head = serde_json::json!({
            "v": 1,
            "app": h.app,
            "version": h.version,
            "cols": h.cols,
            "rows": h.rows,
            "platform": h.platform,
        });
        writeln!(w, "{head}")?;
        Ok(RecWriter { w, start: Instant::now() })
    }

    pub fn record(&mut self, dir: u8, bytes: &[u8]) -> io::Result<()> {
        let t = self.start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        self.w.write_all(&t.to_le_bytes())?;
        self.w.write_all(&[dir])?;
        self.w.write_all(&(bytes.len() as u32).to_le_bytes())?;
        self.w.write_all(bytes)?;
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

pub fn read_all(mut r: impl BufRead) -> io::Result<(serde_json::Value, Vec<Record>)> {
    let mut line = String::new();
    r.read_line(&mut line)?;
    let head: serde_json::Value =
        serde_json::from_str(line.trim_end()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut records = Vec::new();
    loop {
        let mut fixed = [0u8; 9];
        match r.read_exact(&mut fixed[..1]) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        r.read_exact(&mut fixed[1..])?;
        let t_ms = u32::from_le_bytes([fixed[0], fixed[1], fixed[2], fixed[3]]);
        let dir = fixed[4];
        let len = u32::from_le_bytes([fixed[5], fixed[6], fixed[7], fixed[8]]) as usize;
        let mut bytes = vec![0u8; len];
        r.read_exact(&mut bytes)?;
        records.push(Record { t_ms, dir, bytes });
    }
    Ok((head, records))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    Osc { code: String, body: String },
    SyncOutput { on: bool },
}

const OSC_CODES: [&str; 7] = ["7501", "9", "777", "99", "133", "0", "2"];

/// 把所有输出方向的字节拼起来扫描，序列可以跨记录。
pub fn scan(records: &[Record]) -> Vec<Finding> {
    let out: Vec<u8> = records.iter().filter(|r| r.dir == DIR_OUTPUT).flat_map(|r| r.bytes.iter().copied()).collect();
    let mut found = Vec::new();
    let mut i = 0;
    while i + 1 < out.len() {
        if out[i] == 0x1b && out[i + 1] == b']' {
            let start = i + 2;
            let mut j = start;
            let mut end = None;
            while j < out.len() {
                if out[j] == 0x07 {
                    end = Some((j, j + 1));
                    break;
                }
                if out[j] == 0x1b && out.get(j + 1) == Some(&b'\\') {
                    end = Some((j, j + 2));
                    break;
                }
                j += 1;
            }
            let Some((body_end, next)) = end else { break };
            let text = String::from_utf8_lossy(&out[start..body_end]);
            if let Some((code, body)) = text.split_once(';')
                && OSC_CODES.contains(&code)
            {
                found.push(Finding::Osc { code: code.to_string(), body: body.to_string() });
            }
            i = next;
            continue;
        }
        if out[i..].starts_with(b"\x1b[?2026h") {
            found.push(Finding::SyncOutput { on: true });
        } else if out[i..].starts_with(b"\x1b[?2026l") {
            found.push(Finding::SyncOutput { on: false });
        }
        i += 1;
    }
    found
}
```

- [ ] **Step 5: 运行测试，确认通过**

Run: `cargo test -p berth-rec`
Expected: 4 个测试全部 PASS。

- [ ] **Step 6: 实现 main.rs**

`tools/berth-rec/src/main.rs`：

```rust
use std::process::ExitCode;

const USAGE: &str = "usage:\n  berth-rec record --app NAME [--app-version V] [--out FILE] -- COMMAND [ARGS]...\n  berth-rec scan FILE";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("scan") if args.len() == 2 => scan_file(&args[1]),
        Some("record") => record(&args[1..]),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn scan_file(path: &str) -> ExitCode {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("berth-rec: {path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    match berth_rec::read_all(std::io::BufReader::new(file)) {
        Ok((head, records)) => {
            println!("{head}");
            for f in berth_rec::scan(&records) {
                println!("{f:?}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("berth-rec: {path}: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn record(_args: &[String]) -> ExitCode {
    eprintln!("berth-rec: record is only supported on macOS / Linux in P0a");
    ExitCode::FAILURE
}

#[cfg(unix)]
fn record(args: &[String]) -> ExitCode {
    match unix::record(args) {
        Ok(path) => {
            eprintln!("berth-rec: saved {path}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("berth-rec: {e}\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(unix)]
mod unix {
    use berth_pty::pty::Pty;
    use berth_pty::spawn::SpawnSpec;
    use berth_rec::{DIR_INPUT, DIR_OUTPUT, DIR_RESIZE, Header, RecWriter};
    use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr};
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::{self, BufWriter, Read, Write};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    struct RawGuard(Termios);

    impl Drop for RawGuard {
        fn drop(&mut self) {
            let _ = tcsetattr(io::stdin(), OptionalActions::Now, &self.0);
        }
    }

    pub fn record(args: &[String]) -> io::Result<String> {
        let (mut app, mut version, mut out) = (None, "unknown".to_string(), None);
        let mut it = args.iter();
        let mut argv: Vec<OsString> = Vec::new();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--app" => app = it.next().cloned(),
                "--app-version" => version = it.next().cloned().unwrap_or(version),
                "--out" => out = it.next().cloned(),
                "--" => {
                    argv = it.by_ref().map(OsString::from).collect();
                    break;
                }
                other => return Err(io::Error::other(format!("unknown argument {other:?}"))),
            }
        }
        let app = app.ok_or_else(|| io::Error::other("missing --app"))?;
        if argv.is_empty() {
            return Err(io::Error::other("missing command after --"));
        }
        let size = tcgetwinsize(io::stdout())?;
        let (cols, rows) = (size.ws_col.max(1), size.ws_row.max(1));
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let path = out.unwrap_or_else(|| format!("{app}-{secs}.berthrec.local"));
        let header = Header {
            app,
            version,
            cols,
            rows,
            platform: std::env::consts::OS.to_string(),
        };
        let writer = Arc::new(Mutex::new(RecWriter::new(BufWriter::new(File::create(&path)?), &header)?));

        let pty = Arc::new(Pty::spawn(&SpawnSpec {
            argv,
            cwd: std::env::current_dir()?,
            env: vec![],
            cols,
            rows,
        })?);

        let original = tcgetattr(io::stdin())?;
        let mut raw = original.clone();
        raw.make_raw();
        tcsetattr(io::stdin(), OptionalActions::Now, &raw)?;
        let _guard = RawGuard(original);

        {
            let mut to_pty = pty.writer()?;
            let writer = writer.clone();
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let mut stdin = io::stdin();
                while let Ok(n) = stdin.read(&mut buf) {
                    if n == 0 || to_pty.write_all(&buf[..n]).is_err() {
                        break;
                    }
                    let _ = writer.lock().expect("writer").record(DIR_INPUT, &buf[..n]);
                }
            });
        }
        {
            let pty = pty.clone();
            let writer = writer.clone();
            thread::spawn(move || {
                let mut last = (cols, rows);
                loop {
                    thread::sleep(Duration::from_millis(250));
                    let Ok(ws) = tcgetwinsize(io::stdout()) else { continue };
                    let now = (ws.ws_col.max(1), ws.ws_row.max(1));
                    if now != last {
                        last = now;
                        let _ = pty.resize(now.0, now.1);
                        let bytes = [now.0.to_le_bytes(), now.1.to_le_bytes()].concat();
                        let _ = writer.lock().expect("writer").record(DIR_RESIZE, &bytes);
                    }
                }
            });
        }

        let mut from_pty = pty.reader()?;
        let mut stdout = io::stdout();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match from_pty.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    stdout.write_all(&buf[..n])?;
                    stdout.flush()?;
                    writer.lock().expect("writer").record(DIR_OUTPUT, &buf[..n])?;
                }
            }
        }
        let _ = pty.wait();
        writer.lock().expect("writer").flush()?;
        Ok(path)
    }
}
```

- [ ] **Step 7: 本机冒烟（人工，macOS）**

Run:

```bash
cargo run -p berth-rec -- record --app smoke --out /tmp/smoke.berthrec.local -- /bin/sh -c 'printf "\033]9;hello\007"; echo done'
cargo run -p berth-rec -- scan /tmp/smoke.berthrec.local
```

Expected: 第一条命令在终端里打印 `done` 后返回并输出 `berth-rec: saved /tmp/smoke.berthrec.local`，终端模式恢复正常（输入可回显）；第二条命令打印 JSON 头和 `Osc { code: "9", body: "hello" }`。

- [ ] **Step 8: clippy、全量测试与提交**

Run: `cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 无警告，全部 PASS。

```bash
git add Cargo.toml Cargo.lock tools/berth-rec
git commit -m "feat(berth-rec): .berthrec 录制器与 agent 信号扫描"
```

---

### Task 10（人工）: agent 信号调研

**Files:**
- Modify: `docs/15-agent-signals.md`（第 3 节矩阵）
- 录制文件只留在本机（`*.berthrec.local` 已被 `.gitignore` 忽略），不提交

**Interfaces:**
- Consumes: Task 9 的 `berth-rec record` 与 `berth-rec scan`
- Produces: 填好的 docs/15 第 3 节矩阵，计划 3、4 与 S2 据此实现 agent 适配器

- [ ] **Step 1: 录制 Claude Code 会话**

在一个测试仓库里运行（`--app-version` 填 `claude --version` 的输出）：

```bash
berth-rec record --app claude-code --app-version "$(claude --version)" -- claude
```

在一次会话中依次触发：发一条会读文件的提示；发一条会运行命令、触发权限请求的提示（先拒绝一次，再批准一次）；让它提交一个计划（plan mode）；触发它向你提问；等它完成一轮；最后按 Esc 中断一轮。退出后得到 `claude-code-<时间>.berthrec.local`。

- [ ] **Step 2: 录制 Codex 会话**

```bash
berth-rec record --app codex --app-version "$(codex --version)" -- codex
```

覆盖与 Step 1 相同的场景。

- [ ] **Step 3: 扫描并记录序列**

```bash
berth-rec scan claude-code-*.berthrec.local > /tmp/claude-scan.txt
berth-rec scan codex-*.berthrec.local > /tmp/codex-scan.txt
```

Expected: 两份清单，列出各自发出的 OSC 7501 / 9 / 777 / 99 / 133 / 0 / 2 与 DEC 2026。

- [ ] **Step 4: 核对 hook 能力**

对 Claude Code 与 Codex，分别查阅当前版本的官方文档，并在测试仓库里用一个最小 hook 脚本（例如把 stdin 追加写到 `/tmp/hook-<事件>.log`）实测，回答 docs/15 第 2 节第 3–4 条的问题：回合开始 / 结束的事件名与是否同步阻塞；权限、计划、提问类 hook 能否返回决定；能否拿到 session id；hook 能否通过启动参数（如 `--settings`）注入而不改用户配置；原生 resume 命令。

- [ ] **Step 5: 填写矩阵并提交**

把结论填进 `docs/15-agent-signals.md` 第 3 节的表格（每格写「是 / 否 / 部分」加一句依据，例如「是：`UserPromptSubmit`，同步，实测阻塞」），并写出每个 agent 的「状态来源 / 回合边界 / Feed / 恢复」结论。

```bash
git add docs/15-agent-signals.md
git commit -m "docs: 填写 agent 信号矩阵（P0a 信号调研）"
```

---

### Task 11（人工）: nsh 许可证询问

**Files:** 无代码改动

**Interfaces:**
- Produces: nsh 上游对许可证的答复，计划 3 是否 vendor nsh 以此为准

- [ ] **Step 1: 核对现状**

Run: `gh api repos/longbridge/nsh --jq '.license'` 并打开 <https://github.com/longbridge/nsh> 查看 README 与 LICENSE 文件。
Expected: 记录当时 GitHub 的 license 字段与 README 的说法是否仍不一致。

- [ ] **Step 2: 发出询问（由你决定措辞与渠道）**

若仍不一致，在上游提一个 issue。参考命令（会以你的账号公开发帖，执行前请确认内容）：

```bash
gh issue create -R longbridge/nsh \
  --title "License clarification: README says Apache-2.0 but GitHub shows NOASSERTION" \
  --body "We'd like to depend on nsh (pinned rev, vendored) in an application. The README states Apache-2.0, while GitHub's license detection shows NOASSERTION. Could you confirm the license for the whole repository, and add a LICENSE file GitHub can detect if it is missing? Thanks."
```

- [ ] **Step 3: 记录结果**

答复到达后，在 `docs/13-risks.md` 的 Q6 一行补上结论与日期，提交：

```bash
git add docs/13-risks.md
git commit -m "docs: 记录 nsh 许可证答复"
```

在答复到达之前，计划 3 按规格 2.4 的方式（固定 git rev、内部使用、不 vendor）继续。

---

## 计划 1 完成标准

- 三平台 CI 全绿：fmt、clippy、`cargo test --workspace --locked`、`cargo deny check bans`；Windows 作业使用随包 ConPTY。
- `term-core` 的 parser、keys、terminal 测试全部通过，`TermEngine`、`RenderGrid` 可供计划 2 使用。
- `berth-pty` 在三平台上通过存活测试：客户端断开后 shell 继续运行，重连后可继续读写，退出码正确传回。
- `berth-rec` 能在 macOS 上录制并扫描；docs/15 的矩阵已填写（Task 10）。
- nsh 许可证询问已发出或确认无需询问（Task 11）。
