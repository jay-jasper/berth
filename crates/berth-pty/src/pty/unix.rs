//! Unix PTY：posix_openpt + 子进程 setsid / TIOCSCTTY；按会话回收进程树。
//!
//! 根进程是新会话的首进程。交互式 shell 开作业控制后，每个作业各有自己的进程组，但都还在这个
//! 会话里，所以 `kill_tree` 按会话 id 找进程，而不是只给根进程的进程组发信号。自己调用 setsid()
//! 另立会话的进程找不到——留到 S1（cgroup / 环境变量标签，docs/03 第 5 节）。

use crate::spawn::SpawnSpec;
use crate::sys;
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, WaitIdStatus, getpgid, kill_process, kill_process_group,
    waitid,
};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// `kill_tree` 在宽限期内查看进程是否都已退出的间隔。
const KILL_POLL: Duration = Duration::from_millis(20);

pub struct Pty {
    master: OwnedFd,
    pid: Pid,
    /// 根进程的退出码。取退出码时不回收根进程（WNOWAIT）：僵尸状态的根进程一直占着它的 pid，
    /// 而这个 pid 就是会话 id，所以 `kill_tree` 不会把信号发给复用了这个号码的无关进程。
    /// `Pty` 被丢弃时才回收。
    exit: OnceLock<i32>,
}

fn set_winsize(fd: &OwnedFd, cols: u16, rows: u16) -> io::Result<()> {
    tcsetwinsize(
        fd,
        Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )?;
    Ok(())
}

/// 打开 PTY 主端。macOS 上多个线程或进程同时打开 /dev/ptmx 时，posix_openpt 偶尔会失败
/// （实测 144000 次并发打开里 99 次，errno 为 -6），紧接着重试都能成功，所以这里重试几次。
fn open_master() -> io::Result<OwnedFd> {
    let mut attempts_left = 4;
    loop {
        match openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY) {
            Ok(master) => return Ok(master),
            Err(_) if attempts_left > 0 => attempts_left -= 1,
            Err(e) => return Err(e.into()),
        }
    }
}

fn exit_code(status: &WaitIdStatus) -> i32 {
    status
        .exit_status()
        .unwrap_or_else(|| 128 + status.terminating_signal().unwrap_or(0))
}

impl Pty {
    pub fn spawn(spec: &SpawnSpec) -> io::Result<Pty> {
        let (prog, args) = spec
            .argv
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty argv"))?;
        let master = open_master()?;
        rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let name = ptsname(&master, Vec::new())?;
        let slave = rustix::fs::open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        set_winsize(&master, spec.cols, spec.rows)?;

        let mut cmd = Command::new(prog);
        cmd.args(args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env.iter().map(|(k, v)| (k, v)));
        if !spec.env.iter().any(|(k, _)| k == OsStr::new("TERM")) {
            cmd.env("TERM", "xterm-256color");
        }
        cmd.stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        let inherited = sys::inherited_fds();
        // SAFETY: 闭包在 fork 之后运行，只调用 async-signal-safe 的系统调用，不分配内存
        //（`inherited` 在 fork 之前就已收集好）。std 在调用闭包前已把 stdio dup2 到从设备。
        unsafe {
            cmd.pre_exec(move || {
                sys::reset_signals_in_child();
                sys::mark_cloexec_in_child(&inherited);
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        Ok(Pty {
            master,
            pid: Pid::from_child(&child),
            exit: OnceLock::new(),
        })
    }

    pub fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(File::from(self.master.try_clone()?)))
    }

    pub fn writer(&self) -> io::Result<Box<dyn Write + Send>> {
        Ok(Box::new(File::from(self.master.try_clone()?)))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        set_winsize(&self.master, cols, rows)
    }

    pub fn root_pid(&self) -> u32 {
        self.pid.as_raw_nonzero().get() as u32
    }

    /// 阻塞到根进程退出，返回退出码（被信号杀死时为 128 + 信号号）。可以重复调用，也可以从多个线程调用。
    pub fn wait(&self) -> io::Result<i32> {
        loop {
            if let Some(code) = self.exit.get() {
                return Ok(*code);
            }
            match waitid(
                WaitId::Pid(self.pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
            ) {
                Ok(Some(status)) => return Ok(*self.exit.get_or_init(|| exit_code(&status))),
                Ok(None) | Err(Errno::INTR) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// 根进程是否已经退出（不阻塞）。
    fn root_exited(&self) -> bool {
        if self.exit.get().is_some() {
            return true;
        }
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        match waitid(WaitId::Pid(self.pid), options) {
            Ok(Some(status)) => {
                self.exit.get_or_init(|| exit_code(&status));
                true
            }
            _ => false,
        }
    }

    /// 根进程所在会话里还活着的进程：`(pid, 进程组 id)`。已退出、等待回收的进程不算。
    fn session_members(&self) -> io::Result<Vec<(Pid, Pid)>> {
        let root_exited = self.root_exited();
        let mut members = Vec::new();
        for pid in all_pids()? {
            if root_exited && pid == self.pid {
                continue;
            }
            if session_of(pid) != Some(self.pid) || is_zombie(pid) {
                continue;
            }
            if let Ok(pgid) = getpgid(Some(pid)) {
                members.push((pid, pgid));
            }
        }
        Ok(members)
    }

    /// 结束根进程所在会话里的所有进程：先给每个进程组发 SIGHUP（外加 SIGCONT，唤醒被暂停的作业），
    /// 进程都退出后立即返回；宽限期过后还活着的一律 SIGKILL。只给扫描到的进程和进程组发信号。
    pub fn kill_tree(&self, grace: Duration) -> io::Result<()> {
        let deadline = Instant::now() + grace;
        let mut hung_up: HashSet<Pid> = HashSet::new();
        loop {
            let members = self.session_members()?;
            if members.is_empty() {
                return Ok(());
            }
            let groups: HashSet<Pid> = members.iter().map(|(_, pgid)| *pgid).collect();
            if Instant::now() >= deadline {
                for pgid in groups {
                    let _ = kill_process_group(pgid, Signal::KILL);
                }
                for (pid, _) in members {
                    let _ = kill_process(pid, Signal::KILL);
                }
                return Ok(());
            }
            for pgid in groups {
                if hung_up.insert(pgid) {
                    let _ = kill_process_group(pgid, Signal::HUP);
                    let _ = kill_process_group(pgid, Signal::CONT);
                }
            }
            std::thread::sleep(KILL_POLL.min(deadline.saturating_duration_since(Instant::now())));
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        // 根进程已退出就回收它；还在运行则不动它（是否结束进程由调用方用 kill_tree 决定）。
        let _ = waitid(
            WaitId::Pid(self.pid),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG,
        );
    }
}

/// 系统里所有进程的 pid。
fn all_pids() -> io::Result<Vec<Pid>> {
    #[cfg(target_os = "macos")]
    {
        libproc_pids()
    }
    #[cfg(not(target_os = "macos"))]
    {
        procfs_pids()
    }
}

#[cfg(target_os = "macos")]
fn libproc_pids() -> io::Result<Vec<Pid>> {
    // SAFETY: 空缓冲区只查询进程数量。
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Err(io::Error::last_os_error());
    }
    // 两次调用之间可能有新进程出现，多留一些位置。
    let mut pids = vec![0 as libc::pid_t; count as usize + 64];
    let bytes = (pids.len() * size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: 缓冲区可写，长度（字节）如实传入。
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    if count <= 0 {
        return Err(io::Error::last_os_error());
    }
    pids.truncate(count as usize);
    Ok(pids.into_iter().filter_map(Pid::from_raw).collect())
}

/// 进程所在会话的 id。不用 rustix 的 `getsid`：Linux 内核线程的会话 id 是 0，rustix 1.1.6 的
/// linux_raw 后端把返回值直接转成 `Pid`，在 debug 构建里以 `assertion failed: raw > 0` panic
/// （`kill_tree` 扫描 /proc 时会遇到内核线程，CI 的 ubuntu 作业实测）。
fn session_of(pid: Pid) -> Option<Pid> {
    // SAFETY: getsid 只读进程信息；出错返回 -1。
    let sid = unsafe { libc::getsid(pid.as_raw_nonzero().get()) };
    // -1 是出错（进程已不在），0 是内核线程；`Pid::from_raw` 在 debug 构建里不接受负数。
    if sid > 0 { Pid::from_raw(sid) } else { None }
}

/// Linux：/proc 下的数字目录。
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn procfs_pids() -> io::Result<Vec<Pid>> {
    let mut pids = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let name = entry?.file_name();
        if let Some(pid) = name
            .to_str()
            .and_then(|s| s.parse().ok())
            .and_then(Pid::from_raw)
        {
            pids.push(pid);
        }
    }
    Ok(pids)
}

/// 已退出、只等父进程回收的进程不算活着。Linux 上从 /proc/<pid>/stat 的状态字段判断；
/// macOS 上 getsid 对僵尸进程直接失败，走不到这里（没有 /proc，读取失败按「不是僵尸」处理）。
fn is_zombie(pid: Pid) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero())) else {
        return false;
    };
    // 格式：`pid (comm) state ...`，comm 里可以有空格和括号，所以从最后一个 ')' 往后找。
    stat.rsplit_once(')')
        .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
}
