//! 工作区与标签（工作区与标签页规格）：`berth tab` / `berth workspace`，标签跨 daemon 重启，退出的 pane 留在标签里，
//! 在 pane 里运行时只能动自己的工作区。
#![cfg(unix)]

mod common;

use common::*;
use std::time::{Duration, Instant};

fn json(o: std::process::Output) -> serde_json::Value {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap()
}

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("berth-tabs-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

/// 在一个目录里开一个 pane，返回 (pane id, 工作区 id)。
fn pane_in(p: &berth_client::paths::Paths, d: &std::path::Path, cmd: &str) -> (String, String) {
    let pane = ok(berth(
        p,
        &[
            "pane",
            "new",
            "--cwd",
            d.to_str().unwrap(),
            "--",
            "/bin/sh",
            "-c",
            cmd,
        ],
    ))
    .trim()
    .to_string();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let ws = json(berth(p, &["workspace", "ls", "--json"]));
        let hit = ws
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["path"] == d.to_str().unwrap());
        if let Some(w) = hit {
            return (pane, w["id"].as_str().unwrap().to_string());
        }
        assert!(Instant::now() < deadline, "no workspace for {d:?}: {ws}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn tabs(p: &berth_client::paths::Paths, ws: &str) -> Vec<serde_json::Value> {
    json(berth(p, &["tab", "ls", "--workspace", ws, "--json"]))
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn tab_new_and_ls() {
    let d = start_daemon("tabnew");
    let p = &d.paths;
    let (pane, ws) = pane_in(p, &dir("a"), &sleep_cmd(30));
    let t = tabs(p, &ws);
    assert_eq!(t.len(), 1);
    assert_eq!(
        (t[0]["kind"].as_str(), t[0]["active"].as_bool()),
        (Some("terminal"), Some(true))
    );
    assert_eq!(t[0]["panes"], serde_json::json!([pane]));
    let out = ok(berth(
        p,
        &[
            "tab",
            "new",
            "--workspace",
            &ws,
            "--",
            "/bin/sh",
            "-c",
            &sleep_cmd(30),
        ],
    ));
    let new_tab = out.split_whitespace().next().unwrap().to_string();
    let t = tabs(p, &ws);
    assert_eq!(t.len(), 2);
    assert!(
        t.iter()
            .any(|x| x["id"] == new_tab.as_str() && x["active"] == true),
        "{t:?}"
    );
    // 换名字、切回第一个、关掉新的。
    ok(berth(p, &["tab", "rename", &new_tab, "dev"]));
    let first = t[0]["id"].as_str().unwrap().to_string();
    ok(berth(p, &["tab", "select", &first]));
    let t = tabs(p, &ws);
    assert!(t.iter().any(|x| x["title"] == "dev"));
    assert!(
        t.iter()
            .any(|x| x["id"] == first.as_str() && x["active"] == true)
    );
}

#[test]
fn tab_open_file_with_line() {
    let d = start_daemon("tabfile");
    let p = &d.paths;
    let root = dir("b");
    std::fs::write(root.join("a.rs"), "fn main() {}\n").unwrap();
    let (_, ws) = pane_in(p, &root, &sleep_cmd(30));
    let file = format!("{}:3", root.join("a.rs").display());
    ok(berth(p, &["tab", "open", &file, "--workspace", &ws]));
    let t = tabs(p, &ws);
    let f = t.iter().find(|x| x["kind"] == "file").expect("file tab");
    assert_eq!(
        (f["line"].as_u64(), f["path"].as_str()),
        (Some(3), root.join("a.rs").to_str())
    );
    // 改动标签。
    let pane = t[0]["panes"][0].as_str().unwrap().to_string();
    ok(berth(
        p,
        &["tab", "new", "--workspace", &ws, "--review", &pane],
    ));
    assert!(tabs(p, &ws).iter().any(|x| x["kind"] == "review"));
}

#[test]
fn agents_cannot_touch_other_workspaces() {
    let d = start_daemon("tabscope");
    let p = &d.paths;
    let (_, ws_b) = pane_in(p, &dir("c2"), &sleep_cmd(30));
    let tab_b = tabs(p, &ws_b)[0]["id"].as_str().unwrap().to_string();
    // 真的在 pane 里运行（daemon 按进程认 pane），把出错信息写进文件看。
    let out = dir("c1").join("err.txt");
    let berth_bin = env!("CARGO_BIN_EXE_berth");
    let script = format!(
        "'{berth_bin}' tab close {tab_b} 2> '{}'; sleep 30",
        out.display()
    );
    let _ = pane_in(p, &dir("c1"), &script);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&out).is_ok_and(|t| !t.is_empty()) {
        assert!(Instant::now() < deadline, "no error written");
        std::thread::sleep(Duration::from_millis(100));
    }
    let err = std::fs::read_to_string(&out).unwrap();
    assert!(err.contains("工作区") || err.contains("workspace"), "{err}");
    assert_eq!(tabs(p, &ws_b).len(), 1);
}

#[test]
fn exited_panes_stay_in_their_tab_and_tabs_survive_a_restart() {
    let mut d = start_daemon("tabkeep");
    let p = d.paths.clone();
    let (pane, ws) = pane_in(&p, &dir("d"), "true");
    // 进程退出了：标签与 pane 还在。
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let ls = json(berth(&p, &["ls", "--json"]));
        let gone = ls["panes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == pane.as_str() && x["alive"] == false);
        if gone {
            break;
        }
        assert!(Instant::now() < deadline, "pane did not exit: {ls}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(tabs(&p, &ws)[0]["panes"], serde_json::json!([pane]));
    // 开一个还在跑的，停掉 daemon（pane 继续跑）再起来：标签都在。
    let (live, _) = pane_in(&p, &dir("d"), &sleep_cmd(60));
    let before = tabs(&p, &ws);
    ok(berth(&p, &["daemon", "stop"]));
    d.forget();
    let d2 = restart_daemon(&p);
    let after = tabs(&d2.paths, &ws);
    assert_eq!(after.len(), before.len(), "{after:?}");
    assert!(after.iter().any(|t| {
        t["panes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == live.as_str())
    }));
}

#[test]
fn only_windows_change_splits() {
    use berth_client::client::Client;
    use term_proto::msg::{ClientKind, TabSetLayout, WindowLayout, command_envelope::Command};
    let d = start_daemon("tabsplit");
    let p = &d.paths;
    let (_, ws) = pane_in(p, &dir("s"), &sleep_cmd(30));
    let tab = tabs(p, &ws)[0]["id"].as_str().unwrap().to_string();
    let mut c = Client::connect(p, ClientKind::Cli).unwrap();
    let r = c
        .command(Command::TabSetLayout(TabSetLayout {
            tab,
            layout: Some(WindowLayout::default()),
        }))
        .unwrap();
    assert!(
        matches!(
            r.reply,
            Some(term_proto::msg::command_reply::Reply::Rejected(_))
        ),
        "{r:?}"
    );
}

/// 范围不靠环境变量：pane 里 unset BERTH_PANE_ID 也出不了自己的工作区（daemon 按进程认 pane）。
#[test]
fn unsetting_the_pane_id_does_not_escape_the_scope() {
    let d = start_daemon("tabscope2");
    let p = &d.paths;
    let (_, ws_b) = pane_in(p, &dir("e2"), &sleep_cmd(30));
    let tab_b = tabs(p, &ws_b)[0]["id"].as_str().unwrap().to_string();
    let berth_bin = env!("CARGO_BIN_EXE_berth");
    let script = format!("env -u BERTH_PANE_ID '{berth_bin}' tab close {tab_b}; sleep 30");
    let _ = pane_in(p, &dir("e1"), &script);
    std::thread::sleep(Duration::from_secs(2));
    let all = json(berth(p, &["workspace", "ls", "--json"]));
    let still = all
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["id"] == ws_b.as_str() && w["tabs"] == 1);
    assert!(still, "the other workspace's tab is still there: {all}");
}
