//! 落地页（设计基础 spec §3）：没有 pane 或者没连上时内容区中间那一列。这里只把快捷键写成给人看的样子。

use berth_shell::keys::{Chord, KeyCode};

/// 快捷键给人看的写法：macOS 是「⌃⌥⇧⌘T」（苹果的顺序），别处是「Ctrl+Shift+T」。没绑键 = 空。
pub fn key_label(c: Option<Chord>, mac: bool) -> String {
    let Some(c) = c else {
        return String::new();
    };
    let key = match c.code {
        KeyCode::Char(ch) => ch.to_uppercase().to_string(),
        KeyCode::Enter if mac => "↩".into(),
        KeyCode::Tab if mac => "⇥".into(),
        KeyCode::Escape if mac => "⎋".into(),
        KeyCode::Backspace if mac => "⌫".into(),
        KeyCode::Delete if mac => "⌦".into(),
        KeyCode::Up if mac => "↑".into(),
        KeyCode::Down if mac => "↓".into(),
        KeyCode::Left if mac => "←".into(),
        KeyCode::Right if mac => "→".into(),
        KeyCode::F(n) => format!("F{n}"),
        KeyCode::Other(code) => format!("#{code}"),
        other => format!("{other:?}"),
    };
    let m = c.mods;
    if mac {
        let mut s = String::new();
        for (on, sym) in [(m.ctrl, "⌃"), (m.alt, "⌥"), (m.shift, "⇧"), (m.logo, "⌘")] {
            if on {
                s.push_str(sym);
            }
        }
        return s + &key;
    }
    let mut parts: Vec<&str> = Vec::new();
    for (on, name) in [
        (m.ctrl, "Ctrl"),
        (m.alt, "Alt"),
        (m.shift, "Shift"),
        (m.logo, if cfg!(windows) { "Win" } else { "Super" }),
    ] {
        if on {
            parts.push(name);
        }
    }
    let mut s = parts.join("+");
    if !s.is_empty() {
        s.push('+');
    }
    s + &key
}

#[cfg(test)]
mod tests {
    use super::*;
    use berth_shell::keys::Mods;

    /// 方向键、F 键这些写成人话（不是 `F(5)`）；徽标键 Windows 写 Win、Linux 写 Super。
    #[test]
    fn named_keys_read_like_keys() {
        let ch = |code| Chord {
            code,
            mods: Mods::default(),
        };
        assert_eq!(key_label(Some(ch(KeyCode::F(5))), false), "F5");
        assert_eq!(key_label(Some(ch(KeyCode::Up)), true), "↑");
        assert_eq!(key_label(Some(ch(KeyCode::PageDown)), false), "PageDown");
        let logo = Chord {
            code: KeyCode::Char('k'),
            mods: Mods {
                logo: true,
                ..Default::default()
            },
        };
        let want = if cfg!(windows) { "Win+K" } else { "Super+K" };
        assert_eq!(key_label(Some(logo), false), want);
    }

    #[test]
    fn labels_follow_the_platform() {
        let c = Chord {
            code: KeyCode::Char('t'),
            mods: Mods {
                shift: true,
                logo: true,
                ..Default::default()
            },
        };
        assert_eq!(key_label(Some(c), true), "⇧⌘T");
        let c = Chord {
            code: KeyCode::Char('t'),
            mods: Mods {
                shift: true,
                ctrl: true,
                ..Default::default()
            },
        };
        assert_eq!(key_label(Some(c), false), "Ctrl+Shift+T");
        assert_eq!(key_label(None, true), "");
    }
}
