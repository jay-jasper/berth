mod common;

use std::time::{Duration, Instant};

use berthd::client::{AttachEvent, AttachSession, Client, ClientError};
use common::*;
use term_proto::msg::{ClientKind, DetachReason, Reason};

/// 收 Output 直到累积的文本满足 `done`；返回累积的文本。
fn read_until(s: &mut AttachSession, done: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut acc = String::new();
    while !done(&acc) {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out; got:\n{acc}");
        match s.recv_timeout(left).unwrap() {
            Some(AttachEvent::Output(b)) => acc.push_str(&String::from_utf8_lossy(&b)),
            Some(other) => panic!("unexpected {other:?}; got:\n{acc}"),
            None => {}
        }
    }
    acc
}

fn next_detached(s: &mut AttachSession) -> DetachReason {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "no Detached");
        match s.recv_timeout(left).unwrap() {
            Some(AttachEvent::Detached(r)) => return r,
            Some(AttachEvent::Closed) => panic!("closed without Detached"),
            _ => {}
        }
    }
}

fn attach(
    d: &InProcess,
    pane: &str,
    cols: u16,
    rows: u16,
    force: bool,
) -> Result<AttachSession, ClientError> {
    Client::connect(&d.paths, ClientKind::Attach)
        .unwrap()
        .attach(pane, cols, rows, force)
}

#[test]
fn attach_sends_screen_then_live_bytes() {
    let d = start_in_process("att1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    // Windows：%x% 在 cmd 解析整行时就展开了，要用延迟展开 !x!。
    let argv = if cfg!(windows) {
        vec![
            "cmd.exe".to_string(),
            "/v:on".into(),
            "/c".into(),
            "echo before & set /p x= & echo after:!x! & ping -n 30 127.0.0.1 >nul".into(),
        ]
    } else {
        sh(&format!(
            "echo before; read x; echo \"after:$x\"; {}",
            sleep_cmd(30)
        ))
    };
    let id = new_pane(&mut c, argv);
    wait_capture(&mut c, &id, "before");
    let mut s = attach(&d, &id, 80, 24, false).unwrap();
    read_until(&mut s, |t| t.contains("before"));
    s.send_input(b"zz\r").unwrap();
    read_until(&mut s, |t| t.contains("after:zz"));
    drop(s);
    d.finish();
}

#[test]
fn second_attach_is_busy_unless_forced() {
    let d = start_in_process("att2");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&sleep_cmd(30)));
    let mut a = attach(&d, &id, 80, 24, false).unwrap();
    match attach(&d, &id, 80, 24, false) {
        Err(ClientError::Rejected { reason, .. }) => assert_eq!(reason, Reason::Busy),
        other => panic!("expected Busy, got {:?}", other.map(|_| ())),
    }
    let _c2 = attach(&d, &id, 80, 24, true).unwrap();
    assert_eq!(next_detached(&mut a), DetachReason::TakenOver);
    d.finish();
}

#[test]
fn attach_resizes_pane_to_client() {
    let d = start_in_process("att3");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&sleep_cmd(30)));
    let _s = attach(&d, &id, 40, 10, false).unwrap();
    c.wait(Duration::from_secs(10), |snap| {
        snap.panes
            .iter()
            .any(|p| p.id == id && p.cols == 40 && p.rows == 10 && p.attached)
    })
    .unwrap();
    d.finish();
}

#[test]
fn detach_clears_attached() {
    let d = start_in_process("att4");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&sleep_cmd(30)));
    let mut s = attach(&d, &id, 80, 24, false).unwrap();
    c.wait(Duration::from_secs(10), |snap| {
        snap.panes.iter().any(|p| p.id == id && p.attached)
    })
    .unwrap();
    s.detach().unwrap();
    assert_eq!(next_detached(&mut s), DetachReason::ClientRequest);
    c.wait(Duration::from_secs(10), |snap| {
        snap.panes.iter().any(|p| p.id == id && !p.attached)
    })
    .unwrap();
    d.finish();
}

#[test]
fn pane_exit_detaches() {
    let d = start_in_process("att5");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let script = if cfg!(windows) {
        "set /p x= & exit 7"
    } else {
        "read x; exit 7"
    };
    let id = new_pane(&mut c, sh(script));
    let mut s = attach(&d, &id, 80, 24, false).unwrap();
    s.send_input(b"\r").unwrap();
    assert_eq!(next_detached(&mut s), DetachReason::PaneExited);
    d.finish();
}

#[cfg(unix)]
#[test]
fn queries_are_not_answered_while_attached() {
    let d = start_in_process("att6");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(
        &mut c,
        sh(
            "stty raw -echo; read -r go; printf '\\033[c'; dd bs=1 count=4 2>/dev/null | od -An -c; sleep 30",
        ),
    );
    let mut s = attach(&d, &id, 80, 24, false).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    s.send_input(b"go\n").unwrap(); // raw 模式下 CR 不会转成 NL
    std::thread::sleep(Duration::from_millis(300));
    s.send_input(b"WXYZ").unwrap();
    let text = read_until(&mut s, |t| {
        t.contains("W   X   Y   Z") || t.contains("?   6   2")
    });
    assert!(
        text.contains("W   X   Y   Z"),
        "daemon answered the query itself:\n{text}"
    );
    d.finish();
}

#[test]
fn only_the_attacher_resizes_while_attached() {
    // 有 attach 端时，别的连接（例如 agent 的 `berth pane resize`）改不了尺寸。
    let d = start_in_process("att7");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&sleep_cmd(30)));
    let _s = attach(&d, &id, 40, 10, false).unwrap();
    c.wait(Duration::from_secs(10), |snap| {
        snap.panes.iter().any(|p| p.id == id && p.cols == 40)
    })
    .unwrap();
    c.resize(&id, 100, 30).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let _ = c.wait(Duration::from_millis(300), |_| false);
    let p = c
        .snapshot()
        .panes
        .iter()
        .find(|p| p.id == id)
        .cloned()
        .unwrap();
    assert_eq!((p.cols, p.rows), (40, 10));
    d.finish();
}
