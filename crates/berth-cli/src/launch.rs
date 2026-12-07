//! 拉起 berthd 并让它与调用方完全脱离（S1 规格 5.2）。

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use berthd::client::Client;
use berthd::paths::Paths;
use term_proto::msg::ClientKind;

/// 拉起前日志超过这个大小就改名为 `.1`（只留一份旧日志）。
const LOG_ROTATE_BYTES: u64 = 10 * 1024 * 1024;
const READY_TIMEOUT: Duration = Duration::from_secs(5);

/// 每个平台只构造其中一部分变体。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    Systemd,
    Setsid,
    Windows,
}

impl LaunchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            LaunchMode::Systemd => "systemd",
            LaunchMode::Setsid => "setsid",
            LaunchMode::Windows => "windows",
        }
    }
}

pub fn launch_file(paths: &Paths) -> PathBuf {
    paths.run_dir.join("berthd.launch")
}

pub fn log_file(paths: &Paths) -> PathBuf {
    paths.data_dir.join("logs").join("berthd.log")
}

/// `BERTHD_EXE` 优先，否则与 `berth` 同目录。
fn berthd_exe() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("BERTHD_EXE").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let name = if cfg!(windows) {
        "berthd.exe"
    } else {
        "berthd"
    };
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let path = exe.with_file_name(name);
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!(
            "找不到 {}（应与 berth 在同一目录，或设 BERTHD_EXE）",
            path.display()
        ))
    }
}

fn open_log(paths: &Paths) -> Result<File, String> {
    let log = log_file(paths);
    let dir = log.parent().expect("logs dir");
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > LOG_ROTATE_BYTES) {
        let _ = std::fs::rename(&log, log.with_extension("log.1"));
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|e| format!("{}: {e}", log.display()))
}

/// 要传给 daemon 的环境变量（systemd 的瞬态服务不继承调用方的环境）。
#[cfg(target_os = "linux")]
fn berth_env() -> Vec<(String, String)> {
    [
        "BERTH_RUN_DIR",
        "BERTH_DATA_DIR",
        "BERTH_PTY_EXE",
        "RUST_LOG",
    ]
    .iter()
    .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
    .collect()
}

#[cfg(target_os = "linux")]
fn try_systemd(paths: &Paths, exe: &std::path::Path) -> bool {
    // 用户实例可用：is-system-running 的退出码 0（running）或 1（degraded 等）都算可用；
    // 命令不存在或连不上用户实例算不可用。
    let usable = Command::new("systemctl")
        .args(["--user", "is-system-running", "--quiet"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| matches!(s.code(), Some(0 | 1)));
    if !usable {
        return false;
    }
    let log = log_file(paths);
    let mut cmd = Command::new("systemd-run");
    cmd.args(["--user", "--collect", "--quiet", "--unit"])
        .arg(format!("berthd-{}", paths.tag()));
    for (k, v) in berth_env() {
        cmd.arg(format!("--setenv={k}={v}"));
    }
    cmd.arg(format!(
        "--property=StandardOutput=append:{}",
        log.display()
    ))
    .arg(format!("--property=StandardError=append:{}", log.display()))
    .arg("--")
    .arg(exe)
    .arg("--foreground")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    cmd.status().is_ok_and(|s| s.success())
}

#[cfg(unix)]
fn spawn_setsid(exe: &std::path::Path, log: File) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg("--foreground")
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err);
    // SAFETY: fork 之后只调用 async-signal-safe 的 setsid。
    unsafe {
        cmd.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }
    // 不等它：本进程退出后由 init 收养。
    cmd.spawn().map(drop).map_err(|e| e.to_string())
}

#[cfg(windows)]
fn spawn_windows(exe: &std::path::Path, log: File) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
    };
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg("--foreground")
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err)
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
    match cmd.spawn() {
        Ok(_) => Ok(()),
        // ERROR_ACCESS_DENIED：调用方所在的作业对象不允许脱离（规格 5.2：不降级）。
        Err(e) if e.raw_os_error() == Some(5) => Err(
            "当前终端的作业对象不允许子进程脱离（常见于 Windows Terminal / VS Code 的某些配置）；\
             daemon 会随终端关闭而结束，已放弃启动"
                .into(),
        ),
        Err(e) => Err(e.to_string()),
    }
}

/// 拉起 daemon（不等它就绪），记下拉起方式。
pub fn spawn_detached(paths: &Paths) -> Result<LaunchMode, String> {
    paths.ensure().map_err(|e| e.to_string())?;
    let exe = berthd_exe()?;
    let log = open_log(paths)?;
    #[cfg(target_os = "linux")]
    let mode = if try_systemd(paths, &exe) {
        drop(log);
        LaunchMode::Systemd
    } else {
        spawn_setsid(&exe, log)?;
        LaunchMode::Setsid
    };
    #[cfg(all(unix, not(target_os = "linux")))]
    let mode = {
        spawn_setsid(&exe, log)?;
        LaunchMode::Setsid
    };
    #[cfg(windows)]
    let mode = {
        spawn_windows(&exe, log)?;
        LaunchMode::Windows
    };
    let _ = std::fs::write(launch_file(paths), mode.as_str());
    Ok(mode)
}

/// 连上 daemon；不在时拉起它（除非设了 `BERTH_NO_AUTOSTART`），最多等 5 秒。
pub fn ensure_daemon(paths: &Paths) -> Result<Client, String> {
    match Client::connect(paths, ClientKind::Cli) {
        Ok(c) => return Ok(c),
        Err(e) if std::env::var_os("BERTH_NO_AUTOSTART").is_some() => {
            return Err(format!("连不上 berthd（{e}）"));
        }
        Err(_) => {}
    }
    spawn_detached(paths)?;
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        match Client::connect(paths, ClientKind::Cli) {
            Ok(c) => return Ok(c),
            Err(e) if Instant::now() >= deadline => {
                return Err(format!(
                    "berthd 没有在 {} 秒内就绪（{e}）；日志：{}",
                    READY_TIMEOUT.as_secs(),
                    log_file(paths).display()
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}
