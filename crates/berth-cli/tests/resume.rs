//! 重启后恢复（S6c）：杀掉 daemon 与持有进程当作机器重启，再起 daemon，看恢复出来的 pane。只在 Unix 上测。
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use berthd::client::Client;
use berthd::paths::Paths;
use common::*;
use term_proto::msg::command_envelope::Command as Cmd;
use term_proto::msg::{
    ClientKind, LayoutNode, PaneState, Restore, SaveLayout, Snapshot, WindowLayout,
};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("brs{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

/// 一个假的 `claude`：把参数写进当前目录的 `args`。
fn fake_bin(base: &Path) -> PathBuf {
    let bin = base.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("claude");
    // 和真的一样：接回会话之后经 hook 再报一次会话号（最后一个参数）。
    let body = format!(
        "#!/bin/sh\necho \"$@\" > args\nfor a; do last=$a; done\n\
         printf '{{\"session_id\":\"%s\"}}' \"$last\" | '{}' hook SessionStart --agent claude\nsleep 30\n",
        env!("CARGO_BIN_EXE_berth")
    );
    std::fs::write(&script, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn daemon(p: &Paths, bin: &Path) -> Child {
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let child = Command::new(berthd_exe())
        .arg("--foreground")
        .envs(envs(p))
        .env("PATH", path)
        .env("SHELL", "/bin/sh")
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(p, ClientKind::Cli).is_err() {
        assert!(Instant::now() < deadline, "berthd did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    child
}

/// 机器重启：daemon 与它的持有进程都没了。
fn reboot(p: &Paths, mut d: Child) {
    d.kill().unwrap();
    d.wait().unwrap();
    let run = p.run_dir.display().to_string();
    let _ = Command::new("/usr/bin/pkill")
        .args(["-9", "-f", &run])
        .status();
    std::thread::sleep(Duration::from_millis(500));
}

fn panes(c: &mut Client) -> Vec<PaneState> {
    let _ = c.wait(Duration::from_millis(100), |_| false);
    c.snapshot().panes.clone()
}

fn wait(c: &mut Client, what: &str, f: impl Fn(&Snapshot) -> bool) {
    c.wait(Duration::from_secs(15), f)
        .unwrap_or_else(|_| panic!("{what}"));
}

/// pane 里跑一次 hook，报一个会话号，然后一直开着。
fn agent_pane(p: &Paths, dir: &Path, session: &str) -> String {
    let payload = format!(r#"{{"session_id":"{session}","cwd":"{}"}}"#, dir.display());
    let script = format!(
        "printf '%s' '{payload}' | '{}' hook SessionStart --agent claude; sleep 60",
        env!("CARGO_BIN_EXE_berth")
    );
    let out = Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["pane", "new", "--cwd"])
        .arg(dir)
        .args(["--", "/bin/sh", "-c", &script])
        .envs(envs(p))
        .output()
        .unwrap();
    ok(out).trim().to_string()
}

/// 先报会话号、再跑 `then`（同一个 pane 里）。`session` 空 = 用默认的那个。
fn agent_pane_then(p: &Paths, dir: &Path, session: &str, then: &str) -> String {
    let session = if session.is_empty() {
        "4f7a1e1e-1111-4222-8333-944444444444"
    } else {
        session
    };
    let payload = format!(r#"{{"session_id":"{session}"}}"#);
    let script = format!(
        "printf '%s' '{payload}' | '{b}' hook SessionStart --agent claude; sleep 2; {then}; sleep 60",
        b = env!("CARGO_BIN_EXE_berth")
    );
    let out = Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["pane", "new", "--cwd"])
        .arg(dir)
        .args(["--", "/bin/sh", "-c", &script])
        .envs(envs(p))
        .output()
        .unwrap();
    ok(out).trim().to_string()
}

fn restore(p: &Paths, kind: ClientKind, r: Restore) {
    let mut c = Client::connect(p, kind).unwrap();
    c.command(Cmd::Restore(r)).unwrap();
}

#[test]
fn an_agent_session_comes_back_after_a_reboot() {
    let p = paths("rs1");
    let base = tmp("1");
    let bin = fake_bin(&base);
    let work = base.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let d = daemon(&p, &bin);
    let mut c = Client::connect(&p, ClientKind::Cli).unwrap();
    let id = agent_pane(&p, &work, "0f8fad5b-d9cb-469f-a165-70867728950e");
    // 会话号不合规的不记。
    let bad = agent_pane(&p, &work, "--dangerously-skip-permissions");
    wait(&mut c, "session recorded", |s| {
        s.panes.iter().any(|x| x.id == id && x.resume == "claude")
    });
    let seen = panes(&mut c);
    assert_eq!(seen.iter().find(|x| x.id == bad).unwrap().resume, "");
    drop(c);
    reboot(&p, d);

    let d = daemon(&p, &bin);
    let mut c = Client::connect(&p, ClientKind::Cli).unwrap();
    wait(&mut c, "restorable", |s| {
        s.panes.iter().filter(|x| x.restorable).count() == 2
    });
    let old = panes(&mut c).into_iter().find(|x| x.id == id).unwrap();
    assert_eq!((old.resume.as_str(), old.alive), ("claude", false));
    let old_tab = tab_of(&p, &id).expect("restorable pane keeps its tab");
    // CLI 发来的「以后自动恢复」不算。
    restore(
        &p,
        ClientKind::Cli,
        Restore {
            auto: vec!["claude".into()],
            ..Default::default()
        },
    );
    assert!(!p.data_dir.join("auto_resume").exists());
    restore(
        &p,
        ClientKind::App,
        Restore {
            restore: vec![id.clone()],
            discard: vec![bad.clone()],
            auto: vec!["claude".into(), "nonsense".into()],
        },
    );
    let args = work.join("args");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(&args)
        .is_ok_and(|t| t.contains("0f8fad5b-d9cb-469f-a165-70867728950e"))
    {
        assert!(Instant::now() < deadline, "the session was not resumed");
        std::thread::sleep(Duration::from_millis(100));
    }
    // 经过 Berth 的 claude 包装脚本：前面带上 hook 的配置。
    let got = std::fs::read_to_string(&args).unwrap();
    assert!(
        got.trim()
            .ends_with(" --resume 0f8fad5b-d9cb-469f-a165-70867728950e"),
        "{got}"
    );
    let now = panes(&mut c);
    assert!(
        now.iter().all(|x| x.id != id && x.id != bad),
        "old records go away"
    );
    let new = now.iter().find(|x| x.alive).unwrap();
    assert_eq!(Path::new(&new.cwd).canonicalize().unwrap(), work);
    // 标签里：放弃的、接回来前的旧记录都拿掉了，新的 pane 在某个标签里。
    let snap = Client::connect(&p, ClientKind::Cli)
        .unwrap()
        .snapshot()
        .clone();
    let in_tabs: Vec<String> = snap
        .workspaces
        .iter()
        .flat_map(|w| &w.tabs)
        .filter_map(|t| match &t.kind {
            Some(term_proto::msg::tab::Kind::Terminal(l)) => l.root.clone(),
            _ => None,
        })
        .flat_map(|r| leaves(&r))
        .collect();
    assert!(
        !in_tabs.contains(&bad) && !in_tabs.contains(&id),
        "{in_tabs:?}"
    );
    assert!(in_tabs.contains(&new.id), "{in_tabs:?}");
    assert_eq!(
        tab_of(&p, &new.id).as_ref(),
        Some(&old_tab),
        "restored pane takes the old one's tab"
    );
    let auto = std::fs::read_to_string(p.data_dir.join("auto_resume")).unwrap();
    assert_eq!(auto, "claude\n");

    // 选过「以后自动恢复」：下次重启不问就接回来。
    wait(&mut c, "session recorded again", |s| {
        s.panes.iter().any(|x| x.resume == "claude")
    });
    let _ = std::fs::remove_file(&args);
    reboot(&p, d);
    let d = daemon(&p, &bin);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(&args)
        .is_ok_and(|t| t.contains("0f8fad5b-d9cb-469f-a165-70867728950e"))
    {
        assert!(Instant::now() < deadline, "not resumed automatically");
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(c);
    stop(&p, d);
}

#[test]
fn an_ended_session_or_a_lost_directory_is_not_resumed() {
    let p = paths("rs2");
    let base = tmp("2");
    let bin = fake_bin(&base);
    let (a, b) = (base.join("a"), base.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let d = daemon(&p, &bin);
    let mut c = Client::connect(&p, ClientKind::Cli).unwrap();
    let ended = agent_pane(&p, &a, "7c9e6679-7425-40de-944b-e07fc1f90ae7");
    let lost = agent_pane(&p, &b, "1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed");
    wait(&mut c, "sessions", |s| {
        s.panes.iter().filter(|x| x.resume == "claude").count() == 2
    });
    // 用户自己退出了 agent：SessionEnd 是 agent 那个进程报的（在同一个 pane 里）。
    let end = format!(
        "printf '{{}}' | '{}' hook SessionEnd --agent claude",
        env!("CARGO_BIN_EXE_berth")
    );
    let quit = agent_pane_then(&p, &a, &"0".repeat(0), &end);
    // 先等会话号报上来（一开始本来就是空的），再等它被忘掉。
    wait(&mut c, "session recorded", |s| {
        s.panes.iter().any(|x| x.id == quit && x.resume == "claude")
    });
    wait(&mut c, "session forgotten", |s| {
        s.panes.iter().any(|x| x.id == quit && x.resume.is_empty())
    });
    let _ = ended;
    drop(c);
    reboot(&p, d);
    std::fs::remove_dir_all(&b).unwrap();
    let d = daemon(&p, &bin);
    let mut c = Client::connect(&p, ClientKind::Cli).unwrap();
    wait(&mut c, "restorable", |s| {
        s.panes.iter().filter(|x| x.restorable).count() == 3
    });
    let back = panes(&mut c);
    assert_eq!(back.iter().find(|x| x.id == quit).unwrap().resume, "");
    restore(
        &p,
        ClientKind::App,
        Restore {
            restore: vec![lost.clone()],
            ..Default::default()
        },
    );
    std::thread::sleep(Duration::from_secs(3));
    let now = panes(&mut c);
    assert!(
        now.iter().all(|x| !x.alive),
        "nothing started in a missing directory"
    );
    let old = now.iter().find(|x| x.id == lost).unwrap();
    assert!(!old.restorable, "asked once");
    drop(c);
    stop(&p, d);
}

fn stop(p: &Paths, mut d: Child) {
    shutdown(p);
    let _ = d.wait();
}

/// 只重启 daemon：本来就退出了的 pane 不算「进程不在了、可以恢复」（终审 I2）。
#[test]
fn a_pane_that_exited_by_itself_is_not_restorable() {
    let p = paths("rs3");
    let base = tmp("3");
    let bin = fake_bin(&base);
    let d = daemon(&p, &bin);
    let mut c = Client::connect(&p, ClientKind::Cli).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["pane", "new", "--", "/bin/sh", "-c", "exit 3"])
        .envs(envs(&p))
        .output()
        .unwrap();
    let id = ok(out).trim().to_string();
    wait(&mut c, "exited", |s| {
        s.panes.iter().any(|x| x.id == id && x.exit_code == Some(3))
    });
    drop(c);
    reboot(&p, d);
    let d = daemon(&p, &bin);
    let mut c = Client::connect(&p, ClientKind::Cli).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let pane = panes(&mut c).into_iter().find(|x| x.id == id).unwrap();
    assert!(!pane.restorable);
    drop(c);
    stop(&p, d);
}

fn leaf(pane: &str) -> LayoutNode {
    LayoutNode {
        pane: pane.into(),
        size: 300,
        ..Default::default()
    }
}

fn layout(panes: &[&str]) -> SaveLayout {
    SaveLayout {
        windows: vec![WindowLayout {
            root: Some(LayoutNode {
                children: panes.iter().map(|p| leaf(p)).collect(),
                ..Default::default()
            }),
            focused: panes[0].into(),
        }],
    }
}

/// 分屏规格 3.5：布局存进 daemon，重启后还在；恢复出来的 pane 换了 id，布局跟着换。
#[test]
fn window_layouts_survive_restarts_and_follow_restored_panes() {
    let p = paths("rsl");
    let base = tmp("l");
    let bin = fake_bin(&base);
    let d = daemon(&p, &bin);
    let id = agent_pane(&p, &base, "0f8fad5b-d9cb-469f-a165-70867728950e");
    let save = |kind, l: SaveLayout| {
        let mut c = Client::connect(&p, kind).unwrap();
        ok_reply(c.command(Cmd::SaveLayout(l)).unwrap())
    };
    let want = layout(&[&id, "other"]);
    assert!(
        !save(ClientKind::Cli, want.clone()),
        "only windows may save"
    );
    assert!(save(ClientKind::App, want.clone()));
    assert!(!save(
        ClientKind::App,
        SaveLayout {
            windows: vec![WindowLayout::default()]
        }
    ));
    let mut c = Client::connect(&p, ClientKind::App).unwrap();
    assert_eq!(c.snapshot().layouts, want.windows);
    wait(&mut c, "session recorded", |s| {
        s.panes.iter().any(|x| x.id == id && x.resume == "claude")
    });
    drop(c);
    reboot(&p, d);

    let d = daemon(&p, &bin);
    let mut c = Client::connect(&p, ClientKind::App).unwrap();
    assert_eq!(c.snapshot().layouts, want.windows);
    wait(&mut c, "restorable", |s| {
        s.panes.iter().any(|x| x.restorable)
    });
    restore(
        &p,
        ClientKind::App,
        Restore {
            restore: vec![id.clone()],
            ..Default::default()
        },
    );
    wait(&mut c, "restored", |s| {
        s.panes.iter().any(|x| x.id != id && x.alive) && !s.panes.iter().any(|x| x.id == id)
    });
    let pane = panes(&mut c)[0].clone();
    assert_eq!(pane.replaces, id);
    let new = pane.id;
    let again = Client::connect(&p, ClientKind::App).unwrap();
    assert_eq!(again.snapshot().layouts, layout(&[&new, "other"]).windows);
    drop((c, again));
    reboot(&p, d);
}

fn ok_reply(r: term_proto::msg::CommandReply) -> bool {
    matches!(r.reply, Some(term_proto::msg::command_reply::Reply::Ack(_)))
}

fn leaves(n: &term_proto::msg::LayoutNode) -> Vec<String> {
    if n.children.is_empty() {
        return vec![n.pane.clone()];
    }
    n.children.iter().flat_map(leaves).collect()
}

fn tab_of(p: &Paths, pane: &str) -> Option<String> {
    let snap = Client::connect(p, ClientKind::Cli)
        .unwrap()
        .snapshot()
        .clone();
    snap.workspaces
        .iter()
        .flat_map(|w| &w.tabs)
        .find_map(|t| match &t.kind {
            Some(term_proto::msg::tab::Kind::Terminal(l)) => l
                .root
                .as_ref()
                .filter(|r| leaves(r).iter().any(|x| x == pane))
                .map(|_| t.id.clone()),
            _ => None,
        })
}
