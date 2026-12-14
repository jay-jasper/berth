//! X keysym → `KeyInput`（纯函数，全平台编译，便于测试）。

use berth_shell::keys::{KeyCode, KeyInput, Mods};

/// 修饰键的 keysym 返回 `None`；可打印 ASCII 报成 `Char`（字母小写）。
pub fn map_keyval(keyval: u32, mods: Mods, text: Option<String>) -> Option<KeyInput> {
    let code = match keyval {
        0xffe1..=0xffee | 0xfe03 => return None,
        0xff0d | 0xff8d => KeyCode::Enter,
        0xff09 | 0xfe20 => KeyCode::Tab,
        0xff08 => KeyCode::Backspace,
        0xff1b => KeyCode::Escape,
        0xff51 => KeyCode::Left,
        0xff52 => KeyCode::Up,
        0xff53 => KeyCode::Right,
        0xff54 => KeyCode::Down,
        0xff50 => KeyCode::Home,
        0xff57 => KeyCode::End,
        0xff55 => KeyCode::PageUp,
        0xff56 => KeyCode::PageDown,
        0xff63 => KeyCode::Insert,
        0xffff => KeyCode::Delete,
        0xffbe..=0xffc9 => KeyCode::F((keyval - 0xffbe + 1) as u8),
        0x20..=0x7e => KeyCode::Char(char::from(keyval as u8).to_ascii_lowercase()),
        other => KeyCode::Other(other),
    };
    Some(KeyInput {
        code,
        mods,
        text,
        repeat: false,
        release: false,
    })
}
