mod common;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::*;

/// 测试结束时停掉自动拉起的 daemon。
struct Cleanup(berthd::paths::Paths);

impl Drop for Cleanup {
    fn drop(&mut self) {
        shutdown(&self.0);
    }
}

/// `berth events`：新建 pane 时出一行 pane.added（带 seq），按类型过滤。
#[test]
fn events_stream_pane_changes() {
    let p = paths("events");
    let _c = Cleanup(p.clone());
    ok(berth(&p, &["ls"]));
    let mut child = Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["events", "--filter", "pane.*"])
        .envs(envs(&p))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    std::thread::sleep(Duration::from_millis(300));
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(&sleep_cmd(30));
    args.extend(argv.iter().map(String::as_str));
    let id = ok(berth(&p, &args)).trim().to_string();
    let deadline = Instant::now() + Duration::from_secs(10);
    let added = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = rx.recv_timeout(left).expect("no pane.added");
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert!(v["type"].as_str().unwrap().starts_with("pane."), "{v}");
        if v["type"] == "pane.added" {
            break v;
        }
    };
    assert_eq!(added["pane"], id.as_str());
    assert!(added["seq"].as_u64().unwrap() > 0);
    let _ = child.kill();
    let _ = child.wait();
}
