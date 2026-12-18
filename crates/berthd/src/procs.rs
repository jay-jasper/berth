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
/// shortcut: 只在 daemon 起来时查一次，用户开了 linger 后要等 daemon 重启提示才消失。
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
        "这台机器的 systemd 没给你开 linger：退出全部登录后 Berth 与 pane 会被清掉。可以运行 `loginctl enable-linger`".to_string()
    })
}

#[cfg(not(target_os = "linux"))]
pub fn linger_warning() -> Option<String> {
    None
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

#[cfg(test)]
mod tests {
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
