use berth_host_windows::keymap::map_vk;
use berth_shell::keys::{KeyCode, Mods};

#[test]
fn letters_are_lowercase() {
    let k = map_vk(
        0x54,
        Mods {
            shift: true,
            ctrl: true,
            ..Mods::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(k.code, KeyCode::Char('t'));
    assert!(k.mods.ctrl && k.mods.shift);
}

#[test]
fn special_keys() {
    for (vk, expect) in [
        (0x0D, KeyCode::Enter),
        (0x09, KeyCode::Tab),
        (0x1B, KeyCode::Escape),
        (0x25, KeyCode::Left),
        (0x2E, KeyCode::Delete),
        (0x70, KeyCode::F(1)),
        (0x7B, KeyCode::F(12)),
        (0xDD, KeyCode::Char(']')),
    ] {
        assert_eq!(
            map_vk(vk, Mods::default(), None).unwrap().code,
            expect,
            "vk {vk:#x}"
        );
    }
}

#[test]
fn modifier_keys_alone_are_ignored() {
    for vk in [0x10, 0x11, 0x12, 0x5B, 0x5C] {
        assert_eq!(map_vk(vk, Mods::default(), None), None, "vk {vk:#x}");
    }
}

#[test]
fn unknown_keys_are_other() {
    assert_eq!(
        map_vk(0xAD, Mods::default(), None).unwrap().code,
        KeyCode::Other(0xAD)
    );
}

/// 放大、缩小字号的键：主键盘与小键盘。
#[test]
fn plus_and_minus_are_characters() {
    let code = |vk| map_vk(vk, Mods::default(), None).unwrap().code;
    for (vk, c) in [
        (0xBB, '='),
        (0xBD, '-'),
        (0x6B, '+'),
        (0x6D, '-'),
        (0x30, '0'),
    ] {
        assert_eq!(code(vk), KeyCode::Char(c), "{vk:#x}");
    }
}
