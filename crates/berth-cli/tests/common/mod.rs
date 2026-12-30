//! 测试共用：临时路径、berthd 进程、运行 berth。
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Child, Command, Output};
use std::time::{Duration, Instant};

use berthd::client::Client;
use berthd::paths::Paths;
use term_proto::msg::command_envelope::Command as Cmd;
use term_proto::msg::{ClientKind, ClosePane, StopDaemon};

pub fn paths(name: &str) -> Paths {
    berth_git::testdirs::sweep_old();
    // 短路径：macOS 的 Unix socket 路径上限 104 字节。
    let base = std::env::temp_dir().join(format!("bc{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    Paths {
        run_dir: base.join("r"),
        data_dir: base.join("d"),
    }
}

pub fn holder_exe() -> PathBuf {
    berth_session::locate::holder_exe().expect("run `cargo build -p berth-pty -p berthd` first")
}

pub fn berthd_exe() -> PathBuf {
    let name = if cfg!(windows) {
        "berthd.exe"
    } else {
        "berthd"
    };
    holder_exe().with_file_name(name)
}

pub fn envs(p: &Paths) -> Vec<(&'static str, std::ffi::OsString)> {
    vec![
        ("BERTH_RUN_DIR", p.run_dir.clone().into()),
        ("BERTH_DATA_DIR", p.data_dir.clone().into()),
        // 不读开发者自己的配置。
        ("BERTH_CONFIG", p.data_dir.join("config.toml").into()),
        ("BERTH_PTY_EXE", holder_exe().into()),
        ("BERTHD_EXE", berthd_exe().into()),
        // CI 的 Windows 运行机不允许脱离作业对象：测试允许留在作业里启动。
        ("BERTH_ALLOW_NO_BREAKAWAY", "1".into()),
        // 测试里的命令行没有控制终端：放开「没有终端不许批准 / 回答 Feed」（测这条限制的用 `berth_strict`）。
        ("BERTH_APPROVE_WITHOUT_TTY", "1".into()),
    ]
}

/// 同 `berth`，但不放开「没有终端不许批准」（自动拉起的 daemon 也没有这个开关）。
#[allow(dead_code)]
pub fn berth_strict(p: &Paths, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(args)
        .envs(envs(p))
        .env_remove("BERTH_APPROVE_WITHOUT_TTY")
        .output()
        .unwrap()
}

pub fn berth(p: &Paths, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(args)
        .envs(envs(p))
        .output()
        .unwrap()
}

pub fn berth_no_autostart(p: &Paths, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(args)
        .envs(envs(p))
        .env("BERTH_NO_AUTOSTART", "1")
        .output()
        .unwrap()
}

pub fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn ok(o: Output) -> String {
    assert!(
        o.status.success(),
        "berth failed ({:?}):\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stderr)
    );
    stdout(&o)
}

pub fn sh(script: &str) -> Vec<String> {
    if cfg!(windows) {
        vec!["cmd.exe".into(), "/c".into(), script.into()]
    } else {
        vec!["/bin/sh".into(), "-c".into(), script.into()]
    }
}

pub fn sleep_cmd(secs: u32) -> String {
    if cfg!(windows) {
        format!("ping -n {} 127.0.0.1 >nul", secs + 1)
    } else {
        format!("sleep {secs}")
    }
}

/// 起一个前台 berthd，丢弃时关掉所有 pane 并停掉它。
pub struct Daemon {
    pub paths: Paths,
    child: Option<Child>,
}

pub fn start_daemon(name: &str) -> Daemon {
    start_daemon_with(name, &[])
}

/// 带额外环境变量启动 daemon（测试用的调节项，如 `BERTH_FEED_TIMEOUT_MS`）。
pub fn start_daemon_with(name: &str, extra: &[(&str, &str)]) -> Daemon {
    start_at(paths(name), extra)
}

/// 在给定的目录起 daemon（先在里面放好配置之类的文件）。
#[allow(dead_code)]
pub fn start_daemon_at(p: Paths, extra: &[(&str, &str)]) -> Daemon {
    start_at(p, extra)
}

/// 用原来的目录再起一个 daemon（不清数据：测重启）。
#[allow(dead_code)]
pub fn restart_daemon(p: &Paths) -> Daemon {
    start_at(p.clone(), &[])
}

fn start_at(p: Paths, extra: &[(&str, &str)]) -> Daemon {
    let child = Command::new(berthd_exe())
        .arg("--foreground")
        .envs(envs(&p))
        .envs(extra.iter().copied())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(&p, ClientKind::Cli).is_err() {
        assert!(Instant::now() < deadline, "berthd did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    Daemon {
        paths: p,
        child: Some(child),
    }
}

/// 不管是谁拉起的 daemon，关掉所有 pane 并停掉它。
pub fn shutdown(p: &Paths) {
    let Ok(mut c) = Client::connect(p, ClientKind::Cli) else {
        return;
    };
    let ids: Vec<String> = c.snapshot().panes.iter().map(|x| x.id.clone()).collect();
    for id in ids {
        let _ = c.command(Cmd::ClosePane(ClosePane {
            undo: false,
            pane: id,
            grace_ms: 500,
        }));
    }
    let _ = c.wait(Duration::from_secs(10), |s| s.panes.is_empty());
    let _ = c.command(Cmd::StopDaemon(StopDaemon {}));
}

impl Daemon {
    /// 强制结束 daemon（Unix SIGKILL / Windows TerminateProcess），模拟崩溃。
    pub fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Daemon {
    /// 已经用 `berth daemon stop` 停了：等它退出，丢开时不再去关 pane。
    #[allow(dead_code)]
    pub fn forget(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.wait();
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        shutdown(&self.paths);
        if let Some(mut c) = self.child.take() {
            let _ = c.wait();
        }
    }
}
