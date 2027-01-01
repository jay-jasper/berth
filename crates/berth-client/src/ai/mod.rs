//! AI 供应商（设置里的 AI 页、`berth ai`、内置 API agent 共用）：目录、检测、key。

mod catalog;
mod detect;
pub mod keys;

pub use catalog::{Class, Provider, Wire, find, of_argv, providers};
pub use detect::{AgentStatus, detect_agents};

/// 问 daemon（它那台机器上的）供应商状态、模型、测试、存删 key。返回 `berth ai` 给的 JSON。
pub fn request(
    c: &mut crate::client::Client,
    req: term_proto::msg::AiRequest,
) -> Result<serde_json::Value, String> {
    use term_proto::msg::{request, response};
    match c
        .request(request::Req::Ai(req), std::time::Duration::from_secs(30))
        .map_err(|e| e.to_string())?
    {
        response::Resp::Ai(r) if r.error.is_empty() => {
            serde_json::from_str(&r.json).map_err(|e| e.to_string())
        }
        response::Resp::Ai(r) => Err(r.error),
        _ => Err("unexpected response".into()),
    }
}
