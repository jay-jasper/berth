//! 工作区的放手程度（ADE F4）：放手的工作区里 Chat 的 agent 写文件不再先问；pane 里的程序不能改档位。
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use serde_json::Value;

const AGENT: &str = r#"
import json, sys, os
def send(m):
    sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()
def say(t):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1",
          "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}}})
cwd = None; pending = {}
for line in sys.stdin:
    m = json.loads(line)
    method, i, p = m.get("method"), m.get("id"), m.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": i, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        cwd = p["cwd"]; send({"jsonrpc": "2.0", "id": i, "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "id": 700, "method": "fs/write_text_file",
              "params": {"sessionId": "s1", "path": os.path.join(cwd, "out.txt"), "content": "hi"}})
        pending[700] = i
    elif i in pending and "method" not in m:
        say("write:" + ("err" if m.get("error") else "ok"))
        send({"jsonrpc": "2.0", "id": pending.pop(i), "result": {"stopReason": "end_turn"}})
"#;

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[test]
fn a_hands_off_workspace_lets_the_agent_write_without_asking() {
    if !std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .is_ok_and(|s| s.success())
    {
        return;
    }
    // 测试里没有终端：像批准仓库命令的测试一样让 daemon 不看终端（pane 里的照样拒绝）。
    let d = start_daemon_with("levels", &[("BERTH_APPROVE_WITHOUT_TTY", "1")]);
    let p = d.paths.clone();
    let dir = std::env::temp_dir().join(format!("blevels{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    std::fs::write(dir.join("agent.py"), AGENT).unwrap();
    let chat = ok(berth(
        &p,
        &[
            "chat",
            "new",
            "--cwd",
            dir.to_str().unwrap(),
            "--",
            "python3",
            dir.join("agent.py").to_str().unwrap(),
        ],
    ))
    .trim()
    .to_string();
    // Chat 所在的工作区。
    let mut ws = String::new();
    wait_for("the chat's workspace", 20, || {
        let all: Value =
            serde_json::from_str(&ok(berth(&p, &["workspace", "ls", "--json"]))).unwrap();
        ws = all
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["path"] == dir.to_str().unwrap())
            .and_then(|w| w["id"].as_str())
            .unwrap_or("")
            .to_string();
        !ws.is_empty()
    });
    // pane 里的程序不能改档位。
    let script = format!(
        "'{}' workspace level {ws} free; echo rc=$?; sleep 30",
        env!("CARGO_BIN_EXE_berth")
    );
    let inside = ok(berth(&p, &["pane", "new", "--", "/bin/sh", "-c", &script]))
        .trim()
        .to_string();
    wait_for("refused inside a pane", 20, || {
        let s = ok(berth(&p, &["pane", "capture", &inside]));
        s.contains("rc=") && !s.contains("rc=0")
    });
    // 人改成放手：agent 写文件不再先问。
    ok(berth(&p, &["workspace", "level", &ws, "free"]));
    let listed = ok(berth(&p, &["workspace", "ls"]));
    assert!(
        listed.contains("free") || listed.contains("放手"),
        "{listed}"
    );
    ok(berth(&p, &["chat", "send", &chat, "--text", "go"]));
    wait_for("written without asking", 20, || {
        ok(berth(&p, &["chat", "read", &chat])).contains("write:ok")
    });
    assert_eq!(std::fs::read_to_string(dir.join("out.txt")).unwrap(), "hi");
}

/// 窗口菜单改的是 worktree 的工作区（wt:<id>）：worktree 里开的 Chat 要归到它下面，档位才管得到它。
#[test]
fn a_chat_in_a_worktree_follows_the_worktree_level() {
    if !std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .is_ok_and(|s| s.success())
    {
        return;
    }
    let d = start_daemon_with("levels-wt", &[("BERTH_APPROVE_WITHOUT_TTY", "1")]);
    let p = d.paths.clone();
    let base = std::env::temp_dir().join(format!("blevelswt{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("repo")).unwrap();
    let base = base.canonicalize().unwrap();
    let repo = base.join("repo");
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    let path = ok(berth(
        &p,
        &[
            "worktree",
            "new",
            "--branch",
            "wt1",
            "--repo",
            repo.to_str().unwrap(),
        ],
    ))
    .trim()
    .to_string();
    let wts: Value = serde_json::from_str(&ok(berth(
        &p,
        &["worktree", "ls", "--json", "--repo", repo.to_str().unwrap()],
    )))
    .unwrap();
    let id = wts["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["branch"] == "wt1")
        .and_then(|w| w["id"].as_str())
        .unwrap()
        .to_string();
    std::fs::write(base.join("agent.py"), AGENT).unwrap();
    let chat = ok(berth(
        &p,
        &[
            "chat",
            "new",
            "--cwd",
            &path,
            "--",
            "python3",
            base.join("agent.py").to_str().unwrap(),
        ],
    ))
    .trim()
    .to_string();
    ok(berth(
        &p,
        &["workspace", "level", &format!("wt:{id}"), "free"],
    ));
    ok(berth(&p, &["chat", "send", &chat, "--text", "go"]));
    wait_for("written without asking", 20, || {
        ok(berth(&p, &["chat", "read", &chat])).contains("write:ok")
    });
}
