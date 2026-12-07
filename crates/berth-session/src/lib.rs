//! 一个 pane 的终端会话（不含界面）：term-core 的终端 + 到 `berth-pty` 持有进程的连接。
//! S1 的 daemon 直接复用它。

pub mod gate;
pub mod latency;

pub mod locate;
pub mod session;
