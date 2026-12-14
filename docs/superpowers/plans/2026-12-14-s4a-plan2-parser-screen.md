# S4a 计划 2：解析器、屏幕操作、SGR、字符集、模式表 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** term-core 的解析器补成完整的 14 状态机，屏幕操作、制表、字符集、SGR、模式表补到规格 §6.2–§6.4 写的范围；先让 esctest2 能起步（它靠三个查询读回终端状态），之后每个任务都用 esctest2、回放语料、对照内核三样东西验证。计划结束时 `corpus/verdicts.toml` 里「term-core 还没实现」的条目清零，esctest2 的基线从 0 涨到光标 / 编辑 / 擦除 / 制表 / 模式这几类的大部分用例。

**Architecture:** 解析器（`parser.rs`）只管切分：`Perform` 多出 DCS 与 APC 的入口，上限都在解析器里。屏幕状态（`screen.rs`）按职责拆开：`modes.rs`（一张静态表驱动 DECSET / DECRST / SM / RM 与 DECRQM）、`tabs.rs`（制表位）、`charset.rs`（G0–G3 与 DEC 特殊图形）、`sgr.rs`（属性解析）；`screen.rs` 留下光标、区域、编辑。单元格的属性在 `grid.rs` 里从「粗体、反显」扩成一组标志加下划线样式与下划线颜色；`RenderCell` / `RenderGrid` 把它们带出去（协议与渲染的接线在计划 4，本计划里 daemon 仍只发它已有的字段）。

**Tech Stack:** Rust（term-core 无依赖）、esctest2（Python，按固定提交）、`alacritty_terminal`（只在 `tools/oracle`）。

**Spec:** `docs/superpowers/specs/2026-12-14-s4-term-core-design.md`（§6.2、§6.3、§6.4 的模式表与 DECRQM、§7）。

## Global Constraints

- **以 xterm 为准**（ctlseqs：<https://invisible-island.net/xterm/ctlseqs/ctlseqs.html>）；xterm 与 DEC 手册不一致时跟 xterm（esctest2 也是这个立场）。对照内核与 xterm 不一致时跟 xterm，结论写进 `corpus/verdicts.toml`（`who = "oracle"`）。
- **每个分派处理器的单元测试带出处**：测试名或注释写明它对应的 esctest2 用例（`CUPTests.test_CUP_RespectsOriginMode`）或语料段（`raw/08-tabs-wrap`）。
- **每个任务结束时三样都跑**：`tools/esctest/run.sh --update`（基线只增不减，提交信息里写通过数的变化）；`cargo test -p berth-rec --test corpus`（快照变了就逐个看差异——变对了才用 `BERTH_UPDATE_CORPUS=1` 重写，提交信息里说明哪几段为什么变）；`cd tools/oracle && cargo run -- compare ../../corpus`（结论按检查点带指纹：修好的差异从 `diffs` 里删掉；差异变了会被重新报出来，重新看过再改指纹；新出现的差异下结论）。
- **不重录语料**：录制是程序对当时那个终端的输出；本计划只改 term-core 对同一串字节的解释。重录留到计划 3（那时应答变了，程序会走新的路径）。
- **esctest2 的运行参数**已经固定在 `run.sh`（`--expected-terminal=xterm --xterm-version=413`，见 `tools/esctest/README.md`）：校验和把空格与没写过的格都算成空格、不取负。本计划不动它。README 里列的 44 个盲区用例（xterm 的已知 bug、要开选项的）靠单元测试与语料来管。
- **解析器的上限**（超限整条丢弃，不 panic、不无限缓冲）：CSI 参数 32 个（多的丢弃并置 `overflowed`）、中间字节 2 个、OSC 4096 字节（OSC 52 的 100 KiB 与 OSC 8 的 URI 上限在计划 4）、DCS 4096 字节、APC / SOS / PM 4096 字节。`MAX_IN_FLIGHT` 不变。
- **应答**只经 `Screen::reply`（有 `MAX_REPLY_BYTES` 的总上限），顺序与查询一致。本计划新增的应答：`CSI 18 t`、DECRQCRA、DECRQM、`CSI ? 6 n`。别的查询在计划 3。
- **`Perform` 是 crate 内部接口**，可以改；`TermEngine` 与 `RenderCell` / `RenderGrid` / `Modes` 是别的 crate 在用的：只加不改（加字段要给默认值、加访问器），`berthd`、`berth-app`、`berth-canvas` 在本计划里不改行为。
- **模糊测试的不变量跟着接口走**：`fuzz/fuzz_targets/parser.rs` 的 `Act` 加上新的入口，「怎么分块都一样」继续成立；`terminal` 目标与 `robustness.rs` 的应答上限按 `MAX_REPLY_BYTES` 写。每个改了解析器的任务结束时本地各跑 2 分钟，计划结束时各跑 10 分钟。
- **不做**：左右边距（DECLRMM / DECSLRM）、矩形操作（DECFRA / DECERA / DECCRA 等；DECRQCRA 只做 esctest2 读屏幕要的那一种）、双宽双高行、软字体、ReGIS / sixel、`CSI t` 里会动窗口的操作（一律忽略）。滚动历史、resize 时的历史进出在计划 4。键盘、鼠标、其余查询在计划 3。
- 现有的端到端测试（attach、审查回传、括号粘贴、状态记录）与 `robustness.rs` 不回退。

## Review Focus

1. 解析器的状态转移有没有照着 14 状态的表来（任何状态下 CAN / SUB 回 Ground、ESC 开新序列、C1 的 8 位形式在 UTF-8 下不当控制符），上限有没有哪条路径绕得过去。
2. 屏幕操作在边界上的行为：滚动区域内外、原点模式、「待换行」状态在每个操作之后是清还是留、宽字符被切开时的修复。
3. 为了让 esctest2 通过而写的东西有没有「只对测试成立」的捷径（比如校验和只在单格时对）。
4. 快照里新增的属性词有没有让旧的期望文件产生与行为无关的变化。
5. `RenderCell` 的扩展有没有让 daemon → 窗口这条路径的内存或拷贝明显变重（8 字节单元格在 S4b，这里先别把它变得更难做）。

---

### Task 1: esctest2 起步——三个查询

**Files:** Modify `crates/term-core/src/screen.rs`（`CSI 18 t`、`CSI ? 6 n`、DECRQCRA）、`parser.rs`（如果 `CSI … * y` 的中间字节现在被丢了）；`tools/esctest/baseline.txt`；Test `crates/term-core/tests/queries.rs`。

esctest2 的每个用例在 `reset()` 里问文字区大小（`CSI 18 t` → `CSI 8 ; 行 ; 列 t`），之后用光标位置（`CSI 6 n`，已有）和单格的矩形校验和（DECRQCRA：`CSI Pid ; Pp ; Pt ; Pl ; Pb ; Pr * y` → `DCS Pid ! ~ XXXX ST`）读回屏幕。

- [ ] 读 `target/esctest2/esctest/escutil.py` 的 `GetChecksumOfRect` / `AssertScreenCharsInRectEqual` 与 `esc.py` 的 `empty()` / `blank()`，按 xterm 413 的算法实现校验和（空格与没写过的格都算空格；属性算不算进去照 xterm 的文档）。算法对任意矩形都成立，不只对单格。
- [ ] 测试（先写）：`CSI 18 t` 在几种尺寸下的应答；`CSI ? 6 n` 的形状；DECRQCRA 对空屏、单字符、宽字符的两格、带属性的格、越界矩形、`Pp` 不是 0 或 1 时的应答；三者的应答顺序与查询顺序一致。
- [ ] 实现；`tools/esctest/run.sh --update`，第一批真实的基线入库。把仍然全类失败的类别名记进台账（后面的任务按它排优先级）。
- [ ] 提交 `feat(term-core): 文字区大小与矩形校验和查询（esctest2 起步）`。

### Task 2: 解析器补全

**Files:** Modify `crates/term-core/src/parser.rs`、`screen.rs`（接上新的 `Perform` 入口，先都忽略）、`fuzz/fuzz_targets/parser.rs`；Test `parser.rs` 内的单元测试。

```rust
pub trait Perform {
    fn print(&mut self, c: char);
    fn execute(&mut self, byte: u8);
    fn csi_dispatch(&mut self, params: &Params, private: Option<u8>, intermediates: &[u8], action: u8);
    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8);
    fn osc_dispatch(&mut self, data: &[u8]);
    /// 一条完整的 DCS：参数、中间字节、终结字节、数据（不含 ST）。超限的不会到这里。
    fn dcs_dispatch(&mut self, params: &Params, private: Option<u8>, intermediates: &[u8], action: u8, data: &[u8]);
    /// 一条完整的 APC（计划 2 里只有上限与丢弃；S4c 的图片从这里进）。
    fn apc_dispatch(&mut self, data: &[u8]);
}
```

DCS 用「攒完再给」而不是 hook / put / unhook 三段：S4a 里的 DCS（DECRQSS、XTGETTCAP）都很短，一次给完处理器更简单；S4c 要流式时再拆。

- [ ] 测试（先写）：状态表逐条——每个状态下的 CAN、SUB、ESC；CSI 的中间字节（`CSI 1 SP q`、`CSI ! p`、`CSI ? 1 $ p`）、私有标记只认第一个字节位置、冒号子参数、参数溢出、`CsiIgnore`（非法顺序）；DCS 的参数 / 中间字节 / 数据、BEL 不结束 DCS、ST 两种写法（`ESC \` 与 0x9C 在 UTF-8 下不算）；OSC 的 BEL 与 ST；APC / SOS / PM 吞到 ST；每个上限恰好够与超一个字节；UTF-8：跨块续接、过长编码、代理区、截断后跟 ASCII（替换成 U+FFFD 且不吞后面的字节）；C0 控制符在 CSI 中间照常执行。
- [ ] 实现；`fuzz` 的 `Act` 加 `Dcs`、`Apc`（`Perform` 的新入口不给默认实现——漏记的话 CI 里「模糊目标还能编译」那一步会拦住），各跑 2 分钟。
- [ ] 提交 `feat(term-core): 解析器补全（DCS、APC、中间字节、上限）`。

### Task 3: 模式表与 DECRQM

**Files:** Create `crates/term-core/src/modes.rs`；Modify `screen.rs`（DECSET / DECRST / SM / RM 改成查表）、`lib.rs`；Test `crates/term-core/tests/modes.rs`。

```rust
pub(crate) enum ModeKind { Dec, Ansi }
pub(crate) struct ModeDef { pub kind: ModeKind, pub number: u16, pub get: fn(&Screen) -> ModeState, pub set: fn(&mut Screen, bool) }
pub(crate) enum ModeState { Set, Reset, PermanentlySet, PermanentlyReset }   // 表里没有 = 不认识（应答 0）
pub(crate) static MODES: &[ModeDef];
```

首批：DEC 1、6（DECOM）、7（DECAWM）、12、25、47、66、1000、1002、1003、1004、1006、1015、1047、1048、1049、2004、2026、2027（认得，行为在计划 5）、9001（认得、不动作）；ANSI 4（IRM）、20（LNM）。DECRQM：`CSI ? Ps $ p` → `CSI ? Ps ; Pm $ y`，`CSI Ps $ p` → `CSI Ps ; Pm $ y`。

- [ ] 测试（先写）：表里每个模式的置位、复位、DECRQM 应答；不认识的模式应答 0；一条序列里多个模式；1048 的保存 / 恢复光标；现有的 47 / 1047 / 1049、鼠标、2026 的行为逐条照旧（把 `screen.rs` 里现有的测试搬过来）。
- [ ] 实现（6、7、4、20 在这里只是开关，行为在 Task 4、5）；esctest 基线更新。
- [ ] 提交 `feat(term-core): 模式表与 DECRQM`。

### Task 4: 光标、区域与编辑

**Files:** Modify `crates/term-core/src/screen.rs`、`grid.rs`；Test `crates/term-core/tests/screen_ops.rs`。

- CNL / CPL、HPA（`` ` ``）、HPR（`a`）、VPR（`e`）、HVP、REP（`b`，重复上一个可打印字符，含宽字符）、IND / NEL / RI 在区域内外、SCOSC / SCORC（`CSI s` / `CSI u`——与 Kitty 的 `CSI > u` 等靠私有标记区分）、DECSC / DECRC 连同原点模式、字符集、待换行状态、DECALN（`ESC # 8`）、DECSTR（`CSI ! p`）、RIS。
- 原点模式（DECOM）：CUP / HVP / VPA 相对滚动区域，光标夹在区域内；`CSI 6 n` 报相对位置。
- 自动换行（DECAWM）关闭时光标停在最后一列并覆盖；「待换行」状态：哪些操作清掉它（按 xterm：光标移动、擦除、ED / EL 等清；SGR 不清）列成一张表写在 `screen.rs` 顶上，测试逐条对。
- 插入模式（IRM）：打印前把行内的字往右推（宽字符两格）。
- LNM：LF / VT / FF 带回车。
- ICH / DCH / ECH / IL / DL / SU / SD 的边界：光标在区域外时 IL / DL 不动作；参数大于剩余行列；宽字符被切开。
- [ ] 测试（先写，每条带 esctest2 用例名）；实现；esctest 基线更新；语料快照与对照结论更新（`raw/02-cursor`、`raw/05-insert-delete` 的结论应当消掉）。
- [ ] 提交 `feat(term-core): 光标与编辑操作补全、原点模式、插入模式`。

### Task 5: 制表、字符集、选择性擦除

**Files:** Create `crates/term-core/src/tabs.rs`、`charset.rs`；Modify `screen.rs`、`grid.rs`（单元格的保护标志）；Test `crates/term-core/tests/tabs_charset.rs`。

- 制表位：位图（每列一位），默认每 8 列；HT、CHT（`I`）、CBT（`Z`）、HTS（`ESC H`）、TBC（`CSI 0 g`、`CSI 3 g`）；resize 变宽时新列按每 8 列补默认的制表位（xterm 的做法）。
- 字符集：G0–G3 的指定（`ESC ( 0`、`ESC ( B`、`ESC ) 0`……）、SO / SI、`ESC n` / `ESC o`（LS2 / LS3）、单次切换 SS2 / SS3；DEC 特殊图形 0x5F–0x7E 映射到 Unicode（表写全，带 ctlseqs 的出处）；DECSC / DECRC 保存字符集状态；RIS / DECSTR 复位。
- 保护属性 DECSCA（`CSI Ps " q`）与选择性擦除 DECSED（`CSI ? Ps J`）、DECSEL（`CSI ? Ps K`）：只擦没有保护的格；普通的 ED / EL 不管保护。
- [ ] 测试（先写）；实现；esctest 基线更新；`raw/08-tabs-wrap`、`raw/09-charset` 的结论消掉（`08` 里 CBT 那一处如计划 1 所料改成 `who = "oracle"`，先对着 xterm 的文档确认）。
- [ ] 提交 `feat(term-core): 制表位、字符集、选择性擦除`。

### Task 6: SGR 全集、光标样式与快照的属性

**Files:** Create `crates/term-core/src/sgr.rs`；Modify `grid.rs`（`Pen`）、`engine.rs`（`RenderCell` 的访问器、`RenderGrid` 的光标形状）、`screen.rs`（DECSCUSR `CSI Ps SP q`）；`tools/berth-rec/src/{snapshot.rs,replay.rs}`、`tools/oracle/src/main.rs`（属性词）；Test `crates/term-core/tests/sgr.rs`、`tools/berth-rec/tests/replay.rs`。

```rust
pub struct Pen { pub fg: Color, pub bg: Color, pub underline_color: Color, pub flags: Flags, pub underline: Underline }
// Flags：BOLD、FAINT、ITALIC、BLINK、INVERSE、HIDDEN、STRIKE、OVERLINE、PROTECTED（位标志，自己写，不引入 bitflags）
pub enum Underline { None, Single, Double, Curly, Dotted, Dashed }
pub enum CursorShape { Block, Underline, Bar }      // RenderGrid：cursor_shape、cursor_blink
```

- SGR：1 / 2 / 3 / 4（含 `4:0`–`4:5`）/ 5 / 7 / 8 / 9 / 21（双下划线）/ 22–29 / 53 / 55；30–37、40–47、90–97、100–107、38 / 48（`5`、`2`，冒号与分号两种写法，冒号写法里的色彩空间位）、39 / 49、58 / 59；一条序列里前面的参数不认识不影响后面的。
- 表头的模式词：本计划新增的模式里影响后续输出的（原点 `origin`、关闭自动换行 `no-wrap`、插入 `insert`、LNM `lnm`）加进 `mode_words`（`tools/berth-rec/src/replay.rs` 与 `tools/oracle/src/main.rs` 两边同一张表；alacritty 的 `TermMode` 有 ORIGIN / LINE_WRAP / INSERT / LINE_FEED_NEW_LINE）——这一条在 Task 3 做，写在这里是因为它和属性词是同一种扩展。
- 快照的属性词（接在现有的 `fg=` `bg=` `bold` `inverse` 后面，固定顺序）：`faint` `italic` `blink` `hidden` `strike` `overline` `ul=single|double|curly|dotted|dashed` `ulc=…`。旧的期望文件只在真的有这些属性的地方变。对照适配层同步加（alacritty 没有的属性——如 `overline`、`blink`——在比对时从两边都去掉，写在 `tools/oracle/README.md` 的「归一化」里）。
- [ ] 测试（先写）；实现；语料快照更新（预期 nvim / vim / less 的斜体与下划线处会多出属性词，逐段看）；esctest 基线更新。
- [ ] 提交 `feat(term-core): SGR 全集、下划线样式、光标样式`。

### Task 7: resize 的语义

**Files:** Modify `crates/term-core/src/screen.rs`、`grid.rs`、`tabs.rs`；Test `crates/term-core/tests/resize.rs`、`robustness.rs`。

不重排。变窄截断、变宽补空；变矮时主屏保住光标所在的行（从顶部去掉行——这些行在计划 4 进滚动历史，这里先丢）、变高时底部补空行；备用屏只夹紧光标；滚动区域复位为整屏；待换行状态按新的宽度重新判断；制表位见 Task 5。

- [ ] 测试（先写）：每种方向的 resize 之后光标、区域、内容的位置；宽字符被切在边上；连续 resize；`corpus` 里带 resize 的几段（`nvim/15-resize`、`vim/15-resize`）与对照内核一致或有结论。
- [ ] 实现；两个模糊目标各 2 分钟。
- [ ] 提交 `feat(term-core): resize 保住光标所在的行`。

### Task 8: 收尾

**Files:** Modify `docs/01-term-core.md`（解析器、模式表、字符集的实际做法）、`docs/11-testing-perf.md`（esctest2 的现状）、`corpus/verdicts.toml`、`tools/esctest/README.md`。

- [ ] `corpus/verdicts.toml` 里不再有 `who = "term-core"` 的条目；还剩的逐条复核依据。
- [ ] esctest2：把仍然失败的用例按类别数一遍，分成「计划 3 / 4 / 5 会做的」「本计划范围内但没过的」「不做的（左右边距、矩形操作……）」三堆，写进台账；第二堆要么修掉，要么写明原因。
- [ ] 两个模糊目标各 10 分钟；fmt、clippy（含 Windows 交叉）、`cargo test --workspace`、`berth-app --smoke`。
- [ ] 提交 `docs: S4a 计划 2 收尾`，推送，CI 三平台 + conformance。
