//! berthd：Berth 的 daemon（S1）。单写者状态机 + 每 pane 一个持有进程（ADR-0008、0009）。

pub mod client;
mod daemon;
pub mod holder_exe;
pub mod ids;
pub mod lock;
pub mod pane;
pub mod paths;
pub mod recover;
pub mod screen;
pub mod server;
pub mod state;
pub mod store;
