//! 画布要用户确认的几件事（S5a 规格 6.5–6.7），都用侧栏的表单弹层：多行粘贴、程序写剪贴板、打开不寻常的链接。

use berth_shell::form::{Button, CANCEL, Form, Item};

/// 一个窗口同时只有一件在等确认。
#[derive(Clone, Debug, PartialEq, Eq)]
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
}

/// 「确定」那个按钮的动作名。
pub const YES: &str = "yes";
/// 预览几行、每行几个字。
const LINES: usize = 5;
const WIDTH: usize = 60;

pub fn form(ask: &Ask) -> Form {
    let (title, items, yes, danger) = match ask {
        Ask::Paste { text, .. } => {
            let mut items = vec![Item::Danger(
                "这个程序不支持括号粘贴：每一行都会像按了回车一样立刻执行。".into(),
            )];
            items.extend(preview(text));
            let title = format!("粘贴 {} 行？", text.lines().count());
            (title, items, "粘贴", true)
        }
        Ask::Clipboard { text, .. } => {
            let mut items = vec![Item::Muted("会盖掉剪贴板里现在的内容：".into())];
            items.extend(preview(text));
            ("让程序写剪贴板？".into(), items, "允许", false)
        }
        Ask::Link { uri, why, reveal } => {
            let items = vec![
                Item::Danger((*why).into()),
                Item::Text(berth_ui_model::links::shown(uri)),
            ];
            match reveal {
                Some(_) => ("在文件管理器里显示？".into(), items, "显示", false),
                None => ("打开这个地址？".into(), items, "打开", true),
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
        buttons: vec![Button::new("取消", CANCEL), yes],
        submit: String::new(),
    }
}

/// 看不见、或者会打乱显示顺序的字符：控制字符、零宽字符、双向文字的控制符。
fn hidden(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}'
            | '\u{E0000}'..='\u{E007F}')
}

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
            shown.push_str(&format!("…（后面还有 {more} 个字）"));
        }
        items.push(Item::Text(shown));
    }
    if count > LINES {
        items.push(Item::Muted(format!("……还有 {} 行", count - LINES)));
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
