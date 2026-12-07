//! Linux：持有进程是 subreaper 时，被收养的孤儿进程也随 pane 结束；但 berth 自己拉起的 daemon
//!（带 `BERTH_DETACHED=1`）不算。单独一个测试可执行文件：subreaper 是整个进程的属性。
#![cfg(target_os = "linux")]

use berth_pty::pty::Pty;
use berth_pty::spawn::SpawnSpec;
use std::ffi::OsString;
use std::io::Read;
use std::time::{Duration, Instant};

fn alive(pid: i32) -> bool {
    // SAFETY: 信号 0 只检查进程是否存在；僵尸也算不在。
    let exists = unsafe { libc::kill(pid, 0) } == 0;
    let zombie = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| {
            s.rsplit_once(')')
                .map(|(_, r)| r.trim_start().starts_with('Z'))
        })
        .unwrap_or(true);
    exists && !zombie
}

#[test]
fn adopted_orphans_die_with_the_pane_but_detached_daemons_do_not() {
    berth_pty::pty::become_subreaper().unwrap();
    // 子 shell 里各起一个后台进程后子 shell 退出：两个 sleep 成为孤儿，被本进程收养。
    // 一个清空了环境（env -i，标签也没了），一个像 berth 拉起的 daemon 那样去掉了 pane 标签、
    // 带着「已脱离」标记（launch.rs 的做法）。
    let script = "(env -i /usr/bin/setsid /bin/sleep 100 & echo escapee=$!.; \
                  env -u BERTH_HOLDER BERTH_DETACHED=1 /usr/bin/setsid /bin/sleep 100 & echo daemon=$!.); \
                  sleep 100";
    let pty = Pty::spawn(&SpawnSpec {
        argv: ["/bin/sh", "-c", script]
            .iter()
            .map(OsString::from)
            .collect(),
        cwd: std::env::temp_dir(),
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        cols: 80,
        rows: 24,
    })
    .unwrap();
    let mut r = pty.reader().unwrap();
    let mut out = String::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut buf = [0u8; 1024];
    while !(out.contains("escapee=") && out.contains("daemon=") && out.matches('.').count() >= 2)
        && Instant::now() < deadline
    {
        let n = r.read(&mut buf).unwrap();
        out.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    let pid = |key: &str| -> i32 {
        let rest = &out[out.find(key).unwrap() + key.len()..];
        rest[..rest.find('.').unwrap()].parse().unwrap()
    };
    let (escapee, daemon) = (pid("escapee="), pid("daemon="));
    // 等两个都被收养（父进程变成本进程）。
    let me = std::process::id().to_string();
    let ppid = |p: i32| {
        std::fs::read_to_string(format!("/proc/{p}/stat"))
            .ok()
            .and_then(|s| {
                s.rsplit_once(')')
                    .and_then(|(_, r)| r.split_whitespace().nth(1).map(str::to_owned))
            })
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while (ppid(escapee).as_deref() != Some(&me) || ppid(daemon).as_deref() != Some(&me))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    pty.kill_tree(Duration::from_millis(200)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while alive(escapee) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let escapee_alive = alive(escapee);
    let daemon_alive = alive(daemon);
    // SAFETY: 清理测试自己起的进程。
    unsafe {
        libc::kill(escapee, libc::SIGKILL);
        libc::kill(daemon, libc::SIGKILL);
    }
    assert!(
        !escapee_alive,
        "an adopted env -i escapee survived kill_tree"
    );
    assert!(
        daemon_alive,
        "a detached berth daemon was killed with the pane"
    );
}
