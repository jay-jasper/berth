//! Feed：`berth hook … --wait` 挂起与回答（S2b 计划 2 Task 3）。pane 里用 sh 脚本，只在 Unix 上测。
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use berth_client::paths::Paths;
use common::*;
use serde_json::{Value, json};

struct Cleanup(Paths, Vec<Child>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for c in &mut self.1 {
            let _ = c.kill();
            let _ = c.wait();
        }
        shutdown(&self.0);
    }
}

fn berth_exe() -> &'static str {
    env!("CARGO_BIN_EXE_berth")
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bfeed{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 一直在线的客户端（`berth inbox --follow`）。
fn follower(p: &Paths) -> Child {
    let c = Command::new(berth_exe())
        .args(["inbox", "--follow"])
        .envs(envs(p))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // 等它连上
    std::thread::sleep(Duration::from_millis(500));
    c
}

fn perm_payload() -> String {
    json!({"tool_name":"Bash","tool_input":{"command":"rm -rf build"},
        "permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"rm -rf build"}],"behavior":"allow","destination":"localSettings"}]})
    .to_string()
}

/// pane 里：`[prefix] printf payload | [wrap] berth hook EVENT --wait > dir/out; echo RC > dir/rc`。
fn hook_pane(
    p: &Paths,
    dir: &Path,
    event: &str,
    payload: &str,
    prefix: &str,
    wrap: &str,
) -> String {
    let script = format!(
        "{prefix}printf '%s' '{payload}' | {wrap}'{b}' hook {event} --agent claude --wait > '{out}'; echo \"$?\" > '{rc}'; sleep 30",
        b = berth_exe(),
        out = dir.join("out").display(),
        rc = dir.join("rc").display(),
    );
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(&script);
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

/// 等 hook 返回：(退出码, stdout)。
fn wait_done(dir: &Path, secs: u64) -> (String, String) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Ok(rc) = std::fs::read_to_string(dir.join("rc")) {
            let out = std::fs::read_to_string(dir.join("out")).unwrap_or_default();
            return (rc.trim().to_string(), out);
        }
        assert!(Instant::now() < deadline, "hook did not return");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn feed_ls(p: &Paths) -> Vec<Value> {
    let v: Value = serde_json::from_str(&ok(berth(p, &["feed", "ls", "--json"]))).unwrap();
    v["requests"].as_array().unwrap().clone()
}

fn wait_feed(p: &Paths, n: usize) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let f = feed_ls(p);
        if f.len() == n {
            return f;
        }
        assert!(Instant::now() < deadline, "feed never had {n}: {f:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn not_done(dir: &Path) -> bool {
    !dir.join("rc").exists()
}

#[test]
fn no_client_means_no_decision() {
    let p = paths("fd1");
    let _c = Cleanup(p.clone(), vec![]);
    let d = tmp("1");
    hook_pane(&p, &d, "PermissionRequest", &perm_payload(), "", "");
    assert_eq!(wait_done(&d, 5), ("0".into(), String::new()));
    assert!(feed_ls(&p).is_empty());
}

#[test]
fn answer_allow_reaches_the_hook() {
    let p = paths("fd2");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("2");
    hook_pane(&p, &d, "PermissionRequest", &perm_payload(), "", "");
    let f = wait_feed(&p, 1);
    assert_eq!(f[0]["kind"], "permission");
    assert!(f[0]["summary"].as_str().unwrap().contains("rm -rf build"));
    assert_eq!(f[0]["can_always"], true);
    assert!(not_done(&d));
    let id = f[0]["id"].to_string();
    ok(berth(&p, &["feed", "answer", &id, "always"]));
    let (rc, out) = wait_done(&d, 5);
    assert_eq!(rc, "0");
    let v: Value = serde_json::from_str(&out).unwrap();
    let dec = &v["hookSpecificOutput"]["decision"];
    assert_eq!(dec["behavior"], "allow");
    assert_eq!(dec["updatedPermissions"][0]["destination"], "localSettings");
    assert!(feed_ls(&p).is_empty());
    // 第一个回答生效，之后的被拒
    assert_eq!(
        berth(&p, &["feed", "answer", &id, "deny"]).status.code(),
        Some(4)
    );
}

#[test]
fn question_answer_is_written_back() {
    let p = paths("fd3");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("3");
    let payload = json!({"tool_name":"AskUserQuestion","tool_input":{"questions":[
        {"question":"Which?","header":"H","options":[{"label":"A","description":""},{"label":"B","description":""}],"multiSelect":false}]}})
    .to_string();
    hook_pane(&p, &d, "PreToolUse", &payload, "", "");
    let f = wait_feed(&p, 1);
    assert_eq!(f[0]["kind"], "question");
    assert_eq!(f[0]["questions"][0]["options"], json!(["A", "B"]));
    let id = f[0]["id"].to_string();
    ok(berth(
        &p,
        &["feed", "answer", &id, "allow", "--answer", "Which?=B"],
    ));
    let (_, out) = wait_done(&d, 5);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["hookSpecificOutput"]["updatedInput"]["answers"]["Which?"],
        "B"
    );
}

#[test]
fn answered_in_terminal_withdraws_card() {
    let p = paths("fd4");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("4");
    // 挂起后，同一个 pane 里来了 PostToolUse（用户在 agent 自己的界面里答了）
    let prefix = format!(
        "(sleep 2; '{}' hook PostToolUse --agent claude < /dev/null) & ",
        berth_exe()
    );
    hook_pane(&p, &d, "PermissionRequest", &perm_payload(), &prefix, "");
    let f = wait_feed(&p, 1);
    let id = f[0]["id"].to_string();
    assert_eq!(wait_done(&d, 10), ("0".into(), String::new()));
    assert!(feed_ls(&p).is_empty());
    assert_eq!(
        berth(&p, &["feed", "answer", &id, "allow"]).status.code(),
        Some(4)
    );
}

#[test]
fn hook_disconnect_withdraws_card() {
    let p = paths("fd5");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("5");
    hook_pane(
        &p,
        &d,
        "PermissionRequest",
        &perm_payload(),
        "",
        "perl -e 'alarm 2; exec @ARGV' ",
    );
    wait_feed(&p, 1);
    wait_done(&d, 10);
    wait_feed(&p, 0);
}

#[test]
fn feed_times_out() {
    let mut daemon = start_daemon_with("fd6", &[("BERTH_FEED_TIMEOUT_MS", "1500")]);
    let p = daemon.paths.clone();
    let mut c = Cleanup(p.clone(), vec![]);
    c.1.push(follower(&p));
    let d = tmp("6");
    hook_pane(&p, &d, "PermissionRequest", &perm_payload(), "", "");
    wait_feed(&p, 1);
    assert_eq!(wait_done(&d, 6), ("0".into(), String::new()));
    assert!(feed_ls(&p).is_empty());
    drop(c);
    daemon.kill();
}

#[test]
fn watched_pane_gets_no_decision() {
    use berth_client::client::Client;
    use term_proto::msg::command_envelope::Command as Cmd;
    use term_proto::msg::{ClientKind, SetFocus};
    let p = paths("fd7");
    let _c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    let d = tmp("7");
    let id = hook_pane(
        &p,
        &d,
        "PermissionRequest",
        &perm_payload(),
        "sleep 2; ",
        "",
    );
    let mut app = Client::connect(&p, ClientKind::App).unwrap();
    app.command(Cmd::SetFocus(SetFocus { pane: id })).unwrap();
    assert_eq!(wait_done(&d, 6), ("0".into(), String::new()));
    assert!(feed_ls(&p).is_empty());
}

#[test]
fn daemon_gone_means_no_decision() {
    let p = paths("fd8");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("8");
    hook_pane(&p, &d, "PermissionRequest", &perm_payload(), "", "");
    wait_feed(&p, 1);
    ok(berth(&p, &["daemon", "stop"]));
    assert_eq!(wait_done(&d, 10), ("0".into(), String::new()));
}
