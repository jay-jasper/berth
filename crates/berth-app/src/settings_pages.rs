//! 设置的各页（设置重做 spec）：页 → 分节 → 设置项。一项 = 名字、一行说明、控件，对应配置里的一个键。
//! 外观、快捷键、远端机器、远程控制这几页各有自己的表单（`appearance_page`、`prefs`）；这里是其余的「数据页」，
//! 还有跨页的搜索。保存只写和打开时不一样的项。

use berth_client::config::{Config, NOTIFY_EVENTS, ProgramWrite, Setting};
use berth_i18n::tr;
use berth_shell::form::{Button, Form, Item, Submit};

pub const SAVE: &str = "settings.save";
/// 开关、选项一改就交回来：马上存（输入框的字等离开、回车）。
pub const CHANGE: &str = "settings.change";
pub const OPEN_FILE: &str = "settings.file";
pub const OPEN_LOGS: &str = "settings.logs";
pub const OPEN_PROMPTS: &str = "settings.prompts";
pub const CHECK_UPDATE: &str = "settings.check-update";
pub const INSTALL_SKILL: &str = "settings.skill";
/// 搜索：动作是 `search:<字>`（左边页面列表上面的框）。
pub const SEARCH: &str = "search:";

/// 左边的页（顺序就是列表的顺序）：(id, 名字)。
pub fn pages() -> Vec<(&'static str, &'static str)> {
    vec![
        ("general", tr!("通用")),
        ("appearance", tr!("外观")),
        ("terminal", tr!("终端")),
        ("ai", tr!("AI")),
        ("notify", tr!("消息通知")),
        ("keys", tr!("快捷键")),
        ("remotes", tr!("远端机器")),
        ("remote", tr!("远程控制")),
        ("privacy", tr!("隐私与安全")),
        ("advanced", tr!("高级")),
    ]
}

/// 页的名字（页头用）。
fn page_title(page: &str) -> &'static str {
    pages()
        .into_iter()
        .find(|(id, _)| *id == page)
        .map_or("", |(_, name)| name)
}

/// 设置项的类型：控件与「表单的字 ↔ 配置的值」。
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Text,
    /// 整数（最小、最大）。
    Int(i64, i64),
    Float,
    Toggle,
    /// 几选一（分段控件）。
    Choice(Vec<(String, String)>),
    /// 下拉。
    Select(Vec<(String, String)>),
    /// 空格分开的命令与参数。
    Words,
    /// 逗号分开的一串。
    Commas,
    /// `|` 分开的几条命令（每条空格分开）。
    Commands,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// 表单里的键。
    pub key: &'static str,
    /// 配置里的表与键。
    pub table: &'static str,
    pub name: &'static str,
    /// 名字与说明：(原文, 当前语言的)。搜索两样都搜。
    pub label: (&'static str, &'static str),
    pub desc: (&'static str, &'static str),
    pub kind: Kind,
    /// 现在的值（表单的写法）。
    pub value: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub fields: Vec<Field>,
}

macro_rules! t {
    ($s:literal) => {
        ($s, berth_i18n::tr!($s))
    };
}

fn field(
    key: &'static str,
    at: (&'static str, &'static str),
    label: (&'static str, &'static str),
    desc: (&'static str, &'static str),
    kind: Kind,
    value: String,
) -> Field {
    Field {
        key,
        table: at.0,
        name: at.1,
        label,
        desc,
        kind,
        value,
    }
}

fn bool_str(b: bool) -> String {
    if b { "1" } else { "0" }.into()
}

fn opts(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(v, t)| (v.to_string(), t.to_string()))
        .collect()
}

const ICONS: [&str; 8] = [
    "dusk", "harbor", "mint", "ocean", "grape", "paper", "ink", "sakura",
];

/// 一页的各节（数据页；别的页是空的）。
pub fn sections(page: &str, c: &Config) -> Vec<Section> {
    // AI 页（自己画）搜索、「高级」里用的还是原来 Agent 页的那几项。
    let page = if page == "ai" { "agents" } else { page };
    let write = match c.program_write {
        ProgramWrite::Allow => "allow",
        ProgramWrite::Ask => "ask",
        ProgramWrite::Deny => "deny",
    };
    match page {
        "general" => vec![
            Section {
                title: tr!("界面"),
                fields: vec![
                    field(
                        "language",
                        ("app", "language"),
                        t!("语言"),
                        t!("界面用的语言；跟系统就照系统的首选语言；重启 Berth 后生效"),
                        Kind::Choice(opts(&[
                            ("auto", tr!("跟系统")),
                            ("zh", "中文"),
                            ("en", "English"),
                        ])),
                        c.language.clone(),
                    ),
                    field(
                        "icon",
                        ("app", "icon"),
                        t!("程序坞图标"),
                        t!("程序坞和应用切换器里的图标"),
                        Kind::Select(
                            ICONS
                                .iter()
                                .map(|i| (i.to_string(), i.to_string()))
                                .collect(),
                        ),
                        if c.app_icon.is_empty() {
                            "dusk".into()
                        } else {
                            c.app_icon.clone()
                        },
                    ),
                ],
            },
            Section {
                title: tr!("窗口与 pane"),
                fields: vec![field(
                    "undo_close",
                    ("pane", "undo_close_secs"),
                    t!("关掉的 pane 留多久可以恢复"),
                    t!("秒，0–3600；在这段时间里按「恢复关闭」能找回来"),
                    Kind::Int(0, 3600),
                    c.undo_close_secs.to_string(),
                )],
            },
            Section {
                title: tr!("更新"),
                fields: vec![field(
                    "update_check",
                    ("update", "check"),
                    t!("每天查一次有没有新版本"),
                    t!("有新版本时在窗口里提示，你点了才下载"),
                    Kind::Toggle,
                    bool_str(c.update_check),
                )],
            },
        ],
        "terminal" => vec![
            Section {
                title: tr!("字体"),
                fields: vec![
                    field(
                        "font_family",
                        ("font", "family"),
                        t!("字体"),
                        t!("逗号隔开，前面的优先；后面的补前面没有的字"),
                        Kind::Commas,
                        c.font_family.join(", "),
                    ),
                    field(
                        "font_size",
                        ("font", "size"),
                        t!("字号"),
                        t!("6–72"),
                        Kind::Float,
                        format!("{}", c.font_size),
                    ),
                ],
            },
            Section {
                title: tr!("行为"),
                fields: vec![
                    field(
                        "scrollback",
                        ("terminal", "scrollback_mib"),
                        t!("滚动历史"),
                        t!("每个 pane 最多留多少（MiB，0–1024）"),
                        Kind::Int(0, 1024),
                        c.scrollback_mib.to_string(),
                    ),
                    field(
                        "copy_on_select",
                        ("clipboard", "copy_on_select"),
                        t!("选中就复制"),
                        t!("用鼠标选中文字就放进剪贴板"),
                        Kind::Toggle,
                        bool_str(c.copy_on_select),
                    ),
                    field(
                        "word_chars",
                        ("terminal", "word_chars"),
                        t!("双击选词时算作词的一部分的字符"),
                        t!("除了字母数字，还有哪些字符连着选（比如 -_./）"),
                        Kind::Text,
                        c.word_chars.clone(),
                    ),
                    field(
                        "shell_integration",
                        ("shell", "integration"),
                        t!("shell 集成"),
                        t!("命令标记、当前目录、上一条命令的输出；新开的 pane 生效"),
                        Kind::Toggle,
                        bool_str(c.shell_integration),
                    ),
                    field(
                        "input_editor",
                        ("terminal", "input_editor"),
                        t!("现代输入框"),
                        t!(
                            "shell 在等输入时，pane 底下出现输入框：点哪里光标到哪里、能选中、多行（Shift+回车）、↑ 翻历史、Tab 补全、灰字建议按 → 接受、# 开头让 agent 写命令"
                        ),
                        Kind::Toggle,
                        bool_str(c.input_editor),
                    ),
                    field(
                        "blocks",
                        ("terminal", "blocks"),
                        t!("命令块"),
                        t!(
                            "每条命令和它的输出画成一块：块之间一条线、失败的左边标红；右键一块能复制命令、输出、重新执行"
                        ),
                        Kind::Toggle,
                        bool_str(c.blocks),
                    ),
                    field(
                        "image_files",
                        ("terminal", "image_files"),
                        t!("显示程序发来的图片文件"),
                        t!("允许程序让终端读本机的图片文件来显示（kitty 图片协议的文件方式）"),
                        Kind::Toggle,
                        bool_str(c.image_files),
                    ),
                ],
            },
        ],
        "agents" => vec![
            Section {
                title: tr!("用哪个 agent"),
                fields: vec![
                    field(
                        "chat_agent",
                        ("chat", "agent"),
                        t!("Chat pane 起的 agent"),
                        t!(
                            "命令与参数，空格隔开（要支持 ACP）；berth acp-claude 是内置的 Claude API agent"
                        ),
                        Kind::Words,
                        c.chat_agent.join(" "),
                    ),
                    field(
                        "issue_agent",
                        ("issue", "agent"),
                        t!("从 issue 开工用的 agent"),
                        t!("命令与参数，空格隔开"),
                        Kind::Words,
                        c.issue_agent.join(" "),
                    ),
                    field(
                        "ai_agent",
                        ("terminal", "ai_agent"),
                        t!("输入框里写命令的 agent"),
                        t!(
                            "输入框里 # 开头写一句话时用它（命令与参数，那句话接在最后）；空着 = 找装着的 claude / codex / gemini"
                        ),
                        Kind::Words,
                        c.ai_agent.join(" "),
                    ),
                    field(
                        "try_agents",
                        ("try", "agents"),
                        t!("一题多做可选的 agent"),
                        t!("用 | 隔开几条命令，比如 claude | codex | aider --yes"),
                        Kind::Commands,
                        c.try_agents
                            .iter()
                            .map(|a| a.join(" "))
                            .collect::<Vec<_>>()
                            .join(" | "),
                    ),
                ],
            },
            Section {
                title: tr!("空闲与命名"),
                fields: vec![
                    field(
                        "sleep_after",
                        ("agent", "sleep_after_hours"),
                        t!("闲着多久自动休眠"),
                        t!("小时，0 = 不自动；休眠的 agent 点它时接回会话"),
                        Kind::Int(0, 720),
                        c.sleep_after_hours.to_string(),
                    ),
                    field(
                        "naming_command",
                        ("naming", "command"),
                        t!("给 pane 起名用的命令"),
                        t!("命令与参数，空格隔开；空着就不自动起名"),
                        Kind::Words,
                        c.naming_command.join(" "),
                    ),
                    field(
                        "naming_summarize",
                        ("naming", "summarize"),
                        t!("起名时总结 agent 在做什么"),
                        t!("把最近的对话交给上面的命令，让它起一个说明在做什么的名字"),
                        Kind::Toggle,
                        bool_str(c.naming_summarize),
                    ),
                ],
            },
        ],
        "notify" => vec![
            Section {
                title: tr!("什么时候通知"),
                fields: NOTIFY_EVENTS
                    .iter()
                    .map(|e| {
                        let (label, desc) = match *e {
                            "blocked" => (t!("agent 在等你"), t!("要你批准、回答问题")),
                            "error" => (t!("agent 出错"), t!("agent 报错停下")),
                            "done" => (t!("agent 做完"), t!("一轮做完、等你下一句")),
                            _ => (
                                t!("程序发来的通知"),
                                t!("终端里的程序发的通知（OSC 9 / 777）"),
                            ),
                        };
                        field(
                            notify_key(e),
                            ("notify", "events"),
                            label,
                            desc,
                            Kind::Toggle,
                            bool_str(c.notify_events.iter().any(|x| x == e)),
                        )
                    })
                    .collect(),
            },
            Section {
                title: tr!("怎么通知"),
                fields: vec![
                    field(
                        "notify_delay",
                        ("notify", "delay_secs"),
                        t!("等多久才发"),
                        t!("秒，0–3600；这段时间里你回到那个 pane 就不发了"),
                        Kind::Int(0, 3600),
                        c.notify_delay_secs.to_string(),
                    ),
                    field(
                        "notify_command",
                        ("notify", "command"),
                        t!("另外跑的命令"),
                        t!("命令与参数，空格隔开；发通知时也跑它（比如推到手机）"),
                        Kind::Words,
                        c.notify_command.join(" "),
                    ),
                ],
            },
        ],
        "privacy" => vec![Section {
            title: tr!("程序能做什么"),
            fields: vec![
                field(
                    "program_write",
                    ("clipboard", "program_write"),
                    t!("程序写剪贴板"),
                    t!("终端里的程序（OSC 52）要往系统剪贴板里写"),
                    Kind::Choice(opts(&[
                        ("allow", tr!("允许")),
                        ("ask", tr!("先问")),
                        ("deny", tr!("不许")),
                    ])),
                    write.into(),
                ),
                field(
                    "confirm_program_opens",
                    ("links", "confirm_program_opens"),
                    t!("程序要开网页时先问我"),
                    t!("不是你点的链接，是程序自己要开的"),
                    Kind::Toggle,
                    bool_str(c.confirm_program_opens),
                ),
                field(
                    "browser",
                    ("browser", "path"),
                    t!("浏览器"),
                    t!("给 agent 用的 Chromium 系浏览器的可执行文件；空着 = 自己找"),
                    Kind::Text,
                    c.browser_path.clone(),
                ),
            ],
        }],
        _ => Vec::new(),
    }
}

/// 通知的每种事在表单里的键。
fn notify_key(e: &str) -> &'static str {
    match e {
        "blocked" => "notify_blocked",
        "error" => "notify_error",
        "done" => "notify_done",
        _ => "notify_message",
    }
}

/// 页下面的按钮（打开文件夹、现在检查之类）。
fn page_buttons(page: &str) -> Vec<Button> {
    match page {
        "general" => vec![Button::new(tr!("现在检查更新"), CHECK_UPDATE)],
        "agents" => vec![
            Button::new(tr!("打开提示词文件夹"), OPEN_PROMPTS),
            Button::new(tr!("给 agent 装上 Berth 的技能"), INSTALL_SKILL),
        ],
        "advanced" | "privacy" => vec![
            Button::new(tr!("打开配置文件"), OPEN_FILE),
            Button::new(tr!("打开日志文件夹"), OPEN_LOGS),
        ],
        _ => vec![Button::new(tr!("打开配置文件"), OPEN_FILE)],
    }
}

/// 改了什么时候生效的小标签：看说明原文写没写（新开的 pane 才生效、重启才生效）。
fn when_applied(desc: &str) -> &'static str {
    if desc.contains("重启") {
        tr!("重启后生效")
    } else if desc.contains("新开的 pane 生效") || desc.contains("新开的 pane 才") {
        tr!("新 pane 生效")
    } else {
        ""
    }
}

/// 一项的控件与说明。`typed`：上次填的（保存出错时照原样摆回去）。
fn items_of(f: &Field, typed: Option<&Submit>) -> Vec<Item> {
    let value = typed
        .and_then(|t| t.values.get(f.key).cloned())
        .unwrap_or_else(|| f.value.clone());
    let control = match &f.kind {
        Kind::Toggle => Item::Toggle {
            key: f.key.into(),
            label: f.label.1.into(),
            on: value == "1",
        },
        Kind::Choice(o) => Item::Choice {
            key: f.key.into(),
            options: o.clone(),
            selected: value,
        },
        Kind::Select(o) => Item::Select {
            key: f.key.into(),
            options: o.clone(),
            selected: value,
        },
        _ => Item::Input {
            key: f.key.into(),
            label: f.label.1.into(),
            initial: value,
        },
    };
    vec![Item::Row {
        label: f.label.1.into(),
        help: f.desc.1.into(),
        tag: when_applied(f.desc.0).into(),
        control: Box::new(control),
    }]
}

/// 一页所有设置项的表单条目（不带页头）：别的页借用（AI 页的「高级」）。
pub fn field_items(page: &str, c: &Config) -> Vec<Item> {
    sections(page, c)
        .iter()
        .flat_map(|s| s.fields.iter().flat_map(|f| items_of(f, None)))
        .collect()
}

/// 一页的表单（页名列表放在最前面，由调用方插）。`query` 非空：所有数据页里匹配的项。
pub fn form(
    page: &str,
    c: &Config,
    status: Option<String>,
    typed: Option<&Submit>,
    query: &str,
) -> Form {
    let mut items = Vec::new();
    let searching = !query.trim().is_empty();
    let shown: Vec<(String, Section)> = match searching {
        true => search(c, query),
        false => sections(page, c)
            .into_iter()
            .map(|s| (s.title.to_string(), s))
            .collect(),
    };
    if searching && shown.is_empty() {
        items.push(Item::Muted(tr!("没有找到「{q}」", q = query.trim())));
    }
    if page == "advanced" && !searching {
        items.push(Item::Muted(tr!("高级").into()));
        items.push(Item::Text(tr!(
            "大部分设置都在左边各页里；结构复杂的（终端的 16 色、[keys] 以外的快捷方式、仓库的 berth.toml）在配置文件里改。"
        ).into()));
    }
    let count: usize = shown.iter().map(|(_, s)| s.fields.len()).sum();
    items.insert(
        0,
        Item::Heading {
            title: match searching {
                true => tr!("搜索结果").to_string(),
                false => page_title(page).to_string(),
            },
            summary: count_summary(count, shown.len()),
        },
    );
    for (title, s) in &shown {
        items.push(Item::Section(title.clone()));
        for f in &s.fields {
            items.extend(items_of(f, typed));
        }
    }
    Form {
        id: format!("settings-{page}"),
        title: tr!("设置").into(),
        items,
        status: status.map(|s| {
            let error = s != tr!("已保存");
            (s, error)
        }),
        buttons: if searching {
            Vec::new()
        } else {
            page_buttons(page)
        },
        submit: SAVE.into(),
        submit_shift: String::new(),
        change: CHANGE.into(),
        keys: Vec::new(),
        bottom: false,
    }
}

/// 所有数据页里名字、说明（原文或当前语言）带着 `query` 的项，按「页 · 节」分组。
pub fn search(c: &Config, query: &str) -> Vec<(String, Section)> {
    let q = query.trim().to_lowercase();
    let hit = |f: &Field| {
        [f.label.0, f.label.1, f.desc.0, f.desc.1]
            .iter()
            .any(|s| s.to_lowercase().contains(&q))
    };
    let mut out = Vec::new();
    for (id, name) in pages() {
        for s in sections(id, c) {
            let fields: Vec<Field> = s.fields.into_iter().filter(|f| hit(f)).collect();
            if !fields.is_empty() {
                out.push((
                    format!("{name} · {}", s.title),
                    Section {
                        title: s.title,
                        fields,
                    },
                ));
            }
        }
    }
    out
}

/// 有匹配项的页（搜索时左边只留这些）。
pub fn pages_with_hits(c: &Config, query: &str) -> Vec<&'static str> {
    let names: Vec<String> = search(c, query).into_iter().map(|(t, _)| t).collect();
    pages()
        .into_iter()
        .filter(|(_, name)| names.iter().any(|t| t.starts_with(&format!("{name} · "))))
        .map(|(id, _)| id)
        .collect()
}

/// 一项表单里的字 → 配置的值。写错了的说出来。
fn setting(f: &Field, text: &str) -> Result<Setting, String> {
    let words = |s: &str| s.split_whitespace().map(str::to_string).collect::<Vec<_>>();
    Ok(match &f.kind {
        Kind::Text | Kind::Choice(_) | Kind::Select(_) => Setting::Str(text.trim().into()),
        Kind::Toggle => Setting::Bool(text == "1"),
        Kind::Int(min, max) => {
            let n: i64 = text
                .trim()
                .parse()
                .map_err(|_| tr!("{what}要写整数", what = f.label.1))?;
            if n < *min || n > *max {
                return Err(tr!(
                    "{what}要在 {min} 到 {max} 之间",
                    what = f.label.1,
                    min = min,
                    max = max
                ));
            }
            Setting::Int(n)
        }
        Kind::Float => Setting::Float(
            text.trim()
                .parse()
                .map_err(|_| tr!("{what}要写数字", what = f.label.1))?,
        ),
        // 空着 = 回到默认（agent 用默认的、不自动起名……）：删掉这个键，不写空列表（配置不收空的）。
        Kind::Words if text.trim().is_empty() => Setting::Remove,
        Kind::Words => Setting::List(words(text)),
        Kind::Commas => Setting::List(
            text.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect(),
        ),
        Kind::Commands => Setting::Lists(
            text.split('|')
                .map(words)
                .filter(|a| !a.is_empty())
                .collect(),
        ),
    })
}

/// 要写进配置的：和打开时不一样的项。`inputs`：输入框也算（离开、回车时）；不算时只看开关、选项（一改就存）。
/// 通知的几种事合成一个键（`notify.events`）。
pub fn edits(
    page: &str,
    c: &Config,
    s: &Submit,
    query: &str,
    inputs: bool,
) -> Result<Vec<(&'static str, &'static str, Setting)>, String> {
    let fields: Vec<Field> = match query.trim().is_empty() {
        true => sections(page, c)
            .into_iter()
            .flat_map(|s| s.fields)
            .collect(),
        false => search(c, query)
            .into_iter()
            .flat_map(|(_, s)| s.fields)
            .collect(),
    };
    let mut out = Vec::new();
    let mut events_changed = false;
    for f in &fields {
        let Some(now) = s.values.get(f.key) else {
            continue;
        };
        let is_input = !matches!(f.kind, Kind::Toggle | Kind::Choice(_) | Kind::Select(_));
        if (is_input && !inputs) || *now == f.value {
            continue;
        }
        if f.table == "notify" && f.name == "events" {
            events_changed = true;
            continue;
        }
        out.push((f.table, f.name, setting(f, now)?));
    }
    if events_changed {
        let events: Vec<String> = NOTIFY_EVENTS
            .iter()
            .filter(|e| {
                let k = notify_key(e);
                s.values
                    .get(k)
                    .map_or_else(|| c.notify_events.iter().any(|x| x == *e), |v| v == "1")
            })
            .map(|e| e.to_string())
            .collect();
        out.push(("notify", "events", Setting::List(events)));
    }
    Ok(out)
}

/// 「N 项 · M 组」：英文按单复数写（1 item、2 items）。
fn count_summary(items: usize, groups: usize) -> String {
    let items = match items {
        1 => tr!("1 项").to_string(),
        n => tr!("{n} 项", n = n).to_string(),
    };
    let groups = match groups {
        1 => tr!("1 组").to_string(),
        n => tr!("{n} 组", n = n).to_string(),
    };
    format!("{items} · {groups}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_items_are_rows() {
        let f = form("general", &Config::default(), None, None, "");
        assert!(matches!(f.items.first(), Some(Item::Heading { .. })));
        assert!(f.items.iter().any(|i| matches!(i, Item::Section(_))));
        let rows = f
            .items
            .iter()
            .filter(|i| matches!(i, Item::Row { .. }))
            .count();
        let fields: usize = sections("general", &Config::default())
            .iter()
            .map(|s| s.fields.len())
            .sum();
        assert_eq!(rows, fields);
        assert!(f.items.iter().all(|i| !matches!(
            i,
            Item::Toggle { .. } | Item::Choice { .. } | Item::Input { .. }
        )));
    }

    /// 说明里写了「新开的 pane 生效」的项，行上带小标签（设置与弹窗 spec：重启 / 新 pane 才生效的标出来）。
    #[test]
    fn new_pane_settings_are_tagged() {
        let f = form("terminal", &Config::default(), None, None, "");
        let tag = f.items.iter().find_map(|i| match i {
            Item::Row { label, tag, .. } if label == tr!("shell 集成") => Some(tag.clone()),
            _ => None,
        });
        assert_eq!(tag.as_deref(), Some(tr!("新 pane 生效")));
    }

    /// 改了要重启才生效的（界面语言）：行上带「重启后生效」。
    #[test]
    fn restart_settings_are_tagged() {
        let f = form("general", &Config::default(), None, None, "");
        let tag = f.items.iter().find_map(|i| match i {
            Item::Row { label, tag, .. } if label == tr!("语言") => Some(tag.clone()),
            _ => None,
        });
        assert_eq!(tag.as_deref(), Some(tr!("重启后生效")));
    }

    /// 「N 项 · M 组」。
    #[test]
    fn counts_read_naturally() {
        assert_eq!(
            super::count_summary(1, 2),
            format!("{} · {}", tr!("1 项"), tr!("{n} 组", n = 2))
        );
    }

    #[test]
    fn search_results_use_rows() {
        let f = form("general", &Config::default(), None, None, "语言");
        assert!(matches!(f.items.first(), Some(Item::Heading { .. })));
        assert!(f.items.iter().any(|i| matches!(i, Item::Row { .. })));
    }

    fn submit(pairs: &[(&str, &str)]) -> Submit {
        Submit {
            action: SAVE.into(),
            values: pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    /// 每个数据页都有表单、每项都有说明。
    #[test]
    fn every_data_page_has_fields_with_descriptions() {
        let c = Config::default();
        for page in ["general", "terminal", "agents", "notify", "privacy"] {
            let s = sections(page, &c);
            assert!(!s.is_empty(), "{page}");
            for f in s.iter().flat_map(|s| &s.fields) {
                assert!(!f.desc.0.is_empty(), "{page}/{}", f.key);
            }
            assert!(!form(page, &c, None, None, "").items.is_empty());
        }
    }

    /// 只写改动到的项；数字写错不写、说出来；开关一改就存时不看输入框。
    #[test]
    fn only_changed_fields_are_written() {
        let c = Config::default();
        let e = edits(
            "terminal",
            &c,
            &submit(&[("scrollback", "64"), ("copy_on_select", "1")]),
            "",
            true,
        )
        .unwrap();
        assert_eq!(
            e,
            vec![
                ("terminal", "scrollback_mib", Setting::Int(64)),
                ("clipboard", "copy_on_select", Setting::Bool(true)),
            ]
        );
        assert!(edits("terminal", &c, &submit(&[("scrollback", "lots")]), "", true).is_err());
        assert!(edits("terminal", &c, &submit(&[("scrollback", "5000")]), "", true).is_err());
        let only_switch = edits(
            "terminal",
            &c,
            &submit(&[("scrollback", "64"), ("copy_on_select", "1")]),
            "",
            false,
        )
        .unwrap();
        assert_eq!(
            only_switch,
            vec![("clipboard", "copy_on_select", Setting::Bool(true))]
        );
        let agents = edits(
            "agents",
            &c,
            &submit(&[("try_agents", "claude | aider --yes")]),
            "",
            true,
        )
        .unwrap();
        assert_eq!(
            agents,
            vec![(
                "try",
                "agents",
                Setting::Lists(vec![
                    vec!["claude".into()],
                    vec!["aider".into(), "--yes".into()]
                ])
            )]
        );
    }

    /// 空着的命令（agent、起名）：删掉这个键回到默认，不写配置不收的空列表。
    #[test]
    fn an_emptied_command_removes_the_key() {
        let c = Config {
            naming_command: vec!["my-namer".into()],
            ..Default::default()
        };
        let e = edits("agents", &c, &submit(&[("naming_command", "  ")]), "", true).unwrap();
        assert_eq!(e, vec![("naming", "command", Setting::Remove)]);
    }

    /// 通知的几种事合成一个键。
    #[test]
    fn notify_events_are_one_key() {
        let c = Config {
            notify_events: vec!["blocked".into()],
            ..Default::default()
        };
        let e = edits("notify", &c, &submit(&[("notify_done", "1")]), "", false).unwrap();
        assert_eq!(
            e,
            vec![(
                "notify",
                "events",
                Setting::List(vec!["blocked".into(), "done".into()])
            )]
        );
    }

    /// 搜索：名字、说明都搜（原文也搜），按「页 · 节」分组；搜不到是空的。
    #[test]
    fn search_finds_fields_across_pages() {
        let c = Config::default();
        let hits = search(&c, "剪贴板");
        let keys: Vec<&str> = hits
            .iter()
            .flat_map(|(_, s)| s.fields.iter().map(|f| f.key))
            .collect();
        assert!(
            keys.contains(&"copy_on_select") && keys.contains(&"program_write"),
            "{keys:?}"
        );
        assert!(pages_with_hits(&c, "剪贴板").contains(&"privacy"));
        assert!(search(&c, "zzzz-nothing").is_empty());
        // 搜索结果里改一项：写的就是那一项。
        let e = edits(
            "general",
            &c,
            &submit(&[("copy_on_select", "1")]),
            "剪贴板",
            false,
        )
        .unwrap();
        assert_eq!(
            e,
            vec![("clipboard", "copy_on_select", Setting::Bool(true))]
        );
    }
}
