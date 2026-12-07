# S1 计划 3：term-core 模式跟踪与 attach 画面 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** term-core 记住 attach 必需的终端模式（备用屏、括号粘贴、鼠标、焦点、Kitty 键盘、modifyOtherKeys 等），并能从当前状态生成「attach 画面」（让用户的终端还原屏幕与模式）和「脱离序列」（把用户的终端复原）。

**Architecture:** 模式状态集中成一个公开的 `Modes` 值，`TermEngine::modes()` 读取。备用屏用第二个 `Grid` 与主屏交换；Kitty 键盘标志主屏、备用屏各一个栈。新模块 `term_core::attach` 只读 `Terminal` 的状态生成字节序列，不改状态；它的正确性用「回放测试」证明：把生成的序列喂给一个全新的 `Terminal`，两边的屏幕与模式必须一致。

**Tech Stack:** Rust 2024；只改 `term-core`（不加依赖）。

**Spec:** [docs/superpowers/specs/2026-12-07-s1-daemon-core-design.md](../specs/2026-12-07-s1-daemon-core-design.md) 第 5.5、5.6 节（5.6 的模式表是本计划的验收范围）。

S1 共 5 个计划：1 term-proto（完成）→ 2 berthd 核心（完成）→ **3 term-core 模式与 attach 画面（本计划）** → 4 berth CLI、attach、daemon 拉起 → 5 S1 必修项。

## Global Constraints

- 只覆盖规格 5.6 表里的模式：备用屏 `?47` / `?1047` / `?1049`、括号粘贴 `?2004`、应用光标键 `?1`、光标可见 `?25`、鼠标 `?1000` / `?1002` / `?1003` / `?1006` / `?1015`、焦点 `?1004`、Kitty 键盘 `CSI > f u` / `CSI < n u` / `CSI = f ; m u` / `CSI ? u`、modifyOtherKeys `CSI > 4 ; n m`。其余（滚动历史、`?2026`）不在 S1。
- `Modes::default()` 等于终端刚启动时的状态；脱离序列执行后，用户的终端回到这个状态。
- Kitty 键盘只**跟踪**标志（并应答 `CSI ? u` 查询）；按 Kitty 协议编码按键在 S4。
- 主屏、备用屏各有一个 Kitty 标志栈（Kitty 协议规定）；栈深上限 16，超出时丢弃最老的一层。
- `term-core` 仍不依赖任何 crate。

## Review Focus

1. **备用屏里 resize**：vim 运行中改变窗口大小。预期两套网格都改尺寸，离开备用屏后主屏内容与光标正确。→ Task 2 `resize_in_alt_keeps_main_screen`。
2. **重复进入 / 退出备用屏**（程序崩溃后又启动，`?1049h` 连发两次或只有 `?1049l`）：预期不 panic、不丢主屏内容。→ Task 2 `double_enter_and_stray_leave_are_harmless`。
3. **Kitty 标志栈溢出或空栈弹出**：恶意程序连推 1000 层或 `CSI < 99 u`。预期栈深不超过 16、空栈弹出无事。→ Task 3 `stack_is_bounded_and_pop_is_safe`。
4. **宽字符与行尾**：屏幕上有 CJK 宽字符、最后一列有字符（待折行）。预期 attach 画面重放后两边逐格一致、不错位、不多出一行。→ Task 4 `wide_chars_and_last_column_round_trip`。
5. **RIS（`ESC c`）**：程序发全重置。预期所有模式回到默认、离开备用屏。→ Task 2 `ris_resets_modes_and_leaves_alt`。

---

### Task 1: `Modes` 与基础模式跟踪

**Files:**
- Modify: `crates/term-core/src/engine.rs`（`Modes`、`MouseTracking`、`TermEngine::modes`）、`src/screen.rs`、`src/terminal.rs`、`src/lib.rs`（导出）
- Test: `crates/term-core/tests/modes.rs`

**Interfaces:**
- Produces（`term_core`）：
  - `#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub enum MouseTracking { #[default] Off, Normal, Button, Any }`（`?1000` / `?1002` / `?1003`）
  - `#[derive(Clone, Debug, Default, PartialEq, Eq)] pub struct Modes { pub alt_screen: bool, pub app_cursor: bool, pub cursor_hidden: bool, pub bracketed_paste: bool, pub mouse: MouseTracking, pub mouse_sgr: bool, pub mouse_urxvt: bool, pub focus_reporting: bool, pub kitty_flags: u32, pub modify_other_keys: u8 }`（`kitty_flags` = 当前屏栈顶，空栈为 0）
  - `TermEngine::modes(&self) -> Modes`
  - 鼠标规则：`?1000h` / `?1002h` / `?1003h` 设为对应级别；`?100Nl` 只在当前级别等于它时置 `Off`
  - modifyOtherKeys：`CSI > 4 ; n m` 置 `n`（取 0–2），`CSI > 4 m` 置 0；不影响 SGR

- [ ] **Step 1: 写失败的测试** `crates/term-core/tests/modes.rs`：

```rust
use term_core::{Modes, MouseTracking, TermEngine, Terminal};

fn fed(s: &str) -> Modes {
    let mut t = Terminal::new(20, 5);
    t.feed(s.as_bytes(), &mut Vec::new());
    t.modes()
}

#[test]
fn defaults_are_the_initial_state() {
    assert_eq!(Terminal::new(10, 3).modes(), Modes::default());
}

#[test]
fn simple_dec_modes() {
    let m = fed("\x1b[?1h\x1b[?25l\x1b[?2004h\x1b[?1004h");
    assert!(m.app_cursor && m.cursor_hidden && m.bracketed_paste && m.focus_reporting);
    assert_eq!(fed("\x1b[?1h\x1b[?1l\x1b[?25l\x1b[?25h"), Modes::default());
}

#[test]
fn mouse_levels_are_exclusive() {
    assert_eq!(fed("\x1b[?1000h\x1b[?1003h").mouse, MouseTracking::Any);
    assert_eq!(fed("\x1b[?1002h\x1b[?1000l").mouse, MouseTracking::Button, "resetting another level is a no-op");
    assert_eq!(fed("\x1b[?1002h\x1b[?1002l").mouse, MouseTracking::Off);
    let m = fed("\x1b[?1006h\x1b[?1015h");
    assert!(m.mouse_sgr && m.mouse_urxvt);
}

#[test]
fn modify_other_keys_is_not_sgr() {
    let m = fed("\x1b[>4;2m");
    assert_eq!(m.modify_other_keys, 2);
    assert_eq!(fed("\x1b[>4;2m\x1b[>4m").modify_other_keys, 0);
    // 不能被当成 SGR 4（下划线）或其他属性：屏幕属性不变
    let mut t = Terminal::new(5, 1);
    t.feed(b"\x1b[>4;2mA", &mut Vec::new());
    let g = t.snapshot();
    assert!(!g.cell(0, 0).bold() && !g.cell(0, 0).inverse());
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-core --test modes`
Expected: 编译失败（`Modes`、`modes()` 不存在）。

- [ ] **Step 3: 实现**：`Screen` 的 `cursor_visible` 保留（渲染用），`Modes` 由 `Terminal::modes` 从 `Screen` 字段组装。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p term-core`
Expected: modes 4 个通过；term-core 原有测试全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/term-core
git commit -m "feat(term-core): Modes 与鼠标、焦点、modifyOtherKeys 等模式跟踪"
```

---

### Task 2: 备用屏

**Files:**
- Modify: `crates/term-core/src/screen.rs`、`src/terminal.rs`
- Test: `crates/term-core/tests/alt_screen.rs`

**Interfaces:**
- Consumes: Task 1 的 `Modes`
- 语义（xterm）：
  - `?47h` / `?47l`：切换，不清屏
  - `?1047h`：切到备用屏并清空它；`?1047l`：清空备用屏后切回
  - `?1049h`：保存光标（与 DECSC 分开存）、切到备用屏、清空它；`?1049l`：切回主屏、恢复光标
  - 已在备用屏时再 `h`、已在主屏时 `l`：什么也不做
  - `resize` 同时调整两套网格（主屏按现有规则保持光标行可见）
  - RIS（`ESC c`）：离开备用屏、所有模式回默认
- Produces（供 Task 4 用，`pub(crate)`）：`Screen::main_grid(&self) -> &Grid`（当前在主屏时就是 `grid`，在备用屏时是另存的那份）、`Screen::alt_saved_cursor(&self) -> Option<(u16, u16)>`（`?1049h` 保存的主屏光标）

- [ ] **Step 1: 写失败的测试** `crates/term-core/tests/alt_screen.rs`：

```rust
use term_core::{TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

#[test]
fn enter_1049_saves_main_and_restores_on_leave() {
    let mut t = Terminal::new(10, 3);
    feed(&mut t, "main\r\nline2");
    let cursor = t.cursor();
    feed(&mut t, "\x1b[?1049h");
    assert!(t.modes().alt_screen);
    assert_eq!(t.row_text(0), "", "alt screen starts blank");
    feed(&mut t, "ALT");
    feed(&mut t, "\x1b[?1049l");
    assert!(!t.modes().alt_screen);
    assert_eq!((t.row_text(0), t.row_text(1)), ("main".into(), "line2".into()));
    assert_eq!(t.cursor(), cursor);
}

#[test]
fn mode_47_does_not_clear_and_1047_does() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[?47hX\x1b[?47l\x1b[?47h");
    assert_eq!(t.row_text(0), "X", "47 keeps the alt contents");
    feed(&mut t, "\x1b[?47l\x1b[?1047h");
    assert_eq!(t.row_text(0), "", "1047 clears on entry");
}

#[test]
fn resize_in_alt_keeps_main_screen() {
    let mut t = Terminal::new(10, 3);
    feed(&mut t, "keep\x1b[?1049h");
    t.resize(20, 5);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(t.size(), (20, 5));
    assert_eq!(t.row_text(0), "keep");
}

#[test]
fn double_enter_and_stray_leave_are_harmless() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[?1049lmain\x1b[?1049h\x1b[?1049hA\x1b[?1049l");
    assert_eq!(t.row_text(0), "main");
    assert!(!t.modes().alt_screen);
}

#[test]
fn ris_resets_modes_and_leaves_alt() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[?1049h\x1b[?2004h\x1b[?1003h\x1b[>1u\x1bc");
    assert_eq!(t.modes(), term_core::Modes::default());
}
```

（`Terminal::cursor()` 与 `row_text()` 已存在。`ris_resets_modes_and_leaves_alt` 里的 `\x1b[>1u` 在 Task 3 才生效；Task 2 时它被忽略，测试仍应通过。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-core --test alt_screen`
Expected: 失败（`alt_screen` 恒为 false、内容不切换）。

- [ ] **Step 3: 实现**：`Screen` 加 `other: Grid`（另一套网格，尺寸与当前一致）与 `alt: bool`；切换用 `std::mem::swap(&mut self.grid, &mut self.other)`；切换后全部行标脏。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p term-core`
Expected: alt_screen 5 个通过；其余全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/term-core
git commit -m "feat(term-core): 备用屏（47 / 1047 / 1049）"
```

---

### Task 3: Kitty 键盘标志栈

**Files:**
- Modify: `crates/term-core/src/screen.rs`
- Test: `crates/term-core/tests/kitty_keys.rs`

**Interfaces:**
- Consumes: Task 1、2
- 语义（Kitty 键盘协议「渐进增强」一节）：`CSI > f u` 压栈；`CSI < n u` 弹出 n 层（默认 1，空栈弹出无事）；`CSI = f ; m u` 修改栈顶（m：1 置为 f、2 按位或、3 按位清除，默认 1；空栈时先压一个 0）；`CSI ? u` 应答 `CSI ? <栈顶> u`。主屏、备用屏各一个栈；栈深上限 16。

- [ ] **Step 1: 写失败的测试** `crates/term-core/tests/kitty_keys.rs`：

```rust
use term_core::{TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

#[test]
fn push_pop_and_set() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>1u");
    assert_eq!(t.modes().kitty_flags, 1);
    feed(&mut t, "\x1b[>5u\x1b[=2;2u");
    assert_eq!(t.modes().kitty_flags, 7);
    feed(&mut t, "\x1b[=4;3u");
    assert_eq!(t.modes().kitty_flags, 3);
    feed(&mut t, "\x1b[<u");
    assert_eq!(t.modes().kitty_flags, 1);
    feed(&mut t, "\x1b[<u");
    assert_eq!(t.modes().kitty_flags, 0);
}

#[test]
fn query_is_answered() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>5u\x1b[?u");
    assert_eq!(t.take_replies(), b"\x1b[?5u");
}

#[test]
fn main_and_alt_have_separate_stacks() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>1u\x1b[?1049h");
    assert_eq!(t.modes().kitty_flags, 0);
    feed(&mut t, "\x1b[>8u\x1b[?1049l");
    assert_eq!(t.modes().kitty_flags, 1);
}

#[test]
fn stack_is_bounded_and_pop_is_safe() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, &"\x1b[>3u".repeat(1000));
    feed(&mut t, "\x1b[<99u\x1b[<99u");
    assert_eq!(t.modes().kitty_flags, 0);
    feed(&mut t, &"\x1b[>1u".repeat(20));
    feed(&mut t, &"\x1b[<u".repeat(16));
    assert_eq!(t.modes().kitty_flags, 0, "at most 16 layers were kept");
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-core --test kitty_keys`
Expected: 失败（`kitty_flags` 恒为 0、无应答）。

- [ ] **Step 3: 实现**：在 `csi_dispatch` 里处理 `(Some(b'>'), b'u')`、`(Some(b'<'), b'u')`、`(Some(b'='), b'u')`、`(Some(b'?'), b'u')`。parser 若不把 `<` / `=` 识别为私有前缀，同时修 parser（`0x3C–0x3F` 都是私有前缀字节，ECMA-48 5.4.2），并在 `crates/term-core/tests/parser.rs` 加一条断言。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p term-core`
Expected: kitty_keys 4 个通过；`ris_resets_modes_and_leaves_alt` 仍通过；其余全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/term-core
git commit -m "feat(term-core): Kitty 键盘标志栈与查询应答"
```

---

### Task 4: attach 画面与脱离序列

**Files:**
- Create: `crates/term-core/src/attach.rs`
- Modify: `crates/term-core/src/lib.rs`、`src/screen.rs`（只读访问器）
- Test: `crates/term-core/tests/attach.rs`

**Interfaces:**
- Consumes: Task 1–3
- Produces（`term_core::attach`）：
  - `pub fn attach_sequence(t: &Terminal) -> Vec<u8>`：按顺序输出
    1. `ESC[0m ESC[r ESC[H ESC[2J`，画主屏（逐行 `ESC[<y>;1H`，同属性连续格合并成一次 SGR，SGR 先 `0` 再加粗 `1`、反色 `7`、前景 `30–37 / 90–97 / 38;5;n / 38;2;r;g;b`、背景同理；宽字符尾格跳过；行尾默认属性的空白不写）
    2. 若在备用屏：把光标移到 `alt_saved_cursor`，输出 `ESC[?1049h`，再 `ESC[H ESC[2J` 画备用屏
    3. 滚动区不是整屏时 `ESC[<top>;<bottom>r`
    4. 模式：`?1h`、`?2004h`、鼠标级别 `?1000h|?1002h|?1003h`、`?1006h`、`?1015h`、`?1004h`、Kitty `ESC[><flags>u`（非 0 时）、`ESC[>4;<n>m`（非 0 时）
    5. 光标 `ESC[<y>;<x>H`；隐藏时 `ESC[?25l`；若光标处于待折行状态，先定位到最后一列再重写该格字符以恢复该状态
    6. 当前画笔的 SGR
  - `pub fn detach_sequence(m: &Modes) -> Vec<u8>`：在备用屏时 `ESC[?1049l`；然后 `?2004l`、`?1l`、`?1000l ?1002l ?1003l ?1006l ?1015l`、`?1004l`、`kitty_flags != 0` 时 `ESC[<u`、`ESC[>4m`、`?25h`、`ESC[r`、`ESC[0m`
  - `Screen` 增加只读访问器（`pub(crate)`）：`pen()`、`scroll_region() -> (u16, u16)`、`wrap_pending()`

- [ ] **Step 1: 写失败的测试** `crates/term-core/tests/attach.rs`（核心是回放：A 是 pane 的终端，B 是一个全新终端模拟「用户的终端」）：

```rust
use term_core::attach::{attach_sequence, detach_sequence};
use term_core::{Modes, TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

fn replay(a: &Terminal) -> Terminal {
    let (cols, rows) = a.size();
    let mut b = Terminal::new(cols, rows);
    b.feed(&attach_sequence(a), &mut Vec::new());
    b
}

fn assert_same(a: &Terminal, b: &Terminal) {
    assert_eq!(a.snapshot(), b.snapshot(), "screen differs");
    assert_eq!(a.modes(), b.modes(), "modes differ");
    assert_eq!(a.cursor(), b.cursor(), "cursor differs");
}

#[test]
fn plain_screen_with_colors_round_trips() {
    let mut a = Terminal::new(20, 4);
    feed(&mut a, "$ ls\r\n\x1b[1;31mred\x1b[0m \x1b[7minv\x1b[0m \x1b[38;5;200mx\x1b[48;2;1;2;3my\x1b[0m\r\n$ ");
    assert_same(&a, &replay(&a));
}

#[test]
fn modes_round_trip() {
    let mut a = Terminal::new(20, 4);
    feed(&mut a, "\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[>5u\x1b[>4;2m\x1b[?25lhi");
    assert_same(&a, &replay(&a));
}

#[test]
fn alt_screen_round_trips_and_main_survives() {
    let mut a = Terminal::new(20, 4);
    feed(&mut a, "shell prompt\r\n$ vim\x1b[?1049h\x1b[2;5Hediting\x1b[3;8r\x1b[2;3H");
    let mut b = replay(&a);
    assert_same(&a, &b);
    feed(&mut a, "\x1b[?1049l");
    feed(&mut b, "\x1b[?1049l");
    assert_same(&a, &b);
}

#[test]
fn wide_chars_and_last_column_round_trip() {
    let mut a = Terminal::new(6, 3);
    feed(&mut a, "中文ab\r\nxyzuvw");
    assert_same(&a, &replay(&a));
}

#[test]
fn detach_restores_defaults() {
    let mut a = Terminal::new(20, 4);
    feed(&mut a, "\x1b[?1049h\x1b[?2004h\x1b[?1003h\x1b[?1006h\x1b[?1004h\x1b[>1u\x1b[>4;1m\x1b[?25l\x1b[?1h");
    let mut b = replay(&a);
    b.feed(&detach_sequence(&a.modes()), &mut Vec::new());
    assert_eq!(b.modes(), Modes::default());
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-core --test attach`
Expected: 编译失败（`attach` 模块不存在）。

- [ ] **Step 3: 实现** `src/attach.rs`。只读 `Terminal` 状态；不改动它。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p term-core`
Expected: attach 5 个通过；其余全部通过。若某个回放测试失败，修的是生成器而不是放宽断言；确实是 term-core 解析缺陷时一并修复并在 `tests/robustness.rs` 加最小复现。

- [ ] **Step 5: 全量验证、提交并跑 CI**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo clippy --workspace --exclude berthd --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
Expected: 全部通过，无警告。

```bash
git add crates/term-core
git commit -m "feat(term-core): attach 画面与脱离序列"
git push && gh workflow run ci --ref main
```

Expected: 四个作业全绿。

---

## 计划 3 完成标准

- `cargo test -p term-core` 全绿：modes 4、alt_screen 5、kitty_keys 4、attach 5，原有测试不回退。
- 回放测试证明：任何覆盖范围内的模式组合与屏幕内容，经 `attach_sequence` 在新终端里还原后逐格、逐模式一致；`detach_sequence` 让用户的终端回到默认模式。
