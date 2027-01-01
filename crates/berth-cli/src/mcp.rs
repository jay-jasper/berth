//! `berth mcp`：Berth 作为 MCP 服务端（stdio，JSON-RPC 2.0，一行一条）。Claude Desktop、Cursor、Claude Code
//! 这类 MCP 客户端在配置里写 `{"command": "berth", "args": ["mcp"]}` 就能驱动 Berth：列 pane、开 pane、读屏幕、
//! 发输入、给 agent 发话（可等这一轮做完）、看改动、看收件箱、发通知、看运行状况。
//!
//! 故意不暴露：回答 Feed、批准仓库命令、关 daemon——MCP 客户端就是一个 agent，不能让它替自己批权限。
//! 标准输出只给协议用：这里不打印别的，出错写标准错误。

use std::io::{BufRead, Write};

use berth_client::client::Client;
use berth_client::launch;
use berth_client::paths::Paths;
use serde_json::{Value, json};
use term_proto::msg::command_envelope::Command;
use term_proto::msg::command_reply::Reply;
use term_proto::msg::{AgentState, request, response};

/// 支持的协议版本（客户端要的是这几个之一就照它的，否则用第一个）。
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// 一个工具：名字、说明、输入的 JSON Schema。
fn tools() -> Value {
    let obj = |props: Value, required: &[&str]| json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false });
    json!([
        { "name": "list_panes", "description": "List Berth panes: id, title, current directory, whether the program is alive, and the agent's state and turn.",
          "inputSchema": obj(json!({}), &[]) },
        { "name": "new_pane", "description": "Open a new pane. Returns its id. Without a command it runs the user's shell.",
          "inputSchema": obj(json!({
              "command": { "type": "array", "items": { "type": "string" }, "description": "argv, e.g. [\"npm\", \"test\"]" },
              "cwd": { "type": "string", "description": "Working directory (absolute)" }
          }), &[]) },
        { "name": "capture", "description": "Read a pane's text: the screen, or the last N lines including scrollback.",
          "inputSchema": obj(json!({
              "pane": { "type": "string" },
              "lines": { "type": "integer", "minimum": 0, "description": "0 = current screen" }
          }), &["pane"]) },
        { "name": "send_input", "description": "Type text into a pane (like the user typing). Set enter to press Return after it. Refused while the pane's agent waits for the user's confirmation (only the user answers those).",
          "inputSchema": obj(json!({
              "pane": { "type": "string" }, "text": { "type": "string" }, "enter": { "type": "boolean" }
          }), &["pane", "text"]) },
        { "name": "prompt_agent", "description": "Hand a message to the coding agent running in a pane (pasted and submitted). With wait, returns when the agent finishes the turn (done, error, or stopped for confirmation) with the turn number, state and last screen lines. Refused while the agent waits for the user's confirmation.",
          "inputSchema": obj(json!({
              "pane": { "type": "string" }, "text": { "type": "string" },
              "wait": { "type": "boolean" }, "timeout_seconds": { "type": "integer", "minimum": 1 }
          }), &["pane", "text"]) },
        { "name": "diff", "description": "Files a pane's work changed: uncommitted changes (default) or the agent's last turn, with lines added and removed.",
          "inputSchema": obj(json!({
              "pane": { "type": "string" },
              "base": { "type": "string", "enum": ["uncommitted", "last_turn"] }
          }), &["pane"]) },
        { "name": "inbox", "description": "Unread attention items: agents that finished, are blocked, errored, or sent notifications.",
          "inputSchema": obj(json!({}), &[]) },
        { "name": "notify", "description": "Post a notification to the user's Berth inbox.",
          "inputSchema": obj(json!({
              "title": { "type": "string" }, "body": { "type": "string" }, "pane": { "type": "string" }
          }), &["title"]) },
        { "name": "stats", "description": "Berth daemon health: panes, connections, messages handled, the slowest message, checkpoint time, history memory.",
          "inputSchema": obj(json!({}), &[]) }
    ])
}

fn state_name(s: i32) -> &'static str {
    match AgentState::try_from(s).unwrap_or(AgentState::None) {
        AgentState::None => "none",
        AgentState::Idle => "idle",
        AgentState::Working => "working",
        AgentState::Done => "done",
        AgentState::Blocked => "blocked",
        AgentState::Error => "error",
    }
}

/// 这个 pane 的 agent 正停着等用户确认：这时打进去的字会被当成回答（MCP 客户端不能替用户批）。
fn refuse_if_blocked(c: &mut Client, pane: &str) -> Result<(), String> {
    let blocked = c.snapshot().panes.iter().any(|p| {
        (p.id == pane || p.id.starts_with(pane))
            && p.status
                .as_ref()
                .is_some_and(|s| s.state == AgentState::Blocked as i32)
    });
    match blocked {
        true => Err(format!(
            "the agent in {pane} is waiting for the user's confirmation; only the user can answer it in Berth"
        )),
        false => Ok(()),
    }
}

/// 起的是 Berth 自己（`berth feed answer`、`berth daemon stop` 之类）：不给 MCP 客户端。
fn is_berth(argv: &[String]) -> bool {
    argv.first().is_some_and(|a| {
        let name = std::path::Path::new(a)
            .file_stem()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        name == "berth" || name == "berthd"
    })
}

fn connect(paths: &Paths) -> Result<Client, String> {
    launch::ensure_daemon(paths)
}

fn reply_pane(r: term_proto::msg::CommandReply) -> Result<String, String> {
    match r.reply {
        Some(Reply::Ack(a)) => Ok(a.pane),
        Some(Reply::Rejected(x)) => Err(x.message),
        None => Err("empty reply".into()),
    }
}

fn s<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key]
        .as_str()
        .ok_or_else(|| format!("missing string argument `{key}`"))
}

/// 调一个工具：成功是给客户端看的文字，失败是说明。
fn call(paths: &Paths, name: &str, args: &Value) -> Result<String, String> {
    let mut c = connect(paths)?;
    let req = |c: &mut Client, r: request::Req, secs: u64| {
        c.request(r, std::time::Duration::from_secs(secs))
            .map_err(|e| e.to_string())
    };
    match name {
        "list_panes" => {
            let list: Vec<Value> = c
                .snapshot()
                .panes
                .iter()
                .map(|p| {
                    let st = p.status.clone().unwrap_or_default();
                    json!({ "id": p.id, "title": p.title, "cwd": p.cwd, "alive": p.alive,
                            "agent_state": state_name(st.state), "turn": st.turn })
                })
                .collect();
            Ok(Value::Array(list).to_string())
        }
        "new_pane" => {
            let argv: Vec<String> = args["command"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                .unwrap_or_default();
            if is_berth(&argv) {
                return Err("new_pane can't run berth itself".into());
            }
            let cwd = match args["cwd"].as_str() {
                Some(d) => d.to_string(),
                None => std::env::var("HOME").unwrap_or_default(),
            };
            let cmd = Command::NewPane(term_proto::msg::NewPane {
                argv,
                cwd,
                cols: 120,
                rows: 32,
                ..Default::default()
            });
            reply_pane(c.command(cmd).map_err(|e| e.to_string())?)
        }
        "capture" => {
            let lines = args["lines"].as_u64().unwrap_or(0) as u32;
            c.capture(s(args, "pane")?, lines).map_err(|e| e.to_string())
        }
        "send_input" => {
            let pane = s(args, "pane")?;
            let mut bytes = s(args, "text")?.as_bytes().to_vec();
            if args["enter"].as_bool() == Some(true) {
                bytes.push(b'\r');
            }
            // 先确认 pane 在（输入是数据流，daemon 不回应），发完再来一次往返等它处理完。
            c.capture(pane, 1).map_err(|e| e.to_string())?;
            refuse_if_blocked(&mut c, pane)?;
            c.input(pane, term_proto::msg::pane_input::Event::Raw(bytes))
                .map_err(|e| e.to_string())?;
            c.capture(pane, 1).map_err(|e| e.to_string())?;
            Ok("sent".into())
        }
        "prompt_agent" => {
            let wait = args["wait"].as_bool().unwrap_or(false);
            let secs = args["timeout_seconds"].as_u64().unwrap_or(600);
            let r = req(
                &mut c,
                request::Req::Prompt(term_proto::msg::PromptRequest {
                    pane: s(args, "pane")?.into(),
                    text: s(args, "text")?.into(),
                    no_submit: false,
                    wait,
                    timeout_ms: u32::try_from(secs.saturating_mul(1000)).unwrap_or(u32::MAX),
                }),
                if wait { secs + 10 } else { 10 },
            )?;
            match r {
                response::Resp::Prompt(p) => Ok(json!({
                    "turn": p.turn, "state": state_name(p.state), "timed_out": p.timed_out, "tail": p.tail
                })
                .to_string()),
                response::Resp::Error(e) => Err(e.message),
                _ => Err("unexpected response".into()),
            }
        }
        "diff" => {
            use term_proto::msg::diff_request::Base;
            let base = match args["base"].as_str() {
                Some("last_turn") => None,
                _ => Some(Base::Uncommitted(true)),
            };
            let r = req(
                &mut c,
                request::Req::Diff(term_proto::msg::DiffRequest {
                    pane: s(args, "pane")?.into(),
                    base,
                    stat_only: true,
                    ..Default::default()
                }),
                30,
            )?;
            match r {
                response::Resp::Diff(d) => {
                    let files: Vec<Value> = d
                        .files
                        .iter()
                        .map(|f| json!({ "path": f.path, "added": f.insertions, "removed": f.deletions }))
                        .collect();
                    Ok(Value::Array(files).to_string())
                }
                response::Resp::Error(e) => Err(e.message),
                _ => Err("unexpected response".into()),
            }
        }
        "inbox" => {
            let items: Vec<Value> = c
                .snapshot()
                .attention
                .iter()
                .filter(|i| !i.read)
                .map(|i| json!({ "id": i.id, "pane": i.pane, "title": i.title, "body": i.body }))
                .collect();
            Ok(Value::Array(items).to_string())
        }
        "notify" => {
            let cmd = Command::Notify(term_proto::msg::Notify {
                pane: args["pane"].as_str().unwrap_or_default().into(),
                title: s(args, "title")?.into(),
                body: args["body"].as_str().unwrap_or_default().into(),
            });
            reply_pane(c.command(cmd).map_err(|e| e.to_string())?)?;
            Ok("posted".into())
        }
        "stats" => match req(&mut c, request::Req::Stats(term_proto::msg::StatsRequest {}), 10)? {
            response::Resp::Stats(st) => Ok(json!({
                "version": st.version, "uptime_s": st.uptime_s, "panes": st.panes, "conns": st.conns,
                "handled": st.handled, "slowest_ms": st.slowest_ms, "slowest_kind": st.slowest_kind,
                "checkpoint_ms": st.checkpoint_ms
            })
            .to_string()),
            _ => Err("unexpected response".into()),
        },
        other => Err(format!("unknown tool `{other}`")),
    }
}

/// 一条 JSON-RPC 请求的回复（通知返回 None）。
fn handle(paths: &Paths, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let method = msg["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"]
                .as_str()
                .unwrap_or_default();
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "berth", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Drive Berth, the agent terminal: list and open panes, read screens, type into panes, hand work to coding agents and wait for their turn to finish, review what changed, and read the inbox."
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or_default();
            let args = msg["params"].get("arguments").cloned().unwrap_or(json!({}));
            match call(paths, name, &args) {
                Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
            }
        }
        _ => {
            return Some(json!({ "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": format!("method not found: {method}") } }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// 读标准输入、一行一条处理，直到客户端关掉标准输入。
pub fn run(paths: &Paths) -> Result<(), crate::commands::Fail> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(paths, &msg),
            Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("parse error: {e}") } })),
        };
        if let Some(r) = reply
            && writeln!(out, "{r}").and_then(|()| out.flush()).is_err()
        {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_get_no_reply_and_unknown_methods_error() {
        let p = Paths::from_env();
        assert!(
            handle(
                &p,
                &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
            )
            .is_none()
        );
        let r = handle(&p, &json!({"jsonrpc": "2.0", "id": 1, "method": "nope"})).unwrap();
        assert_eq!(r["error"]["code"], -32601);
        let r = handle(
            &p,
            &json!({"jsonrpc": "2.0", "id": 2, "method": "initialize",
            "params": {"protocolVersion": "2099-01-01"}}),
        )
        .unwrap();
        assert_eq!(r["result"]["protocolVersion"], VERSIONS[0]);
    }
}
