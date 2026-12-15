# S4a 计划 6：左右边距与矩形操作 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 补上 S4a 结项时差的那一条：esctest2 通过率从 58% 到 80% 以上。办法是把当初划在范围外的两类做掉——左右边距（DECLRMM / DECSLRM，以及各种操作在左右边距下的行为，52 个用例）与矩形、列操作（DECFRA / DECERA / DECSERA / DECCRA / DECCARA / DECRARA / DECIC / DECDC / DECFI / DECBI，87 个用例）。做完之后 tmux 能用左右边距加速垂直分屏里的滚动。

**Architecture:** `Screen` 多两个字段（左、右边距，闭区间）和一个模式位（`?69`）。所有「滚动」归结成一个原语：把矩形 `[top, bottom] × [left, right]` 里的格子上下或左右挪 n 格、空出来的用当前画笔擦掉——上下滚动（LF / RI / SU / SD / IL / DL）、列的插入删除（DECIC / DECDC / DECFI / DECBI / SL / SR）、行内的插入删除（ICH / DCH）都是它的特例。边距是整行宽时走现在的整行挪动（行为与性能都不变）。矩形操作是对一块格子逐格做事，共用 `rect()` 的坐标解析。

**Tech Stack:** Rust（term-core 无依赖）。行为以 xterm 为准：ctlseqs 与 esctest2 的用例；拿不准的看 xterm 的源码（`target/esctest2` 旁边没有源码，要看时按 `tools/esctest/README.md` 记的版本取 `util.c` / `cursor.c` / `screen.c`）。

**Spec:** `docs/superpowers/specs/2026-12-14-s4-term-core-design.md` 第 7 节（80%）与第 10 节（「esctest2 不到 80% 时再按类别补」）；`docs/spike-report.md`「S4a 结项」。

## Global Constraints

- **没开左右边距时一个字节都不变**：`?69` 关着（默认）时，所有现有的测试、语料、对照结论、esctest2 的基线原样通过。`CSI s` 在 `?69` 关着时仍然是保存光标（SCOSC），开着时才是 DECSLRM。
- **只有整行宽的上滚才进滚动历史**。左右边距不是整行时，滚出去的只是一块，不进历史（xterm 也是）。
- **宽字符不能被切成半个**：矩形的左右边界切到宽字符时，先把那个宽字符整个清掉再挪（和 ICH / DCH 现在的做法一致）。任何操作之后「头后面是尾、尾前面是头」的不变量都成立——模糊测试与 `tests/graphemes.rs` 的随机用例本来就在查。
- **坐标**：矩形操作的坐标受原点模式影响（从上、左边距算起，出不了边距）；不受原点模式影响时可以越过边距，裁到屏幕。DECCRA 的页号参数不看。
- **声称**：做完之后 DA1 加上 21（水平滚动）与 28（矩形编辑）——tmux 靠这两个属性判断能不能用左右边距与矩形填充。DECRQM `?69` 报可切换；DECRQSS 认 `s`（DECSLRM）。没做的（DECSNLS、状态行）仍然答无效。
- **attach**：外层终端要和 pane 用同样的边距，回放时带上 `?69h` 与 DECSLRM；detach 时关掉。外层不认左右边距时全屏程序的画面会乱——写进已知限制（和 2027 一样）。
- 每个任务结束：`cargo test -p term-core`、`tools/esctest/run.sh --update`（看新过了哪些、有没有退的）、语料与对照、模糊测试 2 分钟。
- **不做**：反向折行（模式 45）、80 / 132 列、DECSNLS、多页（DECCRA 的页号）、DECSACE 之外的选择范围。

## Review Focus

1. `?69` 关着时有没有任何行为变化（尤其 `CSI s`、CR、BS、折行、制表）。
2. 光标在边距之外时每个操作的行为（xterm 的规则是「在里面受边距约束，在外面按屏幕边界」，各操作不完全一样）。
3. 矩形原语：n 大于矩形尺寸、矩形只有一列或一行、边界上的宽字符、行的 `wrapped` 标记、保护属性、超链接编号。
4. 矩形操作的坐标：原点模式、越界、右下小于左上、参数缺省、DECCRA 的源与目的重叠。
5. DECCARA / DECRARA 的流模式（DECSACE 1）与矩形模式（2）的范围；哪些 SGR 参数认。
6. 历史：左右边距开着时不该有行进历史；关掉边距之后恢复正常。
7. 声称（DA1 的 21、28；DECRQM；DECRQSS）与实现一致；attach 的回放与恢复。

---

### Task 1: 边距状态、DECLRMM / DECSLRM、光标受边距约束

**Files:** Modify `crates/term-core/src/{screen.rs,modes.rs,reports.rs,engine.rs,terminal.rs}`；Test `crates/term-core/tests/margins.rs`。

- `?69`：可切换；关掉时左右边距回到整行。`CSI Pl ; Pr s`（开着 `?69` 时）：设边距并把光标放到原点；至少两列宽，否则不动。软复位、全复位、resize 把边距放回整行。
- 光标：CUF / CUB / HPR / CHA / HPA / CUP / HVP 在原点模式下从左边距算起并出不了边距；不在原点模式时，CUF / CUB 从边距里面出发的停在边距上，从外面出发的停在屏幕边上。CR 回到左边距（光标在左边距左边时回到第一列）；BS 停在左边距；制表停在右边距；光标位置报告在原点模式下按边距内的坐标报。
- 写字：在边距里面写到右边距就待换行，折到下一行的左边距；到了下边距就只滚这个矩形。在右边距右边的按屏幕边界折行。REP 同。
- [ ] 测试（先写，每条注明 esctest2 的用例名）；实现；esctest 的 BS / CHA / CHT / CR / CUB / CUF / CUP / HPR / HVP / DECSET_DECLRMM / DECSET_DECOM / DECSET_DECAWM / REP / SM 里与左右边距有关的转绿。
- [ ] 提交 `feat(term-core): 左右边距（DECLRMM / DECSLRM）与光标`。

### Task 2: 矩形滚动原语与上下滚动、行与字符的插入删除

**Files:** Modify `crates/term-core/src/{grid.rs,screen.rs}`；Test `tests/margins.rs`。

- `Grid::scroll_rect_up / down(top, bottom, x0, x1, n, pen)`；`insert_blanks` / `delete_chars` 加一个「到哪一列为止」。
- LF / IND / NEL / VT / FF / RI：光标在左右边距之内、到了上下边距时滚矩形；在左右边距之外时到了上下边距不滚也不动。SU / SD 滚矩形。IL / DL：光标在两组边距之内才做，只动边距内的列，光标到左边距。ICH / DCH：光标在边距之内才做，只挪到右边距为止。
- [ ] 测试；实现；DCH / DL / ICH / IL / IND / LF / NEL / RI / SD / SU / VT / FF / VPR 转绿。
- [ ] 提交 `feat(term-core): 左右边距下的滚动与插入删除`。

### Task 3: 列操作

**Files:** Modify `screen.rs`；Test `tests/margins.rs`。

- DECIC（`CSI Pn ' }`）/ DECDC（`CSI Pn ' ~`）：在光标所在的列插入 / 删除 n 列，范围是上下边距 × 光标列到右边距；光标在边距之外时不做。
- DECFI（`ESC 9`）/ DECBI（`ESC 6`）：光标右 / 左移一格；已经在右 / 左边距上时整个矩形左 / 右挪一列；在边距之外的屏幕边上时不动。
- SL / SR（`CSI Pn SP @` / `CSI Pn SP A`）：矩形左 / 右挪 n 列。
- [ ] 测试；实现；DECIC / DECDC / DECFI / DECBI 转绿。
- [ ] 提交 `feat(term-core): 列的插入、删除与水平滚动`。

### Task 4: 矩形的填充、擦除、复制

**Files:** Create `crates/term-core/src/rect.rs`；Modify `screen.rs`；Test `tests/rect.rs`。

- DECFRA（`CSI Pc ; Pt ; Pl ; Pb ; Pr $ x`）：用字符 Pc（32–126、160–255）与当前画笔填；DECERA（`$ z`）：擦成空白，不管保护；DECSERA（`$ {`）：只擦没有 DECSCA 保护的，不改属性；DECCRA（`CSI Pts ; Pls ; Pbs ; Prs ; Pps ; Ptd ; Pld ; Ppd $ v`）：复制，源与目的可以重叠（先取出来再写），目的越界的部分裁掉。
- [ ] 测试；实现；DECFRA / DECERA / DECSERA / DECCRA 转绿。
- [ ] 提交 `feat(term-core): 矩形的填充、擦除与复制`。

### Task 5: 矩形的属性修改

**Files:** Modify `rect.rs`、`screen.rs`、`reports.rs`（DECRQSS 的 `*x`）；Test `tests/rect.rs`。

- DECSACE（`CSI Ps * x`）：0 / 1 = 流（从起点到终点，中间的行取整行），2 = 矩形。DECCARA（`$ r`）：把范围内每格的属性按后面的 SGR 参数改（0、1、4、5、7、22、24、25、27；不改颜色）；DECRARA（`$ t`）：翻转（1、4、5、7；0 = 四个都翻）。
- [ ] 测试；实现；DECCARA / DECRARA 的两组各 10 个转绿。
- [ ] 提交 `feat(term-core): 矩形的属性修改（DECCARA / DECRARA / DECSACE）`。

### Task 6: 声称、attach、收尾

**Files:** Modify `reports.rs`（DA1、DECRQSS `s`）、`attach.rs`、`tools/berth-rec`（快照表头的边距）、`tools/oracle`、`corpus/`（一段 `raw/13-margins`）、`tools/esctest/README.md`、`docs/01`、`docs/11`、`docs/spike-report.md`。

- [ ] DA1 `?62;6;21;22;28c`；DECRQSS `$qs`；attach 回放与 detach 恢复；快照表头在边距不是整行时带 `lr=l,r`。
- [ ] 语料一段（合成内容：边距里的滚动、矩形填充与复制）；对照的结论（alacritty 不支持左右边距）。
- [ ] 两个模糊目标各 10 分钟；fmt、clippy（含 Windows 交叉）、`cargo test --workspace`。
- [ ] 文档：docs/01 第 4.3 节「不做」里划掉这两类并写落地；esctest 的数字与类别表；S4a 结项报告里「没达到的一条」改成结果。
- [ ] 提交 `docs: S4a 计划 6 收尾`，推送，CI。
