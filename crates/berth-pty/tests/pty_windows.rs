#![cfg(windows)]

use berth_pty::pty::{ConptySource, Pty, conpty_source};
use berth_pty::spawn::SpawnSpec;
use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

type Env = Vec<(OsString, OsString)>;

/// 测试进程自己的环境，当作根进程的完整环境传下去（应用也是这样用 `SpawnSpec.env` 的）。
fn inherited_env() -> Env {
    std::env::vars_os().collect()
}

fn system_root() -> OsString {
    std::env::var_os("SystemRoot").expect("SystemRoot is not set")
}

fn system32() -> PathBuf {
    PathBuf::from(system_root()).join("System32")
}

fn spec(argv: &[&str], env: Env) -> SpawnSpec {
    SpawnSpec {
        argv: argv.iter().map(OsString::from).collect(),
        cwd: std::env::temp_dir(),
        env,
        cols: 80,
        rows: 24,
    }
}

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

#[test]
fn uses_bundled_conpty_when_configured() {
    let source = conpty_source().unwrap();
    // BERTH_CONPTY_DIR 只在 debug 构建里生效；`cargo test` 默认就是 debug。
    if cfg!(debug_assertions) && std::env::var_os("BERTH_CONPTY_DIR").is_some() {
        assert!(matches!(source, ConptySource::Bundled(_)), "{source:?}");
    }
}

// 下面用 `^` 把要找的字符串在命令行里拆开：cmd.exe 输出时会去掉 `^`，
// 所以只有命令真的执行了，输出里才会出现完整的字符串（窗口标题里的命令行不会误中）。

#[test]
fn runs_command_and_reports_exit_code() {
    let argv = ["cmd.exe", "/c", "echo be^rth-ok& exit 3"];
    let pty = Pty::spawn(&spec(&argv, inherited_env())).unwrap();
    let out = read_until(pty.reader().unwrap(), "berth-ok", Duration::from_secs(20));
    assert!(out.contains("berth-ok"), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 3);
}

#[test]
fn child_environment_is_exactly_spec_env() {
    // cargo 运行测试时会给测试进程设 CARGO_PKG_NAME；它不在 spec.env 里，子进程不应该看到。
    assert!(std::env::var_os("CARGO_PKG_NAME").is_some());
    let env: Env = vec![
        (OsString::from("SystemRoot"), system_root()),
        (OsString::from("BERTH_PTY_T1"), OsString::from("alpha-7391")),
    ];
    let cmd = system32().join("cmd.exe");
    let argv = [
        cmd.to_str().expect("non-UTF-8 SystemRoot"),
        "/c",
        "echo [%BERTH_PTY_T1%][%CARGO_PKG_NAME%]",
    ];
    let pty = Pty::spawn(&spec(&argv, env)).unwrap();
    // cmd.exe 在命令行模式下对未定义的变量原样保留 %NAME%。
    let needle = "[alpha-7391][%CARGO_PKG_NAME%]";
    let out = read_until(pty.reader().unwrap(), needle, Duration::from_secs(20));
    assert!(out.contains(needle), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 0);
}

#[test]
fn bare_program_name_resolves_via_spec_path() {
    let env: Env = vec![
        (OsString::from("SystemRoot"), system_root()),
        (OsString::from("PATH"), system32().into_os_string()),
    ];
    let argv = ["cmd.exe", "/c", "echo pa^th-ok"];
    let pty = Pty::spawn(&spec(&argv, env)).unwrap();
    let out = read_until(pty.reader().unwrap(), "path-ok", Duration::from_secs(20));
    assert!(out.contains("path-ok"), "{out:?}");
    assert_eq!(pty.wait().unwrap(), 0);
}

#[test]
fn bare_program_name_is_not_found_without_path() {
    // spec.env 里没有 PATH：即使 cmd.exe 在系统目录里，也不能被找到。
    let env: Env = vec![(OsString::from("SystemRoot"), system_root())];
    let err = Pty::spawn(&spec(&["cmd.exe"], env))
        .err()
        .expect("spawn must fail without PATH");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "{err}");
}

// 以下三个测试故意不读输出：关闭伪控制台时由 Pty 自己把输出读走，不能卡住。

#[test]
fn resize_succeeds() {
    let argv = ["cmd.exe", "/c", "ping -n 3 127.0.0.1 >NUL"];
    let pty = Pty::spawn(&spec(&argv, inherited_env())).unwrap();
    pty.resize(120, 40).unwrap();
    assert!(pty.resize(0, 40).is_err());
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    // 伪控制台关闭后 resize 是空操作。
    pty.resize(100, 30).unwrap();
}

#[test]
fn kill_tree_terminates_process_tree() {
    let argv = ["cmd.exe", "/c", "ping -n 60 127.0.0.1 >NUL"];
    let pty = Pty::spawn(&spec(&argv, inherited_env())).unwrap();
    let start = Instant::now();
    pty.kill_tree(Duration::from_millis(100)).unwrap();
    pty.wait().unwrap();
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn kill_tree_returns_early_once_tree_is_gone() {
    let argv = ["cmd.exe", "/c", "ping -n 60 127.0.0.1 >NUL"];
    let pty = Pty::spawn(&spec(&argv, inherited_env())).unwrap();
    let start = Instant::now();
    // 宽限期 30 秒：关闭伪控制台后进程收到 CTRL_CLOSE_EVENT 自己退出，kill_tree 应提前返回。
    pty.kill_tree(Duration::from_secs(30)).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "{:?}",
        start.elapsed()
    );
    pty.wait().unwrap();
}
