use berth_app::input::to_term_key;
use berth_shell::keys::{KeyCode, KeyInput, Mods};
use term_core::keys::{Key, Modifiers};

fn key(code: KeyCode, mods: Mods, text: Option<&str>) -> KeyInput {
    KeyInput {
        code,
        mods,
        text: text.map(str::to_owned),
        repeat: false,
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
            alt: false,
            ctrl: false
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
    use berth_app::spike::terminal_size;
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
