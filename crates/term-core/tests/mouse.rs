//! 鼠标与焦点事件的编码（S4a 规格 6.5）。出处：xterm ctlseqs 的 "Mouse Tracking"、
//! "Extended coordinates"（SGR 1006、urxvt 1015）、"FocusIn/FocusOut"。

use term_core::keys::Modifiers;
use term_core::mouse::{MouseButton, MouseEvent, MouseKind};
use term_core::{TermEngine, Terminal};

fn term(setup: &str) -> Terminal {
    let mut t = Terminal::new(300, 300);
    t.feed(setup.as_bytes(), &mut Vec::new());
    t
}

fn ev(kind: MouseKind, button: Option<MouseButton>, x: u16, y: u16) -> MouseEvent {
    MouseEvent {
        kind,
        button,
        x,
        y,
        mods: Modifiers::default(),
    }
}

fn press(b: MouseButton, x: u16, y: u16) -> MouseEvent {
    ev(MouseKind::Press, Some(b), x, y)
}

fn release(b: MouseButton, x: u16, y: u16) -> MouseEvent {
    ev(MouseKind::Release, Some(b), x, y)
}

fn drag(b: MouseButton, x: u16, y: u16) -> MouseEvent {
    ev(MouseKind::Move, Some(b), x, y)
}

fn hover(x: u16, y: u16) -> MouseEvent {
    ev(MouseKind::Move, None, x, y)
}

fn enc(t: &mut Terminal, e: MouseEvent) -> Option<String> {
    t.encode_mouse(&e)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

const SGR: &str = "\x1b[?1000h\x1b[?1006h";

#[test]
fn nothing_is_reported_until_a_program_asks() {
    let mut t = term("");
    assert_eq!(enc(&mut t, press(MouseButton::Left, 3, 4)), None);
    assert_eq!(enc(&mut t, release(MouseButton::Left, 3, 4)), None);
    assert_eq!(enc(&mut t, press(MouseButton::WheelUp, 3, 4)), None);
    // 只开了编码、没开上报级别：还是不报。
    let mut t = term("\x1b[?1006h");
    assert_eq!(enc(&mut t, press(MouseButton::Left, 3, 4)), None);
    // 关掉之后不再报。
    let mut t = term("\x1b[?1000h\x1b[?1000l");
    assert_eq!(enc(&mut t, press(MouseButton::Left, 3, 4)), None);
}

#[test]
fn sgr_encoding() {
    let mut t = term(SGR);
    // 坐标在序列里是 1 起的；按下 `M`，松开 `m`（松开也带着是哪个键）。
    assert_eq!(
        enc(&mut t, press(MouseButton::Left, 0, 0)).unwrap(),
        "\x1b[<0;1;1M"
    );
    assert_eq!(
        enc(&mut t, release(MouseButton::Left, 0, 0)).unwrap(),
        "\x1b[<0;1;1m"
    );
    assert_eq!(
        enc(&mut t, press(MouseButton::Middle, 9, 4)).unwrap(),
        "\x1b[<1;10;5M"
    );
    assert_eq!(
        enc(&mut t, press(MouseButton::Right, 9, 4)).unwrap(),
        "\x1b[<2;10;5M"
    );
    assert_eq!(
        enc(&mut t, release(MouseButton::Right, 9, 4)).unwrap(),
        "\x1b[<2;10;5m"
    );
    // 大坐标没有上限。
    assert_eq!(
        enc(&mut t, press(MouseButton::Left, 299, 250)).unwrap(),
        "\x1b[<0;300;251M"
    );
}

#[test]
fn button_codes() {
    let mut t = term(SGR);
    for (button, code) in [
        (MouseButton::Left, 0),
        (MouseButton::Middle, 1),
        (MouseButton::Right, 2),
        (MouseButton::WheelUp, 64),
        (MouseButton::WheelDown, 65),
        (MouseButton::WheelLeft, 66),
        (MouseButton::WheelRight, 67),
        (MouseButton::Extra(0), 128),
        (MouseButton::Extra(1), 129),
        (MouseButton::Extra(3), 131),
    ] {
        assert_eq!(
            enc(&mut t, press(button, 1, 1)).unwrap(),
            format!("\x1b[<{code};2;2M"),
            "{button:?}"
        );
    }
    // 滚轮没有松开。
    assert_eq!(enc(&mut t, release(MouseButton::WheelUp, 1, 1)), None);
    // 编号太大的额外按钮不报。
    assert_eq!(enc(&mut t, press(MouseButton::Extra(4), 1, 1)), None);
}

#[test]
fn modifiers_are_added_to_the_button_code() {
    let mut t = term(SGR);
    let with = |shift: bool, alt: bool, ctrl: bool| MouseEvent {
        mods: Modifiers {
            shift,
            alt,
            ctrl,
            ..Modifiers::default()
        },
        ..press(MouseButton::Left, 0, 0)
    };
    // Shift 4、Alt（Meta）8、Ctrl 16。
    assert_eq!(
        enc(&mut t, with(true, false, false)).unwrap(),
        "\x1b[<4;1;1M"
    );
    assert_eq!(
        enc(&mut t, with(false, true, false)).unwrap(),
        "\x1b[<8;1;1M"
    );
    assert_eq!(
        enc(&mut t, with(false, false, true)).unwrap(),
        "\x1b[<16;1;1M"
    );
    assert_eq!(
        enc(&mut t, with(true, true, true)).unwrap(),
        "\x1b[<28;1;1M"
    );
    let wheel = MouseEvent {
        mods: Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        ..press(MouseButton::WheelDown, 0, 0)
    };
    assert_eq!(enc(&mut t, wheel).unwrap(), "\x1b[<81;1;1M");
}

#[test]
fn motion_depends_on_the_tracking_level() {
    // 1000：只有按下与松开。
    let mut t = term(SGR);
    assert!(enc(&mut t, press(MouseButton::Left, 1, 1)).is_some());
    assert_eq!(enc(&mut t, drag(MouseButton::Left, 2, 1)), None);
    assert_eq!(enc(&mut t, hover(5, 5)), None);
    // 1002：加上按着键的移动（按钮码加 32）。
    let mut t = term("\x1b[?1002h\x1b[?1006h");
    assert!(enc(&mut t, press(MouseButton::Left, 1, 1)).is_some());
    assert_eq!(
        enc(&mut t, drag(MouseButton::Left, 2, 1)).unwrap(),
        "\x1b[<32;3;2M"
    );
    assert_eq!(
        enc(&mut t, drag(MouseButton::Right, 2, 2)).unwrap(),
        "\x1b[<34;3;3M"
    );
    assert_eq!(enc(&mut t, hover(5, 5)), None);
    // 1003：没按键的移动也报（按钮码 3 + 32）。
    let mut t = term("\x1b[?1003h\x1b[?1006h");
    assert_eq!(enc(&mut t, hover(5, 5)).unwrap(), "\x1b[<35;6;6M");
    assert_eq!(
        enc(&mut t, drag(MouseButton::Left, 6, 5)).unwrap(),
        "\x1b[<32;7;6M"
    );
}

#[test]
fn motion_inside_one_cell_is_reported_once() {
    let mut t = term("\x1b[?1003h\x1b[?1006h");
    assert!(enc(&mut t, hover(5, 5)).is_some());
    assert_eq!(enc(&mut t, hover(5, 5)), None);
    assert_eq!(enc(&mut t, hover(5, 5)), None);
    assert!(enc(&mut t, hover(6, 5)).is_some());
    // 按下之后在同一格里动：不报；松开照报。
    assert!(enc(&mut t, press(MouseButton::Left, 6, 5)).is_some());
    assert_eq!(enc(&mut t, drag(MouseButton::Left, 6, 5)), None);
    assert!(enc(&mut t, release(MouseButton::Left, 6, 5)).is_some());
    // XTRESTORE 恢复了上报级别之后也一样：第一次移动要报。
    t.feed(b"\x1b[?1003s\x1b[?1003l\x1b[?1003r", &mut Vec::new());
    assert!(enc(&mut t, hover(6, 5)).is_some());
    // 重新打开上报之后，第一次移动要报（哪怕还在原来那一格）。
    t.feed(b"\x1b[?1003l\x1b[?1003h", &mut Vec::new());
    assert!(enc(&mut t, hover(6, 5)).is_some());
}

#[test]
fn default_encoding() {
    let mut t = term("\x1b[?1000h");
    // `CSI M` 后面三个字节：按钮码、列、行，各加 32。松开不带是哪个键（按钮码 3）。
    assert_eq!(
        t.encode_mouse(&press(MouseButton::Left, 0, 0)).unwrap(),
        b"\x1b[M\x20\x21\x21"
    );
    assert_eq!(
        t.encode_mouse(&press(MouseButton::Right, 9, 4)).unwrap(),
        b"\x1b[M\x22\x2a\x25"
    );
    assert_eq!(
        t.encode_mouse(&release(MouseButton::Right, 9, 4)).unwrap(),
        b"\x1b[M\x23\x2a\x25"
    );
    assert_eq!(
        t.encode_mouse(&press(MouseButton::WheelUp, 0, 0)).unwrap(),
        b"\x1b[M\x60\x21\x21"
    );
    // 一个字节装不下的坐标（超过 223）：整个事件不发，不发半截。
    assert_eq!(
        t.encode_mouse(&press(MouseButton::Left, 222, 0)).unwrap(),
        b"\x1b[M\x20\xff\x21"
    );
    assert_eq!(t.encode_mouse(&press(MouseButton::Left, 223, 0)), None);
    assert_eq!(t.encode_mouse(&press(MouseButton::Left, 0, 223)), None);
}

#[test]
fn urxvt_encoding() {
    let mut t = term("\x1b[?1002h\x1b[?1015h");
    // 十进制，按钮码加 32；松开是 3 + 32。
    assert_eq!(
        enc(&mut t, press(MouseButton::Left, 0, 0)).unwrap(),
        "\x1b[32;1;1M"
    );
    assert_eq!(
        enc(&mut t, release(MouseButton::Left, 0, 0)).unwrap(),
        "\x1b[35;1;1M"
    );
    assert_eq!(
        enc(&mut t, drag(MouseButton::Left, 250, 3)).unwrap(),
        "\x1b[64;251;4M"
    );
}

#[test]
fn positions_outside_the_screen_are_clamped() {
    let mut t = Terminal::new(10, 5);
    t.feed(SGR.as_bytes(), &mut Vec::new());
    assert_eq!(
        enc(&mut t, press(MouseButton::Left, 99, 99)).unwrap(),
        "\x1b[<0;10;5M"
    );
}

#[test]
fn focus_events() {
    let mut t = term("");
    assert_eq!(t.encode_focus(true), None);
    assert_eq!(t.encode_focus(false), None);
    t.feed(b"\x1b[?1004h", &mut Vec::new());
    assert_eq!(t.encode_focus(true).unwrap(), b"\x1b[I");
    assert_eq!(t.encode_focus(false).unwrap(), b"\x1b[O");
    t.feed(b"\x1b[?1004l", &mut Vec::new());
    assert_eq!(t.encode_focus(true), None);
}
