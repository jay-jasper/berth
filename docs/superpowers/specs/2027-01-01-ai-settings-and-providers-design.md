# 设置里的 AI 页：供应商全、交互好、带图标 设计

> 2027-01-01。用户要把设置里的「Agent」页重做成重点的「AI」页：交互要好，供应商要全（agent 命令行和模型 API「全部都做」），要有图标。做法用户选了 A：Claude 走官方 SDK，其他模型 API 走一个 OpenAI 兼容适配。

## 为什么

- 现在的「Agent」页是几个要手敲完整命令的文本框（Chat 用的 agent，默认 `gemini --acp`；issue 开工的；输入框 `#` 写命令的；一题多做的候选；起名命令；闲置休眠）。没有选择、看不出装没装、能不能用。
- 内置 API agent（`berth acp-claude`）只接了 Claude。没有 Claude 账号、或者想用别家模型 / 本机模型的人用不上。
- 侧栏给 agent 用的是带色首字母方块；用户要真正的图标。

## 目标 / 非目标 / 反目标

- 目标：
  1. 一个「AI」设置页：左边供应商列表（图标 + 状态），右边选中那家的详情（登录 / key、默认模型、测试连接）；下面「用途」把 Chat、issue 开工、`#` 写命令、一题多做、起名 各指到一个供应商（+ 模型）。
  2. 供应商两类都列全：**agent 命令行**（Berth 启动的程序）和**模型 API**（内置 API agent 直接调）。
  3. 内置 API agent 支持所有列出的 API 供应商：Claude 走官方 SDK，其余走 OpenAI 兼容接口；两边共用同一套工具循环、Feed 批准、目录限制、可见终端。
  4. 每家有图标：设置页、侧栏 pane 行、Chat 标题用同一套。
- 非目标：不做计费 / 用量统计面板（每轮 token 照旧在 Chat 里显示）；不做各家原生 SDK（方案 C）；不做模型微调、提示词库；不替各家 CLI 管它们自己的登录（只检测、给出怎么登录）。
- 反目标：
  - key 不进 `config.toml`、不进日志、不进 `berth doctor` 输出、不回传给窗口（窗口只看到「有 / 没有」和末 4 位）。
  - 不能因为图标惹上品牌授权问题：授权查不清的那家不用它的标志。
  - 测试和「测试连接」都不产生费用：测试用模拟服务器；测试连接只调免费的接口（列模型）。
  - 远程窗口不能失效：所有检测、key、调用都在 daemon 那台机器上。

## 现状（改动会碰到的）

- 设置页：`crates/berth-app/src/settings_pages.rs`（字段表 `Kind::Words` 等），写回 `config.toml`。
- 配置：`crates/berth-client/src/config.rs` 的 `chat_agent`、`issue_agent`、`ai_agent`、`try_agents`、`naming_command`。
- 内置 API agent：`crates/berth-cli/src/acp_claude.rs`，由 daemon 的 Chat（`crates/berthd/src/acp.rs` 的 `chat_new`）当 ACP agent 起，`berth` 换成 daemon 旁边的那个（`shims::locate_cli`）。
- 图标：`crates/berth-shell/src/nsh/icons.rs`（Lucide 单色描边路径，`icon_paths.rs` 由 `scripts/gen-icons.py` 生成）；侧栏首字母方块 `sidebar_view.rs::agent_tile`。
- 仓库是公开的（商业分发）；`deny.toml` 只收宽松许可证。

## 做法（已定）

### 方案比较（用户选了 A）

- **A（选了）**：Claude 走 `anthropic` 官方 Rust SDK（直连，另外支持 Bedrock / Vertex / Foundry 上的 Claude）；其余全部走一个手写的 OpenAI 兼容 Chat Completions 适配（流式 + 工具调用）。工具循环、批准、卡片共用。覆盖最广、体验一致，工作量中等偏大。
- B：只内置 Claude，别家交给 OpenCode / Goose 这类多模型 CLI，设置页替它写配置。代码少，但要多装一个工具，体验对不齐。
- C：每家原生 SDK。大多数家没有官方 Rust SDK，工作量最大。

### 供应商目录（一个表，代码里一处定义）

每一项：id、显示名、类别（agent 命令行 / 模型 API）、图标、怎么检测、怎么登录的说明、文档链接。

**agent 命令行**（检测：PATH 里有没有 + `--version`；能不能进 Chat 看它支不支持 ACP）：
Claude Code、Codex、Gemini CLI、OpenCode、Qwen Code、Kimi CLI、Goose、Cursor CLI、GitHub Copilot CLI、Amp、Aider、Crush、Auggie（Augment）。

- 每一家的可执行名、ACP 启动方式（比如 Claude Code 要经 ACP 适配器、Gemini 用它的 ACP 参数）、版本参数，**由实现时按各家官方文档逐条核对后写进表**；核对不到 ACP 用法的，标成「只能在终端 pane 里用」，不进 Chat 的可选项。
- 现有的 `acp_kind`（认 claude / codex 会话交接）和侧栏 agent 识别改用这张表。

**模型 API**（内置 agent 直接调）：

| 供应商 | 走哪条 | 凭证 |
|---|---|---|
| Claude（Anthropic） | 官方 SDK | `ant auth login` 优先，其次 `ANTHROPIC_API_KEY`，其次钥匙串 |
| Claude on Bedrock / Vertex / Foundry | 官方 SDK 对应平台 | 各平台自己的凭证（AWS / gcloud / Azure），Berth 只检测 |
| OpenAI、Google Gemini、DeepSeek、Moonshot（Kimi）、阿里云百炼（通义）、智谱、火山方舟（豆包）、xAI、Mistral、Groq、OpenRouter | OpenAI 兼容 | 环境变量（各家惯用名）或钥匙串里的 key |
| Ollama、LM Studio（本机） | OpenAI 兼容 | 不要 key；检测本机端口 |
| 自定义 | OpenAI 兼容 | 填 base URL + key（可以多个） |

- 各家 base URL 由实现时按官方文档核对后写进表；用户可以改（代理、私有部署）。
- **模型列表不写死**：选中供应商时调它的「列模型」接口（免费）拉下来，下拉里选；拉不到就让手填。Claude 默认 `claude-opus-5-6`（界面上提醒：需要组织开 30 天数据保留，零数据保留改 `claude-opus-5-5`）。其余家没有默认模型，第一次要选。
- 思考深浅（effort）只对支持的供应商显示。

### 内置 API agent 的形状

- `berth acp-claude` 泛化成 `berth acp-api --provider <id> [--model <m>] [--effort <e>]`；`acp-claude` 留作别名（等于 `--provider claude`）。`berth chat new --api` 用「用途 → Chat」里选的那个 API 供应商。
- 工具、卡片、批准、取消、截断配对、出错回报**原样沿用** `acp_claude.rs` 现在的行为（含上轮审查修过的那些）。把「跟模型说话」这一层抽成两个实现：Anthropic（现有代码）和 OpenAI 兼容（新）。
- OpenAI 兼容这边：Chat Completions 流式；`tools` 用 function 定义（同一套 JSON Schema）；累积 `tool_calls` 的参数片段，`finish_reason` 是 `tool_calls` 才跑；对话只追加；工具参数执行前按 schema 校验（字段、类型）。HTTP 用依赖树里已有的 `reqwest`（rustls），不新加大依赖。
- 各家的差异（有的不支持流式工具调用、有的不收 `system` 角色）收在供应商表的少数开关里，不到处写 if。

### 凭证与钥匙串

- 之前的约定「Berth 不存 key」改成：**Claude 照旧不存**（`ant auth login` / 环境变量）；别家的 key 存在 daemon 那台机器的**系统钥匙串**里（macOS Keychain、Windows 凭据管理器、Linux Secret Service）。查找顺序：环境变量 → 钥匙串。
- 设置页粘贴 key → 经现有的 daemon 连接发给 daemon → daemon 写钥匙串；窗口以后只拿到「已设置 · 末 4 位」。可以删除。
- Linux 上没有 Secret Service（无桌面的服务器）：不落盘明文，提示改用环境变量。
- 用哪个 Rust 库接钥匙串由实现决定，但要：许可证过 `deny.toml`；macOS 不引入 C 构建依赖；Linux 上没有 D-Bus 时不崩、给出提示。

### daemon 新请求（远程窗口也对）

- `AiStatus`：返回供应商目录里每一家在 daemon 那台机器上的状态：agent 命令行装没装、版本；API 有没有凭证（来源：登录 / 环境变量 / 钥匙串，不含 key 本身）；本机模型服务在不在。结果缓存，设置页打开时刷新一次、点「刷新」再查。
- `AiSetKey` / `AiDeleteKey`：写 / 删钥匙串。
- `AiModels`：拉某家的模型列表（免费接口）。
- `AiTest`：测试连接：同样只调列模型接口，成功 / 失败（人话：key 不对、网络不通、额度不足……）。
- 按现有规矩：term-proto 加新的 oneof 成员（不改旧的 golden 样本，加新样本）、更新 schema 基线、`berth` 也能用（`berth ai status|models|test|key set|key rm`，`key set` 从 stdin 读，不放参数里）。

### 设置页交互

- 页面名「AI」，放在设置导航里现在「Agent」的位置（替换它）。
- 布局（两栏，低对比、区域几乎无缝，跟现有设置页一致）：

```
AI
┌ 供应商 ─────────────────┐ ┌ OpenAI ─────────────────────────────┐
│ 搜索…                   │ │ ◆ OpenAI            模型 API         │
│ 模型 API                │ │ Key  ········ 3f9a   [更换] [删除]   │
│  ◆ Claude       已登录 ● │ │ 接口 https://api.openai.com/v1 [改] │
│  ◆ OpenAI       已设置 ● │ │ 默认模型 [ 选择… ▾ ]  [测试连接]     │
│  ◆ DeepSeek     缺 key ○ │ │ ✓ 连接正常 · 42 个模型               │
│  ◆ Ollama       本机 ●   │ └─────────────────────────────────────┘
│ agent 命令行            │
│  ◆ Claude Code  2.1  ●   │ 用途
│  ◆ Codex        未装 ○   │  Chat        [◆ Claude · opus-5-6 ▾]
│  …                      │  issue 开工   [◆ Claude Code ▾]
└─────────────────────────┘  # 写命令    [◆ Codex ▾]
                             一题多做     [◆Claude Code ✓][◆Codex ✓][◆Aider]
                             起名         [◆ Claude · haiku… ▾]
```

- 列表：分「模型 API」「agent 命令行」两组；状态点（可用 / 需要设置 / 未装）；能用的排前面；顶上可搜。
- 详情：
  - 模型 API：登录方式（Claude 显示 `ant auth login` 的命令和复制按钮；其余是 key 输入框，粘贴后失焦即保存，显示末 4 位）、接口地址（默认收起）、默认模型下拉（实时拉取 + 可手填）、effort（支持的才显示）、测试连接（转圈 → 结果一行）。
  - agent 命令行：版本、路径、能否进 Chat、怎么安装 / 登录（命令 + 复制，不替用户执行）、额外参数（高级，收起）。
- 用途：每项一个带图标的下拉，只列能用的（不能用的灰着、悬停说为什么）；一题多做是多选的图标胶囊。
- 选了就生效（写 `config.toml` 对应字段），不要「保存」按钮；现有的「原始命令」文本框放进每项的「高级」里，照旧能手写任意命令。
- 每个交互带现有风格的滑动 / 淡入动效（展开详情、状态变化、测试结果出现）。
- 远程窗口：状态、模型、测试全部来自 daemon；标题旁注明「在 <主机> 上」。

### 图标

- 品牌图标只用来标明是哪一家。每家从它**官方的品牌 / 媒体资料**取，登记出处和使用条款（文件放 `crates/berth-shell/icons/brands/`，旁边一份 `SOURCES.md`：出处 URL、条款摘要、取用日期）。
- 条款不允许、或查不清的：用现在的带色首字母方块（沿用 `agent_tile` 的做法），不用第三方汇编的图标包代替官方来源。
- 渲染：现有图标是单色描边路径；品牌图标是彩色填充的，需要画布支持填充路径（多色）。生成脚本扩展 `gen-icons.py` 或另写一个，产物照旧是生成的 Rust 常量。
- 同一套用在：设置页、侧栏 pane 行（替换首字母方块）、Chat 标题、用途下拉。

## 配置的形状

- 现有字段保留、含义不变（老配置照样能用）：`[chat] agent`、`[issue] agent`、`[terminal] ai_agent`、`[try] agents`、`[naming] command`。
- 新增 `[ai]` 段：每个 API 供应商的 base URL 覆盖、默认模型、effort；自定义供应商列表。设置页的「用途」选了某个供应商时，往原来的字段里写对应命令（比如 `berth acp-api --provider openai --model …`），这样 daemon 与命令行都不用懂新的间接层。

## 测试要求

- 全部离线：Anthropic 走 SDK 的模拟服务器；OpenAI 兼容走本地假服务器（测试里起）。不发真实请求。
- 覆盖：OpenAI 兼容流式工具调用（参数分片累积、多个调用、截断时配对）；各家开关；钥匙串读写（用临时 / 测试后端，不碰用户的钥匙串）；`AiStatus` 不泄露 key；`berth ai key set` 不接受参数里的 key；设置页写回的字段；图标表每一项都有图标或首字母方块。
- 现有 `acp_claude` 的测试全部保留并通过。

## 留给实现决定的

- 钥匙串库的选择（满足上面的约束）。
- 各家 CLI 的可执行名、ACP 启动方式、版本参数，各家 API 的 base URL 和环境变量名：按官方文档核对。
- 画布填充路径的具体实现；品牌图标的尺寸细节。
- 状态缓存多久、检测超时。
- 设置页控件的具体拆法（沿用现有 nsh 表单控件能做到的就用现有的）。
