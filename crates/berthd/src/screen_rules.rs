//! 读屏幕的兜底层（N12）：没装 hook、也不发 OSC 7501 的 agent CLI（codex、gemini、opencode、aider……），
//! 从屏幕底部几行认出「在干活」「停下来等批准」。优先级最低：一有 hook 或 OSC 7501 就不再用它。
//! 同一个判断连续两次才算（防抖：画面画到一半时不乱跳）。

use regex::Regex;
use std::sync::OnceLock;
use term_proto::msg::AgentState;

/// 认得的 agent 程序名（前台进程名）。
const AGENTS: [&str; 7] = [
    "codex",
    "gemini",
    "opencode",
    "aider",
    "amp",
    "cursor-agent",
    "qwen",
];

/// 屏幕上看出来的状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guess {
    Working,
    Blocked,
    Idle,
}

impl Guess {
    pub fn state(self) -> AgentState {
        match self {
            Guess::Working => AgentState::Working,
            Guess::Blocked => AgentState::Blocked,
            Guess::Idle => AgentState::Idle,
        }
    }
}

/// 用户自己加的一条规则：哪个程序、哪些正则算「等批准」「在干活」。
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct UserRule {
    pub agent: String,
    #[serde(default)]
    pub blocked: Vec<String>,
    #[serde(default)]
    pub working: Vec<String>,
}

/// 编译好的用户规则（读配置时编译一次；写错的正则记一条警告、跳过）。
#[derive(Clone, Debug)]
pub struct Rule {
    pub agent: String,
    blocked: Vec<Regex>,
    working: Vec<Regex>,
}

impl Rule {
    pub fn compile(r: &UserRule) -> Rule {
        let build = |pats: &[String]| {
            pats.iter()
                .filter_map(|p| match Regex::new(p) {
                    Ok(re) => Some(re),
                    Err(e) => {
                        log::warn!("agent-rules.toml: {}: {p:?}: {e}", r.agent);
                        None
                    }
                })
                .collect()
        };
        Rule {
            agent: r.agent.clone(),
            blocked: build(&r.blocked),
            working: build(&r.working),
        }
    }
}

/// 这个程序归读屏幕管吗（认得的、或者用户为它写了规则）。
pub fn covers(program: &str, user: &[Rule]) -> bool {
    AGENTS.contains(&program) || user.iter().any(|r| r.agent == program)
}

fn builtin() -> &'static (Regex, Regex, Regex) {
    static R: OnceLock<(Regex, Regex, Regex)> = OnceLock::new();
    R.get_or_init(|| {
        (
            // 在干活：这些 CLI 干活时底部都有「按 Esc 打断 / 取消」。
            Regex::new(r"(?i)\besc(ape)?\b[^\n]{0,12}\b(to )?(interrupt|cancel|stop)\b").unwrap(),
            // 等批准：一句问话……
            Regex::new(
                r"(?i)\b(allow|approve|proceed|apply|run|execute|continue|confirm)\b[^\n]*\?",
            )
            .unwrap(),
            // ……加上选项。
            Regex::new(r"(?i)(\byes\b|\by/n\b|\[y/N\]|\(y\)|allow once|always allow|\bapprove\b)")
                .unwrap(),
        )
    })
}

/// 从屏幕底部的几行（`tail`）看 `program` 现在在干什么。用户规则先看（写错的正则跳过）。
pub fn guess(program: &str, tail: &str, user: &[Rule]) -> Guess {
    let hit = |pats: &[Regex]| pats.iter().any(|r| r.is_match(tail));
    for r in user.iter().filter(|r| r.agent == program) {
        if hit(&r.blocked) {
            return Guess::Blocked;
        }
        if hit(&r.working) {
            return Guess::Working;
        }
    }
    let (working, question, choices) = builtin();
    if question.is_match(tail) && choices.is_match(tail) {
        return Guess::Blocked;
    }
    if working.is_match(tail) {
        return Guess::Working;
    }
    Guess::Idle
}

/// 防抖：同一个判断连续出现两次才报。
#[derive(Debug, Default)]
pub struct Debounce {
    last: Option<Guess>,
    reported: Option<Guess>,
}

impl Debounce {
    /// 最近一次看到的还没报出去（要再看一次才知道算不算）。
    pub fn pending(&self) -> bool {
        self.last.is_some() && self.last != self.reported
    }

    /// 这次看到 `g`；该报的时候返回它（和上次报的一样就不再报）。
    pub fn feed(&mut self, g: Guess) -> Option<Guess> {
        let stable = self.last == Some(g);
        self.last = Some(g);
        (stable && self.reported != Some(g)).then(|| {
            self.reported = Some(g);
            g
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_screens_are_blocked() {
        // codex 0.180 里的真实文字（从本机装的程序里找到的）。
        let codex = "  Would you like to run the following command?\n  $ cargo test\n\n› 1. Yes, proceed\n  2. Yes, and don't ask again for this command in this session\n  3. No, and tell Codex what to do differently (esc)";
        assert_eq!(guess("codex", codex, &[]), Guess::Blocked);
        let gemini = "Apply this change?\n● 1. Yes, allow once\n  2. Yes, allow always\n  3. No";
        assert_eq!(guess("gemini", gemini, &[]), Guess::Blocked);
        let aider = "Run shell command? (Y)es/(N)o [Yes]:";
        assert_eq!(guess("aider", aider, &[]), Guess::Blocked);
    }

    #[test]
    fn spinner_lines_are_working_and_plain_prompt_is_idle() {
        assert_eq!(
            guess("codex", "• Working (12s • Esc to interrupt)", &[]),
            Guess::Working
        );
        assert_eq!(
            guess("gemini", "⠼ Thinking… (esc to cancel, 3s)", &[]),
            Guess::Working
        );
        assert_eq!(
            guess("codex", "› Ask Codex to do anything", &[]),
            Guess::Idle
        );
        // 只有问话没有选项（agent 在回答里问了个问题）：不算等批准。
        assert_eq!(
            guess("codex", "Should I also update the tests?", &[]),
            Guess::Idle
        );
    }

    #[test]
    fn user_rules_come_first() {
        let user = vec![Rule::compile(&UserRule {
            agent: "mytool".into(),
            blocked: vec!["WAITING FOR OK".into(), "(".into()],
            working: vec![],
        })];
        assert!(covers("mytool", &user) && covers("codex", &[]) && !covers("vim", &[]));
        assert_eq!(
            guess("mytool", "... WAITING FOR OK ...", &user),
            Guess::Blocked
        );
    }

    #[test]
    fn debounce_needs_two_in_a_row() {
        let mut d = Debounce::default();
        assert_eq!(d.feed(Guess::Working), None);
        assert_eq!(d.feed(Guess::Working), Some(Guess::Working));
        assert_eq!(d.feed(Guess::Working), None, "already reported");
        assert_eq!(d.feed(Guess::Blocked), None);
        assert_eq!(d.feed(Guess::Idle), None);
        assert_eq!(d.feed(Guess::Idle), Some(Guess::Idle));
        assert!(!d.pending(), "stable and reported: no more rechecks");
        d.feed(Guess::Working);
        assert!(d.pending());
    }
}
