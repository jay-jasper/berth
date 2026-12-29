//! 首次启动的欢迎弹层（商业计划 C2）：选语言、给 agent 装 berth 的 skill、几个常用的键。
//! 答过一次（哪个按钮都算，Esc 也算）就在数据目录里留个记号，不再出现。

use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, Form, Item, Submit};
use berth_shell::keys::ShortcutStyle;
use std::path::{Path, PathBuf};

pub const START: &str = "welcome.start";
pub const SETTINGS: &str = "welcome.settings";
/// 欢迎页上的三块常用操作。
pub const NEW: &str = "welcome.new";
pub const REPO: &str = "welcome.repo";
pub const PALETTE: &str = "welcome.palette";

/// 答过欢迎弹层的记号。
pub fn marker(data_dir: &Path) -> PathBuf {
    data_dir.join("welcomed")
}

pub fn form(language: &str) -> Form {
    let keys = match ShortcutStyle::current() {
        ShortcutStyle::MacCmd => ["Cmd+T", "Cmd+D", "Cmd+Shift+E", "Cmd+Shift+P", "Cmd+,"],
        ShortcutStyle::CtrlShift => [
            "Ctrl+Shift+T",
            "Ctrl+Shift+D",
            "Ctrl+Shift+E",
            "Ctrl+Shift+P",
            "Ctrl+Shift+,",
        ],
    };
    let what = [
        tr!("新建 pane"),
        tr!("向右分屏"),
        tr!("写一段长的再发给 agent"),
        tr!("命令面板"),
        tr!("设置"),
    ];
    // 欢迎页（设置与弹窗重做 spec §2）：铺在内容区，不是弹窗；id 的 `page-` 前缀告诉外壳这么画。
    let mut items = vec![
        Item::Heading {
            title: tr!("欢迎使用 Berth").into(),
            summary: tr!("泊于此，行于远。终端，也是 agent 的工作台。").into(),
        },
        Item::Section(tr!("开始之前").into()),
        Item::Row {
            label: tr!("语言").into(),
            help: String::new(),
            tag: String::new(),
            control: Box::new(Item::Choice {
                key: "language".into(),
                options: vec![
                    ("auto".into(), tr!("跟系统").into()),
                    ("zh".into(), "中文".into()),
                    ("en".into(), "English".into()),
                ],
                selected: language.into(),
            }),
        },
        Item::Row {
            label: tr!("给 Claude Code 装 berth 技能").into(),
            help: tr!(
                "写到 ~/.claude/skills/berth（装了 Codex 也写一份），agent 就会用 berth 开 pane、看改动。以后也能运行 berth skill install。"
            )
            .into(),
            tag: String::new(),
            control: Box::new(Item::Toggle {
                key: "skill".into(),
                label: tr!("给 Claude Code 装 berth 技能").into(),
                on: false,
            }),
        },
        Item::Section(tr!("常用快捷键").into()),
    ];
    // 常用快捷键：操作名在左、键在右（命令面板已经是上面的一块，这里不重复）。
    items.extend(
        keys.iter()
            .zip(what)
            .filter(|(_, w)| *w != tr!("命令面板"))
            .map(|(k, w)| Item::Row {
                label: w.to_string(),
                help: String::new(),
                tag: String::new(),
                control: Box::new(Item::Mono(k.to_string())),
            }),
    );
    Form {
        id: "page-welcome".into(),
        title: tr!("欢迎使用 Berth").into(),
        items,
        status: None,
        // 前三个画成常用操作块，最后两个在底部右边。
        buttons: vec![
            Button::new(tr!("新建 pane"), NEW),
            Button::new(tr!("添加仓库…"), REPO),
            Button::new(tr!("命令面板"), PALETTE),
            Button::new(tr!("打开设置"), SETTINGS),
            Button::new(tr!("开始"), START),
        ],
        submit: START.into(),
        submit_shift: String::new(),
        change: String::new(),
        keys: Vec::new(),
        bottom: false,
    }
}

/// 用户在欢迎弹层上选的：(要改成的语言，没改就是 None；要不要装 skill)。跳过：什么都不做。
pub fn choice(current_language: &str, s: &Submit) -> (Option<String>, bool) {
    if s.action == CANCEL {
        return (None, false);
    }
    let lang = s.text("language");
    let lang = (!lang.is_empty() && lang != current_language).then_some(lang);
    (lang, s.on("skill"))
}

/// 和窗口同目录的命令行程序 `berth`。
pub fn berth_cli() -> PathBuf {
    let name = if cfg!(windows) { "berth.exe" } else { "berth" };
    // 解开符号链接只在 macOS / Linux 上要；Windows 上解出来是 \\?\C:\… 的写法，放进 pane 的命令行不一定认。
    std::env::current_exe()
        .and_then(|e| {
            if cfg!(windows) {
                Ok(e)
            } else {
                e.canonicalize()
            }
        })
        .map(|e| e.with_file_name(name))
        .unwrap_or_else(|_| PathBuf::from(name))
}

/// 和窗口同目录的 `berth`：`berth skill install`。返回给用户看的一句话。
pub fn install_skill() -> String {
    let exe = berth_cli();
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(["skill", "install"])
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 从窗口程序起命令行程序：不弹控制台窗口。
        cmd.creation_flags(0x0800_0000);
    }
    match cmd.output() {
        Ok(out) if out.status.success() => tr!("skill 装好了").into(),
        Ok(out) => tr!(
            "skill 没装上：{why}",
            why = String::from_utf8_lossy(&out.stderr).trim()
        ),
        Err(e) => tr!("skill 没装上：{why}", why = e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_is_a_page() {
        let f = form("auto");
        assert!(f.id.starts_with("page-"));
        assert!(matches!(f.items.first(), Some(Item::Heading { .. })));
        for a in [NEW, REPO, PALETTE] {
            assert!(f.buttons.iter().any(|b| b.action == a), "{a}");
        }
        assert!(f.items.iter().any(|i| matches!(i, Item::Section(_))));
    }

    #[test]
    fn skipping_changes_nothing() {
        let mut s = Submit {
            action: CANCEL.into(),
            values: [
                ("language".to_string(), "en".to_string()),
                ("skill".to_string(), "1".to_string()),
            ]
            .into(),
        };
        assert_eq!(choice("auto", &s), (None, false));
        s.action = START.into();
        assert_eq!(choice("auto", &s), (Some("en".into()), true));
        assert_eq!(choice("en", &s), (None, true));
        assert!(form("auto").items.len() > 5);
    }
}
