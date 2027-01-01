//! `berth ai`：状态不露 key、key 只从标准输入收、列模型 / 测试连接只调列模型接口（本地假服务器，不发真实请求）。

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

fn store(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("baicli{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn ai(store: &std::path::Path, args: &[&str], stdin: &str) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_berth"))
        .arg("ai")
        .args(args)
        .env("BERTH_AI_MEMORY_STORE", store)
        // 不跑这台机器上真装着的 agent 命令行。
        .env("PATH", std::env::temp_dir().join("berth-no-such-dir"))
        .env_remove("OPENAI_API_KEY")
        .env_remove("DEEPSEEK_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    c.wait_with_output().unwrap()
}

/// 假的 OpenAI 兼容服务器：每个连接回同一个 (状态, 体)，记下请求行与头。
fn fake(status: u16, body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", l.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { return };
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            s.lock().unwrap().push(head);
            let _ = write!(
                c,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, seen)
}

#[test]
fn status_never_prints_a_key() {
    let st = store("status");
    let set = ai(&st, &["key", "set", "openai"], "sk-secret-value-1234\n");
    assert!(set.status.success(), "{set:?}");
    let out = ai(&st, &["status", "--json"], "");
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("secret"), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let openai = v["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "openai")
        .unwrap()
        .clone();
    assert_eq!(openai["last4"], "1234");
    assert_eq!(openai["source"], "keychain");
    assert_eq!(openai["ok"], true);
    let rm = ai(&st, &["key", "rm", "openai"], "");
    assert!(rm.status.success());
    let _ = std::fs::remove_dir_all(&st);
}

#[test]
fn key_set_refuses_argument_keys() {
    let st = store("arg");
    let out = ai(&st, &["key", "set", "openai", "sk-xxx"], "");
    assert!(!out.status.success());
    assert!(!st.join("openai").exists());
}

#[test]
fn models_and_test_use_the_list_endpoint() {
    let st = store("models");
    let (base, seen) = fake(
        200,
        r#"{"object":"list","data":[{"id":"m-a"},{"id":"m-b"}]}"#,
    );
    ai(&st, &["key", "set", "deepseek"], "sk-test-abcdef\n");
    let m = ai(
        &st,
        &["models", "deepseek", "--base-url", &base, "--json"],
        "",
    );
    assert!(m.status.success(), "{m:?}");
    let v: serde_json::Value = serde_json::from_slice(&m.stdout).unwrap();
    assert_eq!(v["models"], serde_json::json!(["m-a", "m-b"]));
    let t = ai(
        &st,
        &["test", "deepseek", "--base-url", &base, "--json"],
        "",
    );
    let v: serde_json::Value = serde_json::from_slice(&t.stdout).unwrap();
    assert_eq!(v, serde_json::json!({ "ok": true, "models": 2 }));
    let seen = seen.lock().unwrap().clone();
    assert!(
        seen.iter().all(|h| h.starts_with("GET /v1/models ")),
        "{seen:?}"
    );
    assert!(
        seen[0]
            .to_lowercase()
            .contains("authorization: bearer sk-test-abcdef")
    );
    let _ = std::fs::remove_dir_all(&st);
}

#[test]
fn test_reports_a_bad_key_in_words() {
    let st = store("bad");
    let (base, _) = fake(401, r#"{"error":{"message":"invalid api key"}}"#);
    let t = ai(&st, &["test", "openai", "--base-url", &base, "--json"], "");
    assert!(t.status.success(), "{t:?}");
    let v: serde_json::Value = serde_json::from_slice(&t.stdout).unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("key"), "{v}");
}

#[test]
fn test_gives_up_on_a_silent_server_in_time() {
    let st = store("silent");
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", l.local_addr().unwrap());
    std::thread::spawn(move || {
        let _held = l.accept();
        std::thread::sleep(std::time::Duration::from_secs(30));
    });
    let started = std::time::Instant::now();
    let t = ai(&st, &["test", "openai", "--base-url", &base, "--json"], "");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    let v: serde_json::Value = serde_json::from_slice(&t.stdout).unwrap();
    assert_eq!(v["ok"], false, "{v}");
}

#[test]
fn claude_keys_are_not_taken_into_the_keychain() {
    let st = store("claude");
    let out = ai(&st, &["key", "set", "claude"], "sk-ant-xxxxxxxx\n");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("ant auth login"));
    assert!(!st.join("claude").exists());
}
