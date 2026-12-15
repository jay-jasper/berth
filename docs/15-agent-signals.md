# 15 agent 信号：来源、可信度、适配器与调研计划

状态：设计 + 待调研。本页回答「Berth 怎么知道一个 agent 在干什么、一轮从哪开始到哪结束、怎么恢复它」。分级规则见 [ADR-0011](decisions/ADR-0011-agent-signal-trust.md)；下面的矩阵在 P0 的信号调研中填写（[12](12-roadmap.md)），**调研完成前，表中的内容都不能当作事实**。竞品的做法见 [research/2026-12-06](research/2026-12-06-competitive-research.md)：cmux、Orca 都是 hook 优先，Orca 以 OSC 7501 补位，herdr TUI 以屏幕规则兜底，herdr 2 只认 OSC 7501（均已确认）。

## 1. 信号来源与用途

| 来源 | 可信度 | 用于状态环 | 用于回合边界（触发 baseline 捕获） |
|---|---|---|---|
| hook，经 `berth hook <事件>` 上报 | 高：daemon 用对端 pid 校验调用方属于该 pane 的进程树（[03](03-daemon.md) 第 6 节），控制终端 TTY 映射作为第二依据 | 是 | 是（默认唯一来源） |
| OSC 7501（[02](02-protocols.md) 第 2 节） | 低：任何输出都能伪造（`cat` 文件、SSH 远端输出） | 是（参考信号） | 默认否；用户可按 app 显式开启 |
| 用户在 agent pane 里按回车的时刻 | 低 | 否 | 没有 hook 时的兜底，UI 标注「精度低」 |
| 屏幕规则（第 5 节） | 推测 | 是，标注「推测」 | 否 |

- 由 OSC 7501 引起的桌面通知标明来源 app 和「来自终端输出」，并限速（通知管线见 [16](16-attention.md)）。
- 多个来源冲突时，按可信度高者为准；状态环 UI 显示当前状态取自哪个来源。hook 在某个状态上静默过久（默认 2 分钟，参考 Orca）时，允许低一级的来源接管。
- OSC 7501 没有 prompt 与 session id 字段，替代不了 hook（Orca 文档的结论，已确认）。
- **S2a 的实现**（`berthd/src/agent.rs`）：hook 状态 120 秒内优先，期间 OSC 7501 只更新消息与进度；hook 说在跑而 OSC 7501 离开在跑后 3 秒内没有新 hook，按 OSC 7501（Esc 中断）；超过 120 秒没有 hook，OSC 7501 接管。pane 上从没收到过 hook 与 OSC 7501 时，OSC 9 当作一轮完成（没装 hook 的 Codex）。hook 按连接对端 pid 沿父进程链归属 pane。字段名对照 Warp 的 claude-code-warp 插件：`notification_type`（`idle_prompt` 忽略，`agent_needs_input` 置等待回答）、`Stop` 的 `background_tasks` / `session_crons` 非空不算一轮完成、`StopFailure` 的 `error`。

- **能不能往 agent 里发文字**（批注回传、Compose 框；S5d 计划 2 终审后收紧）：发错了等于替用户点「同意」，或者在 shell 里执行，所以宁可不发。
  - 等用户回答时不发。并行的工具里，别的工具的 `PostToolUse` 不算答过：要么是同一次调用做完了，要么程序之后自己报了在跑（答了「不」的调用没有
    `PostToolUse`）。还有没答的 Feed 请求也不发。
  - OSC 7501 说在等的（子任务的也算），不管仲裁听的是谁，都不发。
  - 程序自己撤回 OSC 7501 的记录（`clear`）当作会话结束，再报才算又有了；歇着的报 `idle`，不受影响。提示符（OSC 133 A）出来时丢掉的不算撤回：
    Claude Code 自己也发那个标记。
  - 前台是 `ssh`、`docker`、`tmux` 这类把终端接到别处的程序时，报完状态之后又出现提示符就不发。两头都有认不准的时候：对面既不撤回状态、shell 也不发
    OSC 133 的，或者外面还包着别的命令（`gcloud compute ssh`），认不出已经退出；而 ssh 那边的 Claude Code 歇下来之后自己发了标记的话，会一直不让发
    （**未核实**它的先后，要录一段真的会话）。

- **状态显示得不对时**：`berth agent explain PANE` 写出各来源最后说了什么、按哪条规则定的、何时会再看、能不能往里发文字。只有事件名、状态词、程序名与
  时间，不含提示词与命令。

## 2. 调研方法（P0，3–5 天，可与渲染 spike 并行）

1. 写一个最小录制器：PTY 透传 + 落盘（复用 `berth-pty` 原型），格式同 [11](11-testing-perf.md) 的 `.berthrec`。
2. 分别录 Claude Code、Codex 的真实会话（各覆盖：发提示、工具调用、请求权限、提交计划、提问、完成、出错、被用户中断），统计它们实际发出的序列：OSC 7501、OSC 9/777/99 通知、OSC 133、OSC 0/2 标题、DEC 2026。
   - **外层终端会影响结果**：录制器把 agent 的终端查询（OSC 7501 探测、DA1、XTVERSION、DECRQM 等）原样交给外层终端，agent 发什么可能取决于应答和 `TERM_PROGRAM` 一类的环境变量。每个 agent 至少在两种外层终端下各录一遍：一种支持 OSC 7501 / 7577（如 Rex），一种不支持（如 Terminal.app）。录制头记下外层终端标识，统计时同时列出 agent 发出的查询与收到的应答；矩阵里的每条结论注明观察时的外层终端。Berth 自己将来应答哪些查询，也以这份记录为依据。
3. 核对各 agent 的 hook 机制：事件名、触发时机、是否**同步阻塞**（决定 baseline 能否在 hook 内捕获，[04](04-git-engine.md) 第 3.3 节；决定 Feed 能否回应，[16](16-attention.md) 第 3 节）、能否在 hook 输出里返回权限决定、配置位置与注入方式、能否上报 session id。
4. 核对各 agent 的原生 resume 命令（[ADR-0014](decisions/ADR-0014-native-resume-signed-approval.md)）。
5. 把结果填进第 3 节的矩阵，并据此为每个 agent 定下状态来源、回合边界来源、Feed 支持与恢复方式。

线索（来自竞品调研，已在竞品源码或文档中确认，但**仍需在我们的环境复核**）：Claude Code 有 SessionStart、UserPromptSubmit、Pre/PostToolUse、PermissionRequest、Stop、SubagentStart/Stop、SessionEnd 等 hook，可通过 `--settings` 参数注入（cmux 的做法）；cmux 的 Feed 能对 Claude Code 的权限请求、ExitPlanMode、AskUserQuestion 做出回应，但 Codex 的 `request_user_input` 与计划问题进不了 Feed、其 hook 只是非阻塞遥测；Codex 有 `notify` 配置与 `hooks.json`；Claude、Codex 的原生恢复命令分别是 `claude --resume <id>` 与 `codex resume <id>`。

## 3. agent × 信号矩阵

依据（2026-12-07）：Codex 源码（openai/codex，codex-rs/tui、hooks、terminal-detection）；Claude Code 2.1.337 本机二进制中嵌入的代码（只读字符串，未执行）；cmux 源码（manaflow-ai/cmux，它已对接这两个 agent）；两家的官方文档；本机最小 hook 实测。按用户决定以源码分析代替 `berth-rec` 录制：源码能直接看到「在什么终端下发什么」的判断逻辑，比两种外层终端各录一遍覆盖更全；代价是没有实际字节流佐证，S2 实现时用 `berth-rec` 抽查。

| agent | 版本 | OSC 7501 | 通知 OSC | 回合开始 hook（是否阻塞） | 回合结束 hook | 权限 / 计划 / 提问 hook 能否返回决定（Feed） | session id 上报 | 原生 resume 命令 | hook 注入方式 | 结论：状态来源 / 回合边界 / Feed / 恢复 |
|---|---|---|---|---|---|---|---|---|---|---|
| Claude Code | 2.1.337 | 是：`state=idle/working/blocked/done/error`，`app=claude-code`，`blocked` 带 `kind=permission/question/auth`，可带 `progress`、base64 的 `title` / `msg`、子项 `id`。**只在终端应答探测 `ESC]7501;?` 后才发** | 按终端选：iTerm2 → OSC 9，kitty → OSC 99，Ghostty → OSC 777，其他 BEL（`preferredNotifChannel=auto`）；另有 OSC 9;4 进度（只对新版 Ghostty / iTerm2 / ConEmu）、OSC 133 A / C / D、OSC 0 标题 | 是：`UserPromptSubmit`，同步，实测阻塞（默认超时 30 秒） | 是：`Stop`（实测被等待）；API 出错为 `StopFailure`。按 Esc 中断**不触发** `Stop`，靠 OSC 7501 的状态变化兜底（cmux 等 3 秒） | 是：`PermissionRequest` 返回 `decision.behavior` allow / deny（可带 `updatedPermissions`）；`ExitPlanMode`、`AskUserQuestion` 经 `PermissionRequest` / `PreToolUse` 返回 allow + `updatedInput`（问题答案放 `answers`）。cmux 已这样实现 | 是：hook 输入有 `session_id`、`transcript_path`（实测）；也可用 `--session-id <uuid>` 预先指定 | `claude --resume <id>`、`--continue` | `--settings <文件或 JSON>`，实测生效，与用户自己的 hook 合并；用户已传 `--settings` 时需合并成一个文件（cmux 的做法） | 状态：OSC 7501（主）+ hook；回合边界：`UserPromptSubmit` / `Stop` / `StopFailure`，Esc 中断靠 OSC 7501；Feed：权限、计划、提问三类都能答；恢复：`claude --resume <session_id>` |
| Codex | codex-cli 0.172.0 | 是：格式同上，`app=codex`；**不需要探测，输出是 TTY 就发**（旧版 VTE 除外）。iTerm2 另发 OSC 21337 | `auto`：Ghostty、iTerm2、kitty、Warp、WezTerm → OSC 9，其他 BEL；默认只在终端失焦时发（靠 `?1004` 焦点报告）。OSC 777 需显式配置。不发 OSC 9;4、OSC 133 | 是：`UserPromptSubmit`，默认同步等待（`async: true` 的不等） | 是：`Stop`；`notify` 的 `agent-turn-complete`（实测，fire-and-forget）。Esc 中断有 `Interrupt` hook | 部分：权限可返回决定（`PermissionRequest` 的 `decision.behavior`、`PreToolUse` 的 `permissionDecision`），但 cmux 刻意不拦截，以免绕过 Codex 自己的自动审查；`request_user_input` 与计划问题没有 hook 能答 | 是：hook 输入有 `session_id`、`turn_id`；`notify` 有 `thread-id`、`turn-id`（实测） | `codex resume <id>`（cmux 另加 `-c check_for_update_on_startup=false`，避免恢复时卡在更新提示） | `-c hooks.<事件>=[...]` 加 `--enable hooks --dangerously-bypass-hook-trust`，不改 `~/.codex`（cmux 的做法；本机只加 `-c` 时未生效，原因即缺这两个参数）；`notify` 用 `-c notify=[...]` 实测生效 | 状态：OSC 7501（主）+ hook；回合边界：`UserPromptSubmit` / `Stop`；Feed：只做通知、不代答，提问类只能通知；恢复：`codex resume <session_id>`（显式 resume 不触发 `SessionStart`，需自己补记） |

### 3.1 启动时的终端查询（Berth 的终端要应答）

| 查询 | Claude Code | Codex | 没有应答时 |
|---|---|---|---|
| OSC 7501 探测 `ESC]7501;?` | 是 | 否 | Claude Code 不发状态，**Berth 必须应答** |
| DA1 `CSI c` | 作探测结束的哨兵（推断） | 是 | Codex：250 ms 后回退 |
| 光标位置 `CSI 6n` / `CSI ?6n` | 是 | 是 | Codex：按 (0,0) |
| Kitty 键盘 `CSI ?u` | 是 | 是 | 当作不支持 |
| XTVERSION `CSI >0q` | 是（据此识别 Ghostty、iTerm2、xterm.js、tmux） | 否 | 按环境变量判断终端 |
| DECRQM | `?2026`、`?1016` | `?1007`、`8`（直连时） | 当作不支持 |
| OSC 10 / 11 颜色 | 11（2 秒超时） | 10、11 | 用默认配色 |
| 其他 | `CSI 16t` 格子尺寸、kitty 图形查询 | DA2（仅 SSH）；退出时再发一次 DA1 排空 | — |

Codex 把整批查询一次发出、共等 250 ms，所以应答要快；超时只会让它用保守设置，不会卡住。

### 3.2 对 Berth 的结论

1. **OSC 7501 是两家共同的状态通道**：解析它就能得到 idle / working / blocked（permission、question、auth）/ done / error，不必为每个 agent 解析屏幕。Berth 的终端必须应答 `ESC]7501;?`，否则 Claude Code 不发。
2. **hook 负责边界与 Feed**：Claude Code 用 `--settings` 注入，Codex 用 `-c` 加两个启用参数注入，都不改用户配置。
3. **Feed 只对 Claude Code 做完整的代答**；Codex 的权限请求只提醒、交给它自己的界面。
4. **Esc 中断等 hook 盲区用 OSC 7501 兜底**（cmux 的经验：状态记录结束而 hook 3 秒内没来，就把 pane 置为空闲）。
5. 终端查询的应答顺序（S4）：OSC 7501 探测、DA1、`CSI 6n`、`CSI ?u`、OSC 10 / 11、DECRQM、XTVERSION。

## 4. agent 适配器与 hook 安装

> **S2a 的实际做法**（S2 规格做法 A'，2026-12-08）：daemon 在数据目录生成 `shims/claude`、`shims/codex`（一行脚本，调用 `berth shim <agent> -- "$@"`）、`hooks/claude-settings.json`、`shell/zsh/.zshenv`、`shell/bash/rc`；新建 pane 时 `PATH` 前置 shim 目录，zsh 用 `ZDOTDIR` 先加载用户的 `.zshenv` 再在每次提示符前把 shim 目录挪回最前面，交互式 bash 改成 `--rcfile`（加载用户的 rc 后同样处理），所以用户 rc 里的 `export PATH="$HOME/.local/bin:$PATH"` 不会绕过它。`berth shim` 找真命令（跳过 shim 目录）、给 Claude Code 加 `--settings`（用户自己的 `--settings` 合并进去，用户的 hook 在前）、给 Codex 只加 `-c notify=[…]`（不加 `--enable hooks --dangerously-bypass-hook-trust`）；`BERTH_NO_HOOKS` 关掉、`BERTH_AGENT_HOOKED` 防止嵌套会话重复注入、非会话子命令不注入。hook 都是 `berth hook <事件> --agent <agent>`，失败一律退出 0；S2b 起 `PermissionRequest` 与 `PreToolUse` 的加 `--wait`（Feed，hook 条目 `timeout: 150`）。不写用户的任何文件（`berth skill install` 由用户执行时除外）。

每个 agent 对应 daemon 里的一个**适配器**，负责：hook 安装与卸载、事件映射（到状态、回合边界、Feed 请求）、Feed 决定的输出格式、session id 提取与原生 resume argv 生成、屏幕规则文件、版本跟踪。

安装原则：

- **不侵入用户配置。** 不经用户明确同意，不修改用户的全局配置文件（例如 `~/.claude/settings.json`）。Orca 把 hook 合并进用户配置，cmux 则通过包装命令和 `--settings` 参数注入（均已确认）——Berth 取后者。
- 注入方式按优先级：启动参数或环境变量 → worktree 内被 git 忽略的本地配置文件 → 需要用户确认的全局修改。
- hook 统一调用 `berth hook <事件> [--wait] [--json]`（[10](10-agent-cli.md)），从 stdin 读 agent 提供的事件数据；`berth` 不在 pane 里或 daemon 不可达时静默成功，不能让 agent 因为 Berth 而失败。
- 安装时同时放一份 **agent skill**（`SKILL.md`）：教 agent 使用 `berth` CLI（开 pane、等待别的 agent、读输出、上报元数据），并由会话开始的 hook 告诉 agent 它在哪个 worktree、哪个 pane（参考 `rex skill setup`、cmux-skills、Orca Skills）。`berth skill install [--agent A]` 可单独安装。
- 不默认给 agent 加权限绕过参数（Orca 默认加 `--dangerously-skip-permissions` 等，Berth 不采纳）；审批成本由 Feed 降低（[16](16-attention.md)）。

## 5. 屏幕规则（兜底层）

> **推迟**（负责人，2026-12-15）：要支持的两个 agent 都能从 hook 与 OSC 7501 拿到状态，而每条规则要有的录制一段也没有。等要接一个两样都没有的 agent 时，先录再写。

参考 herdr TUI 的 agent manifest（已确认），设计为：

```toml
# rules/claude-code.toml（随版本发布；用户可在配置目录放同名文件覆盖）
agent = "claude-code"
match_process = ["claude"]                  # 进程识别：前台进程组 argv0，含 node/bun 包装的识别

[[rules]]
state = "working"
priority = 100
region = "osc_title"                        # 语义区域：osc_title / bottom_non_empty_lines(N) / prompt_box_body / whole_recent …
regex = '^[\u2800-\u28FF◐◓◑◒]'               # 示例；具体规则以 P0 录制为准

[[rules]]
state = "blocked"
kind = "permission"
priority = 200
region = "bottom_non_empty_lines(12)"
all = [{ contains = "Do you want to proceed?" }]
```

- 只读当前屏幕底部的活动区域，不读用户正在翻看的滚动位置。
- 防抖：working→idle 需要连续多次确认（参考 herdr：每 100 ms 复核、连续 3 次、最长 700 ms，均为待调值）。
- 判 `blocked` 从严：已知 agent 没有规则命中时回落 `idle`，不猜 `blocked`。
- `berth agent explain PANE` 输出命中的规则、证据片段和规则文件版本，便于排查。
- 规则文件属于测试语料的一部分：每条规则至少对应一段回放录制（[11](11-testing-perf.md)）。

## 6. 风险

主流 agent 不发 OSC 7501、hook 机制随版本变化：见 [13](13-risks.md) R16；Feed 依赖的阻塞 hook 不可得：R19。
