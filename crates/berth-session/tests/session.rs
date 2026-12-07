use std::ffi::OsString;
use std::time::{Duration, Instant};

use berth_session::session::{Session, SessionConfig, SessionError};
use term_core::TermEngine;

fn unique(name: &str) -> String {
    format!("t{}-{name}", std::process::id())
}

fn sh(script: &str) -> Vec<OsString> {
    if cfg!(windows) {
        vec!["cmd.exe".into(), "/c".into(), script.into()]
    } else {
        vec!["/bin/sh".into(), "-c".into(), script.into()]
    }
}

fn config(id: &str, argv: Vec<OsString>) -> SessionConfig {
    SessionConfig {
        id: unique(id),
        argv,
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 5,
    }
}

/// 反复 pump，直到 `done` 为真或超时。
fn pump_until(s: &mut Session, done: impl Fn(&Session) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(s) {
        assert!(
            Instant::now() < deadline,
            "timed out; screen: {:?}",
            screen(s)
        );
        s.pump();
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn screen(s: &Session) -> String {
    let g = s.terminal().snapshot();
    (0..g.rows)
        .map(|y| {
            (0..g.cols)
                .map(|x| g.cell(x, y).text().to_string())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn output_reaches_the_terminal() {
    let mut s = Session::open(&config("out", sh("echo hello-berth")), Box::new(|| {})).unwrap();
    pump_until(&mut s, |s| screen(s).contains("hello-berth"));
}

#[test]
fn exited_shell_reports_its_code() {
    let mut s = Session::open(&config("exit", sh("exit 7")), Box::new(|| {})).unwrap();
    pump_until(&mut s, |s| s.exit_code().is_some());
    assert_eq!(s.exit_code(), Some(7));
    assert!(screen(&s).contains("[process exited 7]"), "{}", screen(&s));
}

#[test]
fn input_after_exit_is_ignored() {
    let mut s = Session::open(&config("after", sh("exit 0")), Box::new(|| {})).unwrap();
    pump_until(&mut s, |s| s.exit_code().is_some());
    s.text("ignored");
    s.resize(50, 6);
    assert_eq!(s.terminal().size(), (40, 5));
}

#[cfg(unix)]
#[test]
fn typed_text_is_echoed_by_the_shell() {
    let mut s = Session::open(
        &config("echo", sh("read line; echo got:$line")),
        Box::new(|| {}),
    )
    .unwrap();
    s.text("abc\r");
    pump_until(&mut s, |s| screen(s).contains("got:abc"));
}

#[cfg(unix)]
#[test]
fn reconnect_replays_without_answering_again() {
    // 第一个会话：shell 发出 DSR 查询并等应答，收到后打印它的长度。
    let cfg = config(
        "replay",
        sh("printf '\\033[6n'; IFS= read -rs -d R ans; echo len=${#ans}; sleep 30"),
    );
    let mut first = Session::open(&cfg, Box::new(|| {})).unwrap();
    pump_until(&mut first, |s| screen(s).contains("len="));
    drop(first);
    // 第二个会话重连：历史里的 DSR 不得再次应答，否则 shell 会收到一段多余的 ESC[..R。
    let mut second = Session::open(&cfg, Box::new(|| {})).unwrap();
    assert!(second.reconnected());
    pump_until(&mut second, |s| screen(s).contains("len="));
    std::thread::sleep(Duration::from_millis(300));
    second.pump();
    assert_eq!(
        screen(&second).matches("len=").count(),
        1,
        "{}",
        screen(&second)
    );
    second.shutdown();
}

#[test]
fn missing_shell_is_reported() {
    let argv = vec![OsString::from("/no/such/shell-berth")];
    match Session::open(&config("missing", argv), Box::new(|| {})) {
        Err(SessionError::Spawn { argv, reason }) => {
            assert!(argv.contains("/no/such/shell-berth"), "{argv}");
            assert!(!reason.is_empty());
        }
        Err(other) => panic!("unexpected error {other}"),
        Ok(_) => panic!("started a shell that does not exist"),
    }
}

#[test]
fn notify_is_called_for_output() {
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let h = hits.clone();
    let mut s = Session::open(
        &config("notify", sh("echo x")),
        Box::new(move || {
            h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }),
    )
    .unwrap();
    pump_until(&mut s, |s| s.exit_code().is_some());
    assert!(
        hits.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "output + exit"
    );
}

#[cfg(unix)]
#[test]
fn reconnect_with_a_new_size_resizes_the_pty() {
    // 窗口在两次启动之间变了大小：重连后 PTY 要是新尺寸，历史也按新尺寸的终端重放。
    let mut cfg = config("resize", vec!["/bin/sh".into()]);
    let first = Session::open(&cfg, Box::new(|| {})).unwrap();
    drop(first);
    cfg.cols = 70;
    cfg.rows = 9;
    let mut second = Session::open(&cfg, Box::new(|| {})).unwrap();
    assert!(second.reconnected());
    assert_eq!(second.terminal().size(), (70, 9));
    second.text("stty size\n");
    pump_until(&mut second, |s| screen(s).contains("9 70"));
    second.shutdown();
}

#[cfg(unix)]
#[test]
fn lost_holder_makes_the_session_dead() {
    // 持有进程被杀：会话不再可写，界面据此允许按回车重启。
    let cfg = config("lost", vec!["/bin/sh".into()]);
    let mut s = Session::open(&cfg, Box::new(|| {})).unwrap();
    assert!(!s.is_dead());
    let status = std::process::Command::new("pkill")
        .args(["-f", &format!("{}.sock", cfg.id)])
        .status()
        .unwrap();
    assert!(status.success());
    pump_until(&mut s, Session::is_dead);
    assert_eq!(s.exit_code(), None);
}
