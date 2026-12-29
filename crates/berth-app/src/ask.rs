//! 画布要用户确认的几件事（S5a 规格 6.5–6.7），都用侧栏的表单弹层：多行粘贴、程序写剪贴板、打开不寻常的链接。

use crate::sidebar;
use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, CARET, Form, Item, Submit, hidden};

/// 一个窗口同时只有一件在等确认。
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// 程序没开括号粘贴，内容有多行：每个换行都等于按一次回车。
    Paste { pane: String, text: String },
    /// pane 里的程序要写系统剪贴板。
    Clipboard { text: String, primary: bool },
    /// 打开一个地址；`reveal`：是本机的文件，只在文件管理器里显示它。
    Link {
        uri: String,
        why: &'static str,
        reveal: Option<String>,
    },
    /// 机器重启后，进程已经不在的 pane：(id, 怎么写)，与涉及的 agent（S6c）。
    Restore {
        panes: Vec<(String, String)>,
        agents: Vec<String>,
    },
    /// 连接哪台远端（S6e）：配置里的名字。
    Remote { names: Vec<String> },
    /// 给 pane 起名字（pane 命名规格 3.3）：现在起的名字（没有就空）。
    Rename { pane: String, current: String },
    /// 给标签起名字（空 = 回到自动的名字）。
    RenameTab { tab: String, current: String },
    /// agent 的提问（多个问题、多选、要填字的）：在窗口里答。
    FeedForm {
        id: u64,
        questions: Vec<term_proto::msg::FeedQuestion>,
    },
    /// 快捷命令。
    Commands(Box<crate::palette::Palette>),
    /// 外观页。
    Appearance(Box<crate::appearance_page::Page>),
    /// 首次启动的欢迎：现在配置里的语言。
    Welcome { language: String },
    /// 从 issue 开工（ADE F2）：仓库根，开着的 issue（编号, 标题, 标签）。
    Issues {
        repo: String,
        issues: Vec<(u64, String, String)>,
    },
    /// 一题多做（ADE F3）：仓库根、可选的 agent（名字, 命令）。
    TryStart {
        repo: String,
        agents: Vec<(String, Vec<String>)>,
    },
    /// 比较一组：仓库根、组名、每份（agent, 一行说明）。`groups`：组不止一个时先选组。
    TryCompare {
        repo: String,
        name: String,
        rows: Vec<(String, String)>,
        groups: Vec<String>,
    },
    /// 配对一台手机（ADE F6）：地址、证书指纹、配对码。
    Pairing {
        listen: String,
        fingerprint: String,
        code: String,
        /// 主题是深色的（字是浅色）：二维码的深浅要反过来画，手机才扫得出。
        dark: bool,
    },
    /// 自动更新（C1）：下载这个版本（`ready` = 已经下好，问要不要重启并换上）。
    Update {
        version: String,
        notes: String,
        ready: bool,
    },
    /// 设置的快捷键页：`[keys]` 现在写的、上一次保存的结果。
    Keys(Vec<(String, String)>, Option<String>),
    /// 设置的远端机器页：配置里的远端、上一次改的结果。
    Remotes(Vec<berth_client::config::Remote>, Option<String>),
    /// 设置的远程控制页：daemon 说的状态（还没问到是 None）、上一次的结果。
    RemoteCtl(
        Option<term_proto::msg::RemoteControlReply>,
        Option<String>,
        String,
    ),
    /// ⌃R 搜历史（终端像 Mac 的 spec B6）：哪个 pane 的输入框、搜的字、搜到的。
    History {
        pane: String,
        query: String,
        entries: Vec<term_proto::msg::HistoryEntry>,
    },
    /// 设置窗口的数据页（`settings_pages`）：打开时的配置；上一次保存的问题与那次填的；哪一页、搜的字。
    Settings(
        Box<berth_client::config::Config>,
        Option<(String, berth_shell::form::Submit)>,
        String,
        String,
    ),
}

pub const RENAME: &str = "rename";
/// 提问表单的「回答」。
pub const FEED_ANSWER: &str = "feed.answer";

/// 提问表单：每个问题一组——单选是一排选项、多选是一组开关、没有选项的是输入框。
pub fn feed_form(questions: &[term_proto::msg::FeedQuestion]) -> Form {
    let mut items = Vec::new();
    for (i, q) in questions.iter().enumerate() {
        let head = match q.header.trim().is_empty() {
            true => q.question.clone(),
            false => format!("{} · {}", q.header, q.question),
        };
        items.push(Item::Text(sidebar::clean(&head)));
        match (q.options.is_empty(), q.multi) {
            (true, _) => items.push(Item::Input {
                key: format!("q{i}"),
                label: String::new(),
                initial: String::new(),
            }),
            (false, true) => {
                for (j, o) in q.options.iter().enumerate() {
                    items.push(Item::Toggle {
                        key: format!("q{i}:{j}"),
                        label: sidebar::clean(&o.label),
                        on: false,
                    });
                }
            }
            (false, false) => items.push(Item::Choice {
                key: format!("q{i}"),
                options: q
                    .options
                    .iter()
                    .map(|o| (o.label.clone(), sidebar::clean(&o.label)))
                    .collect(),
                selected: q
                    .options
                    .first()
                    .map(|o| o.label.clone())
                    .unwrap_or_default(),
            }),
        }
    }
    Form {
        id: "feed-form".into(),
        title: tr!("回答 agent 的提问").into(),
        items,
        status: None,
        buttons: vec![
            Button::new(tr!("拒绝"), CANCEL),
            Button::new(tr!("回答"), FEED_ANSWER),
        ],
        submit: FEED_ANSWER.into(),
        submit_shift: String::new(),
        change: String::new(),
        keys: Vec::new(),
        bottom: false,
    }
}

/// 提问表单交回来的：(问题, 选的 / 填的)。多选按选项顺序；没填的问题给空。
pub fn feed_answers(
    questions: &[term_proto::msg::FeedQuestion],
    s: &Submit,
) -> Vec<(String, Vec<String>)> {
    questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let labels = match (q.options.is_empty(), q.multi) {
                (true, _) => {
                    let t = s.text(&format!("q{i}")).trim().to_string();
                    if t.is_empty() { Vec::new() } else { vec![t] }
                }
                (false, true) => q
                    .options
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| s.text(&format!("q{i}:{j}")) == "1")
                    .map(|(_, o)| o.label.clone())
                    .collect(),
                (false, false) => {
                    let t = s.text(&format!("q{i}"));
                    // 只认问题自己的选项（表单交回别的字不当答案）。
                    q.options
                        .iter()
                        .find(|o| o.label == t)
                        .map(|o| vec![o.label.clone()])
                        .unwrap_or_default()
                }
            };
            (q.question.clone(), labels)
        })
        .collect()
}

/// 改名表单交上来的名字：点了「改名」或在输入框里回车时是 Some（空 = 清掉）。
pub fn rename_choice(s: &Submit) -> Option<String> {
    (s.action == RENAME).then(|| s.text("name").trim().to_string())
}

/// issue 表单上点了哪一个：(仓库根, 编号)。
pub fn issue_choice(ask: &Ask, s: &Submit) -> Option<(String, u64)> {
    let Ask::Issues { repo, issues } = ask else {
        return None;
    };
    let i: usize = s.action.strip_prefix("issue:")?.parse().ok()?;
    issues.get(i).map(|x| (repo.clone(), x.0))
}

/// 远端表单上一台机器的按钮动作。
pub fn remote_choice(ask: &Ask, s: &Submit) -> Option<String> {
    let Ask::Remote { names } = ask else {
        return None;
    };
    let i: usize = s.action.strip_prefix("remote:")?.parse().ok()?;
    names.get(i).cloned()
}

/// 「确定」那个按钮的动作名。
pub const YES: &str = "yes";
/// 预览几行、每行几个字。
const LINES: usize = 5;
const WIDTH: usize = 60;

/// 恢复表单的「都不要」。
pub const RESTORE_NONE: &str = "restore.none";

/// 用户在恢复表单上选了什么：(恢复, 丢掉, 以后自动恢复)。没选的留着，下次再问。
pub fn restore_choice(ask: &Ask, s: &Submit) -> Option<(Vec<String>, Vec<String>, Vec<String>)> {
    let Ask::Restore { panes, agents } = ask else {
        return None;
    };
    let ids = || panes.iter().map(|(id, _)| id.clone());
    match s.action.as_str() {
        RESTORE_NONE => Some((Vec::new(), ids().collect(), Vec::new())),
        YES => {
            let picked = ids().filter(|id| s.on(&format!("pane:{id}"))).collect();
            let auto = agents
                .iter()
                .filter(|a| s.on(&format!("auto:{a}")))
                .cloned()
                .collect();
            Some((picked, Vec::new(), auto))
        }
        _ => None,
    }
}

/// 只问是 / 否的（粘贴、剪贴板、链接）：macOS 上用系统的确认框（窗口的 sheet），别的表单照旧画在窗口里。
pub fn uses_sheet(ask: &Ask) -> bool {
    matches!(
        ask,
        Ask::Paste { .. } | Ask::Clipboard { .. } | Ask::Link { .. } | Ask::Update { .. }
    )
}

/// 系统确认框上的字：标题、正文（表单里的几段话）、「是」那个按钮。
pub fn sheet_text(ask: &Ask) -> (String, String, String) {
    let f = form(ask);
    let message = f
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Text(t) | Item::Danger(t) | Item::Muted(t) => Some(t.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let yes = f
        .buttons
        .iter()
        .find(|b| b.action == YES)
        .map_or_else(|| tr!("好").to_string(), |b| b.label.clone());
    (f.title, message, yes)
}

pub fn form(ask: &Ask) -> Form {
    if let Ask::Commands(p) = ask {
        return p.form();
    }
    if let Ask::Appearance(p) = ask {
        let mut f = crate::appearance_page::form(p, berth_theme::Os::current());
        f.items.splice(0..0, crate::prefs::tabs("appearance"));
        return f;
    }
    if let Ask::Keys(keys, status) = ask {
        return crate::prefs::keys_form(keys, status.clone());
    }
    if let Ask::Remotes(remotes, status) = ask {
        return crate::prefs::remotes_form(remotes, status.clone());
    }
    if let Ask::RemoteCtl(reply, status, configured) = ask {
        return crate::prefs::remote_control_form(reply.as_ref(), status.clone(), configured);
    }
    if let Ask::Welcome { language } = ask {
        return crate::welcome::form(language);
    }
    if let Ask::Settings(config, status, page, query) = ask {
        let (why, typed) = match status {
            Some((why, typed)) => (Some(why.clone()), Some(typed)),
            None => (None, None),
        };
        let mut f = crate::settings_pages::form(page, config, why, typed, query);
        // 搜索时左边只留有匹配项的页。
        let tabs = match query.trim().is_empty() {
            true => crate::prefs::tabs(page),
            false => crate::prefs::tabs_only(
                page,
                &crate::settings_pages::pages_with_hits(config, query),
            ),
        };
        f.items.splice(0..0, tabs);
        return f;
    }
    if let Ask::History { query, entries, .. } = ask {
        return history_form(query, entries);
    }
    if let Ask::FeedForm { questions, .. } = ask {
        return feed_form(questions);
    }
    if let Ask::Rename { current, .. } | Ask::RenameTab { current, .. } = ask {
        let tab = matches!(ask, Ask::RenameTab { .. });
        return Form {
            id: if tab { "rename-tab" } else { "rename" }.into(),
            title: if tab {
                tr!("给标签起名字")
            } else {
                tr!("给 pane 起名字")
            }
            .into(),
            items: vec![Item::Input {
                key: "name".into(),
                label: if tab {
                    tr!("标签栏上显示它；空着就用自动的名字")
                } else {
                    tr!("侧栏里显示它；空着就用 agent 或程序给的名字")
                }
                .into(),
                initial: current.clone(),
            }],
            status: None,
            buttons: vec![
                Button::new(tr!("取消"), CANCEL),
                Button::new(tr!("改名"), RENAME),
            ],
            submit: RENAME.into(),
            submit_shift: String::new(),
            change: String::new(),
            keys: Vec::new(),
            bottom: false,
        };
    }
    if let Ask::TryStart { agents, .. } = ask {
        let mut items = vec![
            Item::Input {
                key: "name".into(),
                label: tr!("名字（字母、数字，拿来起分支名 try-<名字>-<agent>）").into(),
                initial: String::new(),
            },
            Item::Area {
                key: "text".into(),
                initial: String::new(),
                caret: 0,
                paths: false,
            },
            Item::Muted(
                tr!("同一个需求交给勾选的 agent，各在自己的 worktree 里做（最多 5 个）：").into(),
            ),
        ];
        for (i, (name, argv)) in agents.iter().enumerate() {
            items.push(Item::Toggle {
                key: format!("agent{i}"),
                label: format!("{name}  ({})", argv.join(" ")),
                on: i < 2,
            });
        }
        return Form {
            id: "try-start".into(),
            title: tr!("一题多做").into(),
            items,
            status: None,
            buttons: vec![
                Button::new(tr!("取消"), CANCEL),
                Button::new(tr!("开始"), YES),
            ],
            submit: String::new(),
            submit_shift: String::new(),
            change: String::new(),
            keys: Vec::new(),
            bottom: false,
        };
    }
    if let Ask::TryCompare {
        name, rows, groups, ..
    } = ask
    {
        let mut items = Vec::new();
        let mut buttons = vec![Button::new(tr!("关闭"), CANCEL)];
        if !groups.is_empty() {
            items.push(Item::Muted(tr!("这个仓库里有几组，选一组比较：").into()));
            for (i, g) in groups.iter().enumerate() {
                items.push(Item::Pick {
                    label: sidebar::clean(g),
                    action: format!("try-group:{i}"),
                    current: false,
                });
            }
        } else {
            items.push(Item::Muted(
                tr!("每份：派活的状态、相对起点改了几个文件、加减几行。「看改动」打开审查窗口；「采用」留下这份、删掉别的（有没提交的改动会停下）。").into(),
            ));
            for (i, (agent, line)) in rows.iter().enumerate() {
                items.push(Item::Text(format!(
                    "{}  ·  {}",
                    sidebar::clean(agent),
                    line
                )));
                items.push(Item::Pick {
                    label: tr!("看 {agent} 的改动", agent = sidebar::clean(agent)),
                    action: format!("try-review:{i}"),
                    current: false,
                });
                buttons.push(Button::new(
                    &tr!("采用 {agent}", agent = sidebar::clean(agent)),
                    &format!("try-adopt:{i}"),
                ));
            }
        }
        return Form {
            id: "try-compare".into(),
            title: tr!("比较：{name}", name = sidebar::clean(name)),
            items,
            status: None,
            buttons,
            submit: String::new(),
            submit_shift: String::new(),
            change: String::new(),
            keys: Vec::new(),
            bottom: false,
        };
    }
    if let Ask::Issues { issues, .. } = ask {
        let mut items = vec![Item::Muted(
            tr!("选一个 issue：建 worktree，在里面起 agent（配置的 [issue] agent，缺省 claude），等它空闲把 issue 交给它。").into(),
        )];
        if issues.is_empty() {
            items.push(Item::Text(tr!("没有开着的 issue").into()));
        }
        for (i, (n, title, labels)) in issues.iter().enumerate() {
            let label = match labels.is_empty() {
                true => format!("#{n}  {}", sidebar::clean(title)),
                false => format!(
                    "#{n}  {}  [{}]",
                    sidebar::clean(title),
                    sidebar::clean(labels)
                ),
            };
            items.push(Item::Pick {
                label,
                action: format!("issue:{i}"),
                current: false,
            });
        }
        return Form {
            id: "issues".into(),
            title: tr!("从 issue 开工").into(),
            items,
            status: None,
            buttons: vec![Button::new(tr!("取消"), CANCEL)],
            submit: String::new(),
            submit_shift: String::new(),
            change: String::new(),
            keys: Vec::new(),
            bottom: false,
        };
    }
    if let Ask::Remote { names } = ask {
        let items = match names.is_empty() {
            true => vec![
                Item::Muted(tr!("配置文件里还没有远端。加一段：").into()),
                Item::Text("[[remote]]\nname = \"dev\"\nssh = \"me@devbox\"".into()),
                Item::Muted(
                    tr!("远端要装好同一版本的 Berth，ssh 要能免密码登录（密钥或 agent）。").into(),
                ),
            ],
            false => vec![Item::Muted(tr!("在新窗口里连这台机器上的 Berth：").into())],
        };
        let mut buttons = vec![Button::new(tr!("取消"), CANCEL)];
        buttons.extend(
            names
                .iter()
                .enumerate()
                .map(|(i, n)| Button::new(&sidebar::clean(n), &format!("remote:{i}"))),
        );
        return Form {
            id: "remote".into(),
            title: tr!("连接远端").into(),
            items,
            status: None,
            buttons,
            submit: String::new(),
            submit_shift: String::new(),
            change: String::new(),
            keys: Vec::new(),
            bottom: false,
        };
    }
    if let Ask::Restore { panes, agents } = ask {
        let mut items = vec![Item::Muted(
            tr!("Berth 上次关闭后，这些 pane 的进程已经不在了：").into(),
        )];
        for (id, label) in panes {
            items.push(Item::Toggle {
                key: format!("pane:{id}"),
                label: label.clone(),
                on: true,
            });
        }
        for agent in agents {
            items.push(Item::Toggle {
                key: format!("auto:{agent}"),
                label: tr!("以后自动恢复 {agent} 的会话", agent = agent),
                on: false,
            });
        }
        return Form {
            id: "restore".into(),
            title: tr!("恢复上次的 pane？").into(),
            items,
            status: None,
            buttons: vec![
                Button::new(tr!("都不要"), RESTORE_NONE).danger(),
                Button::new(tr!("恢复"), YES),
            ],
            submit: String::new(),
            submit_shift: String::new(),
            change: String::new(),
            keys: Vec::new(),
            bottom: false,
        };
    }
    let (title, items, yes, danger) = match ask {
        Ask::Paste { text, .. } => {
            let mut items = vec![Item::Danger(
                tr!("这个程序不支持括号粘贴：每一行都会像按了回车一样立刻执行。").into(),
            )];
            items.extend(preview(text));
            let title = tr!("粘贴 {count} 行？", count = text.lines().count());
            (title, items, tr!("粘贴"), true)
        }
        Ask::Clipboard { text, .. } => {
            let mut items = vec![Item::Muted(tr!("会盖掉剪贴板里现在的内容：").into())];
            items.extend(preview(text));
            (tr!("让程序写剪贴板？").into(), items, tr!("允许"), false)
        }
        Ask::Restore { .. }
        | Ask::Remote { .. }
        | Ask::Rename { .. }
        | Ask::RenameTab { .. }
        | Ask::FeedForm { .. }
        | Ask::Commands(_)
        | Ask::Welcome { .. }
        | Ask::Issues { .. }
        | Ask::TryStart { .. }
        | Ask::TryCompare { .. }
        | Ask::Appearance(_)
        | Ask::Keys(..)
        | Ask::Remotes(..)
        | Ask::RemoteCtl(..)
        | Ask::History { .. }
        | Ask::Settings(..) => {
            unreachable!("built above")
        }
        Ask::Pairing {
            listen,
            fingerprint,
            code,
            dark,
        } => {
            let mut items = vec![Item::Text(
                tr!("用手机扫这个码（和这台电脑在同一个网络里），5 分钟内有效、只能用一次：")
                    .into(),
            )];
            // 扫码打开网页，配对码在 # 后面（不发给服务器，网页自己填上）。
            if let Ok(qr) = qrcode::QrCode::new(format!("https://{listen}/#code={code}")) {
                use qrcode::render::unicode::Dense1x2;
                // 「█」是字的颜色：浅色主题里字是深色，正好画深色的格子；深色主题反过来。
                let (on, off) = match dark {
                    true => (Dense1x2::Light, Dense1x2::Dark),
                    false => (Dense1x2::Dark, Dense1x2::Light),
                };
                items.push(Item::Mono(
                    qr.render::<Dense1x2>()
                        .dark_color(on)
                        .light_color(off)
                        .build(),
                ));
            }
            items.push(Item::Text(tr!(
                "或打开 https://{listen}，输入 {code}",
                listen = listen,
                code = code
            )));
            items.push(Item::Muted(tr!(
                "先核对浏览器里的证书指纹：{fp}",
                fp = fingerprint
            )));
            (tr!("配对新设备").into(), items, tr!("好"), false)
        }
        Ask::Update {
            version,
            notes,
            ready,
        } => {
            let mut items = Vec::new();
            if !notes.is_empty() {
                items.push(Item::Text(notes.chars().take(600).collect()));
            }
            items.push(Item::Muted(
                tr!("换版本时 pane 不会丢：daemon 由新版本接手。新版本起不来会自动换回现在的。")
                    .into(),
            ));
            match ready {
                true => (
                    tr!("重启并更新到 {version}？", version = version),
                    items,
                    tr!("重启并更新"),
                    false,
                ),
                false => (
                    tr!("下载 Berth {version}？", version = version),
                    items,
                    tr!("下载"),
                    false,
                ),
            }
        }
        Ask::Link { uri, why, reveal } => {
            let items = vec![
                Item::Danger((*why).into()),
                Item::Text(berth_ui_model::links::shown(uri)),
            ];
            match reveal {
                Some(_) => (
                    tr!("在文件管理器里显示？").into(),
                    items,
                    tr!("显示"),
                    false,
                ),
                None => (tr!("打开这个地址？").into(), items, tr!("打开"), true),
            }
        }
    };
    let mut yes = Button::new(yes, YES);
    yes.danger = danger;
    Form {
        id: "ask".into(),
        title,
        items,
        status: None,
        buttons: vec![Button::new(tr!("取消"), CANCEL), yes],
        submit: String::new(),
        submit_shift: String::new(),
        change: String::new(),
        keys: Vec::new(),
        bottom: false,
    }
}

/// 查找的弹层（S5c；过滤规格 3.1）。
pub fn find_form(v: berth_ui_model::model::FindView) -> Form {
    let toggle = |label: String, on: bool, action: &str| Item::Pick {
        label: format!("{} {label}", if on { "[x]" } else { "[ ]" }),
        action: action.into(),
        current: false,
    };
    let mut items = vec![
        Item::Input {
            key: "text".into(),
            label: tr!("回车往上找，Shift+回车往下；有大写字母时区分大小写").into(),
            initial: v.text,
        },
        toggle(tr!("正则").into(), v.regex, FIND_REGEX),
        toggle(tr!("只看匹配的行").into(), v.list, FIND_LIST),
    ];
    if let Some((command, on)) = v.scope {
        let label = tr!("只在 {v} 里", v = sidebar::clean(&command));
        items.push(toggle(label, on, FIND_SCOPE));
    }
    let mut buttons = vec![
        Button::new(tr!("上一处"), FIND_UP),
        Button::new(tr!("下一处"), FIND_DOWN),
    ];
    if v.list {
        buttons.push(Button::new(tr!("看原文"), FIND_SHOW));
    }
    // 列着的时候先回到原来的位置，再按一次才关。
    buttons.push(Button::new(
        if v.list { tr!("返回") } else { tr!("关闭") },
        CANCEL,
    ));
    Form {
        id: format!("find-{}", v.id),
        title: tr!("查找").into(),
        items,
        // 空着也留一行：弹层的高度不跳。
        status: Some((
            if v.status.is_empty() {
                " ".into()
            } else {
                v.status
            },
            false,
        )),
        buttons,
        submit: FIND_UP.into(),
        submit_shift: FIND_DOWN.into(),
        change: FIND_TYPE.into(),
        keys: Vec::new(),
        bottom: false,
    }
}

pub const FIND_REGEX: &str = "find.regex";
pub const FIND_LIST: &str = "find.list";
pub const FIND_SCOPE: &str = "find.scope";
pub const FIND_SHOW: &str = "find.show";
pub const FIND_UP: &str = "find.up";
pub const FIND_DOWN: &str = "find.down";
pub const FIND_TYPE: &str = "find.type";

/// Compose 框（S5d）。`name`：pane 叫什么。
pub fn compose_form(pane: &str, name: &str, v: berth_ui_model::compose::View, local: bool) -> Form {
    let mac = cfg!(target_os = "macos");
    let mut items: Vec<Item> = Vec::new();
    for (i, path) in v.picks.iter().enumerate() {
        items.push(Item::Pick {
            label: sidebar::clean(path),
            action: format!("{COMPOSE_PICK}{i}"),
            current: i == v.current,
        });
    }
    items.push(Item::Area {
        key: format!("text-{}", v.rev),
        initial: v.text,
        caret: v.caret,
        paths: local,
    });
    for (i, label) in v.attached.iter().enumerate() {
        items.push(Item::Pick {
            label: tr!("已附上 {v}　× 去掉", v = sidebar::clean(label)),
            action: format!("{COMPOSE_DETACH}{i}"),
            current: false,
        });
    }
    let key = |stroke: &str, action: &str| (stroke.to_string(), action.to_string());
    let mut keys = vec![key("mod+enter", COMPOSE_SEND), key("escape", CANCEL)];
    if v.arrows {
        keys.extend([key("up", COMPOSE_UP), key("down", COMPOSE_DOWN)]);
    }
    if !v.picks.is_empty() {
        keys.extend([key("enter", COMPOSE_ACCEPT), key("tab", COMPOSE_ACCEPT)]);
    }
    let (status, bad) = v.status;
    let hint = match mac {
        true => tr!(
            "Cmd+回车 发送，回车换行；行首 / 插入存好的提示词；@ 引用文件、改动、选中的字、上一条命令的输出；可以贴图、拖文件；空着时按 ↑ 找回发过的"
        ),
        false => {
            tr!(
                "Ctrl+回车 发送，回车换行；行首 / 插入存好的提示词；@ 引用文件、改动、选中的字、上一条命令的输出；可以贴图、拖文件；空着时按 ↑ 找回发过的"
            )
        }
    };
    Form {
        id: format!("compose-{pane}"),
        title: tr!("写给 {name}", name = name),
        items,
        status: Some(match status.is_empty() {
            true => (hint.into(), false),
            false => (status, bad),
        }),
        buttons: vec![
            Button::new(tr!("发送"), COMPOSE_SEND),
            Button::new(tr!("收起"), COMPOSE_CLOSE),
        ],
        submit: String::new(),
        submit_shift: String::new(),
        change: COMPOSE_TYPE.into(),
        keys,
        bottom: true,
    }
}

pub const SH_SEARCH: &str = "shell.search";
pub const HIST_TYPE: &str = "history.type";
/// `history.pick:<第几个>`。
pub const HIST_PICK: &str = "history.pick:";

/// ⌃R：搜这台机器上执行过的命令（所有 pane 的），挑一条填进输入框。
pub fn history_form(query: &str, entries: &[term_proto::msg::HistoryEntry]) -> Form {
    let mut items = vec![Item::Input {
        key: "q".into(),
        label: tr!("搜执行过的命令").into(),
        initial: query.to_string(),
    }];
    if entries.is_empty() {
        items.push(Item::Muted(tr!("没有找到").into()));
    }
    for (i, e) in entries.iter().enumerate() {
        let failed = e.exit > 0 && e.exit != 130;
        items.push(Item::Pick {
            label: match failed {
                true => format!("{}   ✕ {}", sidebar::clean(&e.text), e.exit),
                false => sidebar::clean(&e.text),
            },
            action: format!("{HIST_PICK}{i}"),
            current: i == 0,
        });
        if !e.cwd.is_empty() {
            items.push(Item::Muted(sidebar::clean(&e.cwd)));
        }
    }
    Form {
        id: "history".into(),
        title: tr!("执行过的命令").into(),
        items,
        status: None,
        buttons: vec![Button::new(tr!("取消"), CANCEL)],
        submit: format!("{HIST_PICK}0"),
        submit_shift: String::new(),
        change: HIST_TYPE.into(),
        keys: Vec::new(),
        bottom: false,
    }
}

pub const SH_SEND: &str = berth_shell::form::SH_SEND;
pub const SH_UP: &str = "shell.up";
pub const SH_DOWN: &str = "shell.down";
pub const SH_TAB: &str = "shell.tab";
pub const SH_GHOST: &str = "shell.ghost";
pub const SH_TYPE: &str = "shell.type";
/// `shell.pick:<第几个>`：点了一个候选。
pub const SH_PICK: &str = "shell.pick:";
/// 失败条的「交给 agent」、「×」（界面重做 spec §5.1）。
pub const SH_FIX: &str = berth_shell::form::SH_FIX;
pub const SH_DISMISS: &str = berth_shell::form::SH_DISMISS;
/// ⌘↩：只这一句交给 agent 写命令。
pub const SH_ASK: &str = "shell.ask";

/// 现代输入框（终端像 Mac 的 spec B4–B6）：贴着 pane 底下。回车执行、Shift+回车换行、↑↓ 历史 / 候选、
/// Tab 补全、→ 接受灰色建议、Esc 清空。
/// 现代输入框。`chips`：上面一排上下文胶囊 (种类, 字)；`hints`：底下写不写按键提示；
/// `failure`：上一条命令失败了（退出码, 命令），输入框上面出一条失败条。
pub fn shell_form(
    pane: &str,
    v: berth_ui_model::shell_input::View,
    chips: &[(String, String)],
    hints: bool,
    failure: Option<(i32, String)>,
) -> Form {
    let mut items: Vec<Item> = Vec::new();
    if let Some((exit, command)) = failure {
        let command = sidebar::clean(&command);
        items.push(Item::Danger(match command.is_empty() {
            true => tr!("失败：exit {exit}", exit = exit).to_string(),
            false => tr!(
                "失败：exit {exit} · {command}",
                exit = exit,
                command = command
            )
            .to_string(),
        }));
        items.push(Item::Pick {
            label: tr!("把输出交给 agent 看看").to_string(),
            action: SH_FIX.into(),
            current: false,
        });
        items.push(Item::Pick {
            label: tr!("× 不用了").to_string(),
            action: SH_DISMISS.into(),
            current: false,
        });
    }
    if !chips.is_empty() {
        items.push(Item::Chips(chips.to_vec()));
    }
    for (i, p) in v.picks.iter().enumerate() {
        items.push(Item::Pick {
            label: sidebar::clean(p),
            action: format!("{SH_PICK}{i}"),
            current: i == v.current,
        });
    }
    // 终端 / Agent 模式（照 AgentTerm）：外壳画在工具栏里，不当一行画。
    items.push(Item::Choice {
        key: berth_shell::form::MODE_KEY.into(),
        options: vec![
            ("shell".into(), tr!("›_ 终端").into()),
            ("agent".into(), tr!("✦ Agent").into()),
        ],
        selected: if v.agent { "agent" } else { "shell" }.into(),
    });
    items.push(Item::Area {
        key: format!("shell-{}", v.rev),
        initial: v.text,
        caret: v.caret,
        paths: false,
    });
    let key = |stroke: &str, action: &str| (stroke.to_string(), action.to_string());
    let mut keys = vec![
        key("enter", SH_SEND),
        key("tab", SH_TAB),
        key("escape", CANCEL),
        key("ctrl+r", SH_SEARCH),
        key("mod+enter", SH_ASK),
    ];
    if v.arrows {
        keys.extend([key("up", SH_UP), key("down", SH_DOWN)]);
    }
    if !v.ghost.is_empty() {
        keys.push(key("right", SH_GHOST));
    }
    let status = match (v.status.0.is_empty(), v.ghost.is_empty()) {
        (false, _) => Some(v.status),
        (true, false) => Some((
            tr!("→ 接受：{rest}", rest = sidebar::clean(&v.ghost)),
            false,
        )),
        // 平时：一句简短的按键提示（写在输入框底部的工具栏里）；风格关了提示就不写。
        (true, true) if hints && v.agent => Some((
            if cfg!(target_os = "macos") {
                tr!("↩ 交给 agent 写命令（写好先给你看）· ! 开头直接执行 · ⌘I 切回终端").into()
            } else {
                tr!("Enter 交给 agent 写命令（写好先给你看）· ! 开头直接执行 · Ctrl+I 切回终端")
                    .into()
            },
            false,
        )),
        (true, true) if hints => Some((
            if cfg!(target_os = "macos") {
                tr!("↑↓ 历史 · ⇥ 补全 · ⌃R 搜索 · ⌘↩ 交给 agent · ⌘I 切到 Agent").into()
            } else {
                tr!("↑↓ 历史 · Tab 补全 · Ctrl+R 搜索 · Ctrl+Enter 交给 agent · Ctrl+I 切到 Agent")
                    .into()
            },
            false,
        )),
        (true, true) => None,
    };
    Form {
        id: format!("shell-{pane}"),
        title: String::new(),
        items,
        status,
        buttons: Vec::new(),
        submit: String::new(),
        submit_shift: String::new(),
        change: SH_TYPE.into(),
        keys,
        bottom: true,
    }
}

/// 远程窗口：拿掉现代输入框里和 agent 有关的——「终端 / Agent」那一项（工具栏就不画切换）、⌘↩、
/// 失败条上的「交给 agent」。
pub fn drop_mode(form: &mut Form) {
    form.keys.retain(|(_, a)| a != SH_ASK);
    // 按键提示里也不提 agent。
    if let Some((text, false)) = &form.status
        && text.contains("agent")
    {
        form.status = Some((tr!("↑↓ 历史 · ⇥ 补全 · ⌃R 搜索").into(), false));
    }
    form.items.retain(|i| {
        !matches!(i, Item::Choice { key, .. } if key == berth_shell::form::MODE_KEY)
            && !matches!(i, Item::Pick { action, .. } if action == SH_FIX)
    });
}

/// 现代输入框最多放几行；再多就转到「写长消息」的大框里。
const SHELL_MAX_LINES: usize = 8;

/// 这段字放进现代输入框太长了（行数超过 `SHELL_MAX_LINES`）。
pub fn too_long_for_shell(text: &str) -> bool {
    text.lines().count() > SHELL_MAX_LINES
}

/// 表单的一个动作对现代输入框意味着什么。
pub fn shell_input(s: &Submit) -> Option<berth_ui_model::shell_input::Input> {
    use berth_ui_model::shell_input::Input;
    Some(match s.action.as_str() {
        SH_SEND => Input::Send,
        SH_UP => Input::Up,
        SH_DOWN => Input::Down,
        SH_TAB => Input::Tab,
        SH_GHOST => Input::AcceptGhost,
        SH_ASK => Input::SendAgent,
        berth_shell::form::SH_MODE_AGENT => Input::SetAgent(true),
        berth_shell::form::SH_MODE_SHELL => Input::SetAgent(false),
        CANCEL => Input::Escape,
        SH_TYPE => {
            let (rev, text) = s
                .values
                .iter()
                .filter_map(|(k, v)| Some((k.strip_prefix("shell-")?, v)))
                .next()?;
            let caret = s
                .values
                .get(CARET)
                .and_then(|c| c.parse().ok())
                .unwrap_or(text.encode_utf16().count());
            Input::Typed {
                rev: rev.parse().ok()?,
                text: text.clone(),
                caret,
            }
        }
        _ => return None,
    })
}

/// 表单的一个动作对 Compose 框意味着什么。
pub fn compose_input(s: &Submit) -> Option<berth_ui_model::compose::Input> {
    use berth_ui_model::compose::Input;
    Some(match s.action.as_str() {
        COMPOSE_SEND => Input::Send,
        COMPOSE_UP => Input::Up,
        COMPOSE_DOWN => Input::Down,
        COMPOSE_ACCEPT => Input::Accept,
        COMPOSE_CLOSE => Input::Close,
        CANCEL => Input::Escape,
        COMPOSE_TYPE => {
            let area = s.values.iter();
            let (rev, text) = area
                .filter_map(|(k, v)| Some((k.strip_prefix("text-")?, v)))
                .next()?;
            Input::Typed {
                rev: rev.parse().ok()?,
                text: text.clone(),
                caret: s.text(CARET).parse().unwrap_or(usize::MAX),
            }
        }
        other => match other.strip_prefix(COMPOSE_DETACH) {
            Some(n) => Input::Detach(n.parse().ok()?),
            None => Input::Pick(other.strip_prefix(COMPOSE_PICK)?.parse().ok()?),
        },
    })
}

const COMPOSE_SEND: &str = "compose.send";
const COMPOSE_UP: &str = "compose.up";
const COMPOSE_DOWN: &str = "compose.down";
const COMPOSE_ACCEPT: &str = "compose.accept";
const COMPOSE_CLOSE: &str = "compose.close";
const COMPOSE_TYPE: &str = "compose.type";
const COMPOSE_PICK: &str = "compose.pick.";
const COMPOSE_DETACH: &str = "compose.detach.";

/// 前几行。看不见的字符显示成「·」。
fn preview(text: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let count = text.lines().count();
    for line in text.lines().take(LINES) {
        let mut shown: String = line
            .chars()
            .take(WIDTH)
            .map(|c| if hidden(c) { '·' } else { c })
            .collect();
        let more = line.chars().count().saturating_sub(WIDTH);
        if more > 0 {
            shown.push_str(&tr!("…（后面还有 {more} 个字）", more = more));
        }
        items.push(Item::Text(shown));
    }
    if count > LINES {
        items.push(Item::Muted(tr!("……还有 {lines} 行", lines = count - LINES)));
    }
    items
}

#[cfg(test)]
mod tests {

    /// 配对框：二维码（等宽）、地址与配对码、要核对的指纹。
    #[test]
    fn pairing_shows_a_qr_code_and_the_fingerprint() {
        let f = form(&Ask::Pairing {
            listen: "192.168.1.5:7420".into(),
            fingerprint: "AB:CD".into(),
            code: "123456".into(),
            dark: true,
        });
        assert!(
            f.items
                .iter()
                .any(|i| matches!(i, Item::Mono(q) if q.contains('█')))
        );
        assert!(
            f.items
                .iter()
                .any(|i| matches!(i, Item::Text(t) if t.contains("123456")))
        );
        assert!(
            f.items
                .iter()
                .any(|i| matches!(i, Item::Muted(t) if t.contains("AB:CD")))
        );
    }
    #[test]
    fn the_rename_form_starts_from_the_given_name() {
        let f = form(&Ask::Rename {
            pane: "p1".into(),
            current: "api".into(),
        });
        assert!(matches!(&f.items[0], Item::Input { initial, .. } if initial == "api"));
        assert_eq!(f.submit, RENAME);
        let submit = |action: &str, name: &str| Submit {
            action: action.into(),
            values: [("name".to_string(), name.to_string())].into(),
        };
        assert_eq!(
            rename_choice(&submit(RENAME, "  web  ")).as_deref(),
            Some("web")
        );
        assert_eq!(rename_choice(&submit(RENAME, "")).as_deref(), Some(""));
        assert_eq!(rename_choice(&submit(CANCEL, "web")), None);
    }

    use super::*;

    /// 多个问题、多选、要填字的：窗口里的表单交回什么就答什么。
    #[test]
    fn feed_form_answers_each_question() {
        use term_proto::msg::{FeedOption, FeedQuestion};
        let opt = |l: &str| FeedOption {
            label: l.into(),
            description: String::new(),
        };
        let qs = vec![
            FeedQuestion {
                question: "哪个分支".into(),
                header: String::new(),
                options: vec![opt("main"), opt("dev")],
                multi: false,
            },
            FeedQuestion {
                question: "跑哪些检查".into(),
                header: String::new(),
                options: vec![opt("lint"), opt("test"), opt("bench")],
                multi: true,
            },
            FeedQuestion {
                question: "说明".into(),
                header: String::new(),
                options: vec![],
                multi: false,
            },
        ];
        let f = feed_form(&qs);
        assert_eq!(f.items.len(), 3 + 1 + 3 + 1);
        let mut values = std::collections::BTreeMap::new();
        values.insert("q0".to_string(), "dev".to_string());
        values.insert("q1:0".to_string(), "1".to_string());
        values.insert("q1:2".to_string(), "1".to_string());
        values.insert("q2".to_string(), "  快一点  ".to_string());
        let s = Submit {
            action: FEED_ANSWER.into(),
            values,
        };
        assert_eq!(
            feed_answers(&qs, &s),
            vec![
                ("哪个分支".to_string(), vec!["dev".to_string()]),
                (
                    "跑哪些检查".to_string(),
                    vec!["lint".to_string(), "bench".to_string()]
                ),
                ("说明".to_string(), vec!["快一点".to_string()]),
            ]
        );
    }

    /// 界面重做 spec §5.1：输入框上面一排上下文胶囊；按键提示可关。
    /// 输入框里超过 8 行：转到「写长消息」的大框里编辑（用户要的「太多内容用 agent 那种对话框」）。
    #[test]
    fn long_text_moves_to_compose() {
        assert!(!too_long_for_shell("a\nb\nc"));
        assert!(!too_long_for_shell(&"x\n".repeat(7)));
        assert!(too_long_for_shell(&"x\n".repeat(9)));
    }

    #[test]
    fn shell_form_has_chips_and_hints() {
        let v = berth_ui_model::shell_input::ShellInput::default().view();
        let chips = vec![
            ("dir".to_string(), "~/repo".to_string()),
            ("branch".to_string(), "main".to_string()),
        ];
        let f = shell_form("p1", v.clone(), &chips, true, None);
        assert!(
            matches!(&f.items[0], Item::Chips(c) if c.len() == 2),
            "{:?}",
            f.items[0]
        );
        assert!(f.status.is_some());
        let f = shell_form("p1", v.clone(), &[], false, None);
        assert!(!f.items.iter().any(|i| matches!(i, Item::Chips(_))));
        // 没有补全提示、建议时，按键提示关掉就不写。
        assert!(f.status.is_none());
    }

    /// 表单带着现在的模式（工具栏画「终端 / Agent」切换用）；两个切换按钮、⌘↩ 都认得。
    #[test]
    fn shell_form_carries_mode() {
        let mut s = berth_ui_model::shell_input::ShellInput::default();
        let mode = |f: &Form| {
            f.items.iter().find_map(|i| match i {
                Item::Choice { key, selected, .. } if key == berth_shell::form::MODE_KEY => {
                    Some(selected.clone())
                }
                _ => None,
            })
        };
        assert_eq!(
            mode(&shell_form("p1", s.view(), &[], true, None)).as_deref(),
            Some("shell")
        );
        s.handle(berth_ui_model::shell_input::Input::SetAgent(true));
        assert_eq!(
            mode(&shell_form("p1", s.view(), &[], true, None)).as_deref(),
            Some("agent")
        );
        let sub = |action: &str| Submit {
            action: action.into(),
            values: Default::default(),
        };
        use berth_ui_model::shell_input::Input;
        assert_eq!(
            shell_input(&sub(berth_shell::form::SH_MODE_AGENT)),
            Some(Input::SetAgent(true))
        );
        assert_eq!(
            shell_input(&sub(berth_shell::form::SH_MODE_SHELL)),
            Some(Input::SetAgent(false))
        );
        assert_eq!(shell_input(&sub(SH_ASK)), Some(Input::SendAgent));
    }

    /// 远程窗口：表单里没有模式那一项。
    #[test]
    fn remote_form_has_no_mode() {
        let v = berth_ui_model::shell_input::ShellInput::default().view();
        let mut f = shell_form("p1", v, &[], true, None);
        drop_mode(&mut f);
        assert!(
            !f.items.iter().any(
                |i| matches!(i, Item::Choice { key, .. } if key == berth_shell::form::MODE_KEY)
            )
        );
        // 交给 agent 的快捷键、失败条上的「交给 agent」也拿掉。
        assert!(!f.keys.iter().any(|(_, a)| a == SH_ASK));
        let v = berth_ui_model::shell_input::ShellInput::default().view();
        let mut f = shell_form("p1", v, &[], true, Some((1, "make".into())));
        drop_mode(&mut f);
        assert!(
            !f.items
                .iter()
                .any(|i| matches!(i, Item::Pick { action, .. } if action == SH_FIX))
        );
    }

    /// 上一条失败：输入框上面一条「失败：exit N · 命令」，能交给 agent、能关掉。
    #[test]
    fn failure_items_name_exit_and_command() {
        let v = berth_ui_model::shell_input::ShellInput::default().view();
        let f = shell_form("p1", v, &[], true, Some((1, "cargo test".to_string())));
        let text = format!("{:?}", f.items);
        assert!(
            text.contains("exit 1") && text.contains("cargo test"),
            "{text}"
        );
        assert!(
            f.items
                .iter()
                .any(|i| matches!(i, Item::Pick { action, .. } if action == SH_FIX))
        );
        assert!(
            f.items
                .iter()
                .any(|i| matches!(i, Item::Pick { action, .. } if action == SH_DISMISS))
        );
    }

    #[test]
    fn the_preview_is_short_and_shows_hidden_characters() {
        let long = "x".repeat(100);
        let f = form(&Ask::Paste {
            pane: "p".into(),
            text: format!("ls\x1b[A\u{202E}\n{long}\n3\n4\n5\n6\n7\n"),
        });
        assert_eq!(f.title, "粘贴 7 行？");
        assert!(f.items.contains(&Item::Text("ls·[A·".into())));
        assert!(f.items.contains(&Item::Text(format!(
            "{}…（后面还有 40 个字）",
            "x".repeat(60)
        ))));
        assert!(f.items.contains(&Item::Muted("……还有 2 行".into())));
        assert!(!f.items.contains(&Item::Text("6".into())));
    }

    #[test]
    fn the_compose_form_round_trips() {
        use berth_ui_model::compose::{Compose, Input};
        let mut c = Compose::new();
        c.handle(Input::Open("p1".into()));
        let shown = |c: &Compose| compose_form("p1", "claude", c.view().unwrap(), true);
        let f = shown(&c);
        let has = |f: &Form, stroke: &str| f.keys.iter().any(|k| k.0 == stroke);
        assert!(has(&f, "mod+enter") && has(&f, "escape"));
        // 没有候选、没有历史：上下键、回车归输入框。
        assert!(!has(&f, "up") && !has(&f, "enter"));
        let edited = [
            ("text-1".to_string(), "看 @a".to_string()),
            (CARET.into(), "4".into()),
        ];
        let submit = |action: &str| Submit {
            action: action.into(),
            values: f.values(&edited.clone().into_iter().collect()),
        };
        c.handle(compose_input(&submit(COMPOSE_TYPE)).unwrap());
        c.handle(Input::Files {
            pane: "p1".into(),
            paths: vec!["a.rs".into()],
        });
        let f = shown(&c);
        assert!(has(&f, "up") && has(&f, "enter"));
        c.handle(compose_input(&submit("compose.pick.0")).unwrap());
        assert_eq!(c.view().unwrap().text, "看 @a.rs ");
        assert!(compose_input(&submit("nope")).is_none());
        for (stroke, _) in shown(&c).keys.iter().chain(&f.keys) {
            let parsed = berth_shell::nsh::valid_keystroke(stroke);
            assert!(parsed, "{stroke}");
        }
    }

    #[test]
    fn the_restore_form_says_what_to_do() {
        let ask = Ask::Restore {
            panes: vec![
                ("p1".into(), "claude · ~/app".into()),
                ("p2".into(), "zsh · ~".into()),
            ],
            agents: vec!["claude".into()],
        };
        let f = form(&ask);
        let choose = |action: &str, edited: &[(&str, &str)]| {
            let edited = edited
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let s = Submit {
                action: action.into(),
                values: f.values(&edited),
            };
            restore_choice(&ask, &s)
        };
        let some = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            choose(YES, &[]),
            Some((some(&["p1", "p2"]), vec![], vec![]))
        );
        let (picked, _, auto) = choose(YES, &[("pane:p2", "0"), ("auto:claude", "1")]).unwrap();
        assert_eq!((picked, auto), (some(&["p1"]), some(&["claude"])));
        assert_eq!(
            choose(RESTORE_NONE, &[]),
            Some((vec![], some(&["p1", "p2"]), vec![]))
        );
        assert_eq!(choose(CANCEL, &[]), None);
    }

    #[test]
    fn the_remote_form_lists_remotes_and_hands_back_the_pick() {
        let ask = Ask::Remote {
            names: vec!["dev".into(), "gpu".into()],
        };
        let f = form(&ask);
        let actions: Vec<&str> = f.buttons.iter().map(|b| b.action.as_str()).collect();
        assert_eq!(actions, [CANCEL, "remote:0", "remote:1"]);
        let pick = |action: &str| {
            remote_choice(
                &ask,
                &Submit {
                    action: action.into(),
                    values: Default::default(),
                },
            )
        };
        assert_eq!(pick("remote:1").as_deref(), Some("gpu"));
        assert_eq!(pick("remote:9"), None);
        assert_eq!(pick(CANCEL), None);
        // 还没配置远端：告诉用户怎么写。
        let empty = form(&Ask::Remote { names: Vec::new() });
        assert!(
            empty
                .items
                .iter()
                .any(|i| matches!(i, Item::Text(t) if t.contains("[[remote]]")))
        );
    }

    #[test]
    fn yes_no_asks_use_the_sheet_and_forms_do_not() {
        let paste = Ask::Paste {
            pane: "p".into(),
            text: "a\nb".into(),
        };
        let clip = Ask::Clipboard {
            text: "x".into(),
            primary: false,
        };
        let rename = Ask::Rename {
            pane: "p".into(),
            current: String::new(),
        };
        assert!(uses_sheet(&paste) && uses_sheet(&clip));
        assert!(!uses_sheet(&rename));
        // 系统的确认框说的就是表单的标题与正文。
        let (title, message, yes) = sheet_text(&paste);
        assert!(!title.is_empty() && !yes.is_empty());
        assert!(message.contains('a'));
    }
}
