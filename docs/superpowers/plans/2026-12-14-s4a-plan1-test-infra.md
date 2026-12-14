# S4a 计划 1：测试设施（回放、语料、对照、esctest2、模糊测试）Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在动内核之前，先让「term-core 的行为对不对」能自动回答：真实程序的录制能回放成文本快照并与入库的快照比对；同一段录制能喂给一个现成内核做对照；esctest2 能对着 term-core 跑并留下基线；模糊测试的两个目标能跑。本计划不改内核的行为（只在需要导出状态时加只读的访问器）。

**Architecture:** 快照格式与回放放在 `tools/berth-rec`（它依赖 term-core）；语料在仓库根的 `corpus/`（录制、录制脚本、期望快照、对照结论）；对照工具 `tools/oracle` 是独立的 cargo 工程（不进工作区、不进产品依赖图），按路径依赖 `berth-rec` 以共用快照格式；esctest2 按固定提交拉到 `target/` 下运行，「终端」是 `berth-rec serve`；模糊测试在 `fuzz/`（cargo-fuzz，nightly）。

**Tech Stack:** Rust、Python 3（esctest2 自己）、`alacritty_terminal`（只在 `tools/oracle`）、cargo-fuzz。

**Spec:** `docs/superpowers/specs/2026-12-14-s4-term-core-design.md`（§5 反目标、§6.1、§7）。

## Global Constraints

- 文本快照（`.snap`）人能读、差异能定位：
  ```text
  # checkpoint 3 t=1250ms 80x24 cursor=12,5 visible alt
  |第 1 行的文字（行尾空白去掉）|
  |…|
  @ 0: 0-4 fg=1 bold; 5-9 bg=#102030 inverse      # 只列有非默认属性的行：列区间（闭区间）+ 属性
  ```
  颜色写法：默认不写、调色板 `fg=N`、真彩 `fg=#rrggbb`；标志 `bold`、`inverse`（内核以后加的属性接着加）；宽字符的尾格不出现在文字里。一个检查点一段，段之间空一行。
- 检查点：每条「用户输入」记录之前、每条 resize 记录之前、结尾。连续的输入记录之间没有输出时不重复出检查点。
- 回放时 resize 记录调用 `resize`；输入记录不喂给内核（它只是时间线上的标记）；内核的应答（`take_replies`）丢弃。
- 语料的隐私（规格 §5）：入库的录制只来自显示合成内容的程序；录制头里的环境变量只有 `HEADER_ENV` 那六个；脚本固定 `TERM=xterm-256color`、`LANG=en_US.UTF-8`、不读用户配置（`nvim -u NONE -i NONE`、`vim -u NONE -i NONE -n`、`less` 不读 lesskey、`git` 用 `GIT_CONFIG_GLOBAL=/dev/null` 与固定的作者 / 时间）。录制在一个固定名字的临时目录里跑（`/tmp/berth-corpus`），提示符与路径里不出现用户名。入库前逐个文件搜一遍用户名、主机名、家目录。
- 语料数量：nvim 20、vim 20、less 5、git 5、原始转义 / curses 脚本 10。
- 对照的差异：`corpus/verdicts.toml` 里有结论的不再报；本计划结束时允许有「term-core 还没实现」类的结论（后面的计划逐条消掉），但不允许有没看过的差异。
- esctest2：固定提交 `82893b9fcf97cedc5c856d70dc2fbfde8a3bc6bb`；基线文件记通过的用例名（排序），以后只增不减。
- 模糊测试不进稳定工具链的 `cargo test`；CI 里是手动触发的单独工作流。
- `tools/oracle` 不进工作区（`exclude`），`cargo deny` 的禁用清单不变。

## Review Focus

1. 快照格式能不能把后面计划要加的属性（下划线样式、超链接、光标形状）接进去而不重写所有期望文件。
2. 入库的录制里有没有本机的信息（用户名、主机名、家目录、真实的进程或文件名）。
3. 回放与对照用的是不是同一组检查点（否则比的不是同一时刻）。
4. esctest2 的「终端」是否如实：应答只来自 term-core，没有在工具里替它答。

---

### Task 1: 快照与回放

**Files:** Create `tools/berth-rec/src/snapshot.rs`、`src/replay.rs`；Modify `src/lib.rs`、`src/main.rs`（`replay FILE`：打印快照）、`Cargo.toml`（依赖 term-core）；Test `tools/berth-rec/tests/replay.rs`。

```rust
pub struct Snap { pub index: usize, pub t_ms: u32, pub cols: u16, pub rows: u16, pub cursor: Option<(u16, u16)>, pub alt: bool, pub lines: Vec<String>, pub attrs: Vec<(u16, String)> }
pub fn snap_of(grid: &RenderGrid, modes: &Modes, index: usize, t_ms: u32) -> Snap;
pub fn to_text(snaps: &[Snap]) -> String;
pub fn checkpoints(records: &[Record]) -> Vec<usize>;          // 在哪几条记录之前出检查点（结尾另算）
pub fn replay(head: &Header, records: &[Record]) -> Vec<Snap>;  // 用 term-core
```

- [ ] 测试：手写的记录流（输出、输入、resize）→ 期望的检查点位置与快照文字；属性行的区间合并；宽字符；`to_text` 的格式逐字固定。
- [ ] 提交 `feat(berth-rec): 文本快照与回放`。

### Task 2: 脚本录制与首批语料

**Files:** Modify `tools/berth-rec/src/main.rs`（`record --script FILE --size CxR`：不需要真实终端，按脚本喂输入）；Create `corpus/scripts/*.sh` 与 `corpus/scripts/lib.sh`、`corpus/*/*.berthrec`、`corpus/README.md`；Test `tools/berth-rec/tests/corpus.rs`（回放 `corpus/` 下全部录制，与同名 `.snap` 比对；`BERTH_UPDATE_CORPUS=1` 重写）。

- 脚本格式（每行一条）：`wait MS`、`send TEXT`（C 风格转义：`\e`、`\r`、`\x03`…）、`resize COLS ROWS`、`until-quiet MS`（等输出静下来这么久，最多 5 秒）。
- [ ] 录制脚本 + 录制 + 生成期望快照；逐个文件做隐私检查（Global Constraints）。
- [ ] `cargo test -p berth-rec --test corpus` 通过。
- [ ] 提交 `test: 回放语料（nvim、vim、less、git、原始转义）`。

### Task 3: 对照工具

**Files:** Create `tools/oracle/Cargo.toml`、`src/main.rs`、`compare.sh`、`README.md`；Modify `Cargo.toml`（`exclude = ["tools/oracle"]`）；Create `corpus/verdicts.toml`。

- `oracle FILE.berthrec` → 同一种快照（同一组检查点，来自 `berth_rec::checkpoints`）。
- `compare.sh`：对 `corpus/` 每一段，`berth-rec replay` 与 `oracle` 的输出做 diff；按 `verdicts.toml`（`[[verdict]] file、checkpoint、who = "term-core" | "oracle" | "both-ok"、why`）过滤；有未下结论的差异时非零退出并打印。
- [ ] 跑一遍，把每个差异看过并写结论（「term-core 未实现：…」的归到后面的计划）。
- [ ] 提交 `test: 与 alacritty_terminal 的对照工具`。

### Task 4: esctest2

**Files:** Modify `tools/berth-rec/src/main.rs`（`serve --size CxR -- CMD…`：在 PTY 里跑 CMD，输出喂 term-core，应答写回）；Create `tools/esctest/run.sh`、`tools/esctest/baseline.txt`、`tools/esctest/README.md`。

- `run.sh`：把 esctest2 的固定提交拉到 `target/esctest2`（已有就跳过），用 `berth-rec serve` 跑全部用例，输出通过 / 失败的用例名到 `target/esctest/result.txt`；与 `baseline.txt` 比：基线里的用例有没通过的 → 非零退出；多通过的打印出来（`--update` 写回基线）。
- [ ] 跑通，记下基线与通过率（现在是多少就是多少）。
- [ ] 提交 `test: esctest2 的运行脚本与基线`。

### Task 5: 模糊测试

**Files:** Create `fuzz/Cargo.toml`、`fuzz/fuzz_targets/parser.rs`、`fuzz/fuzz_targets/terminal.rs`、`.github/workflows/fuzz.yml`（手动触发，每个目标 5 分钟）；Modify `Cargo.toml`（`exclude` 加 `fuzz`）；`crates/term-core/tests/robustness.rs` 加固定种子的随机字节 + 随机 resize 用例。

- [ ] 本地每个目标跑 10 分钟；崩溃就修（修的是内核的 bug，带回归用例）。
- [ ] 提交 `test: 模糊测试目标`。

### Task 6: CI 与文档

**Files:** Modify `.github/workflows/ci.yml`（`conformance` 任务，ubuntu：对照 + esctest2）、`docs/11-testing-perf.md`（标出已落地的）、`docs/01-term-core.md`（「图片改为要做（S4c）」、S4a 的入口）。

- [ ] fmt、clippy（含 Windows 交叉）、`cargo test --workspace`；提交 `docs: S4a 测试设施`，推送，CI 三平台 + conformance（失败就修）。
