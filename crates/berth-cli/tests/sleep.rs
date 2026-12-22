//! agent 休眠（规格 F）：真的 daemon、假的 `claude`（perl 写的，占着前台）。
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use berthd::client::Client;
use berthd::paths::Paths;
use common::*;
use serde_json::Value;
use term_proto::msg::{ClientKind, PaneState};

const SESSION: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

/// 假的 `claude`：记下参数与进程号，报会话号，做完一轮；被结束时和真的一样报 SessionEnd。
fn setup(name: &str) -> (Paths, PathBuf, PathBuf) {
    let p = paths(name);
    let base = std::env::temp_dir().join(format!("bsl{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("bin")).unwrap();
    std::fs::create_dir_all(base.join("work")).unwrap();
    let base = base.canonicalize().unwrap();
    let script = base.join("bin/claude");
    let body = format!(
        r#"#!/usr/bin/perl
$| = 1;
# 和真的 Claude Code 一样：hook 没有终端，自成一个会话。
my $away = "/usr/bin/perl -MPOSIX -e 'POSIX::setsid(); exec \@ARGV'";
sub hk {{ open(my $h, "|-", "$away '{b}' hook $_[0] --agent claude >/dev/null"); print $h '{{"session_id":"{SESSION}","source":"startup"' . ($_[1] // "") . '}}'; close $h; }}
$SIG{{HUP}} = $SIG{{TERM}} = sub {{ sleep 1 if -e "slow"; hk("SessionEnd"); exit 0; }};
open(my $f, ">>", "log"); print $f "@ARGV|$$\n"; close $f;
print "\e[?2004h", "LAST SCREEN\r\n";
hk("SessionStart"); hk("UserPromptSubmit");
hk("Stop", -e "background" ? ',"background_tasks":[{{"id":"x"}}]' : "") unless -e "keep-working";
# （macOS 上看不到系统自带程序的环境，也就停不到它们：脱离终端的那个用我们自己的程序。）
use IO::Socket::INET; my $port = IO::Socket::INET->new(Listen => 1, LocalAddr => "127.0.0.1");
# 自己也监听着一个端口；一直带着一个 MCP 服务那样接着管道的子进程。从里面打开的编辑器接着终端；替用户跑的任务脱离了终端。
pipe(my $in, my $keep); unless (fork) {{ open(STDIN, "<&", $in); exec "sleep", "600"; }}
if (-e "editor") {{ my $c = fork; exec "sleep", "88" unless $c; }}
if (-e "job") {{ system("sleep 40 | $away '{b}' daemon proxy --stdio >/dev/null 2>&1 &"); }}
if (-e "editor" || -e "job") {{ open(my $r, ">", "ready"); }}
sleep 1 while 1;
"#,
        b = env!("CARGO_BIN_EXE_berth")
    );
    std::fs::write(&script, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (p, base.join("work"), script)
}

struct Daemon(Paths, Option<Child>);

impl Drop for Daemon {
    fn drop(&mut self) {
        shutdown(&self.0);
        if let Some(mut c) = self.1.take() {
            let _ = c.wait();
        }
    }
}

fn daemon(p: &Paths, script: &Path, extra: &[(&str, &str)]) -> Daemon {
    let path = format!("{}:/usr/bin:/bin", script.parent().unwrap().display());
    let child = Command::new(berthd_exe())
        .arg("--foreground")
        .envs(envs(p))
        .env("PATH", path)
        .env("SHELL", "/bin/sh")
        .envs(extra.iter().copied())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(p, ClientKind::Cli).is_err() {
        assert!(Instant::now() < deadline, "berthd did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    Daemon(p.clone(), Some(child))
}

fn agent(p: &Paths, dir: &Path, script: &Path) -> String {
    let (dir, script) = (dir.to_str().unwrap(), script.to_str().unwrap());
    let args = ["pane", "new", "--cwd", dir, "--", "/usr/bin/perl", script];
    ok(berth(p, &args)).trim().to_string()
}

fn wait(p: &Paths, id: &str, what: &str, f: impl Fn(&PaneState) -> bool) -> PaneState {
    let mut c = Client::connect(p, ClientKind::Cli).unwrap();
    let find = |s: &term_proto::msg::Snapshot| s.panes.iter().find(|x| x.id == id).cloned();
    let r = c.wait(Duration::from_secs(20), |s| find(s).is_some_and(|x| f(&x)));
    r.unwrap_or_else(|_| panic!("{what}"));
    find(c.snapshot()).unwrap()
}

fn done(p: &Paths, id: &str) {
    use term_proto::msg::AgentState;
    let state = |x: &PaneState| x.status.as_ref().map(|s| s.state);
    wait(p, id, "turn done", |x| {
        state(x) == Some(AgentState::Done as i32)
    });
}

fn log(dir: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
    text.lines().map(String::from).collect()
}

fn refused(p: &Paths, args: &[&str]) -> String {
    let o = berth(p, args);
    assert!(!o.status.success(), "{args:?} should be refused");
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn wait_log(dir: &Path, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while log(dir).len() < n {
        assert!(Instant::now() < deadline, "the agent did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn running(pid: &str) -> bool {
    let o = Command::new("/bin/kill").args(["-0", pid]).output();
    o.unwrap().status.success()
}

#[test]
fn an_idle_agent_sleeps_and_comes_back_in_the_same_pane() {
    let (p, work, script) = setup("sl1");
    let d = daemon(&p, &script, &[]);
    let id = agent(&p, &work, &script);
    done(&p, &id);
    // 醒着的再唤醒：什么也不做。
    ok(berth(&p, &["pane", "wake", &id]));
    assert_eq!(log(&work).len(), 1);
    assert!(refused(&p, &["pane", "sleep", &id]).contains("没看过"));
    ok(berth(&p, &["inbox", "read", &id]));
    ok(berth(&p, &["pane", "sleep", &id]));
    let x = wait(&p, &id, "asleep", |x| x.asleep);
    assert!(!x.alive && x.resume == "claude", "{x:?}");
    let first = log(&work)[0].clone();
    let pid = first.split('|').nth(1).unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(5);
    while running(&pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!running(&pid));
    // 最后一屏还在。
    assert!(ok(berth(&p, &["pane", "capture", &id])).contains("LAST SCREEN"));
    assert!(refused(&p, &["pane", "sleep", &id]).contains("已经休眠"));

    // 连着唤醒两次也只起一个。
    ok(berth(&p, &["pane", "wake", &id]));
    ok(berth(&p, &["pane", "wake", &id]));
    let x = wait(&p, &id, "awake", |x| x.alive && !x.asleep);
    assert_eq!(x.exit_code, None);
    done(&p, &id);
    let lines = log(&work);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[1].contains(&format!("--resume {SESSION}|")),
        "{lines:?}"
    );

    // 醒过来之后的第一轮也算没看过。
    assert!(refused(&p, &["pane", "sleep", &id]).contains("没看过"));
    // 醒过来的还能再睡；daemon 重启之后，睡着的当作可以恢复的。
    ok(berth(&p, &["inbox", "read", &id]));
    ok(berth(&p, &["pane", "sleep", &id]));
    wait(&p, &id, "asleep again", |x| x.asleep);
    ok(berth(&p, &["daemon", "stop"]));
    let mut d = d;
    d.1.take().unwrap().wait().unwrap();
    let _d = daemon(&p, &script, &[]);
    let x = wait(&p, &id, "restorable", |x| x.restorable);
    assert_eq!(x.resume, "claude");
}

#[test]
fn a_busy_or_watched_agent_stays_up() {
    let (p, work, script) = setup("sl2");
    let _d = daemon(&p, &script, &[]);
    std::fs::write(work.join("keep-working"), "").unwrap();
    let id = agent(&p, &work, &script);
    wait_log(&work, 1);
    wait(&p, &id, "working", |x| x.status.is_some());
    assert!(refused(&p, &["pane", "sleep", &id]).contains("没有闲着"));
    // 没有会话可接的（普通命令）。
    let dir = work.to_str().unwrap();
    let args = ["pane", "new", "--cwd", dir, "--", "/bin/cat"];
    let cat = ok(berth(&p, &args)).trim().to_string();
    assert!(refused(&p, &["pane", "sleep", &cat]).contains("会话"));
}

/// 停了会丢东西的都不停：后台任务、同一个 pane 里别的程序、从 agent 里打开的编辑器、有窗口看着。
#[test]
fn nothing_else_in_the_pane_is_killed() {
    let (p, work, script) = setup("sl4");
    let _d = daemon(&p, &script, &[]);
    std::fs::write(work.join("background"), "").unwrap();
    let id = agent(&p, &work, &script);
    wait_log(&work, 1);
    std::thread::sleep(Duration::from_millis(700));
    ok(berth(&p, &["inbox", "read", &id]));
    // 有后台任务的那一轮不算做完：状态还是「在跑」。
    let why = refused(&p, &["pane", "sleep", &id]);
    assert!(
        why.contains("后台任务") || why.contains("没有闲着"),
        "{why}"
    );
    std::fs::remove_file(work.join("background")).unwrap();
    for flag in ["editor", "job"] {
        std::fs::write(work.join(flag), "").unwrap();
        let id = agent(&p, &work, &script);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !work.join("ready").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(300));
        ok(berth(&p, &["inbox", "read", &id]));
        let why = refused(&p, &["pane", "sleep", &id]);
        let seen = why.contains("（sleep）") || why.contains("（berth）");
        assert!(seen, "{flag}: {why}");
        std::fs::remove_file(work.join("ready")).unwrap();
        std::fs::remove_file(work.join(flag)).unwrap();
    }
    // 打开作业控制，和用户在交互 shell 里一样：后台的一个、前台的 agent 各是一组。
    let shell = format!(
        "set -m; sleep 77 & /usr/bin/perl '{}'; true",
        script.display()
    );
    let dir = work.to_str().unwrap();
    let args = ["pane", "new", "--cwd", dir, "--", "/bin/bash", "-c", &shell];
    let id = ok(berth(&p, &args)).trim().to_string();
    done(&p, &id);
    ok(berth(&p, &["inbox", "read", &id]));
    let why = refused(&p, &["pane", "sleep", &id]);
    assert!(why.contains("（sleep）"), "{why}");

    let id = agent(&p, &work, &script);
    done(&p, &id);
    ok(berth(&p, &["inbox", "read", &id]));
    let mut c = Client::connect(&p, ClientKind::App).unwrap();
    c.command(term_proto::msg::command_envelope::Command::SetFocus(
        term_proto::msg::SetFocus { pane: id.clone() },
    ))
    .unwrap();
    assert!(refused(&p, &["pane", "sleep", &id]).contains("正显示着"));
    for l in log(&work) {
        assert!(running(l.split('|').nth(1).unwrap()), "{l}");
    }
}

/// daemon 在 agent 还没退干净时没了：下一个接着停完，会话不丢。
#[test]
fn a_daemon_crash_midway_keeps_the_session() {
    let (p, work, script) = setup("sl5");
    let mut d = daemon(&p, &script, &[]);
    std::fs::write(work.join("slow"), "").unwrap();
    let id = agent(&p, &work, &script);
    done(&p, &id);
    ok(berth(&p, &["inbox", "read", &id]));
    ok(berth(&p, &["pane", "sleep", &id]));
    let mut child = d.1.take().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    let _d = daemon(&p, &script, &[]);
    let x = wait(&p, &id, "asleep or restorable", |x| {
        x.asleep || x.restorable
    });
    assert_eq!(x.resume, "claude", "{x:?}");
}

/// 正在停的时候换了进程：换上来的不受影响，daemon 重启之后也不会被停掉。
#[test]
fn a_respawn_midway_forgets_the_sleep() {
    use term_proto::msg::{RespawnPane, command_envelope::Command as Cmd};
    let (p, work, script) = setup("sl7");
    let mut d = daemon(&p, &script, &[]);
    std::fs::write(work.join("slow"), "").unwrap();
    let id = agent(&p, &work, &script);
    done(&p, &id);
    ok(berth(&p, &["inbox", "read", &id]));
    ok(berth(&p, &["pane", "sleep", &id]));
    let mut c = Client::connect(&p, ClientKind::Cli).unwrap();
    c.command(Cmd::RespawnPane(RespawnPane {
        pane: id.clone(),
        argv: vec!["/bin/cat".into()],
        kill: true,
        ..Default::default()
    }))
    .unwrap();
    wait(&p, &id, "respawned", |x| x.alive && x.argv == ["/bin/cat"]);
    drop(c);
    let mut child = d.1.take().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    let _d = daemon(&p, &script, &[]);
    std::thread::sleep(Duration::from_millis(1500));
    let x = wait(&p, &id, "still there", |x| x.alive);
    assert!(!x.asleep, "{x:?}");
}

/// 目录不在了：说清楚，回来了还能唤醒。正在停的时候又要它：停好就醒。
#[test]
fn waking_says_why_it_cannot_and_can_be_tried_again() {
    let (p, work, script) = setup("sl6");
    let _d = daemon(&p, &script, &[]);
    std::fs::write(work.join("slow"), "").unwrap();
    let id = agent(&p, &work, &script);
    done(&p, &id);
    ok(berth(&p, &["inbox", "read", &id]));
    ok(berth(&p, &["pane", "sleep", &id]));
    ok(berth(&p, &["pane", "wake", &id]));
    wait_log(&work, 2);
    done(&p, &id);
    ok(berth(&p, &["inbox", "read", &id]));
    ok(berth(&p, &["pane", "sleep", &id]));
    wait(&p, &id, "asleep", |x| x.asleep);
    let away = work.with_file_name("away");
    std::fs::rename(&work, &away).unwrap();
    let why = refused(&p, &["pane", "wake", &id]);
    assert!(why.contains("打不开") && why.contains(SESSION), "{why}");
    std::fs::rename(&away, &work).unwrap();
    ok(berth(&p, &["pane", "wake", &id]));
    wait_log(&work, 3);
    let list = ok(berth(&p, &["ls"]));
    assert!(list.contains("alive"), "{list}");
}

/// 自动休眠：满了时间、随时能停的才停；有未读的不停。没打开时一直不停。
#[test]
fn idle_agents_fall_asleep_by_themselves_only_when_asked() {
    let (p, work, script) = setup("sl3");
    let _d = daemon(&p, &script, &[("BERTH_SLEEP_AFTER_MS", "800")]);
    let (a, b) = (agent(&p, &work, &script), agent(&p, &work, &script));
    done(&p, &a);
    done(&p, &b);
    ok(berth(&p, &["inbox", "read", &a]));
    wait(&p, &a, "asleep by itself", |x| x.asleep);
    std::thread::sleep(Duration::from_millis(1500));
    let panes: Value = serde_json::from_str(&ok(berth(&p, &["ls", "--json"]))).unwrap();
    let panes = panes
        .as_array()
        .or(panes["panes"].as_array())
        .unwrap()
        .clone();
    let alive = |id: &str| panes.iter().find(|x| x["id"] == id).unwrap()["alive"].clone();
    assert_eq!((alive(&a), alive(&b)), (false.into(), true.into()));
}
