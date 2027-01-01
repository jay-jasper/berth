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

/// 找供应商：目录里的，或者配置里 `[[ai.custom]]` 自己加的（OpenAI 兼容，key 只认钥匙串）。
pub fn find_with(id: &str, custom: &[crate::config::CustomProvider]) -> Option<&'static Provider> {
    if let Some(p) = find(id) {
        return Some(p);
    }
    let c = custom.iter().find(|c| c.id == id)?;
    // shortcut: 自定义供应商一个进程里只建一两次，泄漏这点内存换 &'static；数量多了再换成 Cow。
    let leak = |s: &str| -> &'static str { Box::leak(s.to_string().into_boxed_str()) };
    Some(Box::leak(Box::new(Provider {
        id: leak(&c.id),
        name: leak(&c.name),
        class: Class::Api,
        exe: &[],
        aliases: &[],
        version_args: &[],
        acp: None,
        wire: Some(Wire::OpenAi),
        base_url: leak(&c.base_url),
        env: &[],
        local: false,
        login_hint: "",
        docs: "",
        tile: (0x6b7280, c.name.chars().next().unwrap_or('?')),
    })))
}

/// 这台机器的配置里自己加的供应商。
pub fn local_custom() -> Vec<crate::config::CustomProvider> {
    crate::config::default_path()
        .and_then(|p| crate::config::load(&p).0)
        .map(|c| c.ai_custom)
        .unwrap_or_default()
}

#[cfg(test)]
mod find_tests {
    use super::*;

    #[test]
    fn custom_providers_are_found_as_openai_compatible() {
        let custom = [crate::config::CustomProvider {
            id: "mine".into(),
            name: "Mine".into(),
            base_url: "http://10.0.0.2:8000/v1".into(),
        }];
        let p = find_with("mine", &custom).unwrap();
        assert_eq!(p.wire, Some(Wire::OpenAi));
        assert_eq!(p.base_url, "http://10.0.0.2:8000/v1");
        assert!(find_with("openai", &custom).is_some());
        assert!(find_with("nope", &custom).is_none());
    }
}
