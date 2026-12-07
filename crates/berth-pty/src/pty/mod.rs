//! 按平台导出 `Pty`。各平台实现提供相同的方法集（见计划 Task 6 的 Interfaces）。

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::Pty;

pub mod winspawn;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{ConptySource, Pty, conpty_source};
