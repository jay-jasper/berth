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

    #[cfg(windows)]
    #[test]
    fn parent_of_self_is_known() {
        assert!(parent_pid(std::process::id()).is_some());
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
