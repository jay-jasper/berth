use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use berth_pty::client::HolderInfo;
use berthd::ids::new_pane_id;
use berthd::pane::{PaneEvent, PaneIo, PaneSpawn, PaneTerm, build_env, spawn};
use berthd::paths::Paths;

fn paths(name: &str) -> Paths {
    // 短路径：macOS 的 Unix socket 路径上限 104 字节。
    let base = std::env::temp_dir().join(format!("bd{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let p = Paths {
        run_dir: base.join("r"),
        data_dir: base.join("d"),
    };
    p.ensure().unwrap();
    p
}

fn holder_src() -> PathBuf {
    berth_session::locate::holder_exe().expect("run `cargo build -p berth-pty` first")
}

fn sh(script: &str) -> Vec<OsString> {
    if cfg!(windows) {
        vec!["cmd.exe".into(), "/c".into(), script.into()]
    } else {
        vec!["/bin/sh".into(), "-c".into(), script.into()]
    }
}

struct Live {
    /// 只有 Unix 专属的重放测试读它。
    #[cfg_attr(windows, allow(dead_code))]
    info: HolderInfo,
    io: PaneIo,
    rx: Receiver<PaneEvent>,
    term: PaneTerm,
}

fn start(p: &Paths, argv: Vec<OsString>) -> (String, Live) {
    let id = new_pane_id();
    spawn(
        p,
        &id,
        &holder_src(),
        PaneSpawn {
            argv,
            cwd: std::env::temp_dir(),
            env: build_env(Vec::new(), &id),
            cols: 80,
            rows: 24,
        },
    )
    .unwrap();
    let live = connect(p, &id);
    (id, live)
}

fn connect(p: &Paths, id: &str) -> Live {
    let (tx, rx) = channel();
    let (info, io) = PaneIo::connect(
        &p.holder_socket(id).unwrap(),
        Duration::from_secs(5),
        move |ev| {
            let _ = tx.send(ev);
        },
    )
    .unwrap();
    let term = PaneTerm::new(&info);
    Live { info, io, rx, term }
}

/// 把输出喂进终端，直到 `done` 为真；返回见过的最大输出结尾偏移。
fn pump_until(live: &mut Live, done: impl Fn(&PaneTerm) -> bool) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut end = 0;
    while !done(&live.term) {
        assert!(
            Instant::now() < deadline,
            "timed out; screen:\n{}",
            live.term.capture(0)
        );
        if let Ok(PaneEvent::Output { offset, bytes }) =
            live.rx.recv_timeout(Duration::from_millis(50))
        {
            end = end.max(offset + bytes.len() as u64);
            let (replies, _) = live.term.feed(offset, &bytes);
            if !replies.is_empty() {
                live.io.write(replies);
            }
        }
    }
    end
}

fn cleanup(live: Live) {
    live.io.kill(Duration::from_secs(1));
    std::thread::sleep(Duration::from_millis(200));
}

#[test]
fn spawned_shell_output_reaches_the_terminal() {
    let p = paths("out");
    let script = if cfg!(windows) {
        "echo hello & ping -n 30 127.0.0.1 >nul"
    } else {
        "printf hello; sleep 30"
    };
    let (_, mut live) = start(&p, sh(script));
    pump_until(&mut live, |t| t.capture(0).contains("hello"));
    cleanup(live);
}

#[test]
fn input_is_written_to_the_pty() {
    let p = paths("in");
    let argv: Vec<OsString> = if cfg!(windows) {
        vec!["cmd.exe".into(), "/q".into()]
    } else {
        vec!["/bin/cat".into()]
    };
    let (_, mut live) = start(&p, argv);
    live.io.write(b"ping-input\r".to_vec());
    pump_until(&mut live, |t| t.capture(0).contains("ping-input"));
    cleanup(live);
}

#[cfg(unix)]
#[test]
fn history_replay_does_not_answer_queries() {
    let p = paths("hist");
    let (id, first) = start(&p, sh("printf '\\033[6n'; sleep 30"));
    std::thread::sleep(Duration::from_millis(300));
    drop(first);
    let mut second = connect(&p, &id);
    let history_end = second.info.history_end;
    assert!(history_end > 0, "the query is in the holder's buffer");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = 0;
    while seen < history_end && Instant::now() < deadline {
        if let Ok(PaneEvent::Output { offset, bytes }) =
            second.rx.recv_timeout(Duration::from_millis(100))
        {
            let (replies, _) = second.term.feed(offset, &bytes);
            if offset < history_end {
                assert!(
                    replies.is_empty(),
                    "replayed query must not be answered again"
                );
            }
            seen = seen.max(offset + bytes.len() as u64);
        }
    }
    assert!(seen >= history_end);
    cleanup(second);
}

#[test]
fn env_overrides_term_and_sets_pane_id() {
    let env = build_env(
        vec![("TERM".into(), "dumb".into()), ("FOO".into(), "1".into())],
        "abcd1234",
    );
    let get = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
    assert_eq!(get("TERM"), Some("xterm-256color".into()));
    assert_eq!(get("COLORTERM"), Some("truecolor".into()));
    assert_eq!(get("BERTH_PANE_ID"), Some("abcd1234".into()));
    assert_eq!(get("FOO"), Some("1".into()));
    assert_eq!(env.iter().filter(|(k, _)| k == "TERM").count(), 1);
}

#[test]
fn dropping_paneio_leaves_the_shell_running() {
    let p = paths("drop");
    let script = if cfg!(windows) {
        "for /l %i in (0,1,100000) do @(echo x%i & ping -n 1 -w 100 127.0.0.1 >nul)"
    } else {
        "i=0; while :; do echo x$i; i=$((i+1)); sleep 0.1; done"
    };
    let (id, mut first) = start(&p, sh(script));
    let seen = pump_until(&mut first, |t| t.capture(0).contains("x3"));
    drop(first);
    let mut second = connect(&p, &id);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "no new output after reconnect");
        if let Ok(PaneEvent::Output { offset, bytes }) =
            second.rx.recv_timeout(Duration::from_millis(100))
            && offset + bytes.len() as u64 > seen + 16
        {
            break;
        }
    }
    let _ = second.term.feed(0, b"");
    cleanup(second);
}
