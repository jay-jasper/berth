//! 远端（S6e 计划 1）：经 `berth daemon proxy --stdio` 连 daemon（测试里不经 SSH，直接在本机跑 proxy）。

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use berthd::client::{Client, ClientError};
use common::*;
use term_proto::msg::ClientKind;

/// 跑本机的 proxy、连到测试 daemon 的传输命令。
fn proxy(p: &berthd::paths::Paths) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_berth"));
    c.args(["daemon", "proxy", "--stdio"]).envs(envs(p));
    c
}

fn new_pane(p: &berthd::paths::Paths, argv: Vec<String>) -> String {
    let mut args = vec!["pane", "new", "--"];
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

fn wait_text(c: &mut Client, pane: &str, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let text = c.capture(pane, 0).unwrap();
        if text.contains(needle) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{needle:?} never appeared:\n{text}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_proxied_connection_works_and_catches_up_after_a_drop() {
    let d = start_daemon("rp");
    let id = new_pane(
        &d.paths,
        sh(&format!("echo hello-remote && {}", sleep_cmd(60))),
    );
    let mut c = Client::connect_command(proxy(&d.paths), ClientKind::App, None).unwrap();
    assert!(c.snapshot().panes.iter().any(|p| p.id == id));
    wait_text(&mut c, &id, "hello-remote");
    let pid = c.transport_pid().expect("proxy pid");
    let before = c.snapshot().clone();
    // 断线：proxy 没了（SSH 断开时它也跟着退出）。
    kill(pid);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(
        c.wait(Duration::from_millis(200), |_| false),
        Err(ClientError::Closed | ClientError::Frame(_))
    ) {
        assert!(Instant::now() < deadline, "drop not noticed");
    }
    drop(c);
    // 期间又多了一个 pane：重连后追平，原来的 pane 还在跑。
    let second = new_pane(&d.paths, sh(&sleep_cmd(60)));
    let mut c = Client::connect_command(proxy(&d.paths), ClientKind::App, Some(before)).unwrap();
    let ids: Vec<&str> = c.snapshot().panes.iter().map(|p| p.id.as_str()).collect();
    assert!(
        ids.contains(&id.as_str()) && ids.contains(&second.as_str()),
        "{ids:?}"
    );
    assert!(c.snapshot().panes.iter().all(|p| p.alive));
    wait_text(&mut c, &id, "hello-remote");
}

#[test]
fn a_failing_transport_says_why() {
    // 像 ssh 认证失败那样：什么都不传，在 stderr 上说一句就退出。
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/c", "echo Permission denied (publickey). 1>&2 & exit 255"]);
        c
    } else {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", "echo 'Permission denied (publickey).' >&2; exit 255"]);
        c
    };
    cmd.env("X", "1");
    match Client::connect_command(cmd, ClientKind::App, None) {
        Err(ClientError::Transport(said)) => assert!(said.contains("Permission denied"), "{said}"),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("connected"),
    }
}

fn kill(pid: u32) {
    let status = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .status()
    } else {
        Command::new("kill").args(["-9", &pid.to_string()]).status()
    };
    assert!(status.unwrap().success());
}
