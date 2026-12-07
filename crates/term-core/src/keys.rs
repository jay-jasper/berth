//! legacy 键盘编码与粘贴编码。编码只在 daemon（P0a 为客户端进程内的 term-core）里调用，
//! 依据 term-core 的权威模式状态（docs/08 第 3.2 节）。Kitty 键盘协议在 S4。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Modifiers,
}

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

pub fn encode_legacy(ev: &KeyEvent, app_cursor: bool) -> Vec<u8> {
    let m = ev.mods;
    let modcode = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let has_mods = modcode > 1;
    let mut out = Vec::new();
    // 没有 CSI 修饰参数形式的键：Alt 统一编码成 ESC 前缀。
    let alt_prefix = matches!(
        ev.key,
        Key::Char(_) | Key::Enter | Key::Tab | Key::Backspace | Key::Escape
    );
    if alt_prefix && m.alt {
        out.push(0x1b);
    }
    match ev.key {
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
        Key::Backspace => out.push(if m.ctrl { 0x08 } else { 0x7f }),
        Key::Escape => out.push(0x1b),
        Key::Up | Key::Down | Key::Right | Key::Left | Key::Home | Key::End => {
            let letter = match ev.key {
                Key::Up => b'A',
                Key::Down => b'B',
                Key::Right => b'C',
                Key::Left => b'D',
                Key::Home => b'H',
                _ => b'F',
            };
            if has_mods {
                out.extend_from_slice(format!("\x1b[1;{modcode}{}", letter as char).as_bytes());
            } else if app_cursor {
                out.extend_from_slice(&[0x1b, b'O', letter]);
            } else {
                out.extend_from_slice(&[0x1b, b'[', letter]);
            }
        }
        Key::Insert | Key::Delete | Key::PageUp | Key::PageDown => {
            let n = match ev.key {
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
        Key::F(n @ 5..=12) => {
            let code = [15u8, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize];
            tilde(&mut out, code, has_mods, modcode);
        }
        Key::F(_) => {}
    }
    out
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

/// 粘贴编码：bracketed paste 模式下包裹，并把内容里的结束标记剥到一个不剩
/// （剥一次可能拼出新的结束标记，所以要循环，docs/02 第 6 节）；否则把换行统一成回车。
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let mut body = text.to_string();
        while body.contains(PASTE_END) {
            body = body.replace(PASTE_END, "");
        }
        let mut out = PASTE_START.as_bytes().to_vec();
        out.extend_from_slice(body.as_bytes());
        out.extend_from_slice(PASTE_END.as_bytes());
        out
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}
