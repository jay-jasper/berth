use berth_host_linux::keymap::map_keyval;
use berth_shell::keys::{KeyCode, Mods};

#[test]
fn ascii_letters_are_lowercase() {
    let k = map_keyval(
        0x54,
        Mods {
            shift: true,
            ctrl: true,
            ..Mods::default()
        },
        Some("T".into()),
    )
    .unwrap();
    assert_eq!(k.code, KeyCode::Char('t'));
}

#[test]
fn special_keys() {
    for (kv, expect) in [
        (0xff0d, KeyCode::Enter),
        (0xff8d, KeyCode::Enter),
        (0xfe20, KeyCode::Tab),
        (0xff1b, KeyCode::Escape),
        (0xff52, KeyCode::Up),
        (0xffff, KeyCode::Delete),
        (0xffbe, KeyCode::F(1)),
        (0xffc9, KeyCode::F(12)),
        (0x5d, KeyCode::Char(']')),
    ] {
        assert_eq!(
            map_keyval(kv, Mods::default(), None).unwrap().code,
            expect,
            "keyval {kv:#x}"
        );
    }
}

#[test]
fn modifier_keysyms_are_ignored() {
    for kv in [0xffe1, 0xffe3, 0xffe9, 0xffeb, 0xfe03] {
        assert_eq!(
            map_keyval(kv, Mods::default(), None),
            None,
            "keyval {kv:#x}"
        );
    }
}
