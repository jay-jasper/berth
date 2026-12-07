//! Unix 上 fork 之后、exec 之前要做的清理。这里的 `*_in_child` 函数只调用 async-signal-safe 的
//! 系统调用，不分配内存。

use std::os::fd::RawFd;

/// 当前进程里除标准输入、输出、错误之外已打开的描述符。在 fork 之前调用。
pub(crate) fn inherited_fds() -> Vec<RawFd> {
    let Ok(dir) = std::fs::read_dir("/dev/fd") else {
        return Vec::new();
    };
    dir.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<RawFd>().ok())
        .filter(|fd| *fd > 2)
        .collect()
}

/// 把这些描述符标成 close-on-exec，子进程 exec 之后只剩标准输入、输出、错误。
/// 不直接关闭：std 用一个 close-on-exec 的管道向父进程报告 exec 失败，它也在这些描述符里。
pub(crate) fn mark_cloexec_in_child(fds: &[RawFd]) {
    for &fd in fds {
        // SAFETY: fcntl(F_SETFD) 不解引用任何指针；描述符无效时只返回 EBADF。
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
}

/// 把所有信号恢复为默认处置并清空信号掩码：被忽略的信号和信号掩码都会穿过 exec，
/// 启动我们的进程如果忽略了 SIGINT（比如被 `nohup` 或脚本里的 `&` 启动），pane 里的 Ctrl-C 就会失效。
pub(crate) fn reset_signals_in_child() {
    // SAFETY: signal 与 sigprocmask 是 async-signal-safe 的；对不存在或不可更改的信号号
    //（SIGKILL、SIGSTOP、平台未使用的号码）调用只会返回错误。sigset_t 是纯数据，全零即空集的合法起点。
    unsafe {
        for sig in 1..=64 {
            libc::signal(sig, libc::SIG_DFL);
        }
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
    }
}
