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

## 2. 调研方法（P0，3–5 天，可与渲染 spike 并行）

1. 写一个最小录制器：PTY 透传 + 落盘（复用 `berth-pty` 原型），格式同 [11](11-testing-perf.md) 的 `.berthrec`。
2. 分别录 Claude Code、Codex 的真实会话（各覆盖：发提示、工具调用、请求权限、提交计划、提问、完成、出错、被用户中断），统计它们实际发出的序列：OSC 7501、OSC 9/777/99 通知、OSC 133、OSC 0/2 标题、DEC 2026。
   - **外层终端会影响结果**：录制器把 agent 的终端查询（OSC 7501 探测、DA1、XTVERSION、DECRQM 等）原样交给外层终端，agent 发什么可能取决于应答和 `TERM_PROGRAM` 一类的环境变量。每个 agent 至少在两种外层终端下各录一遍：一种支持 OSC 7501 / 7577（如 Rex），一种不支持（如 Terminal.app）。录制头记下外层终端标识，统计时同时列出 agent 发出的查询与收到的应答；矩阵里的每条结论注明观察时的外层终端。Berth 自己将来应答哪些查询，也以这份记录为依据。
3. 核对各 agent 的 hook 机制：事件名、触发时机、是否**同步阻塞**（决定 baseline 能否在 hook 内捕获，[04](04-git-engine.md) 第 3.3 节；决定 Feed 能否回应，[16](16-attention.md) 第 3 节）、能否在 hook 输出里返回权限决定、配置位置与注入方式、能否上报 session id。
4. 核对各 agent 的原生 resume 命令（[ADR-0014](decisions/ADR-0014-native-resume-signed-approval.md)）。
5. 把结果填进第 3 节的矩阵，并据此为每个 agent 定下状态来源、回合边界来源、Feed 支持与恢复方式。

线索（来自竞品调研，已在竞品源码或文档中确认，但**仍需在我们的环境复核**）：Claude Code 有 SessionStart、UserPromptSubmit、Pre/PostToolUse、PermissionRequest、Stop、SubagentStart/Stop、SessionEnd 等 hook，可通过 `--settings` 参数注入（cmux 的做法）；cmux 的 Feed 能对 Claude Code 的权限请求、ExitPlanMode、AskUserQuestion 做出回应，但 Codex 的 `request_user_input` 与计划问题进不了 Feed、其 hook 只是非阻塞遥测；Codex 有 `notify` 配置与 `hooks.json`；Claude、Codex 的原生恢复命令分别是 `claude --resume <id>` 与 `codex resume <id>`。

## 3. agent × 信号矩阵（hook 部分已填，终端序列待录制）

| agent | 版本 | OSC 7501 | 通知 OSC | 回合开始 hook（是否阻塞） | 回合结束 hook | 权限 / 计划 / 提问 hook 能否返回决定（Feed） | session id 上报 | 原生 resume 命令 | hook 注入方式 | 结论：状态来源 / 回合边界 / Feed / 恢复 |
|---|---|---|---|---|---|---|---|---|---|---|
| Claude Code | 2.1.337 | 待录制（官方文档：v2.1.295 起支持 OSC 7501，无需配置） | 待录制（文档：按终端自动选择，`preferredNotifChannel` 可改；具体 OSC 未写） | 是：`UserPromptSubmit`，同步，实测阻塞（hook 睡 2 秒，模型调用等它结束；默认超时 30 秒） | 是：`Stop`，实测被等待（进程在 hook 结束后才退出）；API 出错的回合是 `StopFailure` | 是（文档）：`PermissionRequest` 返回 `decision.behavior` allow / deny；`PreToolUse` 对 `ExitPlanMode`、`AskUserQuestion` 返回 `allow` + `updatedInput`（计划批准、问题答案）。未实测 | 是：hook 输入有 `session_id`、`transcript_path`、`cwd`、`prompt_id`（实测） | `claude --resume <id>`、`--continue`；`--session-id <uuid>` 可指定新会话 id | `--settings <文件或 JSON>`，实测生效，不改用户配置；与用户自己的 hook 合并、并存 | 状态来源：hook（回合边界）+ OSC 7501（待录制确认）；回合边界：`UserPromptSubmit` / `Stop`；Feed：可（权限、计划、提问三类）；恢复：`claude --resume <session_id>` |
| Codex | codex-cli 0.172.0 | 待录制 | 待录制（文档：`tui.notification_method` 默认 `auto`，优先 OSC 9、退回 BEL；`tui.notifications` 可按事件过滤） | 部分：有 `UserPromptSubmit` hook（文档），但无法临时注入（见注入方式）；阻塞语义文档未写，`async: true` 的 hook 不能阻塞 | 是：`notify` 的 `agent-turn-complete`（实测，`codex exec`）；另有 `Stop` hook（文档） | 部分（文档）：`PreToolUse` 返回 `permissionDecision` allow / deny、`PermissionRequest` 返回 `decision.behavior`；计划批准与回答提问没有文档。未实测 | 是：`notify` 有 `thread-id`、`turn-id`（实测）；hook 输入有 `session_id`（文档） | `codex resume <id>`、`--last`；`codex exec resume` | `notify`：`-c notify=[...]` 实测生效。hook：`-c hooks.*` 实测**不生效**（非托管 hook 需先经信任审核）；只能写 `$CODEX_HOME/hooks.json` 或项目 `.codex/hooks.json` | 状态来源：`notify`（回合结束）+ OSC（待录制）；回合边界：回合开始没有可临时注入的信号，待录制看终端序列；Feed：权限可能可以（需装 hook），计划与提问不行；恢复：`codex resume <thread-id>` |

依据（2026-12-07，macOS）：hook 与 resume 来自官方文档（Claude Code：code.claude.com/docs/en/hooks、cli-reference、terminal-config；Codex：learn.chatgpt.com/docs/hooks、config-advanced、config-reference、developer-commands），其中注明「实测」的项用最小 hook 脚本复核过（Claude Code `-p --settings`；Codex `exec -c`）。「待录制」的列等计划 1 Task 10 的 `berth-rec` 录制（两种外层终端各一遍）。

其他 agent 按用户需求追加。

## 4. agent 适配器与 hook 安装

每个 agent 对应 daemon 里的一个**适配器**，负责：hook 安装与卸载、事件映射（到状态、回合边界、Feed 请求）、Feed 决定的输出格式、session id 提取与原生 resume argv 生成、屏幕规则文件、版本跟踪。

安装原则：

- **不侵入用户配置。** 不经用户明确同意，不修改用户的全局配置文件（例如 `~/.claude/settings.json`）。Orca 把 hook 合并进用户配置，cmux 则通过包装命令和 `--settings` 参数注入（均已确认）——Berth 取后者。
- 注入方式按优先级：启动参数或环境变量 → worktree 内被 git 忽略的本地配置文件 → 需要用户确认的全局修改。
- hook 统一调用 `berth hook <事件> [--wait] [--json]`（[10](10-agent-cli.md)），从 stdin 读 agent 提供的事件数据；`berth` 不在 pane 里或 daemon 不可达时静默成功，不能让 agent 因为 Berth 而失败。
- 安装时同时放一份 **agent skill**（`SKILL.md`）：教 agent 使用 `berth` CLI（开 pane、等待别的 agent、读输出、上报元数据），并由会话开始的 hook 告诉 agent 它在哪个 worktree、哪个 pane（参考 `rex skill setup`、cmux-skills、Orca Skills）。`berth skill install [--agent A]` 可单独安装。
- 不默认给 agent 加权限绕过参数（Orca 默认加 `--dangerously-skip-permissions` 等，Berth 不采纳）；审批成本由 Feed 降低（[16](16-attention.md)）。

## 5. 屏幕规则（兜底层）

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
