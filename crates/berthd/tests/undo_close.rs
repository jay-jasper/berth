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

/// 给持有进程发信号：它是 pane 根进程的父进程。
fn holder_of(pid: u32) -> u32 {
    let out = Proc::new("/bin/ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

fn signal(pid: u32, name: &str) {
    let ok = Proc::new("/bin/kill")
        .args([name, &pid.to_string()])
        .status();
    assert!(ok.unwrap().success());
}

/// 和持有进程的连接断了、正在重连的时候到期：不能当作已经没了，进程一定要结束（终审 1）。
#[test]
fn closing_while_the_connection_is_down_still_ends_the_process() {
    let d = start_with_config("uc8", Some(ONE_SEC));
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    for round in 0..4 {
        let (id, pid) = counting(&mut c);
        let socket = d.paths.holder_socket(&id).unwrap();
        close(&mut c, &id);
        // 一直有别的客户端来接管，直到过了期限。
        let until = Instant::now() + Duration::from_millis(1300 + round * 100);
        while Instant::now() < until {
            let _ = berth_pty::client::PtyHolder::connect(&socket, 0);
            std::thread::sleep(Duration::from_millis(15));
        }
        wait_dead(pid);
    }
}

/// 重启时持有进程一时没有回音：没到期的还能恢复，到期的等它醒了再结束。
#[test]
fn a_holder_that_answers_late_is_neither_lost_nor_leaked() {
    for (name, secs) in [("uc9", 60), ("uca", 1)] {
        let p = paths(name);
        std::fs::create_dir_all(&p.data_dir).unwrap();
        let config = format!("[pane]\nundo_close_secs = {secs}\n");
        std::fs::write(p.data_dir.join("config.toml"), config).unwrap();
        let mut child = spawn(&p);
        let mut c = connect_retry(&p);
        let (id, pid) = counting(&mut c);
        let holder = holder_of(pid);
        close(&mut c, &id);
        child.kill().unwrap();
        child.wait().unwrap();
        drop(c);
        signal(holder, "-STOP");
        let child = spawn(&p);
        let mut c = connect_retry(&p);
        std::thread::sleep(Duration::from_millis(2500));
        assert!(alive(pid));
        signal(holder, "-CONT");
        if secs == 60 {
            let deadline = Instant::now() + Duration::from_secs(15);
            std::thread::sleep(Duration::from_secs(3));
            assert_eq!(undo(&mut c, "").as_ref(), Some(&id));
            while !c.capture(&id, 0).is_ok_and(|t| t.contains("tick")) {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        end(&mut c, &[id], child);
        wait_dead(pid);
    }
}

/// 刚新建、还没连上就关掉。
#[test]
fn closing_a_pane_that_is_still_starting_ends_it() {
    let d = start_in_process("ucb");
    let mut watcher = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    for _ in 0..25 {
        let paths = d.paths.clone();
        let marker = format!("{}", 100_000 + std::process::id());
        let script = format!("exec sleep {marker}");
        let opening = std::thread::spawn(move || {
            let mut c = Client::connect(&paths, ClientKind::Cli).unwrap();
            c.command(Command::NewPane(term_proto::msg::NewPane {
                argv: sh(&script),
                cols: 80,
                rows: 24,
                ..Default::default()
            }))
        });
        watcher
            .wait(Duration::from_secs(10), |s| !s.panes.is_empty())
            .unwrap();
        let id = watcher.snapshot().panes[0].id.clone();
        close(&mut watcher, &id);
        let _ = opening.join().unwrap();
        while undo(&mut watcher, "").is_some() {
            let _ = watcher.command(Command::ClosePane(ClosePane {
                pane: id.clone(),
                grace_ms: 100,
                undo: false,
            }));
        }
        watcher
            .wait(Duration::from_secs(10), |s| s.panes.is_empty())
            .unwrap();
        let left = Proc::new("/usr/bin/pgrep")
            .args(["-f", &format!("sleep {marker}")])
            .output();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut left = left.unwrap().stdout;
        while !left.is_empty() {
            assert!(Instant::now() < deadline, "left running");
            std::thread::sleep(Duration::from_millis(50));
            let again = Proc::new("/usr/bin/pgrep")
                .args(["-f", &format!("sleep {marker}")])
                .output();
            left = again.unwrap().stdout;
        }
    }
}

/// daemon 停止时等着关掉的那个，开着的 pane 正好在这时退出：它最后的输出与退出码留给下次启动（终审 2）。
#[test]
fn stopping_does_not_swallow_what_open_panes_say() {
    let mut d = start_in_process("ucc");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let stubborn = new_pane(
        &mut c,
        sh("trap '' HUP TERM; echo ready; while :; do sleep 0.1; done"),
    );
    wait_capture(&mut c, &stubborn, "ready");
    let open = new_pane(&mut c, sh("echo start; sleep 1; echo result; exit 3"));
    wait_capture(&mut c, &open, "start");
    close(&mut c, &stubborn);
    c.command(Command::StopDaemon(StopDaemon {})).unwrap();
    d.handle.take().unwrap().join().unwrap().unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    let child = spawn(&d.paths);
    let mut c = connect_retry(&d.paths);
    wait_capture(&mut c, &open, "result");
    c.wait(Duration::from_secs(5), |s| {
        s.panes.iter().any(|p| p.exit_code == Some(3))
    })
    .unwrap();
    end(&mut c, &[open], child);
}

#[test]
fn an_ambiguous_name_is_refused() {
    let d = start_in_process("ucd");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let mut seen = std::collections::HashMap::new();
    // 直到有两个 id 的第一个字相同。
    let (a, b) = loop {
        let (id, _) = counting(&mut c);
        close(&mut c, &id);
        if let Some(other) = seen.insert(id.chars().next().unwrap(), id.clone()) {
            break (other, id);
        }
    };
    if undo(&mut c, &a[..1]).is_some() {
        panic!("picked one of {a} and {b}");
    }
    assert_eq!(undo(&mut c, &b).as_ref(), Some(&b));
}

/// 持有进程很久没有回音时就恢复：不当作已经退出，醒了照样能用；本来就开着的也一样。
#[test]
fn a_slow_holder_is_not_shown_as_exited_for_good() {
    let p = paths("uce");
    let mut child = spawn(&p);
    let mut c = connect_retry(&p);
    let (closed, a) = counting(&mut c);
    let (open, b) = counting(&mut c);
    let holders = [holder_of(a), holder_of(b)];
    close(&mut c, &closed);
    child.kill().unwrap();
    child.wait().unwrap();
    drop(c);
    for h in holders {
        signal(h, "-STOP");
    }
    let child = spawn(&p);
    let mut c = connect_retry(&p);
    assert_eq!(undo(&mut c, "").as_ref(), Some(&closed));
    std::thread::sleep(Duration::from_secs(5));
    for h in holders {
        signal(h, "-CONT");
    }
    let live = |s: &term_proto::msg::Snapshot| s.panes.iter().filter(|p| p.alive).count() == 2;
    c.wait(Duration::from_secs(30), live).unwrap();
    for id in [&closed, &open] {
        // 刚连上时画面可能还没回来：先等到有数，再等它往上走。
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let tick = loop {
            if let Some(t) = max_tick(&c.capture(id, 0).unwrap()) {
                break t;
            }
            assert!(std::time::Instant::now() < deadline, "no tick in {id}");
            std::thread::sleep(Duration::from_millis(50));
        };
        wait_capture(&mut c, id, &format!("tick{}", tick + 5));
    }
    end(&mut c, &[closed, open], child);
    wait_dead(a);
    wait_dead(b);
}
