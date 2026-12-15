use berth_app::input::to_term_key;
use berth_shell::keys::{KeyCode, KeyInput, Mods};
use term_core::keys::{Key, Modifiers};

fn key(code: KeyCode, mods: Mods, text: Option<&str>) -> KeyInput {
    KeyInput {
        code,
        mods,
        text: text.map(str::to_owned),
        repeat: false,
        release: false,
    }
}

#[test]
fn text_wins_for_plain_and_shifted_chars() {
    let k = to_term_key(&key(
        KeyCode::Char('a'),
        Mods {
            shift: true,
            ..Mods::default()
        },
        Some("A"),
    ))
    .unwrap();
    assert_eq!(k.key, Key::Char('A'));
    assert_eq!(
        k.mods,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        }
    );
    let k = to_term_key(&key(
        KeyCode::Char('1'),
        Mods {
            shift: true,
            ..Mods::default()
        },
        Some("!"),
    ))
    .unwrap();
    assert_eq!(k.key, Key::Char('!'));
}

#[test]
fn ctrl_uses_the_key_position() {
    let k = to_term_key(&key(
        KeyCode::Char('c'),
        Mods {
            ctrl: true,
            ..Mods::default()
        },
        None,
    ))
    .unwrap();
    assert_eq!(k.key, Key::Char('c'));
    assert!(k.mods.ctrl);
}

#[test]
fn special_keys_map_one_to_one() {
    for (code, want) in [
        (KeyCode::Enter, Key::Enter),
        (KeyCode::Escape, Key::Escape),
        (KeyCode::Up, Key::Up),
        (KeyCode::Delete, Key::Delete),
        (KeyCode::F(5), Key::F(5)),
    ] {
        assert_eq!(
            to_term_key(&key(code, Mods::default(), None)).unwrap().key,
            want
        );
    }
}

#[test]
fn logo_combinations_and_unknown_keys_are_none() {
    // Cmd / 徽标键组合要么归外壳，要么没有含义：不送进终端（Cmd+S 不该往 shell 里打一个 s）。
    assert_eq!(
        to_term_key(&key(
            KeyCode::Char('k'),
            Mods {
                logo: true,
                ..Mods::default()
            },
            Some("k"),
        )),
        None
    );
    assert_eq!(
        to_term_key(&key(KeyCode::Other(0xAD), Mods::default(), None)),
        None
    );
}

#[test]
fn zero_sized_canvas_does_not_resize_the_terminal() {
    use berth_app::app::terminal_size;
    assert_eq!(terminal_size((0, 0), (1, 1)), None);
    assert_eq!(terminal_size((0, 600), (1, 37)), None);
    assert_eq!(terminal_size((800, 600), (47, 18)), Some((47, 18)));
}

#[test]
fn altgr_text_is_typed_not_a_ctrl_alt_chord() {
    // Windows 把 AltGr 报成 Ctrl+Alt；它产生了文字（德语键盘 AltGr+Q = @）就是在打字。
    let altgr = Mods {
        ctrl: true,
        alt: true,
        ..Mods::default()
    };
    let k = to_term_key(&key(KeyCode::Char('q'), altgr, Some("@"))).unwrap();
    assert_eq!(k.key, Key::Char('@'));
    assert_eq!(k.mods, Modifiers::default());
}

#[test]
fn option_as_alt_sends_the_key_position_with_alt() {
    use berth_app::input::to_term_key_with;
    let opt = Mods {
        alt: true,
        ..Mods::default()
    };
    let k = to_term_key_with(&key(KeyCode::Char('a'), opt, Some("å")), true).unwrap();
    assert_eq!(k.key, Key::Char('a'));
    assert!(k.mods.alt);
    let k = to_term_key_with(&key(KeyCode::Char('a'), opt, Some("å")), false).unwrap();
    assert_eq!(k.key, Key::Char('å'));
}

// ---- S4a：事件类型、文字、鼠标 ----

#[test]
fn proto_key_carries_kind_and_text() {
    use berth_app::input::to_proto_key;
    let mut k = key(KeyCode::Char('a'), Mods::default(), Some("a"));
    let p = to_proto_key(&k).unwrap();
    assert_eq!((p.kind, p.text), (0, 'a' as u32));
    k.repeat = true;
    assert_eq!(to_proto_key(&k).unwrap().kind, 1);
    // 松开：没有文字。
    k.release = true;
    let p = to_proto_key(&k).unwrap();
    assert_eq!((p.kind, p.text), (2, 0));
    // Ctrl 组合、功能键：不是打字。
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    assert_eq!(
        to_proto_key(&key(KeyCode::Char('c'), ctrl, None))
            .unwrap()
            .text,
        0
    );
    assert_eq!(
        to_proto_key(&key(KeyCode::Up, Mods::default(), None))
            .unwrap()
            .text,
        0
    );
}

#[test]
fn proto_mouse_maps_pixels_to_cells() {
    use berth_app::input::to_proto_mouse;
    use berth_shell::keys::{MouseButton, MouseInput, MouseKind};
    let ev = |x: f64, y: f64, mods: Mods| MouseInput {
        kind: MouseKind::Press,
        button: Some(MouseButton::Right),
        x,
        y,
        mods,
        precise: false,
    };
    let at = |x, y| {
        let m = to_proto_mouse(&ev(x, y, Mods::default()), (8, 16), (80, 24)).unwrap();
        (m.x, m.y)
    };
    assert_eq!(at(0.0, 0.0), (0, 0));
    assert_eq!(at(7.9, 15.9), (0, 0));
    assert_eq!(at(8.0, 16.0), (1, 1));
    // 拖到画布外面：夹在边上。
    assert_eq!(at(-5.0, -5.0), (0, 0));
    assert_eq!(at(1e9, 1e9), (79, 23));
    assert_eq!(at(f64::NAN, 3.0), (0, 0));
    let m = to_proto_mouse(&ev(0.0, 0.0, Mods::default()), (8, 16), (80, 24)).unwrap();
    assert_eq!((m.kind, m.button), (0, 3));
    // 还不知道格子多大：不发。
    assert!(to_proto_mouse(&ev(0.0, 0.0, Mods::default()), (0, 0), (80, 24)).is_none());
}

#[test]
fn shift_ownership_is_decided_at_press() {
    use berth_app::input::mouse_is_local;
    use berth_shell::keys::{MouseButton, MouseInput, MouseKind};
    let ev = |kind, button, shift| MouseInput {
        kind,
        button,
        x: 0.0,
        y: 0.0,
        mods: Mods {
            shift,
            ..Mods::default()
        },
        precise: false,
    };
    let left = Some(MouseButton::Left);
    // 没按 Shift 按下 → 归程序；拖动中按了 Shift，拖动与松开仍然归程序（不然程序以为键一直按着）。
    let mut held = Vec::new();
    assert!(!mouse_is_local(
        &mut held,
        &ev(MouseKind::Press, left, false),
        true
    ));
    assert!(!mouse_is_local(
        &mut held,
        &ev(MouseKind::Move, left, true),
        true
    ));
    assert!(!mouse_is_local(
        &mut held,
        &ev(MouseKind::Release, left, true),
        true
    ));
    // 按着 Shift 按下 → 归窗口；中途松了 Shift，拖动与松开仍然归窗口（程序没见过那次按下）。
    assert!(mouse_is_local(
        &mut held,
        &ev(MouseKind::Press, left, true),
        true
    ));
    assert!(mouse_is_local(
        &mut held,
        &ev(MouseKind::Move, left, false),
        true
    ));
    assert!(mouse_is_local(
        &mut held,
        &ev(MouseKind::Release, left, false),
        true
    ));
    // 之后回到默认；滚轮与没按键的移动各看各的，不改归属。
    assert!(!mouse_is_local(
        &mut held,
        &ev(MouseKind::Press, left, false),
        true
    ));
    assert!(mouse_is_local(
        &mut held,
        &ev(MouseKind::Press, Some(MouseButton::WheelUp), true),
        true
    ));
    assert!(!mouse_is_local(
        &mut held,
        &ev(MouseKind::Move, left, false),
        true
    ));
    assert!(mouse_is_local(
        &mut held,
        &ev(MouseKind::Move, None, true),
        true
    ));
    assert!(!mouse_is_local(
        &mut held,
        &ev(MouseKind::Release, left, false),
        true
    ));
    // 左键归窗口、按着它点了一下右键：左键的松开仍然归窗口。
    let mut held = Vec::new();
    let right = Some(MouseButton::Right);
    for (kind, button) in [
        (MouseKind::Press, left),
        (MouseKind::Press, right),
        (MouseKind::Release, right),
        (MouseKind::Move, left),
        (MouseKind::Release, left),
    ] {
        assert!(mouse_is_local(&mut held, &ev(kind, button, false), false));
    }
    assert!(held.is_empty());
    // 程序不要鼠标：按下就归窗口，中途程序打开了鼠标也不改。
    let mut held = Vec::new();
    assert!(mouse_is_local(
        &mut held,
        &ev(MouseKind::Press, left, false),
        false
    ));
    assert!(mouse_is_local(
        &mut held,
        &ev(MouseKind::Move, left, false),
        true
    ));
    assert!(mouse_is_local(
        &mut held,
        &ev(MouseKind::Release, left, false),
        true
    ));
}

#[test]
fn wheel_steps_and_scroll_keys() {
    use berth_app::input::{scroll_key, wheel_step};
    use berth_shell::keys::{MouseButton, MouseInput, MouseKind};
    use berth_ui_model::model::ScrollBy;
    let shift = |shift| Mods {
        shift,
        ..Mods::default()
    };
    let step = |button, with_shift, precise| {
        wheel_step(&MouseInput {
            kind: MouseKind::Press,
            button: Some(button),
            x: 0.0,
            y: 0.0,
            mods: shift(with_shift),
            precise,
        })
    };
    assert_eq!(step(MouseButton::WheelUp, false, false), Some((true, 3)));
    assert_eq!(step(MouseButton::WheelDown, false, true), Some((false, 1)));
    // macOS 按着 Shift 把竖直滚动报成水平的。
    assert_eq!(step(MouseButton::WheelLeft, true, true), Some((true, 1)));
    assert_eq!(step(MouseButton::WheelLeft, false, true), None);
    assert_eq!(step(MouseButton::Left, false, false), None);
    let key = |code, with_shift, release| {
        scroll_key(&KeyInput {
            code,
            mods: shift(with_shift),
            text: None,
            repeat: false,
            release,
        })
    };
    assert_eq!(
        key(KeyCode::PageUp, true, false),
        Some(ScrollBy::HalfPageUp)
    );
    assert_eq!(key(KeyCode::PageUp, false, false), None);
    assert_eq!(key(KeyCode::PageUp, true, true), None);
    assert_eq!(key(KeyCode::Up, true, false), None);
}

#[test]
fn clicks_and_pointer_positions() {
    use berth_app::input::{Clicks, pointer_at};
    use berth_shell::keys::{MouseButton, MouseInput, MouseKind};
    use std::time::{Duration, Instant};
    let (mut c, t) = (Clicks::default(), Instant::now());
    let ms = |n| t + Duration::from_millis(n);
    assert_eq!(c.press(ms(0), (3, 1)), 1);
    assert_eq!(c.press(ms(200), (3, 1)), 2);
    assert_eq!(c.press(ms(400), (3, 1)), 3);
    assert_eq!(c.press(ms(600), (3, 1)), 1);
    assert_eq!(c.press(ms(700), (4, 1)), 1);
    assert_eq!(c.press(ms(2000), (4, 1)), 1);
    let at = |x, y| {
        let ev = MouseInput {
            kind: MouseKind::Press,
            button: Some(MouseButton::Left),
            x,
            y,
            mods: Mods::default(),
            precise: false,
        };
        pointer_at(&ev, (10, 20), (8, 4)).unwrap()
    };
    // 过了半格就归右边那条缝。
    assert_eq!(at(14.0, 5.0), (0, 1, 1));
    assert_eq!(at(16.0, 25.0), (1, 1, 2));
    assert_eq!(at(-30.0, -5.0), (-1, 0, 0));
    assert_eq!(at(1e9, 1e12), (i32::MAX, 7, 8));
    assert_eq!(at(f64::NAN, f64::NAN), (0, 0, 0));
}
