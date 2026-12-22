mod common;

use std::process::{Child, Command as Proc};
use std::time::{Duration, Instant};

use berthd::client::Client;
use berthd::paths::Paths;
use common::*;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{ClientKind, ClosePane, StopDaemon};

fn spawn_daemon(p: &Paths) -> Child {
    Proc::new(env!("CARGO_BIN_EXE_berthd"))
        .arg("--foreground")
        .env("BERTH_RUN_DIR", &p.run_dir)
        .env("BERTH_DATA_DIR", &p.data_dir)
        // 不读开发者自己的配置。
        .env("BERTH_CONFIG", p.data_dir.join("config.toml"))
        .env("BERTH_PTY_EXE", holder_src())
        .spawn()
        .unwrap()
}

fn kill(mut child: Child) {
    child.kill().unwrap(); // Unix: SIGKILL；Windows: TerminateProcess
    child.wait().unwrap();
}

fn stop(p: &Paths, mut child: Child) {
    let mut c = connect_retry(p);
    let ids: Vec<String> = c.snapshot().panes.iter().map(|x| x.id.clone()).collect();
    for id in ids {
        let _ = c.command(Command::ClosePane(ClosePane {
            undo: false,
            pane: id,
            grace_ms: 500,
        }));
    }
    let _ = c.wait(Duration::from_secs(10), |s| {
        s.panes.iter().all(|x| !x.alive)
    });
    let ids: Vec<String> = c.snapshot().panes.iter().map(|x| x.id.clone()).collect();
    for id in ids {
        let _ = c.command(Command::ClosePane(ClosePane {
            undo: false,
            pane: id,
            grace_ms: 500,
        }));
    }
    let _ = c.command(Command::StopDaemon(StopDaemon {}));
    let _ = child.wait();
}

#[test]
fn daemon_restart_keeps_panes_and_processes() {
    let p = paths("restart");
    let d = spawn_daemon(&p);
    let mut c = connect_retry(&p);
    let id = new_pane(&mut c, ticker());
    let before = wait_capture(&mut c, &id, "tick3");
    let seen = max_tick(&before).unwrap();
    drop(c);
    kill(d);

    let d = spawn_daemon(&p);
    let mut c = connect_retry(&p);
    let pane = c.snapshot().panes.iter().find(|x| x.id == id).cloned();
    assert!(
        pane.is_some_and(|x| x.alive),
        "pane survives the daemon restart"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = c.capture(&id, 0).unwrap();
        if max_tick(&text).is_some_and(|n| n > seen + 2) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "process stopped? last screen:\n{text}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(c);
    stop(&p, d);
}

#[test]
fn dead_holder_is_kept_as_exited() {
    let p = paths("deadh");
    let d = spawn_daemon(&p);
    let mut c = connect_retry(&p);
    let id = new_pane(&mut c, sh(&sleep_cmd(30)));
    let _ = c.command(Command::StopDaemon(StopDaemon {}));
    drop(c);
    let mut d = d;
    d.wait().unwrap();
    // daemon 不在时结束这个持有进程（交付 Exited 后它就退出）。
    {
        let holder = berth_pty::client::PtyHolder::connect(
            &p.holder_socket(&id).unwrap(),
            berth_pty::protocol::RESUME_LIVE,
        )
        .unwrap();
        let (mut out, mut input) = holder.split();
        input.kill_tree(Duration::from_secs(1)).unwrap();
        while !matches!(
            out.recv(),
            Ok(berth_pty::client::HolderEvent::Exited(_)) | Err(_)
        ) {}
    }
    std::thread::sleep(Duration::from_millis(300));

    let d = spawn_daemon(&p);
    let mut c = connect_retry(&p);
    let pane = c
        .snapshot()
        .panes
        .iter()
        .find(|x| x.id == id)
        .cloned()
        .expect("record kept");
    assert!(!pane.alive);
    let other = new_pane(&mut c, sh(&sleep_cmd(30)));
    assert!(!other.is_empty(), "daemon still serves");
    drop(c);
    stop(&p, d);
}

#[test]
fn second_daemon_exits() {
    let p = paths("second");
    let d = spawn_daemon(&p);
    drop(connect_retry(&p));
    let mut second = spawn_daemon(&p);
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(s) = second.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "second daemon is still running");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(3));
    drop(Client::connect(&p, ClientKind::Cli).expect("first daemon still serves"));
    stop(&p, d);
}

#[cfg(unix)]
#[test]
fn unrecorded_holder_with_our_prefix_is_adopted() {
    use berth_pty::client::spawn_holder;
    use berth_pty::spawn::SpawnSpec;
    let p = paths("adopt");
    p.ensure().unwrap();
    let spec = SpawnSpec {
        argv: to_os(sh(&sleep_cmd(30))),
        cwd: std::env::temp_dir(),
        env: SpawnSpec::current_env(),
        cols: 80,
        rows: 24,
    };
    spawn_holder(&holder_src(), &spec, &p.holder_socket("orphan01").unwrap())
        .unwrap()
        .detach();
    let foreign = berth_pty::socket::socket_in(&p.run_dir, "berth-spike-1").unwrap();
    spawn_holder(&holder_src(), &spec, &foreign)
        .unwrap()
        .detach();

    let d = spawn_daemon(&p);
    let c = connect_retry(&p);
    let ids: Vec<&str> = c.snapshot().panes.iter().map(|x| x.id.as_str()).collect();
    assert!(ids.contains(&"orphan01"), "{ids:?}");
    assert_eq!(ids.len(), 1, "foreign prefixes are left alone: {ids:?}");
    assert!(c.snapshot().panes[0].alive);
    drop(c);
    stop(&p, d);
    // 清理那个不属于 daemon 的持有进程。
    let holder =
        berth_pty::client::PtyHolder::connect(&foreign, berth_pty::protocol::RESUME_LIVE).unwrap();
    let (mut out, mut input) = holder.split();
    input.kill_tree(Duration::from_secs(1)).unwrap();
    while !matches!(
        out.recv(),
        Ok(berth_pty::client::HolderEvent::Exited(_)) | Err(_)
    ) {}
}

#[test]
fn dead_records_do_not_slow_startup() {
    // 5 条持有进程早已不在的记录：daemon 仍要很快开始服务（CLI 只等 5 秒）。
    let p = paths("deadrec");
    p.ensure().unwrap();
    {
        let mut store = berthd::store::Store::open(&p.db()).unwrap();
        for i in 0..5 {
            store
                .apply(&berthd::state::Persist::Save(berthd::state::DurablePane {
                    id: format!("gone000{i}"),
                    holder: p.holder_id(&format!("gone000{i}")),
                    argv: vec!["sh".into()],
                    cwd: "/".into(),
                    created_unix_ms: 1,
                    closed_until_ms: 0,
                }))
                .unwrap();
        }
    }
    let start = Instant::now();
    let d = spawn_daemon(&p);
    let c = connect_retry(&p);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "startup took {:?}",
        start.elapsed()
    );
    assert_eq!(c.snapshot().panes.iter().filter(|x| !x.alive).count(), 5);
    drop(c);
    stop(&p, d);
}

/// 同 `wait_capture`，等 60 秒：这个测试要打几 MB，机器忙时 10 秒不够。
#[cfg(unix)]
fn slow_capture(c: &mut Client, pane: &str, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let text = c.capture(pane, 0).unwrap();
        if text.contains(needle) {
            return text;
        }
        assert!(Instant::now() < deadline, "{needle:?} never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 规格 J：检查点。输出比持有进程的环形缓冲（4 MiB）多：重启后最早的几行还在（只靠缓冲的话没了），
/// 检查点之后、daemon 不在时来的输出也在。检查点坏了：退回只靠缓冲。pane 关掉，检查点跟着删。
#[cfg(unix)]
#[test]
fn restart_restores_from_the_checkpoint() {
    let p = paths("ckpt");
    let spawn = |p: &Paths| {
        Proc::new(env!("CARGO_BIN_EXE_berthd"))
            .arg("--foreground")
            .env("BERTH_RUN_DIR", &p.run_dir)
            .env("BERTH_DATA_DIR", &p.data_dir)
            .env("BERTH_CONFIG", p.data_dir.join("config.toml"))
            .env("BERTH_PTY_EXE", holder_src())
            .env("BERTH_CHECKPOINT_MS", "200")
            .spawn()
            .unwrap()
    };
    let go = p.data_dir.join("go");
    let script = format!(
        "printf '\\033]2;ck-title\\007'; seq 1 90000 | awk '{{printf \"\\033[3%dmrow %d 中文\\033[0m %s\\n\", $1%7, $1, \"................................\"}}'; \
         echo DONE; while [ ! -e {go} ]; do sleep 0.1; done; echo AFTER; exec sleep 600",
        go = go.display()
    );
    let d = spawn(&p);
    let mut c = connect_retry(&p);
    let id = new_pane(&mut c, sh(&script));
    let deadline = Instant::now() + Duration::from_secs(60);
    let ck = p.data_dir.join("checkpoints").join(&id);
    // 等到有一份检查点（离上一份 1 MiB 才存）：输出一共 4.4 MB 多，比 4 MiB 的缓冲多，
    // 检查点之后的都还在缓冲里。
    let offset = |path: &std::path::Path| -> u64 {
        let saved = std::fs::read(path).unwrap_or_default();
        let head = saved.split(|b| *b == b'\n').nth(1).unwrap_or_default();
        let head = String::from_utf8_lossy(head);
        head.split(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    };
    // 9 万行，机器忙时 10 秒（wait_capture 的时限）打不完。
    while !c.capture(&id, 0).unwrap().contains("DONE") {
        assert!(Instant::now() < deadline, "DONE never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    while offset(&ck) < 1 << 20 {
        assert!(
            Instant::now() < deadline,
            "no recent checkpoint: {}",
            offset(&ck)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(ck.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    let before = c.capture(&id, 200_000).unwrap();
    assert!(before.contains("row 1 中文"), "first rows in history");
    drop(c);
    kill(d);
    std::fs::write(&go, "").unwrap();

    let d = spawn(&p);
    let mut c = connect_retry(&p);
    let after = slow_capture(&mut c, &id, "AFTER");
    let _ = after;
    let after = c.capture(&id, 200_000).unwrap();
    let lines = |t: &str| -> Vec<String> {
        t.lines()
            .map(|l| l.trim_end().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    };
    let (b, a) = (lines(&before), lines(&after));
    assert_eq!(
        &a[..b.len()],
        &b[..],
        "history and screen are the same as before"
    );
    assert_eq!(a[b.len()..], ["AFTER".to_string()]);
    let title = |c: &mut Client| {
        c.snapshot()
            .panes
            .iter()
            .find(|x| x.id == id)
            .map(|x| x.title.clone())
    };
    assert_eq!(
        title(&mut c).as_deref(),
        Some("ck-title"),
        "title sent before the last 4 MiB"
    );
    drop(c);
    kill(d);

    // 坏掉的检查点：退回只靠持有进程的缓冲（最早的行没了，最近的还在）。
    std::fs::write(&ck, b"BERTHCK1\ngarbage").unwrap();
    let d = spawn(&p);
    let mut c = connect_retry(&p);
    let text = slow_capture(&mut c, &id, "AFTER");
    let all = c.capture(&id, 200_000).unwrap();
    assert!(text.contains("DONE"));
    assert!(
        !all.contains("row 1 中文"),
        "the 4 MiB buffer alone lost the first rows"
    );
    drop(c);
    stop(&p, d);
    assert!(!ck.exists(), "closing the pane removes its checkpoint");
}
