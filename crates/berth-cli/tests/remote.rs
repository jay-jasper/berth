//! 远端（S6e 计划 1）：经 `berth daemon proxy --stdio` 连 daemon（测试里不经 SSH，直接在本机跑 proxy）。

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use berthd::client::{Client, ClientError};
use common::*;
use term_proto::msg::ClientKind;

const T: Duration = Duration::from_secs(20);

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
    let mut c = Client::connect_command(proxy(&d.paths), ClientKind::App, None, T).unwrap();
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
    let mut c = Client::connect_command(proxy(&d.paths), ClientKind::App, Some(before), T).unwrap();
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
    match Client::connect_command(cmd, ClientKind::App, None, T) {
        Err(ClientError::Transport(said)) => assert!(said.contains("Permission denied"), "{said}"),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("connected"),
    }
}

#[cfg(unix)]
fn sh_cmd(script: &str) -> Command {
    let mut c = Command::new("/bin/sh");
    c.args(["-c", script]);
    c
}

/// 终审：传输命令卡住（等输入、网络不通）时不一直等，超时后它被结束。
#[cfg(unix)]
#[test]
fn a_stuck_transport_times_out() {
    let start = Instant::now();
    let r = Client::connect_command(
        sh_cmd("sleep 30"),
        ClientKind::App,
        None,
        Duration::from_secs(1),
    );
    assert!(matches!(r, Err(ClientError::Timeout)), "{:?}", r.err());
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// 终审：关了 stdout 之后才说话的也认得出来；远端 shell 先往输出里写了东西的，说明白、不当作「断了」。
#[cfg(unix)]
#[test]
fn late_words_and_stdout_noise_are_explained() {
    let late = sh_cmd("exec 1>&-; sleep 0.5; echo 'Permission denied' >&2; exit 255");
    match Client::connect_command(late, ClientKind::App, None, T) {
        Err(ClientError::Transport(s)) => assert!(s.contains("Permission denied"), "{s}"),
        other => panic!("{:?}", other.err()),
    }
    let noise = sh_cmd("echo hello from bashrc; exec cat");
    match Client::connect_command(noise, ClientKind::App, None, Duration::from_secs(3)) {
        Err(ClientError::Transport(s)) => assert!(s.contains("启动文件"), "{s}"),
        other => panic!("{:?}", other.err()),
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
