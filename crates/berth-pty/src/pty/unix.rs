//! Unix PTY：posix_openpt + 子进程 setsid / TIOCSCTTY；按会话回收进程树。
//!
//! 根进程是新会话的首进程。交互式 shell 开作业控制后，每个作业各有自己的进程组，但都还在这个
//! 会话里，所以 `kill_tree` 按会话 id 找进程，而不是只给根进程的进程组发信号。
//!
//! 自己调用 setsid() 另立会话的进程（`setsid cmd`、某些守护化的工具）不在这个会话里。为了也能
//! 结束它们（S1 规格第 7 节第 4 项）：根进程的环境带一个唯一标签 `BERTH_HOLDER=<tag>`，后代
//! 默认继承，`kill_tree` 也找带同一标签的进程（Linux 读 `/proc/<pid>/environ`，macOS 用
//! `sysctl KERN_PROCARGS2`）；Linux 上持有进程另外是 subreaper，孤儿进程归它，`kill_tree` 也找
//! 以持有进程为祖先的进程——清掉了环境（`env -i`）的逃逸者在 Linux 上由这一条兜底。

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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// `kill_tree` 在宽限期内查看进程是否都已退出的间隔。
const KILL_POLL: Duration = Duration::from_millis(20);

use super::{DETACHED_VAR, TAG_VAR};

static NEXT_TAG: AtomicU64 = AtomicU64::new(0);
/// 本进程是 subreaper（`become_subreaper` 之后）：`kill_tree` 也找本进程的后代。
static SUBREAPER: AtomicBool = AtomicBool::new(false);
/// 本进程启动过的根进程：收养回收线程不碰它们（它们的退出码由 `Pty::wait` 取）。
static ROOTS: Mutex<Vec<i32>> = Mutex::new(Vec::new());

/// 唯一标签：进程号 + 计数 + 启动时刻（纳秒），持有进程退出后 pid 被复用也不会撞上旧标签。
fn new_tag() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}-{}-{nanos}",
        std::process::id(),
        NEXT_TAG.fetch_add(1, Ordering::Relaxed)
    )
}

pub struct Pty {
    master: OwnedFd,
    pid: Pid,
    /// 根进程的退出码。取退出码时不回收根进程（WNOWAIT）：僵尸状态的根进程一直占着它的 pid，
    /// 而这个 pid 就是会话 id，所以 `kill_tree` 不会把信号发给复用了这个号码的无关进程。
    /// `Pty` 被丢弃时才回收。
    exit: OnceLock<i32>,
    /// 根进程环境里的 `BERTH_HOLDER` 值。
    tag: String,
    /// 一个单元格的像素大小（高 16 位是宽）；0 = 不知道。
    cell: std::sync::atomic::AtomicU32,
}

/// `cell` 是一个单元格的像素大小；(0, 0) = 不知道（窗口大小里的像素就是 0）。
fn set_winsize(fd: &OwnedFd, cols: u16, rows: u16, cell: (u16, u16)) -> io::Result<()> {
    tcsetwinsize(
        fd,
        Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: cols.saturating_mul(cell.0),
            ws_ypixel: rows.saturating_mul(cell.1),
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
        set_winsize(&master, spec.cols, spec.rows, (0, 0))?;

        let mut cmd = Command::new(prog);
        cmd.args(args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env.iter().map(|(k, v)| (k, v)));
        if !spec.env.iter().any(|(k, _)| k == OsStr::new("TERM")) {
            cmd.env("TERM", "xterm-256color");
        }
        // 放在 spec.env 之后：调用方环境里继承来的外层标签被覆盖。
        let tag = new_tag();
        cmd.env(TAG_VAR, &tag).env_remove(DETACHED_VAR);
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
        // 拿着 ROOTS 的锁 spawn：根进程若立刻退出，回收线程也要等它登记之后才能扫描，
        // 不会把根进程当成收养的孤儿回收掉（审查 I2）。
        let mut roots = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
        let child = cmd.spawn()?;
        let pid = Pid::from_child(&child);
        roots.push(pid.as_raw_nonzero().get());
        drop(roots);
        Ok(Pty {
            master,
            pid,
            exit: OnceLock::new(),
            tag,
            cell: Default::default(),
        })
    }

    pub fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(File::from(self.master.try_clone()?)))
    }

    pub fn writer(&self) -> io::Result<Box<dyn Write + Send>> {
        Ok(Box::new(File::from(self.master.try_clone()?)))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let cell = self.cell.load(Ordering::Relaxed);
        set_winsize(&self.master, cols, rows, ((cell >> 16) as u16, cell as u16))
    }

    /// 记下单元格的像素大小；下一次 `resize` 起窗口大小带上像素。
    pub fn set_cell_pixels(&self, width: u16, height: u16) {
        self.cell.store(
            u32::from(width) << 16 | u32::from(height),
            Ordering::Relaxed,
        );
    }

    /// 根进程环境里的标签值（`BERTH_HOLDER=<tag>`）。
    pub fn tag(&self) -> &str {
        &self.tag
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

    /// 属于这个 pane 的还活着的进程：`(pid, 进程组 id)`。属于指：在根进程的会话里、环境带
    /// 本 pane 的标签、或（Linux 上本进程是 subreaper 时）是本进程的后代。只用这一次扫描的结果。
    /// 已退出、等待回收的进程不算；读不到环境的进程按不带标签处理。
    fn session_members(&self) -> io::Result<Vec<(Pid, Pid)>> {
        let root_exited = self.root_exited();
        let me = rustix::process::getpid();
        let my_uid = rustix::process::geteuid().as_raw();
        let needle = format!("{TAG_VAR}={}", self.tag);
        let detached = format!("{DETACHED_VAR}=1");
        let pids = all_pids()?;
        let infos: Vec<(Pid, ProcInfo)> = pids
            .iter()
            .filter_map(|&pid| proc_info(pid).map(|i| (pid, i)))
            .collect();
        let mut buf = Vec::new();
        // 读环境之前先排除别的用户与卡在不可中断睡眠里的进程：读它们的环境要拿目标进程的
        // 内存锁，可能一直挂住，kill_tree 就到不了 SIGKILL（审查 I1）。
        let readable = |i: &ProcInfo| i.uid == Some(my_uid) && !i.blocked;
        // 根进程的后代（另立会话但父进程还在的，平台二进制的环境读不到时靠这一条）；
        // Linux 上本进程是 subreaper 时再加上本进程的后代（被收养的孤儿）——但 berth 自己
        // 拉起的 daemon 与持有进程（带 BERTH_DETACHED=1）连同它们的后代除外：在 pane 里
        // `berth daemon start` 拉起的 daemon 成为孤儿后会被这里收养（审查 C1）。
        let mut roots = vec![self.pid];
        if SUBREAPER.load(Ordering::Relaxed) {
            roots.push(me);
        }
        let descendants = descendants(&infos, &roots, |pid, info| {
            info.ppid == Some(me)
                && pid != self.pid
                && readable(info)
                && environ_contains(pid, detached.as_bytes(), &mut Vec::new())
        });
        let mut members = Vec::new();
        for (pid, info) in &infos {
            let pid = *pid;
            if pid == me || (root_exited && pid == self.pid) {
                continue;
            }
            // 便宜的判断在前：读环境最贵（macOS 上每个进程一次 sysctl）。
            let ours = session_of(pid) == Some(self.pid)
                || descendants.contains(&pid)
                || (readable(info) && environ_contains(pid, needle.as_bytes(), &mut buf));
            if !ours || is_zombie(pid) {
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

/// 环境里是否有 `BERTH_HOLDER=<tag>`。读不到（别的用户、已退出、内核线程，以及 macOS 上
/// Apple 平台二进制——系统不给别的进程看它们的环境）为 false。
pub fn process_has_tag(pid: u32, tag: &str) -> bool {
    process_has_env(pid, &format!("{TAG_VAR}={tag}"))
}

/// 环境里是否有恰好等于 `entry`（`KEY=VALUE`）的一项；读不到为 false。
pub fn process_has_env(pid: u32, entry: &str) -> bool {
    let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
        return false;
    };
    environ_contains(pid, entry.as_bytes(), &mut Vec::new())
}

/// 命令行里是否有恰好等于 `arg` 的一个参数；读不到为 false。
pub fn process_has_arg(pid: u32, arg: &str) -> bool {
    #[cfg(target_os = "linux")]
    let args = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    #[cfg(not(target_os = "linux"))]
    let args = {
        let mut buf = Vec::new();
        let pid = i32::try_from(pid).ok().and_then(Pid::from_raw);
        let end = pid.and_then(|p| read_environ(p, &mut buf)).unwrap_or(0);
        buf.truncate(end);
        buf
    };
    args.split(|b| *b == 0).any(|a| a == arg.as_bytes())
}

/// 进程环境里是否有恰好等于 `entry` 的一项。`buf` 在多次调用间复用。
fn environ_contains(pid: Pid, entry: &[u8], buf: &mut Vec<u8>) -> bool {
    match read_environ(pid, buf) {
        Some(start) => environ_entries(&buf[start..]).any(|e| e == entry),
        None => false,
    }
}

/// 把进程的环境块读进 `buf`，返回环境部分（NUL 分隔的 `KEY=VALUE`）的起始位置。
#[cfg(target_os = "linux")]
fn read_environ(pid: Pid, buf: &mut Vec<u8>) -> Option<usize> {
    use std::io::Read as _;
    buf.clear();
    std::fs::File::open(format!("/proc/{}/environ", pid.as_raw_nonzero()))
        .and_then(|mut f| f.read_to_end(buf))
        .ok()?;
    Some(0)
}

#[cfg(target_os = "linux")]
fn environ_entries(env: &[u8]) -> impl Iterator<Item = &[u8]> {
    env.split(|b| *b == 0).filter(|e| !e.is_empty())
}

/// macOS：`sysctl KERN_PROCARGS2` 返回 argc、可执行文件路径、argv、环境，依次以 NUL 分隔。
#[cfg(target_os = "macos")]
fn read_environ(pid: Pid, buf: &mut Vec<u8>) -> Option<usize> {
    static ARG_MAX: OnceLock<usize> = OnceLock::new();
    let arg_max = *ARG_MAX.get_or_init(|| {
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let mut value: libc::c_int = 0;
        let mut len = size_of::<libc::c_int>();
        // SAFETY: 输出缓冲区是一个 c_int，长度如实传入。
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                2,
                (&raw mut value).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 && value > 0 {
            value as usize
        } else {
            1 << 20
        }
    });
    // 不清零：sysctl 写入多少就只用多少（每次清零 1 MiB 会让一次扫描慢上几秒）。
    buf.clear();
    buf.reserve(arg_max);
    let mut mib = [
        libc::CTL_KERN,
        libc::KERN_PROCARGS2,
        pid.as_raw_nonzero().get(),
    ];
    let mut len = buf.capacity();
    // SAFETY: 缓冲区有 capacity 个可写字节，长度如实传入；只读进程信息。
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len < 4 || len > buf.capacity() {
        return None;
    }
    // SAFETY: sysctl 已写入前 len 个字节。
    unsafe { buf.set_len(len) };
    let argc = i32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]).max(0) as usize;
    let mut i = 4;
    // 可执行文件路径，之后是对齐用的若干 NUL。
    while i < buf.len() && buf[i] != 0 {
        i += 1;
    }
    while i < buf.len() && buf[i] == 0 {
        i += 1;
    }
    for _ in 0..argc {
        while i < buf.len() && buf[i] != 0 {
            i += 1;
        }
        i += 1;
    }
    Some(i.min(buf.len()))
}

#[cfg(target_os = "macos")]
fn environ_entries(env: &[u8]) -> impl Iterator<Item = &[u8]> {
    // 环境以一个空串结束，之后是 Apple 私有字段：只取空串之前的部分。
    env.split(|b| *b == 0).take_while(|e| !e.is_empty())
}

/// 一次扫描里读到的进程信息。
struct ProcInfo {
    ppid: Option<Pid>,
    uid: Option<u32>,
    /// Linux 上处于不可中断睡眠（`D`）：读它的环境可能挂住。
    blocked: bool,
}

/// `roots` 的所有后代（不含 roots 自己），按这一次扫描时的父进程号计算。`prune(pid, info)`
/// 为 true 的进程连同它的后代都不算。
fn descendants(
    infos: &[(Pid, ProcInfo)],
    roots: &[Pid],
    mut prune: impl FnMut(Pid, &ProcInfo) -> bool,
) -> HashSet<Pid> {
    let mut found: HashSet<Pid> = roots.iter().copied().collect();
    let mut pruned: HashSet<Pid> = HashSet::new();
    loop {
        let before = found.len();
        for (pid, info) in infos {
            if found.contains(pid) || pruned.contains(pid) {
                continue;
            }
            if info.ppid.is_some_and(|pp| found.contains(&pp)) {
                if prune(*pid, info) {
                    pruned.insert(*pid);
                } else {
                    found.insert(*pid);
                }
            }
        }
        if found.len() == before {
            break;
        }
    }
    for root in roots {
        found.remove(root);
    }
    found
}

/// Linux：/proc/<pid>/stat 的状态与父进程号，/proc/<pid> 的属主。
#[cfg(target_os = "linux")]
fn proc_info(pid: Pid) -> Option<ProcInfo> {
    use std::os::unix::fs::MetadataExt;
    let dir = format!("/proc/{}", pid.as_raw_nonzero());
    let stat = std::fs::read_to_string(format!("{dir}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?;
    let ppid = fields
        .next()
        .and_then(|s| s.parse::<i32>().ok())
        .and_then(Pid::from_raw);
    Some(ProcInfo {
        ppid,
        uid: std::fs::metadata(&dir).ok().map(|m| m.uid()),
        blocked: state == "D",
    })
}

#[cfg(target_os = "linux")]
fn parent_of(pid: Pid) -> Option<Pid> {
    proc_info(pid)?.ppid
}

/// macOS：`proc_pidinfo(PROC_PIDTBSDINFO)`。
#[cfg(target_os = "macos")]
fn proc_info(pid: Pid) -> Option<ProcInfo> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: 缓冲区大小如实传入；返回写入的字节数。
    let n = unsafe {
        libc::proc_pidinfo(
            pid.as_raw_nonzero().get(),
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // SAFETY: proc_pidinfo 写满了整个结构。
    let info = unsafe { info.assume_init() };
    Some(ProcInfo {
        ppid: i32::try_from(info.pbi_ppid).ok().and_then(Pid::from_raw),
        uid: Some(info.pbi_uid),
        blocked: false,
    })
}

/// 让本进程成为 subreaper（Linux）：后代里的孤儿进程归它而不是 init，`kill_tree` 就能按祖先
/// 找到它们。同时启动回收线程，每秒回收被收养后退出的进程（根进程除外）。只在持有进程里调用：
/// 一个进程里有多个 `Pty` 时（测试），按祖先找会把别的 pane 的进程也算进来。
#[cfg(target_os = "linux")]
pub fn become_subreaper() -> io::Result<()> {
    // SAFETY: prctl 只设置本进程的属性。
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    SUBREAPER.store(true, Ordering::Relaxed);
    std::thread::spawn(|| {
        let me = rustix::process::getpid();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let Ok(pids) = procfs_pids() else { continue };
            // 整个回收过程拿着锁：新根进程 spawn 与登记期间不扫描（见 `Pty::spawn`）。
            let roots = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
            for pid in pids {
                if roots.contains(&pid.as_raw_nonzero().get())
                    || parent_of(pid) != Some(me)
                    || !is_zombie(pid)
                {
                    continue;
                }
                let _ = waitid(
                    WaitId::Pid(pid),
                    WaitIdOptions::EXITED | WaitIdOptions::NOHANG,
                );
            }
        }
    });
    Ok(())
}
