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
        return Some(KeyEvent {
            key: Key::Char(t),
            mods: Modifiers::default(),
        });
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
    Some(KeyEvent {
        key: k,
        mods: Modifiers {
            shift: key.mods.shift,
            alt: key.mods.alt,
            ctrl: key.mods.ctrl,
        },
    })
}
