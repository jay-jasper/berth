//! `berth hook`、`berth inbox read|unread`、`berth ls` 的状态（S2a 计划 2 Task 3）。
// 大部分用例只在 Unix 上跑（pane 里是 sh 脚本）：其他平台上辅助函数没人用。
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]
mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;

struct Cleanup(berth_client::paths::Paths);

impl Drop for Cleanup {
    fn drop(&mut self) {
        shutdown(&self.0);
    }
}

fn berth_exe() -> &'static str {
    env!("CARGO_BIN_EXE_berth")
}

fn quote(s: &str) -> String {
    if cfg!(windows) {
        // 脚本经 daemon 传给 cmd.exe：嵌在参数里的引号会被转义成 cmd 不认的 `\"`。
        // 路径里没有空格时不需要引号。
        if s.contains(' ') {
            format!("\"{s}\"")
        } else {
            s.to_string()
        }
    } else {
        format!("'{s}'")
    }
}

/// 新建一个跑 `script` 的 pane，返回它的 id。
fn pane(p: &berth_client::paths::Paths, script: &str) -> String {
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(script);
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

fn status(p: &berth_client::paths::Paths, id: &str) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_str(&ok(berth(p, &["ls", "--json"]))).unwrap();
    v["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .map(|x| x["status"].clone())
        .unwrap_or(serde_json::Value::Null)
}

fn wait_state(p: &berth_client::paths::Paths, id: &str, state: &str) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = status(p, id);
        if s["state"] == state {
            return s;
        }
        assert!(
            Instant::now() < deadline,
            "never {state}: {s}\nscreen:\n{}",
            stdout(&berth(p, &["pane", "capture", id]))
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn hook_from_inside_a_pane_sets_its_status() {
    let p = paths("hk1");
    let _c = Cleanup(p.clone());
    let null = if cfg!(windows) { "nul" } else { "/dev/null" };
    let id = pane(
        &p,
        &format!(
            "{} hook UserPromptSubmit --agent claude < {null} && {}",
            quote(berth_exe()),
            sleep_cmd(30)
        ),
    );
    let s = wait_state(&p, &id, "working");
    assert_eq!(s["source"], "hook");
}

#[cfg(unix)]
#[test]
fn hook_from_a_setsid_child_is_attributed() {
    let p = paths("hk2");
    let _c = Cleanup(p.clone());
    // 另立会话的子进程（Codex 0.155+ 这样跑 hook）：父进程链不变，仍归属这个 pane。
    let id = pane(
        &p,
        &format!(
            "perl -e 'use POSIX; setsid(); exec @ARGV' {} hook UserPromptSubmit --agent claude < /dev/null; sleep 30",
            quote(berth_exe())
        ),
    );
    wait_state(&p, &id, "working");
}

#[cfg(unix)]
#[test]
fn session_start_prints_context() {
    let p = paths("hk3");
    let _c = Cleanup(p.clone());
    let id = pane(
        &p,
        &format!(
            "echo '{{\"session_id\":\"s1\"}}' | {} hook SessionStart --agent claude; sleep 30",
            quote(berth_exe())
        ),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = ok(berth(&p, &["pane", "capture", &id]));
        if text.contains(&id) {
            break;
        }
        assert!(Instant::now() < deadline, "no context printed:\n{text}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(unix)]
#[test]
fn codex_notify_payload_from_argument() {
    let p = paths("hk4");
    let _c = Cleanup(p.clone());
    let id = pane(
        &p,
        &format!(
            "{} hook notify --agent codex '{{\"type\":\"agent-turn-complete\"}}' < /dev/null; sleep 30",
            quote(berth_exe())
        ),
    );
    wait_state(&p, &id, "done");
}

#[test]
fn hook_without_daemon_is_silent() {
    let p = paths("hk5");
    let start = Instant::now();
    let o = Command::new(berth_exe())
        .args(["hook", "Stop", "--agent", "claude"])
        .envs(envs(&p))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(o.stdout.is_empty(), "{o:?}");
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "{:?}",
        start.elapsed()
    );
}

#[cfg(unix)]
#[test]
fn inbox_read_and_unread() {
    let p = paths("hk6");
    let _c = Cleanup(p.clone());
    let b = quote(berth_exe());
    let id = pane(
        &p,
        &format!(
            "{b} hook UserPromptSubmit --agent claude < /dev/null; {b} hook Stop --agent claude < /dev/null; sleep 30"
        ),
    );
    let s = wait_state(&p, &id, "done");
    assert_eq!(
        (s["turn"].as_u64(), s["unread"].as_bool()),
        (Some(1), Some(true))
    );
    ok(berth(&p, &["inbox", "read", &id]));
    assert_eq!(status(&p, &id)["seen_turn"], 1);
    ok(berth(&p, &["inbox", "unread", &id]));
    assert_eq!(status(&p, &id)["seen_turn"], 0);
    let o = berth(&p, &["inbox", "read", "nope"]);
    assert_eq!(o.status.code(), Some(4));
}
