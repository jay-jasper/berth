//! 按平台导出 `Pty`。各平台实现提供相同的方法集（见计划 Task 6 的 Interfaces）。

#[cfg(unix)]
mod unix;
#[cfg(target_os = "linux")]
pub use unix::become_subreaper;
#[cfg(unix)]
pub use unix::{Pty, process_has_tag};

/// pane 根进程环境里的标签变量（Unix 上 `kill_tree` 按它找另立会话的后代）。持有进程与 daemon
/// 自己不能带着它：启动它们时去掉，否则外层 pane 关闭时会连带结束它们。
pub const TAG_VAR: &str = "BERTH_HOLDER";

pub mod winspawn;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{ConptySource, Pty, conpty_source};
