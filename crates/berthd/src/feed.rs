//! Feed（S2 规格 5.6）：把 Claude Code 的权限、计划、提问 hook 载荷解析成请求，按回答生成
//! Claude Code 认的 hook 输出，以及挂起表。纯逻辑；daemon 负责连接、超时与状态补丁。

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Map, Value, json};
use term_proto::msg::{FeedAnswer, FeedDecision, FeedKind, FeedOption, FeedQuestion, FeedRequest};

use crate::inbox::sanitize;

/// 没人回答就交还给 agent 自己的提示。
pub const FEED_TIMEOUT: Duration = Duration::from_secs(120);
/// 显示用文字的长度上限（字符）。
pub const TEXT_MAX: usize = 2048;

fn deny_text() -> &'static str {
    berth_i18n::tr!("用户在 Berth 里拒绝了")
}
fn reject_plan_text() -> &'static str {
    berth_i18n::tr!("用户在 Berth 里驳回了计划")
}

/// 解析好的请求（`tool_input` 原样保留，写回 Claude 用）。
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub event: String,
    pub kind: FeedKind,
    pub tool: String,
    /// 原始的工具名（与 `PostToolUse` 比对用）。
    pub tool_name: String,
    pub summary: String,
    pub questions: Vec<FeedQuestion>,
    pub tool_input: Value,
    /// `permission_suggestions` 里第一个允许类的建议（「总是允许」用）。
    pub suggestion: Option<Value>,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// 权限请求的摘要：工具名加命令 / 文件 / 地址。
fn permission_summary(tool: &str, input: &Value) -> String {
    let detail = ["command", "file_path", "path", "url", "pattern"]
        .iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str));
    match detail {
        Some(d) => format!("{tool}: {d}"),
        None => tool.to_string(),
    }
}

fn questions(input: &Value) -> Vec<FeedQuestion> {
    input
        .get("questions")
        .and_then(Value::as_array)
        .map(|qs| {
            qs.iter()
                .map(|q| FeedQuestion {
                    question: sanitize(&text(q, "question"), TEXT_MAX),
                    header: sanitize(&text(q, "header"), TEXT_MAX),
                    options: q
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|os| {
                            os.iter()
                                .map(|o| FeedOption {
                                    label: sanitize(&text(o, "label"), TEXT_MAX),
                                    description: sanitize(&text(o, "description"), TEXT_MAX),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    multi: q
                        .get("multiSelect")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 只认权限（`PermissionRequest`，计划 / 提问工具除外）与计划 / 提问（`PreToolUse`）。
pub fn parse(event: &str, payload: &str) -> Option<Parsed> {
    let v: Value = serde_json::from_str(payload).ok()?;
    let tool = v.get("tool_name").and_then(Value::as_str)?.to_string();
    let input = v
        .get("tool_input")
        .cloned()
        .unwrap_or(Value::Object(Map::new()));
    let (kind, summary, qs) = match (event, tool.as_str()) {
        ("PermissionRequest", "ExitPlanMode" | "AskUserQuestion") => return None,
        ("PermissionRequest", _) => (
            FeedKind::Permission,
            permission_summary(&tool, &input),
            Vec::new(),
        ),
        ("PreToolUse", "ExitPlanMode") => (FeedKind::Plan, text(&input, "plan"), Vec::new()),
        ("PreToolUse", "AskUserQuestion") => {
            let qs = questions(&input);
            let first = qs.first().map(|q| q.question.clone()).unwrap_or_default();
            (FeedKind::Question, first, qs)
        }
        _ => return None,
    };
    let suggestion = v
        .get("permission_suggestions")
        .and_then(Value::as_array)
        .and_then(|s| {
            s.iter()
                .find(|x| x.get("behavior").and_then(Value::as_str) == Some("allow"))
        })
        .cloned();
    Some(Parsed {
        event: event.to_string(),
        kind,
        tool: sanitize(&tool, TEXT_MAX),
        tool_name: tool.clone(),
        summary: sanitize(&summary, TEXT_MAX),
        questions: qs,
        tool_input: input,
        suggestion,
    })
}

fn wrap(event: &str, inner: Map<String, Value>) -> String {
    let mut h = Map::new();
    h.insert("hookEventName".into(), json!(event));
    h.extend(inner);
    json!({ "hookSpecificOutput": h }).to_string()
}

/// 提问的回答：只收请求里有的问题与选项；问题文本 → label（多选用 ", " 连接）。
/// 回答用的是显示出来的（清洗过的）问题与选项；写回 Claude 的要换成 `tool_input` 里的原文。
fn answer_map(p: &Parsed, answers: &[FeedAnswer]) -> Map<String, Value> {
    let raw_qs = p.tool_input.get("questions").and_then(Value::as_array);
    let raw = |i: usize| raw_qs.and_then(|qs| qs.get(i));
    let mut out = BTreeMap::new();
    for a in answers {
        let Some(i) = p.questions.iter().position(|q| q.question == a.question) else {
            continue;
        };
        let q = &p.questions[i];
        let Some(question) = raw(i)
            .and_then(|r| r.get("question"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if out.contains_key(question) {
            continue;
        }
        let raw_opts = raw(i)
            .and_then(|r| r.get("options"))
            .and_then(Value::as_array);
        let labels: Vec<&str> = a
            .labels
            .iter()
            .filter_map(|l| q.options.iter().position(|o| &o.label == l))
            .filter_map(|j| {
                raw_opts
                    .and_then(|os| os.get(j))
                    .and_then(|o| o.get("label"))
                    .and_then(Value::as_str)
            })
            .take(if q.multi { usize::MAX } else { 1 })
            .collect();
        if !labels.is_empty() {
            out.insert(question.to_string(), json!(labels.join(", ")));
        }
    }
    out.into_iter().collect()
}

impl Parsed {
    /// 卡片能不能答：提问只有一个单选、有选项的问题时能（审查 I4：答不了就别挡住 agent 自己的界面）。
    pub fn card_can_answer(&self) -> bool {
        self.kind != FeedKind::Question
            || (self.questions.len() == 1
                && !self.questions[0].multi
                && !self.questions[0].options.is_empty())
    }
}

/// 按回答生成 Claude Code 的 hook 输出（一行 JSON）。
pub fn output(p: &Parsed, decision: FeedDecision, answers: &[FeedAnswer], message: &str) -> String {
    let allow = matches!(decision, FeedDecision::Allow | FeedDecision::AllowAlways);
    match p.kind {
        FeedKind::Permission | FeedKind::Unspecified => {
            let mut d = Map::new();
            if allow {
                d.insert("behavior".into(), json!("allow"));
                if decision == FeedDecision::AllowAlways
                    && let Some(s) = &p.suggestion
                {
                    d.insert("updatedPermissions".into(), json!([s]));
                }
            } else {
                d.insert("behavior".into(), json!("deny"));
                let m = if message.is_empty() {
                    deny_text()
                } else {
                    message
                };
                d.insert("message".into(), json!(m));
            }
            let mut inner = Map::new();
            inner.insert("decision".into(), Value::Object(d));
            wrap("PermissionRequest", inner)
        }
        FeedKind::Plan | FeedKind::Question => {
            let mut updated = p.tool_input.clone();
            let mut allow = allow;
            if p.kind == FeedKind::Question && allow {
                let map = answer_map(p, answers);
                if map.is_empty() {
                    allow = false;
                } else if let Some(obj) = updated.as_object_mut() {
                    obj.insert("answers".into(), Value::Object(map));
                }
            }
            let mut inner = Map::new();
            if allow {
                inner.insert("permissionDecision".into(), json!("allow"));
                inner.insert("updatedInput".into(), updated);
            } else {
                let default = if p.kind == FeedKind::Plan {
                    reject_plan_text()
                } else {
                    deny_text()
                };
                let m = if message.is_empty() { default } else { message };
                inner.insert("permissionDecision".into(), json!("deny"));
                inner.insert("permissionDecisionReason".into(), json!(m));
            }
            wrap("PreToolUse", inner)
        }
    }
}

/// 一个挂起的请求：回答时 ack 给 `conn` 的 `cmd_id`。
#[derive(Clone, Debug)]
pub struct Pending {
    pub id: u64,
    pub conn: u64,
    pub cmd_id: u64,
    pub pane: String,
    pub request: FeedRequest,
    pub parsed: Parsed,
}

#[derive(Debug, Default)]
pub struct Feeds {
    pending: BTreeMap<u64, Pending>,
    next_id: u64,
}

impl Feeds {
    pub fn open(
        &mut self,
        conn: u64,
        cmd_id: u64,
        pane: &str,
        agent: &str,
        parsed: Parsed,
        deadline_unix_ms: u64,
    ) -> FeedRequest {
        self.next_id += 1;
        let request = FeedRequest {
            id: self.next_id,
            pane: pane.to_string(),
            agent: agent.to_string(),
            kind: parsed.kind as i32,
            tool: parsed.tool.clone(),
            summary: parsed.summary.clone(),
            questions: parsed.questions.clone(),
            can_always: parsed.kind == FeedKind::Permission && parsed.suggestion.is_some(),
            deadline_unix_ms,
        };
        self.pending.insert(
            self.next_id,
            Pending {
                id: self.next_id,
                conn,
                cmd_id,
                pane: pane.to_string(),
                request: request.clone(),
                parsed,
            },
        );
        request
    }

    pub fn take(&mut self, id: u64) -> Option<Pending> {
        self.pending.remove(&id)
    }

    pub fn get(&self, id: u64) -> Option<&Pending> {
        self.pending.get(&id)
    }

    /// 这个 pane 还有没答的请求。
    pub fn waiting(&self, pane: &str) -> bool {
        self.pending.values().any(|p| p.pane == pane)
    }

    /// `PostToolUse` 的载荷对应的那次调用（同一 pane、同一工具、同样的输入）。
    pub fn take_matching(&mut self, pane: &str, payload: &str) -> Vec<Pending> {
        let Ok(v) = serde_json::from_str::<Value>(payload) else {
            return Vec::new();
        };
        let (Some(tool), Some(input)) = (
            v.get("tool_name").and_then(Value::as_str),
            v.get("tool_input"),
        ) else {
            return Vec::new();
        };
        self.take_where(|p| {
            p.pane == pane && p.parsed.tool_name == tool && &p.parsed.tool_input == input
        })
    }

    fn take_where(&mut self, f: impl Fn(&Pending) -> bool) -> Vec<Pending> {
        let ids: Vec<u64> = self
            .pending
            .values()
            .filter(|p| f(p))
            .map(|p| p.id)
            .collect();
        ids.into_iter()
            .filter_map(|id| self.pending.remove(&id))
            .collect()
    }

    /// 这个 pane 的 hook 请求（agent 继续了、用户看着它了：它们有 agent 自己的提示兜底）。
    /// 浏览器操作的批准（`berth browser`）不收：它没有别的地方可以答。
    pub fn take_pane_hooks(&mut self, pane: &str) -> Vec<Pending> {
        // `berth-` 开头的是 daemon 自己开的（浏览器操作的批准、Chat 的权限请求）。
        self.take_where(|p| p.pane == pane && !p.parsed.event.starts_with("berth-"))
    }

    pub fn take_pane(&mut self, pane: &str) -> Vec<Pending> {
        self.take_where(|p| p.pane == pane)
    }

    pub fn take_conn(&mut self, conn: u64) -> Vec<Pending> {
        self.take_where(|p| p.conn == conn)
    }

    pub fn requests(&self) -> Vec<FeedRequest> {
        self.pending.values().map(|p| p.request.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use term_proto::msg::{FeedAnswer, FeedDecision as D, FeedKind};

    fn perm(suggest: bool) -> String {
        let mut v = json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "Bash",
            "tool_input": {"command": "rm -rf node_modules", "description": "x"},
        });
        if suggest {
            v["permission_suggestions"] = json!([
                {"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"x"}],"behavior":"deny","destination":"session"},
                {"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"rm -rf node_modules"}],"behavior":"allow","destination":"localSettings"}
            ]);
        }
        v.to_string()
    }

    fn question() -> String {
        json!({
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [
                {"question": "Which?", "header": "H", "options": [{"label":"A","description":"a"},{"label":"B","description":"b"}], "multiSelect": false},
                {"question": "Multi?", "header": "M", "options": [{"label":"X","description":""},{"label":"Y","description":""}], "multiSelect": true}
            ]}
        })
        .to_string()
    }

    fn out(s: &str) -> Value {
        assert!(!s.contains('\n'), "{s}");
        serde_json::from_str(s).unwrap()
    }

    fn ans(q: &str, labels: &[&str]) -> FeedAnswer {
        FeedAnswer {
            question: q.into(),
            labels: labels.iter().map(|l| l.to_string()).collect(),
        }
    }

    #[test]
    fn parses_permission_with_suggestion() {
        let p = parse("PermissionRequest", &perm(true)).unwrap();
        assert_eq!((p.kind, p.tool.as_str()), (FeedKind::Permission, "Bash"));
        assert!(p.summary.contains("rm -rf node_modules"), "{}", p.summary);
        assert_eq!(p.suggestion.unwrap()["destination"], "localSettings");
        assert!(
            parse("PermissionRequest", &perm(false))
                .unwrap()
                .suggestion
                .is_none()
        );
    }

    #[test]
    fn plan_and_question_come_from_pre_tool_use() {
        let plan =
            json!({"tool_name":"ExitPlanMode","tool_input":{"plan":"# P","planFilePath":"/x"}})
                .to_string();
        let p = parse("PreToolUse", &plan).unwrap();
        assert_eq!((p.kind, p.summary.as_str()), (FeedKind::Plan, "# P"));
        let q = parse("PreToolUse", &question()).unwrap();
        assert_eq!((q.kind, q.summary.as_str()), (FeedKind::Question, "Which?"));
        assert_eq!(q.questions.len(), 2);
        assert!(q.questions[1].multi && !q.questions[0].multi);
        assert_eq!(q.questions[0].options[1].label, "B");
        assert!(parse("PermissionRequest", &plan).is_none());
        let bash = json!({"tool_name":"Bash","tool_input":{"command":"ls"}}).to_string();
        assert!(parse("PreToolUse", &bash).is_none());
        assert!(parse("Stop", &bash).is_none());
        assert!(parse("PreToolUse", "not json").is_none());
    }

    #[test]
    fn summary_is_sanitized_but_input_is_echoed_verbatim() {
        let text = format!("\x1b[2J{}", "x".repeat(5000));
        let plan = json!({"tool_name":"ExitPlanMode","tool_input":{"plan": text}}).to_string();
        let p = parse("PreToolUse", &plan).unwrap();
        assert!(!p.summary.contains('\x1b'));
        assert!(p.summary.chars().count() <= TEXT_MAX);
        let o = out(&output(&p, D::Allow, &[], ""));
        assert_eq!(
            o["hookSpecificOutput"]["updatedInput"]["plan"],
            text.as_str()
        );
    }

    #[test]
    fn golden_outputs() {
        let p = parse("PermissionRequest", &perm(true)).unwrap();
        assert_eq!(
            out(&output(&p, D::Allow, &[], "")),
            json!({"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}})
        );
        let o = out(&output(&p, D::AllowAlways, &[], ""));
        assert_eq!(
            o["hookSpecificOutput"]["decision"]["updatedPermissions"],
            json!([p.suggestion.clone().unwrap()])
        );
        let plain = parse("PermissionRequest", &perm(false)).unwrap();
        assert_eq!(
            out(&output(&plain, D::AllowAlways, &[], "")),
            out(&output(&plain, D::Allow, &[], ""))
        );
        assert_eq!(
            out(&output(&p, D::Deny, &[], "")),
            json!({"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny","message":"用户在 Berth 里拒绝了"}}})
        );
        assert_eq!(
            out(&output(&p, D::Deny, &[], "not now"))["hookSpecificOutput"]["decision"]["message"],
            "not now"
        );
        let plan_in = json!({"plan":"# P","planFilePath":"/x"});
        let plan = parse(
            "PreToolUse",
            &json!({"tool_name":"ExitPlanMode","tool_input":plan_in}).to_string(),
        )
        .unwrap();
        assert_eq!(
            out(&output(&plan, D::Allow, &[], "")),
            json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":plan_in}})
        );
        assert_eq!(
            out(&output(&plan, D::Deny, &[], "")),
            json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"用户在 Berth 里驳回了计划"}})
        );
        let q = parse("PreToolUse", &question()).unwrap();
        let o = out(&output(
            &q,
            D::Allow,
            &[
                ans("Which?", &["A"]),
                ans("Multi?", &["X", "Y"]),
                ans("Nope?", &["Z"]),
                ans("Which?", &["Q"]),
            ],
            "",
        ));
        let h = &o["hookSpecificOutput"];
        assert_eq!(h["permissionDecision"], "allow");
        assert_eq!(
            h["updatedInput"]["answers"],
            json!({"Which?":"A","Multi?":"X, Y"})
        );
        assert_eq!(h["updatedInput"]["questions"], q.tool_input["questions"]);
        // 一个能认的回答都没有：当拒绝
        let o = out(&output(&q, D::Allow, &[ans("Nope?", &["Z"])], ""));
        assert_eq!(o["hookSpecificOutput"]["permissionDecision"], "deny");
    }

    #[test]
    fn answers_use_original_question_text() {
        // 显示用的问题与选项经过清洗；写回 Claude 的必须是原文（审查 I3）。
        let payload = json!({"tool_name":"AskUserQuestion","tool_input":{"questions":[
            {"question":"Line1\nLine2?","header":"H","options":[{"label":"A\tB","description":""}],"multiSelect":false}]}})
        .to_string();
        let q = parse("PreToolUse", &payload).unwrap();
        assert_eq!(q.questions[0].question, "Line1 Line2?");
        assert_eq!(q.questions[0].options[0].label, "A B");
        let o = out(&output(&q, D::Allow, &[ans("Line1 Line2?", &["A B"])], ""));
        assert_eq!(
            o["hookSpecificOutput"]["updatedInput"]["answers"],
            json!({"Line1\nLine2?": "A\tB"})
        );
    }

    #[test]
    fn take_matching_only_withdraws_the_same_tool_call() {
        // 并行的工具：一个 PostToolUse 只收起同一次调用的卡片（审查 I5）。
        let mut f = Feeds::default();
        let bash = |c: &str| {
            parse(
                "PermissionRequest",
                &json!({"tool_name":"Bash","tool_input":{"command":c}}).to_string(),
            )
            .unwrap()
        };
        f.open(1, 1, "p1", "claude", bash("ls"), 0);
        f.open(1, 2, "p1", "claude", bash("rm x"), 0);
        let post = json!({"tool_name":"Bash","tool_input":{"command":"ls"}}).to_string();
        let got = f.take_matching("p1", &post);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].parsed.tool_input["command"], "ls");
        assert!(f.take_matching("p1", "{}").is_empty());
        assert!(
            f.take_matching(
                "p2",
                &json!({"tool_name":"Bash","tool_input":{"command":"rm x"}}).to_string()
            )
            .is_empty()
        );
        assert_eq!(f.requests().len(), 1);
    }

    #[test]
    fn feeds_registry() {
        let mut f = Feeds::default();
        let p = || parse("PermissionRequest", &perm(true)).unwrap();
        let a = f.open(10, 1, "p1", "claude", p(), 99);
        let b = f.open(11, 2, "p2", "claude", p(), 99);
        assert_eq!((a.id, b.id), (1, 2));
        assert!(a.can_always);
        assert_eq!(
            f.requests().iter().map(|r| r.id).collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(f.take(1).unwrap().conn, 10);
        assert!(f.take(1).is_none());
        f.open(12, 3, "p2", "claude", p(), 99);
        assert_eq!(f.take_pane("p2").len(), 2);
        f.open(13, 4, "p3", "claude", p(), 99);
        assert_eq!(f.take_conn(13).len(), 1);
        assert!(f.requests().is_empty());
    }
}
