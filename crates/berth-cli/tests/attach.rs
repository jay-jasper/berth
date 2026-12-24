//! `berth attach` 跑在一个伪终端里，测试从主端读写，扮演用户的终端。
#![cfg(unix)]

mod common;

use std::ffi::OsString;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use berth_pty::pty::Pty;
use berth_pty::spawn::SpawnSpec;
use common::*;

struct Attached {
    pty: Pty,
    out: Arc<Mutex<Vec<u8>>>,
    input: Box<dyn Write + Send>,
}

impl Attached {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned()
    }

    fn wait_for(&self, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.text().contains(needle) {
            assert!(
                Instant::now() < deadline,
                "{needle:?} never appeared:\n{:?}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.input.write_all(bytes).unwrap();
        self.input.flush().unwrap();
    }

    fn exit_code(&self) -> i32 {
        self.pty.wait().unwrap()
    }
}

fn attach(p: &berthd::paths::Paths, pane: &str) -> Attached {
    attach_args(p, &["attach", pane])
}

fn attach_args(p: &berthd::paths::Paths, args: &[&str]) -> Attached {
    let mut env = SpawnSpec::current_env();
    env.extend(envs(p).into_iter().map(|(k, v)| (OsString::from(k), v)));
    let pty = Pty::spawn(&SpawnSpec {
        argv: std::iter::once(OsString::from(env!("CARGO_BIN_EXE_berth")))
            .chain(args.iter().map(OsString::from))
            .collect(),
        cwd: std::env::temp_dir(),
        env,
        cols: 80,
        rows: 24,
    })
    .unwrap();
    let out = Arc::new(Mutex::new(Vec::new()));
    let mut reader = pty.reader().unwrap();
    let sink = out.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            sink.lock().unwrap().extend_from_slice(&buf[..n]);
        }
    });
    let input = pty.writer().unwrap();
    Attached { pty, out, input }
}

fn new_pane(p: &berthd::paths::Paths, script: &str) -> String {
    let argv = sh(script);
    let mut args = vec!["pane", "new", "--"];
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

#[test]
fn attach_shows_pane_and_forwards_input() {
    let d = start_daemon("ain");
    let id = new_pane(&d.paths, "echo ready; read x; echo \"got:$x\"; sleep 30");
    let mut a = attach(&d.paths, &id);
    a.wait_for("ready");
    a.send(b"hi\r");
    a.wait_for("got:hi");
    a.send(&[0x1c, 0x1c]);
    assert_eq!(a.exit_code(), 0);
    a.wait_for("\x1b[?2004l");
    a.wait_for("已脱离");
}

#[test]
fn single_detach_key_is_forwarded() {
    let d = start_daemon("akey");
    let id = new_pane(
        &d.paths,
        "stty raw -echo; dd bs=1 count=1 2>/dev/null | od -An -tx1; sleep 30",
    );
    let mut a = attach(&d.paths, &id);
    a.wait_for("\x1b[2J");
    std::thread::sleep(Duration::from_millis(300));
    a.send(&[0x1c]);
    a.wait_for("1c");
    a.send(&[0x1c, 0x1c]);
    assert_eq!(a.exit_code(), 0);
}

#[test]
fn daemon_death_restores_terminal() {
    let mut d = start_daemon("adie");
    let id = new_pane(&d.paths, "echo alive; sleep 30");
    let a = attach(&d.paths, &id);
    a.wait_for("alive");
    d.kill();
    assert_eq!(a.exit_code(), 1);
    a.wait_for("daemon 连接已断开");
    a.wait_for("\x1b[?2004l");
    // 重新拉起 daemon，清理（Drop）才能关掉这个 pane。
    ok(berth(&d.paths, &["daemon", "start"]));
}

#[test]
fn attach_to_missing_pane_exits_4() {
    let d = start_daemon("amiss");
    let o = berth(&d.paths, &["attach", "nosuch"]);
    assert_eq!(o.status.code(), Some(4));
}

/// 本机的配置里写一台叫 box 的远端：传输就是在本机跑 `far` 那个 daemon 的 proxy。
fn near_with_remote(tag: &str, far: &berthd::paths::Paths) -> berthd::paths::Paths {
    let near = paths(tag);
    std::fs::create_dir_all(&near.data_dir).unwrap();
    let q = |s: String| format!("{s:?}");
    std::fs::write(
        near.data_dir.join("config.toml"),
        format!(
            "[[remote]]\nname = \"box\"\ncommand = [\"env\", {}, {}, {}, {}, {}, \"daemon\", \"proxy\", \"--stdio\"]\n",
            q(format!("BERTH_RUN_DIR={}", far.run_dir.display())),
            q(format!("BERTH_DATA_DIR={}", far.data_dir.display())),
            q(format!("BERTH_PTY_EXE={}", holder_exe().display())),
            q(format!("BERTHD_EXE={}", berthd_exe().display())),
            q(env!("CARGO_BIN_EXE_berth").to_string()),
        ),
    )
    .unwrap();
    near
}

/// F5：attach 别的机器上的 pane（经配置里 [[remote]] 的传输；测试里传输就是本机跑 proxy）。
#[test]
fn attach_to_a_pane_on_another_machine() {
    let far = start_daemon("afar");
    let id = new_pane(&far.paths, "echo ready; read x; echo \"got:$x\"; sleep 30");
    let near = near_with_remote("anear", &far.paths);
    let mut a = attach_args(&near, &["attach", "--remote", "box", &id]);
    a.wait_for("ready");
    a.send(b"hi\r");
    a.wait_for("got:hi");
    a.send(&[0x1c, 0x1c]);
    assert_eq!(a.exit_code(), 0);
}

/// 连接断了（远端 daemon 重启、网断）：自己重连，接着用。
#[test]
fn a_remote_attach_reconnects() {
    let mut far = start_daemon("arfar");
    let id = new_pane(&far.paths, "echo ready; read x; echo \"got:$x\"; sleep 60");
    let near = near_with_remote("arnear", &far.paths);
    let mut a = attach_args(&near, &["attach", "--remote", "box", &id]);
    a.wait_for("ready");
    far.kill();
    a.wait_for("重连");
    ok(berth(&far.paths, &["daemon", "start"]));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !a.text().contains("got:hi") {
        assert!(Instant::now() < deadline, "{:?}", a.text());
        a.send(b"hi\r");
        std::thread::sleep(Duration::from_millis(1000));
    }
    a.send(&[0x1c, 0x1c]);
    assert_eq!(a.exit_code(), 0);
}
