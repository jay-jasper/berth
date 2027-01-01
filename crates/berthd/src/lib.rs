//! berthd：Berth 的 daemon（S1）。单写者状态机 + 每 pane 一个持有进程（ADR-0008、0009）。

pub mod acp;
pub mod agent;
mod ai;
pub mod approvals;
pub mod attached;
pub mod browser;
pub mod checkpoint;
mod command_dispatch;
mod complete;
mod daemon;
pub mod feed;
mod gitwork;
pub mod holder_exe;
pub mod images;
pub mod inbox;
mod layouts;
pub mod lock;
#[cfg(unix)]
mod logrotate;
mod naming;
mod notifycmd;
pub mod pane;
pub mod ports;
pub mod procs;
mod prompting;
mod prs;
pub mod recover;
pub mod redact;
pub mod repoconf;
mod request_dispatch;
pub mod review;
mod reviewops;
mod runcmd;
pub mod screen;
pub mod screen_rules;
pub mod server;
mod shell_history;
pub mod shims;
mod sleep;
pub mod state;
mod stats;
pub mod store;
mod tabcmds;
pub(crate) mod tasks;
pub mod turns;
pub(crate) mod webctl;
pub mod workspaces;
mod worktrees;

// 客户端代码在 berth-client（S1b 计划 3）；旧路径保留。
pub use berth_client::{client, ids, paths};
