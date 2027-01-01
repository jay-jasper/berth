//! AI 供应商（设置里的 AI 页、`berth ai`、内置 API agent 共用）：目录、检测、key。

mod catalog;
mod detect;
pub mod keys;

pub use catalog::{Class, Provider, Wire, find, of_argv, providers};
pub use detect::{AgentStatus, detect_agents};
