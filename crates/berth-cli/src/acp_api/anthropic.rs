//! Claude（Anthropic 官方 Rust SDK，beta Messages API）：流式、自适应思考（摘要）、拒答时服务端换模型、
//! 提示缓存、长对话压缩。对话只追加、不改写（思考块原样回传）。

use anthropic::Client;
use anthropic::types::beta::messages::{
    BetaCacheControl, BetaCacheControlEphemeral, BetaContentBlock, BetaContentBlockDelta,
    BetaContextManagementConfig, BetaContextManagementConfigEdit, BetaFallbacksParam,
    BetaMessageParam, BetaMessageStreamEvent, BetaStopReason, BetaThinkingConfigAdaptive,
    BetaThinkingDisplayMode, BetaTool, BetaToolInputSchema, BetaToolResultBlockParam,
    MessageCreateParams,
};
use serde_json::Value;

use super::{Cancel, Step, Stop, ToolCall, ToolResult, Wire, say, think, tool_specs};

pub(super) struct Model {
    client: Option<Client>,
    model: String,
    effort: String,
    system: String,
    pub(super) history: Vec<BetaMessageParam>,
}

impl Model {
    pub(super) fn new(
        client: Option<Client>,
        model: String,
        effort: String,
        system: String,
    ) -> Model {
        Model {
            client,
            model,
            effort,
            system,
            history: Vec::new(),
        }
    }

    pub(super) fn push_user(&mut self, text: String) {
        self.history.push(BetaMessageParam::user(text));
    }

    pub(super) fn push_results(&mut self, results: Vec<ToolResult>) {
        let blocks: Vec<BetaToolResultBlockParam> = results
            .into_iter()
            .map(|r| {
                BetaToolResultBlockParam::new(&r.id)
                    .content(r.text)
                    .is_error(r.is_error)
            })
            .collect();
        self.history.push(BetaMessageParam::user(blocks));
    }

    /// 问一次模型（流式，边收边把话和想法发给客户端）。流中取消：`None`。
    pub(super) async fn step(
        &mut self,
        wire: &Wire,
        sid: &str,
        cancel: &Cancel,
    ) -> Result<Option<Step>, String> {
        let client = self.client.as_ref().ok_or_else(no_credentials)?;
        let mut params = MessageCreateParams::new(self.model.clone(), self.history.clone(), 64000)
            .system(self.system.clone())
            .thinking(
                BetaThinkingConfigAdaptive::new().display(BetaThinkingDisplayMode::Summarized),
            )
            .add_beta("server-side-fallback-2026-07-01")
            .fallbacks(BetaFallbacksParam::Default)
            // 提示缓存：对话只追加，前面的每次都能读缓存。
            .cache_control(BetaCacheControl::Ephemeral(BetaCacheControlEphemeral::new()))
            // 聊得很长：服务端把早先的压缩成摘要（摘要块照样追加回对话，不显示给用户）。
            .add_beta("compact-2026-01-12")
            .context_management(
                BetaContextManagementConfig::new()
                    .add_edit(BetaContextManagementConfigEdit::compact_20260112()),
            );
        params = apply_effort(params, &self.effort);
        for tool in tools() {
            params = params.add_tool(tool);
        }
        let mut stream = client
            .beta()
            .messages()
            .create_stream(params)
            .accumulate()
            .await
            .map_err(|e| api_error(&e.to_string()))?;
        while let Some(event) = stream
            .try_next()
            .await
            .map_err(|e| api_error(&e.to_string()))?
        {
            if cancel.is_set() {
                return Ok(None);
            }
            if let Some(t) = event.text_delta() {
                say(wire, sid, t);
            } else if let BetaMessageStreamEvent::ContentBlockDelta(d) = &event
                && let BetaContentBlockDelta::Thinking(th) = &d.delta
            {
                think(wire, sid, &th.thinking);
            }
        }
        let mut message = stream
            .final_message()
            .await
            .map_err(|e| api_error(&e.to_string()))?;
        let usage = (
            message.usage.input_tokens,
            message.usage.cache_read_input_tokens.unwrap_or(0),
            message.usage.output_tokens,
        );
        // API 不收空的文字块。
        message
            .content
            .retain(|b| !matches!(b, BetaContentBlock::Text(t) if t.text.is_empty()));
        let stop = match &message.stop_reason {
            Some(BetaStopReason::ToolUse) => Stop::ToolUse,
            Some(BetaStopReason::PauseTurn) => Stop::Pause,
            Some(BetaStopReason::EndTurn) | None => Stop::End,
            Some(BetaStopReason::MaxTokens) => Stop::MaxTokens,
            Some(BetaStopReason::Refusal) => Stop::Refusal,
            Some(other) => Stop::Other(format!("{other:?}")),
        };
        let calls = message
            .tool_uses()
            .map(|c| ToolCall {
                id: c.id.clone(),
                name: c.name.clone(),
                input: c.parse_input::<Value>().map_err(|e| e.to_string()),
            })
            .collect();
        self.history.push(message.into());
        Ok(Some(Step { stop, calls, usage }))
    }
}

/// 工具定义（同一套 JSON Schema），每个都流式输入。
fn tools() -> Vec<BetaTool> {
    tool_specs()
        .into_iter()
        .map(|(name, desc, schema)| {
            BetaTool::new(
                name,
                BetaToolInputSchema::try_from(schema).expect("valid schema"),
            )
            .description(desc)
            .eager_input_streaming(true)
        })
        .collect()
}

fn apply_effort(params: MessageCreateParams, effort: &str) -> MessageCreateParams {
    use anthropic::types::beta::messages::{BetaEffortLevel, BetaOutputConfig};
    let level = match effort {
        "low" => BetaEffortLevel::Low,
        "high" => BetaEffortLevel::High,
        "xhigh" => BetaEffortLevel::XHigh,
        "max" => BetaEffortLevel::Max,
        _ => BetaEffortLevel::Medium,
    };
    params.output_config(BetaOutputConfig::new().effort(level))
}

pub(super) fn no_credentials() -> String {
    berth_i18n::tr!(
        "没有 Claude 凭证：在终端里运行 ant auth login（浏览器登录），或者给 daemon 设 ANTHROPIC_API_KEY，然后重开这个 Chat"
    )
    .to_string()
}

/// API 出错：说人话。
pub(crate) fn api_error(e: &str) -> String {
    let lower = e.to_lowercase();
    if lower.contains("credit balance") {
        berth_i18n::tr!("Claude API 额度不足：在 Console 的 Billing 里充值").to_string()
    } else if lower.contains("no credential")
        || lower.contains("authentication")
        || lower.contains("invalid_grant")
    {
        no_credentials()
    } else if lower.contains("rate_limit") || lower.contains("rate limit") {
        berth_i18n::tr!("Claude API 限流了，过一会儿再试").to_string()
    } else {
        format!("Claude API: {e}")
    }
}
