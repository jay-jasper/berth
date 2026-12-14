//! NSEvent 的键 → `KeyInput`（纯函数，全平台编译，便于测试）。

use berth_shell::keys::{KeyCode, KeyInput, Mods};

const SHIFT: u64 = 1 << 17;
const CONTROL: u64 = 1 << 18;
const OPTION: u64 = 1 << 19;
const COMMAND: u64 = 1 << 20;

fn special(key_code: u16) -> Option<KeyCode> {
    Some(match key_code {
        36 => KeyCode::Enter,
        48 => KeyCode::Tab,
        51 => KeyCode::Backspace,
        53 => KeyCode::Escape,
        123 => KeyCode::Left,
        124 => KeyCode::Right,
        125 => KeyCode::Down,
        126 => KeyCode::Up,
        115 => KeyCode::Home,
        119 => KeyCode::End,
        116 => KeyCode::PageUp,
        121 => KeyCode::PageDown,
        117 => KeyCode::Delete,
        114 => KeyCode::Insert,
        122 => KeyCode::F(1),
        120 => KeyCode::F(2),
        99 => KeyCode::F(3),
        118 => KeyCode::F(4),
        96 => KeyCode::F(5),
        97 => KeyCode::F(6),
        98 => KeyCode::F(7),
        100 => KeyCode::F(8),
        101 => KeyCode::F(9),
        109 => KeyCode::F(10),
        103 => KeyCode::F(11),
        111 => KeyCode::F(12),
        _ => return None,
    })
}

/// `NSEventModifierFlags` 的原始位 → 修饰键。
pub fn mods_of(flags: u64) -> Mods {
    Mods {
        shift: flags & SHIFT != 0,
        ctrl: flags & CONTROL != 0,
        alt: flags & OPTION != 0,
        logo: flags & COMMAND != 0,
    }
}

/// `flags` 是 `NSEventModifierFlags` 的原始位。特殊键按 `keyCode`，其余取 `chars_ignoring_mods`
/// 的第一个字符（小写）；`text` 取 `chars`，为空或是控制字符时为 `None`。
pub fn map_key(
    key_code: u16,
    chars_ignoring_mods: &str,
    chars: &str,
    flags: u64,
) -> Option<KeyInput> {
    let code = match special(key_code) {
        Some(code) => code,
        None => {
            let c = chars_ignoring_mods.chars().next()?;
            KeyCode::Char(c.to_lowercase().next().unwrap_or(c))
        }
    };
    let mods = mods_of(flags);
    let printable = |c: char| !c.is_control() && !(0xF700..=0xF8FF).contains(&(c as u32));
    let text = (!chars.is_empty() && chars.chars().all(printable)).then(|| chars.to_owned());
    Some(KeyInput {
        code,
        mods,
        text,
        repeat: false,
        release: false,
    })
}
