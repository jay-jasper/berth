//! `berth agent explain`（S5d 计划 3）：状态环为什么是现在这样。

use std::time::Duration;

use berth_client::paths::Paths;
use term_proto::msg::{
    AgentBlockedKind, AgentState, ExplainReply, ExplainRequest, StatusSource, request, response,
};

use crate::cli::AgentCmd;
use crate::commands::{Fail, connect};

pub fn run(action: AgentCmd, paths: &Paths) -> Result<(), Fail> {
    let AgentCmd::Explain { pane, json } = action;
    let Some(pane) = crate::diff::pane_or_env(pane) else {
        return Err(Fail::usage(
            "要写明是哪个 pane（或在 Berth 的 pane 里运行）",
        ));
    };
    let req = request::Req::Explain(ExplainRequest { pane });
    let response::Resp::Explain(e) = connect(paths)?.request(req, Duration::from_secs(10))? else {
        return Err(Fail::new("意外的响应"));
    };
    if json {
        println!("{}", to_json(&e));
    } else {
        print!("{}", to_text(&e));
    }
    Ok(())
}

fn state(e: &ExplainReply) -> String {
    let state = AgentState::try_from(e.state).unwrap_or(AgentState::None);
    format!("{state:?}").to_lowercase()
}

/// 在等什么；没有在等是 None。
fn kind(e: &ExplainReply) -> Option<String> {
    let kind = AgentBlockedKind::try_from(e.kind).ok()?;
    (kind != AgentBlockedKind::Unspecified).then(|| format!("{kind:?}").to_lowercase())
}

fn source(e: &ExplainReply) -> &'static str {
    match StatusSource::try_from(e.source) {
        Ok(StatusSource::Hook) => "hook",
        Ok(StatusSource::Osc7501) => "osc7501",
        Ok(StatusSource::Osc9) => "osc9",
        _ => "none",
    }
}

fn to_json(e: &ExplainReply) -> serde_json::Value {
    let heard: Vec<_> = e
        .heard
        .iter()
        .map(|h| serde_json::json!({ "source": h.source, "what": h.what, "ms_ago": h.ms_ago }))
        .collect();
    serde_json::json!({
        "pane": e.pane,
        "state": state(e),
        "kind": kind(e),
        "source": source(e),
        "rule": e.rule,
        "why": e.why,
        "decided_ms_ago": e.decided_ms_ago,
        "heard": heard,
        "waiting": e.waiting,
        "recheck_ms": e.recheck_ms,
        "foreground": e.foreground,
        "bracketed_paste": e.bracketed_paste,
        "can_send": e.refusal.is_empty(),
        "refusal": e.refusal,
    })
}

fn secs(ms: u64) -> String {
    match ms / 1000 {
        s if s < 120 => format!("{s} 秒"),
        s if s < 7200 => format!("{} 分钟", s / 60),
        s => format!("{} 小时", s / 3600),
    }
}

fn to_text(e: &ExplainReply) -> String {
    let kind = kind(e).map_or(String::new(), |k| format!("（{k}）"));
    let mut out = format!("状态：{}{kind}", state(e));
    if !e.rule.is_empty() {
        out += &format!("，来自 {}，{}前定的", source(e), secs(e.decided_ms_ago));
    }
    out += &format!("\n为什么：{}\n最后的信号：\n", e.why);
    for name in ["hook", "osc7501", "osc9"] {
        match e.heard.iter().find(|h| h.source == name) {
            Some(h) => out += &format!("  {name:<8} {}（{}前）\n", h.what, secs(h.ms_ago)),
            None => out += &format!("  {name:<8} 没有\n"),
        }
    }
    if e.waiting > 0 {
        out += &format!("等用户回答的工具调用：{}\n", e.waiting);
    }
    if let Some(ms) = e.recheck_ms {
        out += &format!("{}后会再看一次\n", secs(ms));
    }
    let front = if e.foreground.is_empty() {
        "不知道"
    } else {
        &e.foreground
    };
    let paste = if e.bracketed_paste { "开" } else { "关" };
    out += &format!("前台进程：{front}；括号粘贴：{paste}\n");
    match e.refusal.as_str() {
        "" => out += "能不能往里发文字：能\n",
        why => out += &format!("能不能往里发文字：不能，{why}\n"),
    }
    out
}
