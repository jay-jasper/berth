//! 快捷命令的弹层（规格 E）：选一条、填参数、（仓库的）看过全文批准，然后在新的 pane 里跑。纯逻辑与表单。

use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, Form, Item, Submit, hidden};
use term_proto::msg::{CommandValue, CommandsReply, RepoCommand, RunCommand, SavedCommand};

use crate::sidebar::clean;

/// 批准之前最多显示多少行；更长的到终端里看全了再批准。
const MAX_LINES: usize = 20;
/// 列表里最多几条；更多的用命令行。
const MAX_SHOWN: usize = 20;
const PICK: &str = "command.pick.";
const RUN: &str = "command.run";
const APPROVE: &str = "command.approve";
const BACK: &str = "command.back";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Palette {
    /// 哪一次打开的：应答只交给发出它的那个弹层。
    pub id: u64,
    /// 从哪个 pane 打开的：用它的当前目录。
    pub pane: String,
    /// None = 还在取。
    list: Option<Vec<SavedCommand>>,
    warnings: Vec<String>,
    picked: Option<usize>,
    /// 发出去的那一次，还没有结果或者等批准。
    sent: Option<RunCommand>,
    /// 上次填的：没跑成的时候接着改。
    filled: Vec<CommandValue>,
    pending: Option<RepoCommand>,
    problem: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// 只是换了一页。
    Redraw,
    Run(RunCommand),
    Close,
}

/// 一次应答之后怎么办。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    Redraw,
    /// 跑起来了，在这个 pane 里。
    Started(String),
}

impl Palette {
    pub fn new(id: u64, pane: String) -> Palette {
        Palette {
            id,
            pane,
            ..Default::default()
        }
    }

    pub fn reply(&mut self, r: Result<CommandsReply, String>) -> Next {
        self.problem.clear();
        match r {
            Err(why) => {
                self.problem = why;
                self.list.get_or_insert_default();
                (self.sent, self.pending) = (None, None);
            }
            Ok(r) if !r.pane.is_empty() => return Next::Started(r.pane),
            // 批准过了又要批准：看的时候命令变了，给他看新的。
            Ok(CommandsReply {
                pending: Some(ask), ..
            }) => {
                if self.sent.as_ref().is_some_and(|r| !r.approve.is_empty()) {
                    self.problem = tr!("命令刚刚变了，这是新的").into();
                }
                self.pending = Some(ask);
            }
            Ok(r) => (self.list, self.warnings) = (Some(r.commands), r.warnings),
        }
        Next::Redraw
    }

    /// 在挑命令那一页（还没选、没在等、没在批准）：这时显示命令面板，不显示表单。
    pub fn picking(&self) -> bool {
        self.picked.is_none() && self.sent.is_none() && self.pending.is_none()
    }

    /// 快捷命令单子：(名字, 来源 `user` / `repo`)；None = 还在取。
    pub fn commands(&self) -> Option<Vec<(String, String)>> {
        Some(
            self.list
                .as_ref()?
                .iter()
                .map(|c| (c.name.clone(), c.source.clone()))
                .collect(),
        )
    }

    /// 取单子出了错（原因）、或者有警告（第一条）：写在面板里。
    pub fn note(&self) -> Option<String> {
        match self.problem.is_empty() {
            false => Some(self.problem.clone()),
            true => self.warnings.first().cloned(),
        }
    }

    /// 单子里叫 `name`、来自 `source` 的那条在第几个。
    pub fn index_of(&self, source: &str, name: &str) -> Option<usize> {
        self.list
            .as_ref()?
            .iter()
            .position(|c| c.source == source && c.name == name)
    }

    /// 在命令面板里选了第 `n` 条：同表单里点了它。
    pub fn pick(&mut self, n: usize) -> Option<Step> {
        self.submit(&Submit {
            action: format!("{PICK}{n}"),
            values: Default::default(),
        })
    }

    fn command(&self) -> Option<&SavedCommand> {
        self.list.as_ref()?.get(self.picked?)
    }

    fn run(&mut self, args: Vec<CommandValue>) -> Option<Step> {
        let c = self.command()?;
        let run = RunCommand {
            name: c.name.clone(),
            source: c.source.clone(),
            args,
            approve: String::new(),
        };
        self.sent = Some(run.clone());
        Some(Step::Run(run))
    }

    /// 弹层上的一个动作；不认识的不理。
    pub fn submit(&mut self, s: &Submit) -> Option<Step> {
        // 正在等应答：只能关掉。
        let waiting = self.sent.is_some() && self.pending.is_none();
        match s.action.as_str() {
            CANCEL => Some(Step::Close),
            _ if waiting => None,
            BACK => {
                (self.picked, self.pending, self.sent) = (None, None, None);
                self.problem.clear();
                Some(Step::Redraw)
            }
            APPROVE if self.too_long() => None,
            APPROVE => {
                let (ask, mut run) = (self.pending.take()?, self.sent.clone()?);
                run.approve = ask.hash;
                self.sent = Some(run.clone());
                Some(Step::Run(run))
            }
            RUN if self.pending.is_none() => {
                let args = self.command()?.args.iter();
                let value = |name: &str| CommandValue {
                    name: name.into(),
                    value: s.text(&format!("arg:{name}")),
                };
                let args: Vec<CommandValue> = args.map(|a| value(&a.name)).collect();
                self.problem.clear();
                self.filled = args.clone();
                self.run(args)
            }
            other => {
                let n: usize = other.strip_prefix(PICK)?.parse().ok()?;
                let c = self.list.as_ref()?.get(n)?;
                let ready = c.args.is_empty();
                self.picked = Some(n);
                self.filled.clear();
                self.problem.clear();
                match ready {
                    true => self.run(Vec::new()),
                    false => Some(Step::Redraw),
                }
            }
        }
    }

    /// 全文显示不下：不在这里批准。
    fn too_long(&self) -> bool {
        let lines = |a: &RepoCommand| a.text.lines().count();
        self.pending.as_ref().is_some_and(|a| lines(a) > MAX_LINES)
    }

    pub fn form(&self) -> Form {
        let lines = |text: &str| -> Vec<Item> {
            let shown = text.lines().take(MAX_LINES);
            // 看不见的字符解析时就不收；万一有，画成「·」，不能悄悄去掉。
            let mark = |c| match c {
                '\t' => ' ',
                c if hidden(c) => '·',
                c => c,
            };
            shown
                .map(|l| Item::Text(l.chars().map(mark).collect()))
                .collect()
        };
        let (id, title, items, yes) = if let Some(ask) = &self.pending {
            let mut items = vec![Item::Danger(
                tr!("这条命令来自仓库的 berth.toml，第一次运行（或改过之后）要你同意：").into(),
            )];
            items.extend(lines(&ask.text));
            let long = self.too_long();
            if long {
                let how = tr!("……太长，没有显示全：在终端里用 berth run 看过全文再批准");
                items.push(Item::Danger(how.into()));
            }
            let yes = (!long).then_some((tr!("批准并运行"), APPROVE));
            // 哈希进 id：换成新的一份时是一张新的表单。
            (
                format!("command-ok-{}", ask.hash),
                tr!("运行仓库的命令？").into(),
                items,
                yes,
            )
        } else if let Some(c) = self.command() {
            let mut items = lines(&c.run);
            for a in &c.args {
                let key = format!("arg:{}", a.name);
                let filled = self.filled.iter().find(|v| v.name == a.name);
                let first = filled.map(|v| v.value.clone()).or(a.default.clone());
                if a.options.is_empty() {
                    items.push(Item::Input {
                        key,
                        label: clean(&a.name),
                        initial: first.unwrap_or_default(),
                    });
                } else {
                    items.push(Item::Muted(clean(&a.name)));
                    items.push(Item::Choice {
                        key,
                        options: a.options.iter().map(|o| (o.clone(), clean(o))).collect(),
                        selected: first.unwrap_or_else(|| a.options[0].clone()),
                    });
                }
            }
            let id = format!("command-{}", self.picked.unwrap_or_default());
            (id, clean(&c.name), items, Some((tr!("运行"), RUN)))
        } else {
            let mut items = Vec::new();
            match &self.list {
                None => items.push(Item::Muted(tr!("正在取…").into())),
                Some(l) if l.is_empty() => {
                    items.push(Item::Muted(
                        tr!("还没有命令。在 config.toml 或仓库的 berth.toml 里写：").into(),
                    ));
                    for l in [
                        "[[commands]]",
                        tr!("name = \"跑测试\""),
                        "run = \"cargo test {{name}}\"",
                    ] {
                        items.push(Item::Text(l.into()));
                    }
                }
                Some(l) => {
                    for (i, c) in l.iter().take(MAX_SHOWN).enumerate() {
                        let from = if c.source == "repo" {
                            tr!("（仓库）")
                        } else {
                            ""
                        };
                        let run = c.run.lines().next().unwrap_or_default();
                        let run: String = clean(run).chars().take(50).collect();
                        items.push(Item::Pick {
                            label: tr!(
                                "{v}{from}　{run}",
                                v = clean(&c.name),
                                from = from,
                                run = run
                            ),
                            action: format!("{PICK}{i}"),
                            current: false,
                        });
                    }
                    if l.len() > MAX_SHOWN {
                        let more = l.len() - MAX_SHOWN;
                        items.push(Item::Muted(tr!(
                            "……还有 {more} 条：用 berth run",
                            more = more
                        )));
                    }
                }
            }
            items.extend(self.warnings.iter().take(3).map(|w| Item::Muted(clean(w))));
            ("command-list".into(), tr!("运行命令").into(), items, None)
        };
        let mut buttons = vec![Button::new(tr!("取消"), CANCEL)];
        if self.picked.is_some() {
            buttons.push(Button::new(tr!("返回"), BACK));
        }
        let mut submit = String::new();
        if let Some((label, action)) = yes {
            buttons.push(Button::new(label, action));
            // 批准不能靠随手一个回车。
            if action == RUN {
                submit = action.into();
            }
        }
        Form {
            id,
            title,
            items,
            status: (!self.problem.is_empty()).then(|| (clean(&self.problem), true)),
            buttons,
            submit,
            submit_shift: String::new(),
            change: String::new(),
            keys: Vec::new(),
            bottom: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_proto::msg::CommandArg;

    fn press(p: &mut Palette, action: &str, edited: &[(&str, &str)]) -> Option<Step> {
        let edited = edited
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let values = p.form().values(&edited);
        p.submit(&Submit {
            action: action.into(),
            values,
        })
    }

    fn opened() -> Palette {
        let mut p = Palette::new(1, "p1".into());
        assert!(matches!(&p.form().items[..], [Item::Muted(m)] if m.contains("正在取")));
        let arg = |name: &str, options: &[&str], default: Option<&str>| CommandArg {
            name: name.into(),
            options: options.iter().map(|o| o.to_string()).collect(),
            default: default.map(String::from),
        };
        let list = vec![
            SavedCommand {
                name: "make".into(),
                run: "make".into(),
                source: "user".into(),
                args: vec![],
            },
            SavedCommand {
                name: "test".into(),
                run: "cargo test -p {{crate}} {{name}}".into(),
                source: "repo".into(),
                args: vec![arg("crate", &["a", "b"], None), arg("name", &[], Some(""))],
            },
        ];
        let r = CommandsReply {
            commands: list,
            ..Default::default()
        };
        assert_eq!(p.reply(Ok(r)), Next::Redraw);
        p
    }

    fn args(s: Option<Step>) -> Vec<(String, String)> {
        match s {
            Some(Step::Run(r)) => r.args.into_iter().map(|a| (a.name, a.value)).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn fetch_error_becomes_note() {
        let mut p = Palette::new(1, "p".into());
        p.reply(Err("连不上 daemon".into()));
        assert_eq!(p.note().as_deref(), Some("连不上 daemon"));
        assert_eq!(p.commands().map(|c| c.len()), Some(0));
    }

    #[test]
    fn back_returns_to_palette() {
        let mut p = opened();
        assert!(p.picking());
        assert_eq!(p.pick(1), Some(Step::Redraw));
        assert!(!p.picking());
        p.submit(&Submit {
            action: BACK.into(),
            values: Default::default(),
        });
        assert!(p.picking());
    }

    #[test]
    fn commands_arrive_without_moving_selection() {
        let p = Palette::new(1, "p".into());
        assert!(p.picking() && p.commands().is_none());
        let p = opened();
        let names: Vec<String> = p.commands().unwrap().into_iter().map(|c| c.0).collect();
        assert_eq!(names, ["make", "test"]);
    }

    #[test]
    fn a_command_without_arguments_runs_at_once() {
        let mut p = opened();
        assert_eq!(args(press(&mut p, "command.pick.0", &[])), []);
        // 等应答时不能再来一次。
        assert_eq!(press(&mut p, "command.pick.0", &[]), None);
        let started = CommandsReply {
            pane: "p9".into(),
            ..Default::default()
        };
        assert_eq!(p.reply(Ok(started)), Next::Started("p9".into()));
        assert_eq!(press(&mut p, CANCEL, &[]), Some(Step::Close));
    }

    #[test]
    fn arguments_are_filled_in_and_mistakes_can_be_fixed() {
        let mut p = opened();
        assert_eq!(press(&mut p, "command.pick.1", &[]), Some(Step::Redraw));
        assert_eq!(p.form().submit, RUN);
        let got = args(press(&mut p, RUN, &[("arg:name", "x y")]));
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(got, [pair("crate", "a"), pair("name", "x y")]);
        p.reply(Err("没连上".into()));
        assert_eq!(p.form().status, Some(("没连上".into(), true)));
        // 填过的还在。
        assert_eq!(args(press(&mut p, RUN, &[])), got);
        p.reply(Err("x".into()));
        assert_eq!(press(&mut p, BACK, &[]), Some(Step::Redraw));
        assert_eq!(p.form().id, "command-list");
        assert_eq!(press(&mut p, "command.pick.7", &[]), None);
    }

    #[test]
    fn a_repo_command_is_shown_before_it_is_approved() {
        let mut p = opened();
        press(&mut p, "command.pick.1", &[]);
        press(&mut p, RUN, &[("arg:crate", "b")]);
        let ask = |hash: &str| CommandsReply {
            pending: Some(RepoCommand {
                kind: "command:test".into(),
                text: "cargo\ttest\n\u{202e}x".into(),
                hash: hash.into(),
            }),
            ..Default::default()
        };
        p.reply(Ok(ask("h1")));
        let f = p.form();
        assert!(f.items.contains(&Item::Text("cargo test".into())));
        assert!(f.items.contains(&Item::Text("·x".into())));
        assert_eq!(f.submit, "", "Enter must not approve");
        let Some(Step::Run(run)) = press(&mut p, APPROVE, &[]) else {
            panic!()
        };
        assert_eq!(
            (run.approve.as_str(), run.args[0].value.as_str()),
            ("h1", "b")
        );
        // 又变了：给他看新的一份，不顺带批准。
        assert_eq!(press(&mut p, APPROVE, &[]), None);
        p.reply(Ok(ask("h2")));
        assert!(p.form().status.unwrap().0.contains("变了"));
        let Some(Step::Run(run)) = press(&mut p, APPROVE, &[]) else {
            panic!()
        };
        assert_eq!(run.approve, "h2");
        // 显示不全的不能在这里批准。
        let mut long = ask("h3");
        long.pending.as_mut().unwrap().text = "x\n".repeat(MAX_LINES + 1);
        p.reply(Ok(long));
        let f = p.form();
        assert!(!f.buttons.iter().any(|b| b.action == APPROVE));
        assert_eq!(press(&mut p, APPROVE, &[]), None);
    }
}
