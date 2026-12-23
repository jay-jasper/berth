//! 窗口的连接线程（S1b 计划 3 Task 2），对着测试进程里的 daemon。

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use berth_app::conn::{ConnMsg, Link, spawn_connect};
use berth_client::client::Client;
use berth_client::paths::Paths;
use berth_ui_model::model::{Event, ScreenFrameIn};
use berthd::server::{ServeOptions, serve};
use term_proto::frame_msg::Frame;
use term_proto::msg::{
    ClientKind, NewPane, StopDaemon, Subscribe, command_envelope::Command, command_reply::Reply,
};

fn paths(name: &str) -> Paths {
    let base = std::env::temp_dir().join(format!("ba{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    Paths {
        run_dir: base.join("r"),
        data_dir: base.join("d"),
    }
}

fn holder_src() -> PathBuf {
    berth_session::locate::holder_exe().expect("run `cargo build -p berth-pty` first")
}

/// 测试进程里起一个 daemon；返回它的路径。
fn start(name: &str) -> Paths {
    let p = paths(name);
    let q = p.clone();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(serve(
                q,
                ServeOptions {
                    holder_src: Some(holder_src()),
                    ..ServeOptions::default()
                },
            ))
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(&p, ClientKind::Cli).is_err() {
        assert!(Instant::now() < deadline, "daemon did not come up");
        std::thread::sleep(Duration::from_millis(50));
    }
    p
}

fn stop(p: &Paths) {
    if let Ok(mut c) = Client::connect(p, ClientKind::Cli) {
        for pane in c.snapshot().panes.clone() {
            let _ = c.command(Command::ClosePane(term_proto::msg::ClosePane {
                undo: false,
                pane: pane.id,
                grace_ms: 0,
            }));
        }
        let _ = c.command(Command::StopDaemon(StopDaemon {}));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(p, ClientKind::Cli).is_ok() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn new_pane(p: &Paths) -> String {
    let mut c = Client::connect(p, ClientKind::Cli).unwrap();
    let argv = if cfg!(windows) {
        vec![
            "cmd.exe".into(),
            "/c".into(),
            "ping -n 30 127.0.0.1 >nul".into(),
        ]
    } else {
        vec!["/bin/sh".into(), "-c".into(), "sleep 30".into()]
    };
    let reply = c
        .command(Command::NewPane(NewPane {
            tab: String::new(),
            near: String::new(),
            title: String::new(),
            worktree: String::new(),
            argv,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
        }))
        .unwrap();
    match reply.reply {
        Some(Reply::Ack(a)) => a.pane,
        other => panic!("NewPane failed: {other:?}"),
    }
}

fn collect(generation: u64, p: &Paths, autostart: bool) -> Receiver<(u64, ConnMsg)> {
    let (tx, rx) = channel();
    spawn_connect(generation, p.clone(), None, autostart, move |g, m| {
        let _ = tx.send((g, m));
    });
    rx
}

fn next(rx: &Receiver<(u64, ConnMsg)>) -> ConnMsg {
    let (g, m) = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("no message");
    assert_eq!(g, 7, "generation is carried");
    m
}

#[test]
fn connect_delivers_snapshot_then_screen_events() {
    let p = start("c1");
    let id = new_pane(&p);
    let rx = collect(7, &p, false);
    let ConnMsg::Connected {
        snapshot, writer, ..
    } = next(&rx)
    else {
        panic!("expected Connected");
    };
    assert!(snapshot.panes.iter().any(|x| x.id == id));
    writer
        .send(&Frame::Subscribe(Subscribe {
            pane: id.clone(),
            unsubscribe: false,
            ..Default::default()
        }))
        .unwrap();
    loop {
        if let ConnMsg::Event(Event::Screen(ScreenFrameIn::Snapshot(s))) = next(&rx)
            && s.pane == id
        {
            break;
        }
    }
    drop(writer);
    stop(&p);
}

#[test]
fn lost_connection_reports_once() {
    let p = start("c2");
    let rx = collect(7, &p, false);
    let ConnMsg::Connected { writer, .. } = next(&rx) else {
        panic!("expected Connected");
    };
    stop(&p);
    loop {
        match next(&rx) {
            ConnMsg::Lost => break,
            ConnMsg::Event(_) => {}
            other => panic!("unexpected {}", name(&other)),
        }
    }
    assert!(rx.recv_timeout(Duration::from_secs(1)).is_err());
    drop(writer);
}

#[test]
fn failed_connect_is_reported() {
    let p = paths("c3");
    let rx = collect(7, &p, false);
    assert!(matches!(next(&rx), ConnMsg::Failed { .. }));
}

#[test]
fn write_failure_is_reported_as_lost() {
    let p = start("c4");
    let rx = collect(7, &p, false);
    let ConnMsg::Connected { writer, .. } = next(&rx) else {
        panic!("expected Connected");
    };
    let mut link = Link::new(writer);
    stop(&p);
    let ping = Frame::Ping(term_proto::msg::Ping { nonce: 1 });
    // 对端已经关掉：最迟几次写之后失败（本地 socket 的缓冲可能先吞下一两帧）。
    let deadline = Instant::now() + Duration::from_secs(5);
    while link.send(&ping) {
        assert!(Instant::now() < deadline, "writes never failed");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!link.send(&ping));
}

/// S6e：传输命令自己说了为什么连不上（认证失败）：不重试；只是断了（没说话）：重试。
#[cfg(unix)]
#[test]
fn transport_failures_say_whether_to_retry() {
    let run = |script: &str| {
        let (tx, rx) = channel();
        let argv = vec!["/bin/sh".to_string(), "-c".into(), script.into()];
        berth_app::conn::spawn_connect_command(1, argv, None, move |_, m| {
            let _ = tx.send(m);
        });
        match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
            ConnMsg::Failed { text, retry } => (text, retry),
            other => panic!("unexpected {}", name(&other)),
        }
    };
    let (text, retry) = run("echo 'Permission denied (publickey).' >&2; exit 255");
    assert!(
        text.contains("Permission denied") && !retry,
        "{text} {retry}"
    );
    let (_, retry) = run("exit 1");
    assert!(retry);
    // 终审 C1：网断、DNS、超时都要再试（合上笔记本再打开时就是这样）。
    for said in [
        "ssh: Could not resolve hostname devbox: nodename nor servname provided, or not known",
        "ssh: connect to host devbox port 22: Operation timed out",
        "ssh: connect to host devbox port 22: Network is unreachable",
        "kex_exchange_identification: read: Connection reset by peer",
    ] {
        let (text, retry) = run(&format!("echo '{said}' >&2; exit 255"));
        assert!(retry, "{text}");
    }
    // 远端没装 berth：不再试。
    let (_, retry) = run("echo 'bash: line 1: berth: command not found' >&2; exit 127");
    assert!(!retry);
    let (_, retry) = run("");
    assert!(retry);
}

fn name(m: &ConnMsg) -> &'static str {
    match m {
        ConnMsg::Connected { .. } => "Connected",
        ConnMsg::Event(_) => "Event",
        ConnMsg::Image(_) => "Image",
        ConnMsg::Lost => "Lost",
        ConnMsg::Failed { .. } => "Failed",
    }
}
