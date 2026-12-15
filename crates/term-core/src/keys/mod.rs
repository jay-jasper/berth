//! 键盘事件与编码。编码只在 daemon 里调用（P0a 是客户端进程内的 term-core），依据 term-core 的权威
//! 模式状态（docs/08 第 3.2 节）：legacy（xterm 的表）在 `legacy`，Kitty 键盘协议在 `kitty`。

pub mod kitty;
mod legacy;

pub use kitty::encode_kitty;
pub use legacy::{LegacyModes, encode_legacy, encode_legacy_with};

/// 一个键。以后还会加（媒体键等），别的 crate 匹配时要留兜底分支。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// 产生字符的键：按键位算出来的字符（按着 Ctrl 时是不带 Ctrl 的那个字符）。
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
    /// F1–F35。
    F(u8),
    /// 小键盘的数字（0–9），NumLock 开着时。
    KpDigit(u8),
    KpDecimal,
    KpDivide,
    KpMultiply,
    KpSubtract,
    KpAdd,
    KpEnter,
    KpEqual,
    KpSeparator,
    /// 小键盘中间的 5，NumLock 关着时（Begin）。
    KpBegin,
    CapsLock,
    ScrollLock,
    NumLock,
    PrintScreen,
    Pause,
    Menu,
    /// 修饰键自己被按下 / 松开（只有 Kitty 协议会上报）。
    Modifier(ModifierKey),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModifierKey {
    LeftShift,
    LeftControl,
    LeftAlt,
    LeftSuper,
    LeftHyper,
    LeftMeta,
    RightShift,
    RightControl,
    RightAlt,
    RightSuper,
    RightHyper,
    RightMeta,
    IsoLevel3Shift,
    IsoLevel5Shift,
}

/// 按键时按着的修饰键与锁定状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    /// Super（Windows 键 / Command 键）。
    pub sup: bool,
    pub hyper: bool,
    pub meta: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
}

/// 按下、长按重复、松开。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyKind {
    #[default]
    Press,
    Repeat,
    Release,
}

/// 一次按键（docs/02 第 5 节）。窗口层能给的先给，给不了的留空。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Modifiers,
    pub kind: KeyKind,
    /// 这次按键产生的文字（经过布局、Shift、死键之后）。没有文字的键是 `None`。
    pub text: Option<char>,
    /// 按着 Shift 时这个键位产生的字符（Kitty 的「备用键」）。
    pub shifted: Option<char>,
    /// 标准（US）布局下这个键位的字符（Kitty 的「base layout key」）。
    pub base: Option<char>,
}

impl KeyEvent {
    /// 一次普通的按下：只有键与修饰键，其余字段是空的。
    pub fn new(key: Key, mods: Modifiers) -> KeyEvent {
        KeyEvent {
            key,
            mods,
            kind: KeyKind::Press,
            text: None,
            shifted: None,
            base: None,
        }
    }
}

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

/// 粘贴编码：bracketed paste 模式下包裹，并把内容里的结束标记剥到一个不剩
/// （剥一次可能拼出新的结束标记，所以要循环，docs/02 第 6 节）；否则把换行统一成回车。
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    // 制表与换行以外的控制字符去掉：藏在剪贴板里的 ESC、Ctrl+C 不该能操纵终端。
    let plain = |text: &str| -> String {
        text.chars()
            .filter(|c| matches!(c, '\t' | '\n' | '\r') || !c.is_control())
            .collect()
    };
    if bracketed {
        let mut body = text.to_string();
        while body.contains(PASTE_END) {
            body = body.replace(PASTE_END, "");
        }
        let mut out = PASTE_START.as_bytes().to_vec();
        out.extend_from_slice(plain(&body).as_bytes());
        out.extend_from_slice(PASTE_END.as_bytes());
        out
    } else {
        plain(text)
            .replace("\r\n", "\r")
            .replace('\n', "\r")
            .into_bytes()
    }
}
