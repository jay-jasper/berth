mod common;

use std::time::{Duration, Instant};

use common::*;

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("bad json {s:?}: {e}"))
}

fn new_pane(p: &berthd::paths::Paths, argv: Vec<String>) -> String {
    let mut args = vec!["pane", "new", "--"];
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

#[test]
fn ls_is_empty_then_lists_a_new_pane() {
    let d = start_daemon("ls");
    let v = json(&ok(berth(&d.paths, &["ls", "--json"])));
    assert_eq!(v["panes"].as_array().unwrap().len(), 0);
    let id = new_pane(&d.paths, sh(&sleep_cmd(30)));
    assert_eq!(id.len(), 8, "{id:?}");
    let v = json(&ok(berth(&d.paths, &["ls", "--json"])));
    assert_eq!(v["panes"][0]["id"], id.as_str());
    assert_eq!(v["panes"][0]["alive"], true);
    let text = ok(berth(&d.paths, &["ls"]));
    assert!(text.contains(&id), "{text}");
}

#[test]
fn send_and_capture() {
    let d = start_daemon("send");
    let script = if cfg!(windows) {
        "set /p x= & echo got:%x% & ping -n 30 127.0.0.1 >nul".to_string()
    } else {
        format!("read x; echo \"got:$x\"; {}", sleep_cmd(30))
    };
    let id = new_pane(&d.paths, sh(&script));
    ok(berth(
        &d.paths,
        &["pane", "send", &id, "--text", "hello", "--enter"],
    ));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = ok(berth(&d.paths, &["pane", "capture", &id]));
        if text.contains("got:hello") {
            break;
        }
        assert!(Instant::now() < deadline, "{text}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn missing_pane_exits_4() {
    let d = start_daemon("miss");
    let o = berth(&d.paths, &["pane", "capture", "nosuch"]);
    assert_eq!(o.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&o.stderr).contains("berth:"));
}

#[test]
fn daemon_unreachable_exits_1() {
    let p = paths("unreach");
    let o = berth_no_autostart(&p, &["ls"]);
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn close_removes_the_pane() {
    let d = start_daemon("close");
    let id = new_pane(&d.paths, sh(&sleep_cmd(30)));
    ok(berth(&d.paths, &["pane", "close", &id, "--grace", "500ms"]));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let v = json(&ok(berth(&d.paths, &["ls", "--json"])));
        if v["panes"].as_array().unwrap().is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "{v}");
        std::thread::sleep(Duration::from_millis(100));
    }
}
