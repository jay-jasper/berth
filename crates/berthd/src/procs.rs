//! 进程树：把 hook 的调用方（连接的对端 pid）归属到 pane（S2 规格 3、5.3；docs/10 第 2.2 节）。

use std::collections::HashMap;

/// 沿父进程链最多走这么多层。
const MAX_DEPTH: usize = 64;

/// 进程的父进程 pid；进程不在了或读不到时为 None。
#[cfg(target_os = "macos")]
pub fn parent_pid(pid: u32) -> Option<u32> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: 缓冲区大小如实传入；只读进程信息。
    let n = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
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
    Some(unsafe { info.assume_init() }.pbi_ppid)
}

#[cfg(target_os = "linux")]
pub fn parent_pid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `pid (comm) state ppid ...`：comm 里可能有空格与括号，从最后一个 ')' 往后数。
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Linux 上 systemd 没给这个用户开 linger：用户全部退出登录后，daemon 与 pane 会被清掉（S6e 规格 5.1）。
/// 远端机器上尤其要紧；查不到（没有 loginctl）就不说。
/// 最多等 2 秒（logind、D-Bus 卡住时不拖住 daemon 启动）。
#[cfg(target_os = "linux")]
pub fn linger_warning() -> Option<String> {
    let uid = rustix::process::getuid().as_raw().to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let out = std::process::Command::new("loginctl")
            .args(["show-user", &uid, "--property=Linger", "--value"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        let _ = tx.send(out);
    });
    let out = rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .ok()?
        .ok()?;
    let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && value == "no").then(|| {
        berth_i18n::tr!("这台机器的 systemd 没给你开 linger：退出全部登录后 Berth 与 pane 会被清掉。可以运行 `loginctl enable-linger`").to_string()
    })
}

#[cfg(not(target_os = "linux"))]
pub fn linger_warning() -> Option<String> {
    None
}

/// daemon 起来时查的那一次（之后由后台每 5 分钟再查）。
pub fn linger_warning_cached() -> Vec<String> {
    static FIRST: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FIRST
        .get_or_init(|| linger_warning().into_iter().collect())
        .clone()
}

/// 全部进程的父进程，一次读出来（S6d：扫端口时要问很多个）。只有 Windows 这样做划算：别的平台为 None，逐个问。
#[cfg(windows)]
pub fn parent_map() -> Option<HashMap<u32, u32>> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: 快照句柄用完即关；结构体的 dwSize 按要求设置。
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut map = HashMap::new();
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            map.insert(e.th32ProcessID, e.th32ParentProcessID);
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
        Some(map)
    }
}

#[cfg(not(windows))]
pub fn parent_map() -> Option<HashMap<u32, u32>> {
    None
}

#[cfg(windows)]
pub fn parent_pid(pid: u32) -> Option<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: 快照句柄用完即关；结构体的 dwSize 按要求设置。
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            if e.th32ProcessID == pid {
                found = Some(e.th32ParentProcessID);
                break;
            }
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
        found
    }
}

/// 本地 socket 对端进程的 pid。macOS 上 interprocess 的 `peer_creds` 不给 pid（xucred 里没有），
/// 用 `LOCAL_PEERPID`；Linux 用 `SO_PEERCRED`。
/// 进程所在终端的前台进程组的组长的名字（取不到为 None）。
/// 用来判断 pane 的前台是不是 shell（S3b 审查 C1）。
#[cfg(target_os = "linux")]
pub fn foreground_name(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    // state ppid pgrp session tty_nr tpgid
    let tpgid: i64 = rest.split_whitespace().nth(5)?.parse().ok()?;
    if tpgid <= 0 {
        return None;
    }
    let comm = std::fs::read_to_string(format!("/proc/{tpgid}/comm")).ok()?;
    Some(comm.trim().to_string())
}

/// 进程自己的名字（S6d：列端口时显示是谁在监听）。
#[cfg(target_os = "linux")]
pub fn process_name(pid: u32) -> Option<String> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim().to_string())
}

#[cfg(target_os = "macos")]
pub fn process_name(pid: u32) -> Option<String> {
    let me = bsd_info(i32::try_from(pid).ok()?)?;
    Some(comm(&me))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn process_name(_pid: u32) -> Option<String> {
    None
}

#[cfg(target_os = "macos")]
fn comm(info: &libc::proc_bsdinfo) -> String {
    let name: Vec<u8> = info
        .pbi_comm
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    String::from_utf8_lossy(&name).into_owned()
}

#[cfg(target_os = "macos")]
fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: 缓冲区大小如实传入；只读进程信息。
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: 调用成功时整个结构已填好。
    (n == size).then(|| unsafe { info.assume_init() })
}

#[cfg(target_os = "macos")]
pub fn foreground_name(pid: u32) -> Option<String> {
    fn info(pid: i32) -> Option<libc::proc_bsdinfo> {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: 缓冲区大小如实传入；只读进程信息。
        let n = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        // SAFETY: 调用成功时整个结构已填好。
        (n == size).then(|| unsafe { info.assume_init() })
    }
    let me = info(i32::try_from(pid).ok()?)?;
    let tpgid = i32::try_from(me.e_tpgid).ok().filter(|p| *p > 0)?;
    let leader = info(tpgid)?;
    let name: Vec<u8> = leader
        .pbi_comm
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    Some(String::from_utf8_lossy(&name).into_owned())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn foreground_name(_pid: u32) -> Option<String> {
    None
}

/// 进程环境里 `key` 的值（读不到、没有都是 None）。只有 Linux 读得到。
/// pane 里起的进程都带着 `BERTH_PANE_ID`，换了终端（`script`、`tmux`）、断了父进程链也还在
///（S3c 复核：比控制终端更难无意间绕开；刻意清掉环境变量的不在护栏的范围内）。
#[cfg(target_os = "linux")]
pub fn env_var(pid: u32, key: &str) -> Option<String> {
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    find_env(raw.split(|b| *b == 0), key)
}

/// macOS 不让一个进程读另一个进程的环境（`KERN_PROCARGS2` 只给参数，实测连同一用户自己编译的程序
/// 也一样）；Windows 没有对应的接口。这两个平台靠 `berth` 命令行自己上报（`WorktreeRequest.from_pane`）。
#[cfg(not(target_os = "linux"))]
pub fn env_var(_pid: u32, _key: &str) -> Option<String> {
    None
}

/// `KEY=value` 列表里 `key` 的（非空）值。
#[cfg(any(target_os = "linux", test))]
fn find_env<'a>(vars: impl Iterator<Item = &'a [u8]>, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    vars.filter_map(|v| v.strip_prefix(prefix.as_bytes()))
        .find(|v| !v.is_empty())
        .map(|v| String::from_utf8_lossy(v).into_owned())
}

/// 进程的控制终端（设备号）。`Some(None)`：进程在，但没有控制终端；`None`：查不到这个进程。
/// 被过继给 init 的后台进程仍然带着原来的控制终端，所以比父进程链更难绕开（S3c 审查 I1）。
#[cfg(target_os = "linux")]
pub fn tty_of(pid: u32) -> Option<Option<u64>> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    // state ppid pgrp session tty_nr
    let tty: i64 = rest.split_whitespace().nth(4)?.parse().ok()?;
    Some(u64::try_from(tty).ok().filter(|t| *t != 0))
}

#[cfg(target_os = "macos")]
pub fn tty_of(pid: u32) -> Option<Option<u64>> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: 缓冲区大小如实传入；只读进程信息。
    let n = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // SAFETY: 调用成功时整个结构已填好。
    let dev = unsafe { info.assume_init() }.e_tdev;
    // 没有控制终端时是 NODEV（全 1）。
    Some((dev != u32::MAX && dev != 0).then_some(u64::from(dev)))
}

/// 其他平台没有这个概念：一律当作查不到。
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn tty_of(_pid: u32) -> Option<Option<u64>> {
    None
}

/// 进程的当前目录（取不到为 None）。回合的工作区根用它（S3a 规格 5.4）。
#[cfg(target_os = "linux")]
pub fn cwd_of(pid: u32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "macos")]
pub fn cwd_of(pid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: 缓冲区大小如实传入；只读进程信息。
    let n = unsafe {
        libc::proc_pidinfo(
            libc::pid_t::try_from(pid).ok()?,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // SAFETY: 调用成功，结构已填好。
    let info = unsafe { info.assume_init() };
    // SAFETY: vip_path 是以 NUL 结尾的 C 字符串缓冲区（MAXPATHLEN 字节）。
    let path = unsafe { std::ffi::CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
    let bytes = path.to_bytes();
    (!bytes.is_empty()).then(|| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn cwd_of(_pid: u32) -> Option<std::path::PathBuf> {
    None
}

#[cfg(target_os = "macos")]
pub fn peer_pid_fd(fd: std::os::fd::BorrowedFd<'_>) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    let mut len = size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: 输出缓冲区是一个 pid_t，长度如实传入；fd 在调用期间有效。
    let rc = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    };
    (rc == 0 && pid > 0).then_some(pid as u32)
}

#[cfg(target_os = "linux")]
pub fn peer_pid_fd(fd: std::os::fd::BorrowedFd<'_>) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: 输出缓冲区是一个 ucred，长度如实传入；fd 在调用期间有效。
    let rc = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    (rc == 0 && cred.pid > 0).then_some(cred.pid as u32)
}

/// 沿父进程链（`parent`）往上找，碰到某个 pane 的根进程 pid 即返回那个 pane。
/// 最多走 `MAX_DEPTH` 层；遇到环或走到头返回 None。
pub fn owner_pane(
    pid: u32,
    roots: &HashMap<u32, String>,
    parent: impl Fn(u32) -> Option<u32>,
) -> Option<&String> {
    let mut cur = pid;
    for _ in 0..MAX_DEPTH {
        if let Some(pane) = roots.get(&cur) {
            return Some(pane);
        }
        match parent(cur) {
            Some(p) if p != cur && p != 0 => cur = p,
            _ => return None,
        }
    }
    None
}

/// 前台进程组组长是哪个程序：进程名，加上 argv[0]、解释器后面的脚本的文件名（node 写的 CLI 进程名都是
/// node；经链接启动的，macOS 记的是真正的可执行文件名）。读屏幕兜底按这些名字认 agent。
pub fn foreground_programs(pid: u32) -> Vec<String> {
    let Some(leader) = foreground_leader(pid) else {
        return Vec::new();
    };
    let Some(name) = process_name(leader) else {
        return Vec::new();
    };
    let args = process_args(leader).unwrap_or_default();
    program_names(&name, &args)
}

/// 进程名，加上 argv[0] 与 argv[1] 的文件名（argv[1] 只在像是路径、不是选项时）；去重，按这个顺序。
fn program_names(name: &str, args: &[String]) -> Vec<String> {
    let base = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or(s).to_string();
    let mut out = vec![name.to_string()];
    let mut add = |n: String| {
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    };
    if let Some(a0) = args.first() {
        add(base(a0));
    }
    // argv[1] 只在前台是解释器时才算（node …/gemini）；`vim codex` 里的 codex 只是个文件名。
    let interpreter = ["node", "bun", "deno", "python", "python3", "ruby", "perl"]
        .iter()
        .any(|i| name == *i || name.starts_with("python3."));
    if let Some(a1) = args.get(1).filter(|a| interpreter && !a.starts_with('-')) {
        add(base(a1));
    }
    out
}

/// 前台进程组的组长（`pid` 的控制终端上正在前台的那个程序）。
#[cfg(target_os = "linux")]
fn foreground_leader(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    let tpgid: i64 = rest.split_whitespace().nth(5)?.parse().ok()?;
    u32::try_from(tpgid).ok().filter(|p| *p > 0)
}

#[cfg(target_os = "macos")]
fn foreground_leader(pid: u32) -> Option<u32> {
    let me = bsd_info(i32::try_from(pid).ok()?)?;
    Some(me.e_tpgid).filter(|p| *p > 0)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn foreground_leader(_pid: u32) -> Option<u32> {
    None
}

/// 进程的参数（argv）。
#[cfg(target_os = "linux")]
fn process_args(pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(
        raw.split(|b| *b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect(),
    )
}

#[cfg(target_os = "macos")]
fn process_args(pid: u32) -> Option<Vec<String>> {
    let mut mib = [
        libc::CTL_KERN,
        libc::KERN_PROCARGS2,
        i32::try_from(pid).ok()?,
    ];
    let mut size: libc::size_t = 0;
    // SAFETY: 先问要多大的缓冲区；只读进程信息。
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    // SAFETY: 缓冲区大小如实传入。
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 {
        return None;
    }
    buf.truncate(size);
    parse_procargs2(&buf)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process_args(_pid: u32) -> Option<Vec<String>> {
    None
}

/// `KERN_PROCARGS2`：argc（4 字节）、可执行文件路径、补齐的 NUL、argc 个参数（后面是环境，不要）。
#[cfg(any(target_os = "macos", test))]
fn parse_procargs2(buf: &[u8]) -> Option<Vec<String>> {
    let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?);
    let argc = usize::try_from(argc).ok()?;
    let rest = &buf[4..];
    let exe_end = rest.iter().position(|b| *b == 0)?;
    let mut parts = rest[exe_end..].split(|b| *b == 0).filter(|p| !p.is_empty());
    Some(
        (0..argc)
            .map_while(|_| parts.next())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    /// macOS `KERN_PROCARGS2` 的布局：argc（4 字节）、可执行文件路径、补齐的 NUL、各个参数。
    #[test]
    fn procargs2_layout() {
        let mut buf = 2i32.to_ne_bytes().to_vec();
        buf.extend_from_slice(b"/usr/bin/perl\0\0\0/tmp/codex\0-e\0PATH=/bin\0");
        assert_eq!(
            super::parse_procargs2(&buf),
            Some(vec!["/tmp/codex".to_string(), "-e".to_string()])
        );
        assert_eq!(super::parse_procargs2(b"xx"), None);
    }

    /// 程序是谁：进程名、argv[0]、解释器后面的脚本（node …/gemini）的文件名。
    #[test]
    fn program_names_cover_interpreters() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            super::program_names("node", &args(&["node", "/usr/local/bin/gemini", "-y"])),
            ["node", "gemini"]
        );
        assert_eq!(
            super::program_names("perl", &args(&["/tmp/codex", "-e"])),
            ["perl", "codex"]
        );
        assert_eq!(super::program_names("codex", &args(&["codex"])), ["codex"]);
        assert_eq!(
            super::program_names("vim", &args(&["vim", "codex"])),
            ["vim"]
        );
    }

    #[test]
    fn env_lookup_in_a_var_list() {
        let vars: [&[u8]; 3] = [b"A=1", b"BERTH_PANE_ID=p1", b"BERTH_PANE_IDX=no"];
        assert_eq!(
            super::find_env(vars.iter().copied(), "BERTH_PANE_ID").as_deref(),
            Some("p1")
        );
        assert_eq!(super::find_env(vars.iter().copied(), "MISSING"), None);
        let empty: [&[u8]; 1] = [b"BERTH_PANE_ID="];
        assert_eq!(
            super::find_env(empty.iter().copied(), "BERTH_PANE_ID"),
            None
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_the_environment_of_a_child() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .env("BERTH_TEST_MARK", "hello mark")
            .spawn()
            .unwrap();
        // 等 exec 完成（刚 fork 出来时读到的还是父进程的映像）。
        let mut got = None;
        for _ in 0..50 {
            got = super::env_var(child.id(), "BERTH_TEST_MARK");
            if got.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(got.as_deref(), Some("hello mark"));
        assert_eq!(
            super::env_var(std::process::id(), "BERTH_NO_SUCH_VAR"),
            None
        );
    }

    use super::*;
    use std::collections::HashMap;

    #[cfg(unix)]
    #[test]
    fn parent_of_self_is_our_parent() {
        assert_eq!(
            parent_pid(std::process::id()),
            Some(std::os::unix::process::parent_id())
        );
    }

    #[cfg(unix)]
    #[test]
    fn cwd_of_self() {
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(
            cwd_of(std::process::id()).unwrap().canonicalize().unwrap(),
            here
        );
        assert_eq!(cwd_of(u32::MAX - 7), None);
    }

    #[cfg(windows)]
    #[test]
    fn parent_of_self_is_known() {
        assert!(parent_pid(std::process::id()).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn peer_pid_of_a_local_socket_is_the_connecting_process() {
        use std::os::fd::AsFd;
        let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
        assert_eq!(peer_pid_fd(a.as_fd()), Some(std::process::id()));
    }

    #[test]
    fn owner_pane_walks_up_the_chain() {
        let parents: HashMap<u32, u32> = [(30, 20), (20, 10), (10, 1), (40, 40)].into();
        let parent = |p: u32| parents.get(&p).copied();
        let roots: HashMap<u32, String> = [(10, "p1".to_string())].into();
        assert_eq!(owner_pane(30, &roots, parent), Some(&"p1".to_string()));
        assert_eq!(owner_pane(10, &roots, parent), Some(&"p1".to_string()));
        assert_eq!(owner_pane(5, &roots, parent), None);
        // 自己是自己的父进程（环）：不死循环
        assert_eq!(owner_pane(40, &roots, parent), None);
    }
}

/// 休眠会结束的一个进程。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    /// 什么时候起的（微秒；只用来比先后）。
    pub start: u64,
    pub name: String,
    /// 停了也不丢什么的帮手：在根进程的会话里、标准输入是管道或 socket（MCP 服务是这样接的；它打开的编辑器
    /// 接着终端，替用户跑的命令自成一个会话），或者是 git 的文件监视。读不到的当作不是。只对 agent 的子孙有意义。
    pub helper: bool,
}

/// 休眠之前看的：前台进程组的组长，与结束 pane 时会一起结束的全部进程——和持有进程的 `kill_tree` 同一个范围：
/// 根进程的会话里的、它的后代、环境里带着这个 pane 的（另立会话、父进程没了的后台任务）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Family {
    pub leader: u32,
    pub all: Vec<Proc>,
}

/// 一次读出来的一个进程。
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Raw {
    proc: Proc,
    mine: bool,
}

#[cfg(target_os = "macos")]
fn terminal_leader(pid: u32) -> Option<u32> {
    let me = bsd_info(i32::try_from(pid).ok()?)?;
    let leader = i32::try_from(me.e_tpgid).ok().filter(|p| *p > 0)?;
    Some(leader as u32)
}

#[cfg(target_os = "macos")]
fn pids() -> Vec<u32> {
    let all = crate::ports::pids().into_iter();
    all.filter_map(|p| u32::try_from(p).ok()).collect()
}

#[cfg(target_os = "macos")]
fn read(pid: u32) -> Option<Raw> {
    let i = bsd_info(i32::try_from(pid).ok()?)?;
    // 僵尸（SZOMB）只等着被收走。
    if i.pbi_status == 5 {
        return None;
    }
    Some(Raw {
        mine: i.pbi_uid == rustix::process::geteuid().as_raw(),
        proc: Proc {
            pid,
            parent: i.pbi_ppid,
            start: i.pbi_start_tvsec * 1_000_000 + i.pbi_start_tvusec,
            name: comm(&i),
            helper: false,
        },
    })
}

/// `/proc/<pid>/stat`：名字，与 `(comm)` 后面从 state 起的各项。
#[cfg(target_os = "linux")]
fn stat_of(pid: u32) -> Option<(String, Vec<String>)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (head, rest) = stat.rsplit_once(')')?;
    let name = head.split_once('(')?.1.to_string();
    let rest: Vec<String> = rest.split_whitespace().map(String::from).collect();
    (rest.len() > 19).then_some((name, rest))
}

#[cfg(target_os = "linux")]
fn terminal_leader(pid: u32) -> Option<u32> {
    // state ppid pgrp session tty_nr tpgid：没有终端时 tpgid 是 -1。
    stat_of(pid)?.1[5].parse().ok().filter(|p: &u32| *p > 0)
}

#[cfg(target_os = "linux")]
fn pids() -> Vec<u32> {
    let dir = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    dir.filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect()
}

#[cfg(target_os = "linux")]
fn read(pid: u32) -> Option<Raw> {
    use std::os::unix::fs::MetadataExt;
    let (name, s) = stat_of(pid)?;
    if s[0] == "Z" {
        return None;
    }
    let uid = std::fs::metadata(format!("/proc/{pid}")).ok()?.uid();
    // SAFETY: sysconf 只读一个系统常数。
    let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
    let ticks: u64 = s[19].parse().ok()?;
    Some(Raw {
        mine: uid == rustix::process::geteuid().as_raw(),
        proc: Proc {
            pid,
            parent: s[1].parse().ok()?,
            start: ticks * 1_000_000 / hz.max(1),
            name,
            helper: false,
        },
    })
}

/// 标准输入是不是管道或 socket。
#[cfg(target_os = "macos")]
fn piped_stdin(pid: u32) -> bool {
    let fds = i32::try_from(pid)
        .map(crate::ports::fds)
        .unwrap_or_default();
    fds.iter().find(|f| f.proc_fd == 0).is_some_and(|f| {
        let kind = f.proc_fdtype as libc::c_int;
        kind == libc::PROX_FDTYPE_PIPE || kind == libc::PROX_FDTYPE_SOCKET
    })
}

#[cfg(target_os = "linux")]
fn piped_stdin(pid: u32) -> bool {
    let to = std::fs::read_link(format!("/proc/{pid}/fd/0")).unwrap_or_default();
    let to = to.to_string_lossy();
    to.starts_with("pipe:") || to.starts_with("socket:")
}

/// pane `id`（根进程 `root`）的全部进程。看不出前台是谁时没有。
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn family(root: u32, id: &str) -> Option<Family> {
    let leader = terminal_leader(root)?;
    let mark = format!("BERTH_PANE_ID={id}");
    let session = |pid: u32| {
        // SAFETY: getsid 只读进程信息；出错返回 -1。
        let sid = i32::try_from(pid).map_or(-1, |p| unsafe { libc::getsid(p) });
        (sid > 0).then_some(sid)
    };
    let here = session(root)?;
    let in_session = |pid: u32| session(pid) == Some(here);
    let (mut known, mut ours) = (HashMap::new(), Vec::new());
    for pid in pids() {
        match read(pid) {
            Some(r) => {
                known.insert(pid, r);
            }
            // 读不到、却在这个会话里：别的用户的（sudo）。
            None if in_session(pid) => ours.push(Proc {
                pid,
                parent: 0,
                start: u64::MAX,
                name: process_name(pid).unwrap_or_else(|| "别的用户的程序".into()),
                helper: false,
            }),
            None => {}
        }
    }
    let below = |pid: u32| {
        let mut at = pid;
        (0..64).any(|_| {
            let hit = at == root;
            at = known.get(&at).map_or(0, |r: &Raw| r.proc.parent);
            hit
        })
    };
    for r in known.values() {
        let pid = r.proc.pid;
        let tagged = || {
            r.mine
                && berth_pty::pty::process_has_env(pid, &mark)
                && !berth_pty::pty::process_has_env(pid, "BERTH_DETACHED=1")
        };
        if in_session(pid) || below(pid) || tagged() {
            let helper = in_session(pid) && piped_stdin(pid)
                || berth_pty::pty::process_has_arg(pid, "fsmonitor--daemon");
            ours.push(Proc {
                helper,
                ..r.proc.clone()
            });
        }
    }
    Some(Family { leader, all: ours })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn family(_root: u32, _id: &str) -> Option<Family> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn terminal_leader(_pid: u32) -> Option<u32> {
    None
}

/// 调起这个 hook（`pid`）的 agent：它祖先里第一个有终端的，所在终端的前台进程组组长——得也是祖先。
/// Claude Code 跑 hook 时不给终端，所以不能只看 hook 自己。
pub fn agent_leader(pid: u32) -> Option<u32> {
    let mut at = pid;
    let mut leader = None;
    for _ in 0..64 {
        leader = leader.or_else(|| terminal_leader(at));
        if leader == Some(at) {
            return leader;
        }
        at = parent_pid(at).filter(|p| *p > 1)?;
    }
    None
}

impl Family {
    /// `pid` 是 agent 或它的子孙：监听的端口（Claude Code 自己、MCP 服务的）随会话一起回来，不算数。
    pub fn is_agents(&self, pid: u32) -> bool {
        let find = |pid: u32| self.all.iter().find(|p| p.pid == pid);
        std::iter::successors(find(pid), |p| find(p.parent))
            .take(64)
            .any(|p| p.pid == self.leader)
    }

    /// 除了 `agent` 自己一家，结束它们时还会带上谁：给出名字。
    pub fn stranger(&self, agent: u32) -> Option<&str> {
        let find = |pid: u32| self.all.iter().find(|p| p.pid == pid);
        let Some(me) = find(agent) else {
            return Some("看不到 agent");
        };
        // 从 `pid` 往上，到顶为止（自己在内）。
        let chain = |pid: u32| {
            std::iter::successors(find(pid), |p| find(p.parent).filter(|q| q.pid != p.pid)).take(64)
        };
        let fine = |p: &Proc| {
            if chain(agent).any(|a| a.pid == p.pid) {
                return true;
            }
            if chain(p.pid).any(|a| a.pid == agent) {
                // 自己、或上面哪一层是它的帮手。`caffeinate`：Claude Code 干活时防止系统睡眠的。
                let helper = |a: &Proc| a.helper;
                return p.name == "caffeinate"
                    || chain(p.pid).take_while(|a| a.pid != agent).any(helper);
            }
            // shell 自己的帮手（提示符的后台进程）。
            p.start < me.start
                && (crate::daemon::is_shell(&p.name) || p.name.starts_with("gitstatusd"))
        };
        self.all.iter().find(|p| !fine(p)).map(|p| p.name.as_str())
    }
}

#[cfg(test)]
mod family_tests {
    use super::*;

    #[test]
    fn only_the_agent_and_its_own_helpers_may_go() {
        const S: u64 = 1_000_000;
        let p = |pid, parent, start, name: &str| Proc {
            pid,
            parent,
            start,
            name: name.into(),
            helper: false,
        };
        let with = |extra: Option<Proc>| {
            let mut all = vec![
                p(10, 1, 0, "zsh"),
                p(11, 10, S, "zsh"),
                p(12, 1, S, "gitstatusd-darwi"),
                p(20, 10, 100 * S, "claude"),
                // MCP 服务和它自己起的；干活时起的 caffeinate。
                Proc {
                    helper: true,
                    ..p(21, 20, 109 * S, "npx")
                },
                p(22, 21, 130 * S, "node"),
                p(23, 20, 900 * S, "caffeinate"),
            ];
            all.extend(extra);
            let f = Family { leader: 20, all };
            assert!(f.is_agents(20) && f.is_agents(22) && !f.is_agents(10));
            f.stranger(20).map(String::from)
        };
        assert_eq!(with(None), None);
        for bad in [
            p(30, 10, 50 * S, "vim"),
            p(31, 1, 200 * S, "cargo"),
            p(32, 20, 101 * S, "vim"),
            p(33, 10, 200 * S, "zsh"),
            p(34, 0, u64::MAX, "别的用户的程序"),
        ] {
            assert_eq!(with(Some(bad.clone())), Some(bad.name));
        }
    }
}
