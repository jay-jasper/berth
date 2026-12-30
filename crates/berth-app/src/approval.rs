//! agent 等你确认时顶栏上的 ↑ ↓ ↩（终端区 spec §3）：按钮对应写进 pane 的按键。
//! 发「按键」而不是字节：daemon 按程序现在的模式编码（应用光标键模式下 ↑ 是 `ESC O A`）。

use term_proto::msg::{KeyInput, NamedKey};

/// 按钮名 → 一次按键：上、下、回车；别的不认。
pub fn key_input(key: &str) -> Option<KeyInput> {
    let named = match key {
        "up" => NamedKey::Up,
        "down" => NamedKey::Down,
        "enter" => NamedKey::Enter,
        _ => return None,
    };
    Some(KeyInput {
        key: named as i32,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_named_presses() {
        assert_eq!(key_input("up").map(|k| k.key), Some(NamedKey::Up as i32));
        assert_eq!(
            key_input("down").map(|k| k.key),
            Some(NamedKey::Down as i32)
        );
        assert_eq!(
            key_input("enter").map(|k| k.key),
            Some(NamedKey::Enter as i32)
        );
        assert!(key_input("rm -rf").is_none());
    }
}
