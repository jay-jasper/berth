//! 单实例锁：进程被杀时由系统释放，不会留下需要人工清理的锁。

use std::fs::{File, OpenOptions, TryLockError};

use crate::server::DaemonError;
use berth_client::paths::Paths;

pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    pub fn acquire(paths: &Paths) -> Result<InstanceLock, DaemonError> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(paths.lock_file())?;
        match file.try_lock() {
            Ok(()) => Ok(InstanceLock { _file: file }),
            Err(TryLockError::WouldBlock) => Err(DaemonError::AlreadyRunning),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}
