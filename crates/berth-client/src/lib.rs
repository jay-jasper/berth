//! 连接 berthd 的客户端代码（S1b 计划 3）：CLI 与 Berth 窗口共用，不依赖 daemon 本体
//!（不链接 SQLite 与 tokio）。

pub mod agent_cmd;
pub mod ai;
pub mod ci;
pub mod client;
pub mod commands;
pub mod config;
pub mod crash;
pub mod hosts;
pub mod ids;
pub mod issue;
pub mod launch;
pub mod paths;
pub mod pipe;
pub mod prompts;
pub mod tries;
pub mod update;
pub mod update_install;
pub mod update_manifest;
