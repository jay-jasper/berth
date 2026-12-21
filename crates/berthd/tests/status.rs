//! pane 的 agent 状态（S2a 计划 1 Task 4）：OSC 7501、探测应答、hook 归属、已读、退出、补丁节流。
// 大部分用例只在 Unix 上跑（pane 里是 sh 脚本）：其他平台上辅助函数没人用。
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]
mod common;

use std::time::Duration;

use berthd::client::Client;
use common::*;
use term_proto::msg::{
    AgentState, ClientKind, Hook, MarkSeen, PaneStatus, StatusSource, command_envelope::Command,
    command_reply::Reply,
};

fn b64(s: &str) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = s.as_bytes();
    let mut out = String::new();
    for chunk in b.chunks(3) {
        let n = chunk.len();
        let v = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= n {
                A[((v >> (18 - 6 * i)) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn status(c: &Client, id: &str) -> Option<PaneStatus> {
    c.snapshot()
        .panes
        .iter()
        .find(|p| p.id == id)
        .and_then(|p| p.status.clone())
}

fn wait_status(c: &mut Client, id: &str, pred: impl Fn(&PaneStatus) -> bool) -> PaneStatus {
    let id2 = id.to_string();
    c.wait(Duration::from_secs(10), |snap| {
        snap.panes
            .iter()
            .find(|p| p.id == id2)
            .and_then(|p| p.status.as_ref())
            .is_some_and(&pred)
    })
    .unwrap_or_else(|_| panic!("status never matched; last: {:?}", status(c, id)));
    status(c, id).unwrap()
}

#[cfg(unix)]
#[test]
fn osc7501_from_the_pane_sets_status() {
    let d = start_in_process("st1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(
        &mut c,
        sh(&format!(
            "printf '\\033]7501;state=blocked:kind=permission:msg={}\\033\\\\'; sleep 30",
            b64("x")
        )),
    );
    let s = wait_status(&mut c, &id, |s| s.state == AgentState::Blocked as i32);
    assert_eq!(
        (s.source, s.turn, s.msg.as_str()),
        (StatusSource::Osc7501 as i32, 0, "x")
    );
    d.finish();
}

#[cfg(unix)]
#[test]
fn probe_reply_reaches_the_pane() {
    let d = start_in_process("st2");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(
        &mut c,
        sh(
            "stty -echo -icanon; printf '\\033]7501;?\\033\\\\'; dd bs=1 count=24 2>/dev/null | od -c; sleep 30",
        ),
    );
    let text = wait_capture(&mut c, &id, "?   :   s");
    assert!(text.contains("7   5   0   1"), "{text}");
    d.finish();
}

#[test]
fn hook_from_outside_any_pane_is_ignored() {
    let d = start_in_process("st3");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&sleep_cmd(30)));
    let reply = c
        .command(Command::Hook(Hook {
            teams: false,
            wait: false,
            agent: "claude".into(),
            event: "UserPromptSubmit".into(),
            payload: "{}".into(),
        }))
        .unwrap();
    assert!(matches!(reply.reply, Some(Reply::Ack(_))));
    std::thread::sleep(Duration::from_millis(300));
    let c2 = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    assert!(status(&c2, &id).is_none_or(|s| s.state != AgentState::Working as i32));
    d.finish();
}

#[cfg(unix)]
#[test]
fn mark_seen_updates_seen_turn() {
    let d = start_in_process("st4");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(
        &mut c,
        sh(
            "printf '\\033]7501;state=working\\033\\\\'; sleep 0.2; printf '\\033]7501;state=done\\033\\\\'; sleep 30",
        ),
    );
    wait_status(&mut c, &id, |s| s.turn == 1);
    c.command(Command::MarkSeen(MarkSeen {
        pane: id.clone(),
        unseen: false,
    }))
    .unwrap();
    wait_status(&mut c, &id, |s| s.seen_turn == 1);
    c.command(Command::MarkSeen(MarkSeen {
        pane: id.clone(),
        unseen: true,
    }))
    .unwrap();
    wait_status(&mut c, &id, |s| s.seen_turn == 0);
    d.finish();
}

#[cfg(unix)]
#[test]
fn pane_exit_clears_working_status() {
    let d = start_in_process("st5");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(
        &mut c,
        sh("printf '\\033]7501;state=working\\033\\\\'; sleep 0.5"),
    );
    wait_status(&mut c, &id, |s| s.state == AgentState::Working as i32);
    wait_status(&mut c, &id, |s| s.state == AgentState::Idle as i32);
    d.finish();
}

#[cfg(unix)]
#[test]
fn msg_updates_are_throttled() {
    let d = start_in_process("st6");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    // 1 秒内 20 条只改进度的报告
    let id = new_pane(
        &mut c,
        sh(
            "printf '\\033]7501;state=working\\033\\\\'; sleep 1; i=0; while [ $i -lt 20 ]; do printf '\\033]7501;state=working:progress=%d\\033\\\\' $i; sleep 0.05; i=$((i+1)); done; sleep 30",
        ),
    );
    wait_status(&mut c, &id, |s| s.state == AgentState::Working as i32);
    let before = Client::connect(&d.paths, ClientKind::Cli)
        .unwrap()
        .snapshot()
        .epoch;
    std::thread::sleep(Duration::from_millis(1600));
    let after = Client::connect(&d.paths, ClientKind::Cli)
        .unwrap()
        .snapshot()
        .epoch;
    assert!(
        after - before <= 3,
        "{} patches for progress-only updates",
        after - before
    );
    d.finish();
}

#[cfg(unix)]
#[test]
fn a_throttled_msg_update_is_eventually_sent() {
    let d = start_in_process("st7");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    // 第二条只改了 msg，落在节流窗口里；输出同时排了一个更早的 PaneActivity 定时点。
    let id = new_pane(
        &mut c,
        sh(&format!(
            "printf '\\033]7501;state=working:msg={}\\033\\\\'; sleep 0.05; echo out; sleep 0.05; printf '\\033]7501;state=working:msg={}\\033\\\\'; sleep 30",
            b64("first"),
            b64("second")
        )),
    );
    let s = wait_status(&mut c, &id, |s| s.msg == "second");
    assert_eq!(s.state, AgentState::Working as i32);
    d.finish();
}
