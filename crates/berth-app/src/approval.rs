//! agent 等你确认时顶栏上的 ↑ ↓ ↩（终端区 spec §3）：按钮对应写进 pane 的按键。

/// 按钮名 → 写进 pane 的字节：上、下、回车各一下；别的不认。
pub fn key_bytes(key: &str) -> Option<&'static [u8]> {
    Some(match key {
        "up" => b"\x1b[A",
        "down" => b"\x1b[B",
        "enter" => b"\r",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_single_presses() {
        assert_eq!(key_bytes("up"), Some(&b"\x1b[A"[..]));
        assert_eq!(key_bytes("down"), Some(&b"\x1b[B"[..]));
        assert_eq!(key_bytes("enter"), Some(&b"\r"[..]));
        assert_eq!(key_bytes("rm -rf"), None);
    }
}
