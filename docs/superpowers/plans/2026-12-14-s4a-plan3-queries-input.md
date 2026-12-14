# S4a 计划 3：查询应答、键盘（含 Kitty 协议）、鼠标、焦点 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 程序启动时探测终端的那些查询都得到正确的应答（答错或不答，agent 的 TUI 会降级或卡住等超时）；键盘编码补成完整的 legacy 表加 Kitty 键盘协议的五个标志位；鼠标与焦点事件能按当前模式编码。全部在 term-core 里完成并有表驱动的测试；协议与窗口的接线在计划 4。计划结束时重录语料（程序拿到新的应答之后会走新的路径）。

**Architecture:** 查询应答集中到 `crates/term-core/src/reports.rs`（DA1 / DA2 / DA3 / XTVERSION / DECRQSS / XTGETTCAP / DSR 的各种、窗口大小报告），`screen.rs` 只负责分派。键盘拆成 `keys/`：`mod.rs`（`KeyEvent` 及其字段）、`legacy.rs`（xterm 的表）、`kitty.rs`（渐进增强）；`Terminal::encode_key` 按当前屏的 Kitty 标志选择。鼠标在 `mouse.rs`（`MouseEvent` → 字节）。这些都是纯函数：输入事件 + 当前模式 → 字节，不碰屏幕。

**Tech Stack:** Rust（term-core 无依赖）。规范：xterm ctlseqs；Kitty 键盘协议 <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>（表驱动用例取自该文档里的例子与表）。

**Spec:** `docs/superpowers/specs/2026-12-14-s4-term-core-design.md`（§6.4 的应答、§6.5、§7 的「键盘编码」「鼠标各模式」）。OSC 的查询（OSC 4 / 10 / 11 / 12）与标题在计划 4。

## Global Constraints

- **应答的原则**：每一条应答都是「程序可以依赖的事实」。能力没实现就不声称有（DA1 的属性位、XTGETTCAP、DECRQSS 都如此）；实现了的要答全。应答只经 `Screen::reply`，顺序与查询一致，总量受 `MAX_REPLY_BYTES` 限制。
- **不回显程序给的内容**：任何应答都不把程序之前写进来的任意文本原样送回输入（标题报告 `CSI 21 t` / `CSI 20 t`、DECRQSS 对不认识的请求的回显都是经典的注入面）。DECRQSS 不认识的请求答「无效」（`DCS 0 $ r ST`），不带原文。
- **身份**：DA1 `CSI ? 62 ; 22 c` 起步，属性位只列真的有的（22 = ANSI 颜色；实现了的再加：选择性擦除 6、……逐个对 xterm 的表）。DA2 报 VT 级别要与 DECXCPR 带不带页号一致（计划 2 的台账）：两处一起定、一起测。XTVERSION `DCS > | Berth <版本> ST`，版本来自 `CARGO_PKG_VERSION`。
- **键盘编码以规范里的表为准**，测试是表驱动的：`(键, 修饰键, 模式/标志) → 字节`，每张表注明出处（xterm ctlseqs 的 PC-Style Function Keys 表、Kitty 文档的表）。legacy 编码在 Kitty 标志为 0 时与现在的行为逐字一致（现有的 `tests/keys.rs`、`kitty_keys.rs`、端到端的括号粘贴与审查回传测试不回退）。
- **`KeyEvent` 是别的 crate 在用的类型**（daemon 从协议的 `KeyInput` 构造它）：只加字段并给默认值（`..Default::default()` 能用），现有的构造方式继续编译。`TermEngine` 加方法要给 `Terminal` 之外的实现者（测试里的假引擎）留默认实现或一并改掉。
- **鼠标**：没开鼠标模式时 `encode_mouse` 返回 `None`——事件归窗口自己（选区、滚动，S5）。坐标是 0 起的格子坐标，编码时转成 1 起；默认编码超过 223 的坐标不发（不发半截）。
- 每个任务结束时跑：`cargo test -p term-core`、`tools/esctest/run.sh --update`、语料与对照；改了解析或屏幕的任务再跑模糊测试 2 分钟。
- **不做**：标题报告（`CSI 20 t` / `21 t`，见上）、会动窗口的窗口操作、DECLL（键盘灯）、打印（MC）、定位器（DEC locator）、UDK、宏；鼠标的 X10 模式（9）与高亮跟踪（1001）、UTF-8 编码（1005）、像素坐标（1016，等窗口层能给像素时再说）。

## Review Focus

1. 有没有哪条应答声称了没实现的能力，或者把程序写进来的内容回送到输入。
2. Kitty 键盘协议五个标志位的组合：尤其是只开 `1`（消歧）时哪些键仍走 legacy、`8`（全部当转义码）与文本键、`16`（关联文本）只在 `8` 开着时生效、释放事件只在 `2` 开着时发、修饰键自己的按下与释放。
3. legacy 表在应用光标键 / 应用小键盘 / modifyOtherKeys 各级别下的行为，Ctrl 组合的 C0 映射（`Ctrl+@`、`Ctrl+[`、`Ctrl+?`、`Ctrl+Space`）。
4. 鼠标：按钮编号（滚轮 64 / 65、额外按钮 128 起）、修饰键位、拖动与无按钮移动、SGR 的释放用 `m`、默认编码的坐标上限。
5. 重录语料之后，快照的变化都是「程序走了新路径」造成的，没有混进内核行为的回退。

---

### Task 1: 设备身份与状态报告

**Files:** Create `crates/term-core/src/reports.rs`；Modify `screen.rs`、`lib.rs`；Test `crates/term-core/tests/queries.rs`（接着写）。

- DA1（`CSI c`、`CSI 0 c`、DECID `ESC Z`）、DA2（`CSI > c`）、DA3（`CSI = c` → `DCS ! | 00000000 ST`）、XTVERSION（`CSI > q`、`CSI > 0 q`）。
- DECXCPR 带不带页号跟着 DA2 的级别走。
- DSR：`CSI 5 n`（已有）；`CSI ? 15 n`（打印机：`?13` 没有）、`? 25 n`（UDK：`?20` 未锁）、`? 26 n`（键盘：`?27;1;0;0` 北美、就绪）、`? 53 n` / `? 55 n`（定位器：`?53` 没有）、`? 56 n`（定位器类型：`?57;0`）、`? 62 n`（宏空间：`0*{`）、`? 63 n`（内存校验和：`DCS Pid ! ~ 0000 ST`）、`? 75 n`（数据完整性：`?70`）、`? 85 n`（多会话：`?83`）。这些是「如实报没有 / 就绪」，不是声称能力。
- 窗口大小（XTWINOPS 的报告类）：`CSI 18 t`（已有）、`CSI 19 t`（屏幕的字符数：同 18）、`CSI 14 t`（文字区像素）与 `CSI 16 t`（单元格像素）——像素来自宿主：`TermEngine::set_cell_pixels(w, h)`，没设过就不答。`CSI 11 t`（窗口状态：`CSI 1 t` 未最小化）、`CSI 13 t` / `15 t`（位置、屏幕像素）不答。
- [ ] 测试（先写，逐条带 esctest2 用例名：`DATests`、`DA2Tests`、`DECIDTests`、`DECDSRTests`、`XtermWinopsTests.test_XtermWinops_Report*`）；实现；esctest 基线更新。
- [ ] 提交 `feat(term-core): 设备身份与状态报告`。

### Task 2: DECRQSS 与 XTGETTCAP

**Files:** Modify `reports.rs`、`screen.rs`（接上 `dcs_dispatch`）；Test `tests/queries.rs`。

- DECRQSS（`DCS $ q <请求> ST` → `DCS 1 $ r <当前的设置> ST`，不认识 → `DCS 0 $ r ST`）：`m`（SGR：用 `sgr::params_of`）、`r`（DECSTBM）、`SP q`（DECSCUSR）、`"q`（DECSCA）、`"p`（DECSCL：报 `65;1`）。左右边距（`s`）等没实现的答无效。
- XTGETTCAP（`DCS + q <十六进制的名字;…> ST`）：只答我们确定为真的少数几个（`TN` 终端名、`Co` / `colors` 颜色数、`RGB`），其余 `DCS 0 + r ST`。名字是十六进制编码的，应答里回的是同样的十六进制名（规范如此，不是任意文本的回显——只回能解码成已知名字的那几个）。
- [ ] 测试（先写；`DECRQSSTests`）；实现；模糊测试 2 分钟（DCS 的数据是任意字节）；esctest 基线更新。
- [ ] 提交 `feat(term-core): DECRQSS 与 XTGETTCAP`。

### Task 3: KeyEvent 与 legacy 编码表

**Files:** Create `crates/term-core/src/keys/{mod.rs,legacy.rs}`（由 `keys.rs` 拆出）；Modify `terminal.rs`；Test `crates/term-core/tests/keys.rs`。

```rust
pub struct KeyEvent {
    pub key: Key,                 // 新增：小键盘的键（KpEnter、Kp0…Kp9、KpAdd…）、F13–F35、CapsLock 等修饰键自己、媒体键留到 Kitty 表里要的那些
    pub mods: Modifiers,          // 新增：sup、hyper、meta、caps_lock、num_lock
    pub kind: KeyKind,            // Press（默认）、Repeat、Release
    pub text: Option<…>,          // 这次按键产生的文本（IME 提交、组合之后的字符）
    pub shifted: Option<char>,    // 按着 Shift 时这个键位产生的字符
    pub base: Option<char>,       // 标准布局（US）下这个键位的字符
}
```

- legacy：xterm 的 PC-Style Function Keys（F1–F12 的 SS3 / CSI `~` 形式与修饰参数）、光标键与 Home / End 在应用光标键模式下的 SS3 形式（带修饰键时回到 CSI `1;m` 形式）、小键盘在应用小键盘模式下的 SS3 形式、Alt 前缀 ESC、Ctrl 的 C0 映射、Backspace 发 DEL（DECBKM 置位时发 BS——`?67` 进模式表）、modifyOtherKeys 1 / 2（`CSI 27 ; m ; code ~`）。Release 事件在 legacy 下不产生字节。
- [ ] 测试（先写，表驱动；出处：xterm ctlseqs）；实现；现有的键盘测试原样通过。
- [ ] 提交 `feat(term-core): 键盘事件的字段与 legacy 编码表`。

### Task 4: Kitty 键盘协议

**Files:** Create `crates/term-core/src/keys/kitty.rs`；Modify `terminal.rs`（`encode_key` 按标志分流）；Test `crates/term-core/tests/kitty_keys.rs`。

- 五个标志位：`1` 消歧、`2` 报告事件类型、`4` 报告备用键、`8` 全部按键当转义码、`16` 报告关联文本。编码 `CSI unicode-key-code : shifted : base ; modifiers : event-type ; text-codepoints u`，以及功能键的 `CSI 1 ; mods [ABCDEFHPQS]`、`CSI number ; mods ~` 形式；省略规则（修饰键为 1 且没有事件类型时省略等）照文档。
- 标志栈（已有：压 / 弹 / 改 / 查，每屏一个，深度 16）补上：全复位清空、`CSI ? u` 的应答、与 legacy 的切换。
- [ ] 测试（先写，表驱动：文档「Quickstart」与各节的例子逐条；五个标志位的组合矩阵里 Review Focus 第 2 条列的那些）；实现。
- [ ] 提交 `feat(term-core): Kitty 键盘协议编码`。

### Task 5: 鼠标与焦点

**Files:** Create `crates/term-core/src/mouse.rs`；Modify `engine.rs`（`TermEngine::encode_mouse`、`encode_focus`）、`terminal.rs`；Test `crates/term-core/tests/mouse.rs`。

```rust
pub struct MouseEvent { pub kind: MouseKind /* Press, Release, Move */, pub button: Option<MouseButton> /* Left, Middle, Right, WheelUp/Down/Left/Right, Extra(n) */, pub x: u16, pub y: u16, pub mods: Modifiers }
fn encode_mouse(&self, ev: &MouseEvent) -> Option<Vec<u8>>;   // None = 没开鼠标模式，或这个事件在当前级别下不上报
fn encode_focus(&self, focused: bool) -> Option<Vec<u8>>;      // 模式 1004：CSI I / CSI O
```

- 级别：1000 只报按下与释放（含滚轮）；1002 加上按着按钮的移动；1003 加上没按按钮的移动。同一格内的移动不重复报（调用方给的是格子坐标，去重在这里做，状态放 `Terminal`）。
- 编码：默认（`CSI M Cb Cx Cy`，各加 32，坐标上限 223）、SGR 1006（`CSI < Cb ; Cx ; Cy M / m`）、urxvt 1015（`CSI Cb ; Cx ; Cy M`）。
- [ ] 测试（先写，表驱动；出处：xterm ctlseqs 的 Mouse Tracking）；实现。
- [ ] 提交 `feat(term-core): 鼠标与焦点事件编码`。

### Task 6: 重录语料与收尾

**Files:** `corpus/**`、`corpus/verdicts.toml`、`corpus/scripts/**`（新增几段：查询的应答、nvim 在有 DECRQM / Kitty 键盘应答时的启动）、`docs/01-term-core.md`、`docs/02-protocols.md`（Kitty 键盘按实现核对）、`docs/11-testing-perf.md`、`tools/esctest/README.md`。

- [ ] 重录全部语料（`corpus/scripts/record.sh`），隐私自查；逐段看快照的变化：应当只来自程序拿到了新的应答（nvim 用上同步输出、Kitty 键盘标志变了、终端名变了）。对照工具：没有未下结论的差异。
- [ ] esctest2 的三堆数字更新到 docs/11；两个模糊目标各 10 分钟；fmt、clippy（含 Windows 交叉）、`cargo test --workspace`、`berth-app --smoke`。
- [ ] 提交 `test: 重录语料（查询应答之后）` 与 `docs: S4a 计划 3 收尾`，推送，CI 三平台 + conformance。
