mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use common::*;

/// 测试结束时停掉自动拉起的 daemon。
struct Cleanup(berthd::paths::Paths);

impl Drop for Cleanup {
    fn drop(&mut self) {
        shutdown(&self.0);
    }
}

/// `berth mcp`：握手、列工具、调工具（列 pane、新建 pane、读屏幕）；回答 Feed 这种不暴露。
#[test]
fn mcp_server_drives_berth() {
    let p = paths("mcp");
    let _c = Cleanup(p.clone());
    let mut child = Command::new(env!("CARGO_BIN_EXE_berth"))
        .arg("mcp")
        .envs(envs(&p))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut call =
        |stdin: &mut std::process::ChildStdin, v: serde_json::Value| -> serde_json::Value {
            writeln!(stdin, "{v}").unwrap();
            stdin.flush().unwrap();
            let mut line = String::new();
            out.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"))
        };
    let init = call(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}
        }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "berth", "{init}");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    // 通知没有回复：下一条请求的回复才是下一行。
    writeln!(
        stdin,
        "{}",
        serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    )
    .unwrap();
    let list = call(
        &mut stdin,
        serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for want in [
        "list_panes",
        "new_pane",
        "capture",
        "send_input",
        "prompt_agent",
        "diff",
        "inbox",
        "notify",
        "stats",
    ] {
        assert!(names.contains(&want), "{want} missing: {names:?}");
    }
    assert!(
        !names
            .iter()
            .any(|n| n.contains("answer") || n.contains("approve")),
        "{names:?}"
    );
    let argv = sh(&format!("echo mcp-hello; {}", sleep_cmd(30)));
    let made = call(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "new_pane", "arguments": {"command": argv}}
        }),
    );
    assert_ne!(made["result"]["isError"], true, "{made}");
    let pane = made["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .trim()
        .to_string();
    let mut screen = String::new();
    for _ in 0..50 {
        let got = call(
            &mut stdin,
            serde_json::json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "capture", "arguments": {"pane": pane}}
            }),
        );
        screen = got["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if screen.contains("mcp-hello") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(screen.contains("mcp-hello"), "{screen}");
    let panes = call(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": {"name": "list_panes", "arguments": {}}
        }),
    );
    assert!(
        panes["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(&pane),
        "{panes}"
    );
    // 不认得的工具：报错（isError），不是协议错误。
    let bad = call(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": {"name": "answer_feed", "arguments": {}}
        }),
    );
    assert!(
        bad["result"]["isError"] == true || bad["error"].is_object(),
        "{bad}"
    );
    drop(stdin);
    let _ = child.wait();
}
