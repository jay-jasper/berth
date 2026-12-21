//! 屏幕订阅（S1b 规格 5.1–5.3）：快照、逐行增量、PaneActivity、粘贴。
mod common;

use std::time::{Duration, Instant};

use berthd::client::{Client, ScreenFrame};
use common::*;
use term_proto::msg::{ClientKind, RowPatch, ScreenDelta, delta_op, pane_input};

/// 按 run 的 x 与 clusters 把一行拼回文本（宽字符的尾格不占字符）。
fn row_text(row: &RowPatch) -> String {
    let mut cells: Vec<String> = Vec::new();
    for run in &row.runs {
        let mut x = run.x as usize;
        let mut put = |x: usize, s: &str| {
            if cells.len() <= x {
                cells.resize(x + 1, " ".into());
            }
            cells[x] = s.to_string();
        };
        if run.clusters.is_empty() {
            for ch in run.text.chars() {
                put(x, &ch.to_string());
                x += 1;
            }
        } else {
            let mut at = 0;
            for c in &run.clusters {
                let end = at + c.bytes as usize;
                put(x, &run.text[at..end]);
                if c.cells == 2 {
                    put(x + 1, "");
                }
                at = end;
                x += c.cells as usize;
            }
        }
    }
    cells.concat().trim_end().to_string()
}

fn delta_rows(d: &ScreenDelta) -> Vec<RowPatch> {
    d.ops
        .iter()
        .filter_map(|op| match &op.op {
            Some(delta_op::Op::Rows(r)) => Some(r.rows.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

/// 一帧里所有行的文本。
fn frame_text(f: &ScreenFrame) -> String {
    let rows = match f {
        ScreenFrame::Snapshot(s) => s.rows.clone(),
        ScreenFrame::Delta(d) => delta_rows(d),
        ScreenFrame::Activity(_) => Vec::new(),
    };
    rows.iter().map(row_text).collect::<Vec<_>>().join("\n")
}

/// 读屏幕帧直到 `pred` 为真，返回那一帧；10 秒超时。
fn next_matching(c: &mut Client, pred: impl Fn(&ScreenFrame) -> bool) -> ScreenFrame {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "no matching screen frame within 10 s");
        if let Some(f) = c.next_screen(left).unwrap()
            && pred(&f)
        {
            return f;
        }
    }
}

fn is_snapshot(f: &ScreenFrame) -> bool {
    matches!(f, ScreenFrame::Snapshot(_))
}

fn seq_of(f: &ScreenFrame) -> u64 {
    match f {
        ScreenFrame::Snapshot(s) => s.seq,
        ScreenFrame::Delta(d) => d.seq,
        ScreenFrame::Activity(_) => panic!("activity has no seq"),
    }
}

/// 打印一行后读一行输入、回显、再等待。
fn echo_pane() -> Vec<String> {
    if cfg!(windows) {
        vec![
            "cmd.exe".into(),
            "/v:on".into(),
            "/c".into(),
            "echo first-line & echo second-line & set /p x= & echo got:!x! & ping -n 30 127.0.0.1 >nul".into(),
        ]
    } else {
        sh(&format!(
            "echo first-line; echo second-line; read x; echo \"got:$x\"; {}",
            sleep_cmd(30)
        ))
    }
}

#[test]
fn subscribe_sends_snapshot_with_screen_text() {
    let d = start_in_process("scr1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(
        &mut c,
        sh(&format!("echo hello-screen && {}", sleep_cmd(30))),
    );
    wait_capture(&mut c, &id, "hello-screen");
    c.subscribe(&id).unwrap();
    let f = next_matching(&mut c, is_snapshot);
    assert_eq!(seq_of(&f), 0);
    assert!(
        frame_text(&f).contains("hello-screen"),
        "{}",
        frame_text(&f)
    );
    d.finish();
}

#[test]
fn output_sends_only_changed_rows() {
    let d = start_in_process("scr2");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, echo_pane());
    wait_capture(&mut c, &id, "second-line");
    c.subscribe(&id).unwrap();
    let snap = next_matching(&mut c, is_snapshot);
    c.input(&id, pane_input::Event::Text("zz\r".into()))
        .unwrap();
    let f = next_matching(&mut c, |f| frame_text(f).contains("got:zz"));
    let ScreenFrame::Delta(delta) = &f else {
        panic!("expected a delta");
    };
    assert!(seq_of(&f) > seq_of(&snap));
    let ys: Vec<u32> = delta_rows(delta).iter().map(|r| r.y).collect();
    assert!(
        !ys.contains(&0),
        "row 0 did not change but was sent: {ys:?}"
    );
    d.finish();
}

#[test]
fn activity_reaches_clients_that_did_not_subscribe() {
    let d = start_in_process("scr3");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, ticker());
    let f = next_matching(
        &mut c,
        |f| matches!(f, ScreenFrame::Activity(a) if a.pane == id && a.out_seq > 0),
    );
    assert!(matches!(f, ScreenFrame::Activity(_)));
    let b = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let pane = b.snapshot().panes.iter().find(|p| p.id == id).unwrap();
    assert!(pane.out_seq > 0, "handshake snapshot lacks out_seq");
    d.finish();
}

#[test]
fn resize_sends_snapshot_with_new_size() {
    let d = start_in_process("scr4");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&sleep_cmd(30)));
    c.subscribe(&id).unwrap();
    next_matching(&mut c, is_snapshot);
    c.resize(&id, 30, 7).unwrap();
    next_matching(&mut c, |f| {
        matches!(f, ScreenFrame::Snapshot(s)
            if s.size.as_ref().is_some_and(|z| z.cols == 30 && z.rows == 7))
    });
    d.finish();
}

#[test]
fn unsubscribe_stops_screen_frames() {
    let d = start_in_process("scr5");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, ticker());
    c.subscribe(&id).unwrap();
    next_matching(&mut c, is_snapshot);
    c.unsubscribe(&id).unwrap();
    // 退订之前已经在路上的帧读掉。
    std::thread::sleep(Duration::from_millis(300));
    while c.next_screen(Duration::from_millis(10)).unwrap().is_some() {}
    let deadline = Instant::now() + Duration::from_millis(1500);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        if let Some(f) = c.next_screen(left).unwrap() {
            assert!(
                matches!(f, ScreenFrame::Activity(_)),
                "screen frame after unsubscribe"
            );
        }
    }
    d.finish();
}

#[test]
fn subscribe_edge_cases() {
    let d = start_in_process("scr6");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&format!("echo edge-ok && {}", sleep_cmd(30))));
    c.subscribe("nope").unwrap();
    c.unsubscribe(&id).unwrap();
    // 连接仍然可用。
    wait_capture(&mut c, &id, "edge-ok");
    c.subscribe(&id).unwrap();
    let first = next_matching(&mut c, is_snapshot);
    c.subscribe(&id).unwrap();
    let second = next_matching(&mut c, is_snapshot);
    assert!(seq_of(&second) > seq_of(&first));
    d.finish();
}

#[test]
fn last_output_before_exit_is_delivered() {
    let d = start_in_process("scr7");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let script = if cfg!(windows) {
        "echo ready & set /p x= & echo bye-marker"
    } else {
        "echo ready; read x; echo bye-marker"
    };
    let id = new_pane(&mut c, sh(script));
    wait_capture(&mut c, &id, "ready");
    c.subscribe(&id).unwrap();
    next_matching(&mut c, is_snapshot);
    c.input(&id, pane_input::Event::Text("\r".into())).unwrap();
    next_matching(&mut c, |f| frame_text(f).contains("bye-marker"));
    d.finish();
}

#[test]
fn disconnected_subscriber_is_forgotten() {
    let d = start_in_process("scr8");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, ticker());
    let mut a = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    a.subscribe(&id).unwrap();
    next_matching(&mut a, is_snapshot);
    drop(a);
    std::thread::sleep(Duration::from_millis(500));
    let mut b = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    b.subscribe(&id).unwrap();
    next_matching(&mut b, is_snapshot);
    next_matching(&mut b, |f| matches!(f, ScreenFrame::Delta(_)));
    d.finish();
}

#[cfg(unix)]
#[test]
fn paste_is_bracketed_when_the_mode_is_on() {
    let d = start_in_process("scr9");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(
        &mut c,
        sh("printf 'paste-ready\\033[?2004h\\n'; stty -echo; od -c"),
    );
    wait_capture(&mut c, &id, "paste-ready");
    c.input(&id, pane_input::Event::Paste("hi\n".into()))
        .unwrap();
    // od 按 16 字节一行输出：ESC [ 2 0 0 ~ h i \n ESC [ 2 0 1 ~
    // 第一个 ^D 交出不带换行的结尾，第二个是 EOF：od 打印剩下不满 16 字节的那一行。
    c.input(&id, pane_input::Event::Text("\x04\x04".into()))
        .unwrap();
    let text = wait_capture(&mut c, &id, "2   0   1   ~");
    assert!(text.contains("2   0   0   ~"), "{text}");
    d.finish();
}

/// 书签：没有新输出也马上送到，行号对不上的拒绝。
#[test]
fn a_bookmark_reaches_every_window_at_once() {
    use term_proto::msg::command_envelope::Command;
    use term_proto::msg::command_reply::Reply;
    let d = start_in_process("bm");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh("echo ready; sleep 30"));
    wait_capture(&mut c, &id, "ready");
    let mut w = Client::connect(&d.paths, ClientKind::App).unwrap();
    w.subscribe(&id).unwrap();
    let epoch = loop {
        match w.next_screen(Duration::from_secs(10)).unwrap().unwrap() {
            ScreenFrame::Snapshot(s) => break s.history.unwrap().epoch,
            _ => continue,
        }
    };
    let mut toggle = |epoch, row| {
        let pane = id.clone();
        let t = term_proto::msg::ToggleBookmark { pane, epoch, row };
        let reply = c.command(Command::ToggleBookmark(t)).unwrap();
        matches!(reply.reply, Some(Reply::Ack(_)))
    };
    assert!(!toggle(epoch + 9, 0));
    assert!(!toggle(epoch, 10_000));
    assert!(toggle(epoch, 0));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "no frame with the bookmark");
        if let Some(ScreenFrame::Delta(d)) = w.next_screen(Duration::from_millis(500)).unwrap()
            && let Some(b) = d.bookmarks
        {
            assert_eq!(b.rows, [0]);
            break;
        }
    }
}
