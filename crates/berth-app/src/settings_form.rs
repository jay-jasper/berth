//! 设置窗口（商业计划 C2）：表单弹层里改常用的设置，保存时只改动到的那几个键（`config::write_settings`），
//! 用户自己写的注释与别的项原样留着。配色、快捷命令、远端这些结构化的仍在配置文件里写（按钮打开它）。

use berth_client::config::{Config, ProgramWrite, Setting};
use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, Form, Item, Submit};

pub const SAVE: &str = "settings.save";
pub const OPEN_FILE: &str = "settings.file";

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

/// 表单（`status`：上一次保存的问题）。
pub fn form(c: &Config, status: Option<String>) -> Form {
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
        choice("icon", &icons, icon),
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
    ];
    Form {
        id: "settings".into(),
        title: tr!("设置").into(),
        items,
        status: status.map(|s| (s, true)),
        buttons: vec![
            Button::new(tr!("打开配置文件"), OPEN_FILE),
            Button::new(tr!("取消"), CANCEL),
            Button::new(tr!("保存"), SAVE),
        ],
        submit: SAVE.into(),
        submit_shift: String::new(),
        change: String::new(),
        keys: Vec::new(),
        bottom: false,
    }
}

/// 表单交上来的值 → 要写的几项。看不懂的数字：说出来，不写。
pub fn edits(s: &Submit) -> Result<Vec<(&'static str, &'static str, Setting)>, String> {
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
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_round_trips_into_edits() {
        let c = Config::default();
        let f = form(&c, None);
        let mut values = std::collections::BTreeMap::new();
        for item in &f.items {
            match item {
                Item::Input { key, initial, .. } => {
                    values.insert(key.clone(), initial.clone());
                }
                Item::Toggle { key, on, .. } => {
                    values.insert(key.clone(), if *on { "1" } else { "0" }.to_string());
                }
                Item::Choice { key, selected, .. } => {
                    values.insert(key.clone(), selected.clone());
                }
                _ => {}
            }
        }
        let s = Submit {
            action: SAVE.into(),
            values,
        };
        let e = edits(&s).unwrap();
        // 写回去、再读出来，和原来一样。
        let dir = std::env::temp_dir().join(format!("berth-sf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        berth_client::config::write_settings(&path, &e).unwrap();
        let (back, warnings) = berth_client::config::load(&path);
        assert!(warnings.is_empty(), "{warnings:?}");
        let back = back.unwrap();
        assert_eq!(back.font_size, c.font_size);
        assert_eq!(back.scrollback_mib, c.scrollback_mib);
        assert_eq!(back.chat_agent, c.chat_agent);
        assert_eq!(back.language, c.language);
        let _ = std::fs::remove_dir_all(&dir);
        // 数字写错：说出来。
        let mut bad = s.clone();
        bad.values.insert("font_size".into(), "big".into());
        assert!(edits(&bad).is_err());
    }
}
