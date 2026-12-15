//! 多行粘贴的确认弹层（S5a 规格 6.5）：程序没开括号粘贴时，每个换行都等于按一次回车。

use berth_shell::form::{Button, CANCEL, Form, Item};

pub const PASTE: &str = "paste";
/// 预览几行、每行几个字。
const LINES: usize = 5;
const WIDTH: usize = 60;

pub fn form(text: &str) -> Form {
    let lines: Vec<&str> = text.lines().collect();
    let mut items = vec![Item::Danger(
        "这个程序不支持括号粘贴：每一行都会像按了回车一样立刻执行。".into(),
    )];
    for line in lines.iter().take(LINES) {
        // 控制字符粘贴时会去掉，预览里显示成「·」。
        let mut shown: String = line
            .chars()
            .take(WIDTH)
            .map(|c| if c.is_control() && c != '\t' { '·' } else { c })
            .collect();
        if line.chars().count() > WIDTH {
            shown.push('…');
        }
        items.push(Item::Text(shown));
    }
    if lines.len() > LINES {
        items.push(Item::Muted(format!("……还有 {} 行", lines.len() - LINES)));
    }
    Form {
        id: "paste".into(),
        title: format!("粘贴 {} 行？", lines.len()),
        items,
        status: None,
        buttons: vec![
            Button::new("取消", CANCEL),
            Button::new("粘贴", PASTE).danger(),
        ],
        submit: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_is_short_and_shows_hidden_characters() {
        let long = "x".repeat(100);
        let f = form(&format!("ls\x1b[A\n{long}\n3\n4\n5\n6\n7\n"));
        assert_eq!(f.title, "粘贴 7 行？");
        assert!(f.items.contains(&Item::Text("ls·[A".into())));
        assert!(
            f.items
                .contains(&Item::Text(format!("{}…", "x".repeat(60))))
        );
        assert!(f.items.contains(&Item::Muted("……还有 2 行".into())));
        assert!(!f.items.contains(&Item::Text("6".into())));
    }
}
