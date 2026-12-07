# P0a 计划 1：骨架与平台无关核心 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ] `) syntax for tracking.

**Goal:** 搭好 Berth 的 Cargo workspace 与三平台 CI，交付 term-core 最小实现、`berth-pty` 持有进程（协议 v0，Unix PTY 与 Windows ConPTY）和 agent 信号录制器 `berth-rec`，并完成 agent 信号调研与 nsh 许可证核对入档两项人工任务。

**Architecture:** 规格见 [docs/superpowers/specs/2026-12-06-berth-plan-and-p0a-spike-design.md](../specs/2026-12-06-berth-plan-and-p0a-spike-design.md)（下称「规格」）第 2 部分。本计划覆盖 M0 的 workspace 与 CI，以及 P0a 中与平台 UI 无关的部分：term-core（纯逻辑、无 IO）、`berth-pty`（每个 pane 一个持有进程，客户端断开或被杀后 shell 继续运行）、`berth-rec`（PTY 透传 + `.berthrec` 录制）。其余按规格 2.5.1 划分：计划 2 是三平台嵌入 spike（nsh 空窗口、`ShellHost` / `CanvasHost` / `FrameSink` 接口草案、纯色 wgpu 画面嵌入，产出 G1 结论，固定 nsh 版本并阅读其源码后编写）；计划 3 是渲染器与字体后端；计划 4 是输入法、集成与验收。

**执行顺序（规格 2.5.1，风险先行）：** Task 1 最先做。Task 1 的 CI 全绿后，负责人立即开始计划 2（G1 的全部内容），不等本计划的其余部分。Task 2–9 全部可以自动验证，交给 agent 作为后台线与计划 2 并行，受规格第 0 节的并行上限约束（至多 2 条后台线，合并以三平台 CI 全绿为准）。Task 之间的依赖：2 → 3 → 4 一条线（term-core）；5 → 6 → 7 → 8 → 9 一条线（`berth-pty` 与 `berth-rec`）；两条线互不依赖。Task 10 依赖 Task 9，Task 11 随计划 2 进行。

**Tech Stack:** Rust 1.100.0（edition 2024）；rustix 1.1.6 与 libc 0.2（Unix PTY、进程与信号）；windows-sys 0.61（ConPTY、Job Object）；interprocess 2.4.11（UDS / Named Pipe 本地套接字）；thiserror 2.0.21；serde_json 1；GitHub Actions；cargo-deny。

**修订记录：** 2026-12-06 规划审核后重写了 Task 1–11（[审核记录](../../reviews/2026-12-06-plan-review.md)）。本计划里的代码在重写时已从计划文本整体物化并实测：macOS 上 fmt、clippy、全部测试通过，Windows 目标通过类型检查与 clippy；**Windows 与 Linux 上的运行结果以 CI 为准**，相关步骤已逐条标注。

## Global Constraints

- 工具链锁定 `1.100.0`（`rust-toolchain.toml`），edition 2024，workspace `resolver = "3"`。并行开工前先串行安装一次工具链（Task 1 Step 1），多个进程同时触发 rustup 自动安装会互相冲突。
- 产品依赖图禁止第三方终端 / UI 库：alacritty_terminal、vte、vtparse、wezterm-term、termwiz、portable-pty、cosmic-text、gpui、libghostty-vt、ghostty-sys（ADR-0002、`deny.toml`）。
- 三平台 CI（macos-15、ubuntu-24.04、windows-2025）只手动触发（`gh workflow run ci --ref <分支>`），合并前手动跑一次且必须全绿：`cargo fmt --all --check`、`cargo clippy -D warnings`、`cargo test --workspace --locked`、`cargo deny check bans`。
- term-core 不依赖任何 crate，不做 IO；内部网格类型不公开，外部只通过 `RenderGrid` / `RenderCell` 的访问器读取（S4 会换成 8 字节 cell）。
- 持有进程不含解析器、不引入异步运行时（ADR-0009）。
- 持有进程协议 v0 里以后改起来贵的部分按正式形态实现：客户端先发的双向握手与版本协商、未知帧跳过、输出带字节偏移、输出环形缓冲与按偏移续传、启动规格经标准输入传递。`SpawnSpec::env` 是根进程的**完整**环境，PTY 后端不混入持有进程自己的环境。
- 持有进程不得被任何一个客户端卡住：不读的客户端会被断开，新客户端接管旧客户端，输入与 Kill 不在帧循环里阻塞（规格 2.4「持有进程的行为要求」）。
- 安全加固留到 S1 的两项：Unix 对端 uid 校验、Windows Named Pipe 的 DACL。P0a 的 Unix 套接字放在经过校验的 0700 目录；Windows 管道的默认权限允许其他本地用户读取终端输出，P0a 只在个人虚拟机上运行，S1 必须修。
- 本计划里的接口是规格 2.4 所列接口的 P0a 子集；与设计文档的差异、未实现并留到 S1 / S4 的部分写在各 Task 的 Interfaces 中，由 spike-report 决定 S1 冻结的形态。
- 代码块的约定：由一行「`` `路径`： ``」引出的代码块是该文件的**完整内容**，后面的 Task 再次给出同一路径时整体替换；「追加」「改为」「插入」引出的代码块只是片段（只用于根 `Cargo.toml`、`crates/berth-pty/Cargo.toml`、`.github/workflows/ci.yml`）。代码块已按 rustfmt 排好，照抄后 `cargo fmt --all --check` 应直接通过。
- 依赖库的函数签名以锁定版本的 docs.rs 为准；若与本计划代码不一致，按 docs.rs 调整调用方式，但行为与测试不变。
- 标注「未在 Windows 上运行，以 CI 为准」的步骤，Expected 是按类型检查与资料推断写的；CI 结果不符时先看该步骤附带的排查说明，再改代码，不改测试的意图。
- 提交前需要已配置 git 身份（`git config user.name` / `user.email`）。提交信息用 conventional commits。

---

## 文件结构

```text
Cargo.toml                         # workspace
rust-toolchain.toml
deny.toml
.github/workflows/ci.yml
scripts/fetch-conpty.ps1           # 下载并校验随包 ConPTY（Task 7）
crates/term-core/
  Cargo.toml
  src/lib.rs                       # 模块声明与导出
  src/grid.rs                      # Color / Pen / Cell / Grid（crate 内部）+ 模块内单元测试
  src/width.rs                     # 宽字符与零宽字符判断（P0a 手写区间）
  src/parser.rs                    # VT 状态机 + UTF-8 增量解码 + Params + Perform trait
  src/keys.rs                      # KeyEvent 与 legacy 键盘编码、粘贴编码
  src/engine.rs                    # TermEngine trait、RenderGrid、RenderCell、ScreenDelta、TermEvent
  src/screen.rs                    # Screen：实现 Perform 的屏幕语义（crate 内部）
  src/terminal.rs                  # Terminal：Parser + Screen，实现 TermEngine
  tests/width.rs  tests/parser.rs  tests/keys.rs  tests/terminal.rs  tests/robustness.rs
crates/berth-pty/
  Cargo.toml
  src/lib.rs
  src/protocol.rs                  # 持有进程协议 v0 帧编解码与版本协商
  src/spawn.rs                     # SpawnSpec 与经标准输入传递的规格编码
  src/cmdline.rs                   # Windows 命令行引用（全平台编译，便于测试）
  src/sys.rs                       # Unix：fork / exec 辅助（信号复位、关闭多余 fd；crate 内部）
  src/pty/mod.rs                   # 按平台导出 Pty
  src/pty/unix.rs                  # openpty + setsid/TIOCSCTTY + 按会话回收进程
  src/pty/windows.rs               # ConPTY（随包优先）+ Job Object
  src/pty/winspawn.rs              # Windows：程序路径解析与环境块（全平台编译，便于测试）
  src/holder.rs                    # 持有进程：输出环形缓冲、客户端接管、输入队列
  src/client.rs                    # PtyHolder 客户端：启动持有进程、握手、输入、事件
  src/socket.rs                    # 本地套接字命名与目录校验
  src/main.rs                      # berth-pty 可执行文件
  tests/protocol.rs  tests/spawn.rs  tests/pty_unix.rs  tests/winspawn.rs  tests/pty_windows.rs
  tests/socket.rs  tests/survival.rs
tools/berth-rec/
  Cargo.toml
  src/lib.rs                       # .berthrec 读写 + 序列与查询扫描
  src/main.rs                      # 录制（Unix）与 scan 子命令
  tests/rec.rs  tests/cli.rs
```

---

### Task 1: Workspace、CI、依赖检查与 term-core 网格

**Files:**
- Create: `Cargo.toml`、`rust-toolchain.toml`、`deny.toml`、`.github/workflows/ci.yml`
- Create: `crates/term-core/Cargo.toml`、`crates/term-core/src/lib.rs`、`crates/term-core/src/grid.rs`、`crates/term-core/src/width.rs`
- Test: `crates/term-core/src/grid.rs` 里的单元测试（`mod tests`）、`crates/term-core/tests/width.rs`
- 不改：仓库已有的 `.gitignore`（已包含 `/target/`、`**/target/` 与 `*.berthrec.local`）

**Interfaces:**
- Consumes: 无
- Produces:
  - `term_core::{Color, CellWidth}`：定义在 crate 私有的 `grid` 模块，由 `lib.rs` 重新导出。`Color { Default, Indexed(u8), Rgb(u8, u8, u8) }`、`CellWidth { Narrow, WideHead, WideTail }`
  - `term_core::width::{is_wide(c: char) -> bool, is_zero_width(c: char) -> bool}`；零宽优先（`is_zero_width(c)` 为真时 `is_wide(c)` 为假）
  - crate 内部（`pub(crate)`，**不是**公开 API，集成测试与其他 crate 不得依赖）：`grid::{Attrs, Pen, CellText, Cell, Grid, MAX_CLUSTER_BYTES}`
    - `Pen::DEFAULT`、`Cell::BLANK`、`Cell::erased(pen: Pen) -> Cell`
    - `CellText`：定长内联的字素簇文本，上限 `MAX_CLUSTER_BYTES = 31` 字节；`EMPTY`、`SPACE`、`from_char(c)`、`push(c) -> bool`、`as_str() -> &str`
    - `Grid::new(cols, rows)`、`cols()`、`rows()`、`cell(x, y) -> &Cell`、`row(y) -> &[Cell]`、`row_text(y) -> String`、`put(x, y, c, pen, wide)`、`append(x, y, c) -> bool`、`erase(y, x0, x1, pen)`、`insert_blanks(x, y, n, pen)`、`delete_chars(x, y, n, pen)`、`scroll_up(top, bottom, n, pen)`、`scroll_down(top, bottom, n, pen)`、`resize(cols, rows)`
    - 不变量：`WideHead` 的右邻一定是 `WideTail`，`WideTail` 的左邻一定是 `WideHead`。覆盖、擦除、插入、删除、resize 切到宽字符时，两半一起变成空白（保留原画笔）。`Grid` 没有公开的可变 cell 访问器，只能通过上面的方法改动
- 与设计文档的差异（由 spike-report 决定 S1 / S4 的形态）：
  - docs/01 第 3 节的 8 字节 `Cell`、每页 style 表、字素池在 S4 实现；P0a 的 `Cell` 直接内联字素簇文本与画笔。因此 `grid` 模块是 crate 私有的，S4 整体替换时不破坏公开 API
  - `Color::Indexed` 对应 docs/01 的 `Color::Palette`；`CellWidth` 没有「跨行宽字符头」变体（P0a 不重排）
  - `width.rs` 是手写的区间表，不是从 UCD 生成的，也没有锁定 Unicode 版本（docs/01 第 6 节，S4）。辅助平面的 emoji 按整块近似；East Asian Ambiguous 一律按窄字符；表里没有的字符按窄字符
- 未实现 / 留到 S4：
  - VS16（U+FE0F）不把窄 emoji 变宽；区域指示符（国旗）不配对，各占一格；肤色修饰符（U+1F3FB–U+1F3FF）按独立的宽字符处理
  - Mode 2027（按字素簇算宽度）

- [ ] **Step 1: 安装固定的工具链（串行执行，只做一次）**

`rust-toolchain.toml` 固定 `1.100.0`。即使本机的 `stable` 恰好也是 1.100.0，rustup 仍会把 `1.100.0` 当作另一个工具链，在第一次调用 cargo 时自动下载。多个 agent 并行开工时这些自动安装会互相冲突（审计时出现过「partially installed toolchain」并回滚）。所以在派发任何并行工作之前，先由一个进程装好：

```bash
rustup toolchain install 1.100.0 --component rustfmt --component clippy
rustup run 1.100.0 rustc --version
```

Expected: 第二条命令输出以 `rustc 1.100.0` 开头的一行。

可选（之后在本机对 Windows 代码做 `cargo check --target x86_64-pc-windows-msvc` 交叉检查时需要）：

```bash
rustup target add x86_64-pc-windows-msvc --toolchain 1.100.0
```

Expected: 退出码 0；`rustup target list --toolchain 1.100.0 --installed` 的输出里有 `x86_64-pc-windows-msvc`。

- [ ] **Step 2: 写 workspace 与工具链文件**

`Cargo.toml`：

```toml
[workspace]
resolver = "3"
members = ["crates/*"]

[workspace.package]
edition = "2024"
rust-version = "1.100"
publish = false

[workspace.lints.rust]
unsafe_op_in_unsafe_fn = "deny"

[workspace.lints.clippy]
all = { level = "warn", priority = -1 }
```

根 `Cargo.toml` 在本任务里没有 `[workspace.dependencies]`：后续任务第一次用到某个依赖时再追加（没人用的 workspace 依赖会让 cargo 每次调用都打印 `unused workspace dependency` 警告）。`tools/berth-rec` 在 Task 9 创建时再加入 `members`。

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

`wildcards = "deny"` 配合 `allow-wildcard-paths = true`：只有私有 crate（`publish = false`）里的路径依赖不算通配。所以本 workspace 的每个 crate 都必须写 `publish.workspace = true`。

仓库已有 `.gitignore`，其中的 `/target/`、`**/target/`、`*.berthrec.local` 覆盖了本计划产生的构建产物与本地录制文件，不需要改动。

- [ ] **Step 3: 写 term-core 的 Cargo.toml 与 lib.rs**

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

// grid 是 crate 内部模块，Task 4 接入 Screen 之前只有单元测试用到它；到时去掉这个 allow。
#[allow(dead_code)]
mod grid;
pub mod width;

pub use grid::{CellWidth, Color};
```

- [ ] **Step 4: 写失败的测试**

`grid` 是 crate 私有模块，它的测试写成模块内的单元测试，随 Step 6 的 `grid.rs` 一起给出；这里先写公开的 `width` 模块的集成测试。

`crates/term-core/tests/width.rs`：

```rust
use term_core::width::{is_wide, is_zero_width};

#[test]
fn cjk_and_fullwidth_are_wide() {
    assert!(is_wide('中'));
    assert!(is_wide('한'));
    assert!(is_wide('Ａ'));
}

#[test]
fn common_emoji_are_wide() {
    for c in ['😀', '🚀', '✅', '⭐', '⌛', '❌', '⚡', '🧪', '🪄'] {
        assert!(is_wide(c), "{c} U+{:04X}", c as u32);
    }
}

#[test]
fn ascii_latin_and_text_symbols_are_narrow() {
    for c in ['a', 'é', '─', '➜', '✔', '✗', '❤', '☀', '→'] {
        assert!(!is_wide(c), "{c} U+{:04X}", c as u32);
    }
}

#[test]
fn combining_marks_are_zero_width() {
    for c in ['\u{0301}', '\u{200B}', '\u{200D}', '\u{FE0F}', '\u{0E34}'] {
        assert!(is_zero_width(c), "U+{:04X}", c as u32);
    }
    assert!(!is_zero_width('a'));
    assert!(!is_zero_width('ก'));
}

#[test]
fn hangul_medial_and_final_jamo_are_zero_width() {
    assert!(is_wide('\u{1112}'));
    assert!(is_zero_width('\u{1161}'));
    assert!(is_zero_width('\u{11AB}'));
}

#[test]
fn zero_width_takes_precedence_over_wide_ranges() {
    assert!(is_zero_width('\u{3099}'));
    assert!(!is_wide('\u{3099}'));
    assert!(!is_wide('\u{302A}'));
}
```

- [ ] **Step 5: 运行测试，确认失败**

Run: `cargo test -p term-core`
Expected: 编译失败，``error[E0583]: file not found for module `grid` ``（`width` 同样报一条）。

- [ ] **Step 6: 实现 grid.rs 与 width.rs**

`crates/term-core/src/grid.rs`：

```rust
//! P0a 的网格（crate 内部）：每个 cell 直接存字素簇文本与画笔。
//! 8 字节 Cell 与每页 style 表在 S4 实现（docs/01 第 3 节），届时本模块整体替换，
//! 所以 crate 之外只导出 `Color` 与 `CellWidth`。
//!
//! 不变量：`WideHead` 的右邻一定是 `WideTail`，`WideTail` 的左邻一定是 `WideHead`。
//! 所有会改动 cell 的方法都负责维持它；被拆开的另一半变成空白（保留原画笔）。

use std::fmt;

/// 单个 cell 的字素簇上限（UTF-8 字节数）；放不下的码点整个丢弃。
pub(crate) const MAX_CLUSTER_BYTES: usize = 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Attrs {
    pub bold: bool,
    pub inverse: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pen {
    pub fg: Color,
    pub bg: Color,
    pub attrs: Attrs,
}

impl Pen {
    pub const DEFAULT: Pen = Pen {
        fg: Color::Default,
        bg: Color::Default,
        attrs: Attrs {
            bold: false,
            inverse: false,
        },
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellWidth {
    Narrow,
    WideHead,
    WideTail,
}

/// 定长内联存储的字素簇文本。未用到的字节恒为 0，所以可以直接按字节比较。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct CellText {
    len: u8,
    buf: [u8; MAX_CLUSTER_BYTES],
}

impl CellText {
    pub const EMPTY: CellText = CellText {
        len: 0,
        buf: [0; MAX_CLUSTER_BYTES],
    };

    pub const SPACE: CellText = {
        let mut buf = [0; MAX_CLUSTER_BYTES];
        buf[0] = b' ';
        CellText { len: 1, buf }
    };

    pub fn from_char(c: char) -> CellText {
        let mut text = CellText::EMPTY;
        text.push(c);
        text
    }

    /// 追加一个码点；放不下时返回 false，内容不变。
    pub fn push(&mut self, c: char) -> bool {
        let start = self.len as usize;
        let end = start + c.len_utf8();
        if end > MAX_CLUSTER_BYTES {
            return false;
        }
        c.encode_utf8(&mut self.buf[start..end]);
        self.len = end as u8;
        true
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }
}

impl fmt::Debug for CellText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cell {
    pub text: CellText,
    pub pen: Pen,
    pub width: CellWidth,
}

impl Cell {
    pub const BLANK: Cell = Cell {
        text: CellText::SPACE,
        pen: Pen::DEFAULT,
        width: CellWidth::Narrow,
    };

    /// 擦除后的空白 cell：保留当前背景色（BCE），其余属性复位。
    pub fn erased(pen: Pen) -> Cell {
        Cell {
            text: CellText::SPACE,
            pen: Pen {
                bg: pen.bg,
                ..Pen::DEFAULT
            },
            width: CellWidth::Narrow,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Grid {
    cols: u16,
    rows: u16,
    cells: Vec<Cell>,
}

impl Grid {
    pub fn new(cols: u16, rows: u16) -> Grid {
        assert!(cols > 0 && rows > 0, "grid must be at least 1x1");
        Grid {
            cols,
            rows,
            cells: vec![Cell::BLANK; cols as usize * rows as usize],
        }
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    fn index(&self, x: u16, y: u16) -> usize {
        assert!(
            x < self.cols && y < self.rows,
            "cell ({x},{y}) out of bounds"
        );
        y as usize * self.cols as usize + x as usize
    }

    pub fn cell(&self, x: u16, y: u16) -> &Cell {
        &self.cells[self.index(x, y)]
    }

    fn cell_mut(&mut self, x: u16, y: u16) -> &mut Cell {
        let i = self.index(x, y);
        &mut self.cells[i]
    }

    pub fn row(&self, y: u16) -> &[Cell] {
        let start = self.index(0, y);
        &self.cells[start..start + self.cols as usize]
    }

    /// 一行的可见文本：宽字符尾部占位的文本为空，行尾空白被裁掉。
    pub fn row_text(&self, y: u16) -> String {
        let s: String = self.row(y).iter().map(|c| c.text.as_str()).collect();
        s.trim_end().to_string()
    }

    /// 把一个 cell 变成空白，保留它的画笔。
    fn blank(&mut self, x: u16, y: u16) {
        let cell = self.cell_mut(x, y);
        cell.text = CellText::SPACE;
        cell.width = CellWidth::Narrow;
    }

    /// 若 (x, y) 是宽字符的一半，把两半都变成空白。
    fn split_wide(&mut self, x: u16, y: u16) {
        match self.cell(x, y).width {
            CellWidth::Narrow => {}
            CellWidth::WideHead => {
                self.blank(x, y);
                if x + 1 < self.cols {
                    self.blank(x + 1, y);
                }
            }
            CellWidth::WideTail => {
                self.blank(x, y);
                if x > 0 {
                    self.blank(x - 1, y);
                }
            }
        }
    }

    /// 清掉一行里落单的宽字符半边（整行移位、改变列数之后调用）。
    fn repair_row(&mut self, y: u16) {
        let mut x = 0;
        while x < self.cols {
            match self.cell(x, y).width {
                CellWidth::Narrow => {}
                CellWidth::WideHead
                    if x + 1 < self.cols && self.cell(x + 1, y).width == CellWidth::WideTail =>
                {
                    x += 1;
                }
                _ => self.blank(x, y),
            }
            x += 1;
        }
    }

    /// 在 (x, y) 写入一个字符；`wide` 时占 x 与 x + 1 两格（调用方保证 x + 1 < cols）。
    /// 被覆盖到的宽字符先整体清掉。
    pub fn put(&mut self, x: u16, y: u16, c: char, pen: Pen, wide: bool) {
        self.split_wide(x, y);
        let width = if wide {
            self.split_wide(x + 1, y);
            *self.cell_mut(x + 1, y) = Cell {
                text: CellText::EMPTY,
                pen,
                width: CellWidth::WideTail,
            };
            CellWidth::WideHead
        } else {
            CellWidth::Narrow
        };
        *self.cell_mut(x, y) = Cell {
            text: CellText::from_char(c),
            pen,
            width,
        };
    }

    /// (x, y) 所属字素簇的起始列：宽字符尾部归到头部。
    fn cluster_x(&self, x: u16, y: u16) -> u16 {
        if self.cell(x, y).width == CellWidth::WideTail && x > 0 {
            x - 1
        } else {
            x
        }
    }

    /// 把一个码点并入 (x, y) 所在 cell 的字素簇；超过 `MAX_CLUSTER_BYTES` 时丢弃并返回 false。
    pub fn append(&mut self, x: u16, y: u16, c: char) -> bool {
        let x = self.cluster_x(x, y);
        self.cell_mut(x, y).text.push(c)
    }

    /// 把第 y 行的 [x0, x1) 擦成空白；边界上被切开的宽字符整体清掉。
    pub fn erase(&mut self, y: u16, x0: u16, x1: u16, pen: Pen) {
        let x1 = x1.min(self.cols);
        if x0 >= x1 {
            return;
        }
        self.split_wide(x0, y);
        self.split_wide(x1 - 1, y);
        for x in x0..x1 {
            *self.cell_mut(x, y) = Cell::erased(pen);
        }
    }

    /// ICH：在 (x, y) 处插入 n 个空白，右侧内容右移，移出行尾的丢弃。
    pub fn insert_blanks(&mut self, x: u16, y: u16, n: u16, pen: Pen) {
        let n = n.min(self.cols - x) as usize;
        self.split_wide(x, y);
        let start = self.index(x, y);
        let end = self.index(0, y) + self.cols as usize;
        self.cells[start..end].rotate_right(n);
        for c in &mut self.cells[start..start + n] {
            *c = Cell::erased(pen);
        }
        self.repair_row(y);
    }

    /// DCH：删除 (x, y) 起的 n 个 cell，右侧内容左移，行尾补空白。
    pub fn delete_chars(&mut self, x: u16, y: u16, n: u16, pen: Pen) {
        let n = n.min(self.cols - x) as usize;
        let start = self.index(x, y);
        let end = self.index(0, y) + self.cols as usize;
        self.cells[start..end].rotate_left(n);
        for c in &mut self.cells[end - n..end] {
            *c = Cell::erased(pen);
        }
        self.repair_row(y);
    }

    /// 在 [top, bottom] 行区域内上滚 n 行，底部补空白行。
    pub fn scroll_up(&mut self, top: u16, bottom: u16, n: u16, pen: Pen) {
        let cols = self.cols as usize;
        let start = top as usize * cols;
        let end = (bottom as usize + 1) * cols;
        let shift = (n as usize * cols).min(end - start);
        self.cells[start..end].rotate_left(shift);
        for c in &mut self.cells[end - shift..end] {
            *c = Cell::erased(pen);
        }
    }

    /// 在 [top, bottom] 行区域内下滚 n 行，顶部补空白行。
    pub fn scroll_down(&mut self, top: u16, bottom: u16, n: u16, pen: Pen) {
        let cols = self.cols as usize;
        let start = top as usize * cols;
        let end = (bottom as usize + 1) * cols;
        let shift = (n as usize * cols).min(end - start);
        self.cells[start..end].rotate_right(shift);
        for c in &mut self.cells[start..start + shift] {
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
        for y in 0..rows {
            self.repair_row(y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEN: Pen = Pen::DEFAULT;

    fn put_str(g: &mut Grid, x: u16, y: u16, s: &str) {
        let mut x = x;
        for c in s.chars() {
            let wide = c as u32 >= 0x2E80;
            g.put(x, y, c, PEN, wide);
            x += if wide { 2 } else { 1 };
        }
    }

    fn widths(g: &Grid, y: u16) -> String {
        g.row(y)
            .iter()
            .map(|c| match c.width {
                CellWidth::Narrow => 'n',
                CellWidth::WideHead => 'H',
                CellWidth::WideTail => 'T',
            })
            .collect()
    }

    fn assert_no_orphans(g: &Grid) {
        for y in 0..g.rows() {
            let w = widths(g, y);
            assert!(!w.replace("HT", "").contains(['H', 'T']), "row {y}: {w}");
        }
    }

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
        put_str(&mut g, 0, 1, "b");
        put_str(&mut g, 0, 2, "c");
        g.scroll_up(0, 2, 1, PEN);
        assert_eq!(g.row_text(0), "b");
        assert_eq!(g.row_text(1), "c");
        assert_eq!(g.row_text(2), "");
    }

    #[test]
    fn scroll_down_within_region() {
        let mut g = Grid::new(2, 3);
        put_str(&mut g, 0, 0, "a");
        put_str(&mut g, 0, 1, "b");
        g.scroll_down(1, 2, 1, PEN);
        assert_eq!(g.row_text(0), "a");
        assert_eq!(g.row_text(1), "");
        assert_eq!(g.row_text(2), "b");
    }

    #[test]
    fn scroll_by_more_than_region_clears_it() {
        let mut g = Grid::new(2, 4);
        for y in 0..4 {
            put_str(&mut g, 0, y, "x");
        }
        g.scroll_up(1, 2, 2, PEN);
        g.scroll_down(1, 2, 9, PEN);
        assert_eq!(g.row_text(0), "x");
        assert_eq!(g.row_text(1), "");
        assert_eq!(g.row_text(2), "");
        assert_eq!(g.row_text(3), "x");
    }

    #[test]
    fn erase_keeps_background_only() {
        let mut g = Grid::new(3, 1);
        let pen = Pen {
            fg: Color::Indexed(1),
            bg: Color::Indexed(4),
            ..Pen::DEFAULT
        };
        put_str(&mut g, 1, 0, "x");
        g.erase(0, 0, 3, pen);
        let c = g.cell(1, 0);
        assert_eq!(c.text.as_str(), " ");
        assert_eq!(c.pen.bg, Color::Indexed(4));
        assert_eq!(c.pen.fg, Color::Default);
    }

    #[test]
    fn wide_char_occupies_head_and_tail() {
        let mut g = Grid::new(4, 1);
        put_str(&mut g, 0, 0, "中a");
        assert_eq!(widths(&g, 0), "HTnn");
        assert_eq!(g.cell(1, 0).text.as_str(), "");
        assert_eq!(g.row_text(0), "中a");
    }

    #[test]
    fn overwriting_half_of_wide_clears_the_other_half() {
        let mut g = Grid::new(6, 2);
        put_str(&mut g, 0, 0, "中中");
        g.put(1, 0, 'a', PEN, false);
        assert_eq!(widths(&g, 0), "nnHTnn");
        assert_eq!(g.row_text(0), " a中");
        g.put(2, 0, 'b', PEN, false);
        assert_eq!(widths(&g, 0), "nnnnnn");
        assert_eq!(g.row_text(0), " ab");
        put_str(&mut g, 0, 1, "中中");
        g.put(1, 1, '文', PEN, true);
        assert_eq!(widths(&g, 1), "nHTnnn");
        assert_eq!(g.row_text(1), " 文");
    }

    #[test]
    fn erase_splits_wide_at_both_edges() {
        let mut g = Grid::new(6, 1);
        put_str(&mut g, 0, 0, "中中中");
        g.erase(0, 1, 5, PEN);
        assert_eq!(widths(&g, 0), "nnnnnn");
        assert_eq!(g.row_text(0), "");
    }

    #[test]
    fn insert_and_delete_never_leave_orphans() {
        let mut g = Grid::new(4, 3);
        put_str(&mut g, 0, 0, "ab中");
        g.insert_blanks(0, 0, 1, PEN);
        assert_eq!(widths(&g, 0), "nnnn");
        assert_eq!(g.row_text(0), " ab");
        put_str(&mut g, 0, 1, "中b");
        g.insert_blanks(1, 1, 1, PEN);
        assert_eq!(g.row_text(1), "   b");
        put_str(&mut g, 0, 2, "中b");
        g.delete_chars(0, 2, 1, PEN);
        assert_eq!(widths(&g, 2), "nnnn");
        assert_eq!(g.row_text(2), " b");
        assert_no_orphans(&g);
    }

    #[test]
    fn resize_keeps_top_left_and_drops_cut_wide_char() {
        let mut g = Grid::new(3, 2);
        put_str(&mut g, 0, 0, "a中");
        put_str(&mut g, 2, 1, "z");
        g.resize(2, 3);
        assert_eq!((g.cols(), g.rows()), (2, 3));
        assert_eq!(g.row_text(0), "a");
        assert_eq!(g.row_text(1), "");
        assert_no_orphans(&g);
    }

    #[test]
    fn append_builds_a_cluster_and_caps_its_length() {
        let mut g = Grid::new(4, 1);
        put_str(&mut g, 0, 0, "e");
        assert!(g.append(0, 0, '\u{301}'));
        assert_eq!(g.cell(0, 0).text.as_str(), "e\u{301}");
        for _ in 0..40 {
            g.append(0, 0, '\u{301}');
        }
        assert_eq!(g.cell(0, 0).text.as_str().len(), MAX_CLUSTER_BYTES);
        assert!(!g.append(0, 0, '\u{301}'));
    }

    #[test]
    fn append_on_wide_tail_targets_the_head() {
        let mut g = Grid::new(4, 1);
        put_str(&mut g, 0, 0, "中");
        assert!(g.append(1, 0, '\u{200D}'));
        assert_eq!(g.cell(0, 0).text.as_str(), "中\u{200D}");
        assert_eq!(g.cell(1, 0).text.as_str(), "");
    }
}
```

`crates/term-core/src/width.rs`：

```rust
//! P0a 的宽度判断：手写的区间表，只覆盖东亚宽字符、常见 emoji 与常见零宽字符。
//! 从 UCD 生成并锁定 Unicode 版本的表在 S4 实现（docs/01 第 6 节）；
//! 这里没列到的字符一律按窄字符处理。

/// 占两格的字符。零宽字符优先：`is_zero_width(c)` 为真时本函数返回 false。
pub fn is_wide(c: char) -> bool {
    if is_zero_width(c) {
        return false;
    }
    matches!(
        c as u32,
        0x1100..=0x115F
            // BMP 里默认按 emoji 呈现的符号（East Asian Width = W）
            | 0x231A..=0x231B
            | 0x2329..=0x232A
            | 0x23E9..=0x23EC
            | 0x23F0
            | 0x23F3
            | 0x25FD..=0x25FE
            | 0x2614..=0x2615
            | 0x2648..=0x2653
            | 0x267F
            | 0x2693
            | 0x26A1
            | 0x26AA..=0x26AB
            | 0x26BD..=0x26BE
            | 0x26C4..=0x26C5
            | 0x26CE
            | 0x26D4
            | 0x26EA
            | 0x26F2..=0x26F3
            | 0x26F5
            | 0x26FA
            | 0x26FD
            | 0x2705
            | 0x270A..=0x270B
            | 0x2728
            | 0x274C
            | 0x274E
            | 0x2753..=0x2755
            | 0x2757
            | 0x2795..=0x2797
            | 0x27B0
            | 0x27BF
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            // CJK 与全角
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
            // 辅助平面的 emoji（按整块近似）
            | 0x1F004
            | 0x1F0CF
            | 0x1F18E
            | 0x1F191..=0x1F19A
            | 0x1F200..=0x1F202
            | 0x1F210..=0x1F23B
            | 0x1F240..=0x1F248
            | 0x1F250..=0x1F251
            | 0x1F300..=0x1F64F
            | 0x1F680..=0x1F6FF
            | 0x1F7E0..=0x1F7EB
            | 0x1F900..=0x1F9FF
            | 0x1FA70..=0x1FAFF
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    )
}

/// 不占格的字符：组合符号、变体选择符、ZWJ 等格式控制符、谚文字母的中声与终声。
pub fn is_zero_width(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x0483..=0x0489
            // 希伯来文、阿拉伯文的点与标记
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            // 天城文
            | 0x0900..=0x0902
            | 0x093A
            | 0x093C
            | 0x0941..=0x0948
            | 0x094D
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            // 泰文、老挝文
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x0EB1
            | 0x0EB4..=0x0EBC
            | 0x0EC8..=0x0ECE
            // 谚文字母的中声与终声
            | 0x1160..=0x11FF
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            // 零宽空格、ZWNJ、ZWJ、方向标记与其他格式控制符
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x20D0..=0x20F0
            | 0x302A..=0x302D
            | 0x3099..=0x309A
            // 变体选择符
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFEFF
            | 0xE0020..=0xE007F
            | 0xE0100..=0xE01EF
    )
}
```

- [ ] **Step 7: 运行测试，确认通过**

Run: `cargo test -p term-core`
Expected: 单元测试（`src/lib.rs`，即 `grid::tests`）12 个、`tests/width.rs` 6 个全部 PASS。

- [ ] **Step 8: 写 CI 工作流**

`.github/workflows/ci.yml`：

```yaml
name: ci

# 只手动触发：gh workflow run ci --ref <分支>，或在 GitHub 的 Actions 页面点 Run workflow。
on:
  workflow_dispatch:

permissions:
  contents: read

concurrency:
  group: ${{ github.workflow }}-${{ github.ref }}
  cancel-in-progress: true

jobs:
  test:
    strategy:
      fail-fast: false
      matrix:
        os: [macos-15, ubuntu-24.04, windows-2025]
    runs-on: ${{ matrix.os }}
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@v7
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
    timeout-minutes: 10
    steps:
      - uses: actions/checkout@v7
      - uses: EmbarkStudios/cargo-deny-action@v2
        with:
          command: check bans
```

版本依据（2026-12-06 核对）：GitHub 托管 runner 已于 2026-09-23 移除 Node 20，JavaScript action 必须声明 `node24`。`actions/checkout@v7`（v7.0.1）与 `Swatinem/rust-cache@v2`（v2.9.3）的 `action.yml` 都是 `using: node24`；`actions/checkout@v4` 仍是 `node20`，不能再用。`EmbarkStudios/cargo-deny-action@v2`（v2.1.5，内含 cargo-deny 0.22.2）是 Docker action，不受 Node 版本影响，它会按仓库里的 `rust-toolchain.toml` 自行安装工具链。CI 不自动触发（推送与 PR 都不跑），需要验证时手动运行：`gh workflow run ci --ref <分支>`；同一分支上新的手动运行会取消旧的。

- [ ] **Step 9: 本地跑完整检查并生成 Cargo.lock**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 三条命令都以退出码 0 结束，输出里没有 `warning` 与 `error`；测试全部 PASS（12 + 6）；仓库根目录生成 `Cargo.lock`。

- [ ] **Step 10: 提交**

```bash
git add Cargo.toml Cargo.lock rust-toolchain.toml deny.toml .github/workflows/ci.yml crates/term-core
git commit -m "build: workspace、三平台 CI、依赖检查与 term-core 网格"
```

- [ ] **Step 11（人工）: 创建 GitHub 仓库并推送，确认 CI 全绿**

Run（需要你本人的 `gh` 登录；默认私有仓库）：

```bash
gh repo create berth --private --source . --push
gh workflow run ci --ref main
gh run watch
```

Expected: `ci` 工作流的 `test (macos-15)`、`test (ubuntu-24.04)`、`test (windows-2025)`、`deny` 四个作业全部成功。若某个 action 报运行时不受支持，用 `gh api repos/<owner>/<repo>/releases/latest` 查当时的最新主版本并升级；若 `deny` 作业报 `deny.toml` 字段不被识别，按当时 cargo-deny 版本的文档调整字段名（只改格式，不改禁止清单）。

---

### Task 2: term-core 解析器

**Files:**
- Create: `crates/term-core/src/parser.rs`
- Modify: `crates/term-core/src/lib.rs`
- Test: `crates/term-core/tests/parser.rs`

**Interfaces:**
- Consumes: 无
- Produces:
  - `term_core::parser::Perform` trait：`print(&mut self, c: char)`、`execute(&mut self, byte: u8)`、`csi_dispatch(&mut self, params: &Params, private: Option<u8>, intermediates: &[u8], action: u8)`、`esc_dispatch(&mut self, intermediates: &[u8], byte: u8)`、`osc_dispatch(&mut self, data: &[u8])`
  - `term_core::parser::Params`：`is_empty() -> bool`、`overflowed() -> bool`、`groups() -> Groups<'_>`（迭代 `&[u16]`，每组非空，`[0]` 是主参数，其余是它的冒号子参数）、`main(i: usize) -> Option<u16>`（第 i 组的主参数）
  - `term_core::parser::Parser`：`Parser::new()`、`feed<P: Perform>(&mut self, p: &mut P, bytes: &[u8])`
  - 常量 `MAX_PARAMS = 32`（一条 CSI 里参数与子参数的总数）、`MAX_INTERMEDIATES = 2`、`MAX_OSC = 4096`
  - 行为约定：
    - 冒号子参数与主参数同组交付，不拆成独立参数；空参数与空子参数记为 0（`38:2::r:g:b` 是一组 `[38, 2, 0, r, g, b]`）
    - 参数值在 65535 处饱和；超过 `MAX_PARAMS` 的值丢弃，其余照常分派，`Params::overflowed()` 为真
    - 中间字节超过 `MAX_INTERMEDIATES` 时整条 ESC / CSI 序列丢弃（不分派）
    - OSC 载荷超过 `MAX_OSC` 时整条丢弃（不截断分派）
    - CAN（0x18）、SUB（0x1A）在任何状态下回到 Ground，包括 OSC / DCS / SOS / PM / APC 字符串内部；未完成的序列或字符串丢弃
    - DEL（0x7F）在 ESC / CSI 序列内部与 Ground 状态下都被忽略
    - 解码出的 C1 码点（U+0080–U+009F）不交给 `print`；原始字节 0x80–0x9F 也不解释为 C1
    - 非法 UTF-8 输出 U+FFFD；多字节序列可以跨 `feed` 续接
- 与设计文档的差异（docs/01 第 2 节）：
  - `Perform` 的形状不同于 docs/01 第 2.4 节：`print` 逐个 `char` 而不是合并后的 `&str`；方法名是 `csi_dispatch` / `esc_dispatch` / `osc_dispatch`；`osc_dispatch` 不带 `OscTerminator`；没有 `dcs_hook` / `dcs_put` / `dcs_unhook` / `apc`
  - `Params` 的值是 `u16`（docs/01 第 2.3 节是 `u32`）；分组用切片表示，没有 `ParamGroup { main, sub }`
  - 状态机是 9 个状态而不是 14 个：DCS、SOS、PM、APC 合并成一个只负责跳过内容的 `StringIgnore`
  - 没有 docs/01 第 2.1 节的 SIMD 快路径，逐字节推进
- 未实现 / 留到 S4：
  - DCS 透传（hook / put / unhook）、APC 载荷交付
  - OSC 52、7577 各自更大的长度上限（现在统一 4096）
  - ESC / CSI 序列内部出现 >= 0x80 的字节时序列直接作废，该字节不再作为文本解码

- [ ] **Step 1: 写失败的测试**

`crates/term-core/tests/parser.rs`：

```rust
use term_core::parser::{MAX_INTERMEDIATES, MAX_OSC, MAX_PARAMS, Params, Parser, Perform};

#[derive(Debug, PartialEq)]
enum Ev {
    Print(char),
    Exec(u8),
    /// 参数按组记录：每组第一个是主参数，其余是冒号子参数。
    Csi(Vec<Vec<u16>>, Option<u8>, Vec<u8>, char),
    Esc(Vec<u8>, char),
    Osc(Vec<u8>),
}

#[derive(Default)]
struct Rec {
    evs: Vec<Ev>,
    overflowed: bool,
}

impl Perform for Rec {
    fn print(&mut self, c: char) {
        self.evs.push(Ev::Print(c));
    }
    fn execute(&mut self, byte: u8) {
        self.evs.push(Ev::Exec(byte));
    }
    fn csi_dispatch(&mut self, params: &Params, private: Option<u8>, inter: &[u8], action: u8) {
        self.overflowed |= params.overflowed();
        let groups = params.groups().map(<[u16]>::to_vec).collect();
        self.evs
            .push(Ev::Csi(groups, private, inter.to_vec(), action as char));
    }
    fn esc_dispatch(&mut self, inter: &[u8], byte: u8) {
        self.evs.push(Ev::Esc(inter.to_vec(), byte as char));
    }
    fn osc_dispatch(&mut self, data: &[u8]) {
        self.evs.push(Ev::Osc(data.to_vec()));
    }
}

fn record(chunks: &[&[u8]]) -> Rec {
    let mut p = Parser::new();
    let mut r = Rec::default();
    for c in chunks {
        p.feed(&mut r, c);
    }
    r
}

fn parse(chunks: &[&[u8]]) -> Vec<Ev> {
    record(chunks).evs
}

/// 每个参数各自成组的 CSI（没有冒号子参数）。
fn csi(params: &[u16], private: Option<u8>, inter: &[u8], action: char) -> Ev {
    let groups = params.iter().map(|&v| vec![v]).collect();
    Ev::Csi(groups, private, inter.to_vec(), action)
}

#[test]
fn prints_ascii_and_executes_c0() {
    assert_eq!(
        parse(&[b"a\r\n"]),
        vec![Ev::Print('a'), Ev::Exec(b'\r'), Ev::Exec(b'\n')]
    );
}

#[test]
fn utf8_split_across_chunks() {
    let bytes = "中".as_bytes();
    assert_eq!(parse(&[&bytes[..1], &bytes[1..]]), vec![Ev::Print('中')]);
}

#[test]
fn invalid_utf8_becomes_replacement_char() {
    assert_eq!(parse(&[b"\xff"]), vec![Ev::Print('\u{FFFD}')]);
    assert_eq!(
        parse(&[b"\xe4\x41"]),
        vec![Ev::Print('\u{FFFD}'), Ev::Print('A')]
    );
    assert_eq!(parse(&[b"\xed\xa0\x80"]), vec![Ev::Print('\u{FFFD}')]);
}

#[test]
fn c1_code_points_are_not_printed() {
    assert_eq!(
        parse(&[b"a\xc2\x9bb"]),
        vec![Ev::Print('a'), Ev::Print('b')]
    );
    assert_eq!(parse(&[b"\xc2\xa0"]), vec![Ev::Print('\u{A0}')]);
}

#[test]
fn csi_with_params() {
    assert_eq!(parse(&[b"\x1b[1;22H"]), vec![csi(&[1, 22], None, b"", 'H')]);
}

#[test]
fn csi_empty_params_are_zero() {
    assert_eq!(parse(&[b"\x1b[;5H"]), vec![csi(&[0, 5], None, b"", 'H')]);
    assert_eq!(parse(&[b"\x1b[5;H"]), vec![csi(&[5, 0], None, b"", 'H')]);
    assert_eq!(parse(&[b"\x1b[H"]), vec![csi(&[], None, b"", 'H')]);
}

#[test]
fn csi_private_marker_and_intermediate() {
    assert_eq!(
        parse(&[b"\x1b[?25l"]),
        vec![csi(&[25], Some(b'?'), b"", 'l')]
    );
    assert_eq!(parse(&[b"\x1b[2 q"]), vec![csi(&[2], None, b" ", 'q')]);
}

#[test]
fn colon_sub_parameters_stay_in_their_group() {
    assert_eq!(
        parse(&[b"\x1b[4:3m"]),
        vec![Ev::Csi(vec![vec![4, 3]], None, vec![], 'm')]
    );
    assert_eq!(
        parse(&[b"\x1b[1;38:2::10:20:30;7m"]),
        vec![Ev::Csi(
            vec![vec![1], vec![38, 2, 0, 10, 20, 30], vec![7]],
            None,
            vec![],
            'm'
        )]
    );
}

#[test]
fn params_main_reads_the_first_value_of_each_group() {
    struct Mains(Vec<Option<u16>>);
    impl Perform for Mains {
        fn print(&mut self, _: char) {}
        fn execute(&mut self, _: u8) {}
        fn csi_dispatch(&mut self, params: &Params, _: Option<u8>, _: &[u8], _: u8) {
            self.0 = (0..3).map(|i| params.main(i)).collect();
            assert!(!params.is_empty());
        }
        fn esc_dispatch(&mut self, _: &[u8], _: u8) {}
        fn osc_dispatch(&mut self, _: &[u8]) {}
    }
    let mut m = Mains(Vec::new());
    Parser::new().feed(&mut m, b"\x1b[4:3;9m");
    assert_eq!(m.0, vec![Some(4), Some(9), None]);
}

#[test]
fn csi_split_across_chunks() {
    assert_eq!(parse(&[b"\x1b[3", b"1m"]), vec![csi(&[31], None, b"", 'm')]);
}

#[test]
fn csi_numbers_saturate() {
    assert_eq!(
        parse(&[b"\x1b[99999999999999999999;65536H"]),
        vec![csi(&[65535, 65535], None, b"", 'H')]
    );
}

#[test]
fn osc_terminated_by_bel_and_st() {
    assert_eq!(parse(&[b"\x1b]2;hi\x07"]), vec![Ev::Osc(b"2;hi".to_vec())]);
    assert_eq!(
        parse(&[b"\x1b]0;yo\x1b\\"]),
        vec![Ev::Osc(b"0;yo".to_vec())]
    );
}

#[test]
fn can_and_sub_abort_csi() {
    assert_eq!(parse(&[b"\x1b[31\x18x"]), vec![Ev::Print('x')]);
    assert_eq!(parse(&[b"\x1b[31\x1ax"]), vec![Ev::Print('x')]);
}

#[test]
fn can_and_sub_abort_strings() {
    assert_eq!(parse(&[b"\x1b]2;a\x18b"]), vec![Ev::Print('b')]);
    assert_eq!(
        parse(&[b"\x1b]2;a\x1ab\x07"]),
        vec![Ev::Print('b'), Ev::Exec(7)]
    );
    assert_eq!(parse(&[b"\x1bPabc\x18x"]), vec![Ev::Print('x')]);
    assert_eq!(parse(&[b"\x1b]2;a\x1b\x18b"]), vec![Ev::Print('b')]);
}

#[test]
fn c0_inside_csi_is_executed() {
    assert_eq!(
        parse(&[b"\x1b[1\r2H"]),
        vec![Ev::Exec(b'\r'), csi(&[12], None, b"", 'H')]
    );
}

#[test]
fn del_is_ignored_inside_sequences() {
    assert_eq!(parse(&[b"\x1b[3\x7f1m"]), vec![csi(&[31], None, b"", 'm')]);
    assert_eq!(parse(&[b"\x1b\x7f7"]), vec![Ev::Esc(vec![], '7')]);
    assert_eq!(parse(&[b"a\x7fb"]), vec![Ev::Print('a'), Ev::Print('b')]);
}

#[test]
fn esc_dispatch() {
    assert_eq!(parse(&[b"\x1b7"]), vec![Ev::Esc(vec![], '7')]);
    assert_eq!(parse(&[b"\x1b(B"]), vec![Ev::Esc(vec![b'('], 'B')]);
}

#[test]
fn too_many_intermediates_drop_the_sequence() {
    let mut esc = b"\x1b".to_vec();
    esc.extend(std::iter::repeat_n(b'#', 100_000));
    esc.extend_from_slice(b"8x");
    assert_eq!(parse(&[&esc]), vec![Ev::Print('x')]);

    let mut seq = b"\x1b[1".to_vec();
    seq.extend(std::iter::repeat_n(b' ', MAX_INTERMEDIATES + 1));
    seq.extend_from_slice(b"qx");
    assert_eq!(parse(&[&seq]), vec![Ev::Print('x')]);

    assert_eq!(parse(&[b"\x1b[1 !q"]), vec![csi(&[1], None, b" !", 'q')]);
}

#[test]
fn params_are_capped() {
    let mut seq = b"\x1b[".to_vec();
    for _ in 0..40 {
        seq.extend_from_slice(b"1;");
    }
    seq.push(b'm');
    let rec = record(&[&seq]);
    assert!(rec.overflowed);
    match &rec.evs[0] {
        Ev::Csi(groups, ..) => assert_eq!(groups.len(), MAX_PARAMS),
        other => panic!("unexpected {other:?}"),
    }
    assert!(!record(&[b"\x1b[1;2m"]).overflowed);
}

#[test]
fn oversized_osc_is_dropped_whole() {
    let mut seq = b"\x1b]2;".to_vec();
    seq.extend(std::iter::repeat_n(b'a', MAX_OSC - 2));
    seq.push(0x07);
    match &parse(&[&seq])[..] {
        [Ev::Osc(data)] => assert_eq!(data.len(), MAX_OSC),
        other => panic!("unexpected {other:?}"),
    }

    let mut seq = b"\x1b]2;".to_vec();
    seq.extend(std::iter::repeat_n(b'a', MAX_OSC + 100));
    seq.extend_from_slice(b"\x07x");
    assert_eq!(parse(&[&seq]), vec![Ev::Print('x')]);
}

#[test]
fn dcs_and_apc_are_ignored() {
    assert_eq!(parse(&[b"\x1bPq#0;1;2\x1b\\a"]), vec![Ev::Print('a')]);
    assert_eq!(parse(&[b"\x1b_Gf=24\x1b\\b"]), vec![Ev::Print('b')]);
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p term-core --test parser`
Expected: 编译失败，``error[E0432]: unresolved import `term_core::parser` ``。

- [ ] **Step 3: 实现解析器**

`crates/term-core/src/lib.rs`：

```rust
//! Berth 终端内核：输入字节，输出网格状态与事件；不做 IO，不依赖任何 crate（docs/01）。

// grid 是 crate 内部模块，Task 4 接入 Screen 之前只有单元测试用到它；到时去掉这个 allow。
#[allow(dead_code)]
mod grid;
pub mod parser;
pub mod width;

pub use grid::{CellWidth, Color};
```

`crates/term-core/src/parser.rs`：

```rust
//! VT 状态机（Paul Williams DEC 解析器的子集，docs/01 第 2.2 节）+ UTF-8 增量解码。
//! UTF-8 下 0x80–0x9F 不解释为 C1；解码出的 U+0080–U+009F 也不交给 `print`。
//! CSI 参数按 `;` 分组，`:` 分隔的子参数留在同一组里（docs/01 第 2.3 节）。

pub const MAX_PARAMS: usize = 32;
pub const MAX_INTERMEDIATES: usize = 2;
pub const MAX_OSC: usize = 4096;

/// CSI 参数：扁平存储，位掩码标记「与前一个值同组」的子参数。
/// 空参数记为 0；超过 `MAX_PARAMS` 的值丢弃并置 `overflowed`。
#[derive(Clone, Debug, Default)]
pub struct Params {
    values: [u16; MAX_PARAMS],
    sub_mask: u32,
    len: u8,
    overflow: bool,
}

impl Params {
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 序列里的参数个数超过了 `MAX_PARAMS`，多出的已丢弃。
    pub fn overflowed(&self) -> bool {
        self.overflow
    }

    /// 按组遍历：每组是一个非空切片，`[0]` 是主参数，其余是它的冒号子参数。
    pub fn groups(&self) -> Groups<'_> {
        Groups {
            params: self,
            pos: 0,
        }
    }

    /// 第 i 组的主参数。
    pub fn main(&self, i: usize) -> Option<u16> {
        self.groups().nth(i).map(|g| g[0])
    }

    fn clear(&mut self) {
        self.sub_mask = 0;
        self.len = 0;
        self.overflow = false;
    }

    fn push(&mut self, value: u16, sub: bool) {
        let i = self.len as usize;
        if i == MAX_PARAMS {
            self.overflow = true;
            return;
        }
        self.values[i] = value;
        if sub {
            self.sub_mask |= 1 << i;
        }
        self.len += 1;
    }
}

pub struct Groups<'a> {
    params: &'a Params,
    pos: usize,
}

impl<'a> Iterator for Groups<'a> {
    type Item = &'a [u16];

    fn next(&mut self) -> Option<&'a [u16]> {
        let len = self.params.len as usize;
        if self.pos >= len {
            return None;
        }
        let start = self.pos;
        let mut end = start + 1;
        while end < len && self.params.sub_mask & (1 << end) != 0 {
            end += 1;
        }
        self.pos = end;
        Some(&self.params.values[start..end])
    }
}

pub trait Perform {
    fn print(&mut self, c: char);
    fn execute(&mut self, byte: u8);
    fn csi_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
    );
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
    params: Params,
    cur_param: Option<u32>,
    cur_is_sub: bool,
    has_params: bool,
    private: Option<u8>,
    intermediates: Vec<u8>,
    intermediates_overflow: bool,
    osc: Vec<u8>,
    osc_overflow: bool,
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
            params: Params::default(),
            cur_param: None,
            cur_is_sub: false,
            has_params: false,
            private: None,
            intermediates: Vec::with_capacity(MAX_INTERMEDIATES),
            intermediates_overflow: false,
            osc: Vec::new(),
            osc_overflow: false,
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
        self.cur_is_sub = false;
        self.has_params = false;
        self.private = None;
        self.intermediates.clear();
        self.intermediates_overflow = false;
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

    /// 中间字节最多保留 `MAX_INTERMEDIATES` 个；超出后整条序列在分派时丢弃。
    fn push_intermediate(&mut self, b: u8) {
        if self.intermediates.len() < MAX_INTERMEDIATES {
            self.intermediates.push(b);
        } else {
            self.intermediates_overflow = true;
        }
    }

    fn push_param(&mut self) {
        let v = self.cur_param.take().unwrap_or(0);
        self.params.push(v as u16, self.cur_is_sub);
    }

    fn param_byte(&mut self, b: u8) {
        self.has_params = true;
        if b.is_ascii_digit() {
            let v = self.cur_param.unwrap_or(0) * 10 + (b - b'0') as u32;
            self.cur_param = Some(v.min(u16::MAX as u32));
        } else {
            self.push_param();
            self.cur_is_sub = b == b':';
        }
    }

    fn dispatch_csi<P: Perform>(&mut self, p: &mut P, action: u8) {
        if self.has_params {
            self.push_param();
        }
        if !self.intermediates_overflow {
            p.csi_dispatch(&self.params, self.private, &self.intermediates, action);
        }
        self.state = State::Ground;
    }

    fn dispatch_esc<P: Perform>(&mut self, p: &mut P, byte: u8) {
        if !self.intermediates_overflow {
            p.esc_dispatch(&self.intermediates, byte);
        }
        self.state = State::Ground;
    }

    fn advance<P: Perform>(&mut self, p: &mut P, b: u8) {
        // CAN / SUB：任何状态下回到 Ground，未完成的序列或字符串整条丢弃。
        if matches!(b, 0x18 | 0x1A) && self.state != State::Ground {
            self.esc_in_string = false;
            self.state = State::Ground;
            return;
        }
        let in_string = matches!(self.state, State::OscString | State::StringIgnore);
        if b == 0x1B && !in_string {
            self.flush_utf8(p);
            self.enter_escape();
            return;
        }
        match self.state {
            State::Ground => self.ground(p, b),
            State::Escape => match b {
                0x20..=0x2F => {
                    self.push_intermediate(b);
                    self.state = State::EscapeIntermediate;
                }
                b'[' => {
                    self.clear();
                    self.state = State::CsiEntry;
                }
                b']' => {
                    self.osc.clear();
                    self.osc_overflow = false;
                    self.state = State::OscString;
                }
                b'P' | b'X' | b'^' | b'_' => self.state = State::StringIgnore,
                0x30..=0x7E => self.dispatch_esc(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.state = State::Ground,
            },
            State::EscapeIntermediate => match b {
                0x20..=0x2F => self.push_intermediate(b),
                0x30..=0x7E => self.dispatch_esc(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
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
                    self.push_intermediate(b);
                    self.state = State::CsiIntermediate;
                }
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.state = State::CsiIgnore,
            },
            State::CsiParam => match b {
                b'0'..=b'9' | b';' | b':' => self.param_byte(b),
                0x3C..=0x3F => self.state = State::CsiIgnore,
                0x20..=0x2F => {
                    self.push_intermediate(b);
                    self.state = State::CsiIntermediate;
                }
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.state = State::CsiIgnore,
            },
            State::CsiIntermediate => match b {
                0x20..=0x2F => self.push_intermediate(b),
                0x30..=0x3F => self.state = State::CsiIgnore,
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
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

    fn finish_string<P: Perform>(&mut self, p: &mut P) {
        // 超过 MAX_OSC 的 OSC 整条丢弃，不做截断分派。
        if self.state == State::OscString && !self.osc_overflow {
            p.osc_dispatch(&self.osc);
        }
        self.state = State::Ground;
    }

    fn string_byte<P: Perform>(&mut self, p: &mut P, b: u8) {
        if self.esc_in_string {
            self.esc_in_string = false;
            if b == b'\\' {
                self.finish_string(p);
            } else {
                self.enter_escape();
                self.advance(p, b);
            }
            return;
        }
        match b {
            0x1B => self.esc_in_string = true,
            0x07 => self.finish_string(p),
            _ => {
                if self.state == State::OscString {
                    if self.osc.len() < MAX_OSC {
                        self.osc.push(b);
                    } else {
                        self.osc_overflow = true;
                    }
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
            _ => self.utf8.push(b, &mut |c| {
                // C1 控制码点只接受 ESC + 0x40–0x5F 的 7 位形式，这里直接丢弃。
                if !('\u{80}'..='\u{9F}').contains(&c) {
                    p.print(c);
                }
            }),
        }
    }
}
```

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p term-core --test parser`
Expected: 21 个测试全部 PASS。

- [ ] **Step 5: clippy 与提交**

Run: `cargo fmt --all --check && cargo clippy -p term-core --all-targets -- -D warnings`
Expected: 退出码 0，输出里没有 `warning` 与 `error`。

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
    - 没有 CSI 修饰参数形式的键（`Char`、`Enter`、`Tab`、`Backspace`、`Escape`）：Alt 一律编码成 ESC 前缀（Alt+Tab 是 `ESC \t`，Alt+Shift+Tab 是 `ESC ESC [ Z`，Alt+Esc 是 `ESC ESC`）
    - 方向键、Home / End、F1–F12、Insert / Delete / PageUp / PageDown：修饰键用 xterm 的 `1 + shift + 2·alt + 4·ctrl` 参数
    - `F(0)` 与 `F(13)` 以上返回空
  - `encode_paste(text: &str, bracketed: bool) -> Vec<u8>`：bracketed 模式下用 `ESC [ 200 ~` / `ESC [ 201 ~` 包裹，内容里的结束标记**循环剥除到一个不剩**（只剥一次时，`ESC[20` + `ESC[201~` + `1~` 会拼出新的结束标记）；非 bracketed 模式下把 `\r\n` 与 `\n` 统一成 `\r`
- 与设计文档的差异：
  - 与 docs/02 第 5 节的 `KeyEvent` 相比，P0a 没有 `kind`、`text`、`shifted`、`base_layout`；编码函数是 `encode_legacy(ev, app_cursor) -> Vec<u8>`，不是 `encode_key(ev, flags, legacy) -> SmallVec`
- 未实现 / 留到 S4：
  - Kitty 键盘协议、modifyOtherKeys、小键盘应用模式（DECKPAM）、F13 以上
  - 粘贴内容里除结束标记之外的控制字符（ESC、0x03 等）不过滤；过滤策略与 docs/07 的粘贴确认一起定

- [ ] **Step 1: 写失败的测试**

`crates/term-core/tests/keys.rs`：

```rust
use term_core::keys::{Key, KeyEvent, Modifiers, encode_legacy, encode_paste};

fn key(k: Key) -> KeyEvent {
    KeyEvent {
        key: k,
        mods: Modifiers::default(),
    }
}

fn with(k: Key, shift: bool, alt: bool, ctrl: bool) -> KeyEvent {
    KeyEvent {
        key: k,
        mods: Modifiers { shift, alt, ctrl },
    }
}

#[test]
fn plain_chars_are_utf8() {
    assert_eq!(encode_legacy(&key(Key::Char('a')), false), b"a");
    assert_eq!(encode_legacy(&key(Key::Char('é')), false), "é".as_bytes());
}

#[test]
fn ctrl_and_alt_chars() {
    assert_eq!(
        encode_legacy(&with(Key::Char('c'), false, false, true), false),
        [3]
    );
    assert_eq!(
        encode_legacy(&with(Key::Char('x'), false, true, false), false),
        [0x1b, b'x']
    );
    assert_eq!(
        encode_legacy(&with(Key::Char('a'), false, true, true), false),
        [0x1b, 1]
    );
    assert_eq!(
        encode_legacy(&with(Key::Char(' '), false, false, true), false),
        [0]
    );
}

#[test]
fn editing_keys() {
    assert_eq!(encode_legacy(&key(Key::Enter), false), b"\r");
    assert_eq!(encode_legacy(&key(Key::Tab), false), b"\t");
    assert_eq!(
        encode_legacy(&with(Key::Tab, true, false, false), false),
        b"\x1b[Z"
    );
    assert_eq!(encode_legacy(&key(Key::Backspace), false), [0x7f]);
    assert_eq!(
        encode_legacy(&with(Key::Backspace, false, false, true), false),
        [0x08]
    );
    assert_eq!(encode_legacy(&key(Key::Escape), false), [0x1b]);
}

#[test]
fn alt_prefixes_every_key_without_a_csi_modifier_form() {
    let alt = |k: Key, shift: bool| encode_legacy(&with(k, shift, true, false), false);
    assert_eq!(alt(Key::Enter, false), b"\x1b\r");
    assert_eq!(alt(Key::Backspace, false), b"\x1b\x7f");
    assert_eq!(alt(Key::Tab, false), b"\x1b\t");
    assert_eq!(alt(Key::Tab, true), b"\x1b\x1b[Z");
    assert_eq!(alt(Key::Escape, false), b"\x1b\x1b");
}

#[test]
fn cursor_keys_respect_app_mode_and_modifiers() {
    assert_eq!(encode_legacy(&key(Key::Up), false), b"\x1b[A");
    assert_eq!(encode_legacy(&key(Key::Up), true), b"\x1bOA");
    assert_eq!(
        encode_legacy(&with(Key::Up, false, false, true), true),
        b"\x1b[1;5A"
    );
    assert_eq!(
        encode_legacy(&with(Key::Left, true, true, false), false),
        b"\x1b[1;4D"
    );
    assert_eq!(encode_legacy(&key(Key::Home), false), b"\x1b[H");
    assert_eq!(encode_legacy(&key(Key::End), true), b"\x1bOF");
}

#[test]
fn tilde_keys() {
    assert_eq!(encode_legacy(&key(Key::Delete), false), b"\x1b[3~");
    assert_eq!(
        encode_legacy(&with(Key::Delete, true, false, false), false),
        b"\x1b[3;2~"
    );
    assert_eq!(encode_legacy(&key(Key::PageUp), false), b"\x1b[5~");
    assert_eq!(encode_legacy(&key(Key::Insert), false), b"\x1b[2~");
}

#[test]
fn function_keys() {
    assert_eq!(encode_legacy(&key(Key::F(1)), false), b"\x1bOP");
    assert_eq!(
        encode_legacy(&with(Key::F(4), false, false, true), false),
        b"\x1b[1;5S"
    );
    assert_eq!(encode_legacy(&key(Key::F(5)), false), b"\x1b[15~");
    assert_eq!(encode_legacy(&key(Key::F(12)), false), b"\x1b[24~");
    assert!(encode_legacy(&key(Key::F(13)), false).is_empty());
}

#[test]
fn bracketed_paste_strips_end_marker() {
    assert_eq!(encode_paste("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~");
}

#[test]
fn bracketed_paste_strips_end_marker_until_none_remains() {
    // 剥一次会把两段残片拼成新的结束标记。
    assert_eq!(
        encode_paste("a\x1b[20\x1b[201~1~b", true),
        b"\x1b[200~ab\x1b[201~"
    );
    assert_eq!(
        encode_paste("\x1b[\x1b[2\x1b[201~01~201~", true),
        b"\x1b[200~\x1b[201~"
    );
}

#[test]
fn plain_paste_converts_newlines() {
    assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc");
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p term-core --test keys`
Expected: 编译失败，``error[E0432]: unresolved import `term_core::keys` ``。

- [ ] **Step 3: 实现 keys.rs**

`crates/term-core/src/lib.rs`：

```rust
//! Berth 终端内核：输入字节，输出网格状态与事件；不做 IO，不依赖任何 crate（docs/01）。

// grid 是 crate 内部模块，Task 4 接入 Screen 之前只有单元测试用到它；到时去掉这个 allow。
#[allow(dead_code)]
mod grid;
pub mod keys;
pub mod parser;
pub mod width;

pub use grid::{CellWidth, Color};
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

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

pub fn encode_legacy(ev: &KeyEvent, app_cursor: bool) -> Vec<u8> {
    let m = ev.mods;
    let modcode = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let has_mods = modcode > 1;
    let mut out = Vec::new();
    // 没有 CSI 修饰参数形式的键：Alt 统一编码成 ESC 前缀。
    let alt_prefix = matches!(
        ev.key,
        Key::Char(_) | Key::Enter | Key::Tab | Key::Backspace | Key::Escape
    );
    if alt_prefix && m.alt {
        out.push(0x1b);
    }
    match ev.key {
        Key::Char(c) => {
            if m.ctrl
                && let Some(b) = ctrl_byte(c)
            {
                out.push(b);
                return out;
            }
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
        Key::Enter => out.push(b'\r'),
        Key::Tab => {
            if m.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                out.push(b'\t');
            }
        }
        Key::Backspace => out.push(if m.ctrl { 0x08 } else { 0x7f }),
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

/// 粘贴编码：bracketed paste 模式下包裹，并把内容里的结束标记剥到一个不剩
/// （剥一次可能拼出新的结束标记，所以要循环，docs/02 第 6 节）；否则把换行统一成回车。
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let mut body = text.to_string();
        while body.contains(PASTE_END) {
            body = body.replace(PASTE_END, "");
        }
        let mut out = PASTE_START.as_bytes().to_vec();
        out.extend_from_slice(body.as_bytes());
        out.extend_from_slice(PASTE_END.as_bytes());
        out
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}
```

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p term-core --test keys`
Expected: 10 个测试全部 PASS。

- [ ] **Step 5: clippy 与提交**

Run: `cargo fmt --all --check && cargo clippy -p term-core --all-targets -- -D warnings`
Expected: 退出码 0，输出里没有 `warning` 与 `error`。

```bash
git add crates/term-core
git commit -m "feat(term-core): legacy 键盘编码与粘贴编码"
```

---

### Task 4: term-core 屏幕语义与 TermEngine

**Files:**
- Create: `crates/term-core/src/engine.rs`、`crates/term-core/src/screen.rs`、`crates/term-core/src/terminal.rs`
- Modify: `crates/term-core/src/lib.rs`
- Test: `crates/term-core/tests/terminal.rs`、`crates/term-core/tests/robustness.rs`

**Interfaces:**
- Consumes: Task 1 的 `grid`（crate 内部）、`width`；Task 2 的 `Parser`、`Perform`、`Params`；Task 3 的 `KeyEvent`、`encode_legacy`、`encode_paste`
- Produces（计划 3 的渲染器与计划 4 的集成依赖这些名字）：
  - `term_core::TermEngine` trait：
    - `feed(&mut self, bytes: &[u8], out: &mut Vec<TermEvent>)`：一次调用至多追加一个 `Bell` 和一个 `Title`（取最后一次设置的标题）
    - `take_replies(&mut self) -> Vec<u8>`：未取走的应答最多缓冲 4096 字节，放不下的应答整条丢弃
    - `resize(&mut self, cols: u16, rows: u16)`：夹到 `1..=MAX_COLS` × `1..=MAX_ROWS`
    - `size(&self) -> (u16, u16)`：当前生效的 (cols, rows)
    - `snapshot(&self) -> RenderGrid`
    - `snapshot_row(&self, y: u16, out: &mut Vec<RenderCell>)`：先清空 `out` 再写入第 y 行；y 越界时 `out` 为空。`take_delta` 的消费者用它按脏行取内容，不必每帧取整屏快照
    - `take_delta(&mut self) -> Option<ScreenDelta>`
    - `encode_key(&self, ev: &KeyEvent) -> Vec<u8>`、`encode_paste(&self, text: &str) -> Vec<u8>`
  - `term_core::TermEvent { Title(String), Bell }`：标题里的控制字符（C0、DEL、C1）已剥掉
  - `term_core::RenderGrid { cols: u16, rows: u16, cells: Vec<RenderCell>, cursor: Option<(u16, u16)> }`，方法 `cell(x, y) -> &RenderCell`
  - `term_core::RenderCell`：`Copy`，字段不公开，访问器 `text() -> &str`、`fg() -> Color`、`bg() -> Color`、`bold() -> bool`、`inverse() -> bool`、`width() -> CellWidth`。`text()` 是这个 cell 的字素簇；空白 cell 是 `" "`，宽字符尾部占位是 `""`
  - `term_core::ScreenDelta { dirty_rows: Vec<u16>, cursor: Option<(u16, u16)> }`
  - `term_core::Terminal`：`Terminal::new(cols, rows)`（同样夹到上限）、`row_text(y) -> String`（y 越界返回空串）、`cursor() -> (u16, u16)`
  - `term_core::{MAX_COLS, MAX_ROWS}`：`1024`、`512`（P0a 设计值）
  - `term_core::{Color, CellWidth}`（Task 1）
  - 字素簇规则（P0a 的简化规则，**不是**完整的 UAX #29）：零宽码点（组合符号、VS15 / VS16、ZWJ 等，见 `width::is_zero_width`）并入光标左侧那个 cell 的字素簇，光标不动；这与 wcwidth 兼容的宽度一致（docs/01 第 6 节的默认行为）。ZWJ 之后的码点仍按自己的宽度另占 cell：一个 ZWJ 序列里每个可见 emoji 各占自己的格，ZWJ 留在左边那个 cell 的文本里。行首（没有左侧 cell）的零宽码点丢弃。字素簇上限 31 字节，放不下的码点丢弃
  - 已处理的序列：C0 的 BEL / BS / HT / LF / VT / FF / CR；CUU / CUD / CUF / CUB / CHA / VPA / CUP / HVP；ED / EL / ECH；ICH / DCH；IL / DL / SU / SD；DECSTBM；SGR 0、1、22、7、27、30–37、39、40–47、49、90–97、100–107，以及 38 / 48 的 `;` 与 `:` 两种写法；DSR 5 / 6；DA1（`ESC [ ? 62 ; 22 c`）、DA2（`ESC [ > 0 ; 0 ; 0 c`）；DECSET / DECRST 1、25、2004；DECSC / DECRC（含待折行状态）、RI、IND、NEL、RIS；OSC 0 / 2
  - SGR 里不支持的内容整组忽略，不会被重新解释成别的属性：`4:x`、`58:…` 这样的冒号组整组忽略；分号写法的 `58;5;n`、`58;2;r;g;b` 吃掉自己的参数后忽略；`38` / `48` 后面的类型不认识时只吃掉类型那一个参数
- 与设计文档的差异（docs/01 第 1 节，由 spike-report 决定 S1 冻结的形态）：
  - `resize(cols, rows)`：docs/01 是 `resize(size: GridSize, policy: ResizePolicy)`；P0a 不重排，只保留左上角内容并让光标行留在屏内
  - `snapshot()` 返回 `RenderGrid`（可见区域全量）：docs/01 是 `snapshot(region: Region) -> ScreenSnapshot`
  - `take_delta()` 没有 `now` 参数（DEC 2026 在 S4）；调用即清除脏标记，所以只支持**单个消费者**（多客户端的增量在 S1 用代数实现）
  - `ScreenDelta` 只有脏行号与光标（完整的 `DeltaOp`、滚动操作、`RunLayout` 在 S1）；内容用 `snapshot_row` 取
  - `size` 与 `snapshot_row` 是 docs/01 里没有的方法
  - 没有 `encode_mouse`、`mode`、`scrollback_stats`、`checkpoint`
  - `RenderCell` 只带前景、背景、粗体、反色；没有下划线、斜体、超链接等
- 未实现 / 留到 S4（收到时静默忽略）：
  - 备用屏（47 / 1047 / 1049）、滚动历史、重排
  - CNL / CPL、REP、`CSI s` / `CSI u`、制表位设置与清除（HTS / TBC；制表位固定每 8 列）
  - DEC 线条字符集（`ESC ( 0`）与 SO / SI、DECRQM、XTVERSION、DECRQSS、OSC 10 / 11 / 12 查询、DECSTR
  - DECAWM 关闭、原点模式（DECOM）、插入模式（IRM）
  - 下划线及其样式与颜色（SGR 4、`4:x`、58 / 59 只解析不保存）、斜体、暗淡、闪烁、删除线
  - OSC 0 / 2 之外的 OSC（7、8、52、133、7501、7577 等）
  - ZWJ 序列合并成一格属于 Mode 2027，留到 S4；VS16 加宽、区域指示符配对同样留到 S4（见 Task 1）
  - 夜间 cargo-fuzz（docs/11 第 1 节）；本任务只有一个固定种子的健壮性测试

- [ ] **Step 1: 写失败的测试**

`crates/term-core/tests/terminal.rs`：

```rust
use term_core::keys::{Key, KeyEvent, Modifiers};
use term_core::{CellWidth, Color, MAX_COLS, MAX_ROWS, TermEngine, TermEvent, Terminal};

fn feed(t: &mut Terminal, s: &str) -> Vec<TermEvent> {
    let mut ev = Vec::new();
    t.feed(s.as_bytes(), &mut ev);
    ev
}

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    feed(&mut t, s);
    t
}

fn rows(t: &Terminal) -> Vec<String> {
    (0..t.size().1).map(|y| t.row_text(y)).collect()
}

/// 一行里每个 cell 的宽度：n = 窄，H = 宽字符头，T = 宽字符尾。
fn widths(t: &Terminal, y: u16) -> String {
    let mut row = Vec::new();
    t.snapshot_row(y, &mut row);
    row.iter()
        .map(|c| match c.width() {
            CellWidth::Narrow => 'n',
            CellWidth::WideHead => 'H',
            CellWidth::WideTail => 'T',
        })
        .collect()
}

const FIVE_LINES: &str = "1\r\n2\r\n3\r\n4\r\n5";

#[test]
fn prints_and_wraps() {
    let t = term(4, 3, "abcde");
    assert_eq!(t.row_text(0), "abcd");
    assert_eq!(t.row_text(1), "e");
    assert_eq!(t.cursor(), (1, 1));
}

#[test]
fn wrap_pending_does_not_add_blank_line() {
    let mut t = term(4, 3, "abcd");
    assert_eq!(t.cursor(), (3, 0));
    feed(&mut t, "\r\nx");
    assert_eq!(t.row_text(1), "x");
    assert_eq!(t.row_text(2), "");
}

#[test]
fn linefeed_at_bottom_scrolls() {
    let t = term(5, 2, "a\r\nb\r\nc");
    assert_eq!(rows(&t), ["b", "c"]);
}

#[test]
fn cursor_position_and_erase_line() {
    let t = term(10, 2, "hello\x1b[1;3H\x1b[K");
    assert_eq!(t.row_text(0), "he");
    assert_eq!(t.cursor(), (2, 0));
}

#[test]
fn erase_display_clears_everything() {
    let t = term(5, 2, "ab\r\ncd\x1b[2J");
    assert_eq!(rows(&t), ["", ""]);
}

#[test]
fn insert_and_delete_chars() {
    let mut t = term(6, 1, "abcd\x1b[1;2H\x1b[P");
    assert_eq!(t.row_text(0), "acd");
    feed(&mut t, "\x1b[2@");
    assert_eq!(t.row_text(0), "a  cd");
}

#[test]
fn insert_and_delete_lines() {
    let mut t = term(3, 5, FIVE_LINES);
    feed(&mut t, "\x1b[2;2H\x1b[L");
    assert_eq!(rows(&t), ["1", "", "2", "3", "4"]);
    assert_eq!(t.cursor(), (0, 1));
    feed(&mut t, "\x1b[2M");
    assert_eq!(rows(&t), ["1", "3", "4", "", ""]);
}

#[test]
fn insert_and_delete_lines_respect_scroll_region() {
    let mut t = term(3, 5, FIVE_LINES);
    feed(&mut t, "\x1b[2;4r\x1b[2;1H\x1b[L");
    assert_eq!(rows(&t), ["1", "", "2", "3", "5"]);
    feed(&mut t, "\x1b[9M");
    assert_eq!(rows(&t), ["1", "", "", "", "5"]);
    feed(&mut t, "\x1b[5;1H\x1b[L\x1b[M");
    assert_eq!(rows(&t), ["1", "", "", "", "5"]);
}

#[test]
fn scroll_up_and_down() {
    let mut t = term(3, 5, FIVE_LINES);
    feed(&mut t, "\x1b[S");
    assert_eq!(rows(&t), ["2", "3", "4", "5", ""]);
    assert_eq!(t.cursor(), (1, 4));
    feed(&mut t, "\x1b[2T");
    assert_eq!(rows(&t), ["", "", "2", "3", "4"]);
    feed(&mut t, "\x1b[2;4r\x1b[S");
    assert_eq!(rows(&t), ["", "2", "3", "", "4"]);
}

#[test]
fn scroll_region_limits_linefeed_and_reverse_index() {
    let mut t = term(3, 5, FIVE_LINES);
    feed(&mut t, "\x1b[2;4r\x1b[4;1H\n");
    assert_eq!(rows(&t), ["1", "3", "4", "", "5"]);
    feed(&mut t, "\x1b[2;1H\x1bM");
    assert_eq!(rows(&t), ["1", "", "3", "4", "5"]);
}

#[test]
fn sgr_colors_and_attributes() {
    let t = term(
        10,
        1,
        "\x1b[31;1mX\x1b[0m\x1b[38;5;200mY\x1b[48;2;1;2;3mZ\x1b[7mW",
    );
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).fg(), Color::Indexed(1));
    assert!(g.cell(0, 0).bold());
    assert_eq!(g.cell(1, 0).fg(), Color::Indexed(200));
    assert!(!g.cell(1, 0).bold());
    assert_eq!(g.cell(2, 0).bg(), Color::Rgb(1, 2, 3));
    assert!(g.cell(3, 0).inverse());
}

#[test]
fn bright_colors() {
    let t = term(4, 1, "\x1b[91;104mA");
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).fg(), Color::Indexed(9));
    assert_eq!(g.cell(0, 0).bg(), Color::Indexed(12));
}

#[test]
fn sgr_colon_forms() {
    let t = term(
        10,
        1,
        "\x1b[38:2::10:20:30mA\x1b[38:5:200mB\x1b[48:2:1:2:3mC",
    );
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).fg(), Color::Rgb(10, 20, 30));
    assert!(!g.cell(0, 0).inverse());
    assert_eq!(g.cell(1, 0).fg(), Color::Indexed(200));
    assert_eq!(g.cell(2, 0).bg(), Color::Rgb(1, 2, 3));
}

#[test]
fn sgr_unsupported_groups_are_never_reinterpreted() {
    for seq in [
        "\x1b[4:0m",
        "\x1b[4:1m",
        "\x1b[4:7m",
        "\x1b[58:2::255:0:7m",
        "\x1b[58:5:7m",
        "\x1b[58;5;7m",
        "\x1b[58;2;255;0;7m",
        "\x1b[59m",
        "\x1b[38;7m",
        "\x1b[38;5m",
        "\x1b[38;2;1;2m",
        "\x1b[38:9:1m",
    ] {
        let t = term(4, 1, &format!("\x1b[32m{seq}X"));
        let g = t.snapshot();
        let c = g.cell(0, 0);
        assert_eq!(c.fg(), Color::Indexed(2), "{seq:?}");
        assert_eq!(c.bg(), Color::Default, "{seq:?}");
        assert!(!c.bold() && !c.inverse(), "{seq:?}");
    }
    let t = term(4, 1, "\x1b[58;5;1;7;38;2;1;2;3;1mX");
    let g = t.snapshot();
    assert!(g.cell(0, 0).inverse() && g.cell(0, 0).bold());
    assert_eq!(g.cell(0, 0).fg(), Color::Rgb(1, 2, 3));
}

#[test]
fn device_status_report() {
    let mut t = term(10, 5, "\x1b[2;3H\x1b[6n\x1b[5n");
    assert_eq!(t.take_replies(), b"\x1b[2;3R\x1b[0n");
    assert!(t.take_replies().is_empty());
}

#[test]
fn device_attributes() {
    let mut t = term(10, 5, "\x1b[c\x1b[>c\x1b[1c\x1b[>1c");
    assert_eq!(t.take_replies(), b"\x1b[?62;22c\x1b[>0;0;0c");
}

#[test]
fn replies_are_bounded() {
    let mut t = Terminal::new(10, 5);
    feed(&mut t, &"\x1b[6n".repeat(10_000));
    let replies = t.take_replies();
    assert_eq!(replies.len(), 4092);
    assert!(replies.ends_with(b"\x1b[1;1R"));
    feed(&mut t, "\x1b[5n");
    assert_eq!(t.take_replies(), b"\x1b[0n");
}

#[test]
fn wide_char_at_line_end_wraps() {
    let t = term(3, 2, "ab中");
    assert_eq!(rows(&t), ["ab", "中"]);
    assert_eq!(widths(&t, 1), "HTn");
    assert_eq!(t.snapshot().cell(1, 1).text(), "");
}

#[test]
fn overwriting_half_of_a_wide_char_leaves_no_orphan() {
    let t = term(4, 1, "中\x1b[1;2Ha");
    assert_eq!(widths(&t, 0), "nnnn");
    assert_eq!(t.row_text(0), " a");
    let t = term(4, 1, "中\x1b[1;1Ha");
    assert_eq!(widths(&t, 0), "nnnn");
    assert_eq!(t.row_text(0), "a");
    let t = term(6, 1, "中中\x1b[1;2H\x1b[K");
    assert_eq!(widths(&t, 0), "nnnnnn");
    let t = term(4, 1, "ab中\x1b[1;1H\x1b[@");
    assert_eq!(widths(&t, 0), "nnnn");
    assert_eq!(t.row_text(0), " ab");
    let t = term(6, 1, "中b\x1b[1;1H\x1b[P");
    assert_eq!(widths(&t, 0), "nnnnnn");
    assert_eq!(t.row_text(0), " b");
}

#[test]
fn resize_drops_a_wide_char_cut_at_the_right_edge() {
    let mut t = term(3, 1, "a中");
    t.resize(2, 1);
    assert_eq!(widths(&t, 0), "nn");
    assert_eq!(t.row_text(0), "a");
}

#[test]
fn zero_width_code_points_join_the_previous_cell() {
    let t = term(6, 2, "e\u{301}x\u{FE0F}");
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).text(), "e\u{301}");
    assert_eq!(g.cell(1, 0).text(), "x\u{FE0F}");
    assert_eq!(g.cell(1, 0).width(), CellWidth::Narrow);
    assert_eq!(g.cell(2, 0).text(), " ");
    assert_eq!(t.cursor(), (2, 0));

    // 行首没有前一个 cell：丢弃。
    let t = term(6, 2, "\u{301}a");
    assert_eq!(t.snapshot().cell(0, 0).text(), "a");

    // 待折行时并入最后一列的 cell，不触发折行。
    let t = term(2, 2, "ab\u{301}");
    assert_eq!(t.snapshot().cell(1, 0).text(), "b\u{301}");
    assert_eq!(t.cursor(), (1, 0));
    assert_eq!(t.row_text(1), "");
}

#[test]
fn zwj_sequence_keeps_one_cell_per_emoji() {
    // wcwidth 兼容：ZWJ 留在左边 cell 的文本里，后面的 emoji 仍按自己的宽度另占两格。
    let t = term(10, 1, "👨\u{200D}👩\u{200D}👧x");
    let g = t.snapshot();
    assert_eq!(widths(&t, 0), "HTHTHTnnnn");
    assert_eq!(g.cell(0, 0).text(), "👨\u{200D}");
    assert_eq!(g.cell(2, 0).text(), "👩\u{200D}");
    assert_eq!(g.cell(4, 0).text(), "👧");
    assert_eq!(g.cell(6, 0).text(), "x");
    assert_eq!(t.cursor(), (7, 0));
}

#[test]
fn cluster_length_is_capped() {
    let t = term(4, 1, &format!("a{}b", "\u{301}".repeat(40)));
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).text(), format!("a{}", "\u{301}".repeat(15)));
    assert_eq!(g.cell(1, 0).text(), "b");
}

#[test]
fn title_and_bell_events() {
    let mut t = Terminal::new(10, 2);
    let ev = feed(&mut t, "\x1b]2;hello\x07\x07");
    assert_eq!(ev, vec![TermEvent::Title("hello".into()), TermEvent::Bell]);
}

#[test]
fn title_control_characters_are_stripped() {
    let mut t = Terminal::new(10, 2);
    let ev = feed(&mut t, "\x1b]0;a\nb\x01\x7fc\u{9b}d\x07");
    assert_eq!(ev, vec![TermEvent::Title("abcd".into())]);
}

#[test]
fn bells_and_titles_are_coalesced_per_feed() {
    let mut t = Terminal::new(10, 2);
    let ev = feed(&mut t, &"\x07".repeat(1000));
    assert_eq!(ev, vec![TermEvent::Bell]);
    let ev = feed(&mut t, "\x1b]2;a\x07\x07\x1b]2;b\x07\x07");
    assert_eq!(ev, vec![TermEvent::Bell, TermEvent::Title("b".into())]);
}

#[test]
fn shrinking_keeps_cursor_row_visible() {
    let mut t = term(5, 3, "1\r\n2\r\n3");
    t.resize(5, 2);
    assert_eq!(rows(&t), ["2", "3"]);
    assert_eq!(t.cursor(), (1, 1));
}

#[test]
fn size_is_clamped() {
    let mut t = Terminal::new(0, 0);
    assert_eq!(t.size(), (1, 1));
    feed(
        &mut t,
        "中a\t\x1b[5;5H\x1b[2J\x1b[@\x1b[P\x1b[L\x1b[M\x1bM\n",
    );
    assert_eq!(t.cursor(), (0, 0));
    t.resize(u16::MAX, u16::MAX);
    assert_eq!(t.size(), (MAX_COLS, MAX_ROWS));
    feed(&mut t, "\x1b[1;65535H\t");
    assert_eq!(t.cursor(), (MAX_COLS - 1, 0));
    t.resize(80, 0);
    assert_eq!(t.size(), (80, 1));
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
fn snapshot_row_matches_snapshot() {
    let t = term(4, 3, "ab\r\n中\x1b[31mc");
    let g = t.snapshot();
    let mut row = Vec::new();
    for y in 0..3 {
        t.snapshot_row(y, &mut row);
        assert_eq!(row, g.cells[y as usize * 4..(y as usize + 1) * 4]);
    }
    t.snapshot_row(3, &mut row);
    assert!(row.is_empty());
}

#[test]
fn modes_affect_encoding() {
    let mut t = Terminal::new(5, 2);
    let up = KeyEvent {
        key: Key::Up,
        mods: Modifiers::default(),
    };
    assert_eq!(t.encode_key(&up), b"\x1b[A");
    feed(&mut t, "\x1b[?1h\x1b[?2004h");
    assert_eq!(t.encode_key(&up), b"\x1bOA");
    assert_eq!(t.encode_paste("x"), b"\x1b[200~x\x1b[201~");
    feed(&mut t, "\x1b[?2004l");
    assert_eq!(t.encode_paste("x"), b"x");
}

#[test]
fn hidden_cursor_is_none_in_snapshot() {
    let t = term(5, 2, "\x1b[?25l");
    assert_eq!(t.snapshot().cursor, None);
}

#[test]
fn save_restore_cursor_and_reverse_index() {
    let mut t = term(5, 3, "\x1b[2;2H\x1b7\x1b[3;4H\x1b8");
    assert_eq!(t.cursor(), (1, 1));
    feed(&mut t, "\x1b[1;1Htop\x1bM");
    assert_eq!(rows(&t), ["", "top", ""]);
}

#[test]
fn reverse_index_clears_wrap_pending() {
    let t = term(4, 3, "abcd\x1bMX");
    assert_eq!(rows(&t), ["   X", "abcd", ""]);
}

#[test]
fn save_restore_cursor_keeps_wrap_pending() {
    let t = term(4, 3, "abcd\x1b7\x1b[2;1He\x1b8X");
    assert_eq!(rows(&t), ["abcd", "X", ""]);
    assert_eq!(t.cursor(), (1, 1));
}
```

`crates/term-core/tests/robustness.rs`：

```rust
//! 确定性健壮性测试：固定种子的 xorshift 生成随机字节、转义片段与 resize，
//! 断言不 panic、没有落单的宽字符半边、变化的行都被报告为脏行。
//! 夜间的 cargo-fuzz 在 S4（docs/11 第 1 节）。

use term_core::{CellWidth, RenderGrid, TermEngine, Terminal};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

const FRAGMENTS: &[&[u8]] = &[
    b"\x1b[",
    b"\x1b[?",
    b"\x1b]2;",
    b"\x1bP",
    b"\x1b\\",
    b"\x07",
    b"\x18",
    b"\x1b[2J",
    b"\x1b[1J",
    b"\x1b[H",
    b"\x1b[K",
    b"\x1b[1K",
    b"\x1b[X",
    b"\x1b[@",
    b"\x1b[P",
    b"\x1b[L",
    b"\x1b[M",
    b"\x1b[S",
    b"\x1b[T",
    b"\x1b[2;4r",
    b"\x1b[r",
    b"\x1bM",
    b"\x1bD",
    b"\x1bE",
    b"\x1b7",
    b"\x1b8",
    b"\x1bc",
    b"\x1b[38:2::1:2:3m",
    b"\x1b[48;5;4m",
    b"\x1b[7m",
    b"\x1b[m",
    b"\x1b[?25l",
    b"\x1b[?25h",
    b"\x1b[6n",
    "中".as_bytes(),
    "文字".as_bytes(),
    "😀".as_bytes(),
    "e\u{301}".as_bytes(),
    "\u{200D}".as_bytes(),
    "\u{FE0F}".as_bytes(),
    b"\r\n",
    b"\r",
    b"\n",
    b"\t",
    b"\x08",
    b"abc",
    b" ",
    b";",
    b":",
    b"0",
    b"1",
    b"7",
    b"65535",
    b"A",
    b"B",
    b"C",
    b"D",
    b"G",
    b"H",
    b"d",
    b"m",
];

const COLS: &[u16] = &[0, 1, 2, 3, 5, 8, 20, 80, 2000];
const ROWS: &[u16] = &[0, 1, 2, 3, 5, 10, 24];

fn row(g: &RenderGrid, y: u16) -> &[term_core::RenderCell] {
    let cols = g.cols as usize;
    &g.cells[y as usize * cols..(y as usize + 1) * cols]
}

/// 检查不变量，并把 `prev` 更新为当前快照。
fn check(t: &mut Terminal, prev: &mut RenderGrid, step: usize) {
    let g = t.snapshot();
    assert_eq!((g.cols, g.rows), t.size(), "step {step}");
    assert_eq!(g.cells.len(), g.cols as usize * g.rows as usize);
    let (cx, cy) = t.cursor();
    assert!(
        cx < g.cols && cy < g.rows,
        "step {step}: cursor ({cx},{cy})"
    );

    for y in 0..g.rows {
        let cells = row(&g, y);
        for (x, cell) in cells.iter().enumerate() {
            let ok = match cell.width() {
                CellWidth::Narrow => true,
                CellWidth::WideHead => {
                    cells.get(x + 1).map(|c| c.width()) == Some(CellWidth::WideTail)
                }
                CellWidth::WideTail => x > 0 && cells[x - 1].width() == CellWidth::WideHead,
            };
            assert!(ok, "step {step}: orphan wide half at ({x},{y})");
        }
    }

    let dirty = t.take_delta().map(|d| d.dirty_rows).unwrap_or_default();
    assert!(dirty.iter().all(|&y| y < g.rows), "step {step}");
    if (g.cols, g.rows) == (prev.cols, prev.rows) {
        for y in 0..g.rows {
            if row(&g, y) != row(prev, y) {
                assert!(
                    dirty.contains(&y),
                    "step {step}: row {y} changed, not dirty"
                );
            }
        }
        if g.cursor != prev.cursor {
            assert!(!dirty.is_empty(), "step {step}: cursor moved, no delta");
        }
    } else {
        assert_eq!(dirty.len(), g.rows as usize, "step {step}: resize");
    }
    *prev = g;
}

#[test]
fn random_input_keeps_invariants() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut t = Terminal::new(20, 5);
    let mut events = Vec::new();
    let mut chunk = Vec::new();
    let mut row_buf = Vec::new();
    let _ = t.take_delta();
    let mut prev = t.snapshot();
    let mut fed = 0;
    let mut step = 0;
    while fed < 300_000 {
        step += 1;
        if rng.below(40) == 0 {
            t.resize(rng.pick(COLS), rng.pick(ROWS));
        } else {
            chunk.clear();
            for _ in 0..1 + rng.below(24) {
                if rng.below(4) == 0 {
                    chunk.push(rng.next() as u8);
                } else {
                    chunk.extend_from_slice(rng.pick(FRAGMENTS));
                }
            }
            // 随机切成两次 feed，覆盖序列跨块的情况。
            let cut = rng.below(chunk.len() as u64 + 1) as usize;
            events.clear();
            t.feed(&chunk[..cut], &mut events);
            t.feed(&chunk[cut..], &mut events);
            assert!(events.len() <= 4, "step {step}: {} events", events.len());
            fed += chunk.len();
        }
        assert!(t.take_replies().len() <= 4096, "step {step}");
        check(&mut t, &mut prev, step);
        let y = rng.below(prev.rows as u64) as u16;
        t.snapshot_row(y, &mut row_buf);
        assert_eq!(row_buf, row(&prev, y), "step {step}");
    }
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p term-core --test terminal`
Expected: 编译失败，``error[E0432]: unresolved imports `term_core::MAX_COLS`, `term_core::MAX_ROWS`, `term_core::TermEngine`, `term_core::TermEvent`, `term_core::Terminal` ``。

- [ ] **Step 3: 实现 engine.rs**

`crates/term-core/src/engine.rs`：

```rust
//! TermEngine：把持有终端状态的一方（S1 起是 daemon，P0a 是客户端进程）与具体内核隔开。
//! P0a 子集，完整形态见 docs/01 第 1 节。

use crate::grid::{Cell, CellText, CellWidth, Color};
use crate::keys::KeyEvent;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermEvent {
    /// OSC 0 / 2 设置的标题，控制字符已剥掉。
    Title(String),
    Bell,
}

/// 渲染器消费的单元格（计划 3）。字段不公开，S4 换成 8 字节 cell 与 style 表时访问器不变。
/// 颜色未解析：`Default` 与调色板索引由渲染器按主题解析，`inverse` 由渲染器交换前景背景。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderCell {
    text: CellText,
    fg: Color,
    bg: Color,
    bold: bool,
    inverse: bool,
    width: CellWidth,
}

impl RenderCell {
    pub(crate) fn from_cell(cell: &Cell) -> RenderCell {
        RenderCell {
            text: cell.text,
            fg: cell.pen.fg,
            bg: cell.pen.bg,
            bold: cell.pen.attrs.bold,
            inverse: cell.pen.attrs.inverse,
            width: cell.width,
        }
    }

    /// 这个 cell 的字素簇：基础字符加上并入它的零宽码点。
    /// 空白 cell 是 `" "`，宽字符尾部占位（`CellWidth::WideTail`）是 `""`。
    pub fn text(&self) -> &str {
        self.text.as_str()
    }

    pub fn fg(&self) -> Color {
        self.fg
    }

    pub fn bg(&self) -> Color {
        self.bg
    }

    pub fn bold(&self) -> bool {
        self.bold
    }

    pub fn inverse(&self) -> bool {
        self.inverse
    }

    pub fn width(&self) -> CellWidth {
        self.width
    }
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
    /// 一次调用至多追加一个 `Bell` 和一个 `Title`（取最后一次设置的标题）。
    fn feed(&mut self, bytes: &[u8], out: &mut Vec<TermEvent>);
    /// 需要写回 PTY 的应答（DA、DSR……），按产生顺序。
    /// 未取走的应答最多缓冲 4096 字节，放不下的应答整条丢弃。
    fn take_replies(&mut self) -> Vec<u8>;
    /// 尺寸被夹到 `1..=MAX_COLS` × `1..=MAX_ROWS`；实际生效的值用 `size` 读取。
    fn resize(&mut self, cols: u16, rows: u16);
    /// 当前的 (cols, rows)。
    fn size(&self) -> (u16, u16);
    /// P0a：可见区域全量。
    fn snapshot(&self) -> RenderGrid;
    /// 把第 y 行写进 `out`（先清空）；y 越界时 `out` 为空。
    /// 配合 `take_delta` 的脏行号使用，不必每帧取整屏快照。
    fn snapshot_row(&self, y: u16, out: &mut Vec<RenderCell>);
    /// 自上次调用以来的脏行；没有变化时返回 None。调用即清除脏标记，所以只支持单个消费者。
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
use crate::grid::{Color, Grid, Pen};
use crate::parser::{Params, Perform};
use crate::width::{is_wide, is_zero_width};

/// 未被取走的应答最多缓冲这么多字节；放不下的应答整条丢弃。
const MAX_REPLY_BYTES: usize = 4096;

#[derive(Clone, Copy)]
struct SavedCursor {
    x: u16,
    y: u16,
    pen: Pen,
    wrap_pending: bool,
}

pub(crate) struct Screen {
    pub grid: Grid,
    pub x: u16,
    pub y: u16,
    pub cursor_visible: bool,
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub replies: Vec<u8>,
    pub events: Vec<TermEvent>,
    pub dirty: Vec<bool>,
    wrap_pending: bool,
    pen: Pen,
    saved: SavedCursor,
    scroll_top: u16,
    scroll_bottom: u16,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Screen {
        Screen {
            grid: Grid::new(cols, rows),
            x: 0,
            y: 0,
            cursor_visible: true,
            app_cursor: false,
            bracketed_paste: false,
            replies: Vec::new(),
            events: Vec::new(),
            dirty: vec![true; rows as usize],
            wrap_pending: false,
            pen: Pen::DEFAULT,
            saved: SavedCursor {
                x: 0,
                y: 0,
                pen: Pen::DEFAULT,
                wrap_pending: false,
            },
            scroll_top: 0,
            scroll_bottom: rows - 1,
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

    fn mark_rows(&mut self, top: u16, bottom: u16) {
        for y in top..=bottom {
            self.mark(y);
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

    /// 把 [top, scroll_bottom] 上滚 n 行（LF、SU、DL 共用）。
    fn scroll_up(&mut self, top: u16, n: u16) {
        let bottom = self.scroll_bottom;
        self.grid.scroll_up(top, bottom, n, self.pen);
        self.mark_rows(top, bottom);
    }

    /// 把 [top, scroll_bottom] 下滚 n 行（RI、SD、IL 共用）。
    fn scroll_down(&mut self, top: u16, n: u16) {
        let bottom = self.scroll_bottom;
        self.grid.scroll_down(top, bottom, n, self.pen);
        self.mark_rows(top, bottom);
    }

    fn linefeed(&mut self) {
        self.wrap_pending = false;
        if self.y == self.scroll_bottom {
            self.scroll_up(self.scroll_top, 1);
        } else if self.y < self.rows() - 1 {
            self.move_to(self.x, self.y + 1);
        }
    }

    fn reverse_index(&mut self) {
        self.wrap_pending = false;
        if self.y == self.scroll_top {
            self.scroll_down(self.scroll_top, 1);
        } else if self.y > 0 {
            self.move_to(self.x, self.y - 1);
        }
    }

    fn in_scroll_region(&self) -> bool {
        (self.scroll_top..=self.scroll_bottom).contains(&self.y)
    }

    /// IL：在光标行插入 n 个空行；光标回到行首（DEC STD 070，xterm 同）。
    fn insert_lines(&mut self, n: u16) {
        if self.in_scroll_region() {
            self.scroll_down(self.y, n);
            self.move_to(0, self.y);
        }
    }

    /// DL：删除光标行起的 n 行；光标回到行首。
    fn delete_lines(&mut self, n: u16) {
        if self.in_scroll_region() {
            self.scroll_up(self.y, n);
            self.move_to(0, self.y);
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if self.y >= rows {
            let n = self.y - rows + 1;
            let bottom = self.rows() - 1;
            self.grid.scroll_up(0, bottom, n, Pen::DEFAULT);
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
        *self = Screen {
            replies,
            events,
            ..Screen::new(cols, rows)
        };
    }

    fn reply(&mut self, bytes: &[u8]) {
        if self.replies.len() + bytes.len() <= MAX_REPLY_BYTES {
            self.replies.extend_from_slice(bytes);
        }
    }

    /// 待取走的事件里至多一个 Bell、一个 Title（后到的标题替换先到的）。
    fn push_event(&mut self, ev: TermEvent) {
        match ev {
            TermEvent::Bell if self.events.contains(&TermEvent::Bell) => return,
            TermEvent::Bell => {}
            TermEvent::Title(_) => self.events.retain(|e| !matches!(e, TermEvent::Title(_))),
        }
        self.events.push(ev);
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

    /// 光标左侧最近写入的 cell：零宽码点并入它的字素簇。行首且没有待折行时没有这样的 cell。
    fn prev_cell(&self) -> Option<(u16, u16)> {
        if self.wrap_pending {
            Some((self.x, self.y))
        } else if self.x > 0 {
            Some((self.x - 1, self.y))
        } else {
            None
        }
    }

    /// 把码点并入前一个 cell 的字素簇；没有前一个 cell 或超过长度上限时丢弃。
    fn attach(&mut self, c: char) {
        if let Some((x, y)) = self.prev_cell()
            && self.grid.append(x, y, c)
        {
            self.mark(y);
        }
    }

    fn sgr(&mut self, params: &Params) {
        if params.is_empty() {
            self.pen = Pen::DEFAULT;
            return;
        }
        let mut groups = params.groups();
        while let Some(group) = groups.next() {
            let p = group[0];
            if group.len() > 1 {
                // 冒号写法：整组一起解释；不支持的组（4:x、58:…）整组忽略。
                if let (38 | 48, Some(color)) = (p, colon_color(&group[1..])) {
                    self.set_color(p, color);
                }
                continue;
            }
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
                // 分号写法：38 / 48 / 58 吃掉后面属于自己的参数；58（下划线颜色）解析后忽略。
                38 | 48 | 58 => {
                    if let Some(color) = semicolon_color(&mut groups) {
                        self.set_color(p, color);
                    }
                }
                _ => {}
            }
        }
    }

    fn set_color(&mut self, selector: u16, color: Color) {
        match selector {
            38 => self.pen.fg = color,
            48 => self.pen.bg = color,
            _ => {}
        }
    }
}

fn channel(v: u16) -> u8 {
    v.min(255) as u8
}

/// `38:5:n`、`38:2:r:g:b`、`38:2:<色彩空间>:r:g:b` 里主参数之后的部分。
fn colon_color(sub: &[u16]) -> Option<Color> {
    match *sub {
        [5, n, ..] => Some(Color::Indexed(channel(n))),
        [2, r, g, b] | [2, _, r, g, b, ..] => Some(Color::Rgb(channel(r), channel(g), channel(b))),
        _ => None,
    }
}

/// `38;5;n` 与 `38;2;r;g;b`：从后续的组里取参数。类型不认识时只吃掉类型那一组，
/// 参数不全时吃到序列结束；取走的参数不会再被当成别的 SGR。
fn semicolon_color<'a>(groups: &mut impl Iterator<Item = &'a [u16]>) -> Option<Color> {
    let mut single = || match groups.next() {
        Some(&[v]) => Some(v),
        _ => None,
    };
    match single()? {
        5 => Some(Color::Indexed(channel(single()?))),
        2 => {
            let (r, g, b) = (single()?, single()?, single()?);
            Some(Color::Rgb(channel(r), channel(g), channel(b)))
        }
        _ => None,
    }
}

impl Perform for Screen {
    fn print(&mut self, c: char) {
        // P0a 的字素簇规则（不是完整的 UAX #29）：零宽码点并入前一个 cell，光标不动。
        // ZWJ 之后的码点仍按自己的宽度另占 cell（wcwidth 兼容，docs/01 第 6 节）。
        if is_zero_width(c) {
            self.attach(c);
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
            self.mark(y);
            self.x = 0;
            self.linefeed();
        }
        let (x, y) = (self.x, self.y);
        self.grid.put(x, y, c, self.pen, wide);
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
            0x07 => self.push_event(TermEvent::Bell),
            0x08 => {
                if self.x > 0 {
                    self.move_to(self.x - 1, self.y);
                } else {
                    self.wrap_pending = false;
                }
            }
            0x09 => {
                let next = (self.x / 8 + 1).saturating_mul(8);
                self.move_to(next, self.y);
            }
            0x0A..=0x0C => self.linefeed(),
            0x0D => self.move_to(0, self.y),
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
    ) {
        if !intermediates.is_empty() {
            return;
        }
        let arg = |i: usize, default: u16| params.main(i).filter(|&v| v != 0).unwrap_or(default);
        let raw = |i: usize| params.main(i).unwrap_or(0);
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
                self.grid.erase(y, x, x.saturating_add(arg(0, 1)), self.pen);
                self.mark(y);
            }
            (None, b'@') => {
                self.grid.insert_blanks(x, y, arg(0, 1), self.pen);
                self.mark(y);
            }
            (None, b'P') => {
                self.grid.delete_chars(x, y, arg(0, 1), self.pen);
                self.mark(y);
            }
            (None, b'L') => self.insert_lines(arg(0, 1)),
            (None, b'M') => self.delete_lines(arg(0, 1)),
            (None, b'S') => self.scroll_up(self.scroll_top, arg(0, 1)),
            (None, b'T') => self.scroll_down(self.scroll_top, arg(0, 1)),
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
                5 => self.reply(b"\x1b[0n"),
                6 => self.reply(format!("\x1b[{};{}R", y + 1, x + 1).as_bytes()),
                _ => {}
            },
            (None, b'c') if raw(0) == 0 => self.reply(b"\x1b[?62;22c"),
            (Some(b'>'), b'c') if raw(0) == 0 => self.reply(b"\x1b[>0;0;0c"),
            (Some(b'?'), b'h') | (Some(b'?'), b'l') => {
                let on = action == b'h';
                for group in params.groups() {
                    match group[0] {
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
            b'7' => {
                self.saved = SavedCursor {
                    x: self.x,
                    y: self.y,
                    pen: self.pen,
                    wrap_pending: self.wrap_pending,
                };
            }
            b'8' => {
                let saved = self.saved;
                self.pen = saved.pen;
                self.move_to(saved.x, saved.y);
                // 待折行状态只在光标仍落在最后一列时才有意义（resize 之后可能不在了）。
                self.wrap_pending = saved.wrap_pending && self.x == self.cols() - 1;
            }
            b'M' => self.reverse_index(),
            b'D' => self.linefeed(),
            b'E' => {
                self.move_to(0, self.y);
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
            // 标题来自不可信输出：控制字符（C0、DEL、C1）一律剥掉。
            let title = rest.chars().filter(|c| !c.is_control()).collect();
            self.push_event(TermEvent::Title(title));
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

/// 列数上限（P0a 设计值）。
pub const MAX_COLS: u16 = 1024;
/// 行数上限（P0a 设计值）。
pub const MAX_ROWS: u16 = 512;

fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(1, MAX_COLS), rows.clamp(1, MAX_ROWS))
}

pub struct Terminal {
    parser: Parser,
    screen: Screen,
}

impl Terminal {
    /// 尺寸被夹到 `1..=MAX_COLS` × `1..=MAX_ROWS`。
    pub fn new(cols: u16, rows: u16) -> Terminal {
        let (cols, rows) = clamp_size(cols, rows);
        Terminal {
            parser: Parser::new(),
            screen: Screen::new(cols, rows),
        }
    }

    /// 第 y 行的可见文本（裁掉行尾空白）；y 越界时返回空串。
    pub fn row_text(&self, y: u16) -> String {
        if y < self.screen.grid.rows() {
            self.screen.grid.row_text(y)
        } else {
            String::new()
        }
    }

    pub fn cursor(&self) -> (u16, u16) {
        (self.screen.x, self.screen.y)
    }

    fn visible_cursor(&self) -> Option<(u16, u16)> {
        self.screen
            .cursor_visible
            .then_some((self.screen.x, self.screen.y))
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
        let (cols, rows) = clamp_size(cols, rows);
        self.screen.resize(cols, rows);
    }

    fn size(&self) -> (u16, u16) {
        (self.screen.grid.cols(), self.screen.grid.rows())
    }

    fn snapshot(&self) -> RenderGrid {
        let g = &self.screen.grid;
        let mut cells = Vec::with_capacity(g.cols() as usize * g.rows() as usize);
        for y in 0..g.rows() {
            cells.extend(g.row(y).iter().map(RenderCell::from_cell));
        }
        RenderGrid {
            cols: g.cols(),
            rows: g.rows(),
            cells,
            cursor: self.visible_cursor(),
        }
    }

    fn snapshot_row(&self, y: u16, out: &mut Vec<RenderCell>) {
        out.clear();
        let g = &self.screen.grid;
        if y < g.rows() {
            out.extend(g.row(y).iter().map(RenderCell::from_cell));
        }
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
        Some(ScreenDelta {
            dirty_rows,
            cursor: self.visible_cursor(),
        })
    }

    fn encode_key(&self, ev: &KeyEvent) -> Vec<u8> {
        encode_legacy(ev, self.screen.app_cursor)
    }

    fn encode_paste(&self, text: &str) -> Vec<u8> {
        encode_paste(text, self.screen.bracketed_paste)
    }
}
```

`lib.rs` 去掉 `grid` 上的 `#[allow(dead_code)]`：`Screen` 接入之后 `grid` 里不应再有没人用的代码。

`crates/term-core/src/lib.rs`：

```rust
//! Berth 终端内核：输入字节，输出网格状态与事件；不做 IO，不依赖任何 crate（docs/01）。

pub mod engine;
mod grid;
pub mod keys;
pub mod parser;
mod screen;
pub mod terminal;
pub mod width;

pub use engine::{RenderCell, RenderGrid, ScreenDelta, TermEngine, TermEvent};
pub use grid::{CellWidth, Color};
pub use terminal::{MAX_COLS, MAX_ROWS, Terminal};
```

- [ ] **Step 6: 运行测试，确认通过**

Run: `cargo test -p term-core`
Expected: `tests/terminal.rs` 35 个、`tests/robustness.rs` 1 个，连同之前的单元测试 12 个、`tests/keys.rs` 10 个、`tests/parser.rs` 21 个、`tests/width.rs` 6 个，全部 PASS。

- [ ] **Step 7: clippy 与提交**

Run: `cargo fmt --all --check && cargo clippy -p term-core --all-targets -- -D warnings`
Expected: 退出码 0，输出里没有 `warning` 与 `error`。

```bash
git add crates/term-core
git commit -m "feat(term-core): 屏幕语义子集与 TermEngine"
```

---

### Task 5: berth-pty 协议 v0、启动规格编码与命令行引用

**Files:**
- Create: `crates/berth-pty/Cargo.toml`、`crates/berth-pty/src/lib.rs`、`crates/berth-pty/src/protocol.rs`、`crates/berth-pty/src/spawn.rs`、`crates/berth-pty/src/cmdline.rs`
- Modify: `Cargo.toml`（新增 `[workspace.dependencies]` 一节）
- Test: `crates/berth-pty/tests/protocol.rs`、`crates/berth-pty/tests/spawn.rs`

**Interfaces:**
- Consumes: 无
- Produces:
  - `berth_pty::protocol`：
    - 常量 `PROTOCOL_VERSION: u16 = 0`、`MIN_PROTOCOL_VERSION: u16 = 0`、`MAX_FRAME: u32 = 1 << 20`（`len` 字段的上限，读写两侧同一个值）、`MAX_CHUNK: usize = 64 * 1024`（单个 Input / Output 帧携带的最大字节数）、`RESUME_OLDEST: u64 = 0`、`RESUME_LIVE: u64 = u64::MAX`
    - `error_code::{FRAME_TOO_LARGE = 1, MALFORMED = 2, HANDSHAKE = 3, INPUT_OVERFLOW = 4}`（`u16`）
    - `Frame` 变体：`Input(Vec<u8>)`、`Resize { cols: u16, rows: u16 }`、`Kill { grace_ms: u32 }`、`Bye`、`ClientHello { min_version: u16, max_version: u16, resume_from: u64 }`、`Hello { version: u16, root_pid: u32, cols: u16, rows: u16, output_start: u64, output_end: u64, exited: Option<i32> }`、`Output { offset: u64, bytes: Vec<u8> }`、`Exited { code: i32 }`、`Refused { min_version: u16, max_version: u16 }`、`Error { code: u16, message: String }`、`Detached`、`Unknown(u8)`
    - `Frame::encode(&self) -> Vec<u8>`、`Frame::kind(&self) -> u8`
    - `ProtocolError::{Io(io::Error), TooLarge(u32), Malformed(u8), Version { min: u16, max: u16 }, Remote { code: u16, message: String }, Unexpected(u8)}`
    - `negotiate(min_version: u16, max_version: u16) -> Option<u16>`、`write_frame(w: &mut impl Write, f: &Frame) -> io::Result<()>`、`read_frame(r: &mut impl Read) -> Result<Frame, ProtocolError>`
  - 线上格式（整数一律小端）：`len: u32（kind + payload 的字节数）| kind: u8 | payload`

    | kind | 帧 | 方向 | payload |
    |---|---|---|---|
    | 0x01 | Input | 客户端 → 持有进程 | 原始字节（≤ `MAX_CHUNK`） |
    | 0x02 | Resize | 客户端 → 持有进程 | `cols: u16`、`rows: u16` |
    | 0x03 | Kill | 客户端 → 持有进程 | `grace_ms: u32` |
    | 0x04 | Bye | 客户端 → 持有进程 | 空 |
    | 0x05 | ClientHello | 客户端 → 持有进程 | `min_version: u16`、`max_version: u16`、`resume_from: u64` |
    | 0x81 | Hello | 持有进程 → 客户端 | `version: u16`、`root_pid: u32`、`cols: u16`、`rows: u16`、`output_start: u64`、`output_end: u64`、`has_exit: u8（0 或 1）`、`exit_code: i32`（共 31 字节） |
    | 0x82 | Output | 持有进程 → 客户端 | `offset: u64`、原始字节（≤ `MAX_CHUNK`） |
    | 0x83 | Exited | 持有进程 → 客户端 | `code: i32` |
    | 0x84 | Refused | 持有进程 → 客户端 | `min_version: u16`、`max_version: u16` |
    | 0x85 | Error | 持有进程 → 客户端 | `code: u16`、UTF-8 消息 |
    | 0x86 | Detached | 持有进程 → 客户端 | 空 |

  - 协议演进规则（写在 `protocol.rs` 的模块文档里）：帧类型只增不改；kind < 0x80 由客户端发出，kind ≥ 0x80 由持有进程发出；双方跳过不认识的 kind（解码为 `Frame::Unknown`，不是错误）；握手由客户端先发 `ClientHello`，持有进程回 `Hello`（选定的版本）或 `Refused`（随后关闭连接），客户端把 `Refused` 映射为 `ProtocolError::Version`
  - 重放语义：`Output.offset` 是该帧第一个字节自根进程启动起的绝对偏移。连接时持有进程从 `clamp(resume_from, output_start, output_end)` 开始发送：`RESUME_OLDEST`（0）= 缓冲里最早的字节，`RESUME_LIVE`（`u64::MAX`）= 只要新输出。相邻两帧偏移不连续即为缺口
  - `berth_pty::spawn::{SpawnSpec, SPEC_FORMAT_VERSION, encode_spec, decode_spec}`：`SpawnSpec { argv: Vec<OsString>, cwd: PathBuf, env: Vec<(OsString, OsString)>, cols: u16, rows: u16 }`；`SpawnSpec::current_env() -> Vec<(OsString, OsString)>`；`encode_spec(spec: &SpawnSpec) -> Vec<u8>`；`decode_spec(bytes: &[u8]) -> Result<SpawnSpec, String>`
  - **`SpawnSpec::env` 是根进程的完整环境**：PTY 后端先清空环境再设置这些变量，不混入持有进程自己的环境（Unix 后端只在其中没有 `TERM` 时补 `TERM=xterm-256color`）。想要「继承调用方的环境」的调用方填 `SpawnSpec::current_env()`
  - 规格经持有进程的标准输入传递，不走命令行参数（命令行对本机其他用户可见、长度有限、对非 UTF-8 有损）。编码（`SPEC_FORMAT_VERSION = 1`，整数小端）：`format: u16 | cols: u16 | rows: u16 | cwd: str | argc: u32 | argc × str | envc: u32 | envc × (key: str, value: str)`，`str = len: u32 | 字节`（Unix：`OsStr` 的原始字节；Windows：UTF-16LE 码元），对任意 `OsString` 无损。持有进程的命令行只剩 `berth-pty --socket S`（Task 8）
  - `berth_pty::cmdline::build_command_line(argv: &[OsString]) -> Vec<u16>`：UTF-16 码元，不带结尾的 NUL；Windows 上无损（Unix 上只为测试而编译，有损转换）
- 与设计文档的差异：
  - docs/03 第 4 节的 `SpawnSpec` 用 `size: GridSize`，这里用 `cols/rows`；没有 `pane_tag`（S1）
  - docs/03 没有规定 `env` 是增量还是全量，这里定为全量
- 未实现 / 留到 S1（都以新增帧类型的方式加入，不改已有帧，旧的一方按规则跳过）：
  - Resize 的像素尺寸（`ws_xpixel` / `ws_ypixel`）
  - Exited 的信号细节（v0 在 Unix 上把「被信号杀死」折叠成 128 + 信号号）
  - ping / pong 保活
  - Hello 里的 pane 身份（`pane_tag` / `BERTH_PANE_ID`）
  - 通用的信号帧（ADR-0009 列了「信号」，v0 只有 `Kill`）

- [ ] **Step 1: 写 Cargo.toml 与 lib.rs**

根 `Cargo.toml` 末尾追加：

```toml

[workspace.dependencies]
thiserror = "2.0.21"
```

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
use berth_pty::protocol::{
    Frame, MAX_FRAME, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, ProtocolError, RESUME_LIVE,
    negotiate, read_frame, write_frame,
};
use std::io::Cursor;

fn roundtrip(f: Frame) {
    let mut buf = Vec::new();
    write_frame(&mut buf, &f).unwrap();
    let got = read_frame(&mut Cursor::new(buf)).unwrap();
    assert_eq!(got, f);
}

fn all_frames() -> Vec<Frame> {
    vec![
        Frame::Input(b"ls\r".to_vec()),
        Frame::Input(Vec::new()),
        Frame::Resize {
            cols: 120,
            rows: 40,
        },
        Frame::Kill { grace_ms: 2000 },
        Frame::Bye,
        Frame::ClientHello {
            min_version: 0,
            max_version: 3,
            resume_from: RESUME_LIVE,
        },
        Frame::Hello {
            version: 0,
            root_pid: 4242,
            cols: 80,
            rows: 24,
            output_start: 10,
            output_end: 99,
            exited: None,
        },
        Frame::Hello {
            version: 0,
            root_pid: 1,
            cols: 1,
            rows: 1,
            output_start: 0,
            output_end: 0,
            exited: Some(-1),
        },
        Frame::Output {
            offset: 1 << 40,
            bytes: vec![0x1b, b'[', b'm'],
        },
        Frame::Output {
            offset: 0,
            bytes: Vec::new(),
        },
        Frame::Exited { code: -1 },
        Frame::Refused {
            min_version: 1,
            max_version: 2,
        },
        Frame::Error {
            code: 4,
            message: "输入队列已满".into(),
        },
        Frame::Detached,
    ]
}

#[test]
fn all_frames_roundtrip() {
    for f in all_frames() {
        roundtrip(f);
    }
}

#[test]
fn kind_byte_tells_the_direction() {
    for f in all_frames() {
        let from_client = matches!(
            f,
            Frame::Input(_)
                | Frame::Resize { .. }
                | Frame::Kill { .. }
                | Frame::Bye
                | Frame::ClientHello { .. }
        );
        assert_eq!(f.kind() < 0x80, from_client, "{f:?}");
    }
}

#[test]
fn wire_layout_is_little_endian_and_stable() {
    assert_eq!(
        Frame::Resize { cols: 1, rows: 2 }.encode(),
        vec![5, 0, 0, 0, 0x02, 1, 0, 2, 0]
    );
    assert_eq!(
        Frame::ClientHello {
            min_version: 0,
            max_version: 1,
            resume_from: 0x0102
        }
        .encode(),
        vec![13, 0, 0, 0, 0x05, 0, 0, 1, 0, 2, 1, 0, 0, 0, 0, 0, 0]
    );
    let hello = Frame::Hello {
        version: 0,
        root_pid: 7,
        cols: 80,
        rows: 24,
        output_start: 1,
        output_end: 2,
        exited: Some(3),
    };
    let mut expected = vec![32, 0, 0, 0, 0x81, 0, 0, 7, 0, 0, 0, 80, 0, 24, 0];
    expected.extend_from_slice(&[
        1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 1, 3, 0, 0, 0,
    ]);
    assert_eq!(hello.encode(), expected);
    assert_eq!(
        Frame::Output {
            offset: 5,
            bytes: b"hi".to_vec()
        }
        .encode(),
        vec![11, 0, 0, 0, 0x82, 5, 0, 0, 0, 0, 0, 0, 0, b'h', b'i']
    );
    assert_eq!(
        Frame::Error {
            code: 4,
            message: "x".into()
        }
        .encode(),
        vec![4, 0, 0, 0, 0x85, 4, 0, b'x']
    );
    assert_eq!(Frame::Detached.encode(), vec![1, 0, 0, 0, 0x86]);
}

#[test]
fn frame_size_limit_is_the_same_for_reading_and_writing() {
    // 正好 MAX_FRAME（kind 1 字节 + payload）：能写也能读。
    let biggest = Frame::Input(vec![b'x'; MAX_FRAME as usize - 1]);
    let mut buf = Vec::new();
    write_frame(&mut buf, &biggest).unwrap();
    assert_eq!(read_frame(&mut Cursor::new(buf)).unwrap(), biggest);

    // 多一个字节：写不出去，并且一个字节都没写。
    let mut buf = Vec::new();
    let err = write_frame(&mut buf, &Frame::Input(vec![b'x'; MAX_FRAME as usize])).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert!(buf.is_empty());

    // 对端硬发过来也读不进来。
    let mut buf = (MAX_FRAME + 1).to_le_bytes().to_vec();
    buf.push(0x01);
    assert!(
        matches!(read_frame(&mut Cursor::new(buf)), Err(ProtocolError::TooLarge(n)) if n == MAX_FRAME + 1)
    );
}

#[test]
fn unknown_kinds_are_skipped_and_the_stream_stays_in_sync() {
    let mut buf = vec![4, 0, 0, 0, 0x7f, 1, 2, 3];
    buf.extend_from_slice(&[3, 0, 0, 0, 0xf0, 9, 9]);
    write_frame(&mut buf, &Frame::Bye).unwrap();
    let mut r = Cursor::new(buf);
    assert_eq!(read_frame(&mut r).unwrap(), Frame::Unknown(0x7f));
    assert_eq!(read_frame(&mut r).unwrap(), Frame::Unknown(0xf0));
    assert_eq!(read_frame(&mut r).unwrap(), Frame::Bye);
}

#[test]
fn malformed_payload_is_rejected() {
    // Resize 少一个字节。
    let buf = vec![4, 0, 0, 0, 0x02, 9, 0, 9];
    assert!(matches!(
        read_frame(&mut Cursor::new(buf)),
        Err(ProtocolError::Malformed(0x02))
    ));
    // Bye 多一个字节。
    let buf = vec![2, 0, 0, 0, 0x04, 0];
    assert!(matches!(
        read_frame(&mut Cursor::new(buf)),
        Err(ProtocolError::Malformed(0x04))
    ));
    // Hello 的 exited 标志只能是 0 或 1。
    let mut hello = Frame::Hello {
        version: 0,
        root_pid: 1,
        cols: 1,
        rows: 1,
        output_start: 0,
        output_end: 0,
        exited: None,
    }
    .encode();
    hello[5 + 26] = 2;
    assert!(matches!(
        read_frame(&mut Cursor::new(hello)),
        Err(ProtocolError::Malformed(0x81))
    ));
    // 长度为 0 的帧连 kind 都没有。
    let buf = vec![0, 0, 0, 0];
    assert!(matches!(
        read_frame(&mut Cursor::new(buf)),
        Err(ProtocolError::Malformed(0))
    ));
}

#[test]
fn truncated_stream_is_io_error() {
    let buf = vec![9, 0, 0, 0, 0x82, 1];
    assert!(matches!(
        read_frame(&mut Cursor::new(buf)),
        Err(ProtocolError::Io(_))
    ));
}

#[test]
fn negotiate_picks_the_highest_common_version() {
    assert_eq!(
        negotiate(PROTOCOL_VERSION, PROTOCOL_VERSION),
        Some(PROTOCOL_VERSION)
    );
    assert_eq!(
        negotiate(MIN_PROTOCOL_VERSION, u16::MAX),
        Some(PROTOCOL_VERSION)
    );
    assert_eq!(negotiate(PROTOCOL_VERSION + 1, PROTOCOL_VERSION + 5), None);
    assert_eq!(negotiate(3, 2), None);
}
```

`crates/berth-pty/tests/spawn.rs`：

```rust
use berth_pty::cmdline::build_command_line;
use berth_pty::spawn::{SPEC_FORMAT_VERSION, SpawnSpec, decode_spec, encode_spec};
use std::ffi::OsString;
use std::path::PathBuf;

fn os(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}

fn spec() -> SpawnSpec {
    SpawnSpec {
        argv: os(&["/bin/zsh", "-l", "--", "x", "", "--socket"]),
        cwd: PathBuf::from("/tmp/work dir"),
        env: vec![
            (OsString::from("A"), OsString::from("1=2=3")),
            (OsString::from("EMPTY"), OsString::new()),
            (OsString::from("MULTI"), OsString::from("line1\nline2")),
            (OsString::from("路径"), OsString::from("值")),
        ],
        cols: 100,
        rows: 30,
    }
}

#[test]
fn spec_roundtrips_through_the_binary_encoding() {
    let spec = spec();
    assert_eq!(decode_spec(&encode_spec(&spec)).unwrap(), spec);
}

#[cfg(unix)]
#[test]
fn spec_roundtrip_is_lossless_for_non_utf8() {
    use std::os::unix::ffi::OsStringExt;
    let raw = |b: &[u8]| OsString::from_vec(b.to_vec());
    let spec = SpawnSpec {
        argv: vec![raw(b"/bin/echo"), raw(b"caf\xe9"), raw(b"\xff\xfe")],
        cwd: PathBuf::from(raw(b"/tmp/d\xe9j\xe0")),
        env: vec![(raw(b"K\xe9Y"), raw(b"v\xe0l=\xff"))],
        cols: 1,
        rows: 1,
    };
    assert_eq!(decode_spec(&encode_spec(&spec)).unwrap(), spec);
}

#[test]
fn spec_encoding_starts_with_the_format_version_and_size() {
    let bytes = encode_spec(&spec());
    assert_eq!(&bytes[..6], &[SPEC_FORMAT_VERSION as u8, 0, 100, 0, 30, 0]);
}

#[test]
fn damaged_spec_is_rejected() {
    let good = encode_spec(&spec());

    let err = decode_spec(&good[..good.len() - 1]).unwrap_err();
    assert!(err.contains("truncated"), "{err}");

    let mut trailing = good.clone();
    trailing.push(0);
    let err = decode_spec(&trailing).unwrap_err();
    assert!(err.contains("trailing"), "{err}");

    let mut other_format = good.clone();
    other_format[0] = 0xee;
    let err = decode_spec(&other_format).unwrap_err();
    assert!(err.contains("format"), "{err}");

    assert!(decode_spec(&[]).is_err());
}

#[test]
fn spec_without_a_command_is_rejected() {
    let mut s = spec();
    s.argv.clear();
    let err = decode_spec(&encode_spec(&s)).unwrap_err();
    assert!(err.contains("command"), "{err}");
}

#[test]
fn current_env_is_the_process_environment() {
    let env = SpawnSpec::current_env();
    assert_eq!(env, std::env::vars_os().collect::<Vec<_>>());
    assert!(!env.is_empty());
}

fn line(argv: &[&str]) -> String {
    String::from_utf16(&build_command_line(&os(argv))).unwrap()
}

#[test]
fn windows_command_line_quoting() {
    assert_eq!(
        line(&["cmd.exe", "/c", "echo hi"]),
        r#"cmd.exe /c "echo hi""#
    );
    assert_eq!(line(&["a", ""]), r#"a """#);
    assert_eq!(line(&[r#"say "x""#]), r#""say \"x\"""#);
    assert_eq!(line(&[r"C:\dir with space\"]), r#""C:\dir with space\\""#);
    assert_eq!(
        line(&["tab\there", r"plain\path"]),
        "\"tab\there\" plain\\path"
    );
    assert_eq!(
        build_command_line(&os(&["a"])).last(),
        Some(&(b'a' as u16)),
        "no trailing NUL"
    );
}
```

- [ ] **Step 3: 运行测试，确认失败**

Run: `cargo test -p berth-pty`
Expected: 编译失败，找不到 `cmdline`、`protocol`、`spawn` 模块文件。

- [ ] **Step 4: 实现 protocol.rs**

`crates/berth-pty/src/protocol.rs`：

```rust
//! 持有进程协议 v0：客户端（P0a 为 berth-app，S1 起为 berthd）与 berth-pty 之间。
//!
//! 帧格式：`len: u32 小端（kind + payload 的字节数，不含自身）| kind: u8 | payload`，整数一律小端。
//!
//! 演进规则（ADR-0009：持有进程比 daemon 活得久，协议只能向后兼容地演进）：
//! - 帧类型只增不改：已发布的 kind 不改含义、不改 payload 布局；新能力用新的 kind。
//! - kind < 0x80 由客户端发给持有进程，kind >= 0x80 由持有进程发给客户端。
//! - 双方都跳过不认识的 kind（解码为 [`Frame::Unknown`]，不是错误）。
//! - 握手由客户端先发 [`Frame::ClientHello`] 给出自己支持的版本区间，持有进程回 [`Frame::Hello`]
//!   （选定的版本）或 [`Frame::Refused`]（没有共同版本，随后关闭连接）。

use std::io::{self, Read, Write};

/// 本实现支持的最高协议版本。
pub const PROTOCOL_VERSION: u16 = 0;
/// 本实现支持的最低协议版本。
pub const MIN_PROTOCOL_VERSION: u16 = 0;
/// `len` 字段的上限（kind + payload 的字节数）。读写两侧用同一个值：超过它的帧既写不出去也读不进来。
pub const MAX_FRAME: u32 = 1 << 20;
/// 单个 Input / Output 帧携带的最大字节数；更长的数据由发送方分成多帧。
pub const MAX_CHUNK: usize = 64 * 1024;
/// `ClientHello::resume_from`：从缓冲里最早的字节开始重放。
pub const RESUME_OLDEST: u64 = 0;
/// `ClientHello::resume_from`：不重放，只要连接之后的新输出。
pub const RESUME_LIVE: u64 = u64::MAX;

/// [`Frame::Error`] 的错误码。
pub mod error_code {
    /// 收到的帧超过 `MAX_FRAME`。
    pub const FRAME_TOO_LARGE: u16 = 1;
    /// 帧的 payload 与它的 kind 不符。
    pub const MALFORMED: u16 = 2;
    /// 连接的第一帧不是 ClientHello。
    pub const HANDSHAKE: u16 = 3;
    /// 等待写入 PTY 的输入超过了持有进程的队列上限。
    pub const INPUT_OVERFLOW: u16 = 4;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    /// 客户端 → 持有进程：写入 PTY 的字节（已由 term-core 编码）。单帧不超过 `MAX_CHUNK`。
    Input(Vec<u8>),
    Resize {
        cols: u16,
        rows: u16,
    },
    Kill {
        grace_ms: u32,
    },
    /// 客户端主动断开：持有进程收到后关闭这条连接，进程继续运行。
    Bye,
    /// 客户端 → 持有进程：连接上的第一帧。`resume_from` 是希望收到的第一个输出字节的绝对偏移，
    /// 持有进程会把它夹到自己缓冲的范围内（`RESUME_OLDEST` = 最早的字节，`RESUME_LIVE` = 只要新输出）。
    ClientHello {
        min_version: u16,
        max_version: u16,
        resume_from: u64,
    },
    /// 持有进程 → 客户端：对 ClientHello 的应答。`output_start..output_end` 是此刻缓冲里的字节范围
    /// （自根进程启动起的绝对偏移）；`exited` 为根进程的退出码（尚未退出为 `None`）。
    Hello {
        version: u16,
        root_pid: u32,
        cols: u16,
        rows: u16,
        output_start: u64,
        output_end: u64,
        exited: Option<i32>,
    },
    /// 持有进程 → 客户端：PTY 输出。`offset` 是 `bytes[0]` 自根进程启动起的绝对偏移；
    /// 相邻两帧的偏移不连续说明中间的字节已被环形缓冲覆盖。
    Output {
        offset: u64,
        bytes: Vec<u8>,
    },
    /// 持有进程 → 客户端：根进程已退出，且缓冲的输出都已发完。
    Exited {
        code: i32,
    },
    /// 持有进程 → 客户端：没有共同的协议版本；给出持有进程支持的区间后关闭连接。
    Refused {
        min_version: u16,
        max_version: u16,
    },
    /// 持有进程 → 客户端：出错（见 [`error_code`]），随后关闭连接。
    Error {
        code: u16,
        message: String,
    },
    /// 持有进程 → 客户端：这条连接已被更新的客户端取代，或因长时间不读取而被断开。
    Detached,
    /// 不认识的帧类型：按演进规则跳过。
    Unknown(u8),
}

mod kind {
    pub const INPUT: u8 = 0x01;
    pub const RESIZE: u8 = 0x02;
    pub const KILL: u8 = 0x03;
    pub const BYE: u8 = 0x04;
    pub const CLIENT_HELLO: u8 = 0x05;
    pub const HELLO: u8 = 0x81;
    pub const OUTPUT: u8 = 0x82;
    pub const EXITED: u8 = 0x83;
    pub const REFUSED: u8 = 0x84;
    pub const ERROR: u8 = 0x85;
    pub const DETACHED: u8 = 0x86;
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("frame too large: {0} bytes")]
    TooLarge(u32),
    #[error("malformed payload for frame kind 0x{0:02x}")]
    Malformed(u8),
    #[error("no common protocol version: holder supports {min}..={max}")]
    Version { min: u16, max: u16 },
    #[error("holder reported error {code}: {message}")]
    Remote { code: u16, message: String },
    #[error("unexpected frame kind 0x{0:02x} during handshake")]
    Unexpected(u8),
}

/// 按字段顺序读取 payload 的小游标。
struct Fields<'a> {
    kind: u8,
    rest: &'a [u8],
}

impl<'a> Fields<'a> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], ProtocolError> {
        let (head, rest) = self
            .rest
            .split_first_chunk::<N>()
            .ok_or(ProtocolError::Malformed(self.kind))?;
        self.rest = rest;
        Ok(*head)
    }

    fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.take::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, ProtocolError> {
        Ok(u16::from_le_bytes(self.take()?))
    }

    fn u32(&mut self) -> Result<u32, ProtocolError> {
        Ok(u32::from_le_bytes(self.take()?))
    }

    fn i32(&mut self) -> Result<i32, ProtocolError> {
        Ok(i32::from_le_bytes(self.take()?))
    }

    fn u64(&mut self) -> Result<u64, ProtocolError> {
        Ok(u64::from_le_bytes(self.take()?))
    }

    fn bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.rest).to_vec()
    }

    /// 定长帧必须正好读完。
    fn end(self, f: Frame) -> Result<Frame, ProtocolError> {
        if self.rest.is_empty() {
            Ok(f)
        } else {
            Err(ProtocolError::Malformed(self.kind))
        }
    }
}

impl Frame {
    /// 这一帧的类型字节。
    pub fn kind(&self) -> u8 {
        match self {
            Frame::Input(_) => kind::INPUT,
            Frame::Resize { .. } => kind::RESIZE,
            Frame::Kill { .. } => kind::KILL,
            Frame::Bye => kind::BYE,
            Frame::ClientHello { .. } => kind::CLIENT_HELLO,
            Frame::Hello { .. } => kind::HELLO,
            Frame::Output { .. } => kind::OUTPUT,
            Frame::Exited { .. } => kind::EXITED,
            Frame::Refused { .. } => kind::REFUSED,
            Frame::Error { .. } => kind::ERROR,
            Frame::Detached => kind::DETACHED,
            Frame::Unknown(k) => *k,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut p: Vec<u8> = Vec::new();
        match self {
            Frame::Input(b) => p.extend_from_slice(b),
            Frame::Resize { cols, rows } => {
                p.extend_from_slice(&cols.to_le_bytes());
                p.extend_from_slice(&rows.to_le_bytes());
            }
            Frame::Kill { grace_ms } => p.extend_from_slice(&grace_ms.to_le_bytes()),
            Frame::ClientHello {
                min_version,
                max_version,
                resume_from,
            } => {
                p.extend_from_slice(&min_version.to_le_bytes());
                p.extend_from_slice(&max_version.to_le_bytes());
                p.extend_from_slice(&resume_from.to_le_bytes());
            }
            Frame::Hello {
                version,
                root_pid,
                cols,
                rows,
                output_start,
                output_end,
                exited,
            } => {
                p.extend_from_slice(&version.to_le_bytes());
                p.extend_from_slice(&root_pid.to_le_bytes());
                p.extend_from_slice(&cols.to_le_bytes());
                p.extend_from_slice(&rows.to_le_bytes());
                p.extend_from_slice(&output_start.to_le_bytes());
                p.extend_from_slice(&output_end.to_le_bytes());
                p.push(u8::from(exited.is_some()));
                p.extend_from_slice(&exited.unwrap_or(0).to_le_bytes());
            }
            Frame::Output { offset, bytes } => {
                p.extend_from_slice(&offset.to_le_bytes());
                p.extend_from_slice(bytes);
            }
            Frame::Exited { code } => p.extend_from_slice(&code.to_le_bytes()),
            Frame::Refused {
                min_version,
                max_version,
            } => {
                p.extend_from_slice(&min_version.to_le_bytes());
                p.extend_from_slice(&max_version.to_le_bytes());
            }
            Frame::Error { code, message } => {
                p.extend_from_slice(&code.to_le_bytes());
                p.extend_from_slice(message.as_bytes());
            }
            Frame::Bye | Frame::Detached | Frame::Unknown(_) => {}
        }
        let len = u32::try_from(p.len() + 1).unwrap_or(u32::MAX);
        let mut out = Vec::with_capacity(5 + p.len());
        out.extend_from_slice(&len.to_le_bytes());
        out.push(self.kind());
        out.extend_from_slice(&p);
        out
    }

    fn decode(k: u8, payload: &[u8]) -> Result<Frame, ProtocolError> {
        let mut f = Fields {
            kind: k,
            rest: payload,
        };
        match k {
            kind::INPUT => Ok(Frame::Input(f.bytes())),
            kind::RESIZE => {
                let frame = Frame::Resize {
                    cols: f.u16()?,
                    rows: f.u16()?,
                };
                f.end(frame)
            }
            kind::KILL => {
                let frame = Frame::Kill { grace_ms: f.u32()? };
                f.end(frame)
            }
            kind::BYE => f.end(Frame::Bye),
            kind::CLIENT_HELLO => {
                let frame = Frame::ClientHello {
                    min_version: f.u16()?,
                    max_version: f.u16()?,
                    resume_from: f.u64()?,
                };
                f.end(frame)
            }
            kind::HELLO => {
                let (version, root_pid, cols, rows) = (f.u16()?, f.u32()?, f.u16()?, f.u16()?);
                let (output_start, output_end) = (f.u64()?, f.u64()?);
                let (has_exit, code) = (f.u8()?, f.i32()?);
                let exited = match has_exit {
                    0 => None,
                    1 => Some(code),
                    _ => return Err(ProtocolError::Malformed(k)),
                };
                f.end(Frame::Hello {
                    version,
                    root_pid,
                    cols,
                    rows,
                    output_start,
                    output_end,
                    exited,
                })
            }
            kind::OUTPUT => Ok(Frame::Output {
                offset: f.u64()?,
                bytes: f.bytes(),
            }),
            kind::EXITED => {
                let frame = Frame::Exited { code: f.i32()? };
                f.end(frame)
            }
            kind::REFUSED => {
                let frame = Frame::Refused {
                    min_version: f.u16()?,
                    max_version: f.u16()?,
                };
                f.end(frame)
            }
            kind::ERROR => {
                let code = f.u16()?;
                Ok(Frame::Error {
                    code,
                    message: String::from_utf8_lossy(&f.bytes()).into_owned(),
                })
            }
            kind::DETACHED => f.end(Frame::Detached),
            other => Ok(Frame::Unknown(other)),
        }
    }
}

/// 持有进程一侧的版本协商：从客户端给出的区间里选出双方都支持的最高版本。
pub fn negotiate(min_version: u16, max_version: u16) -> Option<u16> {
    (MIN_PROTOCOL_VERSION..=PROTOCOL_VERSION)
        .rev()
        .find(|v| (min_version..=max_version).contains(v))
}

/// 写一帧。超过 `MAX_FRAME` 的帧返回 `InvalidInput`，不会写出任何字节。
pub fn write_frame(w: &mut impl Write, f: &Frame) -> io::Result<()> {
    let bytes = f.encode();
    if bytes.len() - 4 > MAX_FRAME as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame exceeds MAX_FRAME",
        ));
    }
    w.write_all(&bytes)?;
    w.flush()
}

/// 读一帧。不认识的 kind 返回 `Frame::Unknown`（payload 已被读走，流保持同步）。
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
//! 启动规格 `SpawnSpec`，以及它经持有进程的标准输入传递时的二进制编码。
//!
//! 规格不走命令行参数：命令行对本机其他用户可见（`ps`），长度有限，在 Windows 上还要经过引用规则。
//! 编码（整数一律小端；`str` = `len: u32` 后跟 `len` 个字节——Unix 上是 `OsStr` 的原始字节，
//! Windows 上是 UTF-16LE 码元）：
//!
//! - `format: u16`（= `SPEC_FORMAT_VERSION`）、`cols: u16`、`rows: u16`、`cwd: str`
//! - `argc: u32`，后跟 `argc` 个 `str`
//! - `envc: u32`，后跟 `envc` 组 `key: str`、`value: str`

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// 规格编码的格式版本。
pub const SPEC_FORMAT_VERSION: u16 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnSpec {
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    /// 根进程的**完整**环境：PTY 后端先清空环境再设置这些变量，不会混入持有进程自己的环境。
    /// （Unix 后端只在这里没有 `TERM` 时补一个 `TERM=xterm-256color`。）
    pub env: Vec<(OsString, OsString)>,
    pub cols: u16,
    pub rows: u16,
}

impl SpawnSpec {
    /// 当前进程的环境，供想要「继承我的环境」的调用方填进 `env`。
    pub fn current_env() -> Vec<(OsString, OsString)> {
        std::env::vars_os().collect()
    }
}

#[cfg(unix)]
fn os_bytes(s: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}

#[cfg(unix)]
fn os_from_bytes(b: &[u8]) -> Result<OsString, String> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(b.to_vec()))
}

#[cfg(windows)]
fn os_bytes(s: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().flat_map(u16::to_le_bytes).collect()
}

#[cfg(windows)]
fn os_from_bytes(b: &[u8]) -> Result<OsString, String> {
    use std::os::windows::ffi::OsStringExt;
    let (pairs, rest) = b.as_chunks::<2>();
    if !rest.is_empty() {
        return Err("odd number of bytes in a UTF-16 string".into());
    }
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    Ok(OsString::from_wide(&units))
}

fn put_str(out: &mut Vec<u8>, s: &OsStr) {
    let b = os_bytes(s);
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(&b);
}

pub fn encode_spec(spec: &SpawnSpec) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&SPEC_FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&spec.cols.to_le_bytes());
    out.extend_from_slice(&spec.rows.to_le_bytes());
    put_str(&mut out, spec.cwd.as_os_str());
    out.extend_from_slice(&(spec.argv.len() as u32).to_le_bytes());
    for a in &spec.argv {
        put_str(&mut out, a);
    }
    out.extend_from_slice(&(spec.env.len() as u32).to_le_bytes());
    for (k, v) in &spec.env {
        put_str(&mut out, k);
        put_str(&mut out, v);
    }
    out
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.rest.len() < n {
            return Err("truncated spawn spec".into());
        }
        let (head, rest) = self.rest.split_at(n);
        self.rest = rest;
        Ok(head)
    }

    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn str(&mut self) -> Result<OsString, String> {
        let n = self.u32()? as usize;
        os_from_bytes(self.take(n)?)
    }
}

pub fn decode_spec(bytes: &[u8]) -> Result<SpawnSpec, String> {
    let mut r = Reader { rest: bytes };
    let format = r.u16()?;
    if format != SPEC_FORMAT_VERSION {
        return Err(format!(
            "unsupported spawn spec format {format} (expected {SPEC_FORMAT_VERSION})"
        ));
    }
    let (cols, rows) = (r.u16()?, r.u16()?);
    let cwd = PathBuf::from(r.str()?);
    let mut argv = Vec::new();
    for _ in 0..r.u32()? {
        argv.push(r.str()?);
    }
    let mut env = Vec::new();
    for _ in 0..r.u32()? {
        env.push((r.str()?, r.str()?));
    }
    if !r.rest.is_empty() {
        return Err(format!("{} trailing bytes after spawn spec", r.rest.len()));
    }
    if argv.is_empty() {
        return Err("spawn spec has no command".into());
    }
    Ok(SpawnSpec {
        argv,
        cwd,
        env,
        cols,
        rows,
    })
}
```

`crates/berth-pty/src/cmdline.rs`：

```rust
//! 按 MSVC 运行时的规则把 argv 拼成 Windows 命令行（CreateProcessW 用）。全平台编译，便于测试。
//! 返回 UTF-16 码元，不带结尾的 NUL；Windows 上对任意 `OsString` 无损。

use std::ffi::{OsStr, OsString};

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;

pub fn build_command_line(argv: &[OsString]) -> Vec<u16> {
    let mut out = Vec::new();
    for (i, a) in argv.iter().enumerate() {
        if i > 0 {
            out.push(SPACE);
        }
        quote_arg(&wide(a), &mut out);
    }
    out
}

#[cfg(windows)]
fn wide(s: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().collect()
}

/// Unix 上这个模块只为测试而编译，有损转换即可。
#[cfg(not(windows))]
fn wide(s: &OsStr) -> Vec<u16> {
    s.to_string_lossy().encode_utf16().collect()
}

fn quote_arg(arg: &[u16], out: &mut Vec<u16>) {
    if !arg.is_empty() && !arg.iter().any(|c| [SPACE, TAB, QUOTE].contains(c)) {
        out.extend_from_slice(arg);
        return;
    }
    out.push(QUOTE);
    let mut backslashes = 0usize;
    for &c in arg {
        match c {
            BACKSLASH => backslashes += 1,
            QUOTE => {
                out.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2 + 1));
                out.push(QUOTE);
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n(BACKSLASH, backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2));
    out.push(QUOTE);
}
```

- [ ] **Step 6: 运行测试，确认通过**

Run: `cargo test -p berth-pty`
Expected: `protocol.rs` 8 个、`spawn.rs` 7 个测试全部 PASS（Windows 上 `spawn.rs` 为 6 个：`spec_roundtrip_is_lossless_for_non_utf8` 只在 Unix 上编译）。

- [ ] **Step 7: clippy 与提交**

Run: `cargo fmt --all --check && cargo clippy -p berth-pty --all-targets -- -D warnings`
Expected: 无输出差异，无警告。

```bash
git add Cargo.toml Cargo.lock crates/berth-pty
git commit -m "feat(berth-pty): 持有进程协议 v0、启动规格编码与命令行引用"
```

---

### Task 6: berth-pty Unix PTY 后端

**Files:**
- Create: `crates/berth-pty/src/pty/mod.rs`、`crates/berth-pty/src/pty/unix.rs`、`crates/berth-pty/src/sys.rs`
- Modify: `Cargo.toml`、`crates/berth-pty/Cargo.toml`、`crates/berth-pty/src/lib.rs`
- Test: `crates/berth-pty/tests/pty_unix.rs`

**Interfaces:**
- Consumes: Task 5 的 `SpawnSpec`
- Produces（Task 7 的 Windows 实现必须提供同名同签名的方法）：
  - `berth_pty::pty::Pty`
  - `Pty::spawn(spec: &SpawnSpec) -> io::Result<Pty>`
  - `reader(&self) -> io::Result<Box<dyn Read + Send>>`、`writer(&self) -> io::Result<Box<dyn Write + Send>>`
  - `resize(&self, cols: u16, rows: u16) -> io::Result<()>`
  - `root_pid(&self) -> u32`
  - `wait(&self) -> io::Result<i32>`：阻塞到根进程退出，返回退出码（Unix 被信号杀死时为 128 + 信号号）。可以重复调用，也可以从多个线程同时调用
  - `kill_tree(&self, grace: Duration) -> io::Result<()>`：先温和结束，进程都退出后立即返回；宽限期过后强制结束剩下的
  - `Pty` 为 `Send + Sync`，可以放进 `Arc` 跨线程共享
  - crate 内部（Task 8 的 `spawn_holder` 复用）：`crate::sys::{inherited_fds() -> Vec<RawFd>, mark_cloexec_in_child(fds: &[RawFd]), reset_signals_in_child()}`，仅 Unix
- Unix 后端的行为：
  - 环境：`env_clear()` 之后只设置 `spec.env`；其中没有 `TERM` 时补 `TERM=xterm-256color`。持有进程自己的环境不会漏进根进程
  - 子进程在 exec 之前：所有信号恢复默认处置、信号掩码清空（被忽略的信号和掩码都会穿过 exec；不清的话，被 `nohup` 或脚本里的 `&` 启动的调用方会让 pane 里的 Ctrl-C 失效）；除标准输入、输出、错误外的描述符全部标成 close-on-exec；`setsid()` 后把 PTY 从设备设为控制终端；工作目录为 `spec.cwd`
  - `wait` 取退出码时不回收根进程（`waitid` + `WNOWAIT`），根进程以僵尸状态保留到 `Pty` 被丢弃。它的 pid 同时是会话 id，占着它，`kill_tree` 就不会把信号发给复用了这个号码的无关进程
  - `kill_tree` 按会话找进程：扫描系统里会话 id 等于根进程 pid 的进程（Linux 读 /proc，macOS 用 `proc_listallpids`），给它们所在的每个进程组发 SIGHUP + SIGCONT，每 20 ms 再扫一次；宽限期过后对还活着的进程组和进程发 SIGKILL。开了作业控制的交互式 shell 里，每个作业各有自己的进程组，但都在根进程的会话里，所以后台作业、`nohup` 的作业、忽略 SIGHUP 的作业都会被结束。只给扫描到的进程和进程组发信号
  - 调用方必须持续读取 `reader()`：macOS 上，带着未读终端输出的进程无法完成退出，`wait` 会一直等
  - `Pty::spawn` 打开主端时重试几次：macOS 上并发打开 /dev/ptmx 时 `posix_openpt` 偶尔失败（errno −6，实测 144000 次里 99 次，重试一次即成功）
- 与设计文档的差异 / 未实现，留到 S1：
  - docs/03 第 5 节的 `ProcessReaper`（`descendants` / `reap`）没有实现，只有 `kill_tree`
  - 自己调用 `setsid()` 另立会话的进程（守护进程化的服务）不在根进程的会话里，`kill_tree` 找不到——留到 S1：Linux cgroup / `PR_SET_CHILD_SUBREAPER`，macOS 的环境变量标签（`BERTH_PANE_ID`）。`pty_unix.rs` 里有一个标了 `#[ignore]` 的测试记录这个缺口
  - 只支持 Linux 与 macOS：其他 Unix 没有 /proc 时 `kill_tree` 返回错误

- [ ] **Step 1: 加依赖并声明模块**

根 `Cargo.toml` 的 `[workspace.dependencies]` 末尾追加：

```toml
rustix = "1.1.6"
libc = "0.2"
```

在 `crates/berth-pty/Cargo.toml` 末尾追加：

```toml

[target.'cfg(unix)'.dependencies]
rustix = { workspace = true, features = ["pty", "process", "termios", "fs", "stdio"] }
libc = { workspace = true }
```

`crates/berth-pty/src/lib.rs`：

```rust
//! berth-pty：每个 pane 一个的 PTY 持有进程（ADR-0009）。不含解析器，不引入异步运行时。

pub mod cmdline;
pub mod protocol;
pub mod pty;
pub mod spawn;
#[cfg(unix)]
mod sys;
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
use rustix::process::{Pid, test_kill_process};
use std::ffi::OsString;
use std::io::Read;
use std::ops::Deref;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// 测试结束（包括断言失败）时清掉这个 PTY 下的所有进程。
struct Guard(Pty);

impl Deref for Guard {
    type Target = Pty;
    fn deref(&self) -> &Pty {
        &self.0
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill_tree(Duration::ZERO);
    }
}

fn spec(script: &str, env: &[(&str, &str)]) -> SpawnSpec {
    let mut env: Vec<(OsString, OsString)> =
        env.iter().map(|(k, v)| (k.into(), v.into())).collect();
    env.push(("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into()));
    SpawnSpec {
        argv: vec![
            OsString::from("/bin/sh"),
            OsString::from("-c"),
            OsString::from(script),
        ],
        cwd: std::env::temp_dir(),
        env,
        cols: 80,
        rows: 24,
    }
}

fn sh(script: &str) -> Guard {
    Guard(Pty::spawn(&spec(script, &[])).unwrap())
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

/// 从 `pid=<数字>` 里取出 pid。
fn pid_after(out: &str, key: &str) -> Pid {
    let raw = out
        .split(key)
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no {key} in {out:?}"));
    Pid::from_raw(raw).unwrap()
}

fn assert_dies(pid: Pid, within: Duration) {
    let deadline = Instant::now() + within;
    while test_kill_process(pid).is_ok() {
        assert!(Instant::now() < deadline, "process {pid:?} is still alive");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn runs_command_and_reports_exit_code() {
    let pty = sh("printf hello; exit 3");
    let out = read_until(pty.reader().unwrap(), "", Duration::from_secs(10));
    assert!(out.contains("hello"), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 3);
    assert_eq!(pty.wait().unwrap(), 3, "wait can be called again");
}

#[test]
fn death_by_signal_is_reported_as_128_plus_signal() {
    let pty = sh("kill -TERM $$; sleep 5");
    assert_eq!(pty.wait().unwrap(), 128 + libc::SIGTERM);
}

#[test]
fn child_sees_terminal_size_and_resize() {
    let pty = sh("sleep 1; stty size");
    pty.resize(100, 30).unwrap();
    let out = read_until(pty.reader().unwrap(), "30 100", Duration::from_secs(10));
    assert!(out.contains("30 100"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn child_has_controlling_terminal() {
    let pty = sh("tty");
    let out = read_until(pty.reader().unwrap(), "", Duration::from_secs(10));
    assert!(out.contains("/dev/"), "{out:?}");
    assert!(!out.contains("not a tty"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn child_environment_is_exactly_the_spec_plus_term() {
    // 测试进程自己的环境里一定有 HOME 或 CARGO_*；它们不应出现在子进程里。
    let pty =
        Guard(Pty::spawn(&spec("env; echo end-of-env", &[("ONLY_FROM_SPEC", "1=2")])).unwrap());
    let out = read_until(pty.reader().unwrap(), "end-of-env", Duration::from_secs(10));
    assert!(out.contains("ONLY_FROM_SPEC=1=2"), "{out:?}");
    assert!(out.contains("TERM=xterm-256color"), "{out:?}");
    assert!(!out.contains("HOME="), "{out:?}");
    assert!(!out.contains("CARGO"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn term_from_the_spec_is_kept() {
    let pty = Guard(Pty::spawn(&spec("echo term=$TERM.", &[("TERM", "dumb")])).unwrap());
    let out = read_until(pty.reader().unwrap(), "term=", Duration::from_secs(10));
    assert!(out.contains("term=dumb."), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn child_starts_with_default_signal_dispositions_and_empty_mask() {
    // 让调用线程屏蔽 SIGTERM、整个进程忽略 SIGUSR1，模拟一个「不干净」的父进程。
    // SAFETY: 只改信号掩码与处置，下面原样恢复。
    let old_mask = unsafe {
        let mut block: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut block);
        libc::sigaddset(&mut block, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &block, &mut old);
        libc::signal(libc::SIGUSR1, libc::SIG_IGN);
        old
    };
    // 子进程不往终端写任何东西：没人读主端时，macOS 上带着未读输出的进程无法完成退出。
    let ignored = sh("kill -USR1 $$; sleep 1; exit 0");
    let blocked = sh("kill -TERM $$; sleep 1; exit 0");
    // SAFETY: 恢复上面改动的状态。
    unsafe {
        libc::signal(libc::SIGUSR1, libc::SIG_DFL);
        libc::pthread_sigmask(libc::SIG_SETMASK, &old_mask, std::ptr::null_mut());
    }
    assert_eq!(
        ignored.wait().unwrap(),
        128 + libc::SIGUSR1,
        "SIGUSR1 was still ignored in the child"
    );
    assert_eq!(
        blocked.wait().unwrap(),
        128 + libc::SIGTERM,
        "SIGTERM was still blocked in the child"
    );
}

#[test]
fn inherited_descriptors_do_not_leak_into_the_child() {
    // dup 出来的描述符没有 close-on-exec 标志，exec 时会被继承。
    // SAFETY: dup / close 只操作本测试自己的描述符。
    let fd = unsafe { libc::dup(0) };
    assert!(fd > 2);
    let pty = sh(&format!(
        "if [ -e /dev/fd/{fd} ]; then echo fd-leaked; else echo fd-clean; fi"
    ));
    // SAFETY: 同上。
    unsafe { libc::close(fd) };
    let out = read_until(pty.reader().unwrap(), "", Duration::from_secs(10));
    assert!(out.contains("fd-clean"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn kill_tree_kills_background_children() {
    let pty = sh("sleep 100 & echo pid=$!; wait");
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let grandchild = pid_after(&out, "pid=");
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    assert_dies(grandchild, Duration::from_secs(5));
}

#[test]
fn kill_tree_kills_job_control_background_jobs() {
    // set -m：后台作业有自己的进程组，给根进程的进程组发信号杀不到它。
    let pty = sh("set -m; sleep 100 & echo pid=$!; wait");
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let job = pid_after(&out, "pid=");
    assert_ne!(
        rustix::process::getpgid(Some(job))
            .unwrap()
            .as_raw_nonzero()
            .get() as u32,
        pty.root_pid()
    );
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    assert_dies(job, Duration::from_secs(5));
}

#[test]
fn kill_tree_kills_hup_ignoring_processes_after_the_grace_period() {
    // 根进程忽略 SIGHUP；nohup 启动的作业也忽略：两者都只能在宽限期后被 SIGKILL。
    let pty =
        sh("trap '' HUP; set -m; nohup sleep 100 >/dev/null 2>&1 & echo pid=$!; wait; sleep 100");
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let job = pid_after(&out, "pid=");
    let grace = Duration::from_millis(400);
    let started = Instant::now();
    pty.kill_tree(grace).unwrap();
    assert!(
        started.elapsed() >= grace,
        "returned after {:?}, before the grace period ended",
        started.elapsed()
    );
    assert_eq!(pty.wait().unwrap(), 128 + libc::SIGKILL);
    assert_dies(job, Duration::from_secs(5));
}

#[test]
fn kill_tree_returns_as_soon_as_everything_has_exited() {
    let pty = sh("sleep 100");
    let started = Instant::now();
    pty.kill_tree(Duration::from_secs(30)).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(pty.wait().unwrap(), 128 + libc::SIGHUP);
}

#[test]
fn kill_tree_after_exit_finds_nothing_to_signal() {
    let pty = sh("exit 0");
    assert_eq!(pty.wait().unwrap(), 0);
    let started = Instant::now();
    pty.kill_tree(Duration::from_secs(30)).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
#[ignore = "留到 S1：cgroup / 环境变量标签（setsid() 另立会话的进程不在根进程的会话里，kill_tree 找不到）"]
fn kill_tree_kills_processes_that_called_setsid() {
    let script = "perl -e 'use POSIX; setsid(); print \"pid=$$\\n\"; sleep 100' & wait";
    let pty = sh(script);
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let escapee = pid_after(&out, "pid=");
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while test_kill_process(escapee).is_ok() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    let survived = test_kill_process(escapee).is_ok();
    let _ = rustix::process::kill_process(escapee, rustix::process::Signal::KILL);
    assert!(!survived, "the setsid() escapee survived kill_tree");
}
```

- [ ] **Step 3: 运行测试，确认失败**

Run: `cargo test -p berth-pty --test pty_unix`
Expected: 编译失败，找不到 `sys` 与 `unix` 模块文件。

- [ ] **Step 4: 实现 sys.rs 与 unix.rs**

`crates/berth-pty/src/sys.rs`：

```rust
//! Unix 上 fork 之后、exec 之前要做的清理。这里的 `*_in_child` 函数只调用 async-signal-safe 的
//! 系统调用，不分配内存。

use std::os::fd::RawFd;

/// 当前进程里除标准输入、输出、错误之外已打开的描述符。在 fork 之前调用。
pub(crate) fn inherited_fds() -> Vec<RawFd> {
    let Ok(dir) = std::fs::read_dir("/dev/fd") else {
        return Vec::new();
    };
    dir.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<RawFd>().ok())
        .filter(|fd| *fd > 2)
        .collect()
}

/// 把这些描述符标成 close-on-exec，子进程 exec 之后只剩标准输入、输出、错误。
/// 不直接关闭：std 用一个 close-on-exec 的管道向父进程报告 exec 失败，它也在这些描述符里。
pub(crate) fn mark_cloexec_in_child(fds: &[RawFd]) {
    for &fd in fds {
        // SAFETY: fcntl(F_SETFD) 不解引用任何指针；描述符无效时只返回 EBADF。
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
}

/// 把所有信号恢复为默认处置并清空信号掩码：被忽略的信号和信号掩码都会穿过 exec，
/// 启动我们的进程如果忽略了 SIGINT（比如被 `nohup` 或脚本里的 `&` 启动），pane 里的 Ctrl-C 就会失效。
pub(crate) fn reset_signals_in_child() {
    // SAFETY: signal 与 sigprocmask 是 async-signal-safe 的；对不存在或不可更改的信号号
    //（SIGKILL、SIGSTOP、平台未使用的号码）调用只会返回错误。sigset_t 是纯数据，全零即空集的合法起点。
    unsafe {
        for sig in 1..=64 {
            libc::signal(sig, libc::SIG_DFL);
        }
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
    }
}
```

`crates/berth-pty/src/pty/unix.rs`：

```rust
//! Unix PTY：posix_openpt + 子进程 setsid / TIOCSCTTY；按会话回收进程树。
//!
//! 根进程是新会话的首进程。交互式 shell 开作业控制后，每个作业各有自己的进程组，但都还在这个
//! 会话里，所以 `kill_tree` 按会话 id 找进程，而不是只给根进程的进程组发信号。自己调用 setsid()
//! 另立会话的进程找不到——留到 S1（cgroup / 环境变量标签，docs/03 第 5 节）。

use crate::spawn::SpawnSpec;
use crate::sys;
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, WaitIdStatus, getpgid, getsid, kill_process,
    kill_process_group, waitid,
};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// `kill_tree` 在宽限期内查看进程是否都已退出的间隔。
const KILL_POLL: Duration = Duration::from_millis(20);

pub struct Pty {
    master: OwnedFd,
    pid: Pid,
    /// 根进程的退出码。取退出码时不回收根进程（WNOWAIT）：僵尸状态的根进程一直占着它的 pid，
    /// 而这个 pid 就是会话 id，所以 `kill_tree` 不会把信号发给复用了这个号码的无关进程。
    /// `Pty` 被丢弃时才回收。
    exit: OnceLock<i32>,
}

fn set_winsize(fd: &OwnedFd, cols: u16, rows: u16) -> io::Result<()> {
    tcsetwinsize(
        fd,
        Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )?;
    Ok(())
}

/// 打开 PTY 主端。macOS 上多个线程或进程同时打开 /dev/ptmx 时，posix_openpt 偶尔会失败
/// （实测 144000 次并发打开里 99 次，errno 为 -6），紧接着重试都能成功，所以这里重试几次。
fn open_master() -> io::Result<OwnedFd> {
    let mut attempts_left = 4;
    loop {
        match openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY) {
            Ok(master) => return Ok(master),
            Err(_) if attempts_left > 0 => attempts_left -= 1,
            Err(e) => return Err(e.into()),
        }
    }
}

fn exit_code(status: &WaitIdStatus) -> i32 {
    status
        .exit_status()
        .unwrap_or_else(|| 128 + status.terminating_signal().unwrap_or(0))
}

impl Pty {
    pub fn spawn(spec: &SpawnSpec) -> io::Result<Pty> {
        let (prog, args) = spec
            .argv
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty argv"))?;
        let master = open_master()?;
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
            .env_clear()
            .envs(spec.env.iter().map(|(k, v)| (k, v)));
        if !spec.env.iter().any(|(k, _)| k == OsStr::new("TERM")) {
            cmd.env("TERM", "xterm-256color");
        }
        cmd.stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        let inherited = sys::inherited_fds();
        // SAFETY: 闭包在 fork 之后运行，只调用 async-signal-safe 的系统调用，不分配内存
        //（`inherited` 在 fork 之前就已收集好）。std 在调用闭包前已把 stdio dup2 到从设备。
        unsafe {
            cmd.pre_exec(move || {
                sys::reset_signals_in_child();
                sys::mark_cloexec_in_child(&inherited);
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        Ok(Pty {
            master,
            pid: Pid::from_child(&child),
            exit: OnceLock::new(),
        })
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
        self.pid.as_raw_nonzero().get() as u32
    }

    /// 阻塞到根进程退出，返回退出码（被信号杀死时为 128 + 信号号）。可以重复调用，也可以从多个线程调用。
    pub fn wait(&self) -> io::Result<i32> {
        loop {
            if let Some(code) = self.exit.get() {
                return Ok(*code);
            }
            match waitid(
                WaitId::Pid(self.pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
            ) {
                Ok(Some(status)) => return Ok(*self.exit.get_or_init(|| exit_code(&status))),
                Ok(None) | Err(Errno::INTR) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// 根进程是否已经退出（不阻塞）。
    fn root_exited(&self) -> bool {
        if self.exit.get().is_some() {
            return true;
        }
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        match waitid(WaitId::Pid(self.pid), options) {
            Ok(Some(status)) => {
                self.exit.get_or_init(|| exit_code(&status));
                true
            }
            _ => false,
        }
    }

    /// 根进程所在会话里还活着的进程：`(pid, 进程组 id)`。已退出、等待回收的进程不算。
    fn session_members(&self) -> io::Result<Vec<(Pid, Pid)>> {
        let root_exited = self.root_exited();
        let mut members = Vec::new();
        for pid in all_pids()? {
            if root_exited && pid == self.pid {
                continue;
            }
            if getsid(Some(pid)).ok() != Some(self.pid) || is_zombie(pid) {
                continue;
            }
            if let Ok(pgid) = getpgid(Some(pid)) {
                members.push((pid, pgid));
            }
        }
        Ok(members)
    }

    /// 结束根进程所在会话里的所有进程：先给每个进程组发 SIGHUP（外加 SIGCONT，唤醒被暂停的作业），
    /// 进程都退出后立即返回；宽限期过后还活着的一律 SIGKILL。只给扫描到的进程和进程组发信号。
    pub fn kill_tree(&self, grace: Duration) -> io::Result<()> {
        let deadline = Instant::now() + grace;
        let mut hung_up: HashSet<Pid> = HashSet::new();
        loop {
            let members = self.session_members()?;
            if members.is_empty() {
                return Ok(());
            }
            let groups: HashSet<Pid> = members.iter().map(|(_, pgid)| *pgid).collect();
            if Instant::now() >= deadline {
                for pgid in groups {
                    let _ = kill_process_group(pgid, Signal::KILL);
                }
                for (pid, _) in members {
                    let _ = kill_process(pid, Signal::KILL);
                }
                return Ok(());
            }
            for pgid in groups {
                if hung_up.insert(pgid) {
                    let _ = kill_process_group(pgid, Signal::HUP);
                    let _ = kill_process_group(pgid, Signal::CONT);
                }
            }
            std::thread::sleep(KILL_POLL.min(deadline.saturating_duration_since(Instant::now())));
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        // 根进程已退出就回收它；还在运行则不动它（是否结束进程由调用方用 kill_tree 决定）。
        let _ = waitid(
            WaitId::Pid(self.pid),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG,
        );
    }
}

/// 系统里所有进程的 pid。
fn all_pids() -> io::Result<Vec<Pid>> {
    #[cfg(target_os = "macos")]
    {
        libproc_pids()
    }
    #[cfg(not(target_os = "macos"))]
    {
        procfs_pids()
    }
}

#[cfg(target_os = "macos")]
fn libproc_pids() -> io::Result<Vec<Pid>> {
    // SAFETY: 空缓冲区只查询进程数量。
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Err(io::Error::last_os_error());
    }
    // 两次调用之间可能有新进程出现，多留一些位置。
    let mut pids = vec![0 as libc::pid_t; count as usize + 64];
    let bytes = (pids.len() * size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: 缓冲区可写，长度（字节）如实传入。
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    if count <= 0 {
        return Err(io::Error::last_os_error());
    }
    pids.truncate(count as usize);
    Ok(pids.into_iter().filter_map(Pid::from_raw).collect())
}

/// Linux：/proc 下的数字目录。
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn procfs_pids() -> io::Result<Vec<Pid>> {
    let mut pids = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let name = entry?.file_name();
        if let Some(pid) = name
            .to_str()
            .and_then(|s| s.parse().ok())
            .and_then(Pid::from_raw)
        {
            pids.push(pid);
        }
    }
    Ok(pids)
}

/// 已退出、只等父进程回收的进程不算活着。Linux 上从 /proc/<pid>/stat 的状态字段判断；
/// macOS 上 getsid 对僵尸进程直接失败，走不到这里（没有 /proc，读取失败按「不是僵尸」处理）。
fn is_zombie(pid: Pid) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero())) else {
        return false;
    };
    // 格式：`pid (comm) state ...`，comm 里可以有空格和括号，所以从最后一个 ')' 往后找。
    stat.rsplit_once(')')
        .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
}
```

- [ ] **Step 5: 运行测试，确认通过（macOS 本机与 Linux CI）**

Run: `cargo test -p berth-pty --test pty_unix`
Expected: `13 passed; 0 failed; 1 ignored`。被忽略的是 `kill_tree_kills_processes_that_called_setsid`（已知缺口，留到 S1；用 `-- --ignored` 单独运行它会失败，这是预期的）。若某个 rustix 函数在 1.1.6 中签名或路径不同，按 docs.rs 调整，不改测试。Linux 上的 /proc 扫描与僵尸进程判断没有在本机运行过，以 CI 的 ubuntu 作业为准；这些测试假设孤儿进程会被 init 回收（GitHub 的 ubuntu-24.04 runner 满足；没有 init 的容器里 `assert_dies` 会超时）。

- [ ] **Step 6: 确认 Windows 仍可编译**

Run: `cargo check -p berth-pty --target x86_64-pc-windows-msvc --all-targets`（若本机未安装该 target，跳过此步，以 CI 的 windows 作业为准）
Expected: 编译通过（`pty` 模块在 Windows 上为空，`sys` 模块与 `pty_unix.rs` 整个文件被 `cfg(unix)` 排除）。

- [ ] **Step 7: clippy 与提交**

Run: `cargo fmt --all --check && cargo clippy -p berth-pty --all-targets -- -D warnings`
Expected: 无输出差异，无警告。

```bash
git add Cargo.toml Cargo.lock crates/berth-pty
git commit -m "feat(berth-pty): Unix PTY 后端"
```

---

### Task 7: berth-pty Windows ConPTY 后端（随包 ConPTY 优先）

**Files:**
- Create: `crates/berth-pty/src/pty/winspawn.rs`、`crates/berth-pty/src/pty/windows.rs`、`scripts/fetch-conpty.ps1`
- Modify: `Cargo.toml`、`crates/berth-pty/Cargo.toml`、`crates/berth-pty/src/pty/mod.rs`、`.github/workflows/ci.yml`
- Test: `crates/berth-pty/tests/winspawn.rs`（全平台运行）、`crates/berth-pty/tests/pty_windows.rs`（仅 Windows）

**Interfaces:**
- Consumes:
  - Task 5 的 `SpawnSpec`。`env` 是根进程的**完整**环境：本后端不合并持有进程自己的环境，不调用 `set_var`，Windows 上也不补 `TERM`
  - Task 5 的 `berth_pty::cmdline::build_command_line(argv: &[OsString]) -> Vec<u16>`（UTF-16 码元，无结尾 NUL）
  - Task 6 定义的 `Pty` 方法集
- Produces:
  - Windows 上的 `berth_pty::pty::Pty`，方法集与签名同 Task 6（`spawn` / `reader` / `writer` / `resize` / `root_pid` / `wait` / `kill_tree`，`Send + Sync`）
  - 额外导出 `berth_pty::pty::{ConptySource, conpty_source() -> io::Result<ConptySource>}`（仅 Windows），`ConptySource::{Bundled(PathBuf), System}`，供计划 4 的诊断输出
  - `berth_pty::pty::winspawn::{environment_block, resolve_program}`（纯逻辑，全平台编译，便于在本机测试）：
    - `environment_block(env: &[(OsString, OsString)]) -> io::Result<Vec<u16>>`：CreateProcessW 的 Unicode 环境块，`NAME=value\0…\0\0`，按变量名不区分大小写排序；同名变量以后出现的为准；变量名为空、含 NUL、第一个字符之后含 `=`，或值含 NUL 时返回 `InvalidInput`
    - `resolve_program(argv0: &OsStr, cwd: &Path, env: &[(OsString, OsString)]) -> io::Result<PathBuf>`：把 `argv[0]` 解析成绝对路径。带目录部分的路径相对 `SpawnSpec.cwd` 解释；只有文件名时只查 `SpawnSpec.env` 里 `PATH` 所列的绝对目录；没有扩展名时依次尝试 `SpawnSpec.env` 里的 `PATHEXT`（缺省 `.COM;.EXE;.BAT;.CMD`）；找不到返回 `NotFound`
  - 进程创建：解析出的绝对路径作为 `lpApplicationName` 传给 CreateProcessW，系统不再按「持有进程所在目录 → 持有进程当前目录 → 系统目录 → PATH」自己搜索；`STARTF_USESTDHANDLES` 加空的标准句柄，子进程的标准输入输出只接伪控制台
  - ConPTY 加载顺序（进程内只加载一次）：`BERTH_CONPTY_DIR`（**仅 debug 构建**）→ 可执行文件所在目录 → 系统 `kernel32.dll`。前两处都要求是绝对路径，且 `conpty.dll` 与 `OpenConsole.exe` 同时存在。release 构建忽略 `BERTH_CONPTY_DIR`，随包文件必须放在 `berth-pty.exe` 旁边（打包在计划 4）
  - `wait()`：根进程退出后关闭伪控制台，输出管道随后得到 EOF
  - `kill_tree(grace)`：先关闭伪控制台（conhost 向仍连着的进程发 `CTRL_CLOSE_EVENT`），每 20 ms 查一次 Job，进程全部退出就提前返回；宽限期到了还有进程则 `TerminateJobObject`
  - 关闭伪控制台不阻塞调用方，也不在持有内部锁时调用 `ClosePseudoConsole`（`resize` 不会被它卡住）：`ClosePseudoConsole` 在单独的线程里调用；当时没有活着的 `reader()` 时，`Pty` 另起一个线程把输出读到 EOF 并丢弃。依据是 Microsoft Learn 的 ClosePseudoConsole 页：build 26100 之前的系统 conhost 会一直等到伪控制台退出，输出管道必须有人读或已关闭
  - `reader()` 的约定：返回的读者要一直读到 EOF，或者被丢弃。伪控制台关闭之后才创建的读者可能读不到尾部输出（已被内部线程读走）
- 未实现 / 留到 S1 / 待 spike-report：
  - Job 不设 `JOB_OBJECT_LIMIT_BREAKAWAY_OK`（docs/03 第 5.3 节的设计）。后果：pane 里启动的 GUI 程序（编辑器、浏览器）会随 pane 关闭一起结束；用 `CREATE_BREAKAWAY_FROM_JOB` 创建子进程的程序，按 Microsoft Learn 的说明需要 Job 允许 breakaway，预计会创建失败（未验证）。是否放开留到 S1，在 spike-report 里记录实际遇到的程序
  - docs/03 第 5.3 节写「OpenConsole 进程也放进同一个 Job」，本任务未实现：`CreatePseudoConsole` 不返回宿主进程句柄，随包 conpty.dll 1.25.261109001 的导出表里也没有取它的函数。OpenConsole 在持有进程退出、句柄关闭后自行结束。是否需要以及怎么放进 Job，待 spike-report
  - `build_command_line` 按 MSVC 运行时的规则引用参数；`cmd.exe /c …` 与 `.bat` / `.cmd` 用的是另一套规则，参数里的 `"`、`&`、`%`、`^` 会被 cmd 再解释一遍（已知限制）。`PATHEXT` 里有 `.BAT` / `.CMD` 时，没有扩展名的程序名可能解析到批处理文件，同样受此限制。是否给 `SpawnSpec` 加「原始命令行」字段留到 S1
  - 有读者活着但长时间不读时，build 26100 之前的系统 conhost 可能一直不退出，直到该读者被丢弃；调用方不会被卡住，但会留下一个等待中的线程（留到 S1 结合持有进程的背压一起处理）
  - `resolve_program` 不查注册表的 App Paths，忽略 `PATH` 里的相对目录；`lpApplicationName` 受 `MAX_PATH` 限制（留到 S1）
  - `SpawnSpec.env` 是否包含 `SystemRoot`、`PATH` 等程序运行所需的变量由调用方负责（计划 4 的 `berth-app` 传自己的环境加覆盖项）
  - 本任务只对 `x86_64-pc-windows-msvc` 做过类型检查；`aarch64-pc-windows-msvc` 待 spike-report
- 与设计文档的差异：
  - docs/03 第 4 节的表格写的是 `windows` crate，本计划用 `windows-sys`（只要函数声明，编译更快）
  - docs/03 第 5.3 节对 `PROC_THREAD_ATTRIBUTE_JOB_LIST` 标注「Windows 10 22H2 以上可用，待核对」：Microsoft Learn 的 UpdateProcThreadAttribute 页写明 Windows 10 与 Windows Server 2016 起支持，可以去掉「待核对」
  - docs/03 第 5.3 节的关闭流程是「先 `ClosePseudoConsole`，给宽限期，再 `TerminateJobObject`」；本实现在宽限期内发现 Job 已空就提前返回，不再调用 `TerminateJobObject`

- [ ] **Step 1: 加依赖并导出模块**

`Cargo.toml` 的 `[workspace.dependencies]` 追加：

```toml
windows-sys = "0.61"
```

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

pub mod winspawn;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{ConptySource, Pty, conpty_source};
```

- [ ] **Step 2: 写失败的测试**

`winspawn.rs` 的测试在三个平台上都运行（路径与 `PATH` 分隔符按宿主平台的规则，测试用临时目录里的真实文件）。`pty_windows.rs` 只在 Windows 上编译。

`crates/berth-pty/tests/winspawn.rs`：

```rust
use berth_pty::pty::winspawn::{environment_block, resolve_program};
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect()
}

/// 把环境块拆回字符串列表，并检查它以两个 NUL 结尾。
fn entries(block: &[u16]) -> Vec<String> {
    assert!(block.ends_with(&[0, 0]), "{block:?}");
    block[..block.len() - 1]
        .split(|&u| u == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| String::from_utf16(entry).unwrap())
        .collect()
}

/// 每个测试一个临时目录，结束时删除。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("berth-winspawn-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn file(&self, rel: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"").unwrap();
        path
    }

    fn dir(&self, rel: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn path_env(dirs: &[&Path]) -> Vec<(OsString, OsString)> {
    vec![(OsString::from("PATH"), std::env::join_paths(dirs).unwrap())]
}

#[test]
fn environment_block_is_sorted_ignoring_case_and_double_nul_terminated() {
    let block = environment_block(&env(&[("b", "2"), ("C", "3"), ("A", "1=x")])).unwrap();
    assert_eq!(entries(&block), ["A=1=x", "b=2", "C=3"]);
    let expected: Vec<u16> = "A=1=x\0b=2\0C=3\0\0".encode_utf16().collect();
    assert_eq!(block, expected);
}

#[test]
fn empty_environment_block_is_two_nuls() {
    assert_eq!(environment_block(&[]).unwrap(), [0, 0]);
}

#[test]
fn later_duplicate_wins_ignoring_case() {
    let block = environment_block(&env(&[("Path", "old"), ("X", "1"), ("PATH", "new")])).unwrap();
    assert_eq!(entries(&block), ["PATH=new", "X=1"]);
}

#[test]
fn drive_current_directory_variables_are_kept() {
    let block = environment_block(&env(&[("=C:", r"C:\work"), ("A", "1")])).unwrap();
    assert_eq!(entries(&block), [r"=C:=C:\work", "A=1"]);
}

#[test]
fn malformed_variables_are_rejected() {
    for (name, value) in [("", "1"), ("A=B", "1"), ("A\0B", "1"), ("A", "1\u{0}2")] {
        let err = environment_block(&env(&[(name, value)])).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidInput, "{name:?}={value:?}");
    }
}

#[test]
fn bare_name_is_found_in_spec_path() {
    let tmp = TempDir::new("path");
    let (first, second) = (tmp.dir("first"), tmp.dir("second"));
    let tool = tmp.file("second/tool.exe");
    let found = resolve_program(
        OsStr::new("tool.exe"),
        &first,
        &path_env(&[Path::new("relative-dir"), &first, &second]),
    )
    .unwrap();
    assert_eq!(found, tool);
}

#[test]
fn bare_name_is_never_taken_from_cwd() {
    let tmp = TempDir::new("cwd");
    let (cwd, other) = (tmp.dir("cwd"), tmp.dir("other"));
    tmp.file("cwd/tool.exe");
    for env in [path_env(&[&other]), Vec::new()] {
        let err = resolve_program(OsStr::new("tool.exe"), &cwd, &env).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
    }
}

#[test]
fn name_without_extension_tries_pathext() {
    let tmp = TempDir::new("pathext");
    let bin = tmp.dir("bin");
    let exe = tmp.file("bin/alpha.EXE");
    let cmd = tmp.file("bin/beta.CMD");
    let mut env = path_env(&[&bin]);
    // 没有 PATHEXT 时用缺省列表 .COM;.EXE;.BAT;.CMD。
    assert_eq!(
        resolve_program(OsStr::new("alpha"), &bin, &env).unwrap(),
        exe
    );
    env.push((OsString::from("PathExt"), OsString::from(".CMD")));
    assert_eq!(
        resolve_program(OsStr::new("beta"), &bin, &env).unwrap(),
        cmd
    );
    let err = resolve_program(OsStr::new("alpha"), &bin, &env).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
}

#[test]
fn explicit_path_is_relative_to_spec_cwd() {
    let tmp = TempDir::new("explicit");
    let cwd = tmp.dir("work");
    let tool = tmp.file("work/bin/tool.exe");
    let found = resolve_program(OsStr::new("bin/tool.exe"), &cwd, &[]).unwrap();
    assert_eq!(found, cwd.join("bin/tool.exe"));
    // 绝对路径原样使用，与 cwd 无关。
    let elsewhere = tmp.dir("elsewhere");
    assert_eq!(
        resolve_program(tool.as_os_str(), &elsewhere, &[]).unwrap(),
        tool
    );
    let err = resolve_program(OsStr::new("bin/missing.exe"), &cwd, &[]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
    // cwd 不是绝对路径时不猜：解析结果必须是绝对路径。
    let err = resolve_program(OsStr::new("bin/tool.exe"), Path::new("work"), &[]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
}
```

`crates/berth-pty/tests/pty_windows.rs`：

```rust
#![cfg(windows)]

use berth_pty::pty::{ConptySource, Pty, conpty_source};
use berth_pty::spawn::SpawnSpec;
use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

type Env = Vec<(OsString, OsString)>;

/// 测试进程自己的环境，当作根进程的完整环境传下去（应用也是这样用 `SpawnSpec.env` 的）。
fn inherited_env() -> Env {
    std::env::vars_os().collect()
}

fn system_root() -> OsString {
    std::env::var_os("SystemRoot").expect("SystemRoot is not set")
}

fn system32() -> PathBuf {
    PathBuf::from(system_root()).join("System32")
}

fn spec(argv: &[&str], env: Env) -> SpawnSpec {
    SpawnSpec {
        argv: argv.iter().map(OsString::from).collect(),
        cwd: std::env::temp_dir(),
        env,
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
    // BERTH_CONPTY_DIR 只在 debug 构建里生效；`cargo test` 默认就是 debug。
    if cfg!(debug_assertions) && std::env::var_os("BERTH_CONPTY_DIR").is_some() {
        assert!(matches!(source, ConptySource::Bundled(_)), "{source:?}");
    }
}

// 下面用 `^` 把要找的字符串在命令行里拆开：cmd.exe 输出时会去掉 `^`，
// 所以只有命令真的执行了，输出里才会出现完整的字符串（窗口标题里的命令行不会误中）。

#[test]
fn runs_command_and_reports_exit_code() {
    let argv = ["cmd.exe", "/c", "echo be^rth-ok& exit 3"];
    let pty = Pty::spawn(&spec(&argv, inherited_env())).unwrap();
    let out = read_until(pty.reader().unwrap(), "berth-ok", Duration::from_secs(20));
    assert!(out.contains("berth-ok"), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 3);
}

#[test]
fn child_environment_is_exactly_spec_env() {
    // cargo 运行测试时会给测试进程设 CARGO_PKG_NAME；它不在 spec.env 里，子进程不应该看到。
    assert!(std::env::var_os("CARGO_PKG_NAME").is_some());
    let env: Env = vec![
        (OsString::from("SystemRoot"), system_root()),
        (OsString::from("BERTH_PTY_T1"), OsString::from("alpha-7391")),
    ];
    let cmd = system32().join("cmd.exe");
    let argv = [
        cmd.to_str().expect("non-UTF-8 SystemRoot"),
        "/c",
        "echo [%BERTH_PTY_T1%][%CARGO_PKG_NAME%]",
    ];
    let pty = Pty::spawn(&spec(&argv, env)).unwrap();
    // cmd.exe 在命令行模式下对未定义的变量原样保留 %NAME%。
    let needle = "[alpha-7391][%CARGO_PKG_NAME%]";
    let out = read_until(pty.reader().unwrap(), needle, Duration::from_secs(20));
    assert!(out.contains(needle), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 0);
}

#[test]
fn bare_program_name_resolves_via_spec_path() {
    let env: Env = vec![
        (OsString::from("SystemRoot"), system_root()),
        (OsString::from("PATH"), system32().into_os_string()),
    ];
    let argv = ["cmd.exe", "/c", "echo pa^th-ok"];
    let pty = Pty::spawn(&spec(&argv, env)).unwrap();
    let out = read_until(pty.reader().unwrap(), "path-ok", Duration::from_secs(20));
    assert!(out.contains("path-ok"), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 0);
}

#[test]
fn bare_program_name_is_not_found_without_path() {
    // spec.env 里没有 PATH：即使 cmd.exe 在系统目录里，也不能被找到。
    let env: Env = vec![(OsString::from("SystemRoot"), system_root())];
    let err = Pty::spawn(&spec(&["cmd.exe"], env))
        .err()
        .expect("spawn must fail without PATH");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "{err}");
}

// 以下三个测试故意不读输出：关闭伪控制台时由 Pty 自己把输出读走，不能卡住。

#[test]
fn resize_succeeds() {
    let argv = ["cmd.exe", "/c", "ping -n 3 127.0.0.1 >NUL"];
    let pty = Pty::spawn(&spec(&argv, inherited_env())).unwrap();
    pty.resize(120, 40).unwrap();
    assert!(pty.resize(0, 40).is_err());
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    // 伪控制台关闭后 resize 是空操作。
    pty.resize(100, 30).unwrap();
}

#[test]
fn kill_tree_terminates_process_tree() {
    let argv = ["cmd.exe", "/c", "ping -n 60 127.0.0.1 >NUL"];
    let pty = Pty::spawn(&spec(&argv, inherited_env())).unwrap();
    let start = Instant::now();
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn kill_tree_returns_early_once_tree_is_gone() {
    let argv = ["cmd.exe", "/c", "ping -n 60 127.0.0.1 >NUL"];
    let pty = Pty::spawn(&spec(&argv, inherited_env())).unwrap();
    let start = Instant::now();
    // 宽限期 30 秒：关闭伪控制台后进程收到 CTRL_CLOSE_EVENT 自己退出，kill_tree 应提前返回。
    pty.kill_tree(Duration::from_secs(30)).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "{:?}",
        start.elapsed()
    );
    pty.wait().unwrap();
}
```

- [ ] **Step 3: 运行测试，确认失败**

Run: `cargo test -p berth-pty --test winspawn`
Expected: 编译失败，``error[E0583]: file not found for module `winspawn` ``（指向 `crates/berth-pty/src/pty/mod.rs`）。

- [ ] **Step 4: 实现 winspawn.rs**

`crates/berth-pty/src/pty/winspawn.rs`：

```rust
//! Windows 进程创建用到的纯逻辑：环境块与可执行文件解析。全平台编译，便于在本机测试
//! （路径与 PATH 分隔符按宿主平台的 `std::path` / `std::env::split_paths` 规则处理）。

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, Path, PathBuf};

/// `PATHEXT` 不在 `SpawnSpec.env` 里时使用的扩展名列表（cmd.exe 的缺省值）。
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

fn utf16(s: &OsStr) -> Vec<u16> {
    #[cfg(windows)]
    {
        std::os::windows::ffi::OsStrExt::encode_wide(s).collect()
    }
    #[cfg(not(windows))]
    {
        s.to_string_lossy().encode_utf16().collect()
    }
}

/// 单个 UTF-16 码元的大写形式（只取一对一的映射），用于不区分大小写的变量名比较与排序。
fn upper(unit: u16) -> u16 {
    let Some(c) = char::from_u32(u32::from(unit)) else {
        return unit;
    };
    let mut mapped = c.to_uppercase();
    match (mapped.next(), mapped.next()) {
        (Some(up), None) => u16::try_from(u32::from(up)).unwrap_or(unit),
        _ => unit,
    }
}

fn sort_key(name: &OsStr) -> Vec<u16> {
    utf16(name).into_iter().map(upper).collect()
}

fn invalid(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// 把 `env` 编码成 CreateProcessW 的 Unicode 环境块：`NAME=value\0…\0\0`，
/// 按变量名不区分大小写排序；同名（不区分大小写）变量以后出现的为准。
/// `env` 就是根进程的完整环境，这里不合并当前进程的环境。
pub fn environment_block(env: &[(OsString, OsString)]) -> io::Result<Vec<u16>> {
    let mut vars: BTreeMap<Vec<u16>, Vec<u16>> = BTreeMap::new();
    for (name, value) in env {
        let (name_units, value_units) = (utf16(name), utf16(value));
        // Windows 允许变量名以 '=' 开头（例如 `=C:`），其余位置的 '=' 是名与值的分隔符。
        let bad_name = name_units.is_empty()
            || name_units.contains(&0)
            || name_units[1..].contains(&u16::from(b'='));
        if bad_name || value_units.contains(&0) {
            return Err(invalid(format!("invalid environment variable {name:?}")));
        }
        let mut entry = name_units;
        entry.push(u16::from(b'='));
        entry.extend(value_units);
        vars.insert(sort_key(name), entry);
    }
    let mut block = Vec::new();
    for entry in vars.into_values() {
        block.extend(entry);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// 在 `env` 里按不区分大小写的名字取值；同名时以后出现的为准。
fn env_value<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    let key = sort_key(OsStr::new(name));
    env.iter()
        .rev()
        .find(|(k, _)| sort_key(k) == key)
        .map(|(_, v)| v.as_os_str())
}

fn path_extensions(env: &[(OsString, OsString)]) -> Vec<OsString> {
    let list = match env_value(env, "PATHEXT") {
        Some(v) => v.to_string_lossy().into_owned(),
        None => DEFAULT_PATHEXT.to_owned(),
    };
    list.split(';')
        .filter(|ext| ext.len() > 1 && ext.starts_with('.'))
        .map(OsString::from)
        .collect()
}

/// 把 `argv0` 解析成可执行文件的绝对路径，交给 CreateProcessW 的 `lpApplicationName`。
///
/// - 带目录部分的路径：相对路径相对 `cwd`（即 `SpawnSpec.cwd`）解释；
/// - 只有文件名：只在 `env` 的 `PATH` 所列的绝对目录里找，不找当前进程的可执行文件目录、
///   当前目录或系统目录（CreateProcessW 在 `lpApplicationName` 为空时会这样找）；
/// - 没有扩展名时依次尝试 `env` 的 `PATHEXT`（缺省 `.COM;.EXE;.BAT;.CMD`）。
pub fn resolve_program(
    argv0: &OsStr,
    cwd: &Path,
    env: &[(OsString, OsString)],
) -> io::Result<PathBuf> {
    let name = Path::new(argv0);
    let extensions = if name.extension().is_some() {
        vec![OsString::new()]
    } else {
        path_extensions(env)
    };
    let mut components = name.components();
    let bare = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    );
    let bases: Vec<PathBuf> = if bare {
        let path = env_value(env, "PATH").unwrap_or_default();
        std::env::split_paths(path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(name))
            .collect()
    } else {
        vec![cwd.join(name)]
    };
    for base in bases {
        for ext in &extensions {
            let mut candidate = base.clone().into_os_string();
            candidate.push(ext);
            let candidate = PathBuf::from(candidate);
            if candidate.is_absolute() && candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("program not found: {}", name.display()),
    ))
}
```

- [ ] **Step 5: 运行测试，确认通过（本机）**

Run: `cargo test -p berth-pty --test winspawn`
Expected: 9 个测试全部 PASS（macOS 本机；Linux 与 Windows 上以 CI 为准）。

- [ ] **Step 6: 实现 windows.rs**

`crates/berth-pty/src/pty/windows.rs`：

```rust
//! Windows ConPTY：优先加载随包的 conpty.dll（需同目录的 OpenConsole.exe），否则用系统 kernel32。
//! 子进程用 PROC_THREAD_ATTRIBUTE_JOB_LIST 直接放进 KILL_ON_JOB_CLOSE 的 Job Object（docs/03 第 5.3 节）。

use crate::cmdline::build_command_line;
use crate::pty::winspawn::{environment_block, resolve_program};
use crate::spawn::SpawnSpec;
use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HANDLE, HMODULE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> i32;
type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> i32;
type CloseFn = unsafe extern "system" fn(HPCON);

/// kill_tree 在宽限期内查询 Job 是否已空的间隔。
const KILL_POLL: Duration = Duration::from_millis(20);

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

/// 进程内只加载一次；加载失败的原因也缓存下来。
static CONPTY: OnceLock<Result<ConptyApi, String>> = OnceLock::new();

fn conpty() -> io::Result<&'static ConptyApi> {
    CONPTY
        .get_or_init(ConptyApi::load)
        .as_ref()
        .map_err(|e| io::Error::other(e.clone()))
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// 以 NUL 结尾的宽字符串；内容里带 NUL 时报错，而不是被系统悄悄截断。
fn wide(s: &OsStr) -> io::Result<Vec<u16>> {
    let mut v: Vec<u16> = s.encode_wide().collect();
    if v.contains(&0) {
        return Err(invalid("string contains NUL"));
    }
    v.push(0);
    Ok(v)
}

fn coord(cols: u16, rows: u16) -> io::Result<COORD> {
    match (i16::try_from(cols), i16::try_from(rows)) {
        (Ok(x), Ok(y)) if x > 0 && y > 0 => Ok(COORD { X: x, Y: y }),
        _ => Err(invalid("terminal size out of range")),
    }
}

impl ConptyApi {
    fn load() -> Result<ConptyApi, String> {
        for dir in bundled_dirs() {
            let Ok(dll) = wide(dir.join("conpty.dll").as_os_str()) else {
                continue;
            };
            // SAFETY: dll 是以 NUL 结尾的绝对路径。
            let module = unsafe { LoadLibraryW(dll.as_ptr()) };
            // SAFETY: module 来自 LoadLibraryW（可能为空）；conpty.dll 以同样的签名导出这三个符号。
            if let Some(api) = unsafe { Self::from_module(module, ConptySource::Bundled(dir)) } {
                return Ok(api);
            }
        }
        let kernel32: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
        // SAFETY: 以 NUL 结尾的字符串；kernel32 始终已加载。
        let module = unsafe { GetModuleHandleW(kernel32.as_ptr()) };
        // SAFETY: module 是 kernel32 的句柄或空。
        unsafe { Self::from_module(module, ConptySource::System) }
            .ok_or_else(|| "CreatePseudoConsole is not available".to_owned())
    }

    /// # Safety
    /// `module` 必须是有效模块句柄或空；模块导出的三个符号必须是 ConPTY 的签名。
    unsafe fn from_module(module: HMODULE, source: ConptySource) -> Option<ConptyApi> {
        if module.is_null() {
            return None;
        }
        // SAFETY: 符号名以 NUL 结尾；transmute 到与导出一致的函数签名（由调用方保证）。
        unsafe {
            let create = GetProcAddress(module, c"CreatePseudoConsole".as_ptr().cast())?;
            let resize = GetProcAddress(module, c"ResizePseudoConsole".as_ptr().cast())?;
            let close = GetProcAddress(module, c"ClosePseudoConsole".as_ptr().cast())?;
            Some(ConptyApi {
                create: std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateFn>(
                    create,
                ),
                resize: std::mem::transmute::<unsafe extern "system" fn() -> isize, ResizeFn>(
                    resize,
                ),
                close: std::mem::transmute::<unsafe extern "system" fn() -> isize, CloseFn>(close),
                source,
            })
        }
    }
}

/// 随包 ConPTY 的候选目录：必须是绝对路径，且同时含 conpty.dll 与 OpenConsole.exe。
/// 环境变量 `BERTH_CONPTY_DIR` 只在 debug 构建里生效（开发与 CI 测试用）；
/// release 构建只看可执行文件所在目录，避免被环境变量指到别处加载 DLL。
fn bundled_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(debug_assertions)
        && let Some(dir) = std::env::var_os("BERTH_CONPTY_DIR")
    {
        dirs.push(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        dirs.push(dir);
    }
    dirs.retain(|dir| {
        dir.is_absolute()
            && dir.join("conpty.dll").is_file()
            && dir.join("OpenConsole.exe").is_file()
    });
    dirs
}

pub fn conpty_source() -> io::Result<ConptySource> {
    conpty().map(|api| api.source.clone())
}

pub struct Pty {
    api: &'static ConptyApi,
    hpc: Mutex<Option<HPCON>>,
    input: File,
    output: File,
    /// 还活着的 `reader()` 返回值的个数；为 0 时关闭伪控制台要自己把输出读走。
    readers: Arc<AtomicUsize>,
    process: OwnedHandle,
    job: OwnedHandle,
    pid: u32,
}

/// `Pty::reader()` 的返回值：读输出管道，丢弃时把活跃读者计数减一。
struct OutputReader {
    file: File,
    readers: Arc<AtomicUsize>,
}

impl Read for OutputReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

impl Drop for OutputReader {
    fn drop(&mut self) {
        self.readers.fetch_sub(1, Ordering::SeqCst);
    }
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut r, mut w): (HANDLE, HANDLE) = (null_mut(), null_mut());
    // SAFETY: 输出参数指向本地变量；安全属性为空，句柄不可继承。
    if unsafe { CreatePipe(&mut r, &mut w, null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreatePipe 成功后两个句柄归我们所有。
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(r as RawHandle),
            OwnedHandle::from_raw_handle(w as RawHandle),
        )
    })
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
    // 不设 BREAKAWAY_OK（docs/03 第 5.3 节）：pane 里启动的所有进程都随 Job 结束。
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
        let argv0 = spec.argv.first().ok_or_else(|| invalid("empty argv"))?;
        let api = conpty()?;
        // 先做不需要系统资源的准备：可执行文件、环境块与尺寸有问题时不创建伪控制台。
        let program = resolve_program(argv0, &spec.cwd, &spec.env)?;
        let env = environment_block(&spec.env)?;
        let size = coord(spec.cols, spec.rows)?;
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let mut hpc: HPCON = 0;
        // SAFETY: 两个管道句柄有效；hpc 是输出参数。
        let hr = unsafe {
            (api.create)(
                size,
                in_read.as_raw_handle() as HANDLE,
                out_write.as_raw_handle() as HANDLE,
                0,
                &mut hpc,
            )
        };
        // conhost 已经拿到自己的副本；我们这边必须关掉，输出管道才会在 conhost 退出时得到 EOF。
        drop(in_read);
        drop(out_write);
        if hr < 0 {
            return Err(io::Error::other(format!(
                "CreatePseudoConsole failed: 0x{:08x}",
                hr as u32
            )));
        }
        let started = kill_on_close_job().and_then(|job| {
            let (process, pid) = spawn_attached(spec, &program, &env, hpc, &job)?;
            Ok((job, process, pid))
        });
        let (job, process, pid) = match started {
            Ok(v) => v,
            Err(e) => {
                // 先关掉输出管道的读端再关伪控制台：build 26100 之前的系统 conhost 会等自己退出，
                // 管道没人读也没关时可能卡住（Microsoft Learn: ClosePseudoConsole）。
                drop(out_read);
                drop(in_write);
                // SAFETY: hpc 来自成功的 CreatePseudoConsole，只在这里关闭一次。
                unsafe { (api.close)(hpc) };
                return Err(e);
            }
        };
        Ok(Pty {
            api,
            hpc: Mutex::new(Some(hpc)),
            input: File::from(in_write),
            output: File::from(out_read),
            readers: Arc::new(AtomicUsize::new(0)),
            process,
            job,
            pid,
        })
    }

    /// 返回的读者必须一直读到 EOF 或被丢弃：只要还有读者活着，`Pty` 就不会自己去读输出。
    pub fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        let file = self.output.try_clone()?;
        self.readers.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(OutputReader {
            file,
            readers: self.readers.clone(),
        }))
    }

    pub fn writer(&self) -> io::Result<Box<dyn Write + Send>> {
        Ok(Box::new(self.input.try_clone()?))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let size = coord(cols, rows)?;
        let guard = self.hpc.lock().expect("hpc mutex poisoned");
        let Some(hpc) = *guard else { return Ok(()) };
        // SAFETY: hpc 仍在 Mutex 里，说明尚未交给 close_console 关闭。ResizePseudoConsole 只向
        // conhost 的信号管道写一条消息，不会长时间占着锁。
        let hr = unsafe { (self.api.resize)(hpc, size) };
        if hr < 0 {
            return Err(io::Error::other(format!(
                "ResizePseudoConsole failed: 0x{:08x}",
                hr as u32
            )));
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
        // SAFETY: 同上；code 是输出参数。
        if unsafe { GetExitCodeProcess(h, &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        self.close_console();
        Ok(code as i32)
    }

    /// 温和步骤是关闭伪控制台（conhost 向仍连着的进程发 CTRL_CLOSE_EVENT）；
    /// Job 里的进程全部退出就提前返回，宽限期到了还有进程则 TerminateJobObject。
    pub fn kill_tree(&self, grace: Duration) -> io::Result<()> {
        self.close_console();
        let deadline = Instant::now() + grace;
        loop {
            // 查询失败时当作还有进程，走到宽限期结束后的强制结束。
            if matches!(self.active_processes(), Ok(0)) {
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            thread::sleep(left.min(KILL_POLL));
        }
        // SAFETY: Job 句柄在 self 生命周期内有效。
        if unsafe { TerminateJobObject(self.job.as_raw_handle() as HANDLE, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Job 里还没退出的进程数。
    fn active_processes(&self) -> io::Result<u32> {
        // SAFETY: 结构体全零是合法初值。
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        // SAFETY: 指针与长度描述同一个结构体；Job 句柄在 self 生命周期内有效。
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle() as HANDLE,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut c_void,
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    /// 关闭伪控制台，只生效一次，不阻塞调用方，也不在持有 `hpc` 锁时调用 ClosePseudoConsole。
    ///
    /// build 26100 之前的系统 conhost 里 ClosePseudoConsole 会一直等到 conhost 退出，而 conhost
    /// 退出前要把剩余输出写进管道（Microsoft Learn: ClosePseudoConsole）。所以：
    /// - ClosePseudoConsole 放到单独的线程里调用；
    /// - 此刻没有活着的读者时，再起一个线程把输出读到 EOF 并丢弃。有读者时由读者负责读。
    fn close_console(&self) {
        let taken = self.hpc.lock().expect("hpc mutex poisoned").take();
        let Some(hpc) = taken else { return };
        if self.readers.load(Ordering::SeqCst) == 0
            && let Ok(mut output) = self.output.try_clone()
        {
            let drain = move || {
                let _ = io::copy(&mut output, &mut io::sink());
            };
            // 线程起不来时不读：伪控制台最迟在 Pty 被丢弃、输出管道读端关闭后也能结束。
            let _ = thread::Builder::new()
                .name("berth-pty-drain".into())
                .spawn(drain);
        }
        let close = self.api.close;
        // SAFETY: hpc 刚从 Mutex 里取走，别处不会再用；只关闭这一次。
        let closer = move || unsafe { close(hpc) };
        if thread::Builder::new()
            .name("berth-pty-close".into())
            .spawn(closer)
            .is_err()
        {
            // SAFETY: 线程没起来，closer 没有运行过；hpc 仍然只关闭这一次。
            unsafe { close(hpc) };
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.close_console();
    }
}

fn spawn_attached(
    spec: &SpawnSpec,
    program: &Path,
    env: &[u16],
    hpc: HPCON,
    job: &OwnedHandle,
) -> io::Result<(OwnedHandle, u32)> {
    let application = wide(program.as_os_str())?;
    let cwd = wide(spec.cwd.as_os_str())?;
    let mut cmdline = build_command_line(&spec.argv);
    if cmdline.contains(&0) {
        return Err(invalid("argv contains NUL"));
    }
    cmdline.push(0);

    let mut size = 0usize;
    // SAFETY: 第一次调用只查询所需大小，预期返回失败。
    unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size) };
    // 用 usize 数组保证属性表按指针大小对齐。
    let mut buf = vec![0usize; size.div_ceil(size_of::<usize>())];
    let attrs = buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
    // SAFETY: buf 至少有上一步给出的 size 字节。
    if unsafe { InitializeProcThreadAttributeList(attrs, 2, 0, &mut size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let jobs = [job.as_raw_handle() as HANDLE];
    // SAFETY: 伪控制台属性按 ConPTY 文档直接传 HPCON 值；Job 列表传句柄数组指针，jobs 活到
    // DeleteProcThreadAttributeList 之后。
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
    // 设 STARTF_USESTDHANDLES 并让三个标准句柄保持为空：否则本进程的标准句柄被重定向时
    //（持有进程的是 NUL，CI 里测试进程的是管道），系统会把它们复制给子进程，子进程就不接
    // 伪控制台了。Windows Terminal（ConptyConnection.cpp）与 Alacritty（tty/windows/conpty.rs）
    // 都这样做；背景见 microsoft/terminal 的 discussion #15814。
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.lpAttributeList = attrs;
    // SAFETY: 全零是合法初值。
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: 所有指针在调用期间有效，字符串都以 NUL 结尾，cmdline 可写；env 是以两个 NUL 结尾的
    // Unicode 环境块。lpApplicationName 是已解析好的绝对路径，系统不再自己搜索可执行文件。
    // 不继承句柄（伪控制台经属性传入）。
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            cmdline.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            env.as_ptr() as *const c_void,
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
    // SAFETY: 同上；主线程句柄用不到，立即关闭。
    drop(unsafe { OwnedHandle::from_raw_handle(pi.hThread as RawHandle) });
    Ok((process, pi.dwProcessId))
}
```

- [ ] **Step 7: 在本机对 Windows 目标做类型检查与 clippy**

`cargo check` 与 `cargo clippy` 不需要 Windows 链接器，只需要该目标的标准库。

Run:

```bash
rustup target add x86_64-pc-windows-msvc
cargo check -p berth-pty --target x86_64-pc-windows-msvc --all-targets
cargo clippy -p berth-pty --target x86_64-pc-windows-msvc --all-targets -- -D warnings
```

Expected: 两条 cargo 命令都通过，无警告（本计划的代码已用 rustc 1.100.0、windows-sys 0.61.2 这样检查过）。若本机无法安装该 target，跳过此步，以 CI 的 windows 作业为准。这一步只证明类型与签名正确，不证明运行时行为。

- [ ] **Step 8: 写随包 ConPTY 下载脚本**

脚本固定 NuGet 包 `Microsoft.Windows.Console.ConPTY` 的版本与 SHA-256（2026-12-06 从 nuget.org 的 v2、v3 两个地址下载同一版本，哈希一致），哈希不符就报错退出，不解包。包内 `conpty.dll` 在 `runtimes/win-<arch>/native/`，`OpenConsole.exe` 在 `build/native/runtimes/<arch>/`；`conpty.dll` 同时导出 `CreatePseudoConsole` / `ResizePseudoConsole` / `ClosePseudoConsole` 三个名字（已核对导出表）。包的许可证是 MIT。

`-Arch` 必须与 Rust 目标的架构一致：`x86_64-pc-windows-msvc` 用 `x64`，`aarch64-pc-windows-msvc` 用 `arm64`。缺省值取自运行脚本的 PowerShell 进程；在 ARM64 虚拟机里用 x64 工具链时要显式传 `-Arch x64`。换 `-Version` 时必须同时给出对应的 `-Sha256`。脚本用 CRLF 行尾（见 `.editorconfig`）。

`scripts/fetch-conpty.ps1`：

```powershell
param(
    [string]$Version = "1.25.261109001",
    [string]$Sha256 = "3d77f535df848e44225c2a8912ac844fecb23f3057732b639f3034b587496f09",
    [ValidateSet("x64", "arm64")]
    [string]$Arch = $(if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "arm64" } else { "x64" }),
    [string]$Dest = "target/conpty"
)
$ErrorActionPreference = "Stop"
$id = "microsoft.windows.console.conpty"
$tmp = Join-Path ([IO.Path]::GetTempPath()) "berth-conpty-${Version}"
New-Item -ItemType Directory -Force -Path $tmp, $Dest | Out-Null
$Dest = (Resolve-Path -LiteralPath $Dest).Path
$nupkg = Join-Path $tmp "${id}.${Version}.nupkg"
$url = "https://api.nuget.org/v3-flatcontainer/${id}/${Version}/${id}.${Version}.nupkg"
Invoke-WebRequest -Uri $url -OutFile $nupkg -UseBasicParsing
$actual = (Get-FileHash -LiteralPath $nupkg -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $Sha256.ToLowerInvariant()) {
    throw "SHA-256 mismatch for ${nupkg}: expected ${Sha256}, got ${actual}"
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($nupkg)
try {
    $entries = "runtimes/win-${Arch}/native/conpty.dll", "build/native/runtimes/${Arch}/OpenConsole.exe"
    foreach ($name in $entries) {
        $entry = $zip.GetEntry($name)
        if (-not $entry) { throw "${name} not found in ${id} ${Version}" }
        $target = Join-Path $Dest (Split-Path $name -Leaf)
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $target, $true)
    }
}
finally {
    $zip.Dispose()
}
$Dest
```

未在 Windows 上运行过（本机没有 PowerShell），以 CI 的 `Fetch bundled ConPTY` 步骤为准。

- [ ] **Step 9: CI 在 Windows 上先下载 ConPTY**

`.github/workflows/ci.yml` 的 `test` 作业，在 Clippy 步骤之前插入（放在工具链与缓存步骤之后）：

```yaml
      - name: Fetch bundled ConPTY
        if: runner.os == 'Windows'
        shell: pwsh
        run: |
          $dir = ./scripts/fetch-conpty.ps1 -Arch x64 -Dest target/conpty
          "BERTH_CONPTY_DIR=$dir" | Out-File -FilePath $env:GITHUB_ENV -Append
```

`windows-2025` runner 是 x64，测试是 debug 构建，所以 `BERTH_CONPTY_DIR` 生效，后续步骤里的测试走随包 ConPTY。

- [ ] **Step 10: 本机完整检查**

Run: `cargo fmt --all --check && cargo clippy -p berth-pty --all-targets -- -D warnings && cargo test -p berth-pty`
Expected: 格式检查通过，无 clippy 警告；测试全部 PASS，其中 `winspawn.rs` 9 个；`pty_windows.rs` 在非 Windows 平台上整个文件被 `cfg(windows)` 排除（显示 0 个测试）。

- [ ] **Step 11: 提交**

Step 1 加了新依赖，`Cargo.lock` 会变化（多出 `windows-sys` 及其依赖）。CI 用 `--locked`，所以更新后的 `Cargo.lock` 必须在这次提交里一起推送，否则 CI 会在解析依赖时失败，看不到真正的测试结果。

```bash
git add Cargo.toml Cargo.lock crates/berth-pty scripts/fetch-conpty.ps1 .github/workflows/ci.yml
git commit -m "feat(berth-pty): Windows ConPTY 后端与随包 ConPTY"
```

- [ ] **Step 12: 推送，确认 Windows CI 通过**

推送分支，查看 PR 的 `test (windows-2025)` 作业。

Expected（未在 Windows 上运行，以 CI 为准）:
- `Fetch bundled ConPTY` 步骤成功，日志里没有 `SHA-256 mismatch`；
- `winspawn.rs` 9 个测试 PASS；
- `pty_windows.rs` 8 个测试 PASS，其中 `uses_bundled_conpty_when_configured` 确认加载的是随包 ConPTY。

本任务的 Windows 运行时行为都没有在真机上验证过。失败时按下面排查，改动与结论记入 spike-report；不要靠删测试或放宽断言让 CI 变绿：

- `Fetch bundled ConPTY` 失败：`SHA-256 mismatch` 说明下载到的包与固定的不一致，先用另一台机器重新下载核对，不要直接改哈希。`... not found in ...` 说明包内目录结构变了，按实际结构修改脚本里的两个路径。`ExtractToFile` 或 `Get-FileHash` 报错时按报错修脚本，保持「先校验哈希，再只取这两个文件」。
- `uses_bundled_conpty_when_configured` 得到 `System`：`BERTH_CONPTY_DIR` 没有传到测试步骤，或不是绝对路径，或目录里缺文件，或 `-Arch` 与 Rust 目标架构不一致（DLL 加载失败后会退回系统 ConPTY）。
- 等输出的测试超时，`out` 里只有转义序列、没有要找的字符串：子进程没有接到伪控制台。先确认 `STARTF_USESTDHANDLES` 仍在、三个标准句柄为空；再把 `out` 完整打印出来，看命令是否执行。
- `child_environment_is_exactly_spec_env` 里 cmd.exe 启动失败或立刻退出：最小环境里可能还缺 cmd.exe 需要的变量。只往该测试的 `env` 里补变量（例如 `ComSpec`），不要改成合并父进程环境。
- `bare_program_name_is_not_found_without_path` 意外成功：`lpApplicationName` 没有用上解析结果，系统走了自己的搜索顺序。
- `kill_tree_returns_early_once_tree_is_gone` 超过 15 秒：要么关闭伪控制台后进程没有收到或没有响应 `CTRL_CLOSE_EVENT`，要么 Job 的 `ActiveProcesses` 在进程退出后没有归零。在 spike-report 里记下是哪一种；后一种改用 `JobObjectBasicProcessIdList` 查询。
- 不读输出的三个测试（`resize_succeeds` 与两个 `kill_tree_*`）挂起：`close_console` 的两个线程没有按预期工作，检查 `readers` 计数与线程是否启动。CI 作业应设置 `timeout-minutes`，避免挂起的测试占满默认时限。
- windows 作业报 `the lock file needs to be updated but --locked was passed`：提交里缺更新后的 `Cargo.lock`（见 Step 11）。

---

### Task 8: 持有进程、客户端与存活测试

**Files:**
- Create: `crates/berth-pty/src/socket.rs`、`crates/berth-pty/src/holder.rs`、`crates/berth-pty/src/client.rs`、`crates/berth-pty/src/main.rs`
- Modify: `Cargo.toml`、`crates/berth-pty/Cargo.toml`、`crates/berth-pty/src/lib.rs`
- Test: `crates/berth-pty/tests/survival.rs`、`crates/berth-pty/tests/socket.rs`

**Interfaces:**
- Consumes: Task 5 的 `Frame`、`read_frame`、`write_frame`、`negotiate`、协议常量、`SpawnSpec`、`encode_spec`、`decode_spec`；Task 6/7 的 `Pty`；Task 6 的 `crate::sys`（Unix）
- Produces（计划 4 的 `berth-app` 依赖）：
  - `berth_pty::socket`：
    - `default_socket(id: &str) -> io::Result<String>`：Unix 返回 `<目录>/<id>.sock`，Windows 返回管道名 `berth-pty-<id>`
    - `validate_id(id: &str) -> io::Result<()>`：id 必须是 1–64 个 `[A-Za-z0-9_-]`
    - `to_name(socket: &str) -> io::Result<Name<'_>>`（Unix 上先检查路径放得进 `sun_path`，放不下给出带长度的错误）
    - 仅 Unix：`default_dir() -> PathBuf`（Linux 上 `$XDG_RUNTIME_DIR` 指向存在的目录时为 `$XDG_RUNTIME_DIR/berth`，否则为 `<临时目录>/berth-<uid>`）、`socket_in(dir: &Path, id: &str) -> io::Result<String>`。目录不存在时以 0700 创建；已存在时用 `symlink_metadata` 检查——必须是真实目录（不是符号链接）、属于当前用户、组和其他人没有任何权限，否则拒绝（不去改它的权限）
  - `berth_pty::holder`：
    - 常量 `RING_BYTES = 4 MiB`、`STALL_TIMEOUT = 5 s`、`EXIT_LINGER = 600 s`、`INPUT_QUEUE_BYTES = 8 MiB`
    - `HolderOptions { ring_bytes: usize, stall_timeout: Duration, exit_linger: Duration }`（`Default` 为上面的常量；`to_args(&self) -> Vec<OsString>` 只给出与默认值不同的参数）
    - `parse_args(args: impl IntoIterator<Item = OsString>) -> Result<(String, HolderOptions), String>`
    - `start(spec: &SpawnSpec, socket: &str, options: HolderOptions) -> io::Result<Holder>`、`Holder::root_pid(&self) -> u32`、`Holder::serve(self) -> !`
  - 可执行文件 `berth-pty --socket S [--ring-bytes N] [--stall-timeout-ms N] [--exit-linger-ms N]`：启动规格从标准输入读到 EOF（Task 5 的编码）；启动结果在标准输出上报告一行，`ready` 或 `error: <原因>`。三个可选参数只供测试和诊断使用，`spawn_holder` 不传
  - `berth_pty::client` 的公开接口如下（签名与 `client.rs` 逐字一致）。

    ```rust
    pub struct HolderInfo {
        pub version: u16,
        pub root_pid: u32,
        pub cols: u16,
        pub rows: u16,
        pub output_start: u64,
        pub history_end: u64,
        pub exited: Option<i32>,
    }

    pub enum HolderEvent {
        Output { offset: u64, bytes: Vec<u8> },
        Exited(i32),
        Error { code: u16, message: String },
        Detached,
    }

    impl PtyHolder {
        pub fn connect(socket: &str, resume_from: u64) -> Result<PtyHolder, ProtocolError>;
        pub fn connect_with_retry(socket: &str, resume_from: u64, timeout: Duration) -> Result<PtyHolder, ProtocolError>;
        pub fn info(&self) -> HolderInfo;
        pub fn root_pid(&self) -> u32;
        pub fn split(self) -> (HolderOutput, HolderInput);
    }

    impl HolderOutput {
        pub fn recv(&mut self) -> Result<HolderEvent, ProtocolError>;
    }

    impl HolderInput {
        pub fn send_input(&mut self, bytes: &[u8]) -> io::Result<()>;
        pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()>;
        pub fn kill_tree(&mut self, grace: Duration) -> io::Result<()>;
    }

    pub struct SpawnedHolder {
        pub child: std::process::Child,
        pub job_breakaway: bool,
    }

    impl SpawnedHolder {
        pub fn pid(&self) -> u32;
        pub fn detach(self);
    }

    pub fn spawn_holder(exe: &Path, spec: &SpawnSpec, socket: &str) -> io::Result<SpawnedHolder>;
    pub fn spawn_holder_with(
        exe: &Path,
        spec: &SpawnSpec,
        socket: &str,
        options: &HolderOptions,
    ) -> io::Result<SpawnedHolder>;
    ```

- 持有进程的行为（计划 4 与 spike-report 引用）：
  - **输出不丢、不卡死**：PTY 读线程把输出追加进有界的环形缓冲（默认 4 MiB，ADR-0009），每个字节有自根进程启动起的绝对偏移。没有客户端时缓冲自由滚动（最旧的被覆盖），程序从不因为没人看而被卡住。有客户端在正常接收时，还没发给它的字节不会被覆盖——缓冲写满后读线程等待，压力经 PTY 传给程序，所以 `cat 大文件` 不会变成一串缺口。客户端有数据待收却超过 `stall_timeout`（默认 5 s）没有任何进展时被断开，缓冲恢复自由滚动
  - **第一次连接之前的输出**留在缓冲里，连接时用 `RESUME_OLDEST` 就能拿到（首个 prompt 不再丢失）
  - **重放边界**：`HolderInfo::history_end` 是连上那一刻缓冲的结尾。偏移小于它的输出是历史，消费方重放这部分时不得把终端查询（DA、DSR、OSC 查询等）的应答写回 PTY；重连时把上次收到的最后一个字节之后的偏移传给 `resume_from`，持有进程正好补上缺的字节；落后到缓冲之外时从 `output_start` 继续，客户端从偏移的跳变看出缺口
  - **同一时间一个客户端，后来者取代先来者**：每条连接在持有进程里有自己的握手线程，不发 ClientHello 的连接挡不住别人；完成握手的新客户端立即取代旧客户端，旧客户端收到 `Detached`（尽力而为）后连接关闭，它之后发来的帧不再执行
  - **输入不阻塞控制帧**：Input 进一个按字节计的队列（上限 8 MiB），由单独的线程写进 PTY；程序不读输入时只有那个线程被卡住，Resize / Kill / Bye 照常处理。队列写满时客户端收到 `Error { code: INPUT_OVERFLOW }` 并被断开，程序不受影响。客户端把任意长度的输入分成不超过 `MAX_CHUNK` 的帧
  - **Kill** 在单独的线程里执行，不占读帧的循环；之后再来一个宽限期更短的 Kill 会提前强制结束
  - **退出**：根进程退出后，缓冲里的输出全部发完才发 `Exited`，然后持有进程删除套接字文件并退出。根进程退出时没有客户端，持有进程最多保留输出和退出码 `exit_linger`（默认 10 分钟）等客户端来取，到时删除套接字文件并退出
  - **启动**：先监听套接字、再启动根进程。套接字路径已存在时不盲目删除：有进程在监听就报错，是没人监听的套接字文件（上一个持有进程被强杀留下的）才删掉重建，是别的文件就报错。任何一步失败都不留下套接字文件和进程。持有进程启动根进程后把自己的工作目录换到 `/`（Windows：临时目录），不占着调用方的目录
  - **`spawn_holder` 报告真实的启动错误**：持有进程的标准输入是管道（传规格），标准输出是管道（一行状态），标准错误丢弃。返回 `Ok` 时套接字已经在监听、根进程已经启动，紧接着 `connect` 不需要重试；失败时返回的错误带着持有进程报告的原因（套接字被占用、命令不存在、工作目录不存在……）。`connect_with_retry` 只在「套接字还不存在 / 没有进程监听」时重试，版本不合等错误立即返回
  - `spawn_holder` 仍以脱离会话的方式启动持有进程（Unix：`setsid`，并把从调用方继承来的多余描述符标成 close-on-exec）。Windows：`DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`，并先尝试 `CREATE_BREAKAWAY_FROM_JOB`，被拒绝（调用方所在的 Job 不允许脱离）时退回到不脱离，结果记在 `SpawnedHolder::job_breakaway` 里供 spike-report 使用
  - 阻塞行为：客户端的调用都是阻塞 IO。`connect` 等到 Hello（正常情况下立即返回）；`recv` 等到下一个事件；`send_input` / `resize` / `kill_tree` 只在本机套接字缓冲写满时短暂等待；丢弃 `HolderInput` 时发送 `Bye`
- 与 docs/03 第 4 节、ADR-0009 的差异（由 spike-report 决定 S1 冻结的形态）：
  - P0a 为同步 API（无 tokio）；读写拆成 `HolderOutput` / `HolderInput` 两个句柄供不同线程使用（共享同一个 `Arc<Stream>`；interprocess 2.4 已废弃 `Stream::split`），输出是带偏移的事件而不是 `AsyncRead` 字节流；S1 加异步适配
  - `spawn_holder(exe, spec, socket) -> io::Result<SpawnedHolder>` 只启动持有进程，返回的是进程句柄而不是 `Box<dyn PtyHolder>`；连接是单独的一步 `PtyHolder::connect`
  - 没有 `wait()`：退出码以 `HolderEvent::Exited(i32)` 到达，连接时已退出则同时出现在 `HolderInfo::exited`；Unix 上被信号杀死时为 128 + 信号号，不是 `ExitStatus`
  - 没有 `replay_buffer()`：重放通过连接时的 `resume_from` 完成，重放的字节与新输出走同一个 `Output` 事件流
  - 没有 `reconnect_holders(dir)`：S1 的 daemon 扫描 `default_dir()` 下的 `*.sock` 并逐个 `connect`（没人监听的文件会得到 `ConnectionRefused`）；Hello 里还没有 pane 身份
  - 协议没有通用的信号帧（ADR-0009 列了「信号」），只有 `Kill { grace_ms }`
  - 持有进程不是完整的回收锚点：`Exited` 交出后它就退出，此时若还有后代进程活着（开了作业控制的后台作业、另立会话的进程），它们不再有人管——留到 S1 的 `ProcessReaper`（docs/03 第 5 节）
  - Linux 套接字目录按 docs/03 第 6 节用 `$XDG_RUNTIME_DIR`；没有它时退回 `<临时目录>/berth-<uid>`
- 未实现 / 留到 S1：
  - 对端 uid 校验（Unix）与 Named Pipe DACL（Windows）。**interprocess 默认创建的 Named Pipe 允许本机其他用户读取（审计发现）；这一项必须在任何对外发布之前修掉**
  - 持有进程没有装信号处理：被 SIGTERM / SIGKILL 结束时不删除套接字文件，文件由下一个用同一路径启动的持有进程回收
  - 两个持有进程同时用同一个残留的套接字路径启动时，「探测—删除—监听」之间有一个很小的竞争窗口（pane id 不重复时不会发生）
  - Windows 的 Named Pipe 没有读写超时，也不能单方面关闭连接的一个方向：握手超时在 Windows 上不生效；被断开的客户端的连接要等它自己关闭才释放（每个这样的客户端占用持有进程的两个线程）
  - `spawn_holder` 等待状态行没有超时
  - Windows 上的 `spawn_holder`、`holder.rs`、`socket.rs` 以及本 Task 的测试只在 `x86_64-pc-windows-msvc` 上做了类型检查，**未在 Windows 上运行**

- [ ] **Step 1: 加依赖、声明模块**

根 `Cargo.toml` 的 `[workspace.dependencies]` 末尾追加：

```toml
interprocess = "2.4.11"
```

在 `crates/berth-pty/Cargo.toml` 末尾追加：

```toml

[dependencies.interprocess]
workspace = true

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
#[cfg(unix)]
mod sys;
```

- [ ] **Step 2: 写失败的测试**

`survival.rs` 里的每个测试用 `TestHolder` 启动持有进程：它在测试结束（包括断言失败）时强杀持有进程并删掉套接字文件；套接字 id 由进程号和序号组成，互不重复。标记用算出来的 6 位数（例如 `echo $((123456+111111))` → `234567`），不会出现在命令的回显或 shell 的启动横幅里。

`crates/berth-pty/tests/survival.rs`：

```rust
use berth_pty::client::{
    HolderEvent, HolderInfo, HolderInput, PtyHolder, SpawnedHolder, spawn_holder_with,
};
use berth_pty::holder::HolderOptions;
use berth_pty::protocol::{
    Frame, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, ProtocolError, RESUME_LIVE, RESUME_OLDEST,
    error_code, read_frame, write_frame,
};
use berth_pty::socket::{default_socket, to_name};
use berth_pty::spawn::SpawnSpec;
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Stream};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);

// 用算出来的 6 位数当标记：它不会出现在命令的回显里，也不会出现在 shell 的启动横幅里。
#[cfg(unix)]
const FIRST: (&[u8], &str) = (b"echo $((123456+111111))\r", "234567");
#[cfg(windows)]
const FIRST: (&[u8], &str) = (b"set /a 123456+111111\r", "234567");

#[cfg(unix)]
const SECOND: (&[u8], &str) = (b"echo $((222222+123456))\r", "345678");
#[cfg(windows)]
const SECOND: (&[u8], &str) = (b"set /a 222222+123456\r", "345678");

/// 等大约一秒再输出标记的命令（在交互式 shell 里输入）。
#[cfg(unix)]
const DELAYED: (&[u8], &str) = (b"sleep 1; echo $((333333+123456))\r", "456789");
#[cfg(windows)]
const DELAYED: (&[u8], &str) = (
    b"ping -n 2 127.0.0.1 >nul & set /a 333333+123456\r",
    "456789",
);

fn holder_exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_berth-pty"))
}

/// 每个测试一个不重复的套接字 id（进程号 + 序号）。
fn unique_socket(tag: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    default_socket(&format!("t{}-{n}-{tag}", std::process::id())).unwrap()
}

fn spec(argv: &[&str]) -> SpawnSpec {
    SpawnSpec {
        argv: argv.iter().map(OsString::from).collect(),
        cwd: std::env::temp_dir(),
        env: SpawnSpec::current_env(),
        cols: 80,
        rows: 24,
    }
}

/// 交互式 shell。
fn shell() -> SpawnSpec {
    if cfg!(windows) {
        spec(&["cmd.exe"])
    } else {
        spec(&["/bin/sh"])
    }
}

/// 非交互地运行一段脚本。
fn script(text: &str) -> SpawnSpec {
    if cfg!(windows) {
        spec(&["cmd.exe", "/c", text])
    } else {
        spec(&["/bin/sh", "-c", text])
    }
}

fn kill_pid(pid: u32) {
    #[cfg(unix)]
    if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output();
}

/// 测试结束（包括断言失败）时强杀持有进程，并删掉它来不及删除的套接字文件。
struct TestHolder {
    socket: String,
    pid: u32,
    child: Option<Child>,
}

impl TestHolder {
    fn start(spec: &SpawnSpec, tag: &str) -> TestHolder {
        TestHolder::start_with(spec, tag, &HolderOptions::default())
    }

    fn start_with(spec: &SpawnSpec, tag: &str, options: &HolderOptions) -> TestHolder {
        let socket = unique_socket(tag);
        let SpawnedHolder { child, .. } =
            spawn_holder_with(holder_exe(), spec, &socket, options).unwrap();
        TestHolder {
            socket,
            pid: child.id(),
            child: Some(child),
        }
    }

    /// 持有进程是由别的进程启动的：只知道它的 pid。
    fn adopt(socket: String, pid: u32) -> TestHolder {
        TestHolder {
            socket,
            pid,
            child: None,
        }
    }

    fn attach(&self, resume_from: u64) -> Session {
        Session::new(PtyHolder::connect(&self.socket, resume_from).unwrap())
    }

    /// 等持有进程自己退出。
    fn wait_gone(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let child = self
            .child
            .as_mut()
            .expect("holder was not started by this test");
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn socket_file_exists(&self) -> bool {
        cfg!(unix) && Path::new(&self.socket).exists()
    }
}

impl Drop for TestHolder {
    fn drop(&mut self) {
        match self.child.as_mut() {
            Some(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            None => kill_pid(self.pid),
        }
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// 一条连接：后台线程收事件，测试线程按需等待。
struct Session {
    info: HolderInfo,
    input: HolderInput,
    events: Receiver<HolderEvent>,
    /// 收到的输出字节（按到达顺序拼接）。
    bytes: Vec<u8>,
    /// 第一个 Output 事件的偏移。
    first_offset: Option<u64>,
    /// 最后一个 Output 事件结尾之后的偏移。
    next_offset: u64,
    /// 偏移不连续的次数。
    gaps: u32,
    /// 等输出时顺带收到的其他事件。
    others: VecDeque<HolderEvent>,
}

impl Session {
    fn new(client: PtyHolder) -> Session {
        let info = client.info();
        let (mut output, input) = client.split();
        let (tx, events) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(event) = output.recv() {
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        Session {
            info,
            input,
            events,
            bytes: Vec::new(),
            first_offset: None,
            next_offset: 0,
            gaps: 0,
            others: VecDeque::new(),
        }
    }

    /// 收一个事件：Output 记入 `bytes`，其他事件放进 `others`。超时或连接结束返回 false。
    fn step(&mut self, deadline: Instant) -> bool {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        match self.events.recv_timeout(left) {
            Ok(HolderEvent::Output { offset, bytes }) => {
                if self.first_offset.is_none() {
                    self.first_offset = Some(offset);
                } else if offset != self.next_offset {
                    self.gaps += 1;
                }
                self.next_offset = offset + bytes.len() as u64;
                self.bytes.extend(bytes);
                true
            }
            Ok(other) => {
                self.others.push_back(other);
                true
            }
            Err(_) => false,
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    /// 等输出里出现 `needle`。
    fn wait_for(&mut self, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let needle = needle.as_bytes();
        let mut from = 0;
        loop {
            if self.bytes[from..]
                .windows(needle.len())
                .any(|w| w == needle)
            {
                return true;
            }
            from = self.bytes.len().saturating_sub(needle.len());
            if !self.step(deadline) {
                return false;
            }
        }
    }

    /// 等下一个不是 Output 的事件。
    fn wait_event(&mut self, timeout: Duration) -> Option<HolderEvent> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(event) = self.others.pop_front() {
                return Some(event);
            }
            if !self.step(deadline) {
                return None;
            }
        }
    }

    fn wait_exit(&mut self, timeout: Duration) -> Option<i32> {
        match self.wait_event(timeout) {
            Some(HolderEvent::Exited(code)) => Some(code),
            _ => None,
        }
    }

    fn run(&mut self, command: (&[u8], &str)) {
        self.input.send_input(command.0).unwrap();
        assert!(
            self.wait_for(command.1, WAIT),
            "no {:?} in {:?}",
            command.1,
            self.text()
        );
    }
}

#[test]
fn shell_survives_client_disconnect_and_reconnect() {
    let mut holder = TestHolder::start(&shell(), "survive");
    {
        let mut session = holder.attach(RESUME_OLDEST);
        assert!(session.info.root_pid > 0);
        assert_eq!((session.info.cols, session.info.rows), (80, 24));
        assert_eq!(session.info.exited, None);
        session.run(FIRST);
    }
    {
        let mut session = holder.attach(RESUME_LIVE);
        session.input.resize(100, 30).unwrap();
        session.run(SECOND);
        session.input.send_input(b"exit\r").unwrap();
        assert_eq!(session.wait_exit(WAIT), Some(0));
    }
    assert!(
        holder.wait_gone(WAIT),
        "holder did not exit after delivering the exit code"
    );
    assert!(
        !holder.socket_file_exists(),
        "holder left its socket file behind"
    );
}

#[test]
fn resize_is_reported_to_the_next_client() {
    let holder = TestHolder::start(&shell(), "size");
    {
        let mut session = holder.attach(RESUME_LIVE);
        session.input.resize(132, 43).unwrap();
        session.run(FIRST);
    }
    let session = holder.attach(RESUME_LIVE);
    assert_eq!((session.info.cols, session.info.rows), (132, 43));
}

#[test]
fn output_produced_before_the_first_attach_is_delivered() {
    let text = if cfg!(windows) {
        "echo early-marker-771 & ping -n 30 127.0.0.1 >nul"
    } else {
        "echo early-marker-771; sleep 30"
    };
    let holder = TestHolder::start(&script(text), "early");
    // 故意晚一点再连：输出早就产生了。
    thread::sleep(Duration::from_millis(500));
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.info.history_end > 0, "{:?}", session.info);
    assert!(
        session.wait_for("early-marker-771", WAIT),
        "{:?}",
        session.text()
    );
    assert_eq!(session.first_offset, Some(0));
}

#[test]
fn reconnect_replays_exactly_the_missing_bytes() {
    let holder = TestHolder::start(&shell(), "resume");
    let (seen, resume_at) = {
        let mut session = holder.attach(RESUME_OLDEST);
        session.run(FIRST);
        assert_eq!(session.gaps, 0);
        // 这条命令大约一秒后才输出，那时已经没有客户端了。
        session.input.send_input(DELAYED.0).unwrap();
        (session.bytes.clone(), session.next_offset)
    };
    thread::sleep(Duration::from_millis(1500));

    // 从上次收到的位置继续：第一帧正好接上，标记在重放的字节里。
    let mut session = holder.attach(resume_at);
    assert!(
        session.info.history_end > resume_at,
        "{:?} vs {resume_at}",
        session.info
    );
    assert!(session.wait_for(DELAYED.1, WAIT), "{:?}", session.text());
    assert_eq!(session.first_offset, Some(resume_at));
    assert_eq!(session.gaps, 0);
    let missed = session.bytes.clone();
    drop(session);

    // 从头重放：先是上次看到过的字节，紧接着是错过的字节。
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for(DELAYED.1, WAIT), "{:?}", session.text());
    assert_eq!(session.first_offset, Some(0));
    assert!(session.bytes.len() > seen.len());
    let mut expected = seen;
    expected.extend(missed);
    let common = expected.len().min(session.bytes.len());
    assert!(
        session.bytes[..common] == expected[..common],
        "replay differs from what was seen live"
    );

    // 只要新输出：历史一个字节都不重放。
    let mut session = holder.attach(RESUME_LIVE);
    let boundary = session.info.history_end;
    session.run(SECOND);
    assert_eq!(session.first_offset, Some(boundary));
    assert!(!session.text().contains(FIRST.1), "{:?}", session.text());
}

/// 不是独立的测试：`client_process_death_does_not_kill_the_shell` 把本测试程序再运行一遍并只跑这个
/// 函数，让它充当「启动了持有进程、随后被强杀的客户端进程」。平时直接返回。
#[test]
fn helper_client_process() {
    let Ok(socket) = std::env::var("BERTH_TEST_HELPER_SOCKET") else {
        return;
    };
    let spawned =
        spawn_holder_with(holder_exe(), &shell(), &socket, &HolderOptions::default()).unwrap();
    let mut session = Session::new(PtyHolder::connect(&socket, RESUME_OLDEST).unwrap());
    session.run(FIRST);
    println!("helper-ready holder_pid={}", spawned.pid());
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

#[test]
fn client_process_death_does_not_kill_the_shell() {
    let socket = unique_socket("death");
    let mut helper = Command::new(std::env::current_exe().unwrap())
        .args([
            "helper_client_process",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("BERTH_TEST_HELPER_SOCKET", &socket)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // 等客户端进程报告它已经连上并跑完了第一条命令。
    let mut lines = BufReader::new(helper.stdout.take().unwrap()).lines();
    let holder_pid = lines.find_map(|line| {
        let line = line.ok()?;
        line.split("helper-ready holder_pid=")
            .nth(1)?
            .trim()
            .parse::<u32>()
            .ok()
    });
    // 强杀客户端进程（Unix：SIGKILL；Windows：TerminateProcess）。
    helper.kill().unwrap();
    helper.wait().unwrap();
    let holder = TestHolder::adopt(
        socket,
        holder_pid.expect("the client process never became ready"),
    );

    let mut session = holder.attach(RESUME_OLDEST);
    assert_eq!(session.info.exited, None);
    assert!(
        session.wait_for(FIRST.1, WAIT),
        "history lost: {:?}",
        session.text()
    );
    session.run(SECOND);
    session.input.send_input(b"exit\r").unwrap();
    assert_eq!(session.wait_exit(WAIT), Some(0));
}

#[test]
fn newer_client_takes_over_and_the_old_one_is_told() {
    let holder = TestHolder::start(&shell(), "takeover");
    let mut old = holder.attach(RESUME_LIVE);
    old.run(FIRST);
    let mut new = holder.attach(RESUME_LIVE);
    assert_eq!(old.wait_event(WAIT), Some(HolderEvent::Detached));
    new.run(SECOND);
    // 被取代的客户端再发输入也不会被执行。
    let _ = old.input.send_input(b"exit\r");
    new.run(FIRST);
}

#[test]
fn exit_code_and_output_wait_for_a_late_client() {
    let text = if cfg!(windows) {
        "echo last-words-642 & exit 7"
    } else {
        "echo last-words-642; exit 7"
    };
    let mut holder = TestHolder::start(&script(text), "late");
    // 根进程早就退出了，持有进程还留着输出和退出码。
    thread::sleep(Duration::from_millis(1000));
    let mut session = holder.attach(RESUME_OLDEST);
    assert_eq!(session.info.exited, Some(7));
    assert_eq!(session.wait_exit(WAIT), Some(7));
    assert!(
        session.text().contains("last-words-642"),
        "{:?}",
        session.text()
    );
    assert!(
        holder.wait_gone(WAIT),
        "holder did not exit after delivering the exit code"
    );
    assert!(
        !holder.socket_file_exists(),
        "holder left its socket file behind"
    );
}

#[test]
fn holder_exits_when_nobody_collects_the_exit_code() {
    let options = HolderOptions {
        exit_linger: Duration::from_millis(300),
        ..HolderOptions::default()
    };
    let mut holder = TestHolder::start_with(&script("exit 3"), "linger", &options);
    assert!(holder.wait_gone(WAIT), "holder lingered past exit_linger");
    assert!(
        !holder.socket_file_exists(),
        "holder left its socket file behind"
    );
}

#[test]
fn spawn_failure_reports_the_real_reason() {
    let options = HolderOptions::default();

    let socket = unique_socket("badcmd");
    let bad_command = spec(&["/nonexistent-dir/berth-no-such-program"]);
    let err = spawn_holder_with(holder_exe(), &bad_command, &socket, &options)
        .err()
        .expect("spawn succeeded");
    assert!(err.to_string().contains("berth-no-such-program"), "{err}");
    assert!(
        !cfg!(unix) || !Path::new(&socket).exists(),
        "socket file left behind"
    );

    let socket = unique_socket("badcwd");
    let mut bad_cwd = shell();
    bad_cwd.cwd = std::env::temp_dir().join("berth-no-such-dir-931");
    let err = spawn_holder_with(holder_exe(), &bad_cwd, &socket, &options)
        .err()
        .expect("spawn succeeded");
    assert!(err.to_string().contains("berth-no-such-dir-931"), "{err}");
    assert!(
        !cfg!(unix) || !Path::new(&socket).exists(),
        "socket file left behind"
    );
}

#[test]
fn second_holder_on_a_live_socket_is_refused() {
    let holder = TestHolder::start(&shell(), "live");
    let err = spawn_holder_with(
        holder_exe(),
        &shell(),
        &holder.socket,
        &HolderOptions::default(),
    )
    .err()
    .expect("a second holder started on the same socket");
    assert!(err.to_string().contains("berth-pty:"), "{err}");
    assert!(
        !cfg!(unix) || err.to_string().contains("already listening"),
        "{err}"
    );
    // 第一个持有进程不受影响。
    let mut session = holder.attach(RESUME_LIVE);
    session.run(FIRST);
}

#[cfg(unix)]
#[test]
fn stale_socket_file_is_reclaimed_but_other_files_are_not_touched() {
    // 监听后直接丢弃 std 的 UnixListener：套接字文件留在原地，没有进程监听。
    let socket = unique_socket("stale");
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(Path::new(&socket).exists());
    let SpawnedHolder { child, .. } =
        spawn_holder_with(holder_exe(), &shell(), &socket, &HolderOptions::default()).unwrap();
    let holder = TestHolder {
        socket,
        pid: child.id(),
        child: Some(child),
    };
    holder.attach(RESUME_LIVE).run(FIRST);

    // 路径上是普通文件：拒绝启动，文件原样保留。
    let path = unique_socket("file");
    std::fs::write(&path, "precious").unwrap();
    let err = spawn_holder_with(holder_exe(), &shell(), &path, &HolderOptions::default())
        .err()
        .expect("started");
    assert!(err.to_string().contains("not a socket"), "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "precious");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn holder_arguments_roundtrip() {
    use berth_pty::holder::parse_args;
    let custom = HolderOptions {
        ring_bytes: 123_456,
        stall_timeout: Duration::from_millis(1500),
        exit_linger: Duration::from_millis(250),
    };
    let mut args: Vec<OsString> = vec!["--socket".into(), "the-socket".into()];
    assert_eq!(
        parse_args(args.clone()).unwrap(),
        ("the-socket".to_string(), HolderOptions::default())
    );
    assert!(HolderOptions::default().to_args().is_empty());
    args.extend(custom.to_args());
    assert_eq!(
        parse_args(args).unwrap(),
        ("the-socket".to_string(), custom)
    );
    assert!(parse_args(Vec::new()).unwrap_err().contains("--socket"));
    assert!(
        parse_args(vec!["--cwd".into(), "/".into()])
            .unwrap_err()
            .contains("unknown argument")
    );
    assert!(
        parse_args(vec!["--socket".into()])
            .unwrap_err()
            .contains("missing value")
    );
}

/// 直接用协议帧与持有进程对话的连接。
fn raw_connect(socket: &str) -> Stream {
    Stream::connect(to_name(socket).unwrap()).unwrap()
}

#[test]
fn holder_refuses_versions_it_does_not_speak() {
    let holder = TestHolder::start(&shell(), "version");
    let stream = raw_connect(&holder.socket);
    let hello = Frame::ClientHello {
        min_version: PROTOCOL_VERSION + 1,
        max_version: PROTOCOL_VERSION + 9,
        resume_from: 0,
    };
    write_frame(&mut &stream, &hello).unwrap();
    assert_eq!(
        read_frame(&mut &stream).unwrap(),
        Frame::Refused {
            min_version: MIN_PROTOCOL_VERSION,
            max_version: PROTOCOL_VERSION
        }
    );
    assert!(
        read_frame(&mut &stream).is_err(),
        "connection stayed open after Refused"
    );

    // 第一帧不是 ClientHello：报错后关闭。
    let stream = raw_connect(&holder.socket);
    write_frame(&mut &stream, &Frame::Input(b"exit\r".to_vec())).unwrap();
    assert!(matches!(
        read_frame(&mut &stream).unwrap(),
        Frame::Error { code, .. } if code == error_code::HANDSHAKE
    ));

    // 这些失败的连接都不影响正常的客户端。
    holder.attach(RESUME_LIVE).run(FIRST);
}

#[test]
fn silent_connection_does_not_block_other_clients() {
    let holder = TestHolder::start(&shell(), "silent");
    // 连上之后什么都不发，也不关闭。
    let silent = raw_connect(&holder.socket);
    let mut session = holder.attach(RESUME_LIVE);
    session.run(FIRST);
    // 没握手的连接取代不了任何人。
    let _second_silent = raw_connect(&holder.socket);
    session.run(SECOND);
    drop(silent);
}

#[test]
fn client_maps_refusal_to_a_version_error() {
    // 一个只会拒绝的假持有进程。
    let socket = unique_socket("refuse");
    let listener = ListenerOptions::new()
        .name(to_name(&socket).unwrap())
        .create_sync()
        .unwrap();
    let server = thread::spawn(move || {
        let stream = listener.accept().unwrap();
        assert!(matches!(
            read_frame(&mut &stream).unwrap(),
            Frame::ClientHello { .. }
        ));
        write_frame(
            &mut &stream,
            &Frame::Refused {
                min_version: 5,
                max_version: 6,
            },
        )
        .unwrap();
    });
    let started = Instant::now();
    let result = PtyHolder::connect_with_retry(&socket, RESUME_OLDEST, WAIT);
    assert!(
        matches!(result, Err(ProtocolError::Version { min: 5, max: 6 })),
        "{:?}",
        result.err()
    );
    assert!(
        started.elapsed() < WAIT / 2,
        "a version mismatch must not be retried"
    );
    server.join().unwrap();
}

#[test]
fn unknown_frames_are_skipped_by_both_sides() {
    let holder = TestHolder::start(&shell(), "unknown");
    let stream = raw_connect(&holder.socket);
    let hello = Frame::ClientHello {
        min_version: MIN_PROTOCOL_VERSION,
        max_version: PROTOCOL_VERSION,
        resume_from: RESUME_LIVE,
    };
    write_frame(&mut &stream, &hello).unwrap();
    assert!(matches!(
        read_frame(&mut &stream).unwrap(),
        Frame::Hello { .. }
    ));
    // 持有进程跳过它不认识的帧，后面的输入照常执行。
    write_frame(&mut &stream, &Frame::Unknown(0x7e)).unwrap();
    write_frame(&mut &stream, &Frame::Input(FIRST.0.to_vec())).unwrap();
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains(FIRST.1) {
        assert!(
            Instant::now() < deadline,
            "{:?}",
            String::from_utf8_lossy(&seen)
        );
        if let Frame::Output { bytes, .. } = read_frame(&mut &stream).unwrap() {
            seen.extend(bytes);
        }
    }

    // 客户端跳过它不认识的帧：假持有进程在 Hello 前后各塞一个。
    let socket = unique_socket("fake");
    let listener = ListenerOptions::new()
        .name(to_name(&socket).unwrap())
        .create_sync()
        .unwrap();
    let server = thread::spawn(move || {
        let stream = listener.accept().unwrap();
        read_frame(&mut &stream).unwrap();
        let hello = Frame::Hello {
            version: PROTOCOL_VERSION,
            root_pid: 1,
            cols: 80,
            rows: 24,
            output_start: 0,
            output_end: 0,
            exited: None,
        };
        for frame in [
            Frame::Unknown(0xf1),
            hello,
            Frame::Unknown(0xf2),
            Frame::Exited { code: 9 },
        ] {
            write_frame(&mut &stream, &frame).unwrap();
        }
    });
    let mut session = Session::new(PtyHolder::connect(&socket, RESUME_OLDEST).unwrap());
    assert_eq!(session.wait_exit(WAIT), Some(9));
    server.join().unwrap();
}

/// 把终端切到 raw 模式、从不读取输入的程序：窗口大小变化时打印新的大小。
#[cfg(unix)]
const DEAF: &str =
    "stty raw -echo; trap 'stty size' WINCH; echo armed; while :; do sleep 0.2; done";

#[cfg(unix)]
#[test]
fn input_to_a_program_that_never_reads_does_not_block_resize_or_kill() {
    let holder = TestHolder::start(&script(DEAF), "deaf");
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for("armed", WAIT));
    // 远超 PTY 输入缓冲的输入：持有进程只有 PTY 写线程会被卡住。
    session.input.send_input(&vec![b'x'; 300_000]).unwrap();
    session.input.resize(100, 30).unwrap();
    assert!(
        session.wait_for("30 100", WAIT),
        "resize was not applied: {:?}",
        session.text()
    );
    session.input.kill_tree(Duration::from_millis(200)).unwrap();
    assert!(session.wait_exit(WAIT).is_some(), "kill was not applied");
}

#[cfg(unix)]
#[test]
fn input_overflow_is_reported_and_the_program_survives() {
    let holder = TestHolder::start(&script(DEAF), "overflow");
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for("armed", WAIT));
    // 程序不读输入，输入在持有进程里积压，超过上限后这个客户端被断开。
    let _ = session.input.send_input(&vec![
        b'x';
        berth_pty::holder::INPUT_QUEUE_BYTES + (1 << 20)
    ]);
    match session.wait_event(WAIT) {
        Some(HolderEvent::Error { code, .. }) => assert_eq!(code, error_code::INPUT_OVERFLOW),
        other => panic!("expected an input overflow error, got {other:?}"),
    }
    // 程序还活着，新的客户端照常工作。
    let mut session = holder.attach(RESUME_LIVE);
    assert_eq!(session.info.exited, None);
    session.input.resize(100, 30).unwrap();
    assert!(session.wait_for("30 100", WAIT), "{:?}", session.text());
}

#[cfg(unix)]
#[test]
fn large_input_arrives_intact() {
    const LEN: usize = 1_500_000;
    let file = std::env::temp_dir().join(format!("berth-large-input-{}", std::process::id()));
    let text = format!(
        "stty raw -echo; echo armed; head -c {LEN} > '{}'; echo stored-$((600000+54321))",
        file.display()
    );
    let holder = TestHolder::start(&script(&text), "large");
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for("armed", WAIT));
    let payload: Vec<u8> = (0..LEN)
        .map(|i| b"0123456789abcdefghijklmnopqrstuvwxyz"[i % 36])
        .collect();
    session.input.send_input(&payload).unwrap();
    let stored = session.wait_for("stored-654321", Duration::from_secs(120));
    let received = std::fs::read(&file).unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    assert!(
        stored,
        "the program never received all the input ({} of {LEN} bytes)",
        received.len()
    );
    assert!(
        received == payload,
        "input was altered on the way ({} of {LEN} bytes)",
        received.len()
    );
}

#[cfg(unix)]
#[test]
fn attached_client_receives_large_output_without_gaps() {
    // 环形缓冲只有 64 KiB，输出约 2.3 MB：客户端在正常接收时，持有进程宁可让程序等，也不覆盖没发出去的字节。
    let options = HolderOptions {
        ring_bytes: 64 * 1024,
        ..HolderOptions::default()
    };
    let holder = TestHolder::start_with(
        &script("seq 1 300000; echo end-$((500000+66666))"),
        "nogap",
        &options,
    );
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(
        session.wait_for("end-566666", Duration::from_secs(120)),
        "output never completed"
    );
    assert_eq!(session.first_offset, Some(0));
    assert_eq!(session.gaps, 0);
    let text = session.text();
    let numbers: Vec<&str> = text.split_whitespace().collect();
    assert_eq!(numbers.len(), 300_001);
    assert!(
        numbers
            .iter()
            .take(300_000)
            .enumerate()
            .all(|(i, n)| n.parse() == Ok(i + 1)),
        "lines are missing"
    );
}

#[cfg(unix)]
#[test]
fn stalled_client_is_detached_and_the_program_keeps_running() {
    let options = HolderOptions {
        ring_bytes: 64 * 1024,
        stall_timeout: Duration::from_millis(1000),
        ..HolderOptions::default()
    };
    let holder = TestHolder::start_with(&shell(), "stall", &options);
    // 第一个客户端连上后一直不读。
    let stuck = PtyHolder::connect(&holder.socket, RESUME_LIVE).unwrap();
    let (mut stuck_output, mut stuck_input) = stuck.split();
    // 输出（约 1.49 MB）远大于环形缓冲加套接字缓冲：没人收的话，程序会一直卡在写终端上，
    // 走不到 touch。停滞超时过后持有进程不再等这个客户端，程序才能跑完。
    let done = std::env::temp_dir().join(format!("berth-stall-done-{}", std::process::id()));
    let _ = std::fs::remove_file(&done);
    let command = format!(
        "seq 1 200000; touch '{}'; echo end-$((500000+55555))\r",
        done.display()
    );
    stuck_input.send_input(command.as_bytes()).unwrap();
    let deadline = Instant::now() + WAIT;
    while !done.exists() {
        assert!(
            Instant::now() < deadline,
            "the program is still blocked by the client that never reads"
        );
        thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(&done);

    // 新客户端连上时全部输出都已经在持有进程里了，环形缓冲只留着最后一段。
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.info.history_end > 1_400_000, "{:?}", session.info);
    assert!(
        session.info.output_start > 0,
        "the ring never wrapped: {:?}",
        session.info
    );
    assert!(session.wait_for("end-555555", WAIT), "{:?}", session.info);
    session.run(FIRST);

    // 不读的那个客户端已被断开：读完滞留的帧之后是 Detached 或连接错误，不会再有新输出。
    let deadline = Instant::now() + WAIT;
    loop {
        assert!(
            Instant::now() < deadline,
            "the stalled client is still being served"
        );
        match stuck_output.recv() {
            Ok(HolderEvent::Output { .. }) => {}
            Ok(HolderEvent::Detached) | Err(_) => break,
            Ok(other) => panic!("unexpected {other:?}"),
        }
    }
}

#[cfg(unix)]
#[test]
fn later_kill_with_a_shorter_grace_period_wins() {
    let holder = TestHolder::start(
        &script("trap '' HUP; echo armed; while :; do sleep 1; done"),
        "kill",
    );
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for("armed", WAIT));
    let started = Instant::now();
    session.input.kill_tree(Duration::from_secs(120)).unwrap();
    session.input.kill_tree(Duration::from_millis(200)).unwrap();
    assert_eq!(session.wait_exit(WAIT), Some(128 + libc::SIGKILL));
    assert!(started.elapsed() < Duration::from_secs(60));
}
```

`crates/berth-pty/tests/socket.rs`：

```rust
use berth_pty::socket::{default_socket, validate_id};

#[test]
fn socket_ids_are_restricted_to_a_safe_alphabet() {
    for good in ["a", "pane-1_B", &"x".repeat(64)] {
        assert!(validate_id(good).is_ok(), "{good:?}");
    }
    for bad in [
        "",
        "../escape",
        "a/b",
        "a.b",
        "a b",
        "面板",
        &"x".repeat(65),
    ] {
        let err = validate_id(bad).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{bad:?}");
        assert!(default_socket(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn default_socket_is_derived_from_the_id() {
    let socket = default_socket("pane-7").unwrap();
    if cfg!(unix) {
        assert!(socket.ends_with("/pane-7.sock"), "{socket}");
    } else {
        assert_eq!(socket, "berth-pty-pane-7");
    }
}

#[cfg(unix)]
mod unix {
    use berth_pty::socket::{default_dir, socket_in, to_name};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;

    /// 测试专用的临时目录，结束时删除。
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let dir = std::env::temp_dir()
                .join(format!("berth-socket-test-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn socket_directory_is_created_private() {
        let scratch = Scratch::new("create");
        let dir = scratch.0.join("d");
        let socket = socket_in(&dir, "pane").unwrap();
        assert_eq!(socket, dir.join("pane.sock").to_str().unwrap());
        assert_eq!(std::fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        // 已经存在的私有目录可以接着用。
        assert!(socket_in(&dir, "other").is_ok());
    }

    #[test]
    fn default_directory_is_private_and_ours() {
        default_socket_dir_exists();
        let meta = std::fs::symlink_metadata(default_dir()).unwrap();
        assert!(meta.file_type().is_dir());
        assert_eq!(meta.mode() & 0o077, 0);
        assert_eq!(meta.uid(), rustix::process::getuid().as_raw());
    }

    fn default_socket_dir_exists() {
        berth_pty::socket::default_socket("probe").unwrap();
    }

    #[test]
    fn directory_open_to_others_is_refused_not_fixed() {
        let scratch = Scratch::new("open");
        let dir = scratch.0.join("d");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = socket_in(&dir, "pane").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        assert_eq!(
            std::fs::metadata(&dir).unwrap().mode() & 0o777,
            0o755,
            "permissions were changed"
        );
    }

    #[test]
    fn symlink_in_place_of_the_directory_is_refused() {
        let scratch = Scratch::new("link");
        let target = scratch.0.join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = scratch.0.join("d");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = socket_in(&link, "pane").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        assert!(err.to_string().contains("not a directory"), "{err}");
        assert_eq!(
            std::fs::metadata(&target).unwrap().mode() & 0o777,
            0o755,
            "the link target was changed"
        );

        // 指向一个本来就私有的目录也不行：链接本身可以被换掉。
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(socket_in(&link, "pane").is_err());
    }

    #[test]
    fn overlong_socket_path_is_a_clear_error() {
        let scratch = Scratch::new("long");
        let dir = scratch.0.join("d".repeat(120));
        let err = socket_in(&dir, "pane").unwrap_err();
        assert!(err.to_string().contains("limit on this platform"), "{err}");
        let err = to_name(&format!("/tmp/{}.sock", "x".repeat(200))).unwrap_err();
        assert!(err.to_string().contains("limit on this platform"), "{err}");
    }
}
```

- [ ] **Step 3: 运行测试，确认失败**

Run: `cargo test -p berth-pty --test survival --test socket`
Expected: 编译失败，找不到 `client`、`holder`、`socket` 模块文件。

- [ ] **Step 4: 实现 socket.rs**

`crates/berth-pty/src/socket.rs`：

```rust
//! 持有进程的本地套接字：Unix 为私有目录下的 UDS 文件，Windows 为 Named Pipe。
//! 对端身份校验与 Named Pipe DACL 在 S1（docs/03 第 6 节）。

use interprocess::local_socket::Name;
#[cfg(unix)]
use interprocess::local_socket::{GenericFilePath, ToFsName};
#[cfg(windows)]
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use std::io;
#[cfg(unix)]
use std::path::{Path, PathBuf};

fn invalid(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// 把套接字名字（Unix：文件路径；Windows：管道名）转成 interprocess 的 `Name`。
pub fn to_name(socket: &str) -> io::Result<Name<'_>> {
    #[cfg(unix)]
    {
        check_path_len(socket)?;
        socket.to_fs_name::<GenericFilePath>()
    }
    #[cfg(windows)]
    {
        socket.to_ns_name::<GenericNamespaced>()
    }
}

/// 套接字 id 只能由 1–64 个 `[A-Za-z0-9_-]` 组成：它会成为文件名或管道名的一部分。
pub fn validate_id(id: &str) -> io::Result<()> {
    let ok = (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(invalid(format!(
            "invalid socket id {id:?}: expected 1-64 characters of [A-Za-z0-9_-]"
        )))
    }
}

/// id 对应的默认套接字：Unix 为 `<私有目录>/<id>.sock`，Windows 为管道名 `berth-pty-<id>`。
pub fn default_socket(id: &str) -> io::Result<String> {
    #[cfg(unix)]
    {
        socket_in(&default_dir(), id)
    }
    #[cfg(windows)]
    {
        validate_id(id)?;
        Ok(format!("berth-pty-{id}"))
    }
}

/// 默认的套接字目录：Linux 上 `$XDG_RUNTIME_DIR` 指向一个存在的目录时用 `$XDG_RUNTIME_DIR/berth`，
/// 否则（以及 macOS 上）是 `<临时目录>/berth-<uid>`。
#[cfg(unix)]
pub fn default_dir() -> PathBuf {
    if cfg!(target_os = "linux")
        && let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
        && runtime.is_absolute()
        && runtime.is_dir()
    {
        return runtime.join("berth");
    }
    let uid = rustix::process::getuid().as_raw();
    std::env::temp_dir().join(format!("berth-{uid}"))
}

/// `dir` 下 id 对应的套接字路径。`dir` 不存在时以 0700 创建；已存在时必须是一个属于当前用户、
/// 组和其他人都没有任何权限的真实目录（不是符号链接），否则拒绝。
#[cfg(unix)]
pub fn socket_in(dir: &Path, id: &str) -> io::Result<String> {
    validate_id(id)?;
    ensure_private_dir(dir)?;
    let path = dir
        .join(format!("{id}.sock"))
        .into_os_string()
        .into_string()
        .map_err(|p| invalid(format!("socket path {p:?} is not valid UTF-8")))?;
    check_path_len(&path)?;
    Ok(path)
}

#[cfg(unix)]
fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let refuse = |why: &str| {
        let msg = format!("refusing to use socket directory {}: {why}", dir.display());
        Err(io::Error::new(io::ErrorKind::PermissionDenied, msg))
    };
    // symlink_metadata 不跟随符号链接：别人预先放在这里的链接会被当场认出来。
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() {
        return refuse("it is not a directory (a symlink or a file is in its place)");
    }
    if meta.uid() != rustix::process::getuid().as_raw() {
        return refuse("it is owned by another user");
    }
    if meta.mode() & 0o077 != 0 {
        return refuse("it is accessible to group or others (expected mode 0700)");
    }
    Ok(())
}

/// UDS 路径要放进 `sockaddr_un.sun_path`（macOS 104 字节、Linux 108 字节，含结尾的 NUL）。
#[cfg(unix)]
fn check_path_len(path: &str) -> io::Result<()> {
    let capacity =
        size_of::<libc::sockaddr_un>() - std::mem::offset_of!(libc::sockaddr_un, sun_path);
    if path.len() >= capacity {
        return Err(invalid(format!(
            "socket path is {} bytes, the limit on this platform is {}: {path}",
            path.len(),
            capacity - 1
        )));
    }
    Ok(())
}
```

- [ ] **Step 5: 实现 holder.rs**

`crates/berth-pty/src/holder.rs`：

```rust
//! 持有进程主体：持有 PTY 与根进程，把输出留在一个有界的环形缓冲里，客户端随时可以连上、断开、再连上。
//!
//! 线程（都是阻塞 IO，没有异步运行时）：
//! - PTY 读线程：读到的字节追加进环形缓冲。有客户端在正常接收时，缓冲里还没发出去的字节不会被覆盖
//!   （读线程等待，压力经 PTY 传给程序）；客户端超过 `stall_timeout` 没有进展就被断开，之后缓冲
//!   自由滚动（最旧的字节被覆盖）。没有客户端时始终自由滚动。
//! - PTY 写线程：从输入队列取字节写进 PTY。程序不读输入时只有这个线程被卡住。
//! - 每条连接一个线程：握手，然后循环读帧（Input 进队列、Resize、Kill、Bye）。
//! - 每个已连接的客户端一个发送线程：Hello 之后只有它往这条连接上写（Output、Exited、Error、Detached）。
//! - 退出监视线程：等根进程退出，把退出码交给客户端后删除套接字并结束进程；没有客户端来取时
//!   最多等 `exit_linger`。
//!
//! 同一时间只有一个客户端：新客户端完成握手就取代旧客户端，旧客户端收到 `Detached`。

use crate::protocol::{
    Frame, MAX_CHUNK, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, ProtocolError, error_code, negotiate,
    read_frame, write_frame,
};
use crate::pty::Pty;
use crate::socket::to_name;
use crate::spawn::SpawnSpec;
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{Listener, ListenerOptions, Stream};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

/// 输出环形缓冲的默认容量（ADR-0009：4 MiB）。
pub const RING_BYTES: usize = 4 << 20;
/// 客户端有数据待收却没有任何进展超过这段时间，就被断开。
pub const STALL_TIMEOUT: Duration = Duration::from_secs(5);
/// 根进程退出后，没有客户端来取输出和退出码时，持有进程最多再等这么久。
pub const EXIT_LINGER: Duration = Duration::from_secs(600);
/// 等待写入 PTY 的输入最多积压这么多字节，超过就向客户端报 `INPUT_OVERFLOW` 并断开它。
pub const INPUT_QUEUE_BYTES: usize = 8 << 20;
/// 根进程退出后等 PTY 读线程读完最后输出的时间（后台进程可能一直占着 PTY，所以只等一小会儿）。
const DRAIN_GRACE: Duration = Duration::from_millis(500);
/// 新连接必须在这段时间内发来 ClientHello（Windows 的 Named Pipe 不支持读超时，那里不生效）。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// 一次从 PTY 读取的最大字节数。
const READ_CHUNK: usize = 16 * 1024;

/// 持有进程的可调参数。默认值就是上面的常量；测试用更小的值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HolderOptions {
    pub ring_bytes: usize,
    pub stall_timeout: Duration,
    pub exit_linger: Duration,
}

impl Default for HolderOptions {
    fn default() -> Self {
        HolderOptions {
            ring_bytes: RING_BYTES,
            stall_timeout: STALL_TIMEOUT,
            exit_linger: EXIT_LINGER,
        }
    }
}

impl HolderOptions {
    /// 与默认值不同的参数对应的命令行参数（全为默认值时为空）。
    pub fn to_args(&self) -> Vec<OsString> {
        let default = HolderOptions::default();
        let mut args: Vec<OsString> = Vec::new();
        if self.ring_bytes != default.ring_bytes {
            args.extend(["--ring-bytes".into(), self.ring_bytes.to_string().into()]);
        }
        if self.stall_timeout != default.stall_timeout {
            args.extend([
                "--stall-timeout-ms".into(),
                self.stall_timeout.as_millis().to_string().into(),
            ]);
        }
        if self.exit_linger != default.exit_linger {
            args.extend([
                "--exit-linger-ms".into(),
                self.exit_linger.as_millis().to_string().into(),
            ]);
        }
        args
    }
}

/// 解析 berth-pty 的命令行：`--socket S [--ring-bytes N] [--stall-timeout-ms N] [--exit-linger-ms N]`。
pub fn parse_args(
    args: impl IntoIterator<Item = OsString>,
) -> Result<(String, HolderOptions), String> {
    let mut it = args.into_iter();
    let mut socket = None;
    let mut options = HolderOptions::default();
    while let Some(flag) = it.next() {
        let flag = flag.to_string_lossy().into_owned();
        let value = it
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        let value = value
            .into_string()
            .map_err(|v| format!("value of {flag} is not valid Unicode: {v:?}"))?;
        let number = || {
            value
                .parse::<u64>()
                .map_err(|_| format!("{flag}: not a number: {value:?}"))
        };
        match flag.as_str() {
            "--socket" => socket = Some(value),
            "--ring-bytes" => options.ring_bytes = number()? as usize,
            "--stall-timeout-ms" => options.stall_timeout = Duration::from_millis(number()?),
            "--exit-linger-ms" => options.exit_linger = Duration::from_millis(number()?),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok((socket.ok_or("missing --socket")?, options))
}

/// 输出环形缓冲：保留最近 `cap` 个字节，`end` 是自根进程启动以来读到的字节总数。
struct Ring {
    buf: VecDeque<u8>,
    cap: usize,
    end: u64,
}

impl Ring {
    fn start(&self) -> u64 {
        self.end - self.buf.len() as u64
    }

    fn push(&mut self, bytes: &[u8]) {
        let overflow = (self.buf.len() + bytes.len()).saturating_sub(self.cap);
        self.buf.drain(..overflow.min(self.buf.len()));
        self.buf
            .extend(&bytes[bytes.len().saturating_sub(self.cap)..]);
        self.end += bytes.len() as u64;
    }

    /// 从绝对偏移 `offset`（必须在 `start..=end` 内）起最多 `max` 个字节。
    fn read(&self, offset: u64, max: usize) -> Vec<u8> {
        let from = (offset - self.start()) as usize;
        let to = self.buf.len().min(from + max);
        self.buf.range(from..to).copied().collect()
    }
}

/// 一条完成了握手的连接。Hello 之后只有它的发送线程往 `stream` 上写。
struct Conn {
    id: u64,
    stream: Stream,
    /// 连接被断开时留给发送线程的最后一帧（Detached 或 Error）。
    farewell: Mutex<Option<Frame>>,
}

/// 当前客户端。
struct Attached {
    conn: Arc<Conn>,
    /// 下一个要发给它的输出字节的绝对偏移。
    sent: u64,
    /// 上一次成功发出数据（或刚连上）的时刻。
    progress: Instant,
}

struct State {
    ring: Ring,
    cols: u16,
    rows: u16,
    /// PTY 读线程已经读到 EOF。
    reader_done: bool,
    /// 读线程手里已经读到、还在等缓冲腾出位置的字节数。
    backlog: usize,
    /// 根进程的退出码。读线程读完（或等过 `DRAIN_GRACE`）之后才设置。
    exited: Option<i32>,
    /// Exited 已经发给了某个客户端。
    delivered: bool,
    next_conn_id: u64,
    client: Option<Attached>,
    /// 最近一次变成「没有客户端」的时刻。
    idle_since: Instant,
    /// 已经在执行的 Kill 里最早的强杀时刻。
    kill_deadline: Option<Instant>,
}

#[derive(Default)]
struct InputQueue {
    chunks: VecDeque<Vec<u8>>,
    bytes: usize,
}

struct Shared {
    pty: Pty,
    options: HolderOptions,
    /// Unix：套接字文件的绝对路径，退出时删除。Windows 的 Named Pipe 没有文件。
    socket_file: Option<PathBuf>,
    state: Mutex<State>,
    /// `state` 的任何变化都 notify_all。
    changed: Condvar,
    input: Mutex<InputQueue>,
    input_ready: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("holder state mutex poisoned")
    }

    fn is_current(&self, conn: &Conn) -> bool {
        self.lock()
            .client
            .as_ref()
            .is_some_and(|c| c.conn.id == conn.id)
    }

    /// 如果 `conn` 还是当前客户端，就把它摘掉；`farewell` 由它的发送线程尽力发出。
    fn detach(&self, conn: &Conn, farewell: Option<Frame>) {
        let mut st = self.lock();
        if st.client.as_ref().is_some_and(|c| c.conn.id == conn.id) {
            detach_current(&mut st, farewell);
        }
        drop(st);
        self.changed.notify_all();
    }

    /// 把输入放进队列；队列已满时返回 false。
    fn queue_input(&self, bytes: Vec<u8>) -> bool {
        let mut q = self.input.lock().expect("input queue mutex poisoned");
        if q.bytes + bytes.len() > INPUT_QUEUE_BYTES {
            return false;
        }
        q.bytes += bytes.len();
        q.chunks.push_back(bytes);
        drop(q);
        self.input_ready.notify_all();
        true
    }

    /// 在独立线程里结束进程树。已有更早到期的 Kill 在执行时什么都不做；
    /// 宽限期更短的新 Kill 会另起一次，所以后来的「立即强杀」不必等前一个宽限期。
    fn request_kill(self: &Arc<Self>, grace: Duration) {
        let deadline = Instant::now() + grace;
        {
            let mut st = self.lock();
            if st.kill_deadline.is_some_and(|d| d <= deadline) {
                return;
            }
            st.kill_deadline = Some(deadline);
        }
        let shared = self.clone();
        thread::spawn(move || {
            let _ = shared.pty.kill_tree(grace);
        });
    }

    /// 删除套接字文件并结束持有进程。
    fn finish(&self) -> ! {
        if let Some(file) = &self.socket_file {
            let _ = std::fs::remove_file(file);
        }
        std::process::exit(0)
    }
}

/// 摘掉当前客户端（调用方已确认它存在）。
fn detach_current(st: &mut State, farewell: Option<Frame>) {
    if let Some(client) = st.client.take() {
        if let Some(frame) = farewell {
            *client
                .conn
                .farewell
                .lock()
                .expect("farewell mutex poisoned") = Some(frame);
        }
        st.idle_since = Instant::now();
    }
}

/// 当前客户端有数据待收、却超过 `stall` 没有进展时返回 true。`since` 是开始等它的时刻。
fn stalled(client: &Attached, since: Instant, stall: Duration) -> bool {
    Instant::now().saturating_duration_since(client.progress.max(since)) >= stall
}

/// 关闭一条连接的两个方向：对端读完已发出的数据后得到 EOF，还卡在这条连接上的读帧线程随之退出。
/// Named Pipe 没有对应的操作：Windows 上被断开的客户端靠 Detached 帧得知，连接要等它关闭后才释放。
fn hang_up(stream: &Stream) {
    #[cfg(unix)]
    {
        use std::os::fd::{AsFd, AsRawFd};
        let Stream::UdSocket(socket) = stream;
        // SAFETY: shutdown 只作用于这个仍然打开的套接字描述符，不涉及内存。
        unsafe { libc::shutdown(socket.as_fd().as_raw_fd(), libc::SHUT_RDWR) };
    }
    #[cfg(not(unix))]
    let _ = stream;
}

/// 创建监听套接字。不盲目删除已有的路径：先看它是什么。
fn bind(socket: &str) -> io::Result<Listener> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        match std::fs::symlink_metadata(socket) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(meta) if meta.file_type().is_socket() => match Stream::connect(to_name(socket)?) {
                Ok(_) => {
                    let msg = format!("another holder is already listening on {socket}");
                    return Err(io::Error::new(io::ErrorKind::AddrInUse, msg));
                }
                // 没有进程在监听：上一个持有进程被强杀后留下的文件。
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    std::fs::remove_file(socket)?;
                }
                Err(e) => return Err(e),
            },
            Ok(_) => {
                let msg = format!("{socket} exists and is not a socket");
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, msg));
            }
        }
    }
    ListenerOptions::new().name(to_name(socket)?).create_sync()
}

/// 已经监听、根进程已经启动的持有进程。
pub struct Holder {
    shared: Arc<Shared>,
    listener: Listener,
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
}

/// 先监听 `socket`，再启动根进程。任何一步失败都不留下套接字文件，也不留下进程。
pub fn start(spec: &SpawnSpec, socket: &str, options: HolderOptions) -> io::Result<Holder> {
    // Unix 上套接字是一个文件：之后会离开当前目录，先把路径转成绝对路径；退出时要删掉它。
    let (socket, socket_file) = if cfg!(unix) {
        let path = std::path::absolute(socket)?;
        let Some(text) = path.to_str().map(str::to_owned) else {
            let msg = format!("socket path {path:?} is not valid UTF-8");
            return Err(io::Error::new(io::ErrorKind::InvalidInput, msg));
        };
        (text, Some(path))
    } else {
        (socket.to_owned(), None)
    };

    let listener = bind(&socket)?;
    let spawned = Pty::spawn(spec).and_then(|pty| Ok((pty.reader()?, pty.writer()?, pty)));
    let (reader, writer, pty) = match spawned {
        Ok(parts) => parts,
        Err(e) => {
            drop(listener);
            if let Some(file) = &socket_file {
                let _ = std::fs::remove_file(file);
            }
            let program = spec
                .argv
                .first()
                .map(|a| a.to_string_lossy().into_owned())
                .unwrap_or_default();
            let msg = format!("cannot start {program:?} in {}: {e}", spec.cwd.display());
            return Err(io::Error::new(e.kind(), msg));
        }
    };
    // 持有进程不占着启动它的进程的工作目录（根进程的工作目录已由 spec.cwd 决定）。
    let _ = std::env::set_current_dir(if cfg!(unix) {
        "/".into()
    } else {
        std::env::temp_dir()
    });

    let options = HolderOptions {
        ring_bytes: options.ring_bytes.max(MAX_CHUNK),
        ..options
    };
    let state = State {
        ring: Ring {
            buf: VecDeque::new(),
            cap: options.ring_bytes,
            end: 0,
        },
        cols: spec.cols,
        rows: spec.rows,
        reader_done: false,
        backlog: 0,
        exited: None,
        delivered: false,
        next_conn_id: 1,
        client: None,
        idle_since: Instant::now(),
        kill_deadline: None,
    };
    let shared = Arc::new(Shared {
        pty,
        options,
        socket_file,
        state: Mutex::new(state),
        changed: Condvar::new(),
        input: Mutex::new(InputQueue::default()),
        input_ready: Condvar::new(),
    });
    Ok(Holder {
        shared,
        listener,
        reader,
        writer,
    })
}

impl Holder {
    pub fn root_pid(&self) -> u32 {
        self.shared.pty.root_pid()
    }

    /// 服务到根进程退出、退出码交出（或等待超时）为止，然后结束进程。不返回。
    pub fn serve(self) -> ! {
        let Holder {
            shared,
            listener,
            reader,
            writer,
        } = self;
        {
            let shared = shared.clone();
            thread::spawn(move || pump_output(&shared, reader));
        }
        {
            let shared = shared.clone();
            thread::spawn(move || pump_input(&shared, writer));
        }
        {
            let shared = shared.clone();
            thread::spawn(move || watch_exit(&shared));
        }
        for conn in listener.incoming() {
            match conn {
                Ok(stream) => {
                    let shared = shared.clone();
                    thread::spawn(move || serve_connection(&shared, stream));
                }
                // accept 持续失败（例如描述符用尽）时不空转。
                Err(_) => thread::sleep(Duration::from_millis(100)),
            }
        }
        shared.finish()
    }
}

/// PTY 读线程。
fn pump_output(shared: &Shared, mut reader: Box<dyn Read + Send>) {
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut st = shared.lock();
        st.backlog = n;
        let waiting_since = Instant::now();
        // 有客户端时不覆盖还没发给它的字节：等它收走一些，或者等到它被判定为停滞。
        while let Some(client) = st.client.as_ref() {
            let unsent = (st.ring.end - client.sent) as usize;
            if unsent + n <= st.ring.cap {
                break;
            }
            if stalled(client, waiting_since, shared.options.stall_timeout) {
                detach_current(&mut st, Some(Frame::Detached));
                break;
            }
            st = shared
                .changed
                .wait_timeout(st, shared.options.stall_timeout / 4)
                .expect("holder state")
                .0;
        }
        st.ring.push(&buf[..n]);
        st.backlog = 0;
        drop(st);
        shared.changed.notify_all();
    }
    shared.lock().reader_done = true;
    shared.changed.notify_all();
}

/// PTY 写线程。
fn pump_input(shared: &Shared, mut writer: Box<dyn Write + Send>) {
    loop {
        let chunk = {
            let mut q = shared.input.lock().expect("input queue mutex poisoned");
            loop {
                if let Some(chunk) = q.chunks.pop_front() {
                    break chunk;
                }
                q = shared
                    .input_ready
                    .wait(q)
                    .expect("input queue mutex poisoned");
            }
        };
        // 写失败说明 PTY 已经关闭（根进程退出）：丢掉这块输入，继续清空队列。
        let _ = writer.write_all(&chunk).and_then(|_| writer.flush());
        // 正在写的这一块也算在积压里，写完才减。
        shared
            .input
            .lock()
            .expect("input queue mutex poisoned")
            .bytes -= chunk.len();
    }
}

/// 退出监视线程。
fn watch_exit(shared: &Shared) -> ! {
    let code = shared.pty.wait().unwrap_or(-1);
    let mut st = shared.lock();
    let drain_deadline = Instant::now() + DRAIN_GRACE;
    while !st.reader_done {
        let Some(left) = drain_deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            break;
        };
        st = shared
            .changed
            .wait_timeout(st, left)
            .expect("holder state")
            .0;
    }
    st.exited = Some(code);
    st.idle_since = Instant::now();
    shared.changed.notify_all();

    let watching_since = Instant::now();
    while !st.delivered {
        let stall = shared.options.stall_timeout;
        let wait = match st.client.as_ref() {
            // 读线程可能已经结束，这里接手判定客户端是否停滞。
            Some(client) if client.sent < st.ring.end && stalled(client, watching_since, stall) => {
                detach_current(&mut st, Some(Frame::Detached));
                shared.changed.notify_all();
                continue;
            }
            Some(_) => stall / 4,
            None => match (st.idle_since + shared.options.exit_linger)
                .checked_duration_since(Instant::now())
            {
                Some(left) if !left.is_zero() => left,
                _ => break,
            },
        };
        st = shared
            .changed
            .wait_timeout(st, wait.max(Duration::from_millis(1)))
            .expect("holder state")
            .0;
    }
    drop(st);
    shared.finish()
}

/// 一条连接：握手，成为当前客户端，然后读帧直到断开。
fn serve_connection(shared: &Arc<Shared>, stream: Stream) {
    let _ = stream.set_recv_timeout(Some(HANDSHAKE_TIMEOUT));
    let first = read_frame(&mut &stream);
    let _ = stream.set_recv_timeout(None);
    // 发送超时让卡在写操作里的发送线程最终能退出（Named Pipe 不支持，那里靠读线程和监视线程判定停滞）。
    let _ = stream.set_send_timeout(Some(shared.options.stall_timeout));
    let (min_version, max_version, resume_from) = match first {
        Ok(Frame::ClientHello {
            min_version,
            max_version,
            resume_from,
        }) => (min_version, max_version, resume_from),
        Ok(other) => {
            let message = format!(
                "expected ClientHello, got frame kind 0x{:02x}",
                other.kind()
            );
            let _ = write_frame(
                &mut &stream,
                &Frame::Error {
                    code: error_code::HANDSHAKE,
                    message,
                },
            );
            return;
        }
        Err(_) => return,
    };
    let Some(version) = negotiate(min_version, max_version) else {
        let refused = Frame::Refused {
            min_version: MIN_PROTOCOL_VERSION,
            max_version: PROTOCOL_VERSION,
        };
        let _ = write_frame(&mut &stream, &refused);
        return;
    };

    let (conn, hello) = {
        let mut st = shared.lock();
        let conn = Arc::new(Conn {
            id: st.next_conn_id,
            stream,
            farewell: Mutex::new(None),
        });
        st.next_conn_id += 1;
        detach_current(&mut st, Some(Frame::Detached));
        let (output_start, output_end) = (st.ring.start(), st.ring.end);
        let hello = Frame::Hello {
            version,
            root_pid: shared.pty.root_pid(),
            cols: st.cols,
            rows: st.rows,
            output_start,
            output_end,
            exited: st.exited,
        };
        let sent = resume_from.clamp(output_start, output_end);
        st.client = Some(Attached {
            conn: conn.clone(),
            sent,
            progress: Instant::now(),
        });
        (conn, hello)
    };
    shared.changed.notify_all();
    if write_frame(&mut &conn.stream, &hello).is_err() {
        shared.detach(&conn, None);
        return;
    }
    {
        let (shared, conn) = (shared.clone(), conn.clone());
        thread::spawn(move || serve_output(&shared, &conn));
    }

    loop {
        let frame = read_frame(&mut &conn.stream);
        if !shared.is_current(&conn) {
            // 已被取代或断开：不再执行它的任何请求，只把它发来的东西读掉，直到对端关闭。
            match frame {
                Ok(_) => continue,
                Err(_) => return,
            }
        }
        match frame {
            Ok(Frame::Input(bytes)) => {
                if !shared.queue_input(bytes) {
                    let message = format!(
                        "more than {INPUT_QUEUE_BYTES} bytes of input are waiting for the program"
                    );
                    shared.detach(
                        &conn,
                        Some(Frame::Error {
                            code: error_code::INPUT_OVERFLOW,
                            message,
                        }),
                    );
                }
            }
            Ok(Frame::Resize { cols, rows }) => {
                if shared.pty.resize(cols, rows).is_ok() {
                    let mut st = shared.lock();
                    (st.cols, st.rows) = (cols, rows);
                }
            }
            Ok(Frame::Kill { grace_ms }) => {
                shared.request_kill(Duration::from_millis(grace_ms.into()))
            }
            Ok(Frame::Bye) | Err(ProtocolError::Io(_)) => {
                shared.detach(&conn, None);
                return;
            }
            Err(ProtocolError::TooLarge(len)) => {
                let message = format!("frame of {len} bytes exceeds the limit");
                shared.detach(
                    &conn,
                    Some(Frame::Error {
                        code: error_code::FRAME_TOO_LARGE,
                        message,
                    }),
                );
                return;
            }
            Err(e) => {
                let message = e.to_string();
                shared.detach(
                    &conn,
                    Some(Frame::Error {
                        code: error_code::MALFORMED,
                        message,
                    }),
                );
                return;
            }
            // 不认识的帧，以及只该由持有进程发出的帧：跳过。
            Ok(_) => {}
        }
    }
}

enum Next {
    Output(u64, Vec<u8>),
    Exited(i32),
    Farewell,
}

/// 客户端的发送线程：把环形缓冲里它还没收到的字节发给它，全部发完且根进程已退出时发 Exited。
/// 线程结束时挂断连接。
fn serve_output(shared: &Shared, conn: &Conn) {
    send_until_done(shared, conn);
    hang_up(&conn.stream);
}

fn send_until_done(shared: &Shared, conn: &Conn) {
    loop {
        let next = {
            let mut st = shared.lock();
            loop {
                let Some(client) = st.client.as_ref().filter(|c| c.conn.id == conn.id) else {
                    break Next::Farewell;
                };
                // 落后到缓冲之外时从最早的字节继续；客户端从偏移的跳变看出缺口。
                let from = client.sent.max(st.ring.start());
                if from < st.ring.end {
                    break Next::Output(from, st.ring.read(from, MAX_CHUNK));
                }
                // 读线程手里还有没放进缓冲的字节时先不发 Exited。
                if let Some(code) = st.exited.filter(|_| st.backlog == 0) {
                    break Next::Exited(code);
                }
                st = shared
                    .changed
                    .wait(st)
                    .expect("holder state mutex poisoned");
            }
        };
        match next {
            Next::Output(offset, bytes) => {
                let end = offset + bytes.len() as u64;
                if write_frame(&mut &conn.stream, &Frame::Output { offset, bytes }).is_err() {
                    shared.detach(conn, None);
                    return;
                }
                let mut st = shared.lock();
                if let Some(client) = st.client.as_mut().filter(|c| c.conn.id == conn.id) {
                    client.sent = end;
                    client.progress = Instant::now();
                }
                drop(st);
                shared.changed.notify_all();
            }
            Next::Exited(code) => {
                if write_frame(&mut &conn.stream, &Frame::Exited { code }).is_ok() {
                    shared.lock().delivered = true;
                    shared.changed.notify_all();
                } else {
                    shared.detach(conn, None);
                }
                return;
            }
            Next::Farewell => {
                let farewell = conn
                    .farewell
                    .lock()
                    .expect("farewell mutex poisoned")
                    .take();
                if let Some(frame) = farewell {
                    let _ = write_frame(&mut &conn.stream, &frame);
                }
                return;
            }
        }
    }
}
```

- [ ] **Step 6: 实现 client.rs**

Windows 的 `spawn_detached` 未在 Windows 上运行过，只做了类型检查。

`crates/berth-pty/src/client.rs`：

```rust
//! 持有进程的客户端句柄（docs/03 第 4 节 `PtyHolder` 的 P0a 同步版本），以及启动持有进程的函数。
//!
//! 阻塞行为：这里的调用都是阻塞 IO。`connect` 等到持有进程回 Hello（每条连接在持有进程里有自己的
//! 线程，正常情况下立即返回）；`HolderOutput::recv` 等到下一个事件；`HolderInput` 的发送只在本机
//! 套接字缓冲写满时等待——持有进程读帧的线程从不被 PTY 卡住，所以这种等待是短暂的。
//! 需要不阻塞界面线程的调用方应把 `HolderOutput` 放在单独的线程里。

use crate::holder::HolderOptions;
use crate::protocol::{
    Frame, MAX_CHUNK, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, ProtocolError, read_frame,
    write_frame,
};
use crate::socket::to_name;
use crate::spawn::{SpawnSpec, encode_spec};
use interprocess::local_socket::Stream;
use interprocess::local_socket::prelude::*;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 等待持有进程回 Hello 的最长时间（Windows 的 Named Pipe 不支持读超时，那里不生效）。
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// 持有进程在 Hello 里给出的状态：连上那一刻的快照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HolderInfo {
    /// 双方选定的协议版本。
    pub version: u16,
    pub root_pid: u32,
    pub cols: u16,
    pub rows: u16,
    /// 连上时持有进程缓冲里最早一个字节的绝对偏移。
    pub output_start: u64,
    /// 重放边界：偏移小于它的输出字节是连上之前产生的历史。消费方重放历史时**不得**把终端查询
    /// 的应答（DA、DSR、OSC 查询等）写回 PTY——当初的终端已经应答过了。
    pub history_end: u64,
    /// 根进程连上时已经退出则为退出码（之后仍会收到缓冲的输出和一个 `Exited` 事件）。
    pub exited: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HolderEvent {
    /// PTY 输出。`offset` 是 `bytes[0]` 自根进程启动起的绝对偏移；它大于上一个事件的结尾时，
    /// 中间的字节已被持有进程的环形缓冲覆盖（缺口）。
    Output { offset: u64, bytes: Vec<u8> },
    /// 根进程已退出，缓冲的输出都已收到；持有进程随后结束。Unix 上被信号杀死时为 128 + 信号号。
    Exited(i32),
    /// 持有进程报告的错误（`protocol::error_code`），连接随后关闭。
    Error { code: u16, message: String },
    /// 这条连接被更新的客户端取代，或因长时间不读取而被持有进程断开。
    Detached,
}

/// 一条到持有进程的连接。`split` 后读写两端共享同一个 `Arc<Stream>`；
/// 丢弃 `HolderInput` 时发送 `Bye`，持有进程随即关闭连接，`HolderOutput::recv` 随后返回错误。
pub struct PtyHolder {
    stream: Arc<Stream>,
    info: HolderInfo,
}

pub struct HolderOutput {
    stream: Arc<Stream>,
}

pub struct HolderInput {
    stream: Arc<Stream>,
}

impl PtyHolder {
    /// 连接并握手。`resume_from` 是希望收到的第一个输出字节的绝对偏移：`RESUME_OLDEST`（0）从
    /// 缓冲里最早的字节开始重放，`RESUME_LIVE` 只要新输出，重连时传上次收到的最后一个字节之后的偏移。
    pub fn connect(socket: &str, resume_from: u64) -> Result<PtyHolder, ProtocolError> {
        let stream = Stream::connect(to_name(socket)?)?;
        let hello = Frame::ClientHello {
            min_version: MIN_PROTOCOL_VERSION,
            max_version: PROTOCOL_VERSION,
            resume_from,
        };
        write_frame(&mut &stream, &hello)?;
        let _ = stream.set_recv_timeout(Some(HELLO_TIMEOUT));
        let reply = loop {
            match read_frame(&mut &stream)? {
                Frame::Unknown(_) => {}
                frame => break frame,
            }
        };
        let _ = stream.set_recv_timeout(None);
        match reply {
            Frame::Hello {
                version,
                root_pid,
                cols,
                rows,
                output_start,
                output_end,
                exited,
            } => {
                let info = HolderInfo {
                    version,
                    root_pid,
                    cols,
                    rows,
                    output_start,
                    history_end: output_end,
                    exited,
                };
                Ok(PtyHolder {
                    stream: Arc::new(stream),
                    info,
                })
            }
            Frame::Refused {
                min_version,
                max_version,
            } => Err(ProtocolError::Version {
                min: min_version,
                max: max_version,
            }),
            Frame::Error { code, message } => Err(ProtocolError::Remote { code, message }),
            other => Err(ProtocolError::Unexpected(other.kind())),
        }
    }

    /// 套接字还不存在或没有进程在监听时重试到超时；其他错误（版本不合、握手出错）立即返回。
    /// `spawn_holder` 返回时套接字已经在监听，紧接着连接不需要重试；这个函数留给「另一个进程刚
    /// 启动了持有进程」的场合。
    pub fn connect_with_retry(
        socket: &str,
        resume_from: u64,
        timeout: Duration,
    ) -> Result<PtyHolder, ProtocolError> {
        let deadline = Instant::now() + timeout;
        loop {
            match PtyHolder::connect(socket, resume_from) {
                Err(ProtocolError::Io(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                other => return other,
            }
        }
    }

    pub fn info(&self) -> HolderInfo {
        self.info
    }

    pub fn root_pid(&self) -> u32 {
        self.info.root_pid
    }

    pub fn split(self) -> (HolderOutput, HolderInput) {
        (
            HolderOutput {
                stream: self.stream.clone(),
            },
            HolderInput {
                stream: self.stream,
            },
        )
    }
}

impl HolderOutput {
    /// 阻塞到下一个事件。连接关闭后返回 `ProtocolError::Io`。
    pub fn recv(&mut self) -> Result<HolderEvent, ProtocolError> {
        loop {
            match read_frame(&mut &*self.stream)? {
                Frame::Output { offset, bytes } => {
                    return Ok(HolderEvent::Output { offset, bytes });
                }
                Frame::Exited { code } => return Ok(HolderEvent::Exited(code)),
                Frame::Error { code, message } => return Ok(HolderEvent::Error { code, message }),
                Frame::Detached => return Ok(HolderEvent::Detached),
                _ => {}
            }
        }
    }
}

impl HolderInput {
    /// 写入 PTY 的字节。任意长度：超过 `MAX_CHUNK` 的输入分成多帧。
    pub fn send_input(&mut self, bytes: &[u8]) -> io::Result<()> {
        for chunk in bytes.chunks(MAX_CHUNK) {
            write_frame(&mut &*self.stream, &Frame::Input(chunk.to_vec()))?;
        }
        Ok(())
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        write_frame(&mut &*self.stream, &Frame::Resize { cols, rows })
    }

    /// 请求结束整棵进程树：先温和结束，`grace` 之后强制结束。不等待结果，结果以 `Exited` 事件到达。
    /// 再发一次宽限期更短的请求会提前强制结束。
    pub fn kill_tree(&mut self, grace: Duration) -> io::Result<()> {
        let grace_ms = grace.as_millis().min(u32::MAX as u128) as u32;
        write_frame(&mut &*self.stream, &Frame::Kill { grace_ms })
    }
}

impl Drop for HolderInput {
    fn drop(&mut self) {
        let _ = write_frame(&mut &*self.stream, &Frame::Bye);
    }
}

/// `spawn_holder` 启动的持有进程。
pub struct SpawnedHolder {
    /// 持有进程。它不随调用方退出；调用方若长期运行又不关心它何时结束，调用 `detach`，
    /// 否则它退出后会在 Unix 上留下僵尸进程，直到调用方 `wait` 或自己退出。
    pub child: Child,
    /// 仅 Windows：是否带着 `CREATE_BREAKAWAY_FROM_JOB` 启动成功。false 表示调用方所在的 Job 不
    /// 允许脱离，持有进程仍在这个 Job 里，会随 Job 一起被结束。Unix 上恒为 false。
    pub job_breakaway: bool,
}

impl SpawnedHolder {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// 在后台线程里等待持有进程结束并回收它。
    pub fn detach(self) {
        let mut child = self.child;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// 以默认参数启动持有进程。见 [`spawn_holder_with`]。
pub fn spawn_holder(exe: &Path, spec: &SpawnSpec, socket: &str) -> io::Result<SpawnedHolder> {
    spawn_holder_with(exe, spec, socket, &HolderOptions::default())
}

/// 以脱离会话的方式启动持有进程（调用方退出不影响它），把 `spec` 经它的标准输入交给它，
/// 并等它报告启动结果。返回 `Ok` 时套接字已经在监听、根进程已经启动；持有进程启动失败
/// （套接字被占用、命令不存在、工作目录不存在……）时返回带有它所报原因的错误。
pub fn spawn_holder_with(
    exe: &Path,
    spec: &SpawnSpec,
    socket: &str,
    options: &HolderOptions,
) -> io::Result<SpawnedHolder> {
    let (mut child, job_breakaway) = spawn_detached(exe, socket, options)?;
    // 写失败说明持有进程已经退出，原因从它的状态行里取。
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&encode_spec(spec));
    }
    let mut status = String::new();
    if let Some(stdout) = child.stdout.take() {
        let _ = BufReader::new(stdout).read_line(&mut status);
    }
    match status.trim_end() {
        "ready" => Ok(SpawnedHolder {
            child,
            job_breakaway,
        }),
        line => {
            let _ = child.kill();
            let exit = child.wait()?;
            let reason = line.strip_prefix("error: ").unwrap_or(line);
            if reason.is_empty() {
                Err(io::Error::other(format!(
                    "berth-pty exited ({exit}) before reporting its status"
                )))
            } else {
                Err(io::Error::other(format!("berth-pty: {reason}")))
            }
        }
    }
}

fn holder_command(exe: &Path, socket: &str, options: &HolderOptions) -> Command {
    let mut cmd = Command::new(exe);
    cmd.arg("--socket").arg(socket).args(options.to_args());
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

#[cfg(unix)]
fn spawn_detached(exe: &Path, socket: &str, options: &HolderOptions) -> io::Result<(Child, bool)> {
    use std::os::unix::process::CommandExt;
    let mut cmd = holder_command(exe, socket, options);
    let inherited = crate::sys::inherited_fds();
    // SAFETY: 闭包在 fork 之后运行，只调用 async-signal-safe 的 setsid 与 fcntl，不分配内存。
    unsafe {
        cmd.pre_exec(move || {
            crate::sys::mark_cloexec_in_child(&inherited);
            rustix::process::setsid()?;
            Ok(())
        });
    }
    Ok((cmd.spawn()?, false))
}

/// 未在 Windows 上运行过（只做了类型检查）。
#[cfg(windows)]
fn spawn_detached(exe: &Path, socket: &str, options: &HolderOptions) -> io::Result<(Child, bool)> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const ERROR_ACCESS_DENIED: i32 = 5;
    let detached = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // 调用方若在不允许脱离的 Job 里（例如被某些启动器或 CI 放进去的），带 BREAKAWAY 的创建会以
    // 「拒绝访问」失败：退回到不脱离，并把结果告诉调用方。
    match holder_command(exe, socket, options)
        .creation_flags(detached | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Ok(child) => Ok((child, true)),
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) => Ok((
            holder_command(exe, socket, options)
                .creation_flags(detached)
                .spawn()?,
            false,
        )),
        Err(e) => Err(e),
    }
}
```

- [ ] **Step 7: 实现 main.rs**

`crates/berth-pty/src/main.rs`：

```rust
//! berth-pty 可执行文件：`berth-pty --socket S`，启动规格从标准输入读取（见 `spawn.rs`）。
//! 启动结果在标准输出上报告一行：`ready`，或 `error: <原因>`。

use std::io::{Read, Write};
use std::process::ExitCode;

const USAGE: &str =
    "usage: berth-pty --socket S [--ring-bytes N] [--stall-timeout-ms N] [--exit-linger-ms N]
       (the spawn spec is read from stdin)";

fn report(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", line.replace(['\r', '\n'], " "));
    let _ = out.flush();
}

fn main() -> ExitCode {
    let (socket, options) = match berth_pty::holder::parse_args(std::env::args_os().skip(1)) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("berth-pty: {msg}\n{USAGE}");
            report(&format!("error: {msg}"));
            return ExitCode::from(2);
        }
    };
    let mut bytes = Vec::new();
    let spec = std::io::stdin()
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read the spawn spec from stdin: {e}"))
        .and_then(|_| berth_pty::spawn::decode_spec(&bytes));
    let spec = match spec {
        Ok(spec) => spec,
        Err(msg) => {
            report(&format!("error: {msg}"));
            return ExitCode::from(2);
        }
    };
    match berth_pty::holder::start(&spec, &socket, options) {
        Ok(holder) => {
            report("ready");
            holder.serve()
        }
        Err(e) => {
            report(&format!("error: {e}"));
            ExitCode::FAILURE
        }
    }
}
```

- [ ] **Step 8: 运行测试，确认通过（本机与三平台 CI）**

Run: `cargo test -p berth-pty`
Expected: 本机（macOS）全部 PASS：`survival.rs` 23 个、`socket.rs` 7 个，加上之前的 `protocol.rs` 8 个、`spawn.rs` 7 个、`pty_unix.rs` 13 个（另有 1 个 ignored）。运行结束后 `default_dir()` 下没有残留的 `t<进程号>-*.sock`，也没有残留的 `berth-pty` 进程。Windows 上 `survival.rs` 为 16 个、`socket.rs` 为 2 个（其余测试只在 Unix 上编译）。

推送后看三平台 CI。Windows 的测试没有在本机运行过：若 Windows 上同一个 Named Pipe 连接的并发读写被串行化、导致存活测试挂起（读帧线程阻塞在读，发送线程的写被卡住），把协议改为每个客户端两条连接（输入一条、输出一条，用 Hello 之后的一个新帧类型给出连接 ID 来配对），并在 spike-report 中记录；`SpawnedHolder::job_breakaway` 在 CI 上的取值也记入 spike-report。

- [ ] **Step 9: 确认 Windows 可以编译（本机没有 Windows 时）**

Run: `cargo check -p berth-pty --target x86_64-pc-windows-msvc --all-targets`（若本机未安装该 target，跳过此步，以 CI 的 windows 作业为准）
Expected: 编译通过。这只是类型检查，不代表 Windows 上的行为已经验证。

- [ ] **Step 10: clippy 与提交**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings`
Expected: 无输出差异，无警告。

```bash
git add Cargo.toml Cargo.lock crates/berth-pty
git commit -m "feat(berth-pty): 持有进程主循环、客户端与存活测试"
```

---

### Task 9: berth-rec 录制器与信号扫描

**Files:**
- Create: `tools/berth-rec/Cargo.toml`、`tools/berth-rec/src/lib.rs`、`tools/berth-rec/src/main.rs`
- Modify: `Cargo.toml`（workspace members 加 `tools/berth-rec`；`[workspace.dependencies]` 加 `berth-pty`、`serde_json`）
- Test: `tools/berth-rec/tests/rec.rs`（格式与扫描）、`tools/berth-rec/tests/cli.rs`（驱动可执行文件；`record` 的用例仅 Unix）

**Interfaces:**
- Consumes: Task 6 的 `Pty`（Unix；用到 `spawn` / `reader` / `writer` / `resize` / `wait` / `kill_tree`）、Task 5 的 `SpawnSpec`（`env` 是子进程的完整环境，berth-rec 传入 `std::env::vars_os()` 的全部内容，子进程看到的 `TERM` 等与外层终端一致）
- Produces（计划 4 与 S4 的回放测试依赖 `.berthrec` 格式）：
  - `berth_rec::{Header, Record, RecWriter, read_all, public_env, scan, summarize, Finding, Kind, Probe, ProbeSummary, DIR_OUTPUT, DIR_INPUT, DIR_RESIZE, MAX_RECORD_LEN, HEADER_ENV}`
  - `.berthrec` = 一行 JSON 头 `{"v":1,"app","version","cols","rows","env":{…},"platform"}` + 记录流 `[t_ms: u32 LE][dir: u8][len: u32 LE][bytes]`（docs/11 第 1.1 节）；resize 记录的 bytes 为 `cols: u16 LE + rows: u16 LE`；单条记录的 bytes 不超过 `MAX_RECORD_LEN`（1 MiB）
  - 头里的 `env` 只含 `HEADER_ENV` 列出且已设置的变量（`TERM`、`TERM_PROGRAM`、`TERM_PROGRAM_VERSION`、`COLORTERM`、`LANG`、`LC_ALL`），不记录其余环境变量
  - `RecWriter`：头和每条记录各是一次写入并立即 flush，录制进程在任何时刻被结束，文件里都是完整的头和完整的记录
  - `read_all(r) -> io::Result<(serde_json::Value, Vec<Record>)>`：头不是 `"v":1` 的 JSON 对象、方向未知、长度超限、记录被截断都返回错误
  - `scan(records: &[Record]) -> Vec<Finding>`，`Finding { t_ms, kind, payload }`：输出方向找 OSC 7501 / 9 / 777 / 99 / 133 / 0 / 2（`Kind::Osc`）、DEC 2026 开关（`Kind::SyncOutput`）和终端查询（`Kind::Query(Probe)`：OSC 7501 `?` 探测、DA1、DA2、XTVERSION、DECRQM、Kitty 键盘查询、OSC 10/11/12 颜色查询、DSR）；输入方向找这些查询的应答（`Kind::Reply(Probe)`）。`t_ms` 取序列最后一个字节所在记录的时间戳
  - `summarize(findings) -> Vec<ProbeSummary>`：每种查询发出几次、收到几次应答
  - 可执行文件 `berth-rec record --app NAME [--app-version V] [--out FILE] -- CMD...`（仅 Unix）：stdin 必须是终端（否则不建文件、不起子进程，退出码 1）；子进程正常结束时退出码与子进程相同；收到 SIGINT / SIGTERM / SIGHUP 时恢复终端、结束子进程组、以 128 + 信号编号退出，录制文件完整到收到信号的那一刻；参数错误退出码 2
  - 可执行文件 `berth-rec scan FILE`（全平台）：第 1 行是 JSON 头；之后每条发现一行 `t_ms<TAB>kind<TAB>payload`，kind 为 `osc-<code>` / `dec-2026` / `query-<名称>` / `reply-<名称>` / `osc-overlong`；最后固定 8 行 `summary<TAB><名称><TAB>queries=N<TAB>replies=M`，名称依次为 `osc-7501`、`da1`、`da2`、`xtversion`、`decrqm`、`kitty-keyboard`、`osc-color`、`dsr`。文件损坏或版本不认识时只向 stderr 报错，退出码 1

- [ ] **Step 1: 建 crate，加入 workspace**

根 `Cargo.toml` 的 `members` 改为：

```toml
members = ["crates/*", "tools/berth-rec"]
```

根 `Cargo.toml` 的 `[workspace.dependencies]` 追加：

```toml
serde_json = "1"
```

这一步的 crate 只有库，先只声明库用到的依赖（Step 6 再补上录制器的依赖）。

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

[lints]
workspace = true
```

- [ ] **Step 2: 写失败的测试（格式与扫描）**

`tools/berth-rec/tests/rec.rs`：

```rust
use berth_rec::{
    DIR_INPUT, DIR_OUTPUT, DIR_RESIZE, Finding, Header, Kind, MAX_RECORD_LEN, Probe, RecWriter,
    Record, public_env, read_all, scan, summarize,
};
use std::cell::RefCell;
use std::ffi::OsString;
use std::io::{self, BufWriter, Cursor, Write};
use std::rc::Rc;

fn header() -> Header {
    Header {
        app: "claude-code".into(),
        version: "1.2.3".into(),
        cols: 120,
        rows: 40,
        platform: "macos".into(),
        env: vec![("TERM".into(), "xterm-ghostty".into())],
    }
}

fn out(t_ms: u32, bytes: &[u8]) -> Record {
    Record {
        t_ms,
        dir: DIR_OUTPUT,
        bytes: bytes.to_vec(),
    }
}

fn inp(t_ms: u32, bytes: &[u8]) -> Record {
    Record {
        t_ms,
        dir: DIR_INPUT,
        bytes: bytes.to_vec(),
    }
}

fn finding(t_ms: u32, kind: Kind, payload: &str) -> Finding {
    Finding {
        t_ms,
        kind,
        payload: payload.into(),
    }
}

fn osc9(t_ms: u32, payload: &str) -> Finding {
    finding(t_ms, Kind::Osc("9"), payload)
}

/// 一份合法文件的字节：头 + 一条 5 字节的输出记录。
fn valid_file() -> Vec<u8> {
    let mut buf = Vec::new();
    RecWriter::new(&mut buf, &header())
        .unwrap()
        .record(DIR_OUTPUT, b"hello")
        .unwrap();
    buf
}

/// 只有 flush 过的字节才会出现在 `0` 里（外面套 `BufWriter` 使用）。
#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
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
    let (head, records) = read_all(Cursor::new(buf)).unwrap();
    assert_eq!(head["v"], 1);
    assert_eq!(head["app"], "claude-code");
    assert_eq!(head["version"], "1.2.3");
    assert_eq!(head["cols"], 120);
    assert_eq!(head["rows"], 40);
    assert_eq!(head["platform"], "macos");
    assert_eq!(head["env"], serde_json::json!({ "TERM": "xterm-ghostty" }));
    assert_eq!(records.len(), 3);
    assert_eq!(records[0].dir, DIR_OUTPUT);
    assert_eq!(records[0].bytes, b"hello");
    assert_eq!(records[2].bytes, vec![100, 0, 30, 0]);
    assert!(records[0].t_ms <= records[2].t_ms);
}

#[test]
fn header_and_every_record_reach_the_sink_immediately() {
    let sink = Shared::default();
    let mut w = RecWriter::new(BufWriter::new(sink.clone()), &header()).unwrap();
    let after_header = sink.0.borrow().len();
    assert!(after_header > 0, "header must be flushed by RecWriter::new");
    assert_eq!(sink.0.borrow().last(), Some(&b'\n'));
    w.record(DIR_OUTPUT, b"hello").unwrap();
    assert_eq!(sink.0.borrow().len(), after_header + 9 + 5);
    w.record(DIR_INPUT, b"\r").unwrap();
    assert_eq!(sink.0.borrow().len(), after_header + 9 + 5 + 9 + 1);
    let (_, records) = read_all(Cursor::new(sink.0.borrow().clone())).unwrap();
    assert_eq!(records.len(), 2);
}

#[test]
fn public_env_keeps_only_the_allow_list() {
    let vars = [
        ("TERM_PROGRAM", "ghostty"),
        ("ANTHROPIC_API_KEY", "sk-secret"),
        ("TERM", "xterm-ghostty"),
        ("HOME", "/Users/someone"),
        ("LC_ALL", "en_US.UTF-8"),
    ]
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    assert_eq!(
        public_env(vars),
        vec![
            ("LC_ALL".to_string(), "en_US.UTF-8".to_string()),
            ("TERM".to_string(), "xterm-ghostty".to_string()),
            ("TERM_PROGRAM".to_string(), "ghostty".to_string()),
        ]
    );
}

#[test]
fn truncated_record_is_an_error() {
    let mut buf = valid_file();
    buf.truncate(buf.len() - 2);
    assert!(read_all(Cursor::new(buf)).is_err());
}

#[test]
fn oversized_length_field_is_an_error_not_an_allocation() {
    let mut buf = valid_file();
    let len_at = buf.len() - 5 - 4;
    buf[len_at..len_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let err = read_all(Cursor::new(buf)).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("exceeds limit"), "{err}");

    let mut sink = Vec::new();
    let mut w = RecWriter::new(&mut sink, &header()).unwrap();
    assert!(
        w.record(DIR_OUTPUT, &vec![0u8; MAX_RECORD_LEN + 1])
            .is_err()
    );
}

#[test]
fn unknown_direction_is_an_error() {
    let mut buf = valid_file();
    let dir_at = buf.len() - 5 - 5;
    buf[dir_at] = 7;
    let err = read_all(Cursor::new(buf)).unwrap_err();
    assert!(err.to_string().contains("unknown direction 7"), "{err}");
}

#[test]
fn header_must_be_version_1() {
    for head in [
        "{\"v\":2,\"app\":\"x\"}\n",
        "{\"app\":\"x\"}\n",
        "[1]\n",
        "not json\n",
        "",
        "{\"v\":1}",
    ] {
        let err = read_all(Cursor::new(head.as_bytes().to_vec())).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{head:?}");
    }
    assert!(read_all(Cursor::new(b"{\"v\":1}\n".to_vec())).is_ok());
}

#[test]
fn scan_finds_agent_signals_in_output_only() {
    let records = vec![
        out(10, b"\x1b]7501;state=working:app=claude\x1b\\"),
        out(20, b"\x1b]9;Task done\x07"),
        out(30, b"\x1b]777;notify;Title;Body\x07\x1b]99;i=1;hi\x1b\\"),
        out(40, b"\x1b]133;A\x07\x1b]2;my title\x07\x1b]0;icon\x07"),
        out(50, b"\x1b[?2026h...\x1b[?2026l"),
        out(60, b"\x1b]8;;https://example.com\x07\x1b[?25l\x1b[1;31m"),
        inp(70, b"\x1b]9;typed by user\x07\x1b[?2026h"),
    ];
    assert_eq!(
        scan(&records),
        vec![
            finding(10, Kind::Osc("7501"), "state=working:app=claude"),
            finding(20, Kind::Osc("9"), "Task done"),
            finding(30, Kind::Osc("777"), "notify;Title;Body"),
            finding(30, Kind::Osc("99"), "i=1;hi"),
            finding(40, Kind::Osc("133"), "A"),
            finding(40, Kind::Osc("2"), "my title"),
            finding(40, Kind::Osc("0"), "icon"),
            finding(50, Kind::SyncOutput, "on"),
            finding(50, Kind::SyncOutput, "off"),
        ]
    );
}

#[test]
fn scan_handles_sequences_split_across_records() {
    let records = vec![
        out(1, b"\x1b]75"),
        out(2, b"01;state=done\x1b"),
        inp(3, b"\x1b[?62"),
        out(4, b"\\\x1b"),
        out(5, b"[?20"),
        inp(6, b";4c"),
        out(7, b"26h\x1b"),
        out(8, b"]9;a"),
        out(9, b"\x07"),
    ];
    assert_eq!(
        scan(&records),
        vec![
            finding(4, Kind::Osc("7501"), "state=done"),
            finding(6, Kind::Reply(Probe::Da1), "?62;4c"),
            finding(7, Kind::SyncOutput, "on"),
            osc9(9, "a"),
        ]
    );
}

#[test]
fn scan_resyncs_after_an_unterminated_osc() {
    // 没有终结符的 OSC：下一个 ESC 开始新序列。
    let records = vec![
        out(1, b"\x1b]9;lost\r\nplain text\r\n"),
        out(2, b"\x1b]9;real\x07"),
    ];
    assert_eq!(scan(&records), vec![osc9(2, "real")]);

    // 一直没有 ESC：超过长度上限后报告一次并回到 Ground，后面的序列照常识别。
    let mut long = b"\x1b]9;lost".to_vec();
    long.extend(std::iter::repeat_n(b'x', 5000));
    long.extend_from_slice(b"\x07tail\x1b]9;real\x07\x1b[?2026h");
    let found = scan(&[out(3, &long)]);
    assert_eq!(found.len(), 3, "{found:?}");
    assert_eq!(found[0].kind, Kind::OscOverlong);
    assert!(found[0].payload.starts_with("9;lost"), "{found:?}");
    assert_eq!(
        found[1..],
        [osc9(3, "real"), finding(3, Kind::SyncOutput, "on")]
    );

    // 文件结束时仍未终结：不报告。
    assert_eq!(scan(&[out(4, b"\x1b]9;never finished")]), vec![]);
}

#[test]
fn scan_does_not_let_a_stray_osc_swallow_the_next_one() {
    let records = vec![
        out(1, b"\x1b]\x1b]9;real\x07"),
        out(2, b"\x1b]2;junk\x1b\x1b]9;again\x1b\\"),
    ];
    assert_eq!(scan(&records), vec![osc9(1, "real"), osc9(2, "again")]);
}

#[test]
fn scan_aborts_osc_and_csi_on_can_and_sub() {
    let records = vec![
        out(1, b"\x1b]9;aborted\x18\x1b]9;one\x07"),
        out(2, b"\x1b]9;aborted\x1atext\x07\x1b]9;two\x07"),
        out(3, b"\x1b[?2026\x18h\x1b[?2026\x1al"),
    ];
    assert_eq!(scan(&records), vec![osc9(1, "one"), osc9(2, "two")]);
}

#[test]
fn scan_finds_dec_2026_among_multiple_params() {
    let records = vec![
        out(1, b"\x1b[?2026;1004h"),
        out(2, b"\x1b[?1004;2026l"),
        out(3, b"\x1b[?25;2026;1049h"),
        out(4, b"\x1b[?12026h\x1b[?20260l\x1b[2026h\x1b[?1004h"),
    ];
    assert_eq!(
        scan(&records),
        vec![
            finding(1, Kind::SyncOutput, "on"),
            finding(2, Kind::SyncOutput, "off"),
            finding(3, Kind::SyncOutput, "on"),
        ]
    );
}

#[test]
fn scan_reports_terminal_queries_and_replies() {
    let records = vec![
        out(1, b"\x1b]7501;?\x1b\\\x1b[c"),
        inp(
            2,
            b"\x1b]7501;?:states=idle,working:kinds=permission\x1b\\\x1b[?62;4c",
        ),
        out(3, b"\x1b[0c\x1b[>c\x1b[>0c\x1b[>q\x1b[>0q"),
        inp(4, b"\x1b[>1;10;0c\x1bP>|ghostty 1.2.0\x1b\\"),
        out(5, b"\x1b[?2026$p\x1b[?u"),
        inp(6, b"\x1b[?2026;2$y\x1b[?1u"),
        out(7, b"\x1b]10;?\x07\x1b]11;?\x1b\\\x1b]12;?\x07"),
        inp(8, b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\"),
        out(9, b"\x1b[5n\x1b[6n"),
        inp(10, b"\x1b[0n\x1b[12;40R"),
        // 不是查询 / 应答的相似序列。
        out(
            11,
            b"\x1b[1c\x1b[?1u\x1b[>1u\x1b[4n\x1b]11;#000000\x07\x1bP+q544e\x1b\\",
        ),
        inp(12, b"\x1b[A\x1b[97;5u\x1b[R\x1bOP"),
    ];
    let found = scan(&records);
    assert_eq!(
        found,
        vec![
            finding(1, Kind::Query(Probe::Osc7501), "7501;?"),
            finding(1, Kind::Query(Probe::Da1), "c"),
            finding(
                2,
                Kind::Reply(Probe::Osc7501),
                "7501;?:states=idle,working:kinds=permission"
            ),
            finding(2, Kind::Reply(Probe::Da1), "?62;4c"),
            finding(3, Kind::Query(Probe::Da1), "0c"),
            finding(3, Kind::Query(Probe::Da2), ">c"),
            finding(3, Kind::Query(Probe::Da2), ">0c"),
            finding(3, Kind::Query(Probe::XtVersion), ">q"),
            finding(3, Kind::Query(Probe::XtVersion), ">0q"),
            finding(4, Kind::Reply(Probe::Da2), ">1;10;0c"),
            finding(4, Kind::Reply(Probe::XtVersion), ">|ghostty 1.2.0"),
            finding(5, Kind::Query(Probe::Decrqm), "?2026$p"),
            finding(5, Kind::Query(Probe::KittyKeyboard), "?u"),
            finding(6, Kind::Reply(Probe::Decrqm), "?2026;2$y"),
            finding(6, Kind::Reply(Probe::KittyKeyboard), "?1u"),
            finding(7, Kind::Query(Probe::OscColor), "10;?"),
            finding(7, Kind::Query(Probe::OscColor), "11;?"),
            finding(7, Kind::Query(Probe::OscColor), "12;?"),
            finding(8, Kind::Reply(Probe::OscColor), "11;rgb:1e1e/1e1e/2e2e"),
            finding(9, Kind::Query(Probe::Dsr), "5n"),
            finding(9, Kind::Query(Probe::Dsr), "6n"),
            finding(10, Kind::Reply(Probe::Dsr), "0n"),
            finding(10, Kind::Reply(Probe::Dsr), "12;40R"),
        ]
    );

    let summary: Vec<(&str, usize, usize)> = summarize(&found)
        .iter()
        .map(|s| (s.probe.name(), s.queries, s.replies))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("osc-7501", 1, 1),
            ("da1", 2, 1),
            ("da2", 2, 1),
            ("xtversion", 2, 1),
            ("decrqm", 1, 1),
            ("kitty-keyboard", 1, 1),
            ("osc-color", 3, 1),
            ("dsr", 2, 2),
        ]
    );
}

#[test]
fn finding_display_is_one_tab_separated_line() {
    assert_eq!(
        finding(1234, Kind::Osc("7501"), "state=done").to_string(),
        "1234\tosc-7501\tstate=done"
    );
    assert_eq!(
        finding(5, Kind::SyncOutput, "on").to_string(),
        "5\tdec-2026\ton"
    );
    assert_eq!(
        finding(6, Kind::Query(Probe::XtVersion), ">0q").to_string(),
        "6\tquery-xtversion\t>0q"
    );
    assert_eq!(
        finding(7, Kind::Reply(Probe::Da1), "?62;4c").to_string(),
        "7\treply-da1\t?62;4c"
    );
    assert_eq!(
        finding(8, Kind::OscOverlong, "52;c;AAAA").to_string(),
        "8\tosc-overlong\t52;c;AAAA"
    );
    assert_eq!(
        finding(9, Kind::Osc("2"), "a\tb\r\nc 标题").to_string(),
        "9\tosc-2\ta\\tb\\r\\nc 标题"
    );
}
```

- [ ] **Step 3: 运行测试，确认失败**

Run: `cargo test -p berth-rec`
Expected: 编译失败：``unresolved import `berth_rec` ``（`src/lib.rs` 还不存在）。

- [ ] **Step 4: 实现 lib.rs**

扫描器是一台按字节推进的小状态机，输出、输入两个方向各一台，所以序列可以跨记录；它只认本工具关心的序列，不引入任何第三方 VT 解析库。规则：ESC 在任何状态下都开始新序列（OSC / DCS 正文里紧跟 `\` 的 ESC 是终结符 ST）；CAN、SUB 中止当前序列；OSC 正文超过 4096 字节仍未结束时报告一条 `osc-overlong` 并回到初始状态。

`tools/berth-rec/src/lib.rs`：

```rust
//! `.berthrec` 录制格式（docs/11 第 1.1 节）与 agent 信号扫描（docs/15 第 2 节）。
//! 扫描器是手写的小状态机，只认本工具关心的序列，不是完整的 VT 解析器。

use std::ffi::OsString;
use std::fmt;
use std::io::{self, BufRead, Read, Write};
use std::time::Instant;

pub const DIR_OUTPUT: u8 = 0;
pub const DIR_INPUT: u8 = 1;
pub const DIR_RESIZE: u8 = 2;

/// 单条记录正文的上限；读到更大的长度字段视为文件损坏。
pub const MAX_RECORD_LEN: usize = 1 << 20;

/// 头里 `env` 只记录这几个公开变量：agent 发什么取决于外层终端是谁。
pub const HEADER_ENV: [&str; 6] = [
    "TERM",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "COLORTERM",
    "LANG",
    "LC_ALL",
];

const MAX_HEADER_LEN: u64 = 64 * 1024;
/// OSC / DCS 正文上限（OSC 7501 规定整条序列不超过 4096 字节）。
const MAX_STRING_LEN: usize = 4096;
const MAX_CSI_LEN: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub app: String,
    pub version: String,
    pub cols: u16,
    pub rows: u16,
    pub platform: String,
    pub env: Vec<(String, String)>,
}

/// 从完整环境里挑出 `HEADER_ENV` 列出的变量，其余一律不进录制文件。
pub fn public_env(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = vars
        .into_iter()
        .filter(|(k, _)| HEADER_ENV.iter().any(|allowed| k == allowed))
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    env.sort();
    env
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub t_ms: u32,
    pub dir: u8,
    pub bytes: Vec<u8>,
}

/// 头和每条记录都是一次 `write_all` 加一次 `flush`：
/// 录制进程在任何时刻被杀，文件里都是完整的头和完整的记录。
pub struct RecWriter<W: Write> {
    w: W,
    start: Instant,
}

impl<W: Write> RecWriter<W> {
    pub fn new(mut w: W, h: &Header) -> io::Result<RecWriter<W>> {
        let env: serde_json::Map<String, serde_json::Value> = h
            .env
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::from(v.as_str())))
            .collect();
        let head = serde_json::json!({
            "v": 1,
            "app": h.app,
            "version": h.version,
            "cols": h.cols,
            "rows": h.rows,
            "env": env,
            "platform": h.platform,
        });
        w.write_all(format!("{head}\n").as_bytes())?;
        w.flush()?;
        Ok(RecWriter {
            w,
            start: Instant::now(),
        })
    }

    pub fn record(&mut self, dir: u8, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > MAX_RECORD_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "record too large",
            ));
        }
        let t = self.start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        let mut rec = Vec::with_capacity(9 + bytes.len());
        rec.extend_from_slice(&t.to_le_bytes());
        rec.push(dir);
        rec.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        rec.extend_from_slice(bytes);
        self.w.write_all(&rec)?;
        self.w.flush()
    }
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// 读出头和全部记录。头不是 `"v":1` 的 JSON 对象、方向未知、长度超限、记录被截断都是错误。
pub fn read_all(mut r: impl BufRead) -> io::Result<(serde_json::Value, Vec<Record>)> {
    let mut line = Vec::new();
    r.by_ref()
        .take(MAX_HEADER_LEN)
        .read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(invalid("missing header line"));
    }
    let head: serde_json::Value =
        serde_json::from_slice(&line).map_err(|e| invalid(format!("bad header: {e}")))?;
    if head.get("v").and_then(serde_json::Value::as_u64) != Some(1) {
        return Err(invalid("unsupported .berthrec version (expected \"v\":1)"));
    }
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
        if dir > DIR_RESIZE {
            return Err(invalid(format!(
                "record {}: unknown direction {dir}",
                records.len()
            )));
        }
        if len > MAX_RECORD_LEN {
            return Err(invalid(format!(
                "record {}: length {len} exceeds limit",
                records.len()
            )));
        }
        let mut bytes = vec![0u8; len];
        r.read_exact(&mut bytes)?;
        records.push(Record { t_ms, dir, bytes });
    }
    Ok((head, records))
}

/// 程序向终端发出的查询；终端的应答出现在输入方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    /// `OSC 7501 ; ? ST`，应答 `OSC 7501 ; ? : … ST`
    Osc7501,
    /// `CSI c` / `CSI 0 c`，应答 `CSI ? … c`
    Da1,
    /// `CSI > c` / `CSI > 0 c`，应答 `CSI > … c`
    Da2,
    /// `CSI > q` / `CSI > 0 q`，应答 `DCS > | … ST`
    XtVersion,
    /// `CSI ? Ps $ p`，应答 `CSI ? … $ y`
    Decrqm,
    /// `CSI ? u`，应答 `CSI ? … u`
    KittyKeyboard,
    /// `OSC 10/11/12 ; ? ST`，应答 `OSC 10/11/12 ; rgb:… ST`
    OscColor,
    /// `CSI 5 n` / `CSI 6 n`，应答 `CSI 0 n` / `CSI 3 n` / `CSI 行 ; 列 R`
    Dsr,
}

impl Probe {
    pub const ALL: [Probe; 8] = [
        Probe::Osc7501,
        Probe::Da1,
        Probe::Da2,
        Probe::XtVersion,
        Probe::Decrqm,
        Probe::KittyKeyboard,
        Probe::OscColor,
        Probe::Dsr,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Probe::Osc7501 => "osc-7501",
            Probe::Da1 => "da1",
            Probe::Da2 => "da2",
            Probe::XtVersion => "xtversion",
            Probe::Decrqm => "decrqm",
            Probe::KittyKeyboard => "kitty-keyboard",
            Probe::OscColor => "osc-color",
            Probe::Dsr => "dsr",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 输出方向的 OSC 7501 / 9 / 777 / 99 / 133 / 0 / 2；payload 是第一个 `;` 之后的正文。
    Osc(&'static str),
    /// DEC 2026 同步输出；payload 是 `on` 或 `off`。
    SyncOutput,
    /// 输出方向的终端查询；payload 是去掉引导符的序列原文（如 `>0q`、`?2026$p`、`11;?`）。
    Query(Probe),
    /// 输入方向的终端应答；payload 同上（如 `?62;4c`、`>|xterm(388)`）。
    Reply(Probe),
    /// 输出方向超过长度上限仍未结束的 OSC；payload 是开头 32 字节。
    OscOverlong,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// 序列最后一个字节所在记录的时间戳。
    pub t_ms: u32,
    pub kind: Kind,
    pub payload: String,
}

/// 一行一条：`t_ms<TAB>kind<TAB>payload`，payload 里的控制字符转义。
impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\t", self.t_ms)?;
        match self.kind {
            Kind::Osc(code) => write!(f, "osc-{code}")?,
            Kind::SyncOutput => write!(f, "dec-2026")?,
            Kind::Query(p) => write!(f, "query-{}", p.name())?,
            Kind::Reply(p) => write!(f, "reply-{}", p.name())?,
            Kind::OscOverlong => write!(f, "osc-overlong")?,
        }
        write!(f, "\t")?;
        for c in self.payload.chars() {
            if c.is_control() {
                write!(f, "{}", c.escape_default())?;
            } else {
                write!(f, "{c}")?;
            }
        }
        Ok(())
    }
}

/// 每种查询发出了几次、收到几次应答。`scan` 子命令据此打印末尾的 summary 行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeSummary {
    pub probe: Probe,
    pub queries: usize,
    pub replies: usize,
}

pub fn summarize(findings: &[Finding]) -> Vec<ProbeSummary> {
    let count = |kind: Kind| findings.iter().filter(|f| f.kind == kind).count();
    Probe::ALL
        .iter()
        .map(|&probe| ProbeSummary {
            probe,
            queries: count(Kind::Query(probe)),
            replies: count(Kind::Reply(probe)),
        })
        .collect()
}

const OSC_SIGNALS: [&str; 7] = ["7501", "9", "777", "99", "133", "0", "2"];

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    Csi,
    /// OSC 或 DCS 的正文。
    Str,
    /// 正文里遇到 ESC：后面是 `\` 则正常结束，否则这个 ESC 开始新序列。
    StrEsc,
}

/// 一个方向一台状态机，逐字节喂入，所以序列可以跨记录、跨读块。
struct Scanner {
    input: bool,
    state: State,
    dcs: bool,
    buf: Vec<u8>,
}

impl Scanner {
    fn new(input: bool) -> Scanner {
        Scanner {
            input,
            state: State::Ground,
            dcs: false,
            buf: Vec::new(),
        }
    }

    fn feed(&mut self, t_ms: u32, bytes: &[u8], found: &mut Vec<Finding>) {
        for &b in bytes {
            self.step(t_ms, b, found);
        }
    }

    fn step(&mut self, t_ms: u32, b: u8, found: &mut Vec<Finding>) {
        match self.state {
            State::Ground => {
                if b == ESC {
                    self.state = State::Esc;
                }
            }
            State::Esc => self.escape(b),
            State::Csi => match b {
                ESC => self.state = State::Esc,
                CAN | SUB => self.state = State::Ground,
                0x40..=0x7e => {
                    self.csi(t_ms, b, found);
                    self.state = State::Ground;
                }
                0x20..=0x3f if self.buf.len() < MAX_CSI_LEN => self.buf.push(b),
                // 其余 C0 控制字符在 CSI 中途不打断序列。
                0x00..=0x1f | 0x7f => {}
                _ => self.state = State::Ground,
            },
            State::Str => match b {
                BEL if !self.dcs => {
                    self.string(t_ms, found);
                    self.state = State::Ground;
                }
                ESC => self.state = State::StrEsc,
                CAN | SUB => self.state = State::Ground,
                _ if self.buf.len() < MAX_STRING_LEN => self.buf.push(b),
                _ => {
                    // 超长：放弃这条序列，回到 Ground 重新同步，不吞掉后面的内容。
                    if !self.input && !self.dcs {
                        let head = String::from_utf8_lossy(&self.buf[..32]).into_owned();
                        found.push(Finding {
                            t_ms,
                            kind: Kind::OscOverlong,
                            payload: head,
                        });
                    }
                    self.state = State::Ground;
                }
            },
            State::StrEsc => {
                if b == b'\\' {
                    self.string(t_ms, found);
                    self.state = State::Ground;
                } else {
                    self.escape(b);
                }
            }
        }
    }

    /// ESC 之后的一个字节。
    fn escape(&mut self, b: u8) {
        self.buf.clear();
        self.state = match b {
            b'[' => State::Csi,
            b']' => {
                self.dcs = false;
                State::Str
            }
            b'P' => {
                self.dcs = true;
                State::Str
            }
            ESC => State::Esc,
            _ => State::Ground,
        };
    }

    /// 一条完整的 OSC 或 DCS。
    fn string(&self, t_ms: u32, found: &mut Vec<Finding>) {
        let text = String::from_utf8_lossy(&self.buf);
        let mut push = |kind, payload: &str| {
            found.push(Finding {
                t_ms,
                kind,
                payload: payload.to_string(),
            });
        };
        if self.dcs {
            if self.input && text.starts_with(">|") {
                push(Kind::Reply(Probe::XtVersion), &text);
            }
            return;
        }
        let (code, body) = text.split_once(';').unwrap_or((&text, ""));
        let color = matches!(code, "10" | "11" | "12");
        if self.input {
            if code == "7501" && body.starts_with('?') {
                push(Kind::Reply(Probe::Osc7501), &text);
            } else if color {
                push(Kind::Reply(Probe::OscColor), &text);
            }
        } else if code == "7501" && body == "?" {
            push(Kind::Query(Probe::Osc7501), &text);
        } else if color && body.starts_with('?') {
            push(Kind::Query(Probe::OscColor), &text);
        } else if let Some(code) = OSC_SIGNALS.iter().find(|c| **c == code) {
            push(Kind::Osc(code), body);
        }
    }

    /// 一条完整的 CSI：`self.buf` 是参数与中间字节，`fin` 是终结字节。
    fn csi(&self, t_ms: u32, fin: u8, found: &mut Vec<Finding>) {
        let params = String::from_utf8_lossy(&self.buf);
        let params = params.as_ref();
        let private = params.starts_with('?');
        let kind = if self.input {
            match fin {
                b'c' if private => Kind::Reply(Probe::Da1),
                b'c' if params.starts_with('>') => Kind::Reply(Probe::Da2),
                b'y' if private && params.ends_with('$') => Kind::Reply(Probe::Decrqm),
                b'u' if private => Kind::Reply(Probe::KittyKeyboard),
                b'n' if matches!(params, "0" | "3") => Kind::Reply(Probe::Dsr),
                // 光标位置报告。带修饰键的 F3 也是这个形状，这里无法区分。
                b'R' if is_cursor_report(params) => Kind::Reply(Probe::Dsr),
                _ => return,
            }
        } else {
            match (fin, params) {
                (b'h' | b'l', _) if private && params[1..].split(';').any(|p| p == "2026") => {
                    let payload = if fin == b'h' { "on" } else { "off" }.to_string();
                    found.push(Finding {
                        t_ms,
                        kind: Kind::SyncOutput,
                        payload,
                    });
                    return;
                }
                (b'c', "" | "0") => Kind::Query(Probe::Da1),
                (b'c', ">" | ">0") => Kind::Query(Probe::Da2),
                (b'q', ">" | ">0") => Kind::Query(Probe::XtVersion),
                (b'p', _) if private && params.ends_with('$') => Kind::Query(Probe::Decrqm),
                (b'u', "?") => Kind::Query(Probe::KittyKeyboard),
                (b'n', "5" | "6") => Kind::Query(Probe::Dsr),
                _ => return,
            }
        };
        found.push(Finding {
            t_ms,
            kind,
            payload: format!("{params}{}", fin as char),
        });
    }
}

fn is_cursor_report(params: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    params
        .split_once(';')
        .is_some_and(|(row, col)| digits(row) && digits(col))
}

/// 按记录顺序扫描：输出方向找 agent 信号与终端查询，输入方向找终端应答。
pub fn scan(records: &[Record]) -> Vec<Finding> {
    let mut output = Scanner::new(false);
    let mut input = Scanner::new(true);
    let mut found = Vec::new();
    for r in records {
        match r.dir {
            DIR_OUTPUT => output.feed(r.t_ms, &r.bytes, &mut found),
            DIR_INPUT => input.feed(r.t_ms, &r.bytes, &mut found),
            _ => {}
        }
    }
    found
}
```

- [ ] **Step 5: 运行测试，确认通过**

Run: `cargo test -p berth-rec`
Expected: `tests/rec.rs` 的 15 个测试全部 PASS。

- [ ] **Step 6: 写失败的测试（可执行文件）**

补上录制器（仅 Unix）的依赖。

根 `Cargo.toml` 的 `[workspace.dependencies]` 追加：

```toml
berth-pty = { path = "crates/berth-pty" }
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
libc = { workspace = true }
rustix = { workspace = true, features = ["termios", "stdio"] }

[lints]
workspace = true
```

`record` 的用例用 Task 6 的 `Pty` 开一个 PTY，在里面运行真实的 `berth-rec record`：被录制的命令用 `kill -<信号> $PPID` 给 berth-rec 发信号（它的父进程就是 berth-rec），外层脚本比较前后的终端设置并打印退出码。

`tools/berth-rec/tests/cli.rs`：

```rust
//! 驱动真实的 `berth-rec` 可执行文件。`record` 的用例把它放进一个 PTY 里运行（仅 Unix）。

use berth_rec::{DIR_INPUT, DIR_OUTPUT, Header, RecWriter};
use std::fs::File;
use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_berth-rec");

fn tmp(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
fn scan_prints_header_findings_and_summary() {
    let path = tmp("scan-ok.berthrec.local");
    let header = Header {
        app: "demo".into(),
        version: "1.0".into(),
        cols: 80,
        rows: 24,
        platform: "macos".into(),
        env: vec![("TERM".into(), "xterm-256color".into())],
    };
    let mut w = RecWriter::new(File::create(&path).unwrap(), &header).unwrap();
    w.record(DIR_OUTPUT, b"\x1b]7501;state=working\x07\x1b[c")
        .unwrap();
    w.record(DIR_INPUT, b"\x1b[?62;4c").unwrap();
    drop(w);

    let out = Command::new(BIN).arg("scan").arg(&path).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines[0],
        r#"{"app":"demo","cols":80,"env":{"TERM":"xterm-256color"},"platform":"macos","rows":24,"v":1,"version":"1.0"}"#
    );
    // 每条发现：t_ms<TAB>kind<TAB>payload（t_ms 随运行变化，这里去掉）。
    let findings: Vec<&str> = lines[1..4]
        .iter()
        .map(|l| l.split_once('\t').expect("t_ms column").1)
        .collect();
    assert_eq!(
        findings,
        [
            "osc-7501\tstate=working",
            "query-da1\tc",
            "reply-da1\t?62;4c"
        ]
    );
    assert_eq!(
        lines[4..],
        [
            "summary\tosc-7501\tqueries=0\treplies=0",
            "summary\tda1\tqueries=1\treplies=1",
            "summary\tda2\tqueries=0\treplies=0",
            "summary\txtversion\tqueries=0\treplies=0",
            "summary\tdecrqm\tqueries=0\treplies=0",
            "summary\tkitty-keyboard\tqueries=0\treplies=0",
            "summary\tosc-color\tqueries=0\treplies=0",
            "summary\tdsr\tqueries=0\treplies=0",
        ]
    );
}

#[test]
fn scan_fails_on_malformed_files() {
    let truncated = tmp("scan-truncated.berthrec.local");
    std::fs::write(
        &truncated,
        b"{\"v\":1}\n\x00\x00\x00\x00\x00\x05\x00\x00\x00he",
    )
    .unwrap();
    let future = tmp("scan-v2.berthrec.local");
    std::fs::write(&future, b"{\"v\":2}\n").unwrap();
    let missing = tmp("scan-missing.berthrec.local");
    for path in [truncated, future, missing] {
        let out = Command::new(BIN).arg("scan").arg(&path).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{path:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{path:?}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).starts_with("berth-rec: "),
            "{out:?}"
        );
    }
}

#[cfg(unix)]
mod record {
    use super::{BIN, tmp};
    use berth_pty::pty::Pty;
    use berth_pty::spawn::SpawnSpec;
    use berth_rec::{Finding, Kind, read_all, scan};
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::{BufReader, Read};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    /// 外层脚本：记下终端设置，运行 berth-rec，再比较终端设置并报告退出码。
    /// macOS 从 raw 切回规范模式时内核会置 PENDIN，到下一次读才清除，比较时去掉。
    const OUTER: &str = r#"state() { stty -a | sed 's/-\{0,1\}pendin//'; }
before=$(state)
"$BIN" record --app cli-test --out "$OUT" -- /bin/sh -c "$INNER"
rc=$?
if [ "$(state)" = "$before" ]; then echo "tty=restored rc=$rc"; else echo "tty=CHANGED rc=$rc"; fi"#;

    /// 在一个新的 PTY 里录制 `/bin/sh -c INNER`，返回外层脚本的全部输出。
    fn record_in_pty(out: &Path, inner: &str) -> String {
        // SpawnSpec.env 是完整环境：当前环境加上脚本用到的三个变量。
        let env = std::env::vars_os()
            .chain([
                (OsString::from("BIN"), OsString::from(BIN)),
                (OsString::from("OUT"), out.as_os_str().to_os_string()),
                (OsString::from("INNER"), OsString::from(inner)),
            ])
            .collect();
        let pty = Pty::spawn(&SpawnSpec {
            argv: vec!["/bin/sh".into(), "-c".into(), OUTER.into()],
            cwd: std::env::temp_dir(),
            env,
            cols: 80,
            rows: 24,
        })
        .unwrap();
        let mut reader = pty.reader().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut all = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                all.extend_from_slice(&buf[..n]);
            }
            let _ = tx.send(all);
        });
        let all = rx.recv_timeout(Duration::from_secs(30));
        // 正常结束时进程组已空；超时则在这里清理。
        let _ = pty.kill_tree(Duration::ZERO);
        let _ = pty.wait();
        String::from_utf8_lossy(&all.expect("berth-rec did not finish in time")).into_owned()
    }

    fn findings(path: &Path) -> Vec<Finding> {
        let (_, records) = read_all(BufReader::new(File::open(path).unwrap())).unwrap();
        scan(&records)
    }

    fn signal_case(name: &str, signal: &str, expected_rc: i32) {
        let out = tmp(&format!("{name}.berthrec.local"));
        // 子进程的父进程就是 berth-rec：发完标记后给它发信号。
        let inner = format!(
            r#"printf "\033]9;before-signal\007"; kill -{signal} $PPID; sleep 30; printf "\033]9;too-late\007""#
        );
        let screen = record_in_pty(&out, &inner);
        assert!(
            screen.contains(&format!("tty=restored rc={expected_rc}")),
            "{screen:?}"
        );
        assert!(screen.contains("berth-rec: saved "), "{screen:?}");
        let found = findings(&out);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (found[0].kind, found[0].payload.as_str()),
            (Kind::Osc("9"), "before-signal")
        );
    }

    #[test]
    fn sigint_restores_tty_and_keeps_the_recording() {
        signal_case("sigint", "INT", 130);
    }

    #[test]
    fn sigterm_restores_tty_and_keeps_the_recording() {
        signal_case("sigterm", "TERM", 143);
    }

    #[test]
    fn sighup_restores_tty_and_keeps_the_recording() {
        signal_case("sighup", "HUP", 129);
    }

    #[test]
    fn child_exit_code_is_propagated() {
        let out = tmp("exit-code.berthrec.local");
        let screen = record_in_pty(&out, r#"printf "\033]2;title\007"; exit 3"#);
        assert!(screen.contains("tty=restored rc=3"), "{screen:?}");
        let found = findings(&out);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (found[0].kind, found[0].payload.as_str()),
            (Kind::Osc("2"), "title")
        );
    }

    #[test]
    fn refuses_to_start_without_a_terminal_on_stdin() {
        let out = tmp("no-tty.berthrec.local");
        let marker = tmp("no-tty.marker");
        let result = Command::new(BIN)
            .args(["record", "--app", "cli-test", "--out"])
            .arg(&out)
            .args(["--", "/bin/sh", "-c", "echo spawned > \"$MARKER\""])
            .env("MARKER", &marker)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("not a terminal"),
            "{result:?}"
        );
        assert!(!out.exists(), "recording must not be created");
        assert!(!marker.exists(), "command must not be spawned");
    }

    #[test]
    fn usage_errors_exit_with_2() {
        let result = Command::new(BIN)
            .args(["record", "--", "true"])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("missing --app"),
            "{result:?}"
        );
    }
}
```

- [ ] **Step 7: 运行测试，确认失败**

Run: `cargo test -p berth-rec --test cli`
Expected: 编译失败：``environment variable `CARGO_BIN_EXE_berth-rec` not defined at compile time``（还没有可执行文件目标）。

- [ ] **Step 8: 实现 main.rs**

要点：

- 先 `tcgetattr(stdin)` 确认是终端，再建文件、起子进程；命令起不来时删掉刚建的文件。
- 录制文件不套 `BufWriter`：头和每条记录各是一次 `write(2)`。
- SIGINT / SIGTERM / SIGHUP 的处理函数只写一个原子变量；主循环每 100 ms 检查一次（同一拍里顺带轮询窗口尺寸）。收到信号后先恢复终端，再 `kill_tree`，以 128 + 信号编号退出。stdin 读到 EOF 或出错（终端窗口已关）按 SIGHUP 处理。
- panic hook 先恢复终端再打印 panic 信息，以 101 退出。
- 子进程输出到 EOF 后恢复终端、把信号交还默认处理，再 `wait` 取退出码并原样返回。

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

/// 输出：第 1 行是 JSON 头；之后每条发现一行 `t_ms<TAB>kind<TAB>payload`；
/// 最后每种终端查询一行 `summary<TAB>名称<TAB>queries=N<TAB>replies=M`。
fn scan_file(path: &str) -> ExitCode {
    let read = std::fs::File::open(path)
        .and_then(|file| berth_rec::read_all(std::io::BufReader::new(file)));
    match read {
        Ok((head, records)) => {
            println!("{head}");
            let found = berth_rec::scan(&records);
            for f in &found {
                println!("{f}");
            }
            for s in berth_rec::summarize(&found) {
                println!(
                    "summary\t{}\tqueries={}\treplies={}",
                    s.probe.name(),
                    s.queries,
                    s.replies
                );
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

/// 退出码：子进程正常结束时是子进程的退出码；被 SIGINT / SIGTERM / SIGHUP 终止时是 128 + 信号编号；
/// 参数错误是 2；其他错误（stdin 不是终端、文件建不了、命令起不来）是 1。
#[cfg(unix)]
fn record(args: &[String]) -> ExitCode {
    use std::io::Write;
    let opts = match unix::parse(args) {
        Ok(opts) => opts,
        Err(e) => {
            eprintln!("berth-rec: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match unix::record(opts) {
        Ok((path, code)) => {
            // 终端可能已经不在了（SIGHUP），写不出去也不能 panic。
            let _ = writeln!(std::io::stderr(), "berth-rec: saved {path}");
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        Err(e) => {
            eprintln!("berth-rec: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(unix)]
mod unix {
    use berth_pty::pty::Pty;
    use berth_pty::spawn::SpawnSpec;
    use berth_rec::{DIR_INPUT, DIR_OUTPUT, DIR_RESIZE, Header, RecWriter, public_env};
    use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr};
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    /// 主循环检查信号与窗口尺寸的间隔。
    const TICK: Duration = Duration::from_millis(100);
    /// 收到终止信号后，子进程组从 SIGHUP 到 SIGKILL 的宽限时间。
    const GRACE: Duration = Duration::from_millis(500);
    const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

    /// 进入 raw 模式前的终端设置；信号路径、panic hook 与正常退出都从这里恢复。
    static ORIGINAL: OnceLock<Termios> = OnceLock::new();
    /// 待处理的终止信号编号，0 表示没有。
    static PENDING: AtomicI32 = AtomicI32::new(0);

    fn restore_tty() {
        if let Some(original) = ORIGINAL.get() {
            let _ = tcsetattr(io::stdin(), OptionalActions::Now, original);
        }
    }

    struct RawGuard;

    impl Drop for RawGuard {
        fn drop(&mut self) {
            restore_tty();
        }
    }

    extern "C" fn on_signal(sig: libc::c_int) {
        PENDING.store(sig, Ordering::Relaxed);
    }

    fn set_signal_handlers(handler: libc::sighandler_t) -> io::Result<()> {
        for sig in SIGNALS {
            // SAFETY: sigaction 结构体清零后逐字段填写；handler 是 SIG_DFL 或 on_signal，
            // 后者只写一个原子变量，async-signal-safe。SA_RESTART 让被打断的 read / write 自动重启。
            let rc = unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = handler;
                action.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(sig, &action, std::ptr::null_mut())
            };
            if rc != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    type SharedWriter = Arc<Mutex<RecWriter<File>>>;

    fn lock(writer: &SharedWriter) -> MutexGuard<'_, RecWriter<File>> {
        writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub struct Opts {
        app: String,
        version: String,
        out: Option<String>,
        argv: Vec<OsString>,
    }

    pub fn parse(args: &[String]) -> Result<Opts, String> {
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
                other => return Err(format!("unknown argument {other:?}")),
            }
        }
        let app = app.ok_or("missing --app")?;
        if argv.is_empty() {
            return Err("missing command after --".into());
        }
        Ok(Opts {
            app,
            version,
            out,
            argv,
        })
    }

    /// 返回录制文件路径与本进程应使用的退出码。
    pub fn record(opts: Opts) -> io::Result<(String, i32)> {
        // 先确认 stdin 是终端，再建文件、起子进程。
        let original = tcgetattr(io::stdin()).map_err(|_| {
            io::Error::other("stdin is not a terminal; run berth-rec from an interactive terminal")
        })?;
        let size = tcgetwinsize(io::stdin())?;
        let (cols, rows) = (size.ws_col.max(1), size.ws_row.max(1));
        let cwd = std::env::current_dir()?;
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = opts
            .out
            .unwrap_or_else(|| format!("{}-{secs}.berthrec.local", opts.app));
        let header = Header {
            app: opts.app,
            version: opts.version,
            cols,
            rows,
            platform: std::env::consts::OS.to_string(),
            env: public_env(std::env::vars_os()),
        };
        // 处理函数在 exec 时自动复位，子进程不受影响；信号在主循环的下一拍处理。
        set_signal_handlers(on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t)?;
        // 不套 BufWriter：头和每条记录各是一次 write(2)，进程随时被杀文件都完整。
        let writer: SharedWriter =
            Arc::new(Mutex::new(RecWriter::new(File::create(&path)?, &header)?));

        // SpawnSpec.env 是子进程的完整环境：原样传入当前环境，子进程看到的 TERM 等与外层终端一致。
        let command = opts.argv[0].clone();
        let spawned = Pty::spawn(&SpawnSpec {
            argv: opts.argv,
            cwd,
            env: std::env::vars_os().collect(),
            cols,
            rows,
        });
        let pty = match spawned {
            Ok(pty) => pty,
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                return Err(io::Error::new(
                    e.kind(),
                    format!("cannot run {command:?}: {e}"),
                ));
            }
        };
        let mut from_pty = pty.reader()?;
        let mut to_pty = pty.writer()?;

        // 任何线程 panic：先恢复终端，再打印 panic 信息并退出（已写入的记录都在盘上）。
        let _ = ORIGINAL.set(original.clone());
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_tty();
            default_hook(info);
            std::process::exit(101);
        }));
        let mut raw = original;
        raw.make_raw();
        tcsetattr(io::stdin(), OptionalActions::Now, &raw)?;
        let _guard = RawGuard;

        {
            let writer = writer.clone();
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let mut stdin = io::stdin();
                loop {
                    match stdin.read(&mut buf) {
                        Ok(n) if n > 0 => {
                            if to_pty.write_all(&buf[..n]).is_err() {
                                return;
                            }
                            let _ = lock(&writer).record(DIR_INPUT, &buf[..n]);
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        // raw 模式下读到 EOF 或出错说明终端没了：按 SIGHUP 处理。
                        _ => {
                            let _ = PENDING.compare_exchange(
                                0,
                                libc::SIGHUP,
                                Ordering::Relaxed,
                                Ordering::Relaxed,
                            );
                            return;
                        }
                    }
                }
            });
        }

        let (done_tx, done_rx) = mpsc::channel::<io::Result<()>>();
        {
            let writer = writer.clone();
            thread::spawn(move || {
                let mut stdout = io::stdout();
                let mut buf = [0u8; 16 * 1024];
                let result = loop {
                    match from_pty.read(&mut buf) {
                        Ok(n) if n > 0 => {
                            // 终端写不进去（窗口已关）不影响录制。
                            let _ = stdout.write_all(&buf[..n]).and_then(|()| stdout.flush());
                            if let Err(e) = lock(&writer).record(DIR_OUTPUT, &buf[..n]) {
                                break Err(e);
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        // EOF，或 Linux 上从设备全部关闭后的 EIO。
                        _ => break Ok(()),
                    }
                };
                let _ = done_tx.send(result);
            });
        }

        let mut last = (cols, rows);
        let result = loop {
            match done_rx.recv_timeout(TICK) {
                Ok(result) => break result,
                Err(RecvTimeoutError::Disconnected) => break Ok(()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            let sig = PENDING.load(Ordering::Relaxed);
            if sig != 0 {
                // 先恢复终端；到这一刻为止的记录已经在文件里。再结束子进程组。
                restore_tty();
                let _ = pty.kill_tree(GRACE);
                return Ok((path, 128 + sig));
            }
            if let Ok(ws) = tcgetwinsize(io::stdin()) {
                let now = (ws.ws_col.max(1), ws.ws_row.max(1));
                if now != last {
                    last = now;
                    let _ = pty.resize(now.0, now.1);
                    let bytes = [now.0.to_le_bytes(), now.1.to_le_bytes()].concat();
                    let _ = lock(&writer).record(DIR_RESIZE, &bytes);
                }
            }
        };
        // 输出已到 EOF：恢复终端并交还信号的默认处理，再等子进程退出码。
        restore_tty();
        set_signal_handlers(libc::SIG_DFL)?;
        result?;
        let code = pty.wait()?;
        Ok((path, code))
    }
}
```

- [ ] **Step 9: 运行测试，确认通过**

Run: `cargo test -p berth-rec`
Expected: `tests/cli.rs` 的 8 个测试与 `tests/rec.rs` 的 15 个测试全部 PASS（Windows 上 `tests/cli.rs` 只有 2 个 scan 用例）。

- [ ] **Step 10: 本机冒烟（人工，macOS）**

Run:

```bash
cargo run -q -p berth-rec -- record --app smoke --out /tmp/smoke.berthrec.local -- /bin/sh -c 'printf "\033]0;title\007\033]133;A\007\033]7501;?\033\134\033[c"; sleep 1; exit 3'; echo "exit=$?"
cargo run -q -p berth-rec -- scan /tmp/smoke.berthrec.local
```

Expected: 第一条命令约 1 秒后输出 `berth-rec: saved /tmp/smoke.berthrec.local` 和 `exit=3`，终端模式恢复正常（输入可回显）。第二条命令的输出形如下面这样（各列以 TAB 分隔；第 1 行的 `env`、`cols`、`rows` 和各行的 `t_ms` 随环境变化；`reply-*` 行取决于你的终端是否应答，支持 OSC 7501 的终端还会多一行 `reply-osc-7501`）：

```text
{"app":"smoke","cols":100,"env":{"COLORTERM":"truecolor","LANG":"en_US.UTF-8","TERM":"xterm-256color"},"platform":"macos","rows":30,"v":1,"version":"unknown"}
7	osc-0	title
7	osc-133	A
7	query-osc-7501	7501;?
7	query-da1	c
38	reply-da1	?62;4c
summary	osc-7501	queries=1	replies=0
summary	da1	queries=1	replies=1
summary	da2	queries=0	replies=0
summary	xtversion	queries=0	replies=0
summary	decrqm	queries=0	replies=0
summary	kitty-keyboard	queries=0	replies=0
summary	osc-color	queries=0	replies=0
summary	dsr	queries=0	replies=0
```

再确认中途被结束时不丢录制：

```bash
cargo run -q -p berth-rec -- record --app smoke --out /tmp/smoke2.berthrec.local -- /bin/sh
```

在录制中的 sh 里运行 `echo hi`，然后在另一个终端窗口运行 `pkill -TERM -x berth-rec`。

Expected: 第一个窗口输出 `berth-rec: saved /tmp/smoke2.berthrec.local` 并回到原来的 shell，输入可回显，`echo $?` 为 143；`cargo run -q -p berth-rec -- scan /tmp/smoke2.berthrec.local` 打印 JSON 头与 8 行 summary，退出码 0。

- [ ] **Step 11: fmt、clippy、全量测试与提交**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 无格式差异，无警告，全部 PASS（其中 berth-rec 为 `tests/cli.rs` 8 个、`tests/rec.rs` 15 个）。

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
- Produces: 填好的 docs/15 第 3 节矩阵，计划 4 与 S2 据此实现 agent 适配器；agent 实际发出的终端查询清单，S4 据此排定查询应答的实现顺序

**为什么要在两种外层终端下录**：`berth-rec` 把 agent 发出的终端查询（OSC 7501 探测、DA1、XTVERSION、DECRQM、Kitty 键盘查询、颜色查询）原样交给外层终端，外层终端的应答和 `TERM_PROGRAM` 一类的环境变量可能改变 agent 之后发什么。只在一种终端下录，得到的是「agent 在那种终端里的行为」，不是 agent 的行为。

- [ ] **Step 1: 准备两种外层终端**

- 终端 A：支持 OSC 7501 / 7577 的终端（例如 Rex）。
- 终端 B：不支持它们的终端（例如 macOS 自带的 Terminal.app）。

下面每个录制步骤都在 A、B 里各做一遍，输出文件名带上终端名（`--out`）。`berth-rec` 会把 `TERM`、`TERM_PROGRAM`、`TERM_PROGRAM_VERSION`、`COLORTERM` 记进录制头。

- [ ] **Step 2: 录制 Claude Code 会话**

在一个测试仓库里运行（终端 A 里；终端 B 里把文件名中的 `rex` 换成 `terminalapp`）：

```bash
berth-rec record --app claude-code --app-version "$(claude --version)" \
  --out claude-code-rex.berthrec.local -- claude
```

在一次会话中依次触发：发一条会读文件的提示；发一条会运行命令、触发权限请求的提示（先拒绝一次，再批准一次）；让它提交一个计划（plan mode）；触发它向你提问；等它完成一轮；让它运行一条会失败的命令；最后按 Esc 中断一轮。正常退出 agent。

录制中途即使关掉终端窗口，或者 `berth-rec` 被信号结束，已经录到的部分也会留在文件里，终端也会恢复原状。

- [ ] **Step 3: 录制 Codex 会话**

```bash
berth-rec record --app codex --app-version "$(codex --version)" \
  --out codex-rex.berthrec.local -- codex
```

覆盖与 Step 2 相同的场景，同样在两种终端里各录一遍。

- [ ] **Step 4: 扫描并对比**

```bash
for f in claude-code-rex claude-code-terminalapp codex-rex codex-terminalapp; do
  berth-rec scan "$f.berthrec.local" > "/tmp/$f-scan.txt"
done
diff /tmp/claude-code-rex-scan.txt /tmp/claude-code-terminalapp-scan.txt | head -50
diff /tmp/codex-rex-scan.txt /tmp/codex-terminalapp-scan.txt | head -50
```

Expected: 四份清单。每份先是录制头（含外层终端的 `TERM_PROGRAM` 等），然后每行一条 `t_ms<TAB>kind<TAB>payload`：`osc-7501` / `osc-9` / `osc-777` / `osc-99` / `osc-133` / `osc-0` / `osc-2`、`dec-2026`、`query-*`（agent 发出的终端查询）、`reply-*`（外层终端的应答），最后是 8 行 `summary`（每类查询发了几次、收到几次应答）。两种终端之间的差异（例如只在终端 A 下才发 OSC 7501）就是「取决于外层终端」的行为，逐条记下来。

- [ ] **Step 5: 核对 hook 能力**

对 Claude Code 与 Codex，分别查阅当前版本的官方文档，并在测试仓库里用一个最小 hook 脚本（例如把 stdin 追加写到 `/tmp/hook-<事件>.log`）实测，回答 docs/15 第 2 节第 3–4 条的问题：回合开始 / 结束的事件名与是否同步阻塞；权限、计划、提问类 hook 能否返回决定；能否拿到 session id；hook 能否通过启动参数（如 `--settings`）注入而不改用户配置；原生 resume 命令。

- [ ] **Step 6: 填写矩阵并提交**

把结论填进 `docs/15-agent-signals.md` 第 3 节的表格（每格写「是 / 否 / 部分」加一句依据，例如「是：`UserPromptSubmit`，同步，实测阻塞」；与外层终端有关的结论注明「仅在支持 7501 的终端下」），并写出每个 agent 的「状态来源 / 回合边界 / Feed / 恢复」结论。在矩阵下方加一小节，列出每个 agent 启动时发出的终端查询（Berth 自己的终端将来要应答它们）。

```bash
git add docs/15-agent-signals.md
git commit -m "docs: 填写 agent 信号矩阵（P0a 信号调研）"
```

---

### Task 11（人工）: nsh 许可证核对入档

**Files:**
- Modify: 无（结论已在 2026-12-06 的规划审核中写入 `docs/13-risks.md` Q6、`docs/06-shell-nsh.md` 第 1 节与规格 2.4）

**Interfaces:**
- Produces: 计划 2 固定 nsh rev 并 vendor 时所依据的许可证结论

背景：2026-12-06 核对到 nsh 仓库根 `Cargo.toml` 的 workspace 元数据写明 `license = "Apache-2.0"`，根目录有 `LICENSE-APACHE`；GitHub 的许可证字段显示 NOASSERTION，很可能只是因为该文件在标准文本之前多了一段版权声明，自动识别不出来。所以这项任务不再是「向上游询问并等待答复」，而是在固定 rev 时复核一次。

- [ ] **Step 1: 在固定 nsh rev 的当天复核**

Run（把 `<rev>` 换成计划 2 固定的提交）：

```bash
gh api "repos/longbridge/nsh/contents/Cargo.toml?ref=<rev>" --jq '.content' | base64 -d | grep -n 'license'
gh api "repos/longbridge/nsh/contents?ref=<rev>" --jq '.[].name' | grep -i -E 'licen|notice'
```

Expected: `license = "Apache-2.0"`；存在 `LICENSE-APACHE`。若出现 `NOTICE` 文件，vendor 时必须一并保留。

- [ ] **Step 2: vendor 时逐 crate 复核**

计划 2 把 nsh vendor 进仓库后，Run：

```bash
grep -rn --include=Cargo.toml -E '^license' vendor/nsh | grep -v -E 'Apache-2\.0|workspace *= *true'
```

Expected: 无输出（所有 crate 要么继承 workspace 的 `Apache-2.0`，要么自己写明 `Apache-2.0`）。有输出时逐条记录到 `docs/13-risks.md` Q6，并在该 crate 进入产品依赖图之前由你决定是否可用。

- [ ] **Step 3（可选）: 请上游让许可证可被自动识别**

不阻塞任何里程碑。若要提，参考命令（会以你的账号公开发帖，执行前请确认内容）：

```bash
gh issue create -R longbridge/nsh \
  --title "LICENSE-APACHE is not detected by GitHub (shows NOASSERTION)" \
  --body "Cargo.toml declares Apache-2.0 and LICENSE-APACHE is present, but GitHub's license detection shows NOASSERTION, probably because of the copyright notice placed before the standard license text. Moving that notice to a NOTICE file (or after the license text) would let tools detect the license. Thanks."
```

---

## 计划 1 完成标准

- 三平台 CI 全绿：fmt、clippy、`cargo test --workspace --locked`、`cargo deny check bans`；Windows 作业使用随包 ConPTY。标注「以 CI 为准」的 Windows / Linux 步骤，其实际结果已回填到对应步骤（与 Expected 不符之处写明原因）。
- `term-core` 的 grid、width、parser、keys、terminal、robustness 测试全部通过，`TermEngine`、`RenderGrid`、`RenderCell` 可供计划 3 使用。
- `berth-pty` 在三平台上通过存活测试：客户端**进程**被杀后 shell 继续运行，另一个进程重连后可继续读写并补回期间的输出；连接前的输出不丢；不读的客户端不会卡住持有进程；退出码正确传回。
- `kill_tree` 能回收带作业控制的后台作业；`setsid` 逃逸与「根进程退出后仍存活的后代」两个已知缺口已写进 spike-report 的 S1 待办。
- Windows 上记录下来供 spike-report 使用：持有进程在各宿主（`cargo test`、Windows Terminal、VS Code 终端）下能否脱离 Job Object（`SpawnedHolder::job_breakaway`）；关闭 pane 后 OpenConsole 是否残留。
- `berth-rec` 能在 macOS 上录制并扫描，被信号结束时录制文件完整、终端恢复；docs/15 的矩阵已填写，且每个 agent 在两种外层终端下各有一份录制（Task 10）。
- nsh 许可证结论已在固定 rev 当天复核（Task 11，随计划 2）。
