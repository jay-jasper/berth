# S4a 计划 4：OSC、同步输出、滚动历史、协议增量与接线 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** term-core 把程序经 OSC 告诉终端的事情都接住并变成事件（标题、cwd、超链接、剪贴板写入、命令标记、颜色）；同步输出有超时；主屏滚出去的行进滚动历史并能导出；然后把计划 2、3 里只做在内核里的东西接到 daemon、协议与窗口：新的单元格属性、光标样式、键盘事件的新字段、鼠标、焦点、单元格的像素大小。计划结束时，在 Berth 的窗口里跑 nvim 能用鼠标、能看到下划线与斜体，agent 的 TUI 能收到 Shift+Enter。

**Architecture:** OSC 的解析拆到 `crates/term-core/src/osc.rs`（按编号分派，每一种一个小函数，产出 `TermEvent` 或改内核状态）；颜色表在 `palette.rs`（程序改过的调色板项与前景 / 背景 / 光标色，供查询应答与渲染用）；超链接是每屏一张去重的 URI 表（`links.rs`），单元格里存编号；滚动历史在 `history.rs`（`VecDeque<Row>` 加字节数上限）。协议只加不改：`term-proto` 的样式键、按键、新的鼠标与焦点输入、光标样式、单元格像素；`berthd` 把它们与内核接起来；`berth-app` 把窗口的鼠标、焦点、键盘的新信息发出去，渲染器画新的属性。

**Tech Stack:** Rust；prost（`term-proto`，只加字段）；wgpu 渲染器（下划线样式、斜体、淡色、删除线、上划线、光标形状）。

**Spec:** `docs/superpowers/specs/2026-12-14-s4-term-core-design.md`（§6.4 的 OSC 查询、§6.5 的协议部分、§6.6、§6.7、§6.9、§7）；`docs/02-protocols.md` 第 1、4、6 节；`docs/08-protocol-transport.md`。

## Global Constraints

- **OSC 的内容是不可信的**：进事件之前剥掉控制字符，限长（标题 4096 字节、cwd 4096、通知沿用现有的上限、超链接 URI 2048、OSC 52 的数据 100 KiB——解析器对 OSC 52 单独放宽上限，其余仍是 4096）。超限的整条丢弃。
- **不回显**：颜色查询（OSC 4 / 10 / 11 / 12）的应答只含我们自己格式化的数字；标题报告仍然不答（计划 3）；OSC 52 的**读**请求（`?`）丢弃——剪贴板的内容不经程序的一句话就交出去（docs/02 第 6 节：读要用户确认或白名单，这个开关在 S5 之后才有，现在一律不答）。
- **OSC 8 的 URI 只存不点**：内核只记「这一格属于哪个链接」；打开时的协议白名单在窗口层（docs/02 第 6 节），本计划不做打开。
- **同步输出**：`take_delta` 要知道现在几点——内核不读时钟，时间由调用方传（`take_delta(now_ms)`）；模式 2026 开着超过 150 ms 强制结束。daemon 现有的「同步期间暂停发 ScreenDelta」逻辑（`sync_ends`）改成只依赖内核给不给 delta。
- **滚动历史**：只有主屏产生；按估算字节数封顶（默认 8 MiB，构造参数）；`ED 3` 清空；resize 变矮时让出的行进历史、变高时从历史取回（计划 2 的 Task 7 留的口子）。历史行带软换行标记（计划 5 之后的重排要用；现在只存）。
- **协议只加不改**（`crates/term-proto`）：新字段都用新的 tag，旧客户端忽略它们仍然能用；v1 的黄金字节样本不变（新字段在 v1 样本里是空的）；schema 基准用 `BERTH_UPDATE_SCHEMA=1 cargo test -q -p term-proto` 更新并在提交里说明加了什么。
- **窗口层给不了的就留空**：按键的 `shifted` / `base`、松开与重复事件，各平台能给多少给多少（留给实现方的问题：先查 nsh 在三个平台上各能拿到什么，再定协议字段）。给不了时 Kitty 协议的对应部分自然不上报，不编造。
- **鼠标的归属**：程序开了鼠标上报时事件归程序（`encode_mouse` 返回字节）；没开时归窗口（现在窗口对鼠标什么也不做，选区与滚动在 S5）。按住 Shift 时总是归窗口（xterm 的惯例：让用户在开了鼠标的程序里还能选字）——S5 之前就是丢弃。
- 每个任务结束：`cargo test` 相关的 crate、`tools/esctest/run.sh --update`、语料与对照；动了协议的任务跑 `term-proto` 的 schema 与黄金样本测试；动了 daemon / 窗口的任务跑端到端测试（attach、审查回传、括号粘贴）与 `berth-app --smoke`。
- **不做**：窗口里翻看滚动历史、选区与复制、点击打开链接、命令块的操作（都在 S5）；OSC 52 的读；调色板对渲染的影响之外的主题功能；sixel / 图片（S4c）。

## Review Focus

1. OSC 的每一种：限长、剥控制字符、畸形输入；有没有哪条路径把程序给的内容送回它的输入。
2. 超链接表：引用计数在覆盖、擦除、滚出屏幕、resize、备用屏切换、全复位时对不对；上限（4096 条）满了之后的行为；会不会泄漏。
3. 滚动历史的字节数估算与上限；resize 时历史与屏幕之间行的进出；备用屏不产生历史。
4. 同步输出的超时：时间只来自调用方；超时之后的状态（模式是否还报成开着）；daemon 的节流定时器能不能触发超时。
5. 协议兼容：旧样本能解；新字段缺省时行为与以前逐字一致；daemon 与窗口版本不一致时不崩。
6. 接线之后的端到端：键盘的新字段在三个平台各拿到了什么；鼠标坐标换算（像素 → 格子，含 HiDPI 与内边距）；焦点事件不重复、不丢。

---

### Task 1: OSC 的解析拆分与标题、cwd、图标名

**Files:** Create `crates/term-core/src/osc.rs`；Modify `screen.rs`（`osc_dispatch` 只做分派）、`engine.rs`（`TermEvent::Cwd`）、`parser.rs`（按编号的上限：OSC 52 为 100 KiB）；Test `crates/term-core/tests/osc.rs`（把现有的 OSC 测试搬过来）。

- OSC 0 / 2 标题（已有）、OSC 1 图标名（忽略）、OSC 7 cwd（`file://host/path`：只取路径，百分号解码，主机名不是本机时丢弃——留给 daemon 判断，内核给出主机与路径）。标题栈：`CSI 22 ; Ps t` 压、`CSI 23 ; Ps t` 弹（深度上限 10；vim 进出时用）。
- [ ] 测试（先写）；实现；esctest 基线更新。
- [ ] 提交 `feat(term-core): OSC 解析拆分、cwd、标题栈`。

### Task 2: 颜色的设置、查询与复位

**Files:** Create `crates/term-core/src/palette.rs`；Modify `osc.rs`、`engine.rs`（`RenderGrid` 之外给出调色板的访问器：`TermEngine::palette()`）；Test `tests/osc.rs`。

- OSC 4（调色板项）、10 / 11 / 12（前景、背景、光标色）：设置（`rgb:rr/gg/bb`、`#rrggbb`、`rgb:rrrr/gggg/bbbb` 几种写法；颜色名不认）、查询（`?` → `rgb:rrrr/gggg/bbbb`）、复位（OSC 104、110、111、112）。默认色由宿主给（`set_default_colors`），没给过时用内置的一套。
- 这是 nvim / vim / fzf 等判断深浅色主题的办法（查 OSC 11）；esctest2 里约 47 个用例。
- [ ] 测试（先写；`ChangeColorTests`、`ChangeDynamicColorTests`、`ChangeSpecialColorTests`、`Reset*`）；实现；esctest 基线更新。
- [ ] 提交 `feat(term-core): 颜色的设置、查询与复位（OSC 4 / 10–12 / 104 / 110–112）`。

### Task 3: 超链接、剪贴板写入、命令标记

**Files:** Create `crates/term-core/src/links.rs`；Modify `osc.rs`、`grid.rs`（单元格带链接编号）、`engine.rs`（`TermEvent::Clipboard`、`TermEvent::Mark`；`RenderCell::link()`；`TermEngine::link(id)`）；Test `tests/osc.rs`、`tests/links.rs`。

- OSC 8：`OSC 8 ; params ; URI ST` 打开、`OSC 8 ; ; ST` 关闭；`id=` 参数相同的算同一个链接；每屏一张去重表，引用计数，上限 4096 条（满了之后新链接不记，文字照常写）。
- OSC 52：`OSC 52 ; Pc ; base64 ST` → `TermEvent::Clipboard { selection, data }`（解码后的字节，上限 100 KiB）；`?` 读请求丢弃。
- OSC 133 A / B / C / D（提示符开始、命令开始、输出开始、命令结束带退出码）→ `TermEvent::Mark`，并记在行上（行元数据，滚动时跟着走）。现有的「133;A 丢弃临时状态」行为保留。
- [ ] 测试（先写）；实现；模糊测试 2 分钟（引用计数的不变量加进 `terminal` 目标与 `robustness.rs`：表里每一条的计数等于屏幕上引用它的格子数）。
- [ ] 提交 `feat(term-core): 超链接、剪贴板写入、命令标记`。

### Task 4: 同步输出的超时

**Files:** Modify `crates/term-core/src/{engine.rs,terminal.rs,screen.rs}`；`crates/berthd/src/daemon.rs`、`crates/berth-session`（调用点传时间）；Test `crates/term-core/tests/sync.rs`，以及 berthd 现有的同步输出测试。

- `take_delta(now_ms: u64) -> Option<ScreenDelta>`：2026 开着时返回 `None`，记下开始的时刻；超过 150 ms 强制结束（模式复位、`sync_ends` 加一）并给出累积的变化。
- [ ] 测试（先写：开着不出、关了出、超时出、超时之后程序再发 `?2026l` 不出错、时间倒退不出错）；实现；daemon 的节流定时器在同步期间继续跑。
- [ ] 提交 `feat(term-core): 同步输出的超时`。

### Task 5: 滚动历史与导出

**Files:** Create `crates/term-core/src/history.rs`；Modify `grid.rs`、`screen.rs`（滚出主屏顶部的行进历史；`ED 3`；resize 的进出）、`engine.rs`（`scrollback_stats()`、`history_row(i)`）、`terminal.rs`（构造参数：上限）；`crates/berthd`（`capture` 读历史 + 屏幕）；Test `tests/history.rs`、berth-cli 的 `pane capture` 端到端测试。

- [ ] 测试（先写：滚出去的行进历史、区域内滚动不进、备用屏不进、上限按字节数丢最旧的、`ED 3`、resize 变矮进历史 / 变高取回、宽字符与属性原样保留）；实现；`robustness.rs` 加上「历史的字节数不超过上限」。
- [ ] 提交 `feat(term-core): 滚动历史与导出`。

### Task 6: 协议增量

**Files:** Modify `crates/term-proto/src/{msg.rs,samples.rs}`、schema 基准；`crates/berthd`（编码侧）、`crates/berth-ui-model`（解码侧的 mirror）；Test `term-proto` 的 schema / 黄金样本 / 往返测试。

- 样式键加：淡色、斜体、闪烁、隐藏、删除线、上划线、下划线样式、下划线颜色、链接编号。快照与 delta 带光标形状与闪烁、整屏反显。
- `KeyInput` 加：小键盘等新的 `NamedKey`、super / hyper / meta / caps_lock / num_lock、事件类型、文本、shifted、base。新的 `MouseInput`（类型、按钮、格子坐标、修饰键）与 `FocusInput`。`CellSize`（宿主 → daemon：单元格的像素大小）。
- `RenderCell` 加一个带完整样式的构造函数（`RenderCell::styled`），`new` 保留。
- [ ] 测试（先写：旧样本仍能解、新字段往返、缺省值与以前一致）；实现；更新 schema 基准。
- [ ] 提交 `feat(proto): 单元格属性、按键与鼠标输入、光标样式`。

### Task 7: daemon 与窗口的接线

**Files:** Modify `crates/berthd/src/daemon.rs`（`to_term_key` 的新字段、鼠标与焦点输入 → `encode_mouse` / `encode_focus` → PTY、`set_cell_pixels`）、`crates/berth-app/src/{input.rs,app.rs}`（窗口的鼠标、焦点、键盘事件的新信息；像素 → 格子）、`crates/berth-render`（新属性与光标形状的绘制）、nsh 的事件接口（如需要）；Test 各 crate 的单元测试、`berth-app --smoke`、端到端测试。

- [ ] 先查三个平台的窗口层各能给出哪些键盘信息（松开、重复、shifted、base），写进台账，再定发什么。
- [ ] 鼠标：按下 / 松开 / 移动 / 滚轮 → `MouseInput`；按住 Shift 的不发。焦点：窗口得到 / 失去焦点、pane 之间切换焦点都算。
- [ ] 渲染：斜体（字体的斜体变体或倾斜变换）、淡色、删除线、上划线、五种下划线、下划线颜色、隐藏、整屏反显、光标的三种形状。闪烁先不动（画成常亮）。渲染金样更新。
- [ ] 提交 `feat: 鼠标、焦点、键盘新字段与新属性的接线`。

### Task 8: 收尾

- [ ] 重录语料（OSC 的应答变了：nvim 会查 OSC 11）；对照工具没有未下结论的差异。
- [ ] esctest2 的数字与三堆更新；两个模糊目标各 10 分钟；fmt、clippy（含 Windows 交叉）、`cargo test --workspace`、`berth-app --smoke`。
- [ ] 文档：docs/01（OSC、历史）、docs/02（同步输出、OSC 52 / 8 按实现核对）、docs/08（协议增量）、docs/11；验收清单加「nvim 里鼠标点选与滚轮」「Shift+Enter」「`berth pane capture --lines 500`」。
- [ ] 提交 `docs: S4a 计划 4 收尾`，推送，CI 三平台 + conformance。
