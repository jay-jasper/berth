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
    // 等它连上（CI 负载高时 500 毫秒不够：没有在线客户端时 daemon 不出卡片）
    std::thread::sleep(Duration::from_secs(2));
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
        // 文件先建出来、后写进去：空的是还没写完。
        let rc = std::fs::read_to_string(dir.join("rc"));
        if let Some(rc) = rc.ok().filter(|rc| !rc.is_empty()) {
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
    // PostToolUse 带着同一次调用的工具与输入
    // 测试看到卡片之后（建了 go 文件）才发，不靠固定的等待时间。
    let go = d.join("go");
    let prefix = format!(
        "(while [ ! -f '{}' ]; do sleep 0.1; done; printf '%s' '{}' | '{}' hook PostToolUse --agent claude) & ",
        go.display(),
        perm_payload(),
        berth_exe()
    );
    hook_pane(&p, &d, "PermissionRequest", &perm_payload(), &prefix, "");
    let f = wait_feed(&p, 1);
    let id = f[0]["id"].to_string();
    std::fs::write(&go, "").unwrap();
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

#[test]
fn permission_request_for_plan_tool_returns_at_once() {
    // PreToolUse 已经处理计划 / 提问工具：它们的 PermissionRequest 立即「无决定」（审查 C1）。
    let p = paths("fd9");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("9");
    let plan = json!({"tool_name":"ExitPlanMode","tool_input":{"plan":"# P"}}).to_string();
    hook_pane(&p, &d, "PermissionRequest", &plan, "", "");
    assert_eq!(wait_done(&d, 5), ("0".into(), String::new()));
    let d = tmp("9b");
    hook_pane(&p, &d, "PermissionRequest", "not json", "", "");
    assert_eq!(wait_done(&d, 5), ("0".into(), String::new()));
}

#[test]
fn agent_cannot_answer_its_own_request() {
    // pane 里的进程（被注入的 agent）不能批准自己的请求（审查 I1）。
    let p = paths("fd10");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("10");
    let prefix = format!(
        "(sleep 2; '{}' feed answer 1 allow; echo \"$?\" > '{}') & ",
        berth_exe(),
        d.join("ans").display()
    );
    hook_pane(&p, &d, "PermissionRequest", &perm_payload(), &prefix, "");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !d.join("ans").exists() {
        assert!(Instant::now() < deadline, "self-answer never ran");
        std::thread::sleep(Duration::from_millis(100));
    }
    let rc = std::fs::read_to_string(d.join("ans")).unwrap();
    assert_ne!(rc.trim(), "0");
    assert!(not_done(&d));
    assert_eq!(feed_ls(&p).len(), 1);
    ok(berth(&p, &["feed", "answer", "1", "deny"]));
    assert_eq!(wait_done(&d, 5).0, "0");
}

#[test]
fn focusing_the_pane_releases_pending() {
    // 卡片挂着时用户转去看那个 pane：交还给 agent 自己的界面（审查 I4）。
    use berth_client::client::Client;
    use term_proto::msg::command_envelope::Command as Cmd;
    use term_proto::msg::{ClientKind, SetFocus};
    let p = paths("fd11");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("11");
    let id = hook_pane(&p, &d, "PermissionRequest", &perm_payload(), "", "");
    wait_feed(&p, 1);
    let mut app = Client::connect(&p, ClientKind::App).unwrap();
    app.command(Cmd::SetFocus(SetFocus { pane: id })).unwrap();
    assert_eq!(wait_done(&d, 5), ("0".into(), String::new()));
    assert!(feed_ls(&p).is_empty());
}

#[test]
fn questions_the_card_cannot_answer_return_at_once() {
    // 多选 / 多个问题：卡片答不了，直接交还（审查 I4）。
    let p = paths("fd12");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("12");
    let payload = json!({"tool_name":"AskUserQuestion","tool_input":{"questions":[
        {"question":"Which?","header":"H","options":[{"label":"A","description":""}],"multiSelect":true}]}})
    .to_string();
    hook_pane(&p, &d, "PreToolUse", &payload, "", "");
    assert_eq!(wait_done(&d, 5), ("0".into(), String::new()));
    assert!(feed_ls(&p).is_empty());
}

#[test]
fn post_tool_use_of_another_tool_keeps_card() {
    // 并行工具里别的调用完成了，不收起这张卡片（审查 I5）。
    let p = paths("fd13");
    let mut c = Cleanup(p.clone(), vec![]);
    ok(berth(&p, &["ls"]));
    c.1.push(follower(&p));
    let d = tmp("13");
    let other = json!({"tool_name":"Read","tool_input":{"file_path":"/x"}}).to_string();
    let prefix = format!(
        "(sleep 2; printf '%s' '{other}' | '{}' hook PostToolUse --agent claude) & ",
        berth_exe()
    );
    hook_pane(&p, &d, "PermissionRequest", &perm_payload(), &prefix, "");
    wait_feed(&p, 1);
    std::thread::sleep(Duration::from_secs(3));
    assert!(not_done(&d));
    assert_eq!(feed_ls(&p).len(), 1);
}
