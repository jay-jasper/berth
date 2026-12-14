# S4a 计划 5：Unicode 表、模式 2027、S4a 收尾 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 字符占几格不再靠手写的区间表：宽度表与字素断点表从锁定版本的 UCD 生成、入库、可复现。默认仍按保守的 wcwidth 规则（每个码点各算各的宽度，零宽码点并进前一格）；程序打开模式 2027 之后按字素簇算（ZWJ 序列、区域指示符对、VS15 / VS16、谚文字母组合成一个簇、占一个位置）。然后给 S4a 收尾：验收报告、文档、清单。

**Architecture:** `tools/gen-unicode`（工作区里的一个小程序，没有依赖）读一个目录里的 UCD 文件，写出 `crates/term-core/src/unicode/tables.rs`；UCD 文件由 `tools/gen-unicode/fetch.sh` 按固定地址下载并核对 SHA-256，不入库（字素断点的一致性测试文件除外，它是测试数据）。`crates/term-core/src/unicode/` 分三块：`tables.rs`（生成物：有序区间表）、`width.rs`（`char_width`、`is_wide`、`is_zero_width`，现有的 `crate::width` 改成从这里转出）、`grapheme.rs`（UAX #29 的扩展字素簇断点状态机，一次喂一个码点）。`Screen::write_char` 在模式 2027 开着时带一个「上一个簇」的状态：新码点不断开就并进上一格，必要时把那一格从窄改成宽。协议、镜像、历史不用动——一格本来就能放多个码点，宽度由 daemon 说了算。

**Tech Stack:** Rust（term-core 无依赖；生成器只用 std）；`curl` 与 `shasum` / `sha256sum`（只在取 UCD 时）。规范：UAX #11（East Asian Width）、UAX #29（字素簇）、UTS #51（emoji）、contour 的 terminal-unicode-core（模式 2027）<https://github.com/contour-terminal/terminal-unicode-core>。

**Spec:** `docs/superpowers/specs/2026-12-14-s4-term-core-design.md`（§6.8、§7、§12）；`docs/01-term-core.md` 第 6 节。

## Global Constraints

- **版本锁定**：动工时取 unicode.org 上已正式发布的最新版本，版本号、每个文件的地址与 SHA-256 写在 `fetch.sh` 里，一份 ADR（`docs/decisions/ADR-0017-unicode-version.md`）记下版本与「为什么默认不按字素簇」。换版本 = 改 `fetch.sh`、重新生成、更新 ADR，三样一起。
- **可复现**：`cargo run -p gen-unicode -- --check <ucd 目录>` 在生成结果与入库的 `tables.rs` 不一样时失败。普通的 `cargo test` 不联网、不依赖 UCD 目录；CI 的 conformance 任务（本来就联网）跑 `fetch.sh` 加 `--check`。
- **默认行为（2027 关）尽量不变**：这是程序用自己的 wcwidth 算出来的那个世界。每个码点各算各的：零宽（Mn、Me、Cf 里除软连字符之外的、谚文中声与终声、变体选择符、ZWJ）并进前一格，East Asian Width 为 W / F 的占两格，其余一格；模糊宽度按窄。换成生成的表之后，现有测试（`tests/width.rs`、语料、对照）里变了的每一处都要有解释（新版本收了新字符、原来的手写表漏了），记进台账。
- **2027 开着时按簇**：一个扩展字素簇占一个位置；宽度 = 簇里第一个不是零宽的码点的宽度；带 VS16 且基字符是 emoji 变体序列的基字符时为 2；带 VS15 时为 1；区域指示符一对为 2（落单的一个按它自己的宽度）。具体规则以 terminal-unicode-core 的文本为准，动工时逐条核对，与上面不一致的地方以规范为准并记进台账。
- **簇只在「紧接着」时延续**：上一个簇的状态在任何不是「写字」的操作之后作废（控制字符、转义序列、光标移动、擦除、resize、模式切换）。作废之后来的扩展码点（落单的组合符号、ZWJ）按默认规则并进光标前面那一格——不能崩、不能把光标推到屏幕外面。
- **把窄格改宽**（VS16 到来时）是一次小的重排：那一格后面要多占一格。光标在行中：后面的格子被覆盖（和直接写一个宽字符一样），光标右移一格。光标已经在最后一列（待换行）：按宽字符折行的规则把这个簇搬到下一行行首（开着自动换行时），或者保持窄（没开时）。插入模式下多出来的一格要推开后面的内容。
- **内核不崩**：任意码点序列、任意屏幕尺寸（含 1 列）、2027 中途开关，都不 panic；每一行的格子宽度之和不超过列数；宽字符的头格后面一定是尾格。模糊测试的终端目标本来就覆盖任意字节，另加针对 Unicode 的性质测试。
- **性能**：ASCII 走快路径（小于 0x300 的码点不查表）。换表前后用同一份输入量一次吞吐（纯 ASCII、纯中文、混合 emoji 各 16 MiB，`--release`），数字记进台账；慢了 10% 以上要处理。两级查表之类的优化留给 S4b，除非这里就超了。
- **不做**：模糊宽度的设置项（S5）；渲染器对多码点簇的塑形（现在只画簇的第一个码点，组合符号与 ZWJ 序列画不对——记为已知缺口，S5 的文字管线做）；双向文字；重排（S4b）。
- 每个任务结束：`cargo test -p term-core`、语料与对照、`tools/esctest/run.sh --update`；动了写字路径的任务跑模糊测试 2 分钟。

## Review Focus

1. 生成器：UCD 文件解析（区间、注释、`@missing` 默认值）、相邻区间合并、各属性的优先级（零宽先于宽）；`--check` 真的能发现表被手改；`fetch.sh` 的校验和核对不能被跳过（下载失败、文件被换）。
2. 宽度表与 wcwidth 的出入：软连字符、U+1160–11FF、变体选择符、未分配的码位、私用区、代理区之外的非字符；每一处与 glibc / 常见终端不同的地方有没有理由。
3. 字素断点状态机：GraphemeBreakTest 全过；GB9c（Indic_Conjunct_Break）与 GB11（ZWJ 之后的 Extended_Pictographic）这两条带「回看」的规则在一次一个码点的写法下对不对。
4. 2027 的写字路径：簇状态什么时候作废；VS16 把窄改宽时在行尾、插入模式、1 列与 2 列的屏幕上的行为；宽字符头尾配对的不变量；`last_char`（REP 重复的是什么）与簇的关系。
5. 2027 的模式面：DECRQM 的应答、XTSAVE / XTRESTORE、软复位与全复位、备用屏切换时状态归谁、attach 回放时外层终端不认这个模式会怎样。
6. 默认行为有没有被 2027 的代码改到（2027 关着时与换表之前逐字一致，除了表本身的差别）。

---

### Task 1: 生成器、取数脚本、版本 ADR

**Files:** Create `tools/gen-unicode/{Cargo.toml,src/main.rs,fetch.sh,README.md}`、`docs/decisions/ADR-0017-unicode-version.md`、`crates/term-core/src/unicode/{mod.rs,tables.rs}`；Modify 根 `Cargo.toml`（工作区成员）、`.github/workflows/ci.yml`（conformance 任务加一步）、`.gitignore`（UCD 下载目录）。

- `fetch.sh <目录>`：下载 `EastAsianWidth.txt`、`extracted/DerivedGeneralCategory.txt`、`emoji/emoji-data.txt`、`emoji/emoji-variation-sequences.txt`、`auxiliary/GraphemeBreakProperty.txt`、`DerivedCoreProperties.txt`、`auxiliary/GraphemeBreakTest.txt`，逐个核对 SHA-256；任何一个不对就非零退出并删掉那个文件。已经在且校验和对的不重下。
- 生成器输出的表（都是有序、不相交、已合并的 `(起, 止)` 区间）：`WIDE`、`ZERO_WIDTH`、字素断点属性（`Prepend` / `Control` / `Extend` / `SpacingMark` / `L` / `V` / `T` / `LV` / `LVT` / `RegionalIndicator` / `ZWJ`，一张带属性的表）、`EXTENDED_PICTOGRAPHIC`、`INCB_CONSONANT` / `INCB_LINKER` / `INCB_EXTEND`、`EMOJI_VS_BASE`（能接 VS15 / VS16 的基字符）。文件头写明版本与「不要手改」。
- [ ] 测试（生成器自己的：解析一段内嵌的样例、合并相邻区间、优先级）；实现；跑 `fetch.sh` 与生成；`--check` 通过；手改一处表确认 `--check` 失败。
- [ ] ADR-0017：锁定的版本、文件清单、默认 wcwidth / 2027 才按簇的理由、换版本的步骤。
- [ ] 提交 `feat(tools): gen-unicode 与锁定版本的 Unicode 表`。

### Task 2: 宽度改用生成的表

**Files:** Create `crates/term-core/src/unicode/width.rs`；Modify `crates/term-core/src/width.rs`（改成转出，保留 `is_wide` / `is_zero_width` 的签名——`berth-render`、`berth-app` 在用）、`lib.rs`；Test `crates/term-core/tests/width.rs`。

- `char_width(c) -> u8`（0 / 1 / 2）；小于 0x300 的直接答 1（C0 / C1 不经过这里）；其余二分查表，零宽先于宽。
- [ ] 测试（先写）：逐类抽查（CJK、全角、谚文音节与字母、emoji 的 BMP 与增补平面、组合符号、变体选择符、ZWJ、软连字符、模糊宽度的几个、未分配的 CJK 扩展区）；与旧的手写表逐码点比一遍（0–0x10FFFF），把不同的区间打印出来，逐类写进台账并在测试里固定成「已知的差别」。
- [ ] 实现；语料回放与对照：新出现的差异下结论（多半是 alacritty 的 unicode-width 版本不同）；量吞吐并记录。
- [ ] 提交 `feat(term-core): 宽度表由 UCD 生成`。

### Task 3: 字素断点状态机

**Files:** Create `crates/term-core/src/unicode/grapheme.rs`、`crates/term-core/tests/data/GraphemeBreakTest.txt`（测试数据，文件头保留 Unicode 的版权声明）；Test `crates/term-core/tests/grapheme.rs`。

- `GraphemeState`（`Copy`，几个字节）与 `fn step(state, c) -> (断不断, 新状态)`：规则 GB3–GB13、GB9c、GB11、GB999。状态里要有：上一个码点的属性、区域指示符的奇偶、GB11 的「Extended_Pictographic Extend* ZWJ」进度、GB9c 的「辅音 … Linker」进度。
- [ ] 测试（先写）：GraphemeBreakTest 的每一行（÷ 断、× 不断）；另加手写的终端常见情形（家庭 emoji、旗帜、肤色、键帽 `1️⃣`、泰文与天城文、谚文 L+V+T）。
- [ ] 实现。
- [ ] 提交 `feat(term-core): 字素簇断点（UAX #29）`。

### Task 4: 模式 2027

**Files:** Modify `crates/term-core/src/{modes.rs,screen.rs,grid.rs,attach.rs,engine.rs}`、`tools/berth-rec/src/snapshot.rs`（模式词加 `graphemes`）、`tools/oracle/src/main.rs`（比较时去掉它：对照内核没有这个模式）；Test `crates/term-core/tests/{graphemes.rs,modes.rs,attach.rs}`。

- 模式表：`?2027` 从「固定关」改成可开关；DECRQM 答 1 / 2；XTSAVE / XTRESTORE、软复位（关）、全复位（关）；`Modes` 加 `grapheme_clusters`；两个屏共用一个开关（它是终端的属性，不是屏的）。
- 写字路径：2027 开着时，`write_char` 先问断点状态机。不断：并进上一格（上一格的位置记在簇状态里，不靠「光标前一格」猜——宽字符与待换行时光标前一格不是它）；VS16 / VS15 / 区域指示符成对时按 Global Constraints 改宽度。断：按簇的第一个码点的宽度走原来的路径，并开始新的簇状态。
- 簇状态作废的地方集中成一个函数，在 `execute`、`csi_dispatch`、`esc_dispatch`、`osc_dispatch`、`dcs_dispatch`、resize、屏切换的入口各调一次（不是散在每个操作里）。
- attach：`attach_sequence` 在 2027 开着时回放 `CSI ? 2027 h`，`detach_sequence` 关掉；外层终端不认时宽度可能对不上——写进 `berth attach` 的已知限制。
- [ ] 测试（先写）：2027 开 / 关时同一串字节的网格对照表（家庭 emoji 一格宽 2、旗帜、`☀` + VS16 由 1 变 2、`☀️` 在最后一列时折行、带 VS15 的 emoji 变 1、组合符号、谚文字母、落单的 ZWJ、簇中间插了一个 CUF）；宽度不变量的性质测试（固定种子的随机码点序列 × 几种屏幕尺寸，含 1 列与 2 列）；DECRQM / 保存恢复 / 复位。
- [ ] 实现；模糊测试 2 分钟；esctest 棘轮；语料加一段 `raw/12-graphemes`（合成内容）并重录、对照。
- [ ] 提交 `feat(term-core): 模式 2027（按字素簇算宽度）`。

### Task 5: S4a 收尾

- [ ] 两个模糊目标各 10 分钟；fmt、clippy（含 Windows 交叉）、`cargo test --workspace`、`berth-app --smoke`（本机锁屏时以 CI 为准）。
- [ ] 文档：docs/01 第 6 节标出落地的做法与已知缺口（渲染不塑形、模糊宽度没有设置项）；docs/11 的测试分层补上 gen-unicode 的复现检查与 GraphemeBreakTest；`tools/esctest/README.md` 的数字。
- [ ] S4a 验收报告（`docs/spike-report.md` 加一节「S4a 结项」）：规格 §7 的每一条自动化要求各自的结果；esctest2 的通过率与没过的类别、原因、各有多少个（规格要求 ≥ 80%，按现在的范围到不了：要补左右边距与矩形操作，这一条由负责人决定补还是带着缺口往下走）；键盘在三个平台实际报得出什么；渲染的已知缺口；手动验收清单的编号。
- [ ] 验收清单加：`printf '\e[?2027h👨‍👩‍👧 🇨🇳 ☀️ é\n'` 各占的格数与光标位置（开与不开 2027 各看一次）。
- [ ] 提交 `docs: S4a 计划 5 收尾与 S4a 结项报告`，推送，CI 三平台 + conformance（含 gen-unicode 的复现检查）。
