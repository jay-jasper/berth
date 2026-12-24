//! 设置窗口（商业计划 C2）：表单弹层里改常用的设置，保存时只改动到的那几个键（`config::write_settings`），
//! 用户自己写的注释与别的项原样留着。配色、快捷命令、远端这些结构化的仍在配置文件里写（按钮打开它）。

use berth_client::config::{Config, ProgramWrite, Setting};
use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, Form, Item, Submit};

pub const SAVE: &str = "settings.save";
/// 开关、选项一改就交回来：马上存（输入框的字等回车 / 保存）。
pub const CHANGE: &str = "settings.change";
pub const OPEN_FILE: &str = "settings.file";
pub const APPEARANCE: &str = "settings.appearance";

const ICONS: [&str; 8] = [
    "dusk", "harbor", "mint", "ocean", "grape", "paper", "ink", "sakura",
];

fn input(key: &str, label: &str, initial: String) -> Item {
    Item::Input {
        key: key.into(),
        label: label.into(),
        initial,
    }
}

fn toggle(key: &str, label: &str, on: bool) -> Item {
    Item::Toggle {
        key: key.into(),
        label: label.into(),
        on,
    }
}

fn choice(key: &str, options: &[(&str, &str)], selected: &str) -> Item {
    Item::Choice {
        key: key.into(),
        options: options
            .iter()
            .map(|(v, t)| (v.to_string(), t.to_string()))
            .collect(),
        selected: selected.into(),
    }
}

/// 表单（`status`：上一次保存的问题；`typed`：那次填的，照原样摆回去）。
pub fn form(c: &Config, status: Option<String>, typed: Option<&Submit>) -> Form {
    let icon = if c.app_icon.is_empty() {
        "dusk"
    } else {
        c.app_icon.as_str()
    };
    let icons: Vec<(&str, &str)> = ICONS.iter().map(|i| (*i, *i)).collect();
    let write = match c.program_write {
        ProgramWrite::Allow => "allow",
        ProgramWrite::Ask => "ask",
        ProgramWrite::Deny => "deny",
    };
    let items = vec![
        Item::Muted(tr!("界面").into()),
        Item::Text(tr!("语言").into()),
        choice(
            "language",
            &[("auto", tr!("跟系统")), ("zh", "中文"), ("en", "English")],
            &c.language,
        ),
        input(
            "font_family",
            tr!("字体（逗号隔开，前面的优先）"),
            c.font_family.join(", "),
        ),
        input("font_size", tr!("字号（6–72）"), format!("{}", c.font_size)),
        Item::Text(tr!("程序坞图标").into()),
        // 八个图标：下拉比一排按钮省地方。
        Item::Select {
            key: "icon".into(),
            options: icons
                .iter()
                .map(|(v, t)| (v.to_string(), t.to_string()))
                .collect(),
            selected: icon.into(),
        },
        Item::Muted(tr!("终端").into()),
        input(
            "scrollback",
            tr!("滚动历史（MiB，0–1024）"),
            c.scrollback_mib.to_string(),
        ),
        toggle("copy_on_select", tr!("选中就复制"), c.copy_on_select),
        toggle(
            "shell_integration",
            tr!("shell 集成（命令标记、当前目录）"),
            c.shell_integration,
        ),
        Item::Text(tr!("程序写剪贴板").into()),
        choice(
            "program_write",
            &[
                ("allow", tr!("允许")),
                ("ask", tr!("先问")),
                ("deny", tr!("不许")),
            ],
            write,
        ),
        input(
            "undo_close",
            tr!("关掉的 pane 留多久可以恢复（秒，0–3600）"),
            c.undo_close_secs.to_string(),
        ),
        Item::Muted(tr!("agent").into()),
        input(
            "sleep_after",
            tr!("闲着多久自动休眠（小时，0 = 不自动）"),
            c.sleep_after_hours.to_string(),
        ),
        input(
            "chat_agent",
            tr!("Chat pane 起的 agent（命令与参数，空格隔开）"),
            c.chat_agent.join(" "),
        ),
        input(
            "browser",
            tr!("浏览器（Chromium 系的可执行文件；空着 = 自己找）"),
            c.browser_path.clone(),
        ),
        Item::Muted(tr!("其他").into()),
        toggle(
            "update_check",
            tr!("每天查一次有没有新版本"),
            c.update_check,
        ),
        toggle(
            "confirm_program_opens",
            tr!("程序要开网页时先问我（不是我点的链接）"),
            c.confirm_program_opens,
        ),
    ];
    let items = match typed {
        None => items,
        Some(t) => items
            .into_iter()
            .map(|item| match item {
                Item::Input {
                    key,
                    label,
                    initial,
                } => Item::Input {
                    initial: t.values.get(&key).cloned().unwrap_or(initial),
                    key,
                    label,
                },
                Item::Toggle { key, label, on } => Item::Toggle {
                    on: t.values.get(&key).map_or(on, |v| v == "1"),
                    key,
                    label,
                },
                Item::Choice {
                    key,
                    options,
                    selected,
                } => Item::Choice {
                    selected: t.values.get(&key).cloned().unwrap_or(selected),
                    key,
                    options,
                },
                Item::Select {
                    key,
                    options,
                    selected,
                } => Item::Select {
                    selected: t.values.get(&key).cloned().unwrap_or(selected),
                    key,
                    options,
                },
                other => other,
            })
            .collect(),
    };
    Form {
        id: "settings".into(),
        title: tr!("设置").into(),
        items,
        // 「已保存」（开关一改就存了）不是错误，别的都是保存时的问题。
        status: status.map(|s| {
            let error = s != tr!("已保存");
            (s, error)
        }),
        buttons: vec![
            Button::new(tr!("外观…"), APPEARANCE),
            Button::new(tr!("打开配置文件"), OPEN_FILE),
            Button::new(tr!("取消"), CANCEL),
            Button::new(tr!("保存"), SAVE),
        ],
        submit: SAVE.into(),
        submit_shift: String::new(),
        change: CHANGE.into(),
        keys: Vec::new(),
        bottom: false,
    }
}

/// 表单刚打开时各项的值（没动过的项就是这些）。
fn initial(c: &Config) -> Submit {
    let mut values = std::collections::BTreeMap::new();
    for item in form(c, None, None).items {
        match item {
            Item::Input { key, initial, .. } => {
                values.insert(key, initial);
            }
            Item::Toggle { key, on, .. } => {
                values.insert(key, if on { "1" } else { "0" }.to_string());
            }
            Item::Choice { key, selected, .. } | Item::Select { key, selected, .. } => {
                values.insert(key, selected);
            }
            _ => {}
        }
    }
    Submit {
        action: SAVE.into(),
        values,
    }
}

/// 要写进配置的：只有和打开时不一样的项。没动过的不写——默认值以后变了照样跟着变，
/// 写法特别的（比如参数里带空格的 `[chat] agent`）也不会被表单的简单写法改掉。
pub fn edits(c: &Config, s: &Submit) -> Result<Vec<(&'static str, &'static str, Setting)>, String> {
    let before = all(&initial(c)).unwrap_or_default();
    Ok(all(s)?
        .into_iter()
        .filter(|e| !before.contains(e))
        .collect())
}

/// 开关、选项、下拉一改就存（`CHANGE`）：只看它们，输入框按打开时的值算（正打着的字不写、不合规的也不拦着开关）。
pub fn switch_edits(
    c: &Config,
    s: &Submit,
) -> Result<Vec<(&'static str, &'static str, Setting)>, String> {
    let mut only = s.clone();
    for item in form(c, None, None).items {
        if let Item::Input { key, initial, .. } = item {
            only.values.insert(key, initial);
        }
    }
    edits(c, &only)
}

/// 表单交上来的值 → 每一项。看不懂的数字：说出来，不写。
fn all(s: &Submit) -> Result<Vec<(&'static str, &'static str, Setting)>, String> {
    let int = |key: &str, what: &str| -> Result<i64, String> {
        s.text(key)
            .trim()
            .parse::<i64>()
            .map_err(|_| tr!("{what}要写整数", what = what))
    };
    let size: f64 = s
        .text("font_size")
        .trim()
        .parse()
        .map_err(|_| tr!("字号要写数字").to_string())?;
    let families: Vec<String> = s
        .text("font_family")
        .split(',')
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    let agent: Vec<String> = s
        .text("chat_agent")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    Ok(vec![
        ("app", "language", Setting::Str(s.text("language"))),
        ("font", "family", Setting::List(families)),
        ("font", "size", Setting::Float(size)),
        ("app", "icon", Setting::Str(s.text("icon"))),
        (
            "terminal",
            "scrollback_mib",
            Setting::Int(int("scrollback", tr!("滚动历史"))?),
        ),
        (
            "clipboard",
            "copy_on_select",
            Setting::Bool(s.on("copy_on_select")),
        ),
        (
            "shell",
            "integration",
            Setting::Bool(s.on("shell_integration")),
        ),
        (
            "clipboard",
            "program_write",
            Setting::Str(s.text("program_write")),
        ),
        (
            "pane",
            "undo_close_secs",
            Setting::Int(int("undo_close", tr!("恢复时长"))?),
        ),
        (
            "agent",
            "sleep_after_hours",
            Setting::Int(int("sleep_after", tr!("自动休眠"))?),
        ),
        ("chat", "agent", Setting::List(agent)),
        (
            "browser",
            "path",
            Setting::Str(s.text("browser").trim().into()),
        ),
        ("update", "check", Setting::Bool(s.on("update_check"))),
        (
            "links",
            "confirm_program_opens",
            Setting::Bool(s.on("confirm_program_opens")),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_items_are_written() {
        let c = Config {
            chat_agent: vec!["sh".into(), "-c".into(), "run x".into()],
            ..Config::default()
        };
        let mut s = initial(&c);
        assert_eq!(edits(&c, &s).unwrap(), Vec::new());
        s.values.insert("font_size".into(), "15".into());
        s.values.insert("copy_on_select".into(), "1".into());
        let e = edits(&c, &s).unwrap();
        assert_eq!(
            e,
            vec![
                ("font", "size", Setting::Float(15.0)),
                ("clipboard", "copy_on_select", Setting::Bool(true)),
            ]
        );
        // 数字写错：说出来。
        s.values.insert("font_size".into(), "big".into());
        assert!(edits(&c, &s).is_err());
        // 出错后照填的摆回去。
        let f = form(&c, Some("x".into()), Some(&s));
        assert!(f.items.iter().any(
            |i| matches!(i, Item::Input { key, initial, .. } if key == "font_size" && initial == "big")
        ));
    }

    #[test]
    fn switches_save_on_change_and_saved_is_not_an_error() {
        let c = berth_client::config::Config::default();
        let f = form(&c, Some(tr!("已保存").to_string()), None);
        assert_eq!(f.change, CHANGE);
        assert_eq!(f.status.map(|s| s.1), Some(false));
        let f = form(&c, Some("bad".into()), None);
        assert_eq!(f.status.map(|s| s.1), Some(true));
    }

    #[test]
    fn typing_in_a_text_field_does_not_save_but_a_switch_does() {
        let c = berth_client::config::Config::default();
        let mut sub = form(&c, None, None).defaults();
        // 字号正打到一半（「1」，不合规）：改了就存不碰它，也不因为它存不了开关。
        sub.insert("font_size".into(), "1".into());
        let s = Submit {
            action: CHANGE.into(),
            values: sub.clone(),
        };
        assert_eq!(switch_edits(&c, &s), Ok(vec![]));
        sub.insert(
            "update_check".into(),
            if c.update_check { "0" } else { "1" }.into(),
        );
        let s = Submit {
            action: CHANGE.into(),
            values: sub,
        };
        let e = switch_edits(&c, &s).unwrap();
        assert_eq!(e.len(), 1, "{e:?}");
        assert_eq!(e[0].1, "check");
    }

    #[test]
    fn the_program_opens_switch_is_written_under_links() {
        let c = berth_client::config::Config::default();
        let mut v = form(&c, None, None).defaults();
        v.insert("confirm_program_opens".into(), "1".into());
        let e = switch_edits(
            &c,
            &Submit {
                action: CHANGE.into(),
                values: v,
            },
        )
        .unwrap();
        assert_eq!(
            e,
            vec![(
                "links",
                "confirm_program_opens",
                berth_client::config::Setting::Bool(true)
            )]
        );
    }
}
