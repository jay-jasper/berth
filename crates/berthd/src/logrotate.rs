//! daemon 日志的运行时轮换：拉起时（`berth-client::launch`）只轮换一次，长时间运行的 daemon 日志会一直涨。
//! 每小时看一次：标准错误正写着的就是日志文件、又超过 10 MiB 时，改名成 `.log.1`，换一个新文件接着写。

use std::path::Path;

/// 超过多大轮换（和拉起时的一样）。
pub const ROTATE_BYTES: u64 = 10 * 1024 * 1024;

/// 该不该轮换：标准错误（`fd`）和日志文件是同一个文件（设备号、inode 都一样）、又超过上限。
/// 前台运行（测试、`--foreground`）时标准错误是终端，不动。
pub fn should_rotate(fd: Option<(u64, u64)>, file: Option<(u64, u64)>, size: u64) -> bool {
    fd.is_some() && fd == file && size > ROTATE_BYTES
}

/// 看一次，该轮换就轮换。只在 Unix 上做（Windows 的 daemon 日志由拉起时轮换）。
#[cfg(unix)]
pub fn maybe_rotate(log: &Path) {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::metadata(log) else {
        return;
    };
    // SAFETY: fstat 只读标准错误的元数据。
    let fd = unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        (libc::fstat(2, &mut st) == 0).then_some((st.st_dev as u64, st.st_ino as u64))
    };
    if !should_rotate(fd, Some((meta.dev(), meta.ino())), meta.len()) {
        return;
    }
    if std::fs::rename(log, log.with_extension("log.1")).is_err() {
        return;
    }
    let Ok(new) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
    else {
        return;
    };
    // SAFETY: dup2 把新文件换到标准输出、标准错误上；旧的描述符随之关闭。
    unsafe {
        libc::dup2(new.as_raw_fd(), 1);
        libc::dup2(new.as_raw_fd(), 2);
    }
    log::info!("log rotated");
}

#[cfg(not(unix))]
pub fn maybe_rotate(_log: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_only_its_own_big_log() {
        let big = ROTATE_BYTES + 1;
        assert!(should_rotate(Some((1, 7)), Some((1, 7)), big));
        assert!(!should_rotate(Some((1, 7)), Some((1, 7)), ROTATE_BYTES));
        assert!(
            !should_rotate(Some((1, 8)), Some((1, 7)), big),
            "stderr is a terminal"
        );
        assert!(!should_rotate(None, None, big));
    }
}
