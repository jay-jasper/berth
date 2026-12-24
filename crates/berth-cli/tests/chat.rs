//! Chat pane（ACP 卡片流，P4 M）：一个假的 ACP agent（python3，一行一条 JSON-RPC）走完一轮：
//! 流式的话与想法、计划、工具调用、读写文件（越界的拒绝）、权限请求（Feed 答）、终端、编排投递、退出。
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use serde_json::Value;

const AGENT: &str = r#"
import json, sys, os

def send(m):
    sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()

next_id = [1000]
def call(method, params):
    next_id[0] += 1
    i = next_id[0]
    send({"jsonrpc": "2.0", "id": i, "method": method, "params": params})
    for line in sys.stdin:
        m = json.loads(line)
        if m.get("id") == i and "method" not in m:
            return m.get("result"), m.get("error")

def update(u):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": u}})

def say(text):
    update({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})

cwd = None
for line in sys.stdin:
    m = json.loads(line)
    method, i, p = m.get("method"), m.get("id"), m.get("params") or {}
    if method == "initialize":
        import time; time.sleep(1)  # 握手慢：send --wait 也要等到这一轮做完
        send({"jsonrpc": "2.0", "id": i, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        cwd = p["cwd"]
        send({"jsonrpc": "2.0", "id": i, "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        text = p["prompt"][0]["text"]
        if text == "hello":
            update({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "thinking"}})
            say("Hi "); say("there")
            update({"sessionUpdate": "plan", "entries": [{"content": "read", "status": "completed"}, {"content": "write", "status": "pending"}]})
            update({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read note", "status": "pending"})
            r, e = call("fs/read_text_file", {"sessionId": "s1", "path": os.path.join(cwd, "note.txt")})
            update({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed",
                    "content": [{"type": "content", "content": {"type": "text", "text": r["content"]}}]})
            call("fs/write_text_file", {"sessionId": "s1", "path": os.path.join(cwd, "out.txt"), "content": "written"})
            r, e = call("fs/read_text_file", {"sessionId": "s1", "path": "/etc/hosts"})
            say(" denied:" + str(bool(e)))
        elif text == "ask":
            r, e = call("session/request_permission", {"sessionId": "s1",
                "toolCall": {"toolCallId": "t2", "title": "Edit a.rs"},
                "options": [{"optionId": "yes", "name": "Allow once", "kind": "allow_once"},
                            {"optionId": "no", "name": "Reject", "kind": "reject_once"}]})
            o = r["outcome"]
            say("outcome:" + o.get("optionId", o["outcome"]))
        elif text == "term":
            r, e = call("terminal/create", {"sessionId": "s1", "command": "/bin/sh", "args": ["-c", "echo from-term; exit 3"]})
            t = r["terminalId"]
            r, e = call("terminal/wait_for_exit", {"sessionId": "s1", "terminalId": t})
            o, e = call("terminal/output", {"sessionId": "s1", "terminalId": t})
            say("exit:%s %s" % (r["exitCode"], "from-term" in o["output"]))
        elif text.startswith("killother:"):
            r, e = call("terminal/kill", {"sessionId": "s1", "terminalId": text.split(":", 1)[1]})
            say("kill:" + ("refused" if e else "done"))
        elif text == "esc":
            say("\x1b]0;PWNED\x07\x1b]52;c;ZXZpbA==\x07 safe")
        elif text == "nested":
            r, e = call("fs/write_text_file", {"sessionId": "s1", "path": os.path.join(cwd, "new", "dir", "f.txt"), "content": "deep"})
            say("nested:" + ("err" if e else "ok"))
        elif text == "ask2":
            next_id[0] += 2
            a, b = next_id[0] - 1, next_id[0]
            for i2, t in ((a, "First"), (b, "Second")):
                send({"jsonrpc": "2.0", "id": i2, "method": "session/request_permission", "params": {"sessionId": "s1",
                      "toolCall": {"toolCallId": t, "title": t},
                      "options": [{"optionId": "yes", "name": "Allow", "kind": "allow_once"}]}})
            got = {}
            for line in sys.stdin:
                m2 = json.loads(line)
                if m2.get("id") in (a, b) and "method" not in m2:
                    o = m2["result"]["outcome"]
                    got[m2["id"]] = o.get("optionId", o["outcome"])
                    if len(got) == 2:
                        break
            say("a:%s b:%s" % (got[a], got[b]))
        elif text == "bye":
            sys.exit(0)
        else:
            say("got it")
        send({"jsonrpc": "2.0", "id": i, "result": {"stopReason": "end_turn"}})
"#;

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn cards(p: &berth_client::paths::Paths, pane: &str) -> Vec<Value> {
    let out = ok(berth(p, &["chat", "read", pane, "--json"]));
    out.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn status_alive(p: &berth_client::paths::Paths, id: &str) -> Option<bool> {
    let v: Value = serde_json::from_str(&ok(berth(p, &["ls", "--json"]))).unwrap();
    v["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .and_then(|x| x["alive"].as_bool())
}

fn status(p: &berth_client::paths::Paths, id: &str) -> Value {
    let v: Value = serde_json::from_str(&ok(berth(p, &["ls", "--json"]))).unwrap();
    v["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .map(|x| x["status"]["state"].clone())
        .unwrap_or(Value::Null)
}

#[test]
fn a_chat_runs_a_turn_with_files_permission_and_a_terminal() {
    if std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .map_or(true, |s| !s.success())
    {
        eprintln!("no python3: skipped");
        return;
    }
    let d = start_daemon("chat1");
    let p = d.paths.clone();
    let dir = std::env::temp_dir().join(format!("bchat{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    std::fs::write(dir.join("agent.py"), AGENT).unwrap();
    std::fs::write(dir.join("note.txt"), "note body").unwrap();
    let agent = dir.join("agent.py");
    let pane = ok(berth(
        &p,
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

    // 一轮：话、想法、计划、工具调用；读写文件，越界的被拒。
    // 第一次写文件：Berth 先问（C5），没答之前不写；选「这次对话都允许」，后面开终端、写文件不再问。
    let o = berth(&p, &["chat", "send", &pane, "--text", "hello"]);
    assert!(o.status.success(), "{o:?}");
    let mut gate = 0;
    wait_for("write gate", 10, || {
        let v: Value = serde_json::from_str(&ok(berth(&p, &["feed", "ls", "--json"]))).unwrap();
        gate = v["requests"][0]["id"].as_u64().unwrap_or(0);
        gate != 0
    });
    assert!(
        !dir.join("out.txt").exists(),
        "written before the user answered"
    );
    ok(berth(&p, &["feed", "answer", &gate.to_string(), "always"]));
    wait_for("hello turn", 10, || status(&p, &pane) == "done");
    let out = String::new();
    let all = cards(&p, &pane);
    let text_of = |kind: &str| -> Vec<String> {
        all.iter()
            .filter(|c| c["kind"] == kind)
            .map(|c| c["text"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(text_of("you"), ["hello"], "{out}");
    assert_eq!(text_of("thought"), ["thinking"]);
    // 工具调用之后再说的话是新的一张卡片。
    assert_eq!(text_of("agent"), ["Hi there", " denied:True"], "{all:?}");
    assert_eq!(text_of("plan"), ["[x] read\n[ ] write"]);
    let tool = all.iter().find(|c| c["kind"] == "tool").unwrap();
    assert_eq!(tool["title"], "Read note");
    assert_eq!(tool["status"], "completed");
    assert_eq!(tool["text"], "note body");
    assert_eq!(
        std::fs::read_to_string(dir.join("out.txt")).unwrap(),
        "written"
    );
    wait_for("done", 10, || status(&p, &pane) == "done");

    // 权限请求：pane 变 blocked，Feed 里能答；答了 agent 收到选的那个。
    let o = berth(&p, &["chat", "send", &pane, "--text", "ask"]);
    assert!(o.status.success(), "{o:?}");
    let mut feed = 0;
    wait_for("permission", 10, || {
        let v: Value = serde_json::from_str(&ok(berth(&p, &["feed", "ls", "--json"]))).unwrap();
        feed = v["requests"][0]["id"].as_u64().unwrap_or(0);
        feed != 0
    });
    assert_eq!(status(&p, &pane), "blocked");
    ok(berth(&p, &["feed", "answer", &feed.to_string(), "allow"]));
    wait_for("outcome", 10, || {
        cards(&p, &pane)
            .iter()
            .any(|c| c["kind"] == "agent" && c["text"].as_str().unwrap().contains("outcome:yes"))
    });
    let perm = cards(&p, &pane)
        .into_iter()
        .find(|c| c["kind"] == "permission" && c["title"] == "Edit a.rs")
        .unwrap();
    assert_eq!(perm["title"], "Edit a.rs");
    assert_eq!(perm["status"], "allowed");
    assert_eq!(perm["feed"], 0);

    // 画在 pane 里的记录：窗口、attach 看到的就是它。
    let screen = ok(berth(&p, &["pane", "capture", &pane, "--lines", "500"]));
    for want in [
        "› hello",
        "Hi there",
        "⏺ Read note",
        "↳ Read note：completed",
        "? Edit a.rs",
        "→ 已允许",
    ] {
        assert!(screen.contains(want), "{want:?} not in:\n{screen}");
    }
    // 键盘：在输入框里打字、回车就是发话；等批准时按 n 拒绝。
    let c = berth_client::client::Client::connect(&p, term_proto::msg::ClientKind::Cli).unwrap();
    let mut c = c;
    let key = |c: &mut berth_client::client::Client, t: &str| {
        c.input(&pane, term_proto::msg::pane_input::Event::Text(t.into()))
            .unwrap()
    };
    key(&mut c, "hey\r");
    wait_for("typed turn", 10, || {
        cards(&p, &pane)
            .iter()
            .any(|c| c["kind"] == "you" && c["text"] == "hey")
    });
    wait_for("idle again", 10, || status(&p, &pane) == "done");
    key(&mut c, "ask\r");
    wait_for("asked", 10, || status(&p, &pane) == "blocked");
    key(&mut c, "n");
    wait_for("rejected", 10, || {
        cards(&p, &pane)
            .iter()
            .any(|c| c["kind"] == "agent" && c["text"].as_str().unwrap().contains("outcome:no"))
    });
    drop(c);

    // 终端：开成一个普通 pane，等它退出，取输出。
    let out = ok(berth(
        &p,
        &["chat", "send", &pane, "--text", "term", "--wait"],
    ));
    assert!(out.contains("exit:3 True"), "{out}");

    // 编排能投到 Chat pane：送进去，这一轮结束没交回执。
    let t = ok(berth(&p, &["task", "new", "--text", "do a thing"]));
    ok(berth(&p, &["task", "send", t.trim(), "--to", &pane]));
    let waited = ok(berth(
        &p,
        &["task", "wait", t.trim(), "--timeout", "20", "--json"],
    ));
    assert!(waited.contains("\"ended\""), "{waited}");

    // agent 动不了别的 pane（只认它自己开的终端）。
    let other = ok(berth(
        &p,
        &["pane", "new", "--", "/bin/sh", "-c", "sleep 60"],
    ))
    .trim()
    .to_string();
    let out = ok(berth(
        &p,
        &[
            "chat",
            "send",
            &pane,
            "--text",
            &format!("killother:{other}"),
            "--wait",
        ],
    ));
    assert!(out.contains("kill:refused"), "{out}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(status_alive(&p, &other), Some(true));
    // agent 的字里有转义：CLI 打出来的没有（不往你的终端里注入）。
    let out = ok(berth(
        &p,
        &["chat", "send", &pane, "--text", "esc", "--wait"],
    ));
    assert!(out.contains("safe") && !out.contains('\x1b'), "{out:?}");
    // 写文件可以建新目录（在 Chat 的目录里）。
    let out = ok(berth(
        &p,
        &["chat", "send", &pane, "--text", "nested", "--wait"],
    ));
    assert!(out.contains("nested:ok"), "{out}");
    assert_eq!(
        std::fs::read_to_string(dir.join("new/dir/f.txt")).unwrap(),
        "deep"
    );
    // 一下来两个权限请求：前一个按取消答掉、它的 Feed 请求也收了；只剩后一个要答。
    ok(berth(&p, &["chat", "send", &pane, "--text", "ask2"]));
    let mut ids = Vec::new();
    wait_for("second permission", 10, || {
        let v: Value = serde_json::from_str(&ok(berth(&p, &["feed", "ls", "--json"]))).unwrap();
        ids = v["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["summary"].as_str().unwrap_or("").to_string())
            .collect();
        ids.iter().any(|s| s.contains("Second"))
    });
    assert_eq!(ids.len(), 1, "{ids:?}");
    let v: Value = serde_json::from_str(&ok(berth(&p, &["feed", "ls", "--json"]))).unwrap();
    let feed = v["requests"][0]["id"].as_u64().unwrap();
    ok(berth(&p, &["feed", "answer", &feed.to_string(), "allow"]));
    wait_for("both answered", 10, || {
        cards(&p, &pane)
            .iter()
            .any(|c| c["text"].as_str().unwrap().contains("a:cancelled b:yes"))
    });

    // agent 退出：卡片说一声，再发就拒绝。
    ok(berth(&p, &["chat", "send", &pane, "--text", "bye"]));
    wait_for("ended", 10, || {
        cards(&p, &pane)
            .iter()
            .any(|c| c["title"] == "agent 退出了")
    });
    assert!(
        !berth(&p, &["chat", "send", &pane, "--text", "again"])
            .status
            .success()
    );
    drop(d);
    let _ = std::fs::remove_dir_all(&dir);
}
