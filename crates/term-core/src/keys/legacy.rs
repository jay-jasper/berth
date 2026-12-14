//! legacy 键盘编码：xterm 的表（ctlseqs 的 "PC-Style Function Keys"、"VT220-Style Function Keys"、
//! "Alt and Meta Keys"、modifyOtherKeys）。松开事件、修饰键自己不产生字节。

use super::{Key, KeyEvent, KeyKind};

/// 影响 legacy 编码的终端模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LegacyModes {
    /// 应用光标键（DECCKM，`?1`）：不带修饰键的光标键与 Home / End 发 SS3 形式。
    pub app_cursor: bool,
    /// 应用小键盘（DECKPAM / `?66`）：小键盘发 SS3 形式。
    pub app_keypad: bool,
    /// DECBKM（`?67`）：退格键发 BS（默认发 DEL）。
    pub backarrow_bs: bool,
    /// modifyOtherKeys 的级别（0 = 关）。
    pub modify_other_keys: u8,
}

/// 只看应用光标键模式的简写（其余模式按默认）。
pub fn encode_legacy(ev: &KeyEvent, app_cursor: bool) -> Vec<u8> {
    encode_legacy_with(
        ev,
        &LegacyModes {
            app_cursor,
            ..LegacyModes::default()
        },
    )
}

/// 应用小键盘模式下各键的 SS3 终结字节，以及数字模式下发的字符。
pub(super) fn keypad(key: Key) -> Option<(u8, char)> {
    Some(match key {
        Key::KpDigit(n @ 0..=9) => (b'p' + n, (b'0' + n) as char),
        Key::KpDecimal => (b'n', '.'),
        Key::KpDivide => (b'o', '/'),
        Key::KpMultiply => (b'j', '*'),
        Key::KpSubtract => (b'm', '-'),
        Key::KpAdd => (b'k', '+'),
        Key::KpEnter => (b'M', '\r'),
        Key::KpEqual => (b'X', '='),
        Key::KpSeparator => (b'l', ','),
        _ => return None,
    })
}

pub fn encode_legacy_with(ev: &KeyEvent, modes: &LegacyModes) -> Vec<u8> {
    let mut out = Vec::new();
    if ev.kind == KeyKind::Release {
        return out;
    }
    let m = ev.mods;
    // 修饰参数：1 + Shift(1) + Alt(2) + Ctrl(4) + Meta(8)。Super / Hyper 在 legacy 里没有位置。
    let modcode = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8 + 8 * m.meta as u8;
    let has_mods = modcode > 1;
    // 小键盘：应用模式下发 SS3 形式；数字模式下就是那个字符（Enter 是回车）。
    let key = match keypad(ev.key) {
        Some((ss3, _)) if modes.app_keypad && !has_mods => {
            out.extend_from_slice(&[0x1b, b'O', ss3]);
            return out;
        }
        Some((_, '\r')) => Key::Enter,
        Some((_, c)) => Key::Char(c),
        None => ev.key,
    };
    // modifyOtherKeys：没有（或不该用）传统编码的组合发 `CSI 27 ; 修饰参数 ; 码点 ~`。
    if let Some(code) = other_key_code(key, ev, modes.modify_other_keys) {
        out.extend_from_slice(format!("\x1b[27;{modcode};{code}~").as_bytes());
        return out;
    }
    // 没有 CSI 修饰参数形式的键：Alt 统一编码成 ESC 前缀。
    let alt_prefix = matches!(
        key,
        Key::Char(_) | Key::Enter | Key::Tab | Key::Backspace | Key::Escape
    );
    // Meta 和 Alt 一样（xterm 的 metaSendsEscape）。
    if alt_prefix && (m.alt || m.meta) {
        out.push(0x1b);
    }
    match key {
        Key::Char(c) => {
            if m.ctrl
                && let Some(b) = ctrl_byte(c)
            {
                out.push(b);
                return out;
            }
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
        Key::Enter => out.push(b'\r'),
        Key::Tab => {
            if m.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                out.push(b'\t');
            }
        }
        // 退格：默认发 DEL，按着 Ctrl 发 BS；DECBKM 置位时反过来。
        Key::Backspace => out.push(if m.ctrl != modes.backarrow_bs {
            0x08
        } else {
            0x7f
        }),
        Key::Escape => out.push(0x1b),
        Key::Up | Key::Down | Key::Right | Key::Left | Key::Home | Key::End | Key::KpBegin => {
            let letter = match key {
                Key::Up => b'A',
                Key::Down => b'B',
                Key::Right => b'C',
                Key::Left => b'D',
                Key::KpBegin => b'E',
                Key::Home => b'H',
                _ => b'F',
            };
            if has_mods {
                out.extend_from_slice(format!("\x1b[1;{modcode}{}", letter as char).as_bytes());
            } else if modes.app_cursor {
                out.extend_from_slice(&[0x1b, b'O', letter]);
            } else {
                out.extend_from_slice(&[0x1b, b'[', letter]);
            }
        }
        Key::Insert | Key::Delete | Key::PageUp | Key::PageDown => {
            let n = match key {
                Key::Insert => 2,
                Key::Delete => 3,
                Key::PageUp => 5,
                _ => 6,
            };
            tilde(&mut out, n, has_mods, modcode);
        }
        Key::F(n @ 1..=4) => {
            let letter = b"PQRS"[(n - 1) as usize];
            if has_mods {
                out.extend_from_slice(format!("\x1b[1;{modcode}{}", letter as char).as_bytes());
            } else {
                out.extend_from_slice(&[0x1b, b'O', letter]);
            }
        }
        // F5–F20：`CSI n ~`，编号里有几处空档（xterm 的表）。
        Key::F(n @ 5..=20) => {
            let code = [
                15u8, 17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34,
            ][(n - 5) as usize];
            tilde(&mut out, code, has_mods, modcode);
        }
        Key::Menu => tilde(&mut out, 29, has_mods, modcode),
        // F21 以上、锁定键、修饰键自己等：legacy 里没有编码。
        _ => out.clear(),
    }
    out
}

/// modifyOtherKeys 下该用 `CSI 27` 形式的键：返回它的码点。
///
/// 级别 2：带 Ctrl / Alt / Meta 的字符键（只带 Shift 的可打印字符照常，空格除外），
/// 和带任何修饰键的 Enter / Tab / 退格 / Esc。
/// 级别 1：只有那些没有传统编码的 Ctrl 组合（`Ctrl+1`、`Ctrl+,`……）；Ctrl+字母、Tab、Enter、退格照旧。
fn other_key_code(key: Key, ev: &KeyEvent, level: u8) -> Option<u32> {
    let m = ev.mods;
    let any = m.shift || m.alt || m.ctrl || m.meta;
    match (level, key) {
        (0, _) => None,
        (1, Key::Char(c)) if m.ctrl && ctrl_byte(c).is_none() => Some(u32::from(c)),
        (1, _) => None,
        (_, Key::Char(c)) if m.ctrl || m.alt || m.meta || (m.shift && c == ' ') => {
            Some(u32::from(c))
        }
        (_, Key::Enter) if any => Some(13),
        (_, Key::Tab) if any => Some(9),
        (_, Key::Backspace) if any => Some(127),
        (_, Key::Escape) if any => Some(27),
        _ => None,
    }
}

fn tilde(out: &mut Vec<u8>, n: u8, has_mods: bool, modcode: u8) {
    if has_mods {
        out.extend_from_slice(format!("\x1b[{n};{modcode}~").as_bytes());
    } else {
        out.extend_from_slice(format!("\x1b[{n}~").as_bytes());
    }
}

fn ctrl_byte(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        '@' | ' ' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '7' | '/' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}
