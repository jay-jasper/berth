//! `berth acp-claude`：内置的 Claude API harness，做成一个 ACP agent（stdio 上的 JSON-RPC，一行一条）。
//! Berth 的 Chat pane 把它当作普通的 ACP agent 起（`berth chat new --api`）：卡片、Feed 批准、目录限制、
//! 可见的终端都由 Berth 那一侧照旧处理。它跑在 daemon 那台机器上，远程窗口也能用；别的 ACP 客户端也能用它。
//!
//! 里面用 Anthropic 官方 Rust SDK 调 Messages API，自己跑工具循环：
//! - 读文件、写文件、跑命令走 ACP 向客户端要（`fs/read_text_file`、`fs/write_text_file`、`terminal/*`）——
//!   写文件、开终端由 Berth 拦下问用户；列目录、搜文字在本进程里只读地做（限在会话目录里）。
//! - 流式；自适应思考（界面显示摘要）；拒答时服务端兜底换模型；提示缓存；对话只追加、不改写。
//! - 凭证照 SDK 的默认查找：`ANTHROPIC_API_KEY`，或 `ant auth login` 登录过的。

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anthropic::Client;
use anthropic::types::beta::messages::{
    BetaCacheControl, BetaCacheControlEphemeral, BetaContentBlock, BetaContentBlockDelta,
    BetaContextManagementConfig, BetaContextManagementConfigEdit, BetaFallbacksParam,
    BetaMessageParam, BetaMessageStreamEvent, BetaStopReason, BetaThinkingConfigAdaptive,
    BetaThinkingDisplayMode, BetaTool, BetaToolInputSchema, BetaToolResultBlockParam,
    BetaToolUseBlock, MessageCreateParams,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::commands::Fail;

/// 一轮里最多调几次模型（防着停不下来）。
const MAX_STEPS: usize = 60;
/// 交给模型的工具输出最多多少字节（取末尾）。
const MAX_TOOL_OUTPUT: usize = 24 * 1024;

/// 命令行参数：模型、effort。
pub struct Options {
    pub model: String,
    pub effort: String,
}

/// 往客户端写的一侧：一行一条；向客户端发的请求按编号等回复。
struct Wire {
    out: Mutex<Box<dyn Write + Send>>,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
}

impl Wire {
    fn send(&self, v: &Value) {
        let mut out = self.out.lock().expect("stdout lock");
        let _ = writeln!(out, "{v}");
        let _ = out.flush();
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn respond(&self, id: &Value, result: Result<Value, String>) {
        match result {
            Ok(r) => self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": r })),
            Err(e) => self.send(&json!({ "jsonrpc": "2.0", "id": id,
                "error": { "code": -32603, "message": e } })),
        }
    }

    /// 向客户端发一个请求，等它回复。
    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().expect("wait lock").insert(id, tx);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        rx.await
            .unwrap_or_else(|_| Err("the client went away".into()))
    }
}

/// 一个会话：目录、对话（只追加）。
struct Session {
    cwd: PathBuf,
    history: Vec<BetaMessageParam>,
}

/// 从客户端来的请求（交给主循环）。
enum Incoming {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Cancel(String),
}

pub fn run(opts: Options) -> Result<(), Fail> {
    // SDK 不带加密实现：和 daemon 一样用 ring（不用另外的构建工具）。
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let wire = Arc::new(Wire {
        out: Mutex::new(Box::new(std::io::stdout())),
        next: AtomicU64::new(1),
        waiting: Mutex::new(HashMap::new()),
    });
    let (tx, rx) = mpsc::unbounded_channel::<Incoming>();
    {
        let wire = wire.clone();
        std::thread::spawn(move || read_stdin(&wire, &tx));
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| Fail::new(e.to_string()))?;
    rt.block_on(serve(wire, rx, opts));
    Ok(())
}

/// 读标准输入：回复交给等着的调用，请求、通知交给主循环。
fn read_stdin(wire: &Wire, tx: &mpsc::UnboundedSender<Incoming>) {
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match (msg.get("method").and_then(Value::as_str), msg.get("id")) {
            (Some("session/cancel"), _) => {
                let s = msg["params"]["sessionId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let _ = tx.send(Incoming::Cancel(s));
            }
            (Some(m), Some(id)) => {
                let _ = tx.send(Incoming::Request {
                    id: id.clone(),
                    method: m.to_string(),
                    params: msg.get("params").cloned().unwrap_or(Value::Null),
                });
            }
            (Some(_), None) => {}
            (None, Some(id)) => {
                let Some(n) = id.as_u64() else { continue };
                if let Some(w) = wire.waiting.lock().expect("wait lock").remove(&n) {
                    let r = match msg.get("error") {
                        Some(e) => Err(e["message"].as_str().unwrap_or("error").to_string()),
                        None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = w.send(r);
                }
            }
            (None, None) => {}
        }
    }
    // 客户端关了：让等着的都结束。
    wire.waiting.lock().expect("wait lock").clear();
}

async fn serve(wire: Arc<Wire>, mut rx: mpsc::UnboundedReceiver<Incoming>, opts: Options) {
    let opts = Arc::new(opts);
    let sessions: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<Session>>>>> = Arc::default();
    let client: Arc<Option<Client>> = Arc::new(Client::from_env().ok());
    // 每个会话最近一轮的取消信号。
    let mut cancels: HashMap<String, Arc<Cancel>> = HashMap::new();
    while let Some(msg) = rx.recv().await {
        match msg {
            Incoming::Cancel(s) => {
                if let Some(c) = cancels.get(&s) {
                    c.cancel();
                }
            }
            Incoming::Request { id, method, params } => match method.as_str() {
                "initialize" => wire.respond(
                    &id,
                    Ok(json!({
                        "protocolVersion": 1,
                        "agentCapabilities": { "loadSession": false, "promptCapabilities": {} },
                        "authMethods": []
                    })),
                ),
                "session/new" => {
                    let cwd = PathBuf::from(params["cwd"].as_str().unwrap_or("."));
                    let sid = format!("s{}", wire.next.fetch_add(1, Ordering::Relaxed));
                    sessions.lock().expect("sessions").insert(
                        sid.clone(),
                        Arc::new(tokio::sync::Mutex::new(Session {
                            cwd,
                            history: Vec::new(),
                        })),
                    );
                    wire.respond(&id, Ok(json!({ "sessionId": sid })));
                }
                "session/prompt" => {
                    let sid = params["sessionId"].as_str().unwrap_or_default().to_string();
                    let Some(sess) = sessions.lock().expect("sessions").get(&sid).cloned() else {
                        wire.respond(&id, Err(format!("no session {sid}")));
                        continue;
                    };
                    let text = prompt_text(&params["prompt"]);
                    let cancel = Arc::new(Cancel::default());
                    cancels.insert(sid.clone(), cancel.clone());
                    let (wire, client, opts) = (wire.clone(), client.clone(), opts.clone());
                    tokio::spawn(async move {
                        let mut sess = sess.lock().await;
                        let r = match client.as_ref() {
                            Some(c) => turn(&wire, c, &opts, &sid, &mut sess, &cancel, text).await,
                            None => Err(no_credentials()),
                        };
                        match r {
                            Ok(stop) => wire.respond(&id, Ok(json!({ "stopReason": stop }))),
                            // 出错：Chat 里说清楚，这一轮按出错结束（不算做完）。
                            Err(e) => {
                                say(&wire, &sid, &format!("\n\n{e}"));
                                wire.respond(&id, Err(e));
                            }
                        }
                    });
                }
                other => wire.respond(&id, Err(format!("method not supported: {other}"))),
            },
        }
    }
}

/// 一轮的取消信号：`session/prompt` 一到就建好（不会丢掉早到的取消），下一轮换新的（不会留到下一轮）。
#[derive(Default)]
struct Cancel {
    set: AtomicBool,
    wake: tokio::sync::Notify,
}

impl Cancel {
    fn cancel(&self) {
        self.set.store(true, Ordering::Relaxed);
        self.wake.notify_waiters();
    }

    fn is_set(&self) -> bool {
        self.set.load(Ordering::Relaxed)
    }

    /// 等到被取消。
    async fn wait(&self) {
        loop {
            // 先登记再看标记：中间来的取消也叫得醒。
            let woken = self.wake.notified();
            if self.is_set() {
                return;
            }
            woken.await;
        }
    }
}

fn no_credentials() -> String {
    berth_i18n::tr!(
        "没有 Claude 凭证：在终端里运行 ant auth login（浏览器登录），或者给 daemon 设 ANTHROPIC_API_KEY，然后重开这个 Chat"
    )
    .to_string()
}

/// ACP 的提示（内容块数组）里的文字。
fn prompt_text(v: &Value) -> String {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| match b["type"].as_str() {
            Some("text") => b["text"].as_str().map(str::to_string),
            Some("resource_link") => b["uri"].as_str().map(|u| format!("[{u}]")),
            Some("resource") => b["resource"]["text"].as_str().map(str::to_string),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn update(wire: &Wire, sid: &str, u: Value) {
    wire.notify("session/update", json!({ "sessionId": sid, "update": u }));
}

fn say(wire: &Wire, sid: &str, text: &str) {
    update(
        wire,
        sid,
        json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } }),
    );
}

fn think(wire: &Wire, sid: &str, text: &str) {
    update(
        wire,
        sid,
        json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": text } }),
    );
}

fn system_prompt(cwd: &Path) -> String {
    format!(
        "You are a coding agent working inside Berth, a terminal workbench. The user's project is at {cwd}. \
Use the tools to look before you change things: read files, list directories, search. \
Writing a file or running a command asks the user for approval, so say in one sentence why before doing it. \
Commands run in a visible terminal pane; prefer short, non-interactive commands. \
Keep replies short and concrete; put code in fenced blocks.",
        cwd = cwd.display()
    )
}

/// 工具的定义（JSON Schema）。
fn tools() -> Vec<BetaTool> {
    let t = |name: &str, desc: &str, schema: Value| {
        BetaTool::new(
            name,
            BetaToolInputSchema::try_from(schema).expect("valid schema"),
        )
        .description(desc)
        .eager_input_streaming(true)
    };
    vec![
        t(
            "read_file",
            "Read a text file in the project. Optional line (1-based) and limit narrow it.",
            json!({ "type": "object", "properties": {
                "path": { "type": "string", "description": "Path relative to the project, or absolute" },
                "line": { "type": "integer", "minimum": 1 },
                "limit": { "type": "integer", "minimum": 1 }
            }, "required": ["path"], "additionalProperties": false }),
        ),
        t(
            "list_files",
            "List a directory in the project (directories end with /).",
            json!({ "type": "object", "properties": {
                "path": { "type": "string", "description": "Directory; default is the project root" }
            }, "additionalProperties": false }),
        ),
        t(
            "search",
            "Search the project's files for a regular expression; returns file:line:text matches.",
            json!({ "type": "object", "properties": {
                "pattern": { "type": "string" },
                "path": { "type": "string", "description": "Directory or file to search; default is the project root" }
            }, "required": ["pattern"], "additionalProperties": false }),
        ),
        t(
            "write_file",
            "Create or overwrite a file with the given content. Asks the user first.",
            json!({ "type": "object", "properties": {
                "path": { "type": "string" }, "content": { "type": "string" }
            }, "required": ["path", "content"], "additionalProperties": false }),
        ),
        t(
            "edit_file",
            "Replace one exact occurrence of old_text with new_text in a file. Fails if old_text is missing or appears more than once. Asks the user first.",
            json!({ "type": "object", "properties": {
                "path": { "type": "string" }, "old_text": { "type": "string" }, "new_text": { "type": "string" }
            }, "required": ["path", "old_text", "new_text"], "additionalProperties": false }),
        ),
        t(
            "run_command",
            "Run a shell command in the project directory, in a terminal pane the user can see. Waits for it to finish and returns the exit code and the end of the output. Asks the user first.",
            json!({ "type": "object", "properties": {
                "command": { "type": "string" }
            }, "required": ["command"], "additionalProperties": false }),
        ),
    ]
}

/// 一轮：问模型、跑工具，直到它答完（或取消、出错、到上限）。返回 ACP 的 stopReason。
async fn turn(
    wire: &Wire,
    client: &Client,
    opts: &Options,
    sid: &str,
    sess: &mut Session,
    cancel: &Cancel,
    text: String,
) -> Result<&'static str, String> {
    sess.history.push(BetaMessageParam::user(text));
    let mut used = (0i64, 0i64, 0i64);
    for _ in 0..MAX_STEPS {
        if cancel.is_set() {
            return Ok("cancelled");
        }
        let mut params = MessageCreateParams::new(opts.model.clone(), sess.history.clone(), 64000)
            .system(system_prompt(&sess.cwd))
            .thinking(
                BetaThinkingConfigAdaptive::new().display(BetaThinkingDisplayMode::Summarized),
            )
            .add_beta("server-side-fallback-2026-07-01")
            .fallbacks(BetaFallbacksParam::Default)
            // 提示缓存：对话只追加，前面的每次都能读缓存。
            .cache_control(BetaCacheControl::Ephemeral(BetaCacheControlEphemeral::new()))
            // 聊得很长：服务端把早先的压缩成摘要（摘要块照样追加回对话，不显示给用户）。
            .add_beta("compact-2026-01-12")
            .context_management(
                BetaContextManagementConfig::new()
                    .add_edit(BetaContextManagementConfigEdit::compact_20260112()),
            );
        params = apply_effort(params, &opts.effort);
        for tool in tools() {
            params = params.add_tool(tool);
        }
        let mut stream = client
            .beta()
            .messages()
            .create_stream(params)
            .accumulate()
            .await
            .map_err(|e| api_error(&e.to_string()))?;
        let mut stopped = false;
        while let Some(event) = stream
            .try_next()
            .await
            .map_err(|e| api_error(&e.to_string()))?
        {
            if cancel.is_set() {
                stopped = true;
                break;
            }
            if let Some(t) = event.text_delta() {
                say(wire, sid, t);
            } else if let BetaMessageStreamEvent::ContentBlockDelta(d) = &event
                && let BetaContentBlockDelta::Thinking(th) = &d.delta
            {
                think(wire, sid, &th.thinking);
            }
        }
        if stopped {
            return Ok("cancelled");
        }
        let mut message = stream
            .final_message()
            .await
            .map_err(|e| api_error(&e.to_string()))?;
        used.0 += message.usage.input_tokens;
        used.1 += message.usage.cache_read_input_tokens.unwrap_or(0);
        used.2 += message.usage.output_tokens;
        // API 不收空的文字块。
        message
            .content
            .retain(|b| !matches!(b, BetaContentBlock::Text(t) if t.text.is_empty()));
        let stop = message.stop_reason.clone();
        let calls: Vec<BetaToolUseBlock> = message.tool_uses().cloned().collect();
        sess.history.push(message.into());
        // 不跑工具就结束（截断、拒绝……）：每个工具调用也得有结果，不然下一轮 API 不收这段对话。
        let runs = matches!(
            stop,
            Some(BetaStopReason::ToolUse | BetaStopReason::PauseTurn)
        );
        if !runs && !calls.is_empty() {
            let results: Vec<_> = calls
                .iter()
                .map(|c| c.error_result("Not run: the reply stopped before the call was complete."))
                .collect();
            sess.history.push(BetaMessageParam::user(results));
        }
        match stop {
            Some(BetaStopReason::ToolUse) => {
                let mut results = Vec::new();
                for call in &calls {
                    // 取消了：剩下的不跑（也不再弹批准），照样给出结果。
                    results.push(match cancel.is_set() {
                        true => call.error_result("Cancelled by the user."),
                        false => run_tool(wire, sid, &sess.cwd, call, cancel).await,
                    });
                }
                sess.history.push(BetaMessageParam::user(results));
            }
            Some(BetaStopReason::PauseTurn) => {}
            Some(BetaStopReason::EndTurn) | None => {
                usage_note(wire, sid, used);
                return Ok("end_turn");
            }
            Some(BetaStopReason::MaxTokens) => {
                usage_note(wire, sid, used);
                return Ok("max_tokens");
            }
            Some(BetaStopReason::Refusal) => {
                say(
                    wire,
                    sid,
                    &format!("\n\n{}", berth_i18n::tr!("（Claude 拒绝了这个请求）")),
                );
                return Ok("refusal");
            }
            Some(other) => {
                say(wire, sid, &format!("\n\n(stopped: {other:?})"));
                return Ok("end_turn");
            }
        }
    }
    say(
        wire,
        sid,
        &format!("\n\n{}", berth_i18n::tr!("（这一轮步数太多，先停在这里）")),
    );
    Ok("max_turn_requests")
}

fn apply_effort(params: MessageCreateParams, effort: &str) -> MessageCreateParams {
    use anthropic::types::beta::messages::{BetaEffortLevel, BetaOutputConfig};
    let level = match effort {
        "low" => BetaEffortLevel::Low,
        "high" => BetaEffortLevel::High,
        "xhigh" => BetaEffortLevel::XHigh,
        "max" => BetaEffortLevel::Max,
        _ => BetaEffortLevel::Medium,
    };
    params.output_config(BetaOutputConfig::new().effort(level))
}

/// 这一轮用了多少 token（写在思考里：不混进回答）。
fn usage_note(wire: &Wire, sid: &str, (input, cached, output): (i64, i64, i64)) {
    think(
        wire,
        sid,
        &format!("\n[tokens: input {input} · cache read {cached} · output {output}]"),
    );
}

/// API 出错：说人话。
fn api_error(e: &str) -> String {
    let lower = e.to_lowercase();
    if lower.contains("credit balance") {
        berth_i18n::tr!("Claude API 额度不足：在 Console 的 Billing 里充值").to_string()
    } else if lower.contains("no credential")
        || lower.contains("authentication")
        || lower.contains("invalid_grant")
    {
        no_credentials()
    } else if lower.contains("rate_limit") || lower.contains("rate limit") {
        berth_i18n::tr!("Claude API 限流了，过一会儿再试").to_string()
    } else {
        format!("Claude API: {e}")
    }
}

/// 把工具输出截到末尾。
fn tail(s: &str) -> String {
    if s.len() <= MAX_TOOL_OUTPUT {
        return s.to_string();
    }
    let mut cut = s.len() - MAX_TOOL_OUTPUT;
    while !s.is_char_boundary(cut) {
        cut += 1;
    }
    format!("…(truncated)\n{}", &s[cut..])
}

/// 路径：相对的接在会话目录后面。
fn resolve(cwd: &Path, p: &str) -> PathBuf {
    let p = Path::new(p);
    match p.is_absolute() {
        true => p.to_path_buf(),
        false => cwd.join(p),
    }
}

/// 只读地在本进程里看的路径：必须在会话目录里面。
fn inside(cwd: &Path, p: &Path) -> Result<PathBuf, String> {
    let root = cwd.canonicalize().map_err(|e| e.to_string())?;
    let full = p
        .canonicalize()
        .map_err(|e| format!("{}: {e}", p.display()))?;
    match full.starts_with(&root) {
        true => Ok(full),
        false => Err(format!("{} is outside the project", p.display())),
    }
}

fn arg<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input[key]
        .as_str()
        .ok_or_else(|| format!("INVALID_INPUT: missing string field `{key}`"))
}

/// 跑一个工具：卡片上先出「进行中」，做完改成完成 / 失败；结果交回模型。
async fn run_tool(
    wire: &Wire,
    sid: &str,
    cwd: &Path,
    call: &BetaToolUseBlock,
    cancel: &Cancel,
) -> BetaToolResultBlockParam {
    let input: Value = match call.parse_input::<Value>() {
        Ok(v) => v,
        Err(e) => return call.error_result(format!("INVALID_JSON: {e}")),
    };
    let title = match call.name.as_str() {
        "read_file" | "write_file" | "edit_file" | "list_files" => {
            format!("{} {}", call.name, input["path"].as_str().unwrap_or("."))
        }
        "search" => format!("search {}", input["pattern"].as_str().unwrap_or("")),
        "run_command" => format!("$ {}", input["command"].as_str().unwrap_or("")),
        other => other.to_string(),
    };
    let kind = match call.name.as_str() {
        "read_file" | "list_files" => "read",
        "search" => "search",
        "write_file" | "edit_file" => "edit",
        "run_command" => "execute",
        _ => "other",
    };
    update(
        wire,
        sid,
        json!({ "sessionUpdate": "tool_call", "toolCallId": call.id, "title": title,
                "kind": kind, "status": "in_progress", "rawInput": input }),
    );
    let out = exec_tool(wire, sid, cwd, &call.name, &input, cancel).await;
    let (status, text) = match &out {
        Ok(t) => ("completed", tail(t)),
        Err(e) => ("failed", e.clone()),
    };
    update(
        wire,
        sid,
        json!({ "sessionUpdate": "tool_call_update", "toolCallId": call.id, "status": status,
                "content": [{ "type": "content", "content": { "type": "text", "text": tail(&text) } }] }),
    );
    match out {
        Ok(t) => call.result(tail(&t)),
        Err(e) => call.error_result(e),
    }
}

async fn exec_tool(
    wire: &Wire,
    sid: &str,
    cwd: &Path,
    name: &str,
    input: &Value,
    cancel: &Cancel,
) -> Result<String, String> {
    match name {
        "read_file" => {
            let path = resolve(cwd, arg(input, "path")?);
            let mut p = json!({ "sessionId": sid, "path": path.display().to_string() });
            if let Some(l) = input["line"].as_u64() {
                p["line"] = json!(l);
            }
            if let Some(l) = input["limit"].as_u64() {
                p["limit"] = json!(l);
            }
            let r = wire.call("fs/read_text_file", p).await?;
            Ok(r["content"].as_str().unwrap_or_default().to_string())
        }
        "write_file" => {
            let path = resolve(cwd, arg(input, "path")?);
            wire.call(
                "fs/write_text_file",
                json!({ "sessionId": sid, "path": path.display().to_string(), "content": arg(input, "content")? }),
            )
            .await?;
            Ok(format!("wrote {}", path.display()))
        }
        "edit_file" => {
            let path = resolve(cwd, arg(input, "path")?);
            let (old, new) = (arg(input, "old_text")?, arg(input, "new_text")?);
            let r = wire
                .call(
                    "fs/read_text_file",
                    json!({ "sessionId": sid, "path": path.display().to_string() }),
                )
                .await?;
            let text = r["content"].as_str().unwrap_or_default();
            let edited = replace_once(text, old, new)?;
            wire.call(
                "fs/write_text_file",
                json!({ "sessionId": sid, "path": path.display().to_string(), "content": edited }),
            )
            .await?;
            Ok(format!("edited {}", path.display()))
        }
        "list_files" => {
            let dir = inside(cwd, &resolve(cwd, input["path"].as_str().unwrap_or(".")))?;
            list_dir(&dir)
        }
        "search" => {
            let at = inside(cwd, &resolve(cwd, input["path"].as_str().unwrap_or(".")))?;
            search(arg(input, "pattern")?, &at).await
        }
        "run_command" => run_command(wire, sid, cwd, arg(input, "command")?, cancel).await,
        other => Err(format!("unknown tool `{other}`")),
    }
}

/// 把 `old` 恰好一处换成 `new`：没有、不止一处都报错（让模型给更长的一段）。
fn replace_once(text: &str, old: &str, new: &str) -> Result<String, String> {
    if old.is_empty() {
        return Err("old_text is empty".into());
    }
    match text.matches(old).count() {
        1 => Ok(text.replacen(old, new, 1)),
        0 => Err("old_text was not found in the file".into()),
        n => Err(format!(
            "old_text appears {n} times; include more surrounding text so it is unique"
        )),
    }
}

fn list_dir(dir: &Path) -> Result<String, String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            match e.file_type().is_ok_and(|t| t.is_dir()) {
                true => format!("{n}/"),
                false => n,
            }
        })
        .collect();
    names.sort();
    let more = names.len().saturating_sub(500);
    names.truncate(500);
    let mut out = names.join("\n");
    if more > 0 {
        out.push_str(&format!("\n…and {more} more"));
    }
    Ok(out)
}

/// 搜文字：有 rg 用 rg（认 .gitignore），没有用 grep。
async fn search(pattern: &str, at: &Path) -> Result<String, String> {
    let rg = tokio::process::Command::new("rg")
        .args([
            "--line-number",
            "--max-count",
            "50",
            "--max-columns",
            "300",
            "--",
            pattern,
        ])
        .arg(at)
        .output()
        .await;
    let out = match rg {
        Ok(o) => o,
        Err(_) => tokio::process::Command::new("grep")
            .args(["-rnE", "--", pattern])
            .arg(at)
            .output()
            .await
            .map_err(|e| e.to_string())?,
    };
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    Ok(match text.is_empty() {
        true => "no matches".into(),
        false => text,
    })
}

/// 在可见的终端 pane 里跑命令（客户端开、会先问用户），等它结束，拿回退出码和输出。
async fn run_command(
    wire: &Wire,
    sid: &str,
    cwd: &Path,
    command: &str,
    cancel: &Cancel,
) -> Result<String, String> {
    let (shell, flag) = if cfg!(windows) {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };
    let t = wire
        .call(
            "terminal/create",
            json!({ "sessionId": sid, "command": shell, "args": [flag, command],
                    "cwd": cwd.display().to_string(), "outputByteLimit": 256 * 1024 }),
        )
        .await?;
    let tid = t["terminalId"].as_str().ok_or("no terminalId")?.to_string();
    let ids = json!({ "sessionId": sid, "terminalId": tid });
    // 取消了（`npm run dev` 这种不会自己结束的也一样）：结束它，不再等。
    let exit = tokio::select! {
        r = wire.call("terminal/wait_for_exit", ids.clone()) => r?,
        () = cancel.wait() => {
            let _ = wire.call("terminal/kill", ids.clone()).await;
            let _ = wire.call("terminal/release", ids).await;
            return Err("Cancelled by the user; the command was stopped.".into());
        }
    };
    let out = wire
        .call(
            "terminal/output",
            json!({ "sessionId": sid, "terminalId": tid }),
        )
        .await?;
    let _ = wire
        .call(
            "terminal/release",
            json!({ "sessionId": sid, "terminalId": tid }),
        )
        .await;
    let code = exit["exitCode"]
        .as_i64()
        .map_or("?".to_string(), |c| c.to_string());
    Ok(format!(
        "exit {code}\n{}",
        out["output"].as_str().unwrap_or_default()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_need_exactly_one_match() {
        assert_eq!(replace_once("a b a", "b", "c").unwrap(), "a c a");
        assert!(
            replace_once("a b a", "a", "c")
                .unwrap_err()
                .contains("2 times")
        );
        assert!(replace_once("abc", "x", "y").is_err());
        assert!(replace_once("abc", "", "y").is_err());
    }

    #[test]
    fn prompt_blocks_become_text() {
        let p = json!([{ "type": "text", "text": "fix it" }, { "type": "resource_link", "uri": "file:///a.rs" }]);
        assert_eq!(prompt_text(&p), "fix it\n[file:///a.rs]");
    }

    #[test]
    fn local_reads_stay_inside_the_project() {
        let dir = std::env::temp_dir().join(format!("acp-claude-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        assert!(inside(&dir, &dir.join("sub")).is_ok());
        assert!(inside(&dir, Path::new("/")).is_err());
        let listed = list_dir(&dir).unwrap();
        assert!(listed.contains("sub/"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    use anthropic::transport::mock::MockHttpClient;

    /// 写到内存里的 `Wire`（测试看它发给客户端的）。
    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Buf {
        fn lines(&self) -> Vec<Value> {
            String::from_utf8_lossy(&self.0.lock().unwrap())
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        }
    }

    fn wire(buf: &Buf) -> Arc<Wire> {
        Arc::new(Wire {
            out: Mutex::new(Box::new(buf.clone())),
            next: AtomicU64::new(1),
            waiting: Mutex::new(HashMap::new()),
        })
    }

    /// 一次流式回复：先一段文字，再（可选）一个工具调用。
    fn reply(mock: &MockHttpClient, text: &str, tool: Option<(&str, &str, Value)>) {
        reply_with(mock, text, tool, None);
    }

    fn reply_with(
        mock: &MockHttpClient,
        text: &str,
        tool: Option<(&str, &str, Value)>,
        stop_as: Option<&str>,
    ) {
        let mut ev: Vec<(&str, Value)> = vec![(
            "message_start",
            json!({ "type": "message_start", "message": { "id": "msg_1", "type": "message",
                "role": "assistant", "model": "claude-opus-5-6", "content": [],
                "stop_reason": null, "stop_sequence": null,
                "usage": { "input_tokens": 10, "output_tokens": 0 } } }),
        )];
        ev.push((
            "content_block_start",
            json!({ "type": "content_block_start", "index": 0,
            "content_block": { "type": "text", "text": "" } }),
        ));
        ev.push((
            "content_block_delta",
            json!({ "type": "content_block_delta", "index": 0,
            "delta": { "type": "text_delta", "text": text } }),
        ));
        ev.push((
            "content_block_stop",
            json!({ "type": "content_block_stop", "index": 0 }),
        ));
        let stop = match &tool {
            Some((id, name, input)) => {
                ev.push((
                    "content_block_start",
                    json!({ "type": "content_block_start", "index": 1,
                    "content_block": { "type": "tool_use", "id": id, "name": name, "input": {} } }),
                ));
                ev.push((
                    "content_block_delta",
                    json!({ "type": "content_block_delta", "index": 1,
                    "delta": { "type": "input_json_delta", "partial_json": input.to_string() } }),
                ));
                ev.push((
                    "content_block_stop",
                    json!({ "type": "content_block_stop", "index": 1 }),
                ));
                "tool_use"
            }
            None => "end_turn",
        };
        let stop = stop_as.unwrap_or(stop);
        ev.push((
            "message_delta",
            json!({ "type": "message_delta",
            "delta": { "stop_reason": stop, "stop_sequence": null },
            "usage": { "output_tokens": 5 } }),
        ));
        ev.push(("message_stop", json!({ "type": "message_stop" })));
        mock.push_events(ev);
    }

    fn client(mock: &MockHttpClient) -> Client {
        Client::builder()
            .api_key("test-key")
            .http_client(mock.clone())
            .build()
            .unwrap()
    }

    fn session(cwd: &Path) -> Session {
        Session {
            cwd: cwd.to_path_buf(),
            history: Vec::new(),
        }
    }

    fn opts() -> Options {
        Options {
            model: "claude-opus-5-6".into(),
            effort: "medium".into(),
        }
    }

    #[tokio::test]
    async fn a_turn_runs_a_tool_and_feeds_the_result_back() {
        let dir = std::env::temp_dir().join(format!("acp-claude-turn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let mock = MockHttpClient::new();
        reply(
            &mock,
            "Looking.",
            Some(("toolu_1", "list_files", json!({}))),
        );
        reply(&mock, "There is notes.txt.", None);
        let buf = Buf::default();
        let mut sess = session(&dir);
        let stop = turn(
            &wire(&buf),
            &client(&mock),
            &opts(),
            "s1",
            &mut sess,
            &Cancel::default(),
            "what's here?".into(),
        )
        .await
        .unwrap();
        assert_eq!(stop, "end_turn");
        // 请求：模型、自适应思考（摘要）、effort、兜底、每个工具流式输入。
        let reqs = mock.requests();
        assert_eq!(reqs.len(), 2);
        let first = reqs[0].json();
        assert_eq!(first["model"], "claude-opus-5-6");
        assert_eq!(first["thinking"]["type"], "adaptive");
        assert_eq!(first["thinking"]["display"], "summarized");
        assert_eq!(first["output_config"]["effort"], "medium");
        assert_eq!(first["fallbacks"], "default");
        assert_eq!(first["stream"], true);
        assert_eq!(first["cache_control"]["type"], "ephemeral");
        assert_eq!(
            first["context_management"]["edits"][0]["type"],
            "compact_20260112"
        );
        assert!(
            reqs[0]
                .header("anthropic-beta")
                .unwrap()
                .contains("compact-2026-01-12")
        );
        assert!(
            first["tools"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["eager_input_streaming"] == true)
        );
        assert!(
            reqs[0]
                .header("anthropic-beta")
                .unwrap()
                .contains("server-side-fallback-2026-07-01")
        );
        // 第二次请求带着上一轮的工具结果（对话只追加）。
        let second = reqs[1].json();
        let msgs = second["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[1]["role"], "assistant");
        let result = &msgs[2]["content"][0];
        assert_eq!(result["type"], "tool_result");
        assert_eq!(result["tool_use_id"], "toolu_1");
        assert!(result.to_string().contains("notes.txt"));
        assert_eq!(sess.history.len(), 4);
        // 客户端看到：文字、工具卡片（进行中 → 完成）、用量。
        let out = buf.lines();
        let updates: Vec<&Value> = out.iter().map(|m| &m["params"]["update"]).collect();
        assert!(
            updates
                .iter()
                .any(|u| u["content"]["text"] == "There is notes.txt.")
        );
        assert!(
            updates
                .iter()
                .any(|u| u["sessionUpdate"] == "tool_call" && u["status"] == "in_progress")
        );
        assert!(
            updates
                .iter()
                .any(|u| u["sessionUpdate"] == "tool_call_update" && u["status"] == "completed")
        );
        assert!(updates.iter().any(|u| {
            u["content"]["text"]
                .as_str()
                .is_some_and(|t| t.contains("tokens: input 20"))
        }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn writes_go_through_the_client_and_a_refusal_is_reported_to_the_model() {
        let dir = std::env::temp_dir().join(format!("acp-claude-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mock = MockHttpClient::new();
        reply(
            &mock,
            "",
            Some((
                "toolu_w",
                "write_file",
                json!({ "path": "a.txt", "content": "hi" }),
            )),
        );
        reply(&mock, "OK.", None);
        let buf = Buf::default();
        let w = wire(&buf);
        // 客户端（Berth）拒绝写：用户没有允许。
        let answer = {
            let w = w.clone();
            tokio::spawn(async move {
                loop {
                    let pending: Vec<u64> = w.waiting.lock().unwrap().keys().copied().collect();
                    if let Some(id) = pending.first() {
                        let tx = w.waiting.lock().unwrap().remove(id).unwrap();
                        let _ = tx.send(Err("the user declined".into()));
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
        };
        let mut sess = session(&dir);
        turn(
            &w,
            &client(&mock),
            &opts(),
            "s1",
            &mut sess,
            &Cancel::default(),
            "write a.txt".into(),
        )
        .await
        .unwrap();
        answer.await.unwrap();
        let asked = buf
            .lines()
            .into_iter()
            .find(|m| m["method"] == "fs/write_text_file")
            .unwrap();
        assert_eq!(asked["params"]["content"], "hi");
        assert!(asked["params"]["path"].as_str().unwrap().ends_with("a.txt"));
        assert!(!dir.join("a.txt").exists());
        let result = &mock.requests()[1].json()["messages"][2]["content"][0];
        assert_eq!(result["is_error"], true);
        assert!(result.to_string().contains("declined"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 假的客户端（Berth）：按方法回答 agent 发来的请求；`None` 就一直不答。
    fn answer(
        w: &Arc<Wire>,
        buf: &Buf,
        f: fn(&str) -> Option<Value>,
    ) -> tokio::task::JoinHandle<()> {
        let (w, buf) = (w.clone(), buf.clone());
        tokio::spawn(async move {
            loop {
                for m in buf.lines() {
                    let (Some(method), Some(id)) = (m["method"].as_str(), m["id"].as_u64()) else {
                        continue;
                    };
                    let Some(r) = f(method) else { continue };
                    let tx = w.waiting.lock().unwrap().remove(&id);
                    if let Some(tx) = tx {
                        let _ = tx.send(Ok(r));
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
    }

    #[tokio::test]
    async fn a_cut_off_tool_call_still_gets_a_result() {
        let dir = std::env::temp_dir().join(format!("acp-claude-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mock = MockHttpClient::new();
        reply_with(
            &mock,
            "Writing.",
            Some(("toolu_cut", "write_file", json!({ "path": "big.txt" }))),
            Some("max_tokens"),
        );
        let buf = Buf::default();
        let mut sess = session(&dir);
        let stop = turn(
            &wire(&buf),
            &client(&mock),
            &opts(),
            "s1",
            &mut sess,
            &Cancel::default(),
            "go".into(),
        )
        .await
        .unwrap();
        assert_eq!(stop, "max_tokens");
        // 没有跑，但有结果跟着：下一轮的对话 API 收。
        assert!(
            !buf.lines()
                .iter()
                .any(|m| m["method"] == "fs/write_text_file")
        );
        assert_eq!(sess.history.len(), 3);
        let last = serde_json::to_value(&sess.history[2]).unwrap();
        assert_eq!(last["content"][0]["type"], "tool_result");
        assert_eq!(last["content"][0]["tool_use_id"], "toolu_cut");
        assert_eq!(last["content"][0]["is_error"], true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancel_stops_a_running_command_and_the_calls_after_it() {
        let dir = std::env::temp_dir().join(format!("acp-claude-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mock = MockHttpClient::new();
        reply(
            &mock,
            "",
            Some((
                "toolu_dev",
                "run_command",
                json!({ "command": "npm run dev" }),
            )),
        );
        let buf = Buf::default();
        let w = wire(&buf);
        // 开得了终端，但它一直不结束。
        let fake = answer(&w, &buf, |m| match m {
            "terminal/create" => Some(json!({ "terminalId": "t1" })),
            "terminal/kill" | "terminal/release" => Some(json!({})),
            _ => None,
        });
        let cancel = Arc::new(Cancel::default());
        let later = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            later.cancel();
        });
        let mut sess = session(&dir);
        let stop = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            turn(
                &w,
                &client(&mock),
                &opts(),
                "s1",
                &mut sess,
                &cancel,
                "start it".into(),
            ),
        )
        .await
        .expect("cancel did not stop the turn")
        .unwrap();
        fake.abort();
        assert_eq!(stop, "cancelled");
        let sent: Vec<String> = buf
            .lines()
            .iter()
            .filter_map(|m| m["method"].as_str().map(str::to_string))
            .collect();
        assert!(sent.contains(&"terminal/kill".to_string()), "{sent:?}");
        // 工具调用有结果（说被取消了），对话还能接着聊。
        let last = serde_json::to_value(sess.history.last().unwrap()).unwrap();
        assert_eq!(last["content"][0]["is_error"], true);
        assert!(last.to_string().contains("Cancelled"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_credentials_point_at_the_sign_in() {
        let e =
            api_error("the request has no credential; set ANTHROPIC_API_KEY for Client::from_env");
        assert!(e.contains("ant auth login"), "{e}");
        assert!(api_error("credit balance is too low").contains("Billing"));
        assert!(api_error("boom").starts_with("Claude API: "));
        assert!(
            api_error("rate_limit_error: slow down").contains("rate limit")
                || api_error("rate_limit_error").contains("限流")
        );
        assert!(api_error("could not generate 401 tokens").starts_with("Claude API: "));
    }

    #[test]
    fn long_output_keeps_the_tail() {
        let s = "x".repeat(MAX_TOOL_OUTPUT + 100) + "END";
        let t = tail(&s);
        assert!(t.ends_with("END") && t.starts_with("…(truncated)"));
    }
}
