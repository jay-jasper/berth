//! `berth feed ls|answer`：列出与回答 agent 的权限、计划、提问请求（S2b 计划 2）。

use berth_client::paths::Paths;
use berth_i18n::tr;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{AnswerFeed, FeedAnswer, FeedDecision, FeedKind, FeedRequest};

use crate::cli::FeedCmd;
use crate::commands::{Fail, connect, reply};

fn kind_name(r: &FeedRequest) -> &'static str {
    match FeedKind::try_from(r.kind).unwrap_or(FeedKind::Unspecified) {
        FeedKind::Permission | FeedKind::Unspecified => "permission",
        FeedKind::Plan => "plan",
        FeedKind::Question => "question",
    }
}

fn kind_text(r: &FeedRequest) -> &'static str {
    match FeedKind::try_from(r.kind).unwrap_or(FeedKind::Unspecified) {
        FeedKind::Permission | FeedKind::Unspecified => tr!("权限"),
        FeedKind::Plan => tr!("计划"),
        FeedKind::Question => tr!("提问"),
    }
}

fn request_json(r: &FeedRequest) -> serde_json::Value {
    let questions: Vec<serde_json::Value> = r
        .questions
        .iter()
        .map(|q| {
            serde_json::json!({
                "question": q.question, "header": q.header, "multi": q.multi,
                "options": q.options.iter().map(|o| o.label.clone()).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::json!({
        "id": r.id, "pane": r.pane, "agent": r.agent, "kind": kind_name(r), "tool": r.tool,
        "summary": r.summary, "questions": questions, "can_always": r.can_always,
    })
}

/// `'问题=选项[,选项…]'`；问题文本里可以有 `=`，以最后一个 `=` 分隔。
fn parse_answer(s: &str) -> Result<FeedAnswer, Fail> {
    let (q, labels) = s
        .rsplit_once('=')
        .ok_or_else(|| Fail::usage(tr!("--answer 要写成 '问题=选项'：{s}", s = s)))?;
    Ok(FeedAnswer {
        question: q.to_string(),
        labels: labels.split(',').map(|l| l.trim().to_string()).collect(),
    })
}

pub fn run(action: FeedCmd, paths: &Paths) -> Result<(), Fail> {
    let mut c = connect(paths)?;
    match action {
        FeedCmd::Ls { json } => {
            let reqs = &c.snapshot().feed;
            if json {
                let list: Vec<serde_json::Value> = reqs.iter().map(request_json).collect();
                crate::json::emit(serde_json::json!({ "requests": list }));
            } else {
                for r in reqs {
                    let pane: String = r.pane.chars().take(6).collect();
                    let summary: String = r.summary.chars().take(60).collect();
                    println!("{}  {pane}  {}  {summary}", r.id, kind_text(r));
                }
            }
        }
        FeedCmd::Answer {
            id,
            decision,
            message,
            answers,
        } => {
            let decision = match decision.as_str() {
                "allow" | "approve" => FeedDecision::Allow,
                "always" => FeedDecision::AllowAlways,
                "deny" | "reject" => FeedDecision::Deny,
                other => {
                    return Err(Fail::usage(tr!(
                        "不认识的回答：{other}（allow、always、deny）",
                        other = other
                    )));
                }
            };
            let answers = answers
                .iter()
                .map(|a| parse_answer(a))
                .collect::<Result<Vec<_>, _>>()?;
            reply(c.command(Command::AnswerFeed(AnswerFeed {
                id,
                decision: decision as i32,
                answers,
                message: message.unwrap_or_default(),
            }))?)?;
        }
    }
    Ok(())
}
