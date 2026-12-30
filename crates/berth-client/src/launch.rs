//! 拉起 berthd 并让它与调用方完全脱离（S1 规格 5.2）。

use berth_i18n::tr;
use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::client::Client;
use crate::paths::Paths;
use term_proto::msg::ClientKind;

/// 拉起前日志超过这个大小就改名为 `.1`（只留一份旧日志）。
const LOG_ROTATE_BYTES: u64 = 10 * 1024 * 1024;
const READY_TIMEOUT: Duration = Duration::from_secs(5);

/// 外层 pane 的标签（`berth_pty::pty::TAG_VAR`）：在某个 pane 里拉起的 daemon 不能带着它，
/// 否则关闭那个 pane 时 daemon 会被当成它的后代一起结束。
const PANE_TAG_VAR: &str = "BERTH_HOLDER";
/// `berth_pty::pty::DETACHED_VAR`：标明 daemon 是 berth 拉起的，Linux 上被某个 pane 的持有进程
/// 收养时不随那个 pane 结束。
const DETACHED_VAR: &str = "BERTH_DETACHED";

/// 每个平台只构造其中一部分变体。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    Systemd,
    Setsid,
    Windows,
    /// 作业对象不允许脱离、调用方显式允许（`BERTH_ALLOW_NO_BREAKAWAY`）时：daemon 留在作业里，
    /// 随终端关闭而结束。
    WindowsInJob,
}

impl LaunchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            LaunchMode::Systemd => "systemd",
            LaunchMode::Setsid => "setsid",
            LaunchMode::Windows => "windows",
            LaunchMode::WindowsInJob => "windows-job",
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
    // 解开符号链接：README 让用户把 app 里的 berth 链到 ~/.local/bin，berthd 在链接指向的目录里。
    let exe = std::env::current_exe()
        .and_then(|e| e.canonicalize())
        .map_err(|e| format!("current_exe: {e}"))?;
    let path = exe.with_file_name(name);
    if path.is_file() {
        Ok(path)
    } else {
        Err(tr!(
            "找不到 {path}（应与 berth 在同一目录，或设 BERTHD_EXE）",
            path = path.display()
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
        "BERTH_CONFIG",
        "BERTH_IMAGE_FILES",
        "XDG_CONFIG_HOME",
        "RUST_LOG",
    ]
    .iter()
    .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
    .collect()
}

/// systemd 用户实例可用时，经 `systemd-run --user --scope` 拉起：daemon 与它拉起的持有进程
/// 进入一个新的 scope，离开调用方终端标签页所在的 cgroup（关标签页不再连带结束它们）。
/// 用 scope 而不是服务：服务的主进程退出时 systemd 会结束整个 cgroup，也就是所有 shell；
/// scope 只在里面的进程全部退出后才结束（规格 5.2）。scope 里的命令在前台运行，所以仍按
/// setsid 的方式拉起 `systemd-run` 本身。
#[cfg(target_os = "linux")]
fn systemd_usable() -> bool {
    // is-system-running 的退出码 0（running）或 1（degraded 等）都算可用；
    // 命令不存在或连不上用户实例算不可用。
    Command::new("systemctl")
        .args(["--user", "is-system-running", "--quiet"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| matches!(s.code(), Some(0 | 1)))
}

#[cfg(unix)]
fn spawn_setsid(mut cmd: Command, log: File) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    cmd.env_remove(PANE_TAG_VAR)
        .env(DETACHED_VAR, "1")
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
fn spawn_windows(exe: &std::path::Path, log: File) -> Result<LaunchMode, String> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
    };
    // CreateProcess 以 bInheritHandles = TRUE 启动：先让本进程的标准句柄不可继承，否则 daemon
    // 会继承调用方的输出管道，`$(berth …)` 之类读到 EOF 前会一直等。
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: 标准句柄；只清除继承标志。
        unsafe {
            let h = GetStdHandle(which);
            if !h.is_null() {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
    let command = |flags: u32| -> Result<Command, String> {
        let out = log.try_clone().map_err(|e| e.to_string())?;
        let err = log.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(exe);
        cmd.env_remove(PANE_TAG_VAR)
            .env(DETACHED_VAR, "1")
            .arg("--foreground")
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .creation_flags(flags);
        Ok(cmd)
    };
    let detached = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    match command(detached | CREATE_BREAKAWAY_FROM_JOB)?.spawn() {
        Ok(_) => Ok(LaunchMode::Windows),
        // ERROR_ACCESS_DENIED：调用方所在的作业对象不允许脱离。规格 5.2：默认不降级；
        // 调用方显式允许时（CI、明知后果的用户）留在作业里启动。
        Err(e)
            if e.raw_os_error() == Some(5)
                && std::env::var_os("BERTH_ALLOW_NO_BREAKAWAY").is_some() =>
        {
            command(detached)?
                .spawn()
                .map(|_| LaunchMode::WindowsInJob)
                .map_err(|e| e.to_string())
        }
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
    #[cfg(unix)]
    let mut direct = Command::new(&exe);
    #[cfg(unix)]
    direct.arg("--foreground");
    #[cfg(target_os = "linux")]
    let mode = if systemd_usable() {
        let mut cmd = Command::new("systemd-run");
        cmd.args(["--user", "--scope", "--collect", "--quiet"]);
        for (k, v) in berth_env() {
            cmd.arg(format!("--setenv={k}={v}"));
        }
        cmd.arg("--").arg(&exe).arg("--foreground");
        spawn_setsid(cmd, log)?;
        LaunchMode::Systemd
    } else {
        spawn_setsid(direct, log)?;
        LaunchMode::Setsid
    };
    #[cfg(all(unix, not(target_os = "linux")))]
    let mode = {
        spawn_setsid(direct, log)?;
        LaunchMode::Setsid
    };
    #[cfg(windows)]
    let mode = match spawn_windows(&exe, log) {
        Ok(mode) => mode,
        Err(e) => {
            // 规格 5.2：记下原因，`berth daemon status` 给出说明。
            let _ = std::fs::write(launch_file(paths), format!("failed: {e}"));
            return Err(e);
        }
    };
    let _ = std::fs::write(launch_file(paths), mode.as_str());
    Ok(mode)
}

/// 连上 daemon；不在时拉起它（除非设了 `BERTH_NO_AUTOSTART`），最多等 5 秒。
pub fn ensure_daemon(paths: &Paths) -> Result<Client, String> {
    match Client::connect(paths, ClientKind::Cli) {
        // 升级之后旧 daemon 还在跑：换成新的（pane 里的进程挂在持有进程下、画面有检查点，不受影响）。
        Ok(c)
            if daemon_outdated(c.daemon_version(), env!("CARGO_PKG_VERSION"))
                && std::env::var_os("BERTH_NO_AUTOSTART").is_none() =>
        {
            log::info!(
                "berthd {} is older than {}; restarting it",
                c.daemon_version(),
                env!("CARGO_PKG_VERSION")
            );
            // 没在 5 秒内停下：接着用它（总比命令失败好），下次再换。
            if let Err(e) = stop_daemon(paths, c) {
                log::warn!("{e}");
                return Client::connect(paths, ClientKind::Cli).map_err(|e| e.to_string());
            }
        }
        Ok(c) => return Ok(c),
        Err(e) if std::env::var_os("BERTH_NO_AUTOSTART").is_some() => {
            return Err(tr!("连不上 berthd（{e}）", e = e));
        }
        Err(_) => {}
    }
    spawn_detached(paths)?;
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        match Client::connect(paths, ClientKind::Cli) {
            Ok(c) => return Ok(c),
            // 放 socket 的目录不安全（别人也能访问、不是自己的、是链接）：说清楚怎么修，别只给一大段英文。
            Err(e) if e.to_string().contains("refusing to use socket directory") => {
                return Err(tr!(
                    "放 Berth 连接文件的目录 {dir} 别人也能访问（或者不属于你），为了安全 Berth 不用它。在终端里运行 chmod 700 {dir}，或者删掉这个目录让 Berth 重建",
                    dir = paths.run_dir.display()
                ));
            }
            Err(e) if Instant::now() >= deadline => {
                return Err(tr!(
                    "berthd 没有在 {as_secs} 秒内就绪（{e}）；日志：{v}",
                    as_secs = READY_TIMEOUT.as_secs(),
                    e = e,
                    v = log_file(paths).display()
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// `daemon` 版本比 `ours` 旧（按 主.次.补丁 比较；读不懂的不算旧）。
fn daemon_outdated(daemon: &str, ours: &str) -> bool {
    let parse = |v: &str| -> Option<Vec<u64>> {
        let core = v.split(['-', '+']).next()?;
        let parts: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
        parts.filter(|p| p.len() == 3)
    };
    matches!((parse(daemon), parse(ours)), (Some(d), Some(o)) if d < o)
}

/// 让正在跑的 daemon 停下，等它真的退出（实例锁放开），最多 5 秒。
fn stop_daemon(paths: &Paths, mut c: Client) -> Result<(), String> {
    use term_proto::msg::command_envelope::Command;
    c.command(Command::StopDaemon(term_proto::msg::StopDaemon {}))
        .map_err(|e| e.to_string())?;
    drop(c);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !lock_free(paths) {
        if Instant::now() >= deadline {
            return Err(tr!("berthd 没有在 5 秒内退出").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// 实例锁没人拿着（daemon 已经退出）。
pub fn lock_free(paths: &Paths) -> bool {
    let Ok(f) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(paths.lock_file())
    else {
        return true;
    };
    f.try_lock().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 正在跑的 daemon 比这个程序旧（升级之后）：要换掉；一样新、更新的、读不懂的都不动。
    #[test]
    fn outdated_daemon_is_detected() {
        assert!(daemon_outdated("0.3.1", "0.4.0"));
        assert!(daemon_outdated("0.4.0", "0.4.1"));
        assert!(daemon_outdated("0.9.0", "0.10.0"));
        assert!(!daemon_outdated("0.4.0", "0.4.0"));
        assert!(!daemon_outdated("0.5.0", "0.4.0"));
        assert!(!daemon_outdated("", "0.4.0"));
        assert!(!daemon_outdated("dev", "0.4.0"));
    }
}
