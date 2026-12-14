//! 外壳层的 `KeyInput` → term-core 的 `KeyEvent`（计划 4 接 PTY 时直接复用）。

use berth_shell::keys::{KeyCode, KeyInput};
use term_core::keys::{Key, KeyEvent, Modifiers};

/// 字符键：有文字且没按 Ctrl 时用文字（保留 Shift 后的大写与符号），否则用键位；
/// 带 logo（Cmd / 徽标键）的组合返回 None：它们在第一道分发里已归外壳，没绑定的也不该送终端。
pub fn to_term_key(key: &KeyInput) -> Option<KeyEvent> {
    to_term_key_with(key, cfg!(target_os = "macos"))
}

/// `option_as_alt`（docs/07 第 2 节，macOS 默认开）：Alt 组合用键位字符并带 Alt，
/// 而不是 Option 组合出的文字（å、∫ ……）。
pub fn to_term_key_with(key: &KeyInput, option_as_alt: bool) -> Option<KeyEvent> {
    if key.mods.logo {
        return None;
    }
    // AltGr（Windows 报成 Ctrl+Alt）产生了文字就是在打字：送文字，去掉 Ctrl / Alt。
    // 与 berth_shell::keys::route_key 的 AltGr 规则一致。
    let typed = key.text.as_deref().and_then(|t| t.chars().next());
    if key.mods.ctrl
        && key.mods.alt
        && let Some(t) = typed
    {
        return Some(KeyEvent::new(Key::Char(t), Modifiers::default()));
    }
    let k = match key.code {
        KeyCode::Char(c) => match typed {
            Some(_) if key.mods.alt && option_as_alt => Key::Char(c),
            Some(t) if !key.mods.ctrl => Key::Char(t),
            _ => Key::Char(c),
        },
        KeyCode::Enter => Key::Enter,
        KeyCode::Tab => Key::Tab,
        KeyCode::Escape => Key::Escape,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Insert => Key::Insert,
        KeyCode::Delete => Key::Delete,
        KeyCode::F(n) => Key::F(n),
        KeyCode::Other(_) => return None,
    };
    Some(KeyEvent::new(
        k,
        Modifiers {
            shift: key.mods.shift,
            alt: key.mods.alt,
            ctrl: key.mods.ctrl,
            ..Modifiers::default()
        },
    ))
}

/// 外壳的按键 → 协议的按键（daemon 再按 pane 当前的键盘模式编码，见 berthd 的 `to_term_key`）。
/// 归外壳的组合（带 logo）与不认识的键返回 None。
pub fn to_proto_key(key: &KeyInput) -> Option<term_proto::msg::KeyInput> {
    use term_proto::msg::NamedKey;
    let ev = to_term_key(key)?;
    let (named, ch, f) = match ev.key {
        Key::Char(c) => (NamedKey::Char, u32::from(c), 0),
        Key::Enter => (NamedKey::Enter, 0, 0),
        Key::Tab => (NamedKey::Tab, 0, 0),
        Key::Escape => (NamedKey::Escape, 0, 0),
        Key::Backspace => (NamedKey::Backspace, 0, 0),
        Key::Up => (NamedKey::Up, 0, 0),
        Key::Down => (NamedKey::Down, 0, 0),
        Key::Left => (NamedKey::Left, 0, 0),
        Key::Right => (NamedKey::Right, 0, 0),
        Key::Home => (NamedKey::Home, 0, 0),
        Key::End => (NamedKey::End, 0, 0),
        Key::PageUp => (NamedKey::PageUp, 0, 0),
        Key::PageDown => (NamedKey::PageDown, 0, 0),
        Key::Insert => (NamedKey::Insert, 0, 0),
        Key::Delete => (NamedKey::Delete, 0, 0),
        Key::F(n) => (NamedKey::F, 0, u32::from(n)),
        // 协议里还没有的键（小键盘、修饰键自己……）：计划 4 加协议字段之前不发。
        _ => return None,
    };
    Some(term_proto::msg::KeyInput {
        key: named as i32,
        ch,
        f,
        shift: ev.mods.shift,
        alt: ev.mods.alt,
        ctrl: ev.mods.ctrl,
        // 新字段（Super、事件类型、文字……）：窗口层接线时填（S4a 计划 4 的 Task 7）。
        ..Default::default()
    })
}

#[cfg(test)]
mod proto_tests {
    use super::to_proto_key;
    use berth_shell::keys::{KeyCode, KeyInput, Mods};
    use term_proto::msg::NamedKey;

    fn key(code: KeyCode, mods: Mods, text: Option<&str>) -> KeyInput {
        KeyInput {
            code,
            mods,
            text: text.map(str::to_owned),
            repeat: false,
        }
    }

    fn fields(k: &KeyInput) -> (NamedKey, u32, u32, bool, bool, bool) {
        let p = to_proto_key(k).expect("mapped");
        (
            NamedKey::try_from(p.key).unwrap(),
            p.ch,
            p.f,
            p.shift,
            p.alt,
            p.ctrl,
        )
    }

    #[test]
    fn proto_key_round_trips_through_the_daemon_mapping() {
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        assert_eq!(
            fields(&key(KeyCode::Char('c'), ctrl, None)),
            (NamedKey::Char, 'c' as u32, 0, false, false, true)
        );
        assert_eq!(
            fields(&key(KeyCode::Enter, Mods::default(), None)).0,
            NamedKey::Enter
        );
        assert_eq!(
            fields(&key(KeyCode::Up, Mods::default(), None)).0,
            NamedKey::Up
        );
        assert_eq!(
            fields(&key(KeyCode::F(5), Mods::default(), None)),
            (NamedKey::F, 0, 5, false, false, false)
        );
        // macOS 默认 option_as_alt：Option 组合用键位字符；其他平台用输入的文字。
        let alt_b = if cfg!(target_os = "macos") {
            'b'
        } else {
            '∫'
        };
        assert_eq!(
            fields(&key(KeyCode::Char('b'), alt, Some("∫"))),
            (NamedKey::Char, alt_b as u32, 0, false, true, false)
        );
        assert_eq!(
            fields(&key(KeyCode::Tab, shift, None)),
            (NamedKey::Tab, 0, 0, true, false, false)
        );
        assert_eq!(
            fields(&key(KeyCode::Char('e'), Mods::default(), Some("é"))).1,
            'é' as u32
        );
        let cmd = Mods {
            logo: true,
            ..Mods::default()
        };
        assert!(to_proto_key(&key(KeyCode::Char('t'), cmd, Some("t"))).is_none());
    }
}
