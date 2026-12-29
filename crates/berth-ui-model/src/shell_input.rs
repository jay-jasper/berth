//! 现代输入框（终端像 Mac 的 spec B4–B6）：shell 在等输入时 pane 底下出现的输入框。
//! 点选、选中、多行、撤销交给外壳的多行输入框；这里管：交给 shell 的字、历史（↑↓）、补全的候选（Tab）、
//! 灰色的自动建议（→ 接受）、`#` 开头的一句话交给 agent 写命令。

/// 框里的输入（外壳与 app 交来的）。
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// 框里的字或光标变了（UTF-16 的光标位置）。`rev` 是哪一个框报的；换掉的框晚到的不算。
    Typed {
        rev: u64,
        text: String,
        caret: usize,
    },
    /// 回车：执行。
    Send,
    /// ↑ / ↓：在历史里翻（框是空的或者正在翻时）、在候选里挑。
    Up,
    Down,
    /// Tab：要补全（有候选时是挑中的那个）。
    Tab,
    /// 点了第几个候选：填上它。
    Pick(usize),
    /// → 在行尾：接受灰色的建议。
    AcceptGhost,
    /// Esc：收起候选；没有候选就清空。
    Escape,
    /// 这台机器上执行过的命令（新的在前），自动建议与 ↑ 用。
    History(Vec<String>),
    /// 补全的候选：替换从 `from`（字节位置）到光标的那一段。`asked` 是要的时候的字（字变了就作废）。
    Completions {
        asked: String,
        from: usize,
        items: Vec<String>,
    },
    /// agent 写好的命令：填进框里（不执行）。
    Written(Result<String, String>),
    /// ⌃R 搜到、挑中的历史：填进框里（不执行）。
    Fill(String),
    /// 切到 Agent 模式（true）/ 终端模式：Agent 模式下回车把这句话交给 agent 写命令。
    SetAgent(bool),
    /// ⌘↩：只这一句交给 agent 写命令（不换模式）。
    SendAgent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// 交给 shell：清掉 shell 行编辑里的字，整段粘贴，回车。
    Run(String),
    /// 同 `Run`，但这是 agent 写的、原样没改过的命令（命令块带 ✦，界面重做 spec §5.1）。
    RunAgent(String),
    /// 要补全：字和光标（字节位置）。
    Complete {
        text: String,
        caret: usize,
    },
    /// 交给 agent：一句话（`#` 后面的）。
    AskAgent(String),
    Redraw,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// 换了就换一个新的输入框，从 `text` 与 `caret`（UTF-16）开始。
    pub rev: u64,
    pub text: String,
    pub caret: usize,
    /// 灰色的建议：接在字后面的那一截。
    pub ghost: String,
    pub picks: Vec<String>,
    pub current: usize,
    /// 上下键现在归我们（有候选、或在翻历史、或框是空的）。
    pub arrows: bool,
    /// (一句话, 是不是错误)。
    pub status: (String, bool),
    /// Agent 模式（回车交给 agent 写命令）。
    pub agent: bool,
}

#[derive(Debug, Default)]
pub struct ShellInput {
    text: String,
    /// 字节位置。
    caret: usize,
    rev: u64,
    /// 框从哪里开始（`rev` 变时才变）。
    start: (String, usize),
    history: Vec<String>,
    /// 正在翻历史：第几条；翻之前的草稿。
    browsing: Option<(usize, String)>,
    picks: Vec<String>,
    pick_at: usize,
    /// 候选替换的起点（字节）。
    pick_from: usize,
    status: (String, bool),
    /// 正在等 agent。
    asking: bool,
    /// agent 刚写回来的命令（框里的字还和它一样时，执行出 `RunAgent`）。
    from_agent: Option<String>,
    /// Agent 模式。
    agent: bool,
}

/// UTF-16 位置 → 字节位置。
fn byte_at(s: &str, utf16: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= utf16 {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

impl ShellInput {
    /// 把一句话交给 agent 写命令（正在等上一句时不再发）。
    fn ask_agent(&mut self, ask: String) -> Vec<Output> {
        if self.asking {
            return Vec::new();
        }
        self.asking = true;
        self.status = (berth_i18n::tr!("正在让 agent 写命令…").into(), false);
        vec![Output::AskAgent(ask), Output::Redraw]
    }

    pub fn view(&self) -> View {
        View {
            rev: self.rev,
            text: self.start.0.clone(),
            caret: utf16_len(&self.start.0[..self.start.1.min(self.start.0.len())]),
            ghost: self.ghost(),
            picks: self.picks.clone(),
            current: self.pick_at,
            arrows: !self.picks.is_empty() || self.browsing.is_some() || self.text.is_empty(),
            agent: self.agent,
            status: self.status.clone(),
        }
    }

    /// 灰色的建议：光标在行尾时，历史里最近一条以框里的字开头的命令剩下的那截。
    pub fn ghost(&self) -> String {
        if self.text.trim().is_empty() || self.caret != self.text.len() || self.text.contains('\n')
        {
            return String::new();
        }
        self.history
            .iter()
            .find(|h| h.len() > self.text.len() && h.starts_with(&self.text))
            .map(|h| h[self.text.len()..].to_string())
            .unwrap_or_default()
    }

    /// 换一个框：从 `text`、光标在最后开始。
    fn remount(&mut self, text: String) {
        self.caret = text.len();
        self.start = (text.clone(), text.len());
        self.text = text;
        self.rev += 1;
    }

    pub fn handle(&mut self, input: Input) -> Vec<Output> {
        let mut out = Vec::new();
        match input {
            Input::Typed { rev, text, caret } => {
                if rev != self.rev {
                    return out;
                }
                let changed = text != self.text;
                self.caret = byte_at(&text, caret);
                self.text = text;
                if changed {
                    self.browsing = None;
                    self.picks.clear();
                    self.status = (String::new(), false);
                }
                out.push(Output::Redraw);
            }
            Input::Send => {
                if !self.picks.is_empty() {
                    return self.handle(Input::Tab);
                }
                let text = self.text.trim_end().to_string();
                if text.trim().is_empty() {
                    // 空着回车：照样交给 shell（换一行新的提示符，和普通终端一样）。
                    out.push(Output::Run(String::new()));
                    return out;
                }
                // `#` 开头、或者 Agent 模式（agent 刚写回来的那条除外）：交给 agent 写命令。
                // agent 刚写回来的（改过也算）：回车就执行。
                let from_agent = self.from_agent.is_some();
                let ask = match text.strip_prefix('#') {
                    Some(a) => Some(a.trim().to_string()),
                    None if self.agent && !from_agent && !text.starts_with('!') => {
                        Some(text.clone())
                    }
                    None => None,
                };
                if let Some(ask) = ask {
                    return self.ask_agent(ask);
                }
                // Agent 模式里 `!` 开头：跳过 agent 直接执行。
                let text = match text.strip_prefix('!') {
                    Some(cmd) if self.agent && !from_agent => cmd.trim_start().to_string(),
                    _ => text,
                };
                // 只有一个 `!`：和空着回车一样，不往历史里记空的。
                if text.is_empty() {
                    self.remount(String::new());
                    out.push(Output::Run(String::new()));
                    return out;
                }
                self.history.retain(|h| *h != text);
                self.history.insert(0, text.clone());
                self.browsing = None;
                self.remount(String::new());
                match self.from_agent.take() {
                    Some(a) if a == text => out.push(Output::RunAgent(text)),
                    _ => out.push(Output::Run(text)),
                }
                out.push(Output::Redraw);
            }
            Input::Up | Input::Down => {
                let up = input == Input::Up;
                if !self.picks.is_empty() {
                    let n = self.picks.len();
                    self.pick_at = match up {
                        true => (self.pick_at + n - 1) % n,
                        false => (self.pick_at + 1) % n,
                    };
                    out.push(Output::Redraw);
                    return out;
                }
                let at = match (&self.browsing, up) {
                    (None, true) if self.text.is_empty() || !self.text.contains('\n') => Some(0),
                    (Some((i, _)), true) => Some(i + 1),
                    (Some((0, _)), false) => None,
                    (Some((i, _)), false) => Some(i - 1),
                    _ => return out,
                };
                match at {
                    Some(i) if i < self.history.len() => {
                        let draft = match self.browsing.take() {
                            Some((_, d)) => d,
                            None => self.text.clone(),
                        };
                        self.browsing = Some((i, draft));
                        self.remount(self.history[i].clone());
                    }
                    Some(_) => return out,
                    None => {
                        let draft = self.browsing.take().map(|(_, d)| d).unwrap_or_default();
                        self.remount(draft);
                    }
                }
                out.push(Output::Redraw);
            }
            Input::Tab => {
                if let Some(pick) = self.picks.get(self.pick_at).cloned() {
                    let tail = self.text[self.caret..].to_string();
                    let mut text = self.text[..self.pick_from.min(self.text.len())].to_string();
                    text.push_str(&pick);
                    let caret = text.len();
                    text.push_str(&tail);
                    self.picks.clear();
                    self.start = (text.clone(), caret);
                    self.text = text;
                    self.caret = caret;
                    self.rev += 1;
                    out.push(Output::Redraw);
                    return out;
                }
                out.push(Output::Complete {
                    text: self.text.clone(),
                    caret: self.caret,
                });
            }
            Input::Pick(i) => {
                if i < self.picks.len() {
                    self.pick_at = i;
                    return self.handle(Input::Tab);
                }
            }
            Input::AcceptGhost => {
                let ghost = self.ghost();
                if ghost.is_empty() {
                    return out;
                }
                let text = format!("{}{ghost}", self.text);
                self.remount(text);
                out.push(Output::Redraw);
            }
            Input::Escape => {
                if !self.picks.is_empty() {
                    self.picks.clear();
                } else {
                    self.browsing = None;
                    self.remount(String::new());
                }
                self.status = (String::new(), false);
                out.push(Output::Redraw);
            }
            Input::History(h) => {
                self.history = h;
                out.push(Output::Redraw);
            }
            Input::Completions { asked, from, items } => {
                if asked != self.text[..self.caret.min(self.text.len())] {
                    return out;
                }
                match items.as_slice() {
                    [] => self.status = (berth_i18n::tr!("没有可补全的").into(), false),
                    // 只有一个：直接填上。
                    [only] => {
                        self.picks = vec![only.clone()];
                        self.pick_at = 0;
                        self.pick_from = from;
                        return self.handle(Input::Tab);
                    }
                    _ => {
                        self.picks = items;
                        self.pick_at = 0;
                        self.pick_from = from;
                    }
                }
                out.push(Output::Redraw);
            }
            Input::SetAgent(on) => {
                self.agent = on;
                out.push(Output::Redraw);
            }
            Input::SendAgent => {
                let text = self.text.trim().to_string();
                if text.is_empty() {
                    return out;
                }
                let ask = text
                    .strip_prefix('#')
                    .map_or(text.clone(), |a| a.trim().to_string());
                return self.ask_agent(ask);
            }
            Input::Fill(text) => {
                self.browsing = None;
                self.picks.clear();
                self.status = (String::new(), false);
                self.remount(text);
                out.push(Output::Redraw);
            }
            Input::Written(r) => {
                self.asking = false;
                match r {
                    Ok(cmd) => {
                        self.status = (berth_i18n::tr!("agent 写的，看一下再按回车").into(), false);
                        // agent 回来的：去掉控制字符（回车、ESC……），只留一行能看的字。
                        let clean: String = cmd.chars().filter(|c| !c.is_control()).collect();
                        self.from_agent = Some(clean.trim_end().to_string());
                        self.remount(clean);
                    }
                    Err(why) => self.status = (why, true),
                }
                out.push(Output::Redraw);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Agent 模式：回车把这句话交给 agent 写命令；agent 写回来的命令再回车就执行（不再去问）。
    #[test]
    fn agent_mode_asks_then_runs_what_came_back() {
        let mut s = ShellInput::default();
        s.handle(Input::SetAgent(true));
        assert!(s.view().agent);
        typed(&mut s, "看看哪个目录最大");
        let out = s.handle(Input::Send);
        assert!(out.contains(&Output::AskAgent("看看哪个目录最大".into())));
        s.handle(Input::Written(Ok("du -sh * | sort -h".into())));
        let out = s.handle(Input::Send);
        assert!(out.contains(&Output::RunAgent("du -sh * | sort -h".into())));
    }

    /// Agent 模式：agent 写回来的命令你改了几个字再回车，执行改过的（不再拿去问）。
    #[test]
    fn edited_agent_command_runs() {
        let mut s = ShellInput::default();
        s.handle(Input::SetAgent(true));
        typed(&mut s, "看端口");
        s.handle(Input::Send);
        s.handle(Input::Written(Ok("lsof -i".into())));
        typed(&mut s, "lsof -i :3000");
        let out = s.handle(Input::Send);
        assert!(
            out.contains(&Output::Run("lsof -i :3000".into())),
            "{out:?}"
        );
        // 执行过之后又是新的一句：交给 agent。
        typed(&mut s, "再看内存");
        assert!(
            s.handle(Input::Send)
                .contains(&Output::AskAgent("再看内存".into()))
        );
    }

    /// Agent 模式里 `!` 开头：跳过 agent，直接执行后面的命令（记进历史的是命令本身）。
    #[test]
    fn bang_runs_directly_in_agent_mode() {
        let mut s = ShellInput::default();
        s.handle(Input::SetAgent(true));
        typed(&mut s, "!ls -la");
        let out = s.handle(Input::Send);
        assert!(out.contains(&Output::Run("ls -la".into())), "{out:?}");
        // 终端模式里 `!` 原样交给 shell（bash 的 `!!` 等照常）。
        s.handle(Input::SetAgent(false));
        typed(&mut s, "!!");
        assert!(s.handle(Input::Send).contains(&Output::Run("!!".into())));
    }

    /// 只打一个 `!`：和空着回车一样（换一行提示符），不往历史里记空的。
    #[test]
    fn lone_bang_records_nothing() {
        let mut s = ShellInput::default();
        s.handle(Input::SetAgent(true));
        typed(&mut s, "! ");
        assert!(s.handle(Input::Send).contains(&Output::Run(String::new())));
        assert!(s.history.is_empty(), "{:?}", s.history);
    }

    /// agent 写回来的命令以 `!` 开头（比如 bash 的历史展开）：原样执行，不剥掉。
    #[test]
    fn agent_command_keeps_its_bang() {
        let mut s = ShellInput::default();
        s.handle(Input::SetAgent(true));
        typed(&mut s, "重跑上一条");
        s.handle(Input::Send);
        s.handle(Input::Written(Ok("!!".into())));
        assert!(
            s.handle(Input::Send)
                .contains(&Output::RunAgent("!!".into()))
        );
    }

    /// 终端模式下 ⌘↩：只这一句交给 agent。
    #[test]
    fn send_agent_once_from_shell_mode() {
        let mut s = ShellInput::default();
        typed(&mut s, "列出端口");
        let out = s.handle(Input::SendAgent);
        assert!(out.contains(&Output::AskAgent("列出端口".into())));
        assert!(!s.view().agent);
    }

    fn typed(s: &mut ShellInput, text: &str) {
        let rev = s.view().rev;
        s.handle(Input::Typed {
            rev,
            text: text.into(),
            caret: utf16_len(text),
        });
    }

    /// 回车把整段交给 shell，记进历史；空着回车也交（换一行提示符）。
    #[test]
    fn send_runs_and_remembers() {
        let mut s = ShellInput::default();
        typed(&mut s, "ls -la  ");
        assert_eq!(
            s.handle(Input::Send),
            [Output::Run("ls -la".into()), Output::Redraw]
        );
        assert_eq!(s.view().text, "");
        assert_eq!(s.handle(Input::Send), [Output::Run(String::new())]);
        // ↑ 翻出刚才那条，↓ 回到空的草稿。
        s.handle(Input::Up);
        assert_eq!(s.view().text, "ls -la");
        s.handle(Input::Down);
        assert_eq!(s.view().text, "");
    }

    /// 灰色建议：历史里同前缀的最近一条；→ 接受。
    #[test]
    fn ghost_comes_from_history() {
        let mut s = ShellInput::default();
        s.handle(Input::History(vec!["git status".into(), "git push".into()]));
        typed(&mut s, "git p");
        assert_eq!(s.ghost(), "ush");
        s.handle(Input::AcceptGhost);
        assert_eq!(s.view().text, "git push");
        typed(&mut s, "zz");
        assert_eq!(s.ghost(), "");
    }

    /// Tab：要候选；多个时挑，回车或 Tab 填上（只替换那一个词）；一个时直接填。
    #[test]
    fn tab_completes_the_word() {
        let mut s = ShellInput::default();
        typed(&mut s, "cd sr");
        assert_eq!(
            s.handle(Input::Tab),
            [Output::Complete {
                text: "cd sr".into(),
                caret: 5
            }]
        );
        s.handle(Input::Completions {
            asked: "cd sr".into(),
            from: 3,
            items: vec!["src/".into(), "srv/".into()],
        });
        assert_eq!(s.view().picks, ["src/", "srv/"]);
        s.handle(Input::Down);
        s.handle(Input::Send);
        assert_eq!(s.view().text, "cd srv/");
        // 点第几个就是第几个（不按 ↓ 数，候选多的时候也对）。
        typed(&mut s, "x");
        s.handle(Input::Completions {
            asked: "x".into(),
            from: 0,
            items: (0..20).map(|i| format!("x{i}")).collect(),
        });
        s.handle(Input::Pick(10));
        assert_eq!(s.view().text, "x10");
        // 一个候选：直接填上。
        typed(&mut s, "git chec");
        s.handle(Input::Completions {
            asked: "git chec".into(),
            from: 4,
            items: vec!["checkout ".into()],
        });
        assert_eq!(s.view().text, "git checkout ");
        // 字变了：晚到的候选作废。
        s.handle(Input::Completions {
            asked: "old".into(),
            from: 0,
            items: vec!["x".into(), "y".into()],
        });
        assert!(s.view().picks.is_empty());
    }

    /// `#` 开头：交给 agent；写好的填进框里不执行。
    #[test]
    fn hash_asks_the_agent() {
        let mut s = ShellInput::default();
        typed(&mut s, "# 最大的十个文件");
        assert!(
            s.handle(Input::Send)
                .contains(&Output::AskAgent("最大的十个文件".into()))
        );
        s.handle(Input::Written(Ok("du -ah . | sort -rh | head -10".into())));
        assert_eq!(s.view().text, "du -ah . | sort -rh | head -10");
        assert!(!s.view().status.1);
    }

    /// agent 写的命令原样执行：出 `RunAgent`（命令块带 ✦）；改过一个字就是普通的 `Run`。
    #[test]
    fn run_from_agent_only_when_unchanged() {
        let mut s = ShellInput::default();
        s.handle(Input::Written(Ok("ls -la".into())));
        assert!(
            s.handle(Input::Send)
                .contains(&Output::RunAgent("ls -la".into()))
        );
        s.handle(Input::Written(Ok("ls -la".into())));
        let (rev, _) = (s.view().rev, ());
        s.handle(Input::Typed {
            rev,
            text: "ls -l".into(),
            caret: 5,
        });
        let out = s.handle(Input::Send);
        assert!(out.contains(&Output::Run("ls -l".into())), "{out:?}");
    }
}
