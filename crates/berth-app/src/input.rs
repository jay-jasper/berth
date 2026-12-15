//! 外壳层的 `KeyInput` → term-core 的 `KeyEvent`（计划 4 接 PTY 时直接复用）。

use std::time::{Duration, Instant};

use berth_shell::keys::{KeyCode, KeyInput, Mods, MouseButton, MouseInput, MouseKind};
use berth_ui_model::model::ScrollBy;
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
        return Some(KeyEvent::new(Key::Char(t), Modifiers::default()));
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
    Some(KeyEvent::new(
        k,
        Modifiers {
            shift: key.mods.shift,
            alt: key.mods.alt,
            ctrl: key.mods.ctrl,
            ..Modifiers::default()
        },
    ))
}

/// 外壳的按键 → 协议的按键（daemon 再按 pane 当前的键盘模式编码，见 berthd 的 `to_term_key`）。
/// 归外壳的组合（带 logo）与不认识的键返回 None。
pub fn to_proto_key(key: &KeyInput) -> Option<term_proto::msg::KeyInput> {
    use term_proto::msg::NamedKey;
    let ev = to_term_key(key)?;
    let (named, ch, f) = match ev.key {
        Key::Char(c) => (NamedKey::Char, u32::from(c), 0),
        Key::Enter => (NamedKey::Enter, 0, 0),
        Key::Tab => (NamedKey::Tab, 0, 0),
        Key::Escape => (NamedKey::Escape, 0, 0),
        Key::Backspace => (NamedKey::Backspace, 0, 0),
        Key::Up => (NamedKey::Up, 0, 0),
        Key::Down => (NamedKey::Down, 0, 0),
        Key::Left => (NamedKey::Left, 0, 0),
        Key::Right => (NamedKey::Right, 0, 0),
        Key::Home => (NamedKey::Home, 0, 0),
        Key::End => (NamedKey::End, 0, 0),
        Key::PageUp => (NamedKey::PageUp, 0, 0),
        Key::PageDown => (NamedKey::PageDown, 0, 0),
        Key::Insert => (NamedKey::Insert, 0, 0),
        Key::Delete => (NamedKey::Delete, 0, 0),
        Key::F(n) => (NamedKey::F, 0, u32::from(n)),
        // 窗口层报不出来的键（小键盘、修饰键自己、锁定键……）：不发。
        _ => return None,
    };
    // 这次按键打出来的字：按下 / 重复、没有 Ctrl / Alt 时的那个字符。
    let typed = match ev.key {
        Key::Char(c) if !key.release && !ev.mods.ctrl && !ev.mods.alt => u32::from(c),
        _ => 0,
    };
    Some(term_proto::msg::KeyInput {
        key: named as i32,
        ch,
        f,
        shift: ev.mods.shift,
        alt: ev.mods.alt,
        ctrl: ev.mods.ctrl,
        // 0 按下、1 长按重复、2 松开（程序没要事件类型时 daemon 不把松开写给它）。
        kind: match (key.release, key.repeat) {
            (true, _) => 2,
            (false, true) => 1,
            (false, false) => 0,
        },
        text: typed,
        // 窗口层报不出来的：Super 之外的修饰键与锁定状态、shifted / base 键位。
        ..Default::default()
    })
}

/// 连着点了几下（同一格、间隔不超过 `CLICK_GAP`）：单击、双击、三击，再多又从头数。
#[derive(Debug, Default)]
pub struct Clicks {
    last: Option<(Instant, (u32, u32))>,
    count: u8,
}

const CLICK_GAP: Duration = Duration::from_millis(400);

impl Clicks {
    pub fn press(&mut self, now: Instant, cell: (u32, u32)) -> u8 {
        let again = self
            .last
            .is_some_and(|(at, c)| c == cell && now.saturating_duration_since(at) <= CLICK_GAP);
        self.count = if again { self.count % 3 + 1 } else { 1 };
        self.last = Some((now, cell));
        self.count
    }
}

/// 归窗口的鼠标位置：(画面上的第几行，落在哪一格，离哪条格缝最近)。拖出画面时行可以越界。
pub fn pointer_at(ev: &MouseInput, cell: (u32, u32), grid: (u16, u16)) -> Option<(i32, u16, u16)> {
    if cell.0 == 0 || cell.1 == 0 || grid.0 == 0 || grid.1 == 0 {
        return None;
    }
    let (x, y) = (ev.x / f64::from(cell.0), ev.y / f64::from(cell.1));
    // `as` 在越界时取边界，NaN 是 0。
    let at = (x.floor().max(0.0) as u16).min(grid.0 - 1);
    let edge = (x.round().max(0.0) as u16).min(grid.0);
    Some((y.floor() as i32, at, edge))
}

/// 这次鼠标事件归窗口自己（不发给程序）吗？按着 Shift 的、程序不要鼠标时（`wanted` 为假）的归窗口（选择文字）。
/// 归属在按下时定，拖动与松开跟着那次按下：按下发给了程序，松开就一定也发（哪怕中途按了 Shift），
/// 否则程序会以为键一直按着。`held` 记着现在按着的哪些键归窗口，由调用方按窗口保存：
/// 几个键可能同时按着，一个松开了不影响另一个的归属。
pub fn mouse_is_local(held: &mut Vec<MouseButton>, ev: &MouseInput, wanted: bool) -> bool {
    let Some(button) = ev.button else {
        return ev.mods.shift;
    };
    let wheel = matches!(
        button,
        MouseButton::WheelUp
            | MouseButton::WheelDown
            | MouseButton::WheelLeft
            | MouseButton::WheelRight
    );
    if wheel {
        return ev.mods.shift;
    }
    let before = held.len();
    let mut was_held = || {
        held.retain(|b| *b != button);
        held.len() < before
    };
    match ev.kind {
        MouseKind::Press => {
            was_held();
            let local = ev.mods.shift || !wanted;
            if local {
                held.push(button);
            }
            local
        }
        MouseKind::Release => was_held(),
        MouseKind::Move => held.contains(&button),
    }
}

/// 外壳的鼠标事件 → 协议的：像素换成格子（`cell` 是单元格的像素大小，`grid` 是列数与行数），
/// 拖到画布外面时夹在边上。归不归程序由 `mouse_is_local` 先判。
pub fn to_proto_mouse(
    ev: &MouseInput,
    cell: (u32, u32),
    grid: (u16, u16),
) -> Option<term_proto::msg::MouseInput> {
    if cell.0 == 0 || cell.1 == 0 || grid.0 == 0 || grid.1 == 0 {
        return None;
    }
    let at = |px: f64, size: u32, count: u16| {
        let i = (px / f64::from(size)).floor();
        // NaN 与负数落在 0。
        (i.max(0.0) as u32).min(u32::from(count) - 1)
    };
    Some(term_proto::msg::MouseInput {
        kind: match ev.kind {
            MouseKind::Press => 0,
            MouseKind::Release => 1,
            MouseKind::Move => 2,
        },
        button: match ev.button {
            None => 0,
            Some(MouseButton::Left) => 1,
            Some(MouseButton::Middle) => 2,
            Some(MouseButton::Right) => 3,
            Some(MouseButton::WheelUp) => 4,
            Some(MouseButton::WheelDown) => 5,
            Some(MouseButton::WheelLeft) => 6,
            Some(MouseButton::WheelRight) => 7,
        },
        x: at(ev.x, cell.0, grid.0),
        y: at(ev.y, cell.1, grid.1),
        shift: ev.mods.shift,
        alt: ev.mods.alt,
        ctrl: ev.mods.ctrl,
    })
}

/// 竖直滚轮的一格：(往上吗, 几行)。按着 Shift 时 macOS 把竖直的滚动报成水平的，这里换回来。
/// 不是滚轮、或者真的是水平滚动时是 None。
pub fn wheel_step(ev: &MouseInput) -> Option<(bool, u8)> {
    let up = match ev.button? {
        MouseButton::WheelUp => true,
        MouseButton::WheelDown => false,
        MouseButton::WheelLeft if ev.mods.shift => true,
        MouseButton::WheelRight if ev.mods.shift => false,
        _ => return None,
    };
    Some((up, if ev.precise { 1 } else { 3 }))
}

/// 翻看历史的按键（Cmd 的那几个在快捷键表里）：Shift 加 PageUp / PageDown / Home / End。
pub fn scroll_key(key: &KeyInput) -> Option<ScrollBy> {
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    if key.release || key.mods != shift {
        return None;
    }
    match key.code {
        KeyCode::PageUp => Some(ScrollBy::HalfPageUp),
        KeyCode::PageDown => Some(ScrollBy::HalfPageDown),
        KeyCode::Home => Some(ScrollBy::Top),
        KeyCode::End => Some(ScrollBy::Bottom),
        _ => None,
    }
}

#[cfg(test)]
mod proto_tests {
    use super::to_proto_key;
    use berth_shell::keys::{KeyCode, KeyInput, Mods};
    use term_proto::msg::NamedKey;

    fn key(code: KeyCode, mods: Mods, text: Option<&str>) -> KeyInput {
        KeyInput {
            code,
            mods,
            text: text.map(str::to_owned),
            repeat: false,
            release: false,
        }
    }

    fn fields(k: &KeyInput) -> (NamedKey, u32, u32, bool, bool, bool) {
        let p = to_proto_key(k).expect("mapped");
        (
            NamedKey::try_from(p.key).unwrap(),
            p.ch,
            p.f,
            p.shift,
            p.alt,
            p.ctrl,
        )
    }

    #[test]
    fn proto_key_round_trips_through_the_daemon_mapping() {
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        assert_eq!(
            fields(&key(KeyCode::Char('c'), ctrl, None)),
            (NamedKey::Char, 'c' as u32, 0, false, false, true)
        );
        assert_eq!(
            fields(&key(KeyCode::Enter, Mods::default(), None)).0,
            NamedKey::Enter
        );
        assert_eq!(
            fields(&key(KeyCode::Up, Mods::default(), None)).0,
            NamedKey::Up
        );
        assert_eq!(
            fields(&key(KeyCode::F(5), Mods::default(), None)),
            (NamedKey::F, 0, 5, false, false, false)
        );
        // macOS 默认 option_as_alt：Option 组合用键位字符；其他平台用输入的文字。
        let alt_b = if cfg!(target_os = "macos") {
            'b'
        } else {
            '∫'
        };
        assert_eq!(
            fields(&key(KeyCode::Char('b'), alt, Some("∫"))),
            (NamedKey::Char, alt_b as u32, 0, false, true, false)
        );
        assert_eq!(
            fields(&key(KeyCode::Tab, shift, None)),
            (NamedKey::Tab, 0, 0, true, false, false)
        );
        assert_eq!(
            fields(&key(KeyCode::Char('e'), Mods::default(), Some("é"))).1,
            'é' as u32
        );
        let cmd = Mods {
            logo: true,
            ..Mods::default()
        };
        assert!(to_proto_key(&key(KeyCode::Char('t'), cmd, Some("t"))).is_none());
    }
}
