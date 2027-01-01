# 内置 Claude API harness（A）与 Berth MCP 服务端（B）设计

> 2027-01-01。用户要两样都做。A 让 Berth 自己跑「模型 + 工具循环」，不依赖装 agent CLI；B 让任何支持 MCP 的客户端直接驱动 Berth。

## 为什么

- 现在 Berth 只能驱动已经装好的 agent 程序（终端里的 claude / codex，Chat 里的 ACP agent）。没装、或想直接用 API 的人用不上 agent 功能。
- 反过来，外部 agent（Claude Desktop、Cursor、别的 harness）想操作 Berth 只能拼命令行，没有标准接口。

## 目标 / 非目标

- 目标 A：Chat pane 多一种后端「Claude（API）」：Berth 的 daemon 直接调 Claude Messages API，自己跑工具循环；工具在 pane 所在的机器上执行（远程窗口也对），危险操作走现有的 Feed 批准。
- 目标 B：`berth mcp`（stdio）把 Berth 的常用操作暴露成 MCP 工具。
- 非目标：不做兼容 OpenAI 的接口（Claude 官方 SDK 才是唯一调用方式）；不做 Managed Agents（工具要在用户自己的机器、pane 里跑，还要 Feed 批准：循环放在本机的 daemon）；不在 Berth 里存 API key；B 不做 HTTP / 远程传输（先 stdio）。
- 反目标：B 不能成为「agent 给自己批权限」的后门：回答 Feed、批准仓库命令不暴露。

## A：内置 API harness

**放在哪**：daemon 里（和 ACP 同一层，复用 Chat pane 的卡片、Feed、收件箱）。跑在 daemon 那台机器上，所以远程窗口也能用。

**怎么调 API**：官方 Rust SDK（`anthropic` crate，beta，异步，daemon 已有 tokio）。工具要人工批准、要在本机执行，所以用**手写的工具循环**（Rust SDK 没有 tool runner）。

- 模型：默认 `claude-opus-5-6`（设置里可改）。提醒：Opus 5.6 要求组织开启 30 天数据保留；零数据保留的组织改用 `claude-opus-5-5`。
- 思考：`thinking: adaptive`，界面上显示摘要（`display: summarized`）；`effort` 默认 `medium`（Opus 5.6 的默认），设置里可改。
- 流式：一律流式（边收边画卡片），`max_tokens` 64000；自定义工具开 `eager_input_streaming`，工具输入执行前按 schema 校验，`stop_reason` 是 `tool_use` 才执行。
- 拒答兜底：开服务端 `fallbacks: "default"`（beta `server-side-fallback-2026-07-01`），`stop_reason: refusal` 显示成一张说明卡片。
- 对话历史只追加、不改写（思考块要原样回传）；打开提示缓存（顶层 `cache_control`）；很长的对话开服务端压缩（beta `compact-2026-01-12`）。
- 出错按类型分（限流、过期、额度不足各一句人话），SDK 自己会重试。

**凭证**：不在 Berth 里存 key。用 SDK 的默认查找顺序：`ANTHROPIC_API_KEY`，或者 `ant auth login` 登录后的凭证。设置页显示「已登录 / 没有凭证」和怎么登录（先 `ant auth login`，再是 API key）。daemon 是后台进程，读的是它启动时的环境和 `~/.config/anthropic/`。

**工具**（都限制在这个 Chat 的目录里，和 ACP 的 `fs/*` 一样）：

| 工具 | 做什么 | 要批准吗 |
|---|---|---|
| `read_file` | 读文件（可带行范围） | 不用 |
| `list_files` | 列目录 / 按名字找文件 | 不用 |
| `search` | 在目录里搜文字（调 `rg`/`grep`） | 不用 |
| `write_file` / `edit_file` | 写整个文件 / 替换一段 | 要（工作区放手程度「放手」时不用） |
| `run_command` | 在一个**可见的 pane** 里跑命令，等它结束，拿回输出末尾 | 要（同上） |

批准走现有的 Feed 卡片（收件箱、窗口顶栏的批准条都能答），拒绝时回给模型一个 `is_error` 的结果。

**界面**：Chat pane 的后端选择里多一项「Claude（API）」；新建 Chat 时选。卡片沿用 ACP Chat 的样子（文字、思考摘要、工具调用、批准）。每轮结束在收件箱记一条（和别的 agent 一样），`berth pane prompt --wait`、`berth chat send --wait` 都能用。

**费用可见**：每轮结束在卡片底部写这一轮用了多少 token（输入、缓存读、输出）。

## B：Berth 作为 MCP 服务端

**形态**：`berth mcp`——stdio 上的 MCP（JSON-RPC 2.0，一行一条）。客户端（Claude Desktop、Cursor、Claude Code……）在配置里写 `{"command": "berth", "args": ["mcp"]}` 就能用。内部复用 berth-client 连 daemon（和命令行一样，daemon 没在跑就拉起）。

**工具**：

| 工具 | 对应 |
|---|---|
| `list_panes` | `berth ls --json` |
| `new_pane` | `berth pane new`（可带命令、目录） |
| `capture` | `berth pane capture`（屏幕 / 最后 N 行） |
| `send_input` | `berth pane send`（文字、可加回车） |
| `prompt_agent` | `berth pane prompt`（可 `wait`，返回回合号、状态、屏幕末尾） |
| `diff` | `berth diff`（本轮 / 没提交的改动） |
| `inbox` | `berth inbox --json`（未读） |
| `notify` | `berth notify` |
| `stats` | `berth daemon stats --json` |

**不暴露**：回答 Feed、批准仓库命令、关 daemon。MCP 客户端就是一个 agent，不能让它替自己批权限。

**实现**：手写最小 MCP（`initialize`、`tools/list`、`tools/call`、`ping`），不加依赖；工具的输入 schema 手写成 JSON Schema。`berth schema` 的命令说明保持不变。

## 做法对比（已定）

- A 用 Messages API + 手写循环（选了）；Managed Agents（Anthropic 托管循环和沙箱）不合适：工具要在用户自己的机器和 pane 里跑、要走 Feed 批准。Claude Agent SDK 不是 Rust 的，也不合适。
- B 用 stdio（选了）；HTTP 传输要加认证，留到以后。

## 交给实现的

- A 的 SDK 细节照 `anthropic` crate 的文档和 `examples/`（不凭记忆）；加依赖前过 `cargo deny`（许可证、安全公告）。
- 没有凭证时 A 不可选（后端列表里灰掉并写明原因），不报错。
- 测试：A 用 SDK 的 mock（`anthropic` 的 `test-util`）跑工具循环（批准、拒绝、拒答、流式里断）；B 用 `berth mcp` 子进程跑一遍 `initialize` → `tools/list` → `tools/call list_panes`。
- 真实 API 调用会花钱：不在 CI 和测试里调；要亲手验的时候先问用户。
