//! 收件箱：daemon 接线、`berth notify`、`berth inbox`（S2b 计划 1 Task 3、4）。
// 大部分用例只在 Unix 上跑（pane 里是 sh 脚本）：其他平台上辅助函数没人用。
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]
mod common;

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

fn pane(p: &berth_client::paths::Paths, script: &str) -> String {
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(script);
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

fn items(p: &berth_client::paths::Paths, extra: &[&str]) -> Vec<serde_json::Value> {
    let mut args = vec!["inbox", "--json"];
    args.extend_from_slice(extra);
    let v: serde_json::Value = serde_json::from_str(&ok(berth(p, &args))).unwrap();
    v["items"].as_array().unwrap().clone()
}

fn wait_items(
    p: &berth_client::paths::Paths,
    what: &str,
    f: impl Fn(&[serde_json::Value]) -> bool,
) -> Vec<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let it = items(p, &[]);
        if f(&it) {
            return it;
        }
        assert!(Instant::now() < deadline, "never {what}: {it:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn turn_done_from_hook_lands_in_inbox() {
    let p = paths("ib1");
    let _c = Cleanup(p.clone());
    let null = if cfg!(windows) { "nul" } else { "/dev/null" };
    let b = quote(berth_exe());
    let id = pane(
        &p,
        &format!(
            "{b} hook UserPromptSubmit --agent claude < {null} && {b} hook Stop --agent claude < {null} && {}",
            sleep_cmd(30)
        ),
    );
    let it = wait_items(&p, "done item", |it| it.iter().any(|i| i["kind"] == "done"));
    let i = it.iter().find(|i| i["kind"] == "done").unwrap();
    assert_eq!(
        (i["origin"].as_str(), i["pane"].as_str()),
        (Some("hook"), Some(id.as_str()))
    );
    assert_eq!(i["read"], false);
}

#[test]
fn notify_from_cli() {
    let p = paths("ib2");
    let _c = Cleanup(p.clone());
    let id = pane(&p, &sleep_cmd(30));
    ok(berth(&p, &["notify", "--pane", &id, "部署", "完成"]));
    let it = items(&p, &[]);
    assert_eq!(it.len(), 1, "{it:?}");
    assert_eq!(
        (
            it[0]["kind"].as_str(),
            it[0]["origin"].as_str(),
            it[0]["title"].as_str(),
            it[0]["body"].as_str()
        ),
        (
            Some("notification"),
            Some("cli"),
            Some("部署"),
            Some("完成")
        )
    );
    assert_eq!(
        berth(&p, &["notify", "--pane", "nope", "x"]).status.code(),
        Some(4)
    );
}

#[cfg(unix)]
#[test]
fn osc_notification_from_terminal() {
    let p = paths("ib3");
    let _c = Cleanup(p.clone());
    pane(
        &p,
        "printf '\\033]777;notify;T;B\\007'; printf '\\033]777;notify;T2;B2\\007'; sleep 30",
    );
    let it = wait_items(&p, "terminal item", |it| !it.is_empty());
    std::thread::sleep(Duration::from_millis(500));
    let it2 = items(&p, &[]);
    assert_eq!(it2.len(), 1, "rate limited: {it2:?}");
    assert_eq!(
        (
            it[0]["origin"].as_str(),
            it[0]["title"].as_str(),
            it[0]["body"].as_str()
        ),
        (Some("terminal"), Some("T"), Some("B"))
    );
}

#[cfg(unix)]
#[test]
fn hooked_agent_osc_is_suppressed() {
    let p = paths("ib4");
    let _c = Cleanup(p.clone());
    // 等 daemon 应用了 hook（状态变成「在跑」）之后才发 OSC：hook 命令最多等 2 秒，
    // CI 负载高时可能先返回，OSC 就会赶在 hook 前面（不是这里要测的东西）。
    // 在一个不是仓库的临时目录里跑，开回合时不去快照任何仓库。
    let dir = std::env::temp_dir().join(format!("berth-ib4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let go = dir.join("go");
    let id = pane(
        &p,
        &format!(
            "cd {}; {} hook UserPromptSubmit --agent claude < /dev/null; while [ ! -f go ]; do sleep 0.1; done; printf '\\033]9;hi\\007'; echo MARK; sleep 30",
            quote(dir.to_str().unwrap()),
            quote(berth_exe())
        ),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let all: serde_json::Value =
            serde_json::from_str(&ok(berth(&p, &["ls", "--json"]))).unwrap();
        let v = all["panes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == id.as_str())
            .map(|x| x["status"].clone())
            .unwrap_or_default();
        if v["state"] == "working" {
            break;
        }
        assert!(Instant::now() < deadline, "agent not working: {v}");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::fs::write(&go, "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ok(berth(&p, &["pane", "capture", &id])).contains("MARK") {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(300));
    let it = items(&p, &[]);
    assert!(!it.iter().any(|i| i["kind"] == "notification"), "{it:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inbox_read_marks_items() {
    let p = paths("ib5");
    let _c = Cleanup(p.clone());
    let id = pane(&p, &sleep_cmd(30));
    ok(berth(&p, &["notify", "--pane", &id, "x"]));
    assert_eq!(items(&p, &["--unread"]).len(), 1);
    ok(berth(&p, &["inbox", "read", &id]));
    assert_eq!(items(&p, &[])[0]["read"], true);
    assert!(items(&p, &["--unread"]).is_empty());
}

#[test]
fn closing_pane_removes_items() {
    let p = paths("ib6");
    let _c = Cleanup(p.clone());
    let id = pane(&p, &sleep_cmd(30));
    ok(berth(&p, &["notify", "--pane", &id, "x"]));
    ok(berth(&p, &["pane", "close", &id]));
    wait_items(&p, "items removed", |it| {
        it.iter().all(|i| i["pane"] != id.as_str())
    });
}

#[cfg(unix)]
#[test]
fn inbox_human_output_labels_terminal_origin() {
    let p = paths("ib7");
    let _c = Cleanup(p.clone());
    pane(&p, "printf '\\033]777;notify;T;B\\007'; sleep 30");
    wait_items(&p, "terminal item", |it| !it.is_empty());
    let out = ok(berth(&p, &["inbox"]));
    let line = out
        .lines()
        .find(|l| l.contains("终端输出：T：B"))
        .unwrap_or_else(|| panic!("{out}"));
    assert!(line.starts_with('•'), "{line}");
}

#[test]
fn inbox_follow_prints_new_items() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let p = paths("ib8");
    let _c = Cleanup(p.clone());
    let id = pane(&p, &sleep_cmd(30));
    let mut child = Command::new(berth_exe())
        .args(["inbox", "--follow", "--json"])
        .envs(envs(&p))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    // 先读到初始列表（空）再发通知
    let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(first.contains("\"items\""), "{first}");
    ok(berth(&p, &["notify", "--pane", &id, "later"]));
    let line = rx.recv_timeout(Duration::from_secs(5));
    let _ = child.kill();
    let _ = child.wait();
    let line = line.expect("no followed item");
    assert!(line.contains("\"title\":\"later\""), "{line}");
}

/// daemon 正常重启：收件箱还在（条目、已读）。
#[test]
fn inbox_survives_daemon_restart() {
    let p = paths("ib-restart");
    let _c = Cleanup(p.clone());
    let id = pane(&p, &sleep_cmd(60));
    ok(berth(&p, &["notify", "--pane", &id, "部署", "完成"]));
    ok(berth(&p, &["daemon", "stop"]));
    ok(berth(&p, &["daemon", "start"]));
    let it = items(&p, &[]);
    assert_eq!(it.len(), 1, "{it:?}");
    assert_eq!(it[0]["title"].as_str(), Some("部署"));
}
