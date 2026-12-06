# 竞品调研：Rex、cmux、Warp、herdr、Orca

- 状态：调研 + 集成提案。第 4 节的分档已于 2026-12-06 由项目负责人全部采纳，落地为 [ADR-0013](../decisions/ADR-0013-attention-inbox-feed.md) 至 [ADR-0016](../decisions/ADR-0016-extension-model.md)、[16](../16-attention.md)，以及对 00、01、02、03、04、07、08、09、10、11、12、13、14、15 的修改
- 日期：2026-12-06（迪拜时间）
- 方法：读官方文档全站与仓库源码。Rex 37 个文档页（含官方全文包 `llms-full.txt`）；cmux 仓库 `e6a6f38` 与 cmux.com 文档；Warp 文档分区导出与两篇架构博客；herdr `fc0f99a`、herdr-app `a5b0c75`、herdr-core `f3add5c`；Orca 仓库 `c18de82` 与约 74 个文档页。
- 标注：【确认】= 文档或源码直接写明；【推断】= 由间接证据推出。只借鉴设计与协议，不引入代码（cmux 为 GPL-3.0-or-later，服务端部分 BUSL-1.1；Warp 客户端 AGPL-3.0）。

## 0. 结论

1. **五家在 agent 状态上收敛到同一个答案：hook 优先，OSC 7501 补位，读屏幕兜底。** cmux 给 18 个以上的 agent CLI 装 hook；Orca 是 hook 优先、7501 补位；herdr TUI 用每个 agent 一份的屏幕规则加 hook；herdr 2 只认 7501；Rex 用 `rex skill setup` 装 hook。这印证了 [ADR-0011](../decisions/ADR-0011-agent-signal-trust.md)。
2. **herdr-core 已经采用「持有进程」架构**：core 重启、更新都不杀进程。这印证了 [ADR-0009](../decisions/ADR-0009-pty-holder-process.md)，也说明 [03](../03-daemon.md) 里「herdr 进程不能跨重启存活」只对 herdr TUI 成立。
3. **真正能用的恢复靠「hook 上报 session id + agent 原生 resume 命令」，不靠 OSC 7577。** Rex 文档写明，目前真正能经 7577 恢复的只有 Claude Code（靠 hook 代发）和 Pi 1.6.1+。herdr（18 种 agent）、cmux、Orca 都走 `claude --resume <id>` 这条路。Berth 的恢复只设计了 7577，需要补上这一条。
4. **产品差异化的重心在「注意力管理」和「审查闭环」。**
   - 注意力管理：cmux 的 Feed，在侧栏直接批准权限、计划、提问；Rex 的 Activity；Warp 的通知收件箱。
   - 审查闭环：Warp 的 Interactive Code Review；Orca 的 Annotate AI Diff，以及把 CI 失败、pre-commit 失败、冲突变成 agent 的输入。

   这两块正是 Berth 的定位，但目前设计里只有 Last-Turn Diff 加批注，注意力管理基本空白。
5. **内置浏览器与 [ADR-0001](../decisions/ADR-0001-no-web-stack.md) 冲突**：cmux 用 WKWebView，Orca 内嵌 Chromium。Berth 只能走「CDP 控制外部浏览器」，维持原计划放在 P4。

## 1. 五个产品的定位与架构

| | Rex | cmux | Warp | herdr | Orca |
|---|---|---|---|---|---|
| 形态 | server + Mac/iOS/Windows(alpha) 客户端 + CLI | macOS 原生 App（另有 iOS、Cloud VM） | 终端演化成「agentic development environment」 | TUI（跑在现有终端里）；herdr 2 = 桌面 App + 后台 core `hc` + 手机 App | Electron 多 agent IDE + 移动端 |
| 终端内核 | libghostty | libghostty（fork） | 自研（Grid 改自 Alacritty） | TUI：libghostty-vt；App：libghostty | xterm.js（WebGL） |
| 层级 | server → session → window(tab) → block(=pane) | Window → Workspace → Pane → Surface → Panel | window → tab → pane；每条命令是一个 Block | TUI：Session → Workspace → Tab → Pane；App：Space → Tab → Pane | repo → worktree → tab/pane |
| agent 状态 | OSC 7501 + skill/hook | hook 为主；进程名注册与屏幕检测兜底 | 自带 agent；第三方 CLI agent 靠插件或配置 | TUI：进程识别 + 屏幕 manifest + hook；core：只认 7501 | hook 为主，7501 补位 |
| 进程跨 server 重启 | 否；靠 7577 + detect 规则恢复 | 否；可选 local-tmux 常驻 | — | TUI 否；**core 是（holder 进程）** | 否（daemon 持有 PTY，App 退出不影响） |
| API | 自描述 server API（JSON Schema），CLI 与 Lua 由它派生；`--json` | 每行一个 JSON 请求的 socket API，200 多个 CLI 命令，含 tmux 兼容命令 | `warp` CLI、URI scheme | TUI：NDJSON + JSON Schema；core：JSON-RPC 2.0 + OpenRPC | `orca` CLI + Skills |
| 扩展 | Lua（配置、action、事件脚本、命令面板提问） | `cmux.json`、notification hooks、automation 规则、解释执行的 SwiftUI 自定义侧栏 | Workflows、Notebooks、Rules、MCP | TUI：插件（manifest + 调 CLI）；App：QuickJS mod 绘制原生 UI | `orca.yaml`、Plugins（Alpha） |
| 许可证 | 闭源免费 | GPL-3.0+ / BUSL-1.1 | AGPL-3.0（`warpui` 为 MIT） | Apache-2.0 | MIT |

## 2. 对现有设计文档的印证与更正

| # | 发现 | 影响 |
|---|---|---|
| V1 | Rex 的 **block 就是 pane**（"one pane in a window"），不是「每条命令一个 block」；「命令即 Block」是 Warp 的模型【确认】 | 更正 [00](../00-overview.md) 术语表里「沿用 Rex 的 session/window/block 叫法」的含义 |
| V2 | herdr-core 用 holder 进程托管终端，core 重启、更新、App 退出都不杀进程；`--keep` 的终端在 holder 丢失后开新 shell；0.1.23 起支持 7577 自动拉起【确认】 | 印证 ADR-0009；更正 [03](../03-daemon.md)、[14](../14-references.md) 中对 herdr 的描述 |
| V3 | cmux 的 socket 认证模式 `cmuxOnly` 用 `LOCAL_PEERPID` 加进程祖先检查【确认】；agent 与 surface 的绑定顺序：显式参数 → `CMUX_SURFACE_ID` 环境变量 → 控制终端 TTY → 进程树 PID，并明确删掉了按标题、按 mtime 猜的旧逻辑【确认】 | 印证 [03](../03-daemon.md) 第 6 节的对端 pid 方案；补充「TTY → pane」映射作为第二依据 |
| V4 | hook 注入方式两种都有：cmux 用 `cmux-claude-wrapper` 通过 `--settings` 注入，不改用户配置；Orca 把 hook 合并进 `~/.claude/settings.json`、Codex 的 `hooks.json` 等用户配置【确认】 | 印证 [15](../15-agent-signals.md) 的「不侵入」原则：优先 cmux 式启动参数注入。Orca 的 `~/.orca/agent-hooks` 不适合当兼容目标 |
| V5 | OSC 7577 实际支持面很窄：Rex 内置了 7 个 agent 的 trust rule，真正上报的只有 Claude Code（hook 代发）和 Pi 1.6.1+【确认】 | 恢复要补「hook 上报 session id → 原生 resume 命令」路径（第 4 节 I1） |
| V6 | Rex 的 `rex send --submit` 把「粘贴 + 回车」作为一次原子输入，专门照顾会把长输入当粘贴处理的 agent；Orca 回传批注时先等终端进入 `tui-idle`，再粘贴并提交【确认】 | [09](../09-ui-blocks.md) 批注回传只写了 `PasteText`，需要「等待空闲 + 原子提交」语义 |
| V7 | Rex 的 block 所有权（take/request、未认领的排队、owner 重连后收回）【确认】 | 与 [08](../08-protocol-transport.md) 第 6 节的 `size_owner` 一致，可以补「请求 / 排队」语义 |
| V8 | OSC 7501 缺 prompt 与 session id 字段，暂时替代不了 hook（Orca 文档原话）【确认】 | 印证 ADR-0011 |

## 3. 按主题的功能对照

### 3.1 会话与布局

- **浮动层与脱离的 pane（Rex）**：每个 window 有一个 tiled layer 和若干 floating layer，用分数坐标定位；block 可以 detach（离开 window 但继续运行）【确认】。
- **Undo Close（Rex）**：pane、tab、session 关闭后最多保留 600 秒，期间进程继续运行，可以恢复【确认】。
- **分组（cmux Workspace Groups；herdr 把 worktree 作为源 workspace 的子项）**【确认】。
- **声明式布局**：herdr 的 `layout.export/apply`（BSP 树）；Warp 的 Tab Configs（TOML）；cmux 的 `cmux.json` 布局树【确认】。
- **Agent Hibernation（cmux）**：后台空闲 agent 超过 `maxLiveTerminals`（默认 12）时，SIGTERM 最老的那个，换成占位符，回到该标签时按 session id 恢复【确认】。
- **其他**：Quick Terminal 全局热键（Rex、Warp）；Go to Anything 与跨 pane/tab/session 的焦点历史前进后退（Rex）【确认】。

### 3.2 agent 状态与注意力

- **herdr TUI 的屏幕 manifest**：每个 agent 一份 TOML 规则，有语义区域（如 `bottom_non_empty_lines(N)`、`prompt_box_body`、`osc_title`）和匹配原语；防抖规则是 working→idle 需连续 3 次确认、最长 700ms；判 `blocked` 刻意从严，没有规则命中时回落 `idle`；规则可以远程热更新；`herdr agent explain` 输出命中证据【确认】。
- **跨客户端的已读语义（herdr 2）**：core 维护 turn 计数，`herdr.seen=<turn>` label 让桌面、手机、TUI 共享「已读」【确认】。
- **注意力入口**：
  - cmux：pane 蓝环、侧栏未读、⌘⇧U 跳到最新未读、侧栏显示最新通知文本【确认】。
  - Rex：Activity 侧栏（按 session 或优先级分组）、Mark as Unread，按状态分别配置 tab 指示、系统通知、角标、声音【确认】。
  - Warp：通知收件箱（All / Unread / Errors）、toast、垂直标签页状态徽章【确认】。
  - Orca：铃铛加 Activity 信息流【确认】。
- **Feed（cmux）**：把权限请求、ExitPlanMode、AskUserQuestion 做成侧栏卡片和系统通知上的内联按钮。hook 挂起最多 120 秒，超时让 agent 回退到它自己 TUI 里的提示，所以是建议性的、不会卡死。事件写入 `workstream.jsonl`【确认】。
- **通知管线（cmux）**：OSC、CLI、hook 进同一条总线。notification hooks 可以改写 effects（`paneFlash`、`markUnread`）。远程来源（ssh-relay、cloud-vm）的文本按不可信处理：剥控制字符、限长、按来源限速。已接 hook 的 agent，其原始 OSC 通知会被抑制，避免重复【确认】。
- **自动命名（cmux、Rex）**：回合结束后调用 agent 自己的 CLI，把对话总结成工作区名【确认】。

### 3.3 输入

- **Warp Rich input**：在 Claude Code 等 CLI agent 上方叠加一个 Warp 编辑器（Ctrl+G），支持 @ 引用、语音、斜杠命令【确认】。
- **Rex**：iOS 的 Compose（只有一个 action 名，文档没有描述行为）；Insert Photo/File/Path 会发送文件并键入路径【确认】。
- **Warp IDE 式输入编辑器**：接管 shell 行编辑，提供鼠标选择、多行、语法高亮、模糊补全、Vim mode【确认】。
- **Synchronized Inputs（Warp）**：把一条命令同步到多个 pane【确认】。

### 3.4 命令块（Warp）

- **数据结构**：shell hook 在 precmd/preexec 时发 DCS（内含 JSON），每条命令有独立的 command grid 和 output grid，统一放进 BlockList。agent 对话作为 rich content block 也在同一列表里【确认】。
- **操作**：Block 选择与导航、复制命令或输出、书签、Block 内查找、正则过滤（可反选、带上下文行）、sticky command header、失败命令红色标记、把 Block 作为 agent 上下文附加、分享【确认】。

### 3.5 worktree 与任务

- **Orca**：
  - 后台创建，可取消、可重试。
  - 起点可选 base ref、分支、SHA、PR，可关联 GitHub/Linear/Jira issue。
  - `orca.yaml` 配置：`scripts.setup/archive`、`setupAgentStartupPolicy`（`wait-for-setup`）、`defaultTabs`、`worktree.sharedDirectories`（链接）。
  - `.worktreeinclude` 只接受字面路径并复制，有预算上限。
  - 仓库里提交的共享命令要先审批。
  - 删除前跑 archive 脚本；有未合并提交的分支会保留并提示。
  - agent 可以写工作区状态和备注（`worktree set --workspace-status`）。
  - **不分配端口，只扫描**并把端口归属到 worktree【确认】。
- **cmux**：
  - 侧栏元数据有分支、PR、cwd、端口、最新通知，以及自定义 `set-status` / `set-progress` / `log`。
  - 端口扫描直接读内核、不起 `lsof`。
  - PR 状态用 `GH_TOKEN` / `gh auth token` 轮询，选中项 10 秒、后台 60 秒，并加抖动。
  - 项目级配置要先通过信任提示【确认】。
- **herdr**：worktree 作为子 workspace；`report_metadata` 带 TTL，每个 pane 最多 32 个 key【确认】。

### 3.6 审查闭环

- **Warp**：
  - Code Review panel 有三种基准：未提交改动、相对 main、相对任意分支。
  - 可以按 hunk 回退、直接编辑、附加为上下文。
  - 逐行 comment 攒成一批提交给 agent，Warp 自己的 agent 和第三方 CLI agent 都支持【确认】。
- **Orca**：
  - 批注可以是单行、行区间或整文件，v1 只能落在修改侧。
  - 回传是确定性的纯文本：`File:` / `Line:` 或 `Lines: a-b` 或 `Scope: file` / `User comment:`。
  - 等 agent 空闲后一次粘贴提交；已发送的批注留着供复核；未解决的进入下一批【确认】。
  - **把失败变成输入**：Fix broken checks、pre-commit 失败交给 agent、Resolve with AI 处理冲突【确认】。
  - **AI Attribution**：在 gutter 标出 AI 写的行，只存本地【确认】。

### 3.7 编排与自动化 API

- **herdr**：
  - `agent.prompt` 带 wait 时，提交加等待原子完成；agent 处于 `blocked` 时拒绝，返回 `agent_blocked`【确认】。
  - core 有父子终端树、把消息注入父 agent 的输入、等用户写到一半的草稿发出后再投递、`hc wait --children`【确认】。
- **Orca 编排**（实验功能）：
  - 模型：Run / Task（可组成依赖 DAG）/ Dispatch / Message / Decision gate。
  - `worker_done` 必须同时带 task ID 和 dispatch ID，防止过期重试误完成。
  - 事件驱动唤醒 coordinator，禁止轮询；worker 卡在权限提示时升级给 coordinator；有熔断器【确认】。
- **cmux claude-teams**：做一个 tmux shim 伪造 `TMUX` 环境，把 Claude agent teams 发出的 tmux 命令翻译成原生分屏【确认】。
- **自描述 API**：
  - Rex：`rex api describe` 输出 JSON Schema 加示例，CLI 和 Lua 由同一份 API 派生【确认】。
  - herdr-core：OpenRPC 加 released schema 做兼容性检查【确认】。
- **事件流**：带 `seq`；Rex 在订阅方落后 8MiB 时断开；herdr 返回 `events_lost` 后由客户端用 snapshot 对账【确认】。
- **给 agent 用的 skill**：`rex skill setup`（hook 告诉 agent「你在 Rex 的哪个 session/block」）、cmux-skills、Orca Skills【确认】。

### 3.8 远程与多端

- **Rex**：
  - 一个客户端同时连多台 server，可走 SSH（自动启动远端 personal server）或内置 Tailscale（tsnet）。
  - 扫二维码配对，二维码里只有地址、没有凭据。
  - 其他能力：`rex cp`（原子写入）；`rex forward`（可直接指定终端 block，自动找到其中程序的端口）；`rex forward ssh-agent` 按 session 转发；`BROWSER=rex-open`，localhost 链接先自动转发【确认】。
- **herdr**：
  - 多机侧栏里**只有选中的机器推送屏幕**，其他只同步状态；每台机器独立重连。
  - `--via '<命令>'` 可以接 fly ssh、WSL、沙箱等任意通道。
  - 认证失败时按 2 分钟、5 分钟、之后每 10 分钟重试，避免触发 fail2ban。
  - 首次连接时在远端安装二进制（平台相同直接拷贝本机二进制，否则下载 release）。
  - 自动尝试开 linger【确认】。
- **cmux**：
  - 远端 daemon 按 SHA-256 manifest 校验后上传。
  - CLI 反向隧道用 HMAC 认证，远端 agent 的通知会出现在本地。
  - 浏览器流量经 SOCKS 走远端出口【确认】。
- **移动端**：
  - Orca：配对码；Relay 或 Tailscale 直连；桌面是唯一数据源。
  - herdr：手机直接 SSH 连各台 core。
  - Rex：iOS 是一等客户端【确认】。

### 3.9 恢复

- **原生 resume**：herdr 列了 18 种 agent 由 hook 上报 session id；第三方可以上报 `resume_argv`；cmux 先重建布局，再用一次性 shell 跑 `claude --resume <id>`，并剥掉 prompt 和凭据【确认】。
- **信任与审批**：
  - cmux：HMAC-SHA256 签名的「命令前缀批准」，同时绑定 cwd 和环境变量，密钥放 Keychain；socket 侧提出的绑定只会返回 `approval_required`，不能自己批准；敏感环境变量直接丢弃【确认】。
  - Rex：trust rule 精确到每个 flag（keep/drop/refuse）、目录和子命令；`detect` 规则覆盖 ssh、htop、`npm run dev` 这类不会上报的程序【确认】。
- **herdr-core `restore_screen`**：在新 shell 上方显示丢失前的最后一屏【确认】。

### 3.10 浏览器

- **cmux**：WKWebView，自动化 API 移植自 agent-browser，支持无障碍树快照和 ref、`--snapshot-after`【确认】。
- **Orca**：内嵌 Chromium，用 CDP；Design Mode 点选元素后，把 HTML、computed CSS、截图和源码行交给 agent【确认】。
- **Rex**：`rex open` 在客户端机器上打开 URL，不内嵌浏览器【确认】。

### 3.11 扩展机制

| 产品 | 机制 |
|---|---|
| Rex | Lua 5.1（禁用 `io.popen`），可写 action、事件脚本、命令面板提问 |
| herdr TUI | 插件：manifest 加任意语言，API 就是整套 CLI，没有沙箱 |
| herdr-app | QuickJS mod 绘制整套 UI，口号「No two Herdrs look alike」 |
| cmux | `cmux.json`、notification hooks、automation 规则、解释执行的自定义侧栏 |
| Warp | Workflows（`{{arg}}`，enum 选项可由命令动态生成）、Notebooks |

以上均为【确认】。

## 4. 集成提案（待拍板）

阶段对应 [12](../12-roadmap.md) 的 P0–P4。「冲突」列写的是与现有 ADR 或约束的关系。

### 4.1 P1 必做：直接增强「状态 + 审查」闭环

| ID | 功能 | 来源 | 在 Berth 里怎么做 | 冲突 |
|---|---|---|---|---|
| N1 | **注意力收件箱**：每个 pane 有未读状态，跳到最新未读，侧栏显示最新消息；已读状态跨客户端共享（turn 计数 + seen） | cmux、Rex、herdr 2 | `PaneStatus` 增加 `turn` 和 `seen_turn`（易失层，[ADR-0008](../decisions/ADR-0008-state-layers.md)）；`berth-ui-model` 增加收件箱视图 | 无 |
| N2 | **Feed：在侧栏直接回应 agent 的权限、计划、提问** | cmux | 阻塞式 hook（`berth hook permission --wait`）→ daemon → 卡片 / 系统通知按钮；设超时（建议 120 秒），超时让 agent 回退到它自己的提示；所有决定记日志 | 依赖各 agent 的 hook 能否阻塞，放进 P0 信号调研 |
| N3 | **原子提交与等待空闲**：`berth pane send --submit`；批注回传先等 agent 空闲再粘贴并提交；`pane prompt --wait`，agent 处于 blocked 时拒绝 | Rex、Orca、herdr | `InputEvent::Paste` 增加 `submit` 标志；daemon 按状态门控投递 | 无 |
| N4 | **批注格式与批次语义**：单行、区间、整文件；确定性纯文本格式；已发送保留、可 Resolve、未解决的进入下一批 | Orca、Warp | 定下 [09](../09-ui-blocks.md) 的回传格式（兼容 Orca 的字段名，降低 agent 学习成本） | 无 |
| N5 | **审查基准可切换**：本轮、未提交、相对 main、相对任意分支 | Warp | `DiffSet` 的 base 可以是影子仓库的 turn，也可以是用户仓库的 ref（只读 gix） | 无 |
| N6 | **工作区元数据与 agent 自报状态**：`berth meta set/progress/log`（带 TTL、有数量上限）、`berth worktree set --status` | cmux、herdr、Orca | 易失层字段；按 [ADR-0011](../decisions/ADR-0011-agent-signal-trust.md) 校验调用方 | 无 |
| N7 | **仓库配置扩展**：`berth.toml` 增加 `archive`、`default_tabs`、`shared_dirs`（链接）、`agent_start = "wait-for-setup"`；仓库里提交的命令首次执行前要审批 | Orca、cmux | 扩展 [04](../04-git-engine.md) 第 2 节；审批记录参考 N16 的签名机制 | 无 |
| N8 | **agent skill**：附带一份 `SKILL.md`，教 agent 使用 `berth` CLI；会话开始的 hook 告诉 agent 它在哪个 worktree / pane | Rex、cmux、Orca | 随 hook 安装（不侵入原则见 [15](../15-agent-signals.md)） | 无 |
| N9 | **自描述 API**：`berth schema` 从 prost 类型导出 JSON Schema 并附示例；事件流带 `seq`，落后时断开并要求用 snapshot 对账 | Rex、herdr | 落到 [10](../10-agent-cli.md)、[08](../08-protocol-transport.md) | 无 |

### 4.2 P2–P3：体验增强

| ID | 功能 | 来源 | 在 Berth 里怎么做 | 阶段 |
|---|---|---|---|---|
| N10 | **命令块（不分网格）**：基于 OSC 133 的行标记，做上下条命令跳转、复制输出、失败命令标红、sticky command header、把某条命令的输出附给 agent、正则过滤视图 | Warp | term-core 已有 `RowSemantic`；渲染器加装饰；与 Warp 的区别是**不为每条命令单独建网格** | P2–P3 |
| N11 | **Compose 框**：在 agent pane 上叠加一个原生输入框（nsh Input），支持多行、@ 文件、粘贴图片转路径，发送时走 N3 的原子提交 | Warp、Rex | 文本编辑原本就交给 nsh Input（[07](../07-input-ime-a11y.md)） | P2 |
| N12 | **Agent 屏幕规则（兜底层）**：每个 agent 一份声明式规则（语义区域 + 匹配原语 + 防抖），附带 `berth agent explain` | herdr TUI | 替代 [ADR-0011](../decisions/ADR-0011-agent-signal-trust.md) 里笼统的「启发式」；规则文件随版本发布，用户可以本地覆盖 | P2 |
| N13 | **Undo Close**：关闭的 pane 在 `berth-pty` 里保留 N 秒（建议 600 秒）再回收 | Rex | `berth-pty` 天然支持 | P2 |
| N14 | **端口扫描与归属**：按 pane 进程树把监听端口归到 worktree；远端一键转发；`BROWSER=berth-open`，localhost 链接自动转发后再打开 | cmux、Orca、Rex | 扫描放在 `berth-pty`（它知道进程树） | P3 |
| N15 | **PR 状态进侧栏**：用 `gh auth token` 或 `GH_TOKEN` 轮询，加抖动、按可见性调整频率；没有 token 就不请求 | cmux | 放在 daemon 的 Git 引擎 | P3 |
| N16 | **原生 resume**：hook 上报 session id → `claude --resume <id>` 一类命令；用签名的「命令前缀批准」绑定 cwd 和环境变量（密钥放系统钥匙串），socket 侧不能自己批准；敏感环境变量丢弃；加 `detect` 规则覆盖不上报的程序 | herdr、cmux、Rex | 和 7577 并列，接入 [02](../02-protocols.md) 第 3.4 节的确认流程 | P3 |
| N17 | **声明式布局与工作区模板**：`berth.toml` 的 `[layouts]`，以及 `berth layout export/apply` | herdr、Warp、cmux | 布局本来就在 daemon 的持久层 | P3 |
| N18 | **Agent 休眠**：空闲 agent 超过阈值时，结束可 resume 的那些，回到 pane 时再拉起 | cmux | 依赖 N16 | P3 |
| N19 | **AI attribution**：用每轮的 diff 推出每一行最后是哪一轮写的，在 Review 的 gutter 显示 | Orca | 影子仓库里已有每轮的快照，额外代价小 | P3 |
| N20 | **失败 → agent 输入**：失败命令块、pre-commit 输出、CI check、合并冲突，一键附给 agent | Orca、Warp | 复用 N3 和 N4 | P3 |
| N21 | **多机细节**：只有可见的 pane 推送屏幕；`--via '<命令>'` 自定义传输；认证失败指数退避；远端二进制 SHA-256 校验 | herdr、cmux | 落到 [08](../08-protocol-transport.md) 第 4 节 | P3 |
| N22 | **通知管线**：OSC、hook、CLI 统一一条总线；按状态配置；对远程来源做不可信处理（剥控制字符、限长、限速）；已接 hook 的 agent 抑制重复的 OSC 通知 | cmux、Rex | daemon 侧的一个模块 | P2 |

### 4.3 P4 / 远期

| ID | 功能 | 来源 | 备注 |
|---|---|---|---|
| N23 | 编排：Run / Task / Dispatch，`worker_done` 带双 ID，事件驱动唤醒，权限升级给 coordinator | Orca、herdr-core | 先用 `berth pane prompt --wait` 加事件流满足 80% 的场景 |
| N24 | tmux shim：让 Claude agent teams 的 teammate 变成原生 pane | cmux | 实现小、收益明确，可以提前到 P3 |
| N25 | 浏览器：CDP 控制外部浏览器，提供 agent-browser 式 API（无障碍快照 + ref），Design Mode 点选元素生成批注 | cmux、Orca | 受 [ADR-0001](../decisions/ADR-0001-no-web-stack.md) 约束，不内嵌 |
| N26 | 移动端：二维码只含地址、不含凭据；直连或经 Tailscale；推送 | Rex、Orca、herdr | 已在 P4 清单里 |
| N27 | 扩展机制：先用「CLI 即插件 API + 事件流 + 声明式配置」，暂不内嵌脚本运行时 | herdr TUI | Lua 或 QuickJS mod 的取舍留到以后的 ADR |
| N28 | 参数化命令（Workflows / Quick Commands） | Warp、Orca | 本地文件，不做云同步 |
| N29 | 自动命名：回合结束时调用 agent 自己的 CLI 总结工作区名 | cmux、Rex | 默认关闭 |

## 5. 不采纳及理由

| 功能 | 来源 | 理由 |
|---|---|---|
| 内嵌浏览器（WKWebView / Chromium） | cmux、Orca | 违反 [ADR-0001](../decisions/ADR-0001-no-web-stack.md)；改走 N25 |
| 自带 AI agent、Active AI、Next Command、代码库 embeddings 索引 | Warp | 非目标：「不做 agent 本身」（[00](../00-overview.md)）；而且依赖云端账号 |
| 云同步（Drive、对话云存储、Session Sharing 链接） | Warp | 与本地优先、daemon 持有一切相冲突，还有隐私面 |
| 接管 shell 行编辑（IDE 式输入编辑器） | Warp | 与「不做自己的 shell」冲突，兼容性代价大（p10k 等）；N11 的 Compose 框已覆盖主要价值 |
| 默认带权限绕过参数启动 agent（`--dangerously-skip-permissions` 等） | Orca | 安全默认值错误；Berth 默认手动审批，配合 N2 降低审批成本 |
| 遥测默认开启 | herdr-app、Warp | 与 Rex 一样默认不采集 |
| 每条命令单独建网格 | Warp | term-core 用行级语义标记实现大部分 Block 操作（N10），不改动网格模型 |

## 6. 主要来源

- Rex：<https://www.superlogical.com/rex/docs>（全文包 `/rex/docs/llms-full.txt`；页面包括 `/features/session-restore`、`/customize/resume-rules`、`/automate/cli`、`/automate/agent-skill`、`/automate/server-api`、`/reference/api`、`/reference/mac-settings`、`/linux/remote-access`、`/build/program-status`、`/build/program-resume`）
- cmux：<https://github.com/manaflow-ai/cmux>（`docs/agent-hooks.md`、`docs/feed.md`、`docs/agent-session-tracking-spec.md`、`Sources/PortScanner.swift`、`Sources/SessionPersistence.swift`）；<https://cmux.com/docs/notifications>、`/docs/api`、`/docs/session-restore`、`/docs/ssh`
- Warp：<https://docs.warp.dev/llms.txt>（terminal/blocks、agents/capabilities、agents/local-agents/interactive-code-review、code/code-review、platform/managing-cloud-agents）；<https://www.warp.dev/blog/how-warp-works>；<https://www.warp.dev/blog/block-model-behind-warps-agentic-development-environment>
- herdr：<https://github.com/herdrdev/herdr>（`distribution/agent-detection/*.toml`、`src/pane/agent_detection.rs`、herdr.dev 文档源码）；<https://github.com/herdrdev/herdr-app>（`docs/mods.md`、`defaults/AGENTS.md`）；<https://github.com/herdrdev/herdr-core>（`schema/hc.openrpc.json`、`docs/machines.md`、`src/status.rs`）
- Orca：<https://github.com/stablyai/orca>（`src/main/agent-hooks/`、`src/shared/file-review/diff-comments-format.ts`、`skill-guides/orchestration.md`）；<https://www.orca.dev/docs>（`model/orca-yaml`、`review/annotate-ai-diff`、`cli/orchestration`、`agents/native-chat`、`mobile`）
