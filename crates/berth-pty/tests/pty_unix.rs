#![cfg(unix)]

use berth_pty::pty::Pty;
use berth_pty::spawn::SpawnSpec;
use rustix::process::{Pid, test_kill_process};
use std::ffi::OsString;
use std::io::Read;
use std::ops::Deref;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// 测试结束（包括断言失败）时清掉这个 PTY 下的所有进程。
struct Guard(Pty);

impl Deref for Guard {
    type Target = Pty;
    fn deref(&self) -> &Pty {
        &self.0
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill_tree(Duration::ZERO);
    }
}

fn spec(script: &str, env: &[(&str, &str)]) -> SpawnSpec {
    let mut env: Vec<(OsString, OsString)> =
        env.iter().map(|(k, v)| (k.into(), v.into())).collect();
    env.push(("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into()));
    SpawnSpec {
        argv: vec![
            OsString::from("/bin/sh"),
            OsString::from("-c"),
            OsString::from(script),
        ],
        cwd: std::env::temp_dir(),
        env,
        cols: 80,
        rows: 24,
    }
}

fn sh(script: &str) -> Guard {
    Guard(Pty::spawn(&spec(script, &[])).unwrap())
}

/// 后台读取直到 EOF 或找到 needle（needle 为空则一直读到 EOF），最长 timeout。
fn read_until(mut r: Box<dyn Read + Send>, needle: &str, timeout: Duration) -> String {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(b) => {
                out.extend(b);
                if !needle.is_empty() && String::from_utf8_lossy(&out).contains(needle) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 从 `pid=<数字>` 里取出 pid。
fn pid_after(out: &str, key: &str) -> Pid {
    let raw = out
        .split(key)
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no {key} in {out:?}"));
    Pid::from_raw(raw).unwrap()
}

fn assert_dies(pid: Pid, within: Duration) {
    let deadline = Instant::now() + within;
    while test_kill_process(pid).is_ok() {
        assert!(Instant::now() < deadline, "process {pid:?} is still alive");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn runs_command_and_reports_exit_code() {
    let pty = sh("printf hello; exit 3");
    let out = read_until(pty.reader().unwrap(), "", Duration::from_secs(10));
    assert!(out.contains("hello"), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 3);
    assert_eq!(pty.wait().unwrap(), 3, "wait can be called again");
}

#[test]
fn death_by_signal_is_reported_as_128_plus_signal() {
    let pty = sh("kill -TERM $$; sleep 5");
    assert_eq!(pty.wait().unwrap(), 128 + libc::SIGTERM);
}

#[test]
fn child_sees_terminal_size_and_resize() {
    let pty = sh("sleep 1; stty size");
    pty.resize(100, 30).unwrap();
    let out = read_until(pty.reader().unwrap(), "30 100", Duration::from_secs(10));
    assert!(out.contains("30 100"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn child_has_controlling_terminal() {
    let pty = sh("tty");
    let out = read_until(pty.reader().unwrap(), "", Duration::from_secs(10));
    assert!(out.contains("/dev/"), "{out:?}");
    assert!(!out.contains("not a tty"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn child_environment_is_exactly_the_spec_plus_term() {
    // 测试进程自己的环境里一定有 HOME 或 CARGO_*；它们不应出现在子进程里。
    let pty =
        Guard(Pty::spawn(&spec("env; echo end-of-env", &[("ONLY_FROM_SPEC", "1=2")])).unwrap());
    let out = read_until(pty.reader().unwrap(), "end-of-env", Duration::from_secs(10));
    assert!(out.contains("ONLY_FROM_SPEC=1=2"), "{out:?}");
    assert!(out.contains("TERM=xterm-256color"), "{out:?}");
    assert!(!out.contains("HOME="), "{out:?}");
    assert!(!out.contains("CARGO"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn term_from_the_spec_is_kept() {
    let pty = Guard(Pty::spawn(&spec("echo term=$TERM.", &[("TERM", "dumb")])).unwrap());
    let out = read_until(pty.reader().unwrap(), "term=", Duration::from_secs(10));
    assert!(out.contains("term=dumb."), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn child_starts_with_default_signal_dispositions_and_empty_mask() {
    // 让调用线程屏蔽 SIGTERM、整个进程忽略 SIGUSR1，模拟一个「不干净」的父进程。
    // SAFETY: 只改信号掩码与处置，下面原样恢复。
    let old_mask = unsafe {
        let mut block: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut block);
        libc::sigaddset(&mut block, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &block, &mut old);
        libc::signal(libc::SIGUSR1, libc::SIG_IGN);
        old
    };
    // 子进程不往终端写任何东西：没人读主端时，macOS 上带着未读输出的进程无法完成退出。
    let ignored = sh("kill -USR1 $$; sleep 1; exit 0");
    let blocked = sh("kill -TERM $$; sleep 1; exit 0");
    // SAFETY: 恢复上面改动的状态。
    unsafe {
        libc::signal(libc::SIGUSR1, libc::SIG_DFL);
        libc::pthread_sigmask(libc::SIG_SETMASK, &old_mask, std::ptr::null_mut());
    }
    assert_eq!(
        ignored.wait().unwrap(),
        128 + libc::SIGUSR1,
        "SIGUSR1 was still ignored in the child"
    );
    assert_eq!(
        blocked.wait().unwrap(),
        128 + libc::SIGTERM,
        "SIGTERM was still blocked in the child"
    );
}

#[test]
fn inherited_descriptors_do_not_leak_into_the_child() {
    // dup 出来的描述符没有 close-on-exec 标志，exec 时会被继承。
    // SAFETY: dup / close 只操作本测试自己的描述符。
    let fd = unsafe { libc::dup(0) };
    assert!(fd > 2);
    let pty = sh(&format!(
        "if [ -e /dev/fd/{fd} ]; then echo fd-leaked; else echo fd-clean; fi"
    ));
    // SAFETY: 同上。
    unsafe { libc::close(fd) };
    let out = read_until(pty.reader().unwrap(), "", Duration::from_secs(10));
    assert!(out.contains("fd-clean"), "{out:?}");
    pty.wait().unwrap();
}

#[test]
fn kill_tree_kills_background_children() {
    let pty = sh("sleep 100 & echo pid=$!; wait");
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let grandchild = pid_after(&out, "pid=");
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    assert_dies(grandchild, Duration::from_secs(5));
}

#[test]
fn kill_tree_kills_job_control_background_jobs() {
    // set -m：后台作业有自己的进程组，给根进程的进程组发信号杀不到它。
    let pty = sh("set -m; sleep 100 & echo pid=$!; wait");
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let job = pid_after(&out, "pid=");
    assert_ne!(
        rustix::process::getpgid(Some(job))
            .unwrap()
            .as_raw_nonzero()
            .get() as u32,
        pty.root_pid()
    );
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    assert_dies(job, Duration::from_secs(5));
}

#[test]
fn kill_tree_kills_hup_ignoring_processes_after_the_grace_period() {
    // 根进程忽略 SIGHUP；nohup 启动的作业也忽略：两者都只能在宽限期后被 SIGKILL。
    let pty =
        sh("trap '' HUP; set -m; nohup sleep 100 >/dev/null 2>&1 & echo pid=$!; wait; sleep 100");
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let job = pid_after(&out, "pid=");
    let grace = Duration::from_millis(400);
    let started = Instant::now();
    pty.kill_tree(grace).unwrap();
    assert!(
        started.elapsed() >= grace,
        "returned after {:?}, before the grace period ended",
        started.elapsed()
    );
    assert_eq!(pty.wait().unwrap(), 128 + libc::SIGKILL);
    assert_dies(job, Duration::from_secs(5));
}

#[test]
fn kill_tree_returns_as_soon_as_everything_has_exited() {
    let pty = sh("sleep 100");
    let started = Instant::now();
    pty.kill_tree(Duration::from_secs(30)).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(pty.wait().unwrap(), 128 + libc::SIGHUP);
}

#[test]
fn kill_tree_after_exit_finds_nothing_to_signal() {
    let pty = sh("exit 0");
    assert_eq!(pty.wait().unwrap(), 0);
    let started = Instant::now();
    pty.kill_tree(Duration::from_secs(30)).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn kill_tree_kills_processes_that_called_setsid() {
    let script = "perl -e 'use POSIX; setsid(); print \"pid=$$\\n\"; sleep 100' & wait";
    let pty = sh(script);
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let escapee = pid_after(&out, "pid=");
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while test_kill_process(escapee).is_ok() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    let survived = test_kill_process(escapee).is_ok();
    let _ = rustix::process::kill_process(escapee, rustix::process::Signal::KILL);
    assert!(!survived, "the setsid() escapee survived kill_tree");
}

#[test]
fn unreadable_environ_is_skipped() {
    // pid 1 的环境本进程读不到（或没有这个标签）：不报错、不算进来。
    assert!(!berth_pty::pty::process_has_tag(1, "berth-nonexistent-tag"));
}

#[test]
fn root_process_carries_a_unique_tag() {
    // 外层环境里的标签（例如在某个 pane 里跑测试）被覆盖成这个 pane 自己的。
    let a = Guard(
        Pty::spawn(&spec(
            "echo tag=$BERTH_HOLDER.; sleep 100",
            &[("BERTH_HOLDER", "outer")],
        ))
        .unwrap(),
    );
    let b = sh("sleep 100");
    assert_ne!(a.tag(), b.tag());
    let out = read_until(a.reader().unwrap(), ".", Duration::from_secs(10));
    assert!(out.contains(&format!("tag={}.", a.tag())), "{out:?}");
    // macOS 不给别的进程看 Apple 平台二进制（/bin/sh）的环境，只在 Linux 上直接读。
    #[cfg(target_os = "linux")]
    {
        assert!(berth_pty::pty::process_has_tag(a.root_pid(), a.tag()));
        assert!(!berth_pty::pty::process_has_tag(a.root_pid(), b.tag()));
    }
}

/// 父进程已经退出的逃逸者：不在会话里、也不再是根进程的后代，只能靠环境标签找到。
/// （macOS 上 Apple 平台二进制的环境读不到，只在 Linux 上测。）
#[cfg(target_os = "linux")]
#[test]
fn kill_tree_kills_orphaned_setsid_escapee() {
    let script =
        "perl -e 'use POSIX; exit 0 if fork; setsid(); print \"pid=$$\\n\"; sleep 100'; sleep 100";
    let pty = sh(script);
    let out = read_until(pty.reader().unwrap(), "\n", Duration::from_secs(10));
    let escapee = pid_after(&out, "pid=");
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while test_kill_process(escapee).is_ok() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    let survived = test_kill_process(escapee).is_ok();
    let _ = rustix::process::kill_process(escapee, rustix::process::Signal::KILL);
    assert!(
        !survived,
        "the orphaned setsid() escapee survived kill_tree"
    );
}
