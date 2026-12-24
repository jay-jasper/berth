//! Chat 与终端之间交接同一个会话（C4 第 10 项）：agent 支持 `session/load` 时，
//! Chat → 终端：起一个终端 pane 打 `claude --resume <会话>`，Chat 关掉；
//! 终端 → Chat：Chat 用 `session/load` 接着那个会话，终端 pane 关掉。
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use serde_json::Value;

const SESSION: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

/// 假的 claude-code-acp：说自己支持 session/load；load 时把「历史」重放一句。
const AGENT: &str = r#"#!/usr/bin/env python3
import json, sys
SESSION = "0f8fad5b-d9cb-469f-a165-70867728950e"
def send(m):
    sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()
for line in sys.stdin:
    m = json.loads(line)
    method, i, p = m.get("method"), m.get("id"), m.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": i, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": True}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": i, "result": {"sessionId": SESSION}})
    elif method == "session/load":
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": p["sessionId"],
              "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "replayed " + p["sessionId"]}}}})
        send({"jsonrpc": "2.0", "id": i, "result": None})
"#;

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn panes(p: &berth_client::paths::Paths) -> Vec<Value> {
    let v: Value = serde_json::from_str(&ok(berth(p, &["ls", "--json"]))).unwrap();
    v["panes"].as_array().unwrap().clone()
}

fn alive(p: &berth_client::paths::Paths, id: &str) -> bool {
    panes(p)
        .iter()
        .any(|x| x["id"] == id && x["alive"].as_bool() == Some(true))
}

fn has_python() -> bool {
    std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .is_ok_and(|s| s.success())
}

fn setup(name: &str) -> (Daemon, std::path::PathBuf) {
    let d = start_daemon(name);
    let dir = std::env::temp_dir().join(format!("bhand{name}{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let agent = dir.join("claude-code-acp");
    std::fs::write(&agent, AGENT).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    (d, dir)
}

#[test]
fn a_chat_continues_in_a_terminal() {
    if !has_python() {
        eprintln!("no python3: skipped");
        return;
    }
    let (d, dir) = setup("c2t");
    let p = d.paths.clone();
    let agent = dir.join("claude-code-acp");
    let chat = ok(berth(
        &p,
        &[
            "chat",
            "new",
            "--cwd",
            dir.to_str().unwrap(),
            "--",
            agent.to_str().unwrap(),
        ],
    ))
    .trim()
    .to_string();
    // 握完手（有会话了）才能交接；打印的是新的终端 pane。
    let mut term = String::new();
    wait_for("chat ready", 20, || {
        let o = berth(&p, &["chat", "continue", &chat]);
        term = String::from_utf8_lossy(&o.stdout).trim().to_string();
        o.status.success()
    });
    // Chat 关了；新的终端 pane 起来了，打了接回会话的那一行。
    wait_for("chat closed", 20, || !alive(&p, &chat));
    wait_for("terminal up", 20, || alive(&p, &term));
    // 有 shell 集成的 bash / zsh：daemon 等提示符最多 30 秒再打（CI 上可能等满）。
    wait_for("resume line typed", 60, || {
        ok(berth(&p, &["pane", "capture", &term])).contains(&format!("claude --resume {SESSION}"))
    });
}

#[test]
fn a_terminal_session_continues_in_a_chat() {
    if !has_python() {
        eprintln!("no python3: skipped");
        return;
    }
    let (d, dir) = setup("t2c");
    let p = d.paths.clone();
    // 一个终端 pane 里的 claude 报了自己的会话。
    let script = format!(
        "echo '{{\"session_id\":\"{SESSION}\"}}' | '{}' hook SessionStart --agent claude; sleep 60",
        env!("CARGO_BIN_EXE_berth")
    );
    let term = ok(berth(&p, &["pane", "new", "--", "/bin/sh", "-c", &script]))
        .trim()
        .to_string();
    let agent = dir.join("claude-code-acp");
    let mut chat = String::new();
    wait_for("chat from terminal", 20, || {
        let o = berth(
            &p,
            &[
                "chat",
                "new",
                "--cwd",
                dir.to_str().unwrap(),
                "--from",
                &term,
                "--",
                agent.to_str().unwrap(),
            ],
        );
        chat = String::from_utf8_lossy(&o.stdout).trim().to_string();
        o.status.success()
    });
    // Chat 用 session/load 接着那个会话（历史重放进卡片）；终端 pane 关了。
    wait_for("history replayed", 20, || {
        ok(berth(&p, &["chat", "read", &chat])).contains(&format!("replayed {SESSION}"))
    });
    wait_for("terminal closed", 20, || !alive(&p, &term));
}
