//! 端口（S6d 计划 1）：pane 里的程序开始监听，`PaneState.ports` 里就有它；关了就没了。

mod common;

use std::time::Duration;

use berthd::client::Client;
use common::*;
use term_proto::frame_msg::Frame;
use term_proto::msg::*;

/// 监听 `port` 4 秒再关掉；`stay`：之后进程还在（pane 不结束），否则跟着退出。
/// 监听 12 秒：端口每 10 秒扫一次，机器忙时程序起得慢，窗口太短会正好错过（CI 的 Windows 上出过）。
fn listener(port: u16, stay: bool) -> Option<Vec<String>> {
    if cfg!(windows) {
        let script = format!(
            "$l=[System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback,{port});\
             $l.Start();'listening';Start-Sleep 12;$l.Stop();{}",
            if stay { "Start-Sleep 60" } else { "" }
        );
        return Some(vec![
            "powershell".into(),
            "-NoProfile".into(),
            "-Command".into(),
            script,
        ]);
    }
    // 没有 python3 的机器跳过。
    std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .ok()
        .filter(|s| s.success())?;
    Some(sh(&format!(
        "python3 -c \"import socket,time;s=socket.socket();s.bind(('127.0.0.1',{port}));\
         s.listen();print('listening',flush=True);time.sleep(12);s.close();time.sleep({})\"",
        if stay { 60 } else { 0 }
    )))
}

fn has(s: &Snapshot, id: &str, port: u16) -> bool {
    s.panes
        .iter()
        .any(|p| p.id == id && p.ports.iter().any(|l| l.port == u32::from(port)))
}

#[test]
fn a_listening_program_shows_up_and_goes_away() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let Some(argv) = listener(port, true) else {
        eprintln!("no python3: skipped");
        return;
    };
    let d = start_in_process("ports");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, argv);
    wait_capture(&mut c, &id, "listening");
    // 没有 shell 集成：按「一直在跑」每 10 秒扫一次。
    c.wait(Duration::from_secs(30), |s| has(s, &id, port))
        .unwrap_or_else(|e| panic!("port {port} never listed: {e:?}"));
    let p = c
        .snapshot()
        .panes
        .iter()
        .find(|p| p.id == id)
        .unwrap()
        .ports[0]
        .clone();
    assert_eq!(p.addr, "127.0.0.1");
    c.wait(Duration::from_secs(30), |s| !has(s, &id, port))
        .unwrap_or_else(|e| panic!("port {port} still listed: {e:?}"));
    d.finish();
}

fn open(c: &mut Client, url: &str) -> bool {
    let req = request::Req::Open(OpenRequest {
        pane: String::new(),
        url: url.into(),
    });
    match c.request(req, Duration::from_secs(5)).unwrap() {
        response::Resp::Open(r) => r.delivered,
        other => panic!("{other:?}"),
    }
}

#[test]
fn berth_open_goes_to_a_window_if_there_is_one() {
    let d = start_in_process("open");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    // 只有命令行连着：没人能开，调用方自己处理。
    assert!(!open(&mut c, "http://localhost:5173/"));
    let (_, _writer, frames) = Client::connect(&d.paths, ClientKind::App).unwrap().split();
    assert!(open(&mut c, "http://localhost:5173/"));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let got = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if let Frame::OpenUrl(o) = frames.recv_timeout(left).unwrap().unwrap() {
            break o;
        }
    };
    assert_eq!(got.url, "http://localhost:5173/");
    // 带控制字符的不转。
    assert!(!open(&mut c, "http://x/\u{7}"));
    d.finish();
}

#[test]
fn a_pane_that_exits_lists_no_ports() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let Some(argv) = listener(port, false) else {
        eprintln!("no python3: skipped");
        return;
    };
    let d = start_in_process("portx");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, argv);
    c.wait(Duration::from_secs(30), |s| has(s, &id, port))
        .unwrap_or_else(|e| panic!("port {port} never listed: {e:?}"));
    c.wait(Duration::from_secs(30), |s| {
        s.panes.iter().any(|p| p.id == id && !p.alive)
    })
    .unwrap();
    // 退出时就清掉，不等下一次扫（之后可能再也不扫了）：退出（约 12 秒）后、第 20 秒那次扫之前就该没了。
    c.wait(Duration::from_secs(2), |s| {
        s.panes.iter().any(|p| p.id == id && p.ports.is_empty())
    })
    .unwrap_or_else(|e| panic!("ports of an exited pane kept: {e:?}"));
    d.finish();
}
