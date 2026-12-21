//! `RespawnPane`（tmux shim 规格 3.4）：真的 daemon、真的进程。
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use berthd::client::Client;
use common::*;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::command_reply::Reply;
use term_proto::msg::{ClientKind, RespawnPane};

fn respawn(c: &mut Client, id: &str, script: &str, kill: bool) -> Result<(), String> {
    let reply = c.command(Command::RespawnPane(RespawnPane {
        pane: id.into(),
        argv: sh(script),
        kill,
        ..Default::default()
    }));
    match reply.unwrap().reply {
        Some(Reply::Ack(a)) if a.pane == id => Ok(()),
        Some(Reply::Rejected(r)) => Err(r.message),
        other => panic!("{other:?}"),
    }
}

fn wait_exited(c: &mut Client, id: &str) {
    c.wait(Duration::from_secs(10), |s| {
        s.panes.iter().any(|p| p.id == id && p.exit_code.is_some())
    })
    .unwrap();
}

#[test]
fn a_subscriber_keeps_getting_frames_from_the_new_process() {
    let d = start_in_process("rs1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let mut watcher = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh("echo before; cat"));
    wait_capture(&mut c, &id, "before");
    watcher.subscribe(&id).unwrap();
    assert!(
        watcher
            .next_screen(Duration::from_secs(10))
            .unwrap()
            .is_some()
    );

    respawn(&mut c, &id, "echo after-respawn; cat", true).unwrap();
    // 订阅端没有重新订阅，也要收到带着新内容的整屏或增量。
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "no frame from the new process");
        if let Some(f) = watcher.next_screen(Duration::from_millis(500)).unwrap()
            && format!("{f:?}").contains("after-respawn")
        {
            break;
        }
    }
}

#[test]
fn a_second_respawn_does_not_break_the_first() {
    let d = start_in_process("rs2");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh("echo gone"));
    wait_exited(&mut c, &id);

    // 两条连接几乎同时换同一个已退出的 pane：至少一个成功，pane 活着、有内容。
    let paths = d.paths.clone();
    let other = id.clone();
    let t = std::thread::spawn(move || {
        let mut c = Client::connect(&paths, ClientKind::Cli).unwrap();
        respawn(&mut c, &other, "echo revived; cat", false)
    });
    let mine = respawn(&mut c, &id, "echo revived; cat", false);
    let theirs = t.join().unwrap();
    assert!(mine.is_ok() != theirs.is_ok(), "{mine:?} {theirs:?}");
    wait_capture(&mut c, &id, "revived");
    let p = c.snapshot().panes.iter().find(|p| p.id == id).unwrap();
    assert!(p.alive && p.exit_code.is_none(), "{p:?}");
}

#[test]
fn a_running_pane_needs_kill_and_only_one_may_wait() {
    let d = start_in_process("rs3");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    // 不理会 TERM / HUP：要等宽限期过了被强杀。
    let id = new_pane(
        &mut c,
        sh("trap '' TERM HUP; echo stubborn; while :; do sleep 1; done"),
    );
    wait_capture(&mut c, &id, "stubborn");
    assert!(respawn(&mut c, &id, "echo no", false).is_err());

    let paths = d.paths.clone();
    let other = id.clone();
    let t = std::thread::spawn(move || {
        let mut c = Client::connect(&paths, ClientKind::Cli).unwrap();
        respawn(&mut c, &other, "echo first; cat", true)
    });
    std::thread::sleep(Duration::from_millis(500));
    assert!(respawn(&mut c, &id, "echo second; cat", true).is_err());
    t.join().unwrap().unwrap();
    wait_capture(&mut c, &id, "first");
}
