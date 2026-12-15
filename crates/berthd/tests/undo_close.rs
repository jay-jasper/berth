//! 撤销关闭（S5d 计划 1）：真的 daemon、真的进程。
#![cfg(unix)]

mod common;

use std::process::{Child, Command as Proc};
use std::time::{Duration, Instant};

use berthd::client::Client;
use berthd::paths::Paths;
use common::*;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::command_reply::Reply;
use term_proto::msg::{Ack, ClientKind, ClosePane, StopDaemon, UndoClose};

const ONE_SEC: &str = "[pane]\nundo_close_secs = 1\n";

fn close(c: &mut Client, id: &str) -> Ack {
    let reply = c.command(Command::ClosePane(ClosePane {
        pane: id.into(),
        grace_ms: 0,
        undo: true,
    }));
    match reply.unwrap().reply {
        Some(Reply::Ack(a)) => a,
        other => panic!("{other:?}"),
    }
}

fn undo(c: &mut Client, id: &str) -> Option<String> {
    let reply = c.command(Command::UndoClose(UndoClose { pane: id.into() }));
    match reply.unwrap().reply {
        Some(Reply::Ack(a)) => Some(a.pane),
        _ => None,
    }
}

/// 一个会报自己进程号、忽略 HUP 之外什么都不特别的 pane；返回 (id, 进程号)。
fn counting(c: &mut Client) -> (String, u32) {
    let script = "echo pid=$$; i=0; while :; do echo tick$i; i=$((i+1)); sleep 0.1; done";
    let id = new_pane(c, sh(script));
    let text = wait_capture(c, &id, "tick0");
    let at = text.find("pid=").unwrap() + 4;
    let pid = text[at..].lines().next().unwrap().trim().parse().unwrap();
    (id, pid)
}

fn alive(pid: u32) -> bool {
    let mut kill = Proc::new("/bin/kill");
    kill.args(["-0", &pid.to_string()]);
    kill.output().unwrap().status.success()
}

fn wait_dead(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(pid) {
        assert!(Instant::now() < deadline, "process {pid} is still running");
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn ids(c: &mut Client) -> Vec<String> {
    c.wait(Duration::from_millis(50), |_| false).ok();
    c.snapshot().panes.iter().map(|p| p.id.clone()).collect()
}

#[test]
fn an_undone_close_gives_the_same_process_and_screen_back() {
    let d = start_in_process("uc1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let (a, pid) = counting(&mut c);
    let (b, _) = counting(&mut c);
    assert_eq!(close(&mut c, &a).undo_secs, 60);
    assert_eq!(close(&mut c, &b).undo_secs, 60);
    assert!(ids(&mut c).is_empty());
    assert!(c.capture(&a, 0).is_err(), "gone for every client");
    let before = 5;
    std::thread::sleep(Duration::from_millis(1000));
    // 最近关的先回来。
    assert_eq!(undo(&mut c, "").as_ref(), Some(&b));
    assert_eq!(undo(&mut c, "").as_ref(), Some(&a));
    assert_eq!(undo(&mut c, ""), None);
    assert!(alive(pid));
    assert_eq!(ids(&mut c).len(), 2);
    // 关掉期间的输出也在，而且还在接着来。
    let tick = max_tick(&c.capture(&a, 0).unwrap()).unwrap();
    assert!(tick > before, "{tick}");
    let next = format!("tick{}", tick + 5);
    wait_capture(&mut c, &a, &next);
    // 恢复之后还能再关、再按名字恢复。
    close(&mut c, &a);
    assert_eq!(undo(&mut c, &a[..6]), Some(a));
}

#[test]
fn a_closed_pane_ends_when_its_time_is_up() {
    let d = start_with_config("uc2", Some(ONE_SEC));
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let (id, pid) = counting(&mut c);
    assert_eq!(close(&mut c, &id).undo_secs, 1);
    assert!(alive(pid));
    wait_dead(pid);
    assert_eq!(undo(&mut c, ""), None);
    // 恢复过的，原来的到期时刻不算数。
    let (id, pid) = counting(&mut c);
    close(&mut c, &id);
    assert!(undo(&mut c, "").is_some());
    std::thread::sleep(Duration::from_millis(1500));
    assert!(alive(pid));
    // 配置里关掉：立刻结束。
    std::fs::write(
        d.paths.data_dir.join("config.toml"),
        "[pane]\nundo_close_secs = 0\n",
    )
    .unwrap();
    assert_eq!(close(&mut c, &id).undo_secs, 0);
    wait_dead(pid);
}

#[test]
fn a_program_that_ends_while_closed_can_still_be_looked_at() {
    let d = start_in_process("uc3");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh("echo start; sleep 0.7; echo result; exit 3"));
    wait_capture(&mut c, &id, "start");
    close(&mut c, &id);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(undo(&mut c, "").is_some());
    c.wait(Duration::from_secs(5), |s| !s.panes.is_empty())
        .unwrap();
    let pane = c.snapshot().panes[0].clone();
    assert_eq!((pane.alive, pane.exit_code), (false, Some(3)));
    assert!(c.capture(&id, 0).unwrap().contains("result"));
    // 已经退出的：关掉就是没了。
    assert_eq!(close(&mut c, &id).undo_secs, 0);
    assert_eq!(undo(&mut c, ""), None);
}

#[test]
fn only_so_many_are_kept() {
    let d = start_in_process("uc4");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let panes: Vec<(String, u32)> = (0..22).map(|_| counting(&mut c)).collect();
    for (id, _) in &panes {
        close(&mut c, id);
    }
    wait_dead(panes[0].1);
    wait_dead(panes[1].1);
    assert!(alive(panes[2].1));
    let mut back = 0;
    while undo(&mut c, "").is_some() {
        back += 1;
    }
    assert_eq!(back, 20);
}

#[test]
fn stopping_the_daemon_ends_closed_panes_but_not_open_ones() {
    let mut d = start_in_process("uc5");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let (closed, gone) = counting(&mut c);
    let (open, stays) = counting(&mut c);
    close(&mut c, &closed);
    c.command(Command::StopDaemon(StopDaemon {})).unwrap();
    d.handle.take().unwrap().join().unwrap().unwrap();
    wait_dead(gone);
    assert!(alive(stays));
    // 再起来：只剩开着的。
    let child = spawn(&d.paths);
    let mut c = connect_retry(&d.paths);
    assert_eq!(ids(&mut c), std::slice::from_ref(&open));
    end(&mut c, &[open], child);
    wait_dead(stays);
}

fn spawn(p: &Paths) -> Child {
    Proc::new(env!("CARGO_BIN_EXE_berthd"))
        .arg("--foreground")
        .env("BERTH_RUN_DIR", &p.run_dir)
        .env("BERTH_DATA_DIR", &p.data_dir)
        .env("BERTH_CONFIG", p.data_dir.join("config.toml"))
        .env("BERTH_PTY_EXE", holder_src())
        .spawn()
        .unwrap()
}

fn end(c: &mut Client, panes: &[String], mut child: Child) {
    for pane in panes {
        let _ = c.command(Command::ClosePane(ClosePane {
            pane: pane.clone(),
            grace_ms: 200,
            undo: false,
        }));
    }
    let _ = c.wait(Duration::from_secs(5), |s| s.panes.is_empty());
    let _ = c.command(Command::StopDaemon(StopDaemon {}));
    let _ = child.wait();
}

/// daemon 被杀掉、没来得及收尾：再起来时没到期的还能恢复，过期的结束掉。
#[test]
fn a_crash_neither_leaks_nor_loses_closed_panes() {
    for (name, secs) in [("uc6", 60), ("uc7", 1)] {
        let p = paths(name);
        std::fs::create_dir_all(&p.data_dir).unwrap();
        let config = format!("[pane]\nundo_close_secs = {secs}\n");
        std::fs::write(p.data_dir.join("config.toml"), config).unwrap();
        let mut child = spawn(&p);
        let mut c = connect_retry(&p);
        let (id, pid) = counting(&mut c);
        assert_eq!(close(&mut c, &id).undo_secs, secs);
        child.kill().unwrap();
        child.wait().unwrap();
        drop(c);
        std::thread::sleep(Duration::from_millis(1200));
        assert!(alive(pid));
        let child = spawn(&p);
        let mut c = connect_retry(&p);
        assert!(ids(&mut c).is_empty());
        if secs == 1 {
            wait_dead(pid);
            assert_eq!(undo(&mut c, ""), None);
        } else {
            assert_eq!(undo(&mut c, "").as_ref(), Some(&id));
            let tick = max_tick(&c.capture(&id, 0).unwrap()).unwrap();
            wait_capture(&mut c, &id, &format!("tick{}", tick + 5));
        }
        end(&mut c, &[id], child);
        wait_dead(pid);
    }
}
