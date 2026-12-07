//! 驱动真实的 `berth-rec` 可执行文件。`record` 的用例把它放进一个 PTY 里运行（仅 Unix）。

use berth_rec::{DIR_INPUT, DIR_OUTPUT, Header, RecWriter};
use std::fs::File;
use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_berth-rec");

fn tmp(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
fn scan_prints_header_findings_and_summary() {
    let path = tmp("scan-ok.berthrec.local");
    let header = Header {
        app: "demo".into(),
        version: "1.0".into(),
        cols: 80,
        rows: 24,
        platform: "macos".into(),
        env: vec![("TERM".into(), "xterm-256color".into())],
    };
    let mut w = RecWriter::new(File::create(&path).unwrap(), &header).unwrap();
    w.record(DIR_OUTPUT, b"\x1b]7501;state=working\x07\x1b[c")
        .unwrap();
    w.record(DIR_INPUT, b"\x1b[?62;4c").unwrap();
    drop(w);

    let out = Command::new(BIN).arg("scan").arg(&path).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines[0],
        r#"{"app":"demo","cols":80,"env":{"TERM":"xterm-256color"},"platform":"macos","rows":24,"v":1,"version":"1.0"}"#
    );
    // 每条发现：t_ms<TAB>kind<TAB>payload（t_ms 随运行变化，这里去掉）。
    let findings: Vec<&str> = lines[1..4]
        .iter()
        .map(|l| l.split_once('\t').expect("t_ms column").1)
        .collect();
    assert_eq!(
        findings,
        [
            "osc-7501\tstate=working",
            "query-da1\tc",
            "reply-da1\t?62;4c"
        ]
    );
    assert_eq!(
        lines[4..],
        [
            "summary\tosc-7501\tqueries=0\treplies=0",
            "summary\tda1\tqueries=1\treplies=1",
            "summary\tda2\tqueries=0\treplies=0",
            "summary\txtversion\tqueries=0\treplies=0",
            "summary\tdecrqm\tqueries=0\treplies=0",
            "summary\tkitty-keyboard\tqueries=0\treplies=0",
            "summary\tosc-color\tqueries=0\treplies=0",
            "summary\tdsr\tqueries=0\treplies=0",
        ]
    );
}

#[test]
fn scan_fails_on_malformed_files() {
    let truncated = tmp("scan-truncated.berthrec.local");
    std::fs::write(
        &truncated,
        b"{\"v\":1}\n\x00\x00\x00\x00\x00\x05\x00\x00\x00he",
    )
    .unwrap();
    let future = tmp("scan-v2.berthrec.local");
    std::fs::write(&future, b"{\"v\":2}\n").unwrap();
    let missing = tmp("scan-missing.berthrec.local");
    for path in [truncated, future, missing] {
        let out = Command::new(BIN).arg("scan").arg(&path).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{path:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{path:?}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).starts_with("berth-rec: "),
            "{out:?}"
        );
    }
}

#[cfg(unix)]
mod record {
    use super::{BIN, tmp};
    use berth_pty::pty::Pty;
    use berth_pty::spawn::SpawnSpec;
    use berth_rec::{Finding, Kind, read_all, scan};
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::{BufReader, Read};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    /// 外层脚本：记下终端设置，运行 berth-rec，再比较终端设置并报告退出码。
    /// macOS 从 raw 切回规范模式时内核会置 PENDIN，到下一次读才清除，比较时去掉。
    const OUTER: &str = r#"state() { stty -a | sed 's/-\{0,1\}pendin//'; }
before=$(state)
"$BIN" record --app cli-test --out "$OUT" -- /bin/sh -c "$INNER"
rc=$?
if [ "$(state)" = "$before" ]; then echo "tty=restored rc=$rc"; else echo "tty=CHANGED rc=$rc"; fi"#;

    /// 在一个新的 PTY 里录制 `/bin/sh -c INNER`，返回外层脚本的全部输出。
    fn record_in_pty(out: &Path, inner: &str) -> String {
        // SpawnSpec.env 是完整环境：当前环境加上脚本用到的三个变量。
        let env = std::env::vars_os()
            .chain([
                (OsString::from("BIN"), OsString::from(BIN)),
                (OsString::from("OUT"), out.as_os_str().to_os_string()),
                (OsString::from("INNER"), OsString::from(inner)),
            ])
            .collect();
        let pty = Pty::spawn(&SpawnSpec {
            argv: vec!["/bin/sh".into(), "-c".into(), OUTER.into()],
            cwd: std::env::temp_dir(),
            env,
            cols: 80,
            rows: 24,
        })
        .unwrap();
        let mut reader = pty.reader().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut all = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                all.extend_from_slice(&buf[..n]);
            }
            let _ = tx.send(all);
        });
        let all = rx.recv_timeout(Duration::from_secs(30));
        // 正常结束时进程组已空；超时则在这里清理。
        let _ = pty.kill_tree(Duration::ZERO);
        let _ = pty.wait();
        String::from_utf8_lossy(&all.expect("berth-rec did not finish in time")).into_owned()
    }

    fn findings(path: &Path) -> Vec<Finding> {
        let (_, records) = read_all(BufReader::new(File::open(path).unwrap())).unwrap();
        scan(&records)
    }

    fn signal_case(name: &str, signal: &str, expected_rc: i32) {
        let out = tmp(&format!("{name}.berthrec.local"));
        // 子进程的父进程就是 berth-rec：发完标记后给它发信号。
        let inner = format!(
            r#"printf "\033]9;before-signal\007"; kill -{signal} $PPID; sleep 30; printf "\033]9;too-late\007""#
        );
        let screen = record_in_pty(&out, &inner);
        assert!(
            screen.contains(&format!("tty=restored rc={expected_rc}")),
            "{screen:?}"
        );
        assert!(screen.contains("berth-rec: saved "), "{screen:?}");
        let found = findings(&out);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (found[0].kind, found[0].payload.as_str()),
            (Kind::Osc("9"), "before-signal")
        );
    }

    #[test]
    fn sigint_restores_tty_and_keeps_the_recording() {
        signal_case("sigint", "INT", 130);
    }

    #[test]
    fn sigterm_restores_tty_and_keeps_the_recording() {
        signal_case("sigterm", "TERM", 143);
    }

    #[test]
    fn sighup_restores_tty_and_keeps_the_recording() {
        signal_case("sighup", "HUP", 129);
    }

    #[test]
    fn child_exit_code_is_propagated() {
        let out = tmp("exit-code.berthrec.local");
        let screen = record_in_pty(&out, r#"printf "\033]2;title\007"; exit 3"#);
        assert!(screen.contains("tty=restored rc=3"), "{screen:?}");
        let found = findings(&out);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (found[0].kind, found[0].payload.as_str()),
            (Kind::Osc("2"), "title")
        );
    }

    #[test]
    fn refuses_to_start_without_a_terminal_on_stdin() {
        let out = tmp("no-tty.berthrec.local");
        let marker = tmp("no-tty.marker");
        let result = Command::new(BIN)
            .args(["record", "--app", "cli-test", "--out"])
            .arg(&out)
            .args(["--", "/bin/sh", "-c", "echo spawned > \"$MARKER\""])
            .env("MARKER", &marker)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("not a terminal"),
            "{result:?}"
        );
        assert!(!out.exists(), "recording must not be created");
        assert!(!marker.exists(), "command must not be spawned");
    }

    #[test]
    fn usage_errors_exit_with_2() {
        let result = Command::new(BIN)
            .args(["record", "--", "true"])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("missing --app"),
            "{result:?}"
        );
    }
}
