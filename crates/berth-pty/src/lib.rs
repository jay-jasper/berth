//! berth-pty：每个 pane 一个的 PTY 持有进程（ADR-0009）。不含解析器，不引入异步运行时。

pub mod client;
pub mod cmdline;
pub mod holder;
pub mod protocol;
pub mod pty;
pub mod socket;
pub mod spawn;
#[cfg(unix)]
mod sys;
