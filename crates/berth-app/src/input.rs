//! 外壳层的 `KeyInput` → term-core 的 `KeyEvent`（计划 4 接 PTY 时直接复用）。

use berth_shell::keys::{KeyCode, KeyInput};
use term_core::keys::{Key, KeyEvent, Modifiers};

/// 字符键：有文字且没按 Ctrl 时用文字（保留 Shift 后的大写与符号），否则用键位；
/// logo（Cmd / 徽标键）丢弃：这类组合在第一道分发里已归外壳，或者不该送终端。
pub fn to_term_key(key: &KeyInput) -> Option<KeyEvent> {
    let k = match key.code {
        KeyCode::Char(c) => {
            let typed = key.text.as_deref().and_then(|t| t.chars().next());
            match typed {
                Some(t) if !key.mods.ctrl => Key::Char(t),
                _ => Key::Char(c),
            }
        }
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
    Some(KeyEvent {
        key: k,
        mods: Modifiers {
            shift: key.mods.shift,
            alt: key.mods.alt,
            ctrl: key.mods.ctrl,
        },
    })
}
