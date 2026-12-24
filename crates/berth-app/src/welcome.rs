//! 首次启动的欢迎弹层（商业计划 C2）：选语言、给 agent 装 berth 的 skill、几个常用的键。
//! 答过一次（哪个按钮都算，Esc 也算）就在数据目录里留个记号，不再出现。

use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, Form, Item, Submit};
use berth_shell::keys::ShortcutStyle;
use std::path::{Path, PathBuf};

pub const START: &str = "welcome.start";
pub const SETTINGS: &str = "welcome.settings";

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
        tr!("快捷命令"),
        tr!("设置"),
    ];
    let mut items = vec![Item::Text(
        tr!("Berth 是终端，也是 agent 的工作台：每个 agent 一个 pane，侧栏看谁在忙、谁在等你。")
            .into(),
    )];
    items.extend(
        keys.iter()
            .zip(what)
            .map(|(k, w)| Item::Muted(format!("{k}  {w}"))),
    );
    items.extend([
        Item::Text(tr!("语言").into()),
        Item::Choice {
            key: "language".into(),
            options: vec![
                ("auto".into(), tr!("跟系统").into()),
                ("zh".into(), "中文".into()),
                ("en".into(), "English".into()),
            ],
            selected: language.into(),
        },
        Item::Toggle {
            key: "skill".into(),
            label: tr!(
                "给 Claude Code 装 berth 的 skill（写 ~/.claude/skills/berth/SKILL.md，装了 Codex 也写一份）：agent 就会用 berth 开 pane、看改动"
            )
            .into(),
            on: false,
        },
        Item::Muted(
            tr!("以后都能改：语言在设置里，skill 也可以运行 berth skill install 装。").into(),
        ),
    ]);
    Form {
        id: "welcome".into(),
        title: tr!("欢迎使用 Berth").into(),
        items,
        status: None,
        buttons: vec![
            Button::new(tr!("跳过"), CANCEL),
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
