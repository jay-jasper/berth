# AI 设置页与多供应商 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 设置里的「Agent」页换成「AI」页：agent 命令行与模型 API 两类供应商列全、带图标、能检测状态 / 存 key / 拉模型 / 测连接；内置 API agent 支持 Claude（官方 SDK）和所有 OpenAI 兼容供应商。

**Architecture:** 供应商目录放 `berth-client::ai`（app、cli、daemon 共用）。检测、钥匙串、HTTP 都在 `berth` 可执行文件里（`berth ai …`）；daemon 只加一个 `AiRequest`，在自己那台机器上跑 `berth ai <op> --json` 转回结果（远程窗口也对，berthd 不引入 HTTP 依赖）。内置 agent `acp_claude.rs` 拆成 `acp_api/`：共用的 ACP/工具/循环 + `Backend` 枚举（Anthropic、OpenAI 兼容）。

**Tech Stack:** Rust；`anthropic` 0.5.0（已有）；`reqwest`（已在依赖树，rustls-no-provider）；`keyring` 4.x（钥匙串，实现时核对许可证与平台特性）；nsh 表单 + Painter `fill_svg`。

**Spec:** `docs/superpowers/specs/2027-01-01-ai-settings-and-providers-design.md`

## Global Constraints

- key 不进 `config.toml`、日志、`berth doctor`、任何 JSON 输出、任何发往窗口的响应；窗口只见「来源 + 末 4 位」。
- `berth ai key set` 只从 stdin 读 key，不接受命令行参数里的 key。
- 测试不发真实请求：Anthropic 用 SDK `test-util` 的 `MockHttpClient`；OpenAI 兼容用测试里起的本地假服务器；钥匙串用内存后端。
- 「测试连接」只调列模型接口（免费）。
- Claude 默认模型 `claude-opus-5-6`；界面提醒「需要组织开 30 天数据保留，零数据保留改 `claude-opus-5-5`」。其余家无默认模型。
- 新依赖许可证必须在 `deny.toml` 的 allow 里；macOS 不引入 C 构建依赖；Linux 无 D-Bus 时不崩、给提示、不落盘明文。
- 老配置字段 `[chat] agent`、`[issue] agent`、`[terminal] ai_agent`、`[try] agents`、`[naming] command` 含义不变。
- 品牌图标只从各家官方品牌 / 媒体资料取，登记在 `crates/berth-shell/icons/brands/SOURCES.md`；条款查不清的用带色首字母方块。
- 各家 CLI 可执行名 / ACP 参数 / 版本参数、各家 API base URL / 环境变量名：按官方文档核对后写表，核对来源写进目录代码的注释。
- 所有用户可见文字走 `tr!` / `t!`，`en.toml` / `en-cli.toml` 补英文；新 clap 帮助文本补 `en-cli.toml`；`BERTH_UPDATE_DOCS=1` 重生成 CLI 参考。
- 提交用 `ship.sh`（fmt + clippy + 隐私检查）；每个交互带滑动 / 淡入动效；低对比、区域几乎无缝。

## Review Focus

1. 用户在「接口地址」里填了带尾斜杠或带 `/v1` 的 URL：拼接 `/models`、`/chat/completions` 不能出现 `//` 或 `/v1/v1`。→ Task 5 `base_url_joins_cleanly`。
2. OpenAI 兼容流里工具参数分多片到达、多个工具调用交错（`index` 区分）、或 `finish_reason: length` 截断半个调用：只在 `tool_calls` 时执行，截断的调用配错误结果。→ Task 4。
3. 某家 CLI `--version` 卡住或不存在：状态检测必须有超时，一家卡住不拖住整页。→ Task 1 `detect_times_out`。
4. 远程窗口打开 AI 页：状态来自 daemon 那台机器，不是窗口本机。→ Task 6 集成测试用 daemon 环境里的假 PATH。
5. 粘贴 key 时带了换行 / 空格：存之前去掉首尾空白；空串视为删除。→ Task 2 `set_trims_and_empty_deletes`。

---

### Task 1: 供应商目录 `berth_client::ai`

**Files:**
- Create: `crates/berth-client/src/ai/mod.rs`, `crates/berth-client/src/ai/catalog.rs`, `crates/berth-client/src/ai/detect.rs`
- Modify: `crates/berth-client/src/lib.rs`（`pub mod ai;`）、`crates/berthd/src/acp.rs`（`acp_kind` 改查目录）

**Interfaces:**
- Produces:
  - `pub enum Class { Agent, Api }`
  - `pub enum Wire { Anthropic, AnthropicPlatform(&'static str), OpenAi }`（`AnthropicPlatform("bedrock"|"vertex"|"foundry")`）
  - `pub struct Provider { pub id: &'static str, pub name: &'static str, pub class: Class, pub exe: &'static [&'static str], pub version_args: &'static [&'static str], pub acp: Option<&'static [&'static str]>, pub wire: Option<Wire>, pub base_url: &'static str, pub env: &'static [&'static str], pub local: bool, pub login_hint: &'static str, pub docs: &'static str, pub tile: (u32, char) }`
  - `pub fn providers() -> &'static [Provider]`、`pub fn find(id: &str) -> Option<&'static Provider>`、`pub fn of_argv(argv: &[String]) -> Option<&'static Provider>`（认 `npx …claude-code-acp`、`codex-acp` 等包装）
  - `pub struct AgentStatus { pub id: String, pub path: Option<String>, pub version: Option<String> }`；`pub fn detect_agents(timeout: Duration) -> Vec<AgentStatus>`（并行，每家超时）
- 目录内容：spec 里列的 13 个 agent 命令行 + Claude、Claude on Bedrock/Vertex/Foundry、OpenAI、Google Gemini、DeepSeek、Moonshot、阿里云百炼、智谱、火山方舟、xAI、Mistral、Groq、OpenRouter、Ollama、LM Studio。

- [ ] **Step 1: 写失败的测试**（`catalog.rs` 内 `#[cfg(test)]`）
  - `ids_are_unique_and_lowercase`：所有 id 唯一、`[a-z0-9-]+`。
  - `every_agent_has_an_exe_and_every_api_a_wire`：`Class::Agent` 的 `exe` 非空；`Class::Api` 的 `wire.is_some()`，OpenAi 线路的 `base_url` 以 `https://` 或 `http://127.0.0.1` / `http://localhost` 开头，非 local 的 `env` 非空。
  - `argv_is_recognised_through_wrappers`：`of_argv(["npx","@zed-industries/claude-code-acp"]).id == "claude-code"`，`of_argv(["/usr/local/bin/codex-acp"]).id == "codex"`，`of_argv(["gemini","--experimental-acp"]).id == "gemini-cli"`，`of_argv(["vim"]) == None`。
  - `detect.rs`：`detect_times_out`：PATH 指向临时目录，里面一个 `sleep 30` 的假 `claude`（unix 下测），`detect_agents(Duration::from_millis(300))` 在 2 秒内返回，`claude-code` 有 `path`、`version == None`；`detect_reads_versions`：假 `codex` 输出 `codex-cli 1.2.3`，`version == Some("1.2.3")`。
- [ ] **Step 2:** `cargo test -q -p berth-client ai::` → FAIL（模块不存在）
- [ ] **Step 3:** 实现目录（逐家核对官方文档，注释写来源）与 `detect_agents`（线程 + `wait_timeout` 式轮询；版本取输出里第一个 `\d+(\.\d+)+`）。`acp.rs::acp_kind` 改成 `berth_client::ai::of_argv(argv).and_then(|p| match p.id { "claude-code" => Some("claude"), "codex" => Some("codex"), _ => None })`，保持现有测试期望。
- [ ] **Step 4:** `cargo test -q -p berth-client ai:: && cargo test -q -p berthd acp_kind` → PASS
- [ ] **Step 5:** `ship.sh "feat(client): AI 供应商目录（agent 命令行 + 模型 API）与命令行检测"`

### Task 2: 钥匙串 `berth_client::ai::keys`

**Files:**
- Create: `crates/berth-client/src/ai/keys.rs`
- Modify: `crates/berth-client/Cargo.toml`、`deny.toml`（如需）

**Interfaces:**
- Produces:
  - `pub enum Source { Login, Env(&'static str), Keychain, None }`
  - `pub trait Store: Send + Sync { fn get(&self, id: &str) -> Result<Option<String>, String>; fn set(&self, id: &str, key: &str) -> Result<(), String>; fn delete(&self, id: &str) -> Result<(), String>; }`
  - `pub struct SystemStore;`（keyring，service 名 `"berth"`，account = provider id）、`pub struct MemoryStore(Mutex<HashMap<String,String>>)`（测试用，`pub`）
  - `pub fn resolve(p: &Provider, store: &dyn Store, env: &dyn Fn(&str) -> Option<String>) -> (Source, Option<String>)`（顺序：env → 钥匙串；Claude 另有 Login 由调用方判断）
  - `pub fn set_key(store: &dyn Store, id: &str, raw: &str) -> Result<(), String>`（trim；空 = delete）
  - `pub fn last4(key: &str) -> String`

- [ ] **Step 1: 测试**：`set_trims_and_empty_deletes`（`set_key(m,"openai"," sk-abc123\n")` 后 `get == "sk-abc123"`；`set_key(m,"openai","  ")` 后 `get == None`）；`env_wins_over_keychain`（env `OPENAI_API_KEY=e`、store 里 `k` → `(Env("OPENAI_API_KEY"), Some("e"))`）；`blank_env_counts_as_unset`；`last4_hides_short_keys`（`last4("sk-12345678") == "5678"`；长度 < 8 的返回 `""`，不泄露大半个 key）。
- [ ] **Step 2:** 跑 → FAIL
- [ ] **Step 3:** 实现；`SystemStore` 用 keyring（macOS Keychain、Windows 凭据管理器、Linux Secret Service）；Linux 拿不到后端时 `set` 返回 `Err(tr!("这台机器没有钥匙串服务，请改用环境变量 {env}"))`。加依赖后本地核对许可证（`cargo metadata` 过一遍新包 license 对照 deny allow 表）。
- [ ] **Step 4:** PASS
- [ ] **Step 5:** `ship.sh "feat(client): AI key 存系统钥匙串（环境变量优先，空串即删除）"`

### Task 3: 内置 agent 拆成 `acp_api`（Anthropic 后端，行为不变）

**Files:**
- Create: `crates/berth-cli/src/acp_api/mod.rs`（ACP 线路、会话、取消、工具、循环）、`crates/berth-cli/src/acp_api/anthropic.rs`
- Delete: `crates/berth-cli/src/acp_claude.rs`（内容迁走）
- Modify: `crates/berth-cli/src/cli.rs`、`commands.rs`、`main.rs`、`chat.rs`

**Interfaces:**
- Produces（`acp_api/mod.rs`）：
  - `pub struct ToolCall { pub id: String, pub name: String, pub input: Value }`
  - `pub struct ToolResult { pub id: String, pub text: String, pub is_error: bool }`
  - `pub enum Stop { ToolUse, Pause, End, MaxTokens, Refusal, Other(String) }`
  - `pub struct Step { pub stop: Stop, pub calls: Vec<ToolCall>, pub usage: (i64, i64, i64) }`
  - `pub enum Backend { Anthropic(anthropic::Model), OpenAi(openai::Model) }`，方法：`async fn step(&mut self, wire: &Wire, sid: &str, cancel: &Cancel) -> Result<Option<Step>, String>`（`None` = 流中取消）、`fn push_user(&mut self, text: String)`、`fn push_results(&mut self, r: Vec<ToolResult>)`
  - `pub struct Options { pub provider: String, pub model: Option<String>, pub effort: String, pub base_url: Option<String> }`
  - CLI：`berth acp-api --provider <id> [--model] [--effort] [--base-url]`；`berth acp-claude [--model] [--effort]` 保留为别名（`provider = "claude"`）。
  - `chat new --api`：若 `[chat] agent` 以 `berth acp-api` 开头就用它，否则 `berth acp-api --provider claude`；标题 `"<供应商名> (API)"`。
- 循环里的截断配对、取消、出错回 JSON-RPC 错误全部迁到 `mod.rs`，对 `Step` 操作；Anthropic 的历史、流式、`fallbacks`、缓存、压缩留在 `anthropic.rs`。

- [ ] **Step 1:** 把 `acp_claude.rs` 现有 9 个测试原样搬进新模块（改调用为 `Backend::Anthropic`），另加 `acp_claude_alias_means_claude`（解析 `berth acp-claude --effort high` 得 `Options { provider: "claude", effort: "high", .. }`）。
- [ ] **Step 2:** 跑 → 编译失败
- [ ] **Step 3:** 迁移实现。
- [ ] **Step 4:** `cargo test -q -p berth-cli --bin berth acp_api && cargo test -q -p berth-cli --test chat_api` → 全 PASS（9 + 1 + 集成）
- [ ] **Step 5:** `ship.sh "refactor(cli): 内置 agent 拆成 acp_api（共用循环 + Anthropic 后端），acp-claude 留作别名"`

### Task 4: OpenAI 兼容后端

**Files:**
- Create: `crates/berth-cli/src/acp_api/openai.rs`
- Modify: `crates/berth-cli/Cargo.toml`（`reqwest` 直接依赖，`default-features = false, features = ["rustls-no-provider","stream","json"]`，版本对齐锁文件里的 0.13）

**Interfaces:**
- Consumes: Task 3 的 `Step/ToolCall/ToolResult/Stop`，Task 1 的 `Provider`，Task 2 的 `resolve`
- Produces: `pub struct Model { base: String, key: Option<String>, model: String, history: Vec<Value>, quirks: Quirks }`、`pub fn join(base: &str, path: &str) -> String`、`pub struct Quirks { pub system_as_user: bool, pub no_stream_tools: bool }`（开关进目录的 `Provider`）
- 请求：`POST {base}/chat/completions`，`stream: true`、`stream_options.include_usage: true`、`tools`（function，同一套 schema）、`tool_choice: "auto"`；`Authorization: Bearer <key>`（local 无 key 不带）。
- 流解析：SSE `data:` 行，`[DONE]` 结束；`choices[0].delta.content` → 说话；`delta.reasoning_content`（有的家）→ 想法；`delta.tool_calls[i]` 按 `index` 累积 `id`/`function.name`/`function.arguments`；`finish_reason` → `tool_calls`=ToolUse、`stop`=End、`length`=MaxTokens、`content_filter`=Refusal。
- 历史：assistant 消息带 `tool_calls` 原样追加；结果追加为 `{"role":"tool","tool_call_id":…,"content":…}`。

- [ ] **Step 1: 测试**（测试里 `std::net::TcpListener` 起一个假服务器，手写 HTTP/1.1 + SSE 回复，记录请求体）：
  - `streamed_tool_call_arguments_are_joined`：两片 `{"path":` + `"."}` 拼成 `{"path":"."}`，跑 `list_files`，第二次请求里有 `role:"tool"` 且 `tool_call_id` 对上。
  - `two_interleaved_calls_keep_their_own_arguments`（index 0 / 1 交错）。
  - `length_cut_call_gets_an_error_result`：`finish_reason:"length"` → 不执行，历史最后是 `role:"tool"` 的错误结果。
  - `base_url_joins_cleanly`：`join("https://x/v1/","/models") == "https://x/v1/models"`，`join("https://x/v1","chat/completions") == "https://x/v1/chat/completions"`。
  - `no_key_sends_no_authorization_header`（local 供应商）。
  - `usage_is_reported`：最后一帧 `usage.prompt_tokens/completion_tokens` 进 `Step.usage`。
- [ ] **Step 2:** 跑 → FAIL
- [ ] **Step 3:** 实现；工具参数 JSON 解析失败 → `INVALID_JSON` 错误结果；按 schema 校验必填字段与类型（复用 Task 3 的 `arg()`）。
- [ ] **Step 4:** PASS
- [ ] **Step 5:** `ship.sh "feat(cli): 内置 agent 支持 OpenAI 兼容供应商（流式工具调用）"`

### Task 5: `berth ai` 命令

**Files:**
- Create: `crates/berth-cli/src/ai.rs`
- Modify: `cli.rs`、`commands.rs`、`main.rs`、`crates/berth-i18n/en-cli.toml`、`en.toml`

**Interfaces:**
- Consumes: Task 1、2、4（`join`）
- Produces（JSON，一行）：
  - `berth ai status --json` → `{"providers":[{"id","class","ok":bool,"path"?,"version"?,"source"?:"login|env:NAME|keychain","last4"?,"local_up"?:bool}]}`
  - `berth ai models <id> --json` → `{"models":["…"]}`（OpenAI 兼容：`GET {base}/models` 的 `data[].id`；Claude：SDK `models().list()`）
  - `berth ai test <id> --json` → `{"ok":bool,"models":N,"error"?:"人话"}`
  - `berth ai key set <id>`（stdin 一行）/ `berth ai key rm <id>` → `{"ok":true,"last4":"…"}`
- Claude 的 `source: "login"`：SDK 能从 `ant` 配置目录找到活动凭证时（实现时按 SDK `credentials::profiles` 的公开接口判断，不读凭证内容）。

- [ ] **Step 1: 测试**（`crates/berth-cli/tests/ai_cli.rs`，用 `BERTH_AI_MEMORY_STORE=1` 让 CLI 用内存 / 临时文件后端——见 Step 3）：
  - `status_never_prints_a_key`：`key set openai` 写入 `sk-secret-value-1234` 后，`status --json` 输出不含 `secret`，含 `"last4":"1234"`。
  - `key_set_refuses_argument_keys`：`berth ai key set openai sk-xxx` 退出码非 0。
  - `models_and_test_use_the_list_endpoint`：本地假服务器 + `--base-url`，`models` 返回假服务器给的两个 id；`test` 得 `{"ok":true,"models":2}`；假服务器只收到 `GET /v1/models`。
  - `test_reports_a_bad_key_in_words`：假服务器回 401 → `ok:false`，`error` 含 `key`（中英文任一）。
- [ ] **Step 2:** 跑 → FAIL
- [ ] **Step 3:** 实现；`BERTH_AI_MEMORY_STORE` 仅测试用：值为目录时用该目录下的 0600 文件后端（进程间共享），文档不写。
- [ ] **Step 4:** PASS；`BERTH_UPDATE_DOCS=1 cargo test -q -p berth-cli --test cli_reference`
- [ ] **Step 5:** `ship.sh "feat(cli): berth ai——供应商状态、模型列表、测试连接、key 存取"`

### Task 6: daemon `AiRequest`（远程窗口也对）

**Files:**
- Modify: `crates/term-proto/src/msg.rs`（`request::Req::Ai(AiRequest)` / `response::Resp::Ai(AiResponse)`，新 tag）、`crates/term-proto/src/samples.rs`（新样本，不改旧的）、schema 基线（`BERTH_UPDATE_SCHEMA=1`）、`crates/berthd/src/request_dispatch.rs`、`crates/berth-client`（调用助手）
- Test: `crates/berth-cli/tests/ai_daemon.rs`

**Interfaces:**
- Produces:
  - `AiRequest { op: i32 /* AiOp: Status=0, Models=1, Test=2, KeySet=3, KeyRm=4 */, provider: String, secret: String /* 仅 KeySet */, base_url: String }`
  - `AiResponse { json: String }`
  - daemon：`Continue` 线程里跑 `locate_cli()` + `["ai", op, provider, "--json"]`，`secret` 走子进程 stdin；超时 20 s；失败回 `Reason::Invalid` 带 stderr 最后一行。`secret` 不进日志、不进 `Stats`/调试输出。
  - `berth_client::ai::request(c: &mut Client, req: AiRequest) -> Result<Value, ClientError>`

- [ ] **Step 1: 测试** `status_comes_from_the_daemons_machine`：daemon 环境 `PATH` = 临时目录（里面假 `codex` 输出 `codex-cli 9.9.9`）+ `BERTH_AI_MEMORY_STORE`，测试进程自己的 PATH 不含它；经 daemon 的 `AiRequest{Status}` 得到 `codex` 的 `version == "9.9.9"`。`key_set_through_the_daemon_is_not_echoed`：`KeySet` 回的 json 不含 secret。
- [ ] **Step 2:** FAIL
- [ ] **Step 3:** 实现；加 golden 样本；更新 schema 基线。
- [ ] **Step 4:** `cargo test -q -p term-proto && cargo test -q -p berth-cli --test ai_daemon` PASS
- [ ] **Step 5:** `ship.sh "feat(berthd): AiRequest——在 daemon 那台机器上查供应商、拉模型、测连接、存 key"`

### Task 7: 配置 `[ai]` 段与「用途」写回

**Files:**
- Modify: `crates/berth-client/src/config.rs`

**Interfaces:**
- Produces: `pub struct AiProviderConfig { pub base_url: Option<String>, pub model: Option<String>, pub effort: Option<String> }`；`Config.ai: BTreeMap<String, AiProviderConfig>`；`Config.ai_custom: Vec<CustomProvider { id, name, base_url }>`；`pub fn api_command(id: &str, cfg: &AiProviderConfig) -> Vec<String>`（→ `["berth","acp-api","--provider",id, "--model",m?, "--effort",e?, "--base-url",u?]`，缺的不写）
- TOML 形状：`[ai.openai] base_url = "…" model = "…"`；`[[ai.custom]] id = "…" name = "…" base_url = "…"`。

- [ ] **Step 1: 测试**：`ai_section_round_trips`；`api_command_skips_missing_fields`（只有 model 时 `["berth","acp-api","--provider","openai","--model","gpt-x"]`）；`old_configs_still_parse`（没有 `[ai]` 的旧样例不报警告）；`unknown_ai_keys_warn`。
- [ ] **Step 2:** FAIL
- [ ] **Step 3:** 实现（照 config.rs 现有的解析 / 警告写法）。
- [ ] **Step 4:** PASS
- [ ] **Step 5:** `ship.sh "feat(config): [ai] 段（接口地址、默认模型、effort、自定义供应商）"`

### Task 8: 品牌图标

**Files:**
- Create: `crates/berth-shell/icons/brands/*.svg`、`crates/berth-shell/icons/brands/SOURCES.md`、`scripts/gen-brand-icons.py`、`crates/berth-shell/src/nsh/brand_paths.rs`（生成）、`crates/berth-shell/src/nsh/brand.rs`
- Modify: `crates/berth-shell/src/nsh/sidebar_view.rs`（`agent_tile` 处改用 `brand::mark`）、`crates/berth-shell/src/nsh/mod.rs`

**Interfaces:**
- Produces: `pub fn mark(id: &str, size: f32) -> AnyElement`（有品牌路径：彩色 `fill_svg` 多层；没有：圆角方块 + 首字母，颜色用目录的 `tile`）；生成物 `BRANDS: &[(&str /*id*/, &[(u32 /*rgb*/, &str /*path*/)])]`。
- 取用规则：只用各家官方品牌页 / 媒体资料包；`SOURCES.md` 每行：id、官方 URL、条款要点（是否允许用于标明兼容 / 集成）、取用日期；条款不允许或查不到 → 不放 SVG，走首字母方块。网络取用在实现时做（需要联网的步骤由主会话做，不交给子代理）。

- [ ] **Step 1: 测试**：`every_catalog_provider_has_a_mark`（遍历 `providers()`，`mark` 不 panic，且 `BRANDS` 里的 id 都在目录里）；`sources_cover_every_brand_file`（`SOURCES.md` 里每个 SVG 文件名都有一行，反之亦然——测试读文件）。
- [ ] **Step 2:** FAIL
- [ ] **Step 3:** 取图标 + 登记、写生成脚本（解析 SVG 的 `path d` 与 `fill`，viewBox 归一到 24）、`brand.rs`、侧栏替换。
- [ ] **Step 4:** `cargo test -q -p berth-shell brand` PASS
- [ ] **Step 5:** `ship.sh "feat(shell): 供应商品牌图标（官方来源登记；查不清的用首字母方块），侧栏 agent 行换上"`

### Task 9: AI 设置页（模型 + 表单项）

**Files:**
- Create: `crates/berth-app/src/ai_page.rs`（纯函数：状态 + 配置 → 表单项）
- Modify: `crates/berth-shell/src/form.rs`（新表单项）、`crates/berth-shell/src/nsh/mod.rs`（渲染 + 动效）、`crates/berth-app/src/settings_pages.rs`（`"agents"` 页换成 `"ai"`，标题 `tr!("AI")`）、`crates/berth-app/src/app.rs`（打开页时发 `AiRequest{Status}`，结果回填；动作处理）、`en.toml`

**Interfaces:**
- Consumes: Task 1 目录、Task 6 `berth_client::ai::request`、Task 7 `api_command` 与 `[ai]`、Task 8 `brand::mark`
- Produces:
  - 新 `Item` 变体：
    - `ProviderList { selected: String, filter: String, rows: Vec<ProviderRow> }`，`ProviderRow { id, name, group: String, status: RowStatus /* Ok, Setup, Missing */, note: String }`；点行的动作 `ai-pick:<id>`。
    - `Brand { id: String, size: f32 }`（详情标题、下拉项前的图标）。
    - `IconSelect { key, options: Vec<(value, label, brand_id)>, selected }`；`IconChips { key, options: Vec<(value,label,brand_id,on)> }`（一题多做多选）。
    - `Secret { key, last4: String }`（输入框；失焦 / 回车提交动作 `ai-key:<id>`；清空提交 = 删除）。
  - `pub fn page(status: &Value /* berth ai status 的 JSON */, cfg: &Config, selected: &str, filter: &str, test: Option<&Value>, host: Option<&str>) -> Vec<Item>`
  - 动作：`ai-pick:<id>`、`ai-key:<id>`、`ai-model:<id>`（选模型，写 `[ai.<id>] model`，并在「用途」引用它时重写对应命令字段）、`ai-test:<id>`、`ai-refresh`、用途各字段照现有 `form_submit` 写回（Chat → `[chat] agent` 等）；「高级」里保留原始命令文本框。
- 行为：能用的排前；用途下拉只列能用的（不能用的灰、`note` 作悬停说明）；远程窗口标题旁「在 <host> 上」；Claude 详情显示 `ant auth login` 命令与复制按钮、模型下拉默认 `claude-opus-5-6` 及 30 天保留提醒；effort 只对 `Wire::Anthropic*` 显示。
- 动效：详情切换滑入、测试结果淡入、状态点变化淡变（沿用现有 `transition_all().duration()` 写法）。

- [ ] **Step 1: 测试**（`ai_page.rs` 单元测试，喂假 status JSON）：
  - `usable_providers_sort_first`。
  - `usage_dropdowns_only_offer_usable_ones`（未装的 `codex` 不在 Chat 选项里可选——在选项里但带 disabled 标记，按实现选的表示断言）。
  - `claude_detail_shows_login_and_retention_note`（含 `ant auth login` 与 `claude-opus-5-5` 字样）。
  - `effort_only_for_anthropic`（openai 详情里没有 effort 项）。
  - `secret_row_shows_only_last4`（status 里 `last4:"1234"` → `Secret{last4:"1234"}`，页面所有文字里没有其他 key 字符）。
  - `remote_window_names_the_host`。
  - `picking_a_chat_api_writes_the_agent_command`（动作处理函数：选 Chat = openai + 模型 gpt-x → 写 `[chat] agent = ["berth","acp-api","--provider","openai","--model","gpt-x"]`）。
- [ ] **Step 2:** FAIL
- [ ] **Step 3:** 实现页面函数、表单项、渲染与动效、app 里的请求 / 回填 / 动作。
- [ ] **Step 4:** `cargo test -q -p berth-app ai_page && cargo test -q -p berth-shell form` PASS；`cargo build -q -p berth-app`（不在本地跑 `--smoke`，交给 CI）
- [ ] **Step 5:** `ship.sh "feat(app): 设置里的 AI 页——供应商列表带图标与状态、详情（key / 模型 / 测试连接）、用途一处选"`

### Task 10: 文档与收尾

**Files:**
- Modify: `docs/user/zh/README.md`、`docs/user/en/README.md`（「内置的 Claude（API）agent」一节改写成「AI 设置与供应商」：两类供应商、key 存哪、远程、测试连接免费、图标来源说明）

- [ ] **Step 1:** 改文档；`cargo test -q -p berth-i18n`；全量 `cargo test -q --workspace --no-fail-fast`。
- [ ] **Step 2:** `ship.sh "docs: AI 设置与供应商"`；`gh workflow run ci --ref main -R jay-jasper/berth`，看结果。
