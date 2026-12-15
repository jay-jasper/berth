//! Win32 虚拟键 → `KeyInput`（纯函数，全平台编译，便于测试）。

use berth_shell::keys::{KeyCode, KeyInput, Mods};

/// 修饰键本身返回 `None`；字母报成小写 `Char`（键位本身）。
pub fn map_vk(vk: u16, mods: Mods, text: Option<String>) -> Option<KeyInput> {
    let code = match vk {
        0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5 => return None,
        0x0D => KeyCode::Enter,
        0x09 => KeyCode::Tab,
        0x08 => KeyCode::Backspace,
        0x1B => KeyCode::Escape,
        0x25 => KeyCode::Left,
        0x26 => KeyCode::Up,
        0x27 => KeyCode::Right,
        0x28 => KeyCode::Down,
        0x24 => KeyCode::Home,
        0x23 => KeyCode::End,
        0x21 => KeyCode::PageUp,
        0x22 => KeyCode::PageDown,
        0x2D => KeyCode::Insert,
        0x2E => KeyCode::Delete,
        0x70..=0x7B => KeyCode::F((vk - 0x70 + 1) as u8),
        0x41..=0x5A => KeyCode::Char(char::from(vk as u8).to_ascii_lowercase()),
        0x30..=0x39 => KeyCode::Char(char::from(vk as u8)),
        0xDB => KeyCode::Char('['),
        0xDD => KeyCode::Char(']'),
        // 主键盘与小键盘的加减号（主键盘的加号键不按 Shift 是等号）。
        0xBB => KeyCode::Char('='),
        0x6B => KeyCode::Char('+'),
        0xBD | 0x6D => KeyCode::Char('-'),
        other => KeyCode::Other(u32::from(other)),
    };
    Some(KeyInput {
        code,
        mods,
        text,
        repeat: false,
        release: false,
    })
}
