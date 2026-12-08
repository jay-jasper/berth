# S2：agent 集成与注意力 设计

- 状态：草稿（2026-12-08）
- 依据：[总体规格](2026-12-06-berth-plan-and-p0a-spike-design.md) 第 1 部分 S2 一行；[ADR-0011](../../decisions/ADR-0011-agent-signal-trust.md)、[ADR-0013](../../decisions/ADR-0013-attention-inbox-feed.md)；[docs/15](../../15-agent-signals.md)（含已填好的 agent × 信号矩阵）、[docs/16](../../16-attention.md)、[docs/02](../../02-protocols.md) 第 2 节（OSC 7501）、[docs/10](../../10-agent-cli.md) 第 2.2 节（`berth hook`）
- 范围：S2 分两段交付：**S2a 状态信号与状态环**，**S2b 收件箱、Feed、系统通知**。S3（Git 与审查）另写规格

## 1. 意图

多个 agent 并行时，最先卡住人的是「哪个在等我」。S2 让 Berth 知道每个 pane 里的 agent 在干什么（空闲、在跑、等批准、等回答、一轮完成、出错），把需要人的那个推到用户面前（状态环、未读、收件箱、系统通知），并让用户不切 pane 就能回应 Claude Code 的权限、计划、提问（Feed）。负责人选定先做 S2（2026-12-08）。

## 2. 目标、非目标、反目标

**S2a 目标（做完那天用户能做的事）**

1. Berth 开的 pane 里，不管用户怎么启动 `claude` / `codex`（直接敲、脚本里调用），hook 都自动生效，用户的配置文件一个字不动（负责人选定做法 A：PATH 前置包装脚本，2026-12-08）。
2. 侧栏每个 pane 有状态环：空闲 / 在跑不提醒；等批准、等回答醒目色；一轮完成完成色；出错错误色；行尾显示最新一条消息（OSC 7501 的 `msg` 或 hook 给的摘要）；悬停或状态行可以看到当前状态来自哪个来源。
3. 未读改为「一轮结束（或进入 blocked / error）而用户还没看」：用户在该 pane 有输入、或在侧栏选中它并停留，算看过。S1b 按输出计数的临时未读点被替换（输出计数仍保留给普通 shell pane：没有 agent 状态的 pane 继续用它）。
4. `berth hook <事件>`、`berth skill install`、`berth inbox read|unread PANE` 可用；`berth ls --json` 带每个 pane 的状态。

**S2b 目标**

5. 收件箱：最近 500 条注意力事件（等批准、等回答、完成、出错、普通通知），侧栏一个入口打开列表，点一条跳到对应 pane 并标为已读；`berth inbox [--unread] [--follow]`。
6. Feed：Claude Code 请求权限、提交计划、提问时，侧栏该 pane 下方出现卡片（允许 / 总是允许 / 拒绝；计划批准 / 驳回；问题选项），不切 pane 就能回答；120 秒没回答交还给 agent 自己的界面。Codex 的权限与提问只提醒（进收件箱、系统通知），不代答。`berth feed ls|answer`。
7. 系统通知：等批准、等回答、出错 → 系统通知（应用不在前台或该 pane 不可见时）；一轮完成 → 应用在后台时通知。同一事件去重、按 pane 限速；来自终端输出（OSC 7501 / OSC 9 等）的通知注明「来自终端输出」。

**非目标**

- 屏幕规则兜底层与 `berth agent explain`（P2）；自动命名（P4）；会话恢复、OSC 7577、签名批准（P3）；回合 diff 与 baseline 捕获（S3：S2 只把回合边界事件准备好，S3 挂上去）。
- 用户命令钩子（通知管线的外部命令，P3）；声音与 Dock 角标（P3，S2b 只做系统通知）。
- Windows / Linux 的真机验证（沿用：只要求构建与 CI 通过）；Windows 的系统通知可以先不做（记录）。

**反目标（做到了也算失败）**

- 因为 Berth（daemon 不在、hook 超时、包装脚本出错）让 agent 失败或卡住。
- 改动用户的 `~/.claude`、`~/.codex` 或仓库里的文件。
- 终端输出能伪造出看起来来自 Berth 的权限请求或「请输入密码」类诱导通知。
- 给 agent 默认加权限绕过参数。

## 3. 约束

- 信号分级按 ADR-0011：hook > OSC 7501 > 推测；hook 在某个状态上静默超过 2 分钟，低一级来源可以接管；回合边界默认只认 hook。
- 协议只加不改（S1 的 schema 基线与黄金字节把关）。
- `berth hook` 在任何失败情况下退出码 0、stdout 为空（`--wait` 超时输出该 agent 的「无决定」格式），总耗时上限：非 `--wait` 2 秒。
- 每个 pane 的进程树归属用对端 pid 校验（docs/10 第 2.2 节）：hook 调用方必须是该 pane 根进程的后代；不信任环境变量。
- OSC 7501 解析严格按 docs/02 第 2.1–2.2 节（0.4 版）：格式错的 pair 跳过、超限整条丢弃、`msg` / `title` base64 解码后不得含控制字符、每终端最多 256 条记录。

## 4. 方案

### 4.1 考虑过的做法（hook 怎么进到 agent 里）

| 做法 | 内容 | 取舍 |
|---|---|---|
| **A. PATH 前置包装脚本（选定）** | 每个 pane 的 `PATH` 最前面是 Berth 的 shim 目录，里面的 `claude`、`codex` 脚本补上 hook 参数后 `exec` 真正的命令（cmux 的做法） | 用户怎么启动都有 hook，不碰任何配置文件；shell 里的 alias、改写 PATH 的配置会绕过它，绕过时只是没有 hook，状态环靠 OSC 7501 照常工作 |
| B. 只在 `berth pane new -- claude` 时注入 | 新建时改写 argv | 最简单；在 zsh 里敲 `claude` 就没有 hook |
| C. 写项目里被 git 忽略的本地配置 | 例如 `.claude/settings.local.json` | 不依赖 PATH；改动用户的仓库目录，只对 Claude Code 有效 |

负责人选 A（2026-12-08）。

### 4.2 组成

```
pane 里：zsh → claude（shim）→ 真 claude ──hook──▶ berth hook <事件>（stdin：事件 JSON）──▶ berthd
                                    └──OSC 7501 / OSC 9…──▶ 持有进程 ──▶ berthd 的 term-core
berthd：每个 pane 的 AgentState（记录表、状态来源仲裁、turn / seen_turn）→ StatePatch → 窗口 / CLI
        S2b：收件箱环形表、Feed 请求表、通知管线 → StatePatch、系统通知请求 → 窗口
```

## 5. 设计

### 5.1 OSC 7501（S2a）

- `term-core` 解析 OSC 7501（docs/02 第 2.1–2.2 节的语法、限制、生命周期），维护每个终端的记录表（256 条上限，淘汰最久未更新），并在根记录或任一记录变化时给出事件；`working` / `blocked` 记录在 OSC 133 A（新提示符）与进程退出时丢弃。
- 应答特性探测 `OSC 7501 ; ? ST` → `OSC 7501 ; ? : states=idle,working,done,blocked,error,clear : kinds=permission,question,auth ST`。daemon 本来就应答查询（S1 的 ReplyGate）；attach 期间由用户的终端应答（S1 规则不变：用户的终端不支持时 Claude Code 在 attach 下不发状态，已知限制）。
- pane 的「OSC 7501 状态」取根记录；没有根记录时取最近更新的记录。
- S4 的完整查询应答（DA1、XTVERSION 等）不在 S2；S2 只加 OSC 7501 探测。

### 5.2 包装脚本与 hook 注入（S2a）

- daemon 在 `data_dir/shims/` 生成 `claude`、`codex`（Windows：`claude.cmd`、`codex.cmd`），新建 pane 时把它放在 `PATH` 最前面（`PaneSpawn` 的环境里改写 `PATH`），并设 `BERTH_SHIM_DIR`。
- 脚本：从 `PATH` 去掉 shim 目录后找到真正的命令（找不到就报「找不到 claude」并以 127 退出）；`exec` 它并补参数：
  - Claude Code：`--settings <data_dir/hooks/claude-settings.json>`，事件 `SessionStart`、`UserPromptSubmit`、`Stop`、`StopFailure`、`PermissionRequest`、`PreToolUse`（只用于 ExitPlanMode / AskUserQuestion）、`Notification`，每个都是 `berth hook <事件> --agent claude`（Feed 相关的加 `--wait`）。用户自己传了 `--settings` 时，脚本把两份合并成一个临时文件再传（cmux 的做法）。
  - Codex：`-c hooks.UserPromptSubmit=[...] -c hooks.Stop=[...] -c hooks.PermissionRequest=[...] -c notify=[...] --enable hooks --dangerously-bypass-hook-trust`（docs/15 矩阵已实测这一组参数生效）。
  - 已经带了 Berth 的参数（嵌套调用）不重复加。
- 环境变量 `BERTH_NO_HOOKS=1` 时脚本直接 `exec` 真命令（用户的逃生口）。
- `berth` 本身的路径写死在生成的脚本与 settings 里（daemon 知道 CLI 的位置：与 berthd 同目录，或 `BERTH_CLI_EXE`）。

### 5.3 `berth hook`（S2a，S2b 加 `--wait`）

- `berth hook <事件> --agent <claude|codex> [--wait]`：读 stdin 的事件 JSON，连 daemon（不自动拉起），发 `Command::Hook { agent, event, payload }`；daemon 取连接的对端 pid，沿父进程链找到所属 pane（找不到就当作无关调用，回 Ack 不处理）。
- 事件 → 状态（daemon 的 claude / codex 适配器）：`UserPromptSubmit` → working（回合开始，`turn` 准备加一）；`Stop` → done（回合结束）；`StopFailure` → error；`PermissionRequest` → blocked(permission)；`ExitPlanMode` / `AskUserQuestion`（经 `PreToolUse`）→ blocked(question)；`Notification` → 收件箱普通通知；`SessionStart` → 记下 session id，stdout 输出一小段上下文（所在 pane、可用的 `berth` 命令）。
- 失败一律静默：连不上 daemon、超时（2 秒）、pane 找不到 → 退出码 0、无输出。
- Claude Code 按 Esc 中断不触发 `Stop`：OSC 7501 的记录离开 working 后 3 秒内没有 hook，就按 OSC 7501 的状态更新（docs/15 第 3.2 节第 4 条）。

### 5.4 状态仲裁与未读（S2a）

```rust
pub struct PaneStatus {               // 进 PaneState（易失层），经 StatePatch 同步
    pub state: ProgramState,          // Idle / Working / Done / Blocked / Error / None（没有 agent）
    pub kind: Option<BlockedKind>,    // Permission / Question / Auth
    pub msg: String,
    pub app: String,                  // "claude-code"、"codex"…
    pub source: StatusSource,         // Hook / Osc7501
    pub turn: u64,                    // 每离开一次 Working 加一（进入 Done / Blocked / Error）
    pub seen_turn: u64,
    pub updated_unix_ms: u64,
}
```

- 仲裁：最近一次 hook 状态在 2 分钟内有效，期间 OSC 7501 只更新 `msg` / `progress`，不改 `state`（Esc 中断的 3 秒规则除外）；超过 2 分钟没有 hook，OSC 7501 接管。只有 OSC 7501 的 agent（没装 hook）完全按 OSC 7501。
- 未读：`turn > seen_turn`。`seen_turn` 由客户端发 `Command::MarkSeen { pane }` 推进：窗口在该 pane 被选中且窗口有焦点、或用户在该 pane 有输入时发；`berth inbox read|unread PANE` 显式标记（unread 回退一格）。
- 侧栏：有 `PaneStatus.state != None` 的 pane 用状态环与 turn 未读；其余 pane 保持 S1b 的输出计数未读点。

### 5.5 收件箱（S2b）

- daemon 维护环形表（500 条，易失，不落盘）：`AttentionItem { id, pane, kind: FeedRequest|Blocked|TurnDone|Error|Notification, title, body, origin: Hook|TerminalOutput|Cli, created_unix_ms, read }`；新条目与已读变化经 `StatePatch` 同步（新的 `StateOp`）。
- 来源：状态进入 blocked / error / done（按 turn 去重：同一 turn 同一种只记一条）、`Notification` hook、OSC 9 / 777 / 99 通知（已接 hook 的 agent 的原始 OSC 通知被抑制，docs/16 第 4 节）、`berth notify`。
- 窗口：侧栏顶部一个「收件箱 (N)」入口，打开一个 nsh 面板列出条目；点击跳到 pane 并标为已读。

### 5.6 Feed（S2b）

- `berth hook PermissionRequest|PreToolUse --agent claude --wait`：daemon 建 `FeedRequest { id, pane, agent, kind: Permission{tool, summary} | Plan{text} | Question{prompt, options, multi}, deadline }`，pane 置 blocked，经 `StatePatch` 推给客户端；等 `Command::AnswerFeed { id, decision }` 或超时（120 s）；第一个回答生效，其余客户端的卡片收起；按 Claude Code 的 hook 输出格式写出决定（docs/15 矩阵：`decision.behavior` allow / deny，计划与提问用 allow + `updatedInput`）。超时、无客户端在线、daemon 重启：输出「无决定」，agent 回到它自己的提示。
- `AllowAlways` 只写进 Claude Code 自己的权限机制（hook 输出的 `updatedPermissions`），Berth 不维护全局放行表。
- `summary` / 计划文本 / 问题在显示前剥控制字符、限长（2 KB）；Feed 日志（`data_dir/feed.log`，0600）只记摘要。
- Codex：`PermissionRequest` 只进收件箱与系统通知，不阻塞（不带 `--wait`）。
- 窗口：卡片显示在该 pane 的侧栏行下方，标明 agent、pane、请求摘要；按钮发 `AnswerFeed`。`berth feed ls|answer` 同样可答。

### 5.7 系统通知（S2b）

- 管线（daemon）：归一化 → 去重（同一 pane 同一 turn 同一种）→ 不可信处理（来自终端输出的剥控制字符、限长 256、按 pane 每 10 秒至多 1 条）→ 规则（blocked、Feed、error：通知；done：应用在后台时通知；普通通知：只进收件箱）。
- daemon 只决定「该通知」，经 `StatePatch`（新 `StateOp::Notify`，不落盘）交给窗口；窗口在应用不在前台、或该 pane 不是任何窗口当前显示的 pane 时弹系统通知。macOS 用 `UNUserNotificationCenter`（或 nsh 提供的通知接口，若有）；点通知把对应窗口提到前面并选中该 pane。Windows / Linux：S2b 先不弹（记录）。
- 来源标注：来自终端输出的通知标题前加「终端输出：」。

## 6. 测试与验收

**自动化（CI，三平台）**

- term-core：OSC 7501 解析（合法、格式错的 pair、未知 key、超限、base64 含控制字符、`id` 层级与 `app` 继承、256 条淘汰、OSC 133 A 丢弃 working / blocked、RIS 清空）；探测应答的字节。
- daemon：hook 事件映射与仲裁（hook 优先、2 分钟接管、Esc 3 秒规则）、turn / seen_turn、对端 pid 不属于任何 pane 的 hook 被忽略；`berth hook` 在 daemon 不在、超时、stdin 乱码时退出码 0 且无输出。
- 包装脚本：用一个假的 `claude` / `codex`（打印收到的 argv 的脚本）验证补上的参数、`--settings` 合并、`BERTH_NO_HOOKS`、shim 目录从 PATH 去掉后才找真命令、嵌套调用不重复。
- S2b：Feed 请求的建立、回答、超时、第一个回答生效、无客户端在线即「无决定」；Claude Code hook 输出格式的黄金样例；收件箱环形与去重；通知限速与来源标注。
- 端到端（berthd 测试）：在 pane 里跑一个模拟 agent（发 OSC 7501、调用 `berth hook`），侧栏状态（`berth ls --json`）随之变化。

**手动验收（macOS，负责人，可与 S1b 验收合并做）**

1. 在 Berth 的 zsh pane 里直接敲 `claude`，跑一轮：状态环依次变为在跑 → 完成；切走再回来未读点消失。
2. 让 Claude Code 请求一个权限：状态环变醒目色，侧栏出现 Feed 卡片，点「允许」后 agent 继续；另一次不理它，120 秒后 agent 自己的提示仍可用。
3. Codex 跑一轮：状态环变化、完成后未读；它的权限请求进收件箱、弹系统通知。
4. 应用在后台时一轮完成：收到系统通知，点通知回到那个 pane。
5. `BERTH_NO_HOOKS=1 claude`：没有 hook，状态环仍靠 OSC 7501 工作。
6. 杀掉 daemon 时 agent 正在跑：agent 不受影响（hook 静默成功）。

## 7. 已做的决定（负责人可推翻）

- S2 分 S2a / S2b 两段，各自独立验收；计划拆法建议：S2a = OSC 7501 解析 + 状态仲裁与协议、包装脚本与 `berth hook`、侧栏状态环；S2b = 收件箱、Feed、系统通知。
- 普通 shell pane（没有 agent 状态）继续用 S1b 的输出计数未读。
- `seen_turn` 由窗口在「选中且窗口有焦点」或「有输入」时推进。
- 系统通知只做 macOS；Windows / Linux 记录为后续。
- `berth hook` 非 `--wait` 的总耗时上限 2 秒；Feed 超时 120 秒；hook 静默接管 2 分钟；Esc 兜底 3 秒；终端输出通知每 pane 10 秒至多 1 条（docs/15、16 的默认值）。

## 8. 留给实现方

- `PaneStatus` 进 `PaneState` 的字段编号、新 `StateOp` 的形态（只加不改）。
- 对端 pid 的取法（S1 的 `peer_creds` 已能给出 pid）与父进程链的遍历方式（复用 S1 进程回收的 ppid 读取）。
- 侧栏状态环的画法与颜色；Feed 卡片与收件箱面板的 nsh 布局。
- shim 脚本的具体写法（sh / cmd）。

## 9. 交付物

- 代码：term-core 的 OSC 7501 记录表；term-proto 增量；berthd 的适配器、仲裁、收件箱、Feed、通知管线；berth-cli 的 `hook` / `skill` / `inbox` / `feed` / `notify`；shim 生成；berth-ui-model 与窗口的状态环、Feed 卡片、收件箱面板、系统通知。
- 文档：docs/15 第 4 节写明包装脚本的实际做法；docs/16 写明 S2 实现的默认值；docs/10 标出 S2 已实现的命令。
