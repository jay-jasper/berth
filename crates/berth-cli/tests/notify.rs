//! daemon 的通知规则：经 `StateOp::Notify` 告诉窗口（S2b 计划 3 Task 1）。
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use berth_client::client::Client;
use common::*;
use term_proto::frame_msg::Frame;
use term_proto::msg::{ClientKind, NotifyEvent, state_op};

struct Cleanup(berth_client::paths::Paths);

impl Drop for Cleanup {
    fn drop(&mut self) {
        shutdown(&self.0);
    }
}

fn pane(p: &berth_client::paths::Paths, script: &str) -> String {
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(script);
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

/// 在 `secs` 秒内收到的 Notify 与 UpsertAttention 个数。
fn collect(
    rx: &std::sync::mpsc::Receiver<Result<Frame, berth_client::client::ClientError>>,
    secs: u64,
    stop_on_notify: bool,
) -> (Vec<NotifyEvent>, usize) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let (mut notes, mut items) = (Vec::new(), 0);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok(Ok(Frame::StatePatch(p))) = rx.recv_timeout(left) else {
            continue;
        };
        for op in p.ops {
            match op.op {
                Some(state_op::Op::Notify(n)) => notes.push(n),
                Some(state_op::Op::UpsertAttention(_)) => items += 1,
                _ => {}
            }
        }
        if stop_on_notify && !notes.is_empty() {
            break;
        }
    }
    (notes, items)
}

#[test]
fn turn_done_sends_background_notice() {
    let p = paths("nt1");
    let _c = Cleanup(p.clone());
    ok(berth(&p, &["ls"]));
    let (_snap, _w, rx) = Client::connect(&p, ClientKind::App).unwrap().split();
    let b = env!("CARGO_BIN_EXE_berth");
    let id = pane(
        &p,
        &format!(
            "sleep 1; '{b}' hook UserPromptSubmit --agent claude < /dev/null; '{b}' hook Stop --agent claude < /dev/null; sleep 30"
        ),
    );
    let (notes, _) = collect(&rx, 10, true);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].pane, id);
    assert!(notes[0].background_only);
}

#[test]
fn plain_notification_sends_no_notice() {
    let p = paths("nt2");
    let _c = Cleanup(p.clone());
    let id = pane(&p, "sleep 30");
    let (_snap, _w, rx) = Client::connect(&p, ClientKind::App).unwrap().split();
    ok(berth(&p, &["notify", "--pane", &id, "x"]));
    let (notes, items) = collect(&rx, 2, false);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(items, 1);
}
