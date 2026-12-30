//! pane 里 agent 的状态仲裁（S2 规格 5.3、5.4；ADR-0011）。纯逻辑：输入信号与当前时刻，
//! 输出新的 `PaneStatus` 与下一个定时点。

use berth_i18n::tr;
use std::time::{Duration, Instant};

use serde_json::Value;
use term_core::status::{BlockedKind, ProgramState, StatusRecord};
use term_proto::msg::{AgentBlockedKind, AgentState as ProtoState, PaneStatus, StatusSource};

/// hook 给出的状态在这么久内优先于 OSC 7501。
pub const HOOK_FRESH: Duration = Duration::from_secs(120);
/// `prompt` 最多留多少个字。
const PROMPT_MAX: usize = 2000;
/// hook 说在跑、OSC 7501 说不在跑（按 Esc 中断不触发 Stop）：等这么久还没有 hook 就按 OSC 7501。
pub const ESC_GRACE: Duration = Duration::from_secs(3);
/// 超过这个大小的 hook payload 当作畸形（权限请求带着完整的工具输入，写大文件时可以很大）。
const MAX_PAYLOAD: usize = 4 * 1024 * 1024;
/// 显示用的消息最多这么多字符。
const MAX_MSG: usize = 200;
/// `progress` 字段里表示「没有进度」。
const NO_PROGRESS: u32 = 101;

/// 进入仲裁的一个信号。
pub enum Signal<'a> {
    Hook {
        agent: &'a str,
        event: &'a str,
        payload: &'a str,
    },
    /// 终端当前的 OSC 7501 状态（记录表空了为 None）。
    Osc7501(Option<&'a StatusRecord>),
    Osc9(&'a str),
    /// 用户在 Feed 卡片上答了这次工具调用（允许或拒绝）。拒绝的不会再有 `PostToolUse`。
    Answered {
        tool: &'a str,
        input: &'a Value,
    },
    /// pane 的根进程退出了。
    Exited,
    /// 读屏幕认出来的状态（`screen_rules`）：只在从没收到过 hook、OSC 7501 时用。
    Screen(ProtoState),
}

/// 一个状态判断：状态、阻塞种类、消息。
#[derive(Clone, Debug, PartialEq)]
struct View {
    state: ProtoState,
    kind: AgentBlockedKind,
    msg: Option<String>,
}

pub struct AgentState {
    status: PaneStatus,
    /// 最近一次改了状态的 hook。
    hook_at: Option<Instant>,
    /// OSC 7501 最新的判断（hook 新鲜时被压住，过期或 Esc 兜底时用它）。
    osc: Option<View>,
    /// Esc 兜底的定时点。
    esc_deadline: Option<Instant>,
    /// 最近一次合法 hook 的时间（任何事件；用于抑制原始 OSC 通知与 OSC 9 兜底）。
    last_hook: Option<Instant>,
    /// 最近一次 hook 明说它彻底停下来了、没有后台任务（休眠规格：不知道就当作没停）。
    settled: bool,
    /// 最近一次 hook 是哪个 agent 报的（`claude`、`codex`）。
    hook_agent: String,
    seen_osc: bool,
    session_id: Option<String>,
    /// 用户这一轮说的话（Claude Code 的 `UserPromptSubmit`，最多 2000 个字）：pane 命名的 agent 总结用。
    prompt: Option<String>,
    /// 正等用户回答的那些工具调用：(工具, 输入)。并行的工具里只有它们自己做完才说明答过了。
    waiting: Vec<(Value, Value)>,
    /// 开始等之后，OSC 7501 最后说的状态。
    osc_since: Option<ProtoState>,
    /// 各来源最后说了什么、什么时候（`berth agent explain` 用；不含消息与载荷）：hook、OSC 7501、OSC 9。
    heard: [Option<(String, Instant)>; 3],
    /// 现在的状态是按哪条定的、什么时候。
    decided: Option<(Rule, Instant)>,
}

/// 状态是按哪条规则定的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Hook,
    Answered,
    Osc7501,
    /// 程序不再说在跑、hook 却没有跟上（Esc 中断）。
    EscFallback,
    /// hook 静默太久。
    HookSilent,
    Osc9,
    Exited,
    Screen,
}

impl Rule {
    pub fn code(self) -> &'static str {
        match self {
            Rule::Hook => "hook",
            Rule::Answered => "answered",
            Rule::Osc7501 => "osc7501",
            Rule::EscFallback => "esc-fallback",
            Rule::HookSilent => "hook-silent",
            Rule::Osc9 => "osc9",
            Rule::Exited => "exited",
            Rule::Screen => "screen",
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Rule::Hook => {
                tr!(
                    "agent 的 hook 说的；hook 静默满 2 分钟之前它说了算，OSC 7501 只用来更新消息与进度"
                )
            }
            Rule::Answered => tr!("用户在 Feed 卡片上答了，agent 接着往下走"),
            Rule::Osc7501 => tr!("程序用 OSC 7501 报的；最近没有说得更准的 hook"),
            Rule::EscFallback => {
                tr!("OSC 7501 说不再在跑，3 秒内 hook 没有跟上（多半是按 Esc 中断了），按 OSC 7501")
            }
            Rule::HookSilent => tr!("hook 静默超过 2 分钟，改用 OSC 7501"),
            Rule::Osc9 => tr!("从没收到过 hook 与 OSC 7501，收到一条 OSC 9 通知，当作一轮做完"),
            Rule::Exited => tr!("pane 里的程序退出了"),
            Rule::Screen => {
                tr!("这个 agent 不发 hook 也不发 OSC 7501：从屏幕底部的几行认出来的（最不准）")
            }
        }
    }
}

/// 仲裁的依据（时间都是多久以前 / 以后）。
#[derive(Clone, Debug, PartialEq)]
pub struct Evidence {
    pub rule: Option<(Rule, Duration)>,
    /// hook、OSC 7501、OSC 9。
    pub heard: [Option<(String, Duration)>; 3],
    /// 还有几次工具调用等用户回答。
    pub waiting: usize,
    /// 多久之后会自己重看一次。
    pub recheck: Option<Duration>,
}

fn describe(record: Option<&StatusRecord>) -> String {
    let Some(r) = record else {
        return tr!("没有记录（撤回了，或提示符出来时丢掉了）").into();
    };
    let view = osc_view(record);
    let mut out = format!("state={}", format!("{:?}", view.state).to_lowercase());
    if let Some(k) = r.kind {
        out += &format!(" kind={}", format!("{:?}", kind_of(Some(k))).to_lowercase());
    }
    if let Some(app) = &r.app {
        out += &format!(" app={}", truncate(app));
    }
    out
}

/// 是不是同一次调用。提问、交计划的工具做完时，输入里已经添上了用户的回答：只看工具名。
fn same_call(asked: &(Value, Value), done: &(Value, Value)) -> bool {
    let asks = |t: &Value| matches!(t.as_str(), Some("AskUserQuestion" | "ExitPlanMode"));
    asked.0 == done.0 && (asks(&asked.0) || asked.1 == done.1)
}

/// hook 载荷说的是哪次工具调用。
fn call_of(v: &Value) -> Option<(Value, Value)> {
    Some((v.get("tool_name")?.clone(), v.get("tool_input")?.clone()))
}

impl Default for AgentState {
    fn default() -> Self {
        AgentState::new()
    }
}

fn truncate(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    if s.chars().count() > MAX_MSG {
        s.chars().take(MAX_MSG).chain(['…']).collect()
    } else {
        s
    }
}

fn kind_of(k: Option<BlockedKind>) -> AgentBlockedKind {
    match k {
        Some(BlockedKind::Permission) => AgentBlockedKind::Permission,
        Some(BlockedKind::Question) => AgentBlockedKind::Question,
        Some(BlockedKind::Auth) => AgentBlockedKind::Auth,
        None => AgentBlockedKind::Unspecified,
    }
}

fn osc_view(r: Option<&StatusRecord>) -> View {
    match r {
        None => View {
            state: ProtoState::Idle,
            kind: AgentBlockedKind::Unspecified,
            msg: None,
        },
        Some(r) => View {
            state: match r.state {
                ProgramState::Idle => ProtoState::Idle,
                ProgramState::Working => ProtoState::Working,
                ProgramState::Done => ProtoState::Done,
                ProgramState::Blocked => ProtoState::Blocked,
                ProgramState::Error => ProtoState::Error,
            },
            kind: kind_of(r.kind),
            msg: r.msg.as_deref().map(truncate),
        },
    }
}

/// `tool_name` 加上工具输入里最能说明它要干什么的一段（命令、文件路径）。
fn tool_summary(v: &Value) -> String {
    let tool = v.get("tool_name").and_then(Value::as_str).unwrap_or("tool");
    let input = v.get("tool_input");
    let detail = ["command", "file_path", "path", "url"]
        .iter()
        .find_map(|k| input.and_then(|i| i.get(*k)).and_then(Value::as_str));
    match detail {
        Some(d) => truncate(&format!("{tool}: {d}")),
        None => truncate(tool),
    }
}

fn non_empty_array(v: &Value, key: &str) -> bool {
    v.get(key)
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
}

/// 这个事件之后 agent 是不是彻底停下来了；None = 看不出来，照旧。
fn settles(agent: &str, event: &str, v: &Value) -> Option<bool> {
    let source = v.get("source").and_then(Value::as_str);
    match (agent, event) {
        ("claude", "Stop") => {
            Some(!non_empty_array(v, "background_tasks") && !non_empty_array(v, "session_crons"))
        }
        // 刚起来的进程没有后台任务；`/clear`、压缩上下文时也有 SessionStart，那时可能还有。
        ("claude", "SessionStart") => match source {
            Some("startup" | "resume") => Some(true),
            _ => None,
        },
        // 「等你输入」的提醒不说明又开始干活了。
        ("claude", "Notification") => None,
        ("codex", "notify") => {
            Some(v.get("type").and_then(Value::as_str) == Some("agent-turn-complete"))
        }
        _ => Some(false),
    }
}

/// hook 事件 → 新的状态判断；None 表示这个事件不改状态。
fn hook_view(agent: &str, event: &str, v: &Value) -> Option<View> {
    let view = |state, kind, msg: Option<String>| Some(View { state, kind, msg });
    match (agent, event) {
        ("claude", "UserPromptSubmit") => {
            view(ProtoState::Working, AgentBlockedKind::Unspecified, None)
        }
        ("claude", "Stop") => {
            // 还有后台任务或定时任务：只是暂停，不算一轮完成（Warp 的做法）。
            if non_empty_array(v, "background_tasks") || non_empty_array(v, "session_crons") {
                return None;
            }
            view(ProtoState::Done, AgentBlockedKind::Unspecified, None)
        }
        // ACP（Chat pane，P4 M）：daemon 自己按 JSON-RPC 的进展报的。
        ("acp", "PromptStart") | ("acp", "Answered") => {
            view(ProtoState::Working, AgentBlockedKind::Unspecified, None)
        }
        ("acp", "PromptEnd") => match v.get("stopReason").and_then(Value::as_str) {
            Some("refusal") | Some("error") => view(
                ProtoState::Error,
                AgentBlockedKind::Unspecified,
                v.get("stopReason").and_then(Value::as_str).map(truncate),
            ),
            _ => view(ProtoState::Done, AgentBlockedKind::Unspecified, None),
        },
        ("acp", "Permission") => view(
            ProtoState::Blocked,
            AgentBlockedKind::Permission,
            v.get("title").and_then(Value::as_str).map(truncate),
        ),
        ("acp", "Exited") => view(ProtoState::Idle, AgentBlockedKind::Unspecified, None),
        // 会话结束（Ctrl-C 退出、/exit）：不再在跑。
        ("claude", "SessionEnd") => view(ProtoState::Idle, AgentBlockedKind::Unspecified, None),
        ("claude", "StopFailure") => view(
            ProtoState::Error,
            AgentBlockedKind::Unspecified,
            v.get("error").and_then(Value::as_str).map(truncate),
        ),
        ("claude", "PermissionRequest") => view(
            ProtoState::Blocked,
            AgentBlockedKind::Permission,
            Some(tool_summary(v)),
        ),
        ("claude", "PreToolUse") => match v.get("tool_name").and_then(Value::as_str) {
            Some("ExitPlanMode") | Some("AskUserQuestion") => view(
                ProtoState::Blocked,
                AgentBlockedKind::Question,
                Some(tool_summary(v)),
            ),
            _ => None,
        },
        ("claude", "Notification") => match v.get("notification_type").and_then(Value::as_str) {
            Some("agent_needs_input") => view(
                ProtoState::Blocked,
                AgentBlockedKind::Question,
                v.get("message").and_then(Value::as_str).map(truncate),
            ),
            _ => None,
        },
        ("codex", "notify") => match v.get("type").and_then(Value::as_str) {
            Some("agent-turn-complete") => {
                view(ProtoState::Done, AgentBlockedKind::Unspecified, None)
            }
            _ => None,
        },
        _ => None,
    }
}

impl AgentState {
    pub fn new() -> AgentState {
        AgentState {
            settled: false,
            status: PaneStatus {
                progress: NO_PROGRESS,
                ..PaneStatus::default()
            },
            hook_at: None,
            osc: None,
            esc_deadline: None,
            last_hook: None,
            hook_agent: String::new(),
            seen_osc: false,
            session_id: None,
            prompt: None,
            waiting: Vec::new(),
            osc_since: None,
            heard: Default::default(),
            decided: None,
        }
    }

    pub fn status(&self) -> PaneStatus {
        self.status.clone()
    }

    /// 收到过 hook（这个 agent 的原始 OSC 通知要被抑制，规格 5.5）。
    /// agent 正接着 hook：最近 `HOOK_FRESH` 内有 hook，或 hook 说它在跑 / 等待。
    /// 一个 hook 不让这个 pane 永远不收终端通知（agent 退出后 shell 里的程序照常）。
    /// 收到过 OSC 7501（这个程序自己报状态：不用读屏幕）。
    pub fn heard_osc(&self) -> bool {
        self.seen_osc
    }

    pub fn hooked(&self, now: Instant) -> bool {
        self.last_hook.is_some_and(|t| now < t + HOOK_FRESH)
            || (self.status.source == StatusSource::Hook as i32
                && matches!(self.state(), ProtoState::Working | ProtoState::Blocked))
    }

    pub fn evidence(&self, now: Instant) -> Evidence {
        let ago = |t: Instant| now.saturating_duration_since(t);
        Evidence {
            rule: self.decided.map(|(r, t)| (r, ago(t))),
            heard: self
                .heard
                .clone()
                .map(|h| h.map(|(what, t)| (what, ago(t)))),
            waiting: self.waiting.len(),
            recheck: self
                .next_deadline()
                .map(|t| t.saturating_duration_since(now)),
        }
    }

    /// 按 `rule` 换成新的判断（见 `set`），状态或依据变了就记下。
    fn decide(
        &mut self,
        v: &View,
        source: StatusSource,
        (rule, now): (Rule, Instant),
        wall_ms: u64,
    ) -> bool {
        let before = (self.status.state, self.status.kind);
        let changed = self.set(v, source, wall_ms);
        let same = before == (self.status.state, self.status.kind);
        if !same || self.decided.is_none_or(|(old, _)| old != rule) {
            self.decided = Some((rule, now));
        }
        changed
    }

    /// 停下来了：hook 最后说的是「做完了、没有后台任务」，程序自己之后也没说又在跑、在等。
    pub fn settled(&self) -> bool {
        let busy = |o: &View| matches!(o.state, ProtoState::Working | ProtoState::Blocked);
        self.settled && !self.osc.as_ref().is_some_and(busy)
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// 里面的 agent 叫什么：hook 说的，没有就用 OSC 7501 报的。
    pub fn name(&self) -> &str {
        match self.hook_agent.as_str() {
            "" => &self.status.app,
            a => a,
        }
    }

    /// 用户最近一轮说的话（只有 Claude Code 的 hook 带）。
    pub fn prompt(&self) -> Option<&str> {
        self.prompt.as_deref()
    }

    fn state(&self) -> ProtoState {
        ProtoState::try_from(self.status.state).unwrap_or(ProtoState::None)
    }

    fn hook_fresh(&self, now: Instant) -> bool {
        self.hook_at.is_some_and(|t| now < t + HOOK_FRESH)
    }

    /// 换成新的判断；离开 Working 进入 Done / Blocked / Error 时 turn 加一。返回是否变了。
    fn set(&mut self, v: &View, source: StatusSource, wall_ms: u64) -> bool {
        let before = self.status.clone();
        let old = self.state();
        if old == ProtoState::Working
            && matches!(
                v.state,
                ProtoState::Done | ProtoState::Blocked | ProtoState::Error
            )
        {
            self.status.turn += 1;
        }
        self.status.state = v.state as i32;
        self.status.kind = v.kind as i32;
        if let Some(m) = &v.msg {
            self.status.msg = m.clone();
        } else if v.state != old {
            self.status.msg.clear();
        }
        self.status.source = source as i32;
        let changed = self.status != before;
        if changed {
            self.status.updated_unix_ms = wall_ms;
        }
        changed
    }

    pub fn apply(&mut self, signal: Signal, now: Instant, wall_ms: u64) -> bool {
        match signal {
            Signal::Hook {
                agent,
                event,
                payload,
            } => {
                if payload.len() > MAX_PAYLOAD {
                    return false;
                }
                let Ok(v) = serde_json::from_str::<Value>(payload) else {
                    return false;
                };
                if !v.is_object() {
                    return false;
                }
                // 任何合法的 hook 都说明这个 agent 接上了 hook：OSC 9 兜底与原始 OSC 通知暂停。
                self.last_hook = Some(now);
                self.hook_agent = agent.to_string();
                self.settled = settles(agent, event, &v).unwrap_or(self.settled);
                let name: String = truncate(event).chars().take(40).collect();
                self.heard[0] = Some((name, now));
                if agent == "claude"
                    && event == "SessionStart"
                    && let Some(id) = v.get("session_id").and_then(Value::as_str)
                {
                    self.session_id = Some(id.to_string());
                }
                if agent == "claude"
                    && event == "UserPromptSubmit"
                    && let Some(p) = v.get("prompt").and_then(Value::as_str)
                {
                    self.prompt = Some(p.chars().take(PROMPT_MAX).collect());
                }
                // PostToolUse：只在等批准时有意义（用户在 agent 自己的界面里回答了）。
                if agent == "claude" && event == "PostToolUse" {
                    if self.state() != ProtoState::Blocked {
                        return false;
                    }
                    // 并行的另一个工具做完了，用户还没答：仍然在等。答了「不」的那次不会有 PostToolUse，
                    // 靠程序自己报的状态认（它不再说在等了）。
                    if !self.waiting.is_empty() {
                        if let Some(done) = call_of(&v) {
                            self.waiting.retain(|w| !same_call(w, &done));
                        }
                        if !self.waiting.is_empty() && self.osc_since != Some(ProtoState::Working) {
                            return false;
                        }
                        self.waiting.clear();
                    }
                    self.hook_at = Some(now);
                    self.esc_deadline = None;
                    let working = View {
                        state: ProtoState::Working,
                        kind: AgentBlockedKind::Unspecified,
                        msg: None,
                    };
                    return self.decide(&working, StatusSource::Hook, (Rule::Hook, now), wall_ms);
                }
                let Some(view) = hook_view(agent, event, &v) else {
                    return false;
                };
                // Codex 只有「一轮做完」的通知，没有开始与等批准的 hook：之后的状态只能听 OSC 7501 的，不能压着它。
                self.hook_at = (agent != "codex").then_some(now);
                self.esc_deadline = None;
                if view.state == ProtoState::Blocked {
                    self.waiting.extend(call_of(&v));
                    self.osc_since = None;
                } else {
                    self.waiting.clear();
                }
                self.decide(&view, StatusSource::Hook, (Rule::Hook, now), wall_ms)
            }
            Signal::Osc7501(record) => {
                self.seen_osc = true;
                let view = osc_view(record);
                self.osc_since = Some(view.state);
                self.heard[1] = Some((describe(record), now));
                if self.hook_fresh(now) {
                    // hook 优先：只更新消息与进度。hook 的权限 / 提问消息不让终端输出改写（那段文字
                    // 是用户批准时看的，终端输出可以伪造）。
                    let before = self.status.clone();
                    let hook_blocked = self.state() == ProtoState::Blocked;
                    if let Some(m) = &view.msg
                        && !hook_blocked
                    {
                        self.status.msg = m.clone();
                    }
                    self.status.progress = record
                        .and_then(|r| r.progress)
                        .map_or(NO_PROGRESS, u32::from);
                    // Esc 兜底：OSC 的记录从「在跑 / 等待」离开，而 hook 还说在跑 / 等待。只看「离开」，
                    // 不看一条凭空出现的 done（测试工具、cat 出来的输出）。
                    let active =
                        |s: ProtoState| matches!(s, ProtoState::Working | ProtoState::Blocked);
                    let left =
                        self.osc.as_ref().is_some_and(|o| active(o.state)) && !active(view.state);
                    if active(self.state()) && left {
                        self.esc_deadline.get_or_insert(now + ESC_GRACE);
                    } else if active(view.state) {
                        self.esc_deadline = None;
                    }
                    self.osc = Some(view);
                    if self.status != before {
                        self.status.updated_unix_ms = wall_ms;
                        return true;
                    }
                    return false;
                }
                self.status.app = record
                    .and_then(|r| r.app.clone())
                    .unwrap_or_else(|| self.status.app.clone());
                self.status.progress = record
                    .and_then(|r| r.progress)
                    .map_or(NO_PROGRESS, u32::from);
                let decided = (Rule::Osc7501, now);
                let changed = self.decide(&view, StatusSource::Osc7501, decided, wall_ms);
                self.osc = Some(view);
                changed
            }
            Signal::Answered { tool, input } => {
                let before = self.waiting.len();
                self.waiting
                    .retain(|(t, i)| t.as_str() != Some(tool) || i != input);
                let last = before > 0 && self.waiting.is_empty();
                if !last || self.state() != ProtoState::Blocked {
                    return false;
                }
                self.hook_at = Some(now);
                let working = View {
                    state: ProtoState::Working,
                    kind: AgentBlockedKind::Unspecified,
                    msg: None,
                };
                self.decide(&working, StatusSource::Hook, (Rule::Answered, now), wall_ms)
            }
            Signal::Osc9(_) => {
                self.heard[2] = Some((tr!("通知").into(), now));
                // 只在什么都没收到过时兜底（没装 hook 的 Codex 的完成通知）。
                if self.seen_osc || self.hooked(now) {
                    return false;
                }
                let done = View {
                    state: ProtoState::Done,
                    kind: AgentBlockedKind::Unspecified,
                    msg: None,
                };
                self.decide(&done, StatusSource::Osc9, (Rule::Osc9, now), wall_ms)
            }
            Signal::Screen(state) => {
                if self.seen_osc || self.hooked(now) {
                    return false;
                }
                let kind = match state {
                    ProtoState::Blocked => AgentBlockedKind::Permission,
                    _ => AgentBlockedKind::Unspecified,
                };
                let v = View {
                    state,
                    kind,
                    msg: None,
                };
                self.decide(&v, StatusSource::Screen, (Rule::Screen, now), wall_ms)
            }
            Signal::Exited => {
                self.settled = false;
                self.waiting.clear();
                self.hook_at = None;
                self.last_hook = None;
                self.esc_deadline = None;
                if matches!(self.state(), ProtoState::Working | ProtoState::Blocked) {
                    let idle = View {
                        state: ProtoState::Idle,
                        kind: AgentBlockedKind::Unspecified,
                        msg: None,
                    };
                    let source =
                        StatusSource::try_from(self.status.source).unwrap_or(StatusSource::Unknown);
                    return self.decide(&idle, source, (Rule::Exited, now), wall_ms);
                }
                false
            }
        }
    }

    /// 处理到期的定时点：Esc 兜底、hook 过期后 OSC 7501 接管。
    pub fn tick(&mut self, now: Instant, wall_ms: u64) -> bool {
        let esc_due = self.esc_deadline.is_some_and(|d| now >= d);
        let stale = self.hook_at.is_some() && !self.hook_fresh(now);
        if !(esc_due || stale) {
            return false;
        }
        self.esc_deadline = None;
        if stale {
            self.hook_at = None;
        }
        match self.osc.clone() {
            // hook 说在等用户、之后 OSC 7501 再没说过话：它手上那条是等之前的，不能拿来说「在跑」。
            Some(_) if self.state() == ProtoState::Blocked && self.osc_since.is_none() => false,
            Some(view) if view.state != self.state() || esc_due => {
                self.hook_at = None;
                let rule = if esc_due {
                    Rule::EscFallback
                } else {
                    Rule::HookSilent
                };
                self.decide(&view, StatusSource::Osc7501, (rule, now), wall_ms)
            }
            _ => false,
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        let stale = self
            .hook_at
            .filter(|_| self.osc.as_ref().is_some_and(|o| o.state != self.state()))
            .map(|t| t + HOOK_FRESH);
        match (self.esc_deadline, stale) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// `unseen`：标为未读（seen_turn 回退一格）；否则标为已读。返回是否变了。
    pub fn mark_seen(&mut self, unseen: bool) -> bool {
        let before = self.status.seen_turn;
        self.status.seen_turn = if unseen {
            self.status.turn.saturating_sub(1).min(before)
        } else {
            self.status.turn
        };
        self.status.seen_turn != before
    }
}

/// 写到 hook stdout 的内容：会话开始时告诉 agent 它在哪个 pane、能用哪些 `berth` 命令。
pub fn hook_output(agent: &str, event: &str, pane: &str) -> String {
    if agent == "claude" && event == "SessionStart" {
        return format!(
            "You are running inside Berth pane {pane}. `berth pane ls` lists panes; \
             `berth pane send <id> --text <t>` types into another pane; \
             `berth pane capture <id>` reads its screen."
        );
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use term_core::status::{BlockedKind, ProgramState, StatusRecord};
    use term_proto::msg::{AgentBlockedKind, AgentState as S, StatusSource};

    fn base() -> Instant {
        static B: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *B.get_or_init(Instant::now)
    }

    fn at(secs: f64) -> Instant {
        base() + Duration::from_secs_f64(secs)
    }

    fn hook<'a>(agent: &'a str, event: &'a str, payload: &'a str) -> Signal<'a> {
        Signal::Hook {
            agent,
            event,
            payload,
        }
    }

    fn rec(state: ProgramState, kind: Option<BlockedKind>) -> StatusRecord {
        StatusRecord {
            id: String::new(),
            state,
            kind,
            progress: None,
            app: Some("claude-code".into()),
            title: None,
            msg: Some("from osc".into()),
            updated: 1,
        }
    }

    fn state(a: &AgentState) -> i32 {
        a.status().state
    }

    #[test]
    fn claude_turn_cycle_counts_turns() {
        let mut a = AgentState::new();
        assert_eq!(state(&a), S::None as i32);
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        assert_eq!(state(&a), S::Working as i32);
        a.apply(hook("claude", "Stop", "{}"), at(5.0), 0);
        let s = a.status();
        assert_eq!(
            (s.state, s.turn, s.seen_turn, s.source),
            (S::Done as i32, 1, 0, StatusSource::Hook as i32)
        );
        a.mark_seen(false);
        assert_eq!(a.status().seen_turn, 1);
    }

    #[test]
    fn permission_then_answered_in_agent_ui() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(
            hook(
                "claude",
                "PermissionRequest",
                r#"{"tool_name":"Bash","tool_input":{"command":"rm -rf build"}}"#,
            ),
            at(1.0),
            0,
        );
        let s = a.status();
        assert_eq!(
            (s.state, s.kind, s.turn),
            (S::Blocked as i32, AgentBlockedKind::Permission as i32, 1)
        );
        assert!(
            s.msg.contains("Bash") && s.msg.contains("rm -rf build"),
            "{}",
            s.msg
        );
        a.apply(
            hook(
                "claude",
                "PostToolUse",
                r#"{"tool_name":"Bash","tool_input":{"command":"rm -rf build"},"tool_response":{}}"#,
            ),
            at(2.0),
            0,
        );
        assert_eq!(state(&a), S::Working as i32);
        a.apply(hook("claude", "Stop", "{}"), at(3.0), 0);
        assert_eq!(a.status().turn, 2);
    }

    #[test]
    fn the_evidence_says_which_rule_won_and_leaks_nothing() {
        let secret = r#"{"tool_name":"Bash","tool_input":{"command":"SECRET"},"prompt":"SECRET"}"#;
        let mut a = AgentState::new();
        assert_eq!(a.evidence(at(0.0)).rule, None);
        let mut r = rec(ProgramState::Working, None);
        r.msg = Some("SECRET".into());
        r.title = Some("SECRET".into());
        r.app = Some("claude\u{7}-code".into());
        let rule = |a: &AgentState, t| a.evidence(at(t)).rule.unwrap();
        a.apply(Signal::Osc7501(Some(&r)), at(1.0), 0);
        assert_eq!(rule(&a, 3.0), (Rule::Osc7501, Duration::from_secs(2)));
        a.apply(hook("claude", "UserPromptSubmit", secret), at(4.0), 0);
        a.apply(hook("claude", "PermissionRequest", secret), at(5.0), 0);
        let e = a.evidence(at(6.0));
        assert_eq!(e.rule, Some((Rule::Hook, Duration::from_secs(1))));
        assert_eq!(
            (e.waiting, e.heard[0].clone().unwrap().0.as_str()),
            (1, "PermissionRequest")
        );
        assert_eq!(
            e.heard[1].clone().unwrap().0,
            "state=working app=claude-code"
        );
        assert!(!format!("{e:?}").contains("SECRET"), "{e:?}");
        // Esc：程序说歇了，hook 没跟上。
        a.apply(Signal::Osc7501(Some(&r)), at(7.0), 0);
        a.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Idle, None))),
            at(8.0),
            0,
        );
        assert_eq!(a.evidence(at(9.0)).recheck, Some(Duration::from_secs(2)));
        a.tick(at(11.5), 0);
        assert_eq!(rule(&a, 12.0).0, Rule::EscFallback);
        a.apply(Signal::Exited, at(13.0), 0);
        assert_eq!(
            rule(&a, 14.0).0,
            Rule::EscFallback,
            "already idle: nothing new decided"
        );
    }

    /// Codex 的「一轮做完」之后，OSC 7501 说在跑、在等，马上就算（不等两分钟）。
    #[test]
    fn a_codex_notification_does_not_mute_its_own_reports() {
        let mut a = AgentState::new();
        let done = r#"{"type":"agent-turn-complete"}"#;
        a.apply(hook("codex", "notify", done), at(0.0), 0);
        assert_eq!(state(&a), S::Done as i32);
        a.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Working, None))),
            at(1.0),
            0,
        );
        assert_eq!(state(&a), S::Working as i32);
        let ask = rec(ProgramState::Blocked, Some(BlockedKind::Permission));
        a.apply(Signal::Osc7501(Some(&ask)), at(2.0), 0);
        assert_eq!(state(&a), S::Blocked as i32);
    }

    /// 在卡片上答了：拒绝的不会有 PostToolUse，也不再等它。还有别的在等就仍然在等。
    #[test]
    fn answering_the_cards_ends_the_wait() {
        let call = |c: &str| format!(r#"{{"tool_name":"Bash","tool_input":{{"command":"{c}"}}}}"#);
        let mut a = AgentState::new();
        a.apply(hook("claude", "PermissionRequest", &call("a")), at(1.0), 0);
        a.apply(hook("claude", "PermissionRequest", &call("b")), at(2.0), 0);
        let mut answer = |c: &str, t: f64| {
            let input = serde_json::json!({ "command": c });
            let tool = "Bash";
            a.apply(
                Signal::Answered {
                    tool,
                    input: &input,
                },
                at(t),
                0,
            );
            state(&a)
        };
        assert_eq!(answer("a", 3.0), S::Blocked as i32);
        assert_eq!(answer("x", 4.0), S::Blocked as i32);
        assert_eq!(answer("b", 5.0), S::Working as i32);
    }

    /// 并行的别的工具做完了不算答过；程序自己说又在跑了才算（用户答了「不」，那次调用不会有 PostToolUse）。
    #[test]
    fn only_the_blocked_call_or_the_program_itself_ends_the_wait() {
        let record = |state| rec(state, None);
        let ls = r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#;
        let rm = r#"{"tool_name":"Bash","tool_input":{"command":"rm x"}}"#;
        let mut a = AgentState::new();
        a.apply(
            Signal::Osc7501(Some(&record(ProgramState::Working))),
            at(0.0),
            0,
        );
        a.apply(hook("claude", "PermissionRequest", rm), at(1.0), 0);
        a.apply(hook("claude", "PostToolUse", ls), at(2.0), 0);
        assert_eq!(state(&a), S::Blocked as i32);
        // 很久没有 hook：手上那条「在跑」是等之前说的，不拿来用。
        a.tick(at(500.0), 0);
        assert_eq!(state(&a), S::Blocked as i32);
        a.apply(hook("claude", "PermissionRequest", rm), at(501.0), 0);
        a.apply(
            Signal::Osc7501(Some(&record(ProgramState::Blocked))),
            at(502.0),
            0,
        );
        a.apply(hook("claude", "PostToolUse", ls), at(503.0), 0);
        assert_eq!(state(&a), S::Blocked as i32);
        a.apply(
            Signal::Osc7501(Some(&record(ProgramState::Working))),
            at(504.0),
            0,
        );
        a.apply(hook("claude", "PostToolUse", ls), at(505.0), 0);
        assert_eq!(state(&a), S::Working as i32);
        // 提问的工具做完时，输入里多了答案。
        let ask = r#"{"tool_name":"AskUserQuestion","tool_input":{"q":1}}"#;
        let answered = r#"{"tool_name":"AskUserQuestion","tool_input":{"q":1,"answers":{}}}"#;
        a.apply(hook("claude", "PreToolUse", ask), at(506.0), 0);
        assert_eq!(state(&a), S::Blocked as i32);
        a.apply(hook("claude", "PostToolUse", answered), at(507.0), 0);
        assert_eq!(state(&a), S::Working as i32);
    }

    #[test]
    fn plan_and_question_tools_block() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(
            hook("claude", "PreToolUse", r#"{"tool_name":"Read"}"#),
            at(0.5),
            0,
        );
        assert_eq!(state(&a), S::Working as i32);
        a.apply(
            hook("claude", "PreToolUse", r#"{"tool_name":"AskUserQuestion"}"#),
            at(1.0),
            0,
        );
        let s = a.status();
        assert_eq!(
            (s.state, s.kind),
            (S::Blocked as i32, AgentBlockedKind::Question as i32)
        );
    }

    #[test]
    fn only_a_clean_stop_counts_as_settled() {
        let mut a = AgentState::new();
        assert!(!a.settled(), "unknown after a daemon restart");
        let mut step = |event: &str, payload: &str| {
            a.apply(hook("claude", event, payload), at(0.0), 0);
            a.settled()
        };
        assert!(step("SessionStart", r#"{"source":"resume"}"#));
        assert!(!step("UserPromptSubmit", "{}"));
        assert!(step("Stop", "{}"));
        assert!(step("Notification", "{}"));
        assert!(!step("PostToolUse", "{}"));
        assert!(!step("Stop", r#"{"background_tasks":[{"id":"x"}]}"#));
        // 有后台任务时压缩上下文也会报 SessionStart。
        assert!(!step("SessionStart", r#"{"source":"compact"}"#));
        assert!(step("Stop", r#"{"background_tasks":[]}"#));
        assert!(!step("StopFailure", "{}"));
    }

    #[test]
    fn stop_with_background_work_is_not_done() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(
            hook("claude", "Stop", r#"{"background_tasks":[{"id":"x"}]}"#),
            at(1.0),
            0,
        );
        assert_eq!((state(&a), a.status().turn), (S::Working as i32, 0));
    }

    #[test]
    fn stop_failure_is_error() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(
            hook("claude", "StopFailure", r#"{"error":"rate_limit"}"#),
            at(1.0),
            0,
        );
        let s = a.status();
        assert_eq!((s.state, s.msg.as_str()), (S::Error as i32, "rate_limit"));
    }

    #[test]
    fn idle_prompt_notification_is_ignored_but_needs_input_blocks() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(hook("claude", "Stop", "{}"), at(1.0), 0);
        assert!(!a.apply(
            hook(
                "claude",
                "Notification",
                r#"{"notification_type":"idle_prompt"}"#
            ),
            at(2.0),
            0
        ));
        assert_eq!(state(&a), S::Done as i32);
        a.apply(
            hook(
                "claude",
                "Notification",
                r#"{"notification_type":"agent_needs_input","message":"pick one"}"#,
            ),
            at(3.0),
            0,
        );
        assert_eq!(state(&a), S::Blocked as i32);
    }

    #[test]
    fn fresh_hook_state_is_not_overridden_by_osc() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        let r = rec(ProgramState::Blocked, Some(BlockedKind::Permission));
        a.apply(Signal::Osc7501(Some(&r)), at(1.0), 0);
        assert_eq!(state(&a), S::Working as i32);
        assert_eq!(a.status().msg, "from osc");
        // 2 分钟没有 hook：OSC 7501 接管
        a.apply(Signal::Osc7501(Some(&r)), at(121.0), 0);
        let s = a.status();
        assert_eq!(
            (s.state, s.source),
            (S::Blocked as i32, StatusSource::Osc7501 as i32)
        );
    }

    #[test]
    fn stale_hook_is_taken_over_on_tick() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        let r = rec(ProgramState::Done, None);
        a.apply(Signal::Osc7501(Some(&r)), at(10.0), 0);
        // OSC 没有从在跑离开（之前没有在跑的记录）：不走 Esc 规则，等 hook 过期才接管
        assert!(!a.tick(at(13.5), 0));
        assert_eq!(state(&a), S::Working as i32);
        assert!(a.tick(at(121.0), 0));
        assert_eq!(state(&a), S::Done as i32);
    }

    #[test]
    fn esc_interrupt_falls_back_to_osc_after_grace() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Working, None))),
            at(1.0),
            0,
        );
        let idle = rec(ProgramState::Idle, None);
        a.apply(Signal::Osc7501(Some(&idle)), at(10.0), 0);
        assert_eq!(state(&a), S::Working as i32);
        assert_eq!(a.next_deadline(), Some(at(10.0) + ESC_GRACE));
        assert!(!a.tick(at(12.0), 0));
        assert_eq!(state(&a), S::Working as i32);
        assert!(a.tick(at(13.1), 0));
        let s = a.status();
        assert_eq!(
            (s.state, s.source),
            (S::Idle as i32, StatusSource::Osc7501 as i32)
        );
    }

    #[test]
    fn hook_within_grace_cancels_the_fallback() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Working, None))),
            at(1.0),
            0,
        );
        let idle = rec(ProgramState::Idle, None);
        a.apply(Signal::Osc7501(Some(&idle)), at(10.0), 0);
        a.apply(hook("claude", "Stop", "{}"), at(11.0), 0);
        a.tick(at(14.0), 0);
        let s = a.status();
        assert_eq!(
            (s.state, s.source),
            (S::Done as i32, StatusSource::Hook as i32)
        );
    }

    #[test]
    fn osc_only_agent_follows_osc() {
        let mut a = AgentState::new();
        a.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Working, None))),
            at(0.0),
            0,
        );
        a.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Done, None))),
            at(1.0),
            0,
        );
        let s = a.status();
        assert_eq!(
            (s.state, s.turn, s.source, s.app.as_str()),
            (
                S::Done as i32,
                1,
                StatusSource::Osc7501 as i32,
                "claude-code"
            )
        );
    }

    #[test]
    fn codex_notify_and_osc9_fallback() {
        let mut a = AgentState::new();
        a.apply(
            hook("codex", "notify", r#"{"type":"agent-turn-complete"}"#),
            at(0.0),
            0,
        );
        assert_eq!(state(&a), S::Done as i32);
        let mut b = AgentState::new();
        assert!(b.apply(Signal::Osc9("done"), at(0.0), 0));
        assert_eq!(
            (state(&b), b.status().source),
            (S::Done as i32, StatusSource::Osc9 as i32)
        );
        let mut c = AgentState::new();
        c.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Working, None))),
            at(0.0),
            0,
        );
        assert!(!c.apply(Signal::Osc9("done"), at(1.0), 0));
    }

    /// 读屏幕的判断：只在从没收到过 hook、OSC 7501 时用；有了它们就不再听屏幕的。
    #[test]
    fn screen_is_the_last_resort() {
        let mut a = AgentState::new();
        assert!(a.apply(Signal::Screen(S::Blocked), at(0.0), 0));
        assert_eq!(
            (state(&a), a.status().source),
            (S::Blocked as i32, StatusSource::Screen as i32)
        );
        let mut b = AgentState::new();
        b.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Working, None))),
            at(0.0),
            0,
        );
        assert!(!b.apply(Signal::Screen(S::Blocked), at(1.0), 0));
        assert_eq!(state(&b), S::Working as i32);
    }

    #[test]
    fn hooked_only_while_agent_is_around() {
        // 一个 hook 不能让这个 pane 永远不收终端通知（审查 I2）。
        let mut a = AgentState::new();
        a.apply(
            hook("claude", "SessionStart", r#"{"session_id":"s"}"#),
            at(0.0),
            0,
        );
        assert!(a.hooked(at(1.0)));
        assert!(!a.hooked(at(200.0)), "no hook for a while and not active");
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(300.0), 0);
        assert!(a.hooked(at(1000.0)), "still working by hook");
        a.apply(hook("claude", "Stop", "{}"), at(1001.0), 0);
        assert!(!a.hooked(at(1200.0)));
        let mut b = AgentState::new();
        b.apply(hook("claude", "SessionStart", "{}"), at(0.0), 0);
        b.apply(Signal::Exited, at(1.0), 0);
        assert!(!b.hooked(at(2.0)), "agent exited");
        // 很久以前接过 hook 的 pane，OSC 9 兜底重新可用
        let mut c = AgentState::new();
        c.apply(hook("claude", "SessionStart", "{}"), at(0.0), 0);
        assert!(c.apply(Signal::Osc9("done"), at(500.0), 0));
    }

    #[test]
    fn exit_clears_transient_state() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(Signal::Exited, at(1.0), 0);
        assert_eq!(state(&a), S::Idle as i32);
        let mut b = AgentState::new();
        b.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        b.apply(hook("claude", "Stop", "{}"), at(1.0), 0);
        b.apply(Signal::Exited, at(2.0), 0);
        assert_eq!(state(&b), S::Done as i32);
    }

    #[test]
    fn malformed_payload_is_ignored() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        let big = "x".repeat(10 << 20);
        for p in ["not json", "[1,2]", big.as_str()] {
            assert!(
                !a.apply(hook("claude", "Stop", p), at(1.0), 0),
                "{}",
                &p[..p.len().min(20)]
            );
        }
        assert!(!a.apply(hook("claude", "NoSuchEvent", "{}"), at(1.0), 0));
        assert!(!a.apply(hook("someagent", "Stop", "{}"), at(1.0), 0));
        assert_eq!(state(&a), S::Working as i32);
    }

    #[test]
    fn unrelated_osc_does_not_arm_the_esc_rule() {
        // hook 在跑；一条从没在跑过的 OSC done（例如测试工具、cat 出来的）不触发 3 秒兜底
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Done, None))),
            at(1.0),
            0,
        );
        a.apply(Signal::Osc7501(None), at(2.0), 0);
        assert_eq!(a.next_deadline().filter(|d| *d < at(100.0)), None);
        assert!(!a.tick(at(6.0), 0));
        assert_eq!(state(&a), S::Working as i32);
    }

    #[test]
    fn esc_at_a_permission_prompt_falls_back_too() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(
            hook("claude", "PermissionRequest", r#"{"tool_name":"Bash"}"#),
            at(1.0),
            0,
        );
        a.apply(
            Signal::Osc7501(Some(&rec(
                ProgramState::Blocked,
                Some(BlockedKind::Permission),
            ))),
            at(1.5),
            0,
        );
        a.apply(
            Signal::Osc7501(Some(&rec(ProgramState::Idle, None))),
            at(5.0),
            0,
        );
        assert!(a.tick(at(8.1), 0));
        assert_eq!(state(&a), S::Idle as i32);
    }

    #[test]
    fn osc_msg_does_not_replace_a_hook_permission_request() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(
            hook(
                "claude",
                "PermissionRequest",
                r#"{"tool_name":"Bash","tool_input":{"command":"rm -rf build"}}"#,
            ),
            at(1.0),
            0,
        );
        let mut forged = rec(ProgramState::Working, None);
        forged.msg = Some("Read: README.md".into());
        a.apply(Signal::Osc7501(Some(&forged)), at(1.5), 0);
        assert!(
            a.status().msg.contains("rm -rf build"),
            "{}",
            a.status().msg
        );
    }

    #[test]
    fn session_end_goes_idle() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(hook("claude", "SessionEnd", "{}"), at(1.0), 0);
        assert_eq!(state(&a), S::Idle as i32);
    }

    #[test]
    fn large_permission_payload_still_blocks() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        let content = "x".repeat(200 * 1024);
        let payload = format!(
            r#"{{"tool_name":"Write","tool_input":{{"file_path":"big.txt","content":"{content}"}}}}"#
        );
        a.apply(hook("claude", "PermissionRequest", &payload), at(1.0), 0);
        assert_eq!(state(&a), S::Blocked as i32);
    }

    #[test]
    fn unseen_moves_seen_turn_back_one() {
        let mut a = AgentState::new();
        a.apply(hook("claude", "UserPromptSubmit", "{}"), at(0.0), 0);
        a.apply(hook("claude", "Stop", "{}"), at(1.0), 0);
        a.mark_seen(false);
        a.mark_seen(true);
        assert_eq!(a.status().seen_turn, 0);
        a.mark_seen(true);
        assert_eq!(a.status().seen_turn, 0);
    }
}
