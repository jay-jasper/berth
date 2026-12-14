//! 鼠标事件的编码（xterm ctlseqs 的 "Mouse Tracking"）。纯函数：事件 + 当前的上报级别与编码 → 字节。
//! 「同一格里的移动只报一次」的去重状态在 `Terminal` 里。

use std::fmt::Write as _;

use crate::engine::{MouseEncoding, MouseTracking};
use crate::keys::Modifiers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Press,
    Release,
    /// 移动。`button` 是按着的那个键；没按键时是 `None`。
    Move,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    /// 额外的按钮（后退、前进……），0–3 对应 xterm 的按钮 8–11。
    Extra(u8),
}

/// 一次鼠标事件。坐标是 0 起的格子坐标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    pub button: Option<MouseButton>,
    pub x: u16,
    pub y: u16,
    pub mods: Modifiers,
}

impl MouseButton {
    fn is_wheel(self) -> bool {
        matches!(
            self,
            MouseButton::WheelUp
                | MouseButton::WheelDown
                | MouseButton::WheelLeft
                | MouseButton::WheelRight
        )
    }

    /// 按钮码的低位部分；编号太大的额外按钮没有编码。
    fn code(self) -> Option<u16> {
        Some(match self {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::WheelUp => 64,
            MouseButton::WheelDown => 65,
            MouseButton::WheelLeft => 66,
            MouseButton::WheelRight => 67,
            MouseButton::Extra(n @ 0..=3) => 128 + u16::from(n),
            MouseButton::Extra(_) => return None,
        })
    }
}

/// 这个事件在这个上报级别下报不报。
fn reported(ev: &MouseEvent, level: MouseTracking) -> bool {
    match (level, ev.kind) {
        (MouseTracking::Off, _) => false,
        // 滚轮只有「按下」。
        (_, MouseKind::Release) => !ev.button.is_some_and(MouseButton::is_wheel),
        (_, MouseKind::Press) => true,
        (MouseTracking::Normal, MouseKind::Move) => false,
        (MouseTracking::Button, MouseKind::Move) => ev.button.is_some(),
        (MouseTracking::Any, MouseKind::Move) => true,
    }
}

/// 编码一次鼠标事件。`None`：没开鼠标上报、这个事件在当前级别下不报、或者当前的编码装不下它。
pub fn encode(ev: &MouseEvent, level: MouseTracking, encoding: MouseEncoding) -> Option<Vec<u8>> {
    if !reported(ev, level) {
        return None;
    }
    let release = ev.kind == MouseKind::Release;
    // 按钮码：哪个键（没按键是 3），加上修饰键（Shift 4、Alt 8、Ctrl 16），移动再加 32。
    let button = match ev.button {
        Some(b) => b.code()?,
        None => 3,
    };
    let mods =
        4 * u16::from(ev.mods.shift) + 8 * u16::from(ev.mods.alt) + 16 * u16::from(ev.mods.ctrl);
    let motion = if ev.kind == MouseKind::Move { 32 } else { 0 };
    // 序列里的坐标是 1 起的。
    let (col, row) = (u32::from(ev.x) + 1, u32::from(ev.y) + 1);
    let mut out = String::new();
    match encoding {
        // SGR：十进制，按下 / 移动以 `M` 结尾，松开以 `m` 结尾（松开也带着是哪个键）。
        MouseEncoding::Sgr => {
            let end = if release { 'm' } else { 'M' };
            let _ = write!(out, "\x1b[<{};{col};{row}{end}", button + mods + motion);
            Some(out.into_bytes())
        }
        // urxvt：十进制，按钮码加 32；松开不带是哪个键（3）。
        MouseEncoding::Urxvt => {
            let code = if release { 3 } else { button } + mods + motion + 32;
            let _ = write!(out, "\x1b[{code};{col};{row}M");
            Some(out.into_bytes())
        }
        // 默认：三个字节，各加 32。一个字节装不下（坐标超过 223，或者按钮码太大）就整个不发。
        MouseEncoding::Default => {
            let code = if release { 3 } else { button } + mods + motion + 32;
            let byte = |v: u32| u8::try_from(v).ok();
            let bytes = [byte(u32::from(code))?, byte(col + 32)?, byte(row + 32)?];
            let mut out = b"\x1b[M".to_vec();
            out.extend_from_slice(&bytes);
            Some(out)
        }
    }
}
