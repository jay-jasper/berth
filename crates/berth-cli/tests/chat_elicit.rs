//! ACP 的 `elicitation/create`（C4 第 11 项，表单模式）：agent 问用户要几样东西，
//! Berth 把它变成一条提问（Feed），用户答了按表单的样子回给 agent；拒绝回 decline。
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use serde_json::Value;

const AGENT: &str = r#"
import json, sys
def send(m):
    sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()
def say(text):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1",
          "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}})
SCHEMA = {"type": "object", "properties": {
    "strategy": {"type": "string", "title": "Strategy", "oneOf": [
        {"const": "safe", "title": "Conservative"}, {"const": "bal", "title": "Balanced"}]},
    "note": {"type": "string", "title": "Note"},
    "count": {"type": "integer", "title": "Count"},
    "ok": {"type": "boolean", "title": "Go ahead"}},
    "required": ["strategy"]}
pending = {}
for line in sys.stdin:
    m = json.loads(line)
    method, i, p = m.get("method"), m.get("id"), m.get("params") or {}
    if method == "initialize":
        form = (p.get("clientCapabilities") or {}).get("elicitation", {}).get("form") is not None
        send({"jsonrpc": "2.0", "id": i, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
        caps = form
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": i, "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        if not caps:
            say("no-form-capability")
        elif p["prompt"][0]["text"] == "twice":
            # 第一张还没答又来一张：第二张直接被谢绝。
            send({"jsonrpc": "2.0", "id": 901, "method": "elicitation/create", "params": {
                  "sessionId": "s1", "mode": "form", "message": "one", "requestedSchema": SCHEMA}})
            send({"jsonrpc": "2.0", "id": 902, "method": "elicitation/create", "params": {
                  "sessionId": "s1", "mode": "form", "message": "two", "requestedSchema": SCHEMA}})
            pending[902] = i
        else:
            send({"jsonrpc": "2.0", "id": 900, "method": "elicitation/create", "params": {
                  "sessionId": "s1", "mode": "form", "message": "How should I refactor?", "requestedSchema": SCHEMA}})
            pending[900] = i
    elif i in pending and "method" not in m:
        r = m.get("result") or {}
        say("got:" + json.dumps(r, sort_keys=True))
        send({"jsonrpc": "2.0", "id": pending.pop(i), "result": {"stopReason": "end_turn"}})
"#;

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn question(p: &berth_client::paths::Paths) -> Option<(u64, Value)> {
    let v: Value = serde_json::from_str(&ok(berth(p, &["feed", "ls", "--json"]))).unwrap();
    v["requests"]
        .as_array()?
        .iter()
        .find(|r| r["questions"].as_array().is_some_and(|q| !q.is_empty()))
        .map(|r| (r["id"].as_u64().unwrap(), r.clone()))
}

fn start(name: &str) -> (Daemon, String) {
    let d = start_daemon(name);
    let dir = std::env::temp_dir().join(format!("belicit{name}{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("agent.py"), AGENT).unwrap();
    let agent = dir.join("agent.py");
    let pane = ok(berth(
        &d.paths,
        &[
            "chat",
            "new",
            "--cwd",
            dir.to_str().unwrap(),
            "--",
            "python3",
            agent.to_str().unwrap(),
        ],
    ))
    .trim()
    .to_string();
    (d, pane)
}

fn has_python() -> bool {
    std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_form_is_asked_and_answered() {
    if !has_python() {
        return;
    }
    let (d, pane) = start("form");
    let p = d.paths.clone();
    ok(berth(&p, &["chat", "send", &pane, "--text", "go"]));
    let mut found = None;
    wait_for("the question", 20, || {
        found = question(&p);
        found.is_some()
    });
    let (id, req) = found.unwrap();
    // 每个字段一问（按 agent 给的顺序）。
    let qs: Vec<String> = req["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["question"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(qs, ["Strategy", "Note", "Count", "Go ahead"], "{req}");
    let id = id.to_string();
    ok(berth(
        &p,
        &[
            "feed",
            "answer",
            &id,
            "allow",
            "--answer",
            "Strategy=Balanced",
            "--answer",
            "Note=keep it small",
            "--answer",
            "Count=3",
            "--answer",
            "Go ahead=yes",
        ],
    ));
    wait_for("the agent got the form", 20, || {
        ok(berth(&p, &["chat", "read", &pane])).contains(
            r#"got:{"action": "accept", "content": {"count": 3, "note": "keep it small", "ok": true, "strategy": "bal"}}"#,
        )
    });
}

#[test]
fn a_declined_form_says_decline() {
    if !has_python() {
        return;
    }
    let (d, pane) = start("decline");
    let p = d.paths.clone();
    ok(berth(&p, &["chat", "send", &pane, "--text", "go"]));
    let mut found = None;
    wait_for("the question", 20, || {
        found = question(&p);
        found.is_some()
    });
    let id = found.unwrap().0.to_string();
    ok(berth(&p, &["feed", "answer", &id, "deny"]));
    wait_for("decline", 20, || {
        ok(berth(&p, &["chat", "read", &pane])).contains(r#"got:{"action": "decline"}"#)
    });
}

#[test]
fn only_one_form_waits_at_a_time() {
    if !has_python() {
        return;
    }
    let (d, pane) = start("twice");
    let p = d.paths.clone();
    ok(berth(&p, &["chat", "send", &pane, "--text", "twice"]));
    wait_for("the second form declined", 20, || {
        ok(berth(&p, &["chat", "read", &pane])).contains(r#"got:{"action": "decline"}"#)
    });
}
