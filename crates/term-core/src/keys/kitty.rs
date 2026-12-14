//! Kitty 键盘协议的编码（<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>）。
//!
//! 一次按键写成 `CSI 键码[:shifted[:base]] ; 修饰键[:事件类型] ; 文字 u`；一批功能键保留传统的样子
//!（`CSI 1 ; 修饰键 A`、`CSI 15 ; 修饰键 ~`）。程序用五个标志位逐项打开（「渐进增强」）：
//!
//! | 位 | 名字 | 打开之后 |
//! |---|---|---|
//! | 1 | 消歧 | Esc、带 Ctrl / Alt 等的文字键、带修饰键的 Enter / Tab / 退格、小键盘用转义码；纯文字照旧 |
//! | 2 | 事件类型 | 重复与松开也上报（`:2`、`:3`） |
//! | 4 | 备用键 | 键码后面带上 Shift 之后的字符与标准布局下的字符 |
//! | 8 | 全部按键 | 文字键、Enter / Tab / 退格、修饰键自己都用转义码 |
//! | 16 | 关联文字 | 转义码的第三个字段带上这次按键产生的文字（配合 8） |

use std::fmt::Write as _;

use super::{Key, KeyEvent, KeyKind, ModifierKey};

pub const DISAMBIGUATE: u32 = 1;
pub const EVENT_TYPES: u32 = 2;
pub const ALTERNATES: u32 = 4;
pub const ALL_KEYS: u32 = 8;
pub const TEXT: u32 = 16;

/// 一个键在协议里的写法。
enum Form {
    /// `CSI 码 … u`。
    U(u32),
    /// `CSI 1 ; … 字母`（不带修饰键时就是 `CSI 字母`）。
    Letter(u8),
    /// `CSI 号 ; … ~`。
    Tilde(u32),
}

/// 不产生文字的键的写法（文档的 "Functional key definitions" 表）。文字键不在这里。
fn functional(key: Key) -> Option<Form> {
    Some(match key {
        Key::Escape => Form::U(27),
        Key::Enter => Form::U(13),
        Key::Tab => Form::U(9),
        Key::Backspace => Form::U(127),
        Key::Insert => Form::Tilde(2),
        Key::Delete => Form::Tilde(3),
        Key::PageUp => Form::Tilde(5),
        Key::PageDown => Form::Tilde(6),
        Key::Up => Form::Letter(b'A'),
        Key::Down => Form::Letter(b'B'),
        Key::Right => Form::Letter(b'C'),
        Key::Left => Form::Letter(b'D'),
        Key::KpBegin => Form::Letter(b'E'),
        Key::End => Form::Letter(b'F'),
        Key::Home => Form::Letter(b'H'),
        Key::F(1) => Form::Letter(b'P'),
        Key::F(2) => Form::Letter(b'Q'),
        // F3 不能是 `CSI R`：那是光标位置报告的结尾。
        Key::F(3) => Form::Tilde(13),
        Key::F(4) => Form::Letter(b'S'),
        Key::F(n @ 5..=12) => Form::Tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]),
        Key::F(n @ 13..=35) => Form::U(57376 + u32::from(n - 13)),
        Key::CapsLock => Form::U(57358),
        Key::ScrollLock => Form::U(57359),
        Key::NumLock => Form::U(57360),
        Key::PrintScreen => Form::U(57361),
        Key::Pause => Form::U(57362),
        Key::Menu => Form::U(57363),
        Key::KpDigit(n @ 0..=9) => Form::U(57399 + u32::from(n)),
        Key::KpDecimal => Form::U(57409),
        Key::KpDivide => Form::U(57410),
        Key::KpMultiply => Form::U(57411),
        Key::KpSubtract => Form::U(57412),
        Key::KpAdd => Form::U(57413),
        Key::KpEnter => Form::U(57414),
        Key::KpEqual => Form::U(57415),
        Key::KpSeparator => Form::U(57416),
        Key::Modifier(m) => Form::U(match m {
            ModifierKey::LeftShift => 57441,
            ModifierKey::LeftControl => 57442,
            ModifierKey::LeftAlt => 57443,
            ModifierKey::LeftSuper => 57444,
            ModifierKey::LeftHyper => 57445,
            ModifierKey::LeftMeta => 57446,
            ModifierKey::RightShift => 57447,
            ModifierKey::RightControl => 57448,
            ModifierKey::RightAlt => 57449,
            ModifierKey::RightSuper => 57450,
            ModifierKey::RightHyper => 57451,
            ModifierKey::RightMeta => 57452,
            ModifierKey::IsoLevel3Shift => 57453,
            ModifierKey::IsoLevel5Shift => 57454,
        }),
        _ => return None,
    })
}

/// 小键盘上产生文字的键打出来的字符（Enter 不算：它有自己的键码）。
fn keypad_text(key: Key) -> Option<char> {
    match super::legacy::keypad(key) {
        Some((_, '\r')) | None => None,
        Some((_, c)) => Some(c),
    }
}

/// 文字键的键码：不带 Shift 的那个字符（字母取小写）。
fn key_code(c: char) -> u32 {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => u32::from(l),
        _ => u32::from(c),
    }
}

/// 按当前屏的标志 `flags`（非零）编码一次按键。不上报的事件返回空。
pub fn encode_kitty(ev: &KeyEvent, flags: u32) -> Vec<u8> {
    let all = flags & ALL_KEYS != 0;
    let report_events = flags & EVENT_TYPES != 0;
    let release = ev.kind == KeyKind::Release;
    if release && !report_events {
        return Vec::new();
    }
    let m = ev.mods;
    // 除了 Shift 之外的修饰键：有它们，文字键就不再是「打字」。锁定状态不算。
    let beyond_shift = m.alt || m.ctrl || m.sup || m.hyper || m.meta;
    let (form, alternates) = match ev.key {
        Key::Char(c) => {
            if !all && !beyond_shift {
                // 打字：按下与重复就是文字本身（文字带不了事件类型）；松开用转义码报。
                if !release {
                    let mut buf = [0u8; 4];
                    return ev
                        .text
                        .unwrap_or(c)
                        .encode_utf8(&mut buf)
                        .as_bytes()
                        .to_vec();
                }
            }
            (Form::U(key_code(c)), Some(c))
        }
        // 小键盘上产生文字的键：没开「全部按键」时和主键盘的文字键一样是打字
        //（协议说的是「不产生文字的小键盘键」才单独编码）；用转义码时用小键盘自己的键码。
        key if !all && !beyond_shift && !release && keypad_text(key).is_some() => {
            let typed = ev.text.or(keypad_text(key)).expect("checked");
            let mut buf = [0u8; 4];
            return typed.encode_utf8(&mut buf).as_bytes().to_vec();
        }
        Key::Enter | Key::Tab | Key::Backspace if !all => {
            // 不带修饰键时保持老样子（程序崩了没关掉协议，用户还能在 shell 里敲命令）；
            // 它们也没有松开事件。
            if release {
                return Vec::new();
            }
            if !(beyond_shift || m.shift) {
                return vec![match ev.key {
                    Key::Enter => b'\r',
                    Key::Tab => b'\t',
                    _ => 0x7f,
                }];
            }
            (functional(ev.key).expect("listed"), None)
        }
        // 修饰键自己只在「全部按键」下上报；三个锁定键也算（kitty 的 is_modifier_key）。
        Key::Modifier(_) | Key::CapsLock | Key::NumLock | Key::ScrollLock if !all => {
            return Vec::new();
        }
        key => match functional(key) {
            Some(form) => (form, None),
            None => return Vec::new(),
        },
    };

    // 修饰键字段：1 + 各位；后面可以带事件类型。都是默认值时整个字段省略。
    let mods = 1
        + u32::from(m.shift)
        + 2 * u32::from(m.alt)
        + 4 * u32::from(m.ctrl)
        + 8 * u32::from(m.sup)
        + 16 * u32::from(m.hyper)
        + 32 * u32::from(m.meta)
        + 64 * u32::from(m.caps_lock)
        + 128 * u32::from(m.num_lock);
    let event = match ev.kind {
        KeyKind::Repeat if report_events => 2,
        KeyKind::Release => 3,
        _ => 1,
    };
    let mods_field = if event != 1 {
        format!("{mods}:{event}")
    } else if mods != 1 {
        mods.to_string()
    } else {
        String::new()
    };

    let mut out = String::from("\x1b[");
    match form {
        Form::U(code) => {
            let _ = write!(out, "{code}");
            // 备用键：Shift 之后的字符（按着 Shift 时），标准布局下的字符（和键码不一样时）。
            if flags & ALTERNATES != 0
                && let Some(c) = alternates
            {
                let shifted = ev.shifted.filter(|_| m.shift).map(u32::from);
                let base = ev.base.map(u32::from).filter(|b| *b != key_code(c));
                match (shifted, base) {
                    (Some(s), Some(b)) => {
                        let _ = write!(out, ":{s}:{b}");
                    }
                    (Some(s), None) => {
                        let _ = write!(out, ":{s}");
                    }
                    (None, Some(b)) => {
                        let _ = write!(out, "::{b}");
                    }
                    (None, None) => {}
                }
            }
            // 关联文字：只在按下与重复时带；控制字符不算文字。
            let text = ev
                .text
                .filter(|_| flags & TEXT != 0 && !release)
                .filter(|c| !c.is_control());
            match text {
                Some(t) => {
                    let _ = write!(out, ";{mods_field};{}", u32::from(t));
                }
                None if !mods_field.is_empty() => {
                    let _ = write!(out, ";{mods_field}");
                }
                None => {}
            }
            out.push('u');
        }
        Form::Letter(letter) => {
            if !mods_field.is_empty() {
                let _ = write!(out, "1;{mods_field}");
            }
            out.push(letter as char);
        }
        Form::Tilde(number) => {
            let _ = write!(out, "{number}");
            if !mods_field.is_empty() {
                let _ = write!(out, ";{mods_field}");
            }
            out.push('~');
        }
    }
    out.into_bytes()
}
