use berth_host_macos::keymap::map_key;
use berth_shell::keys::{KeyCode, Mods};

const SHIFT: u64 = 1 << 17;
const CONTROL: u64 = 1 << 18;
const OPTION: u64 = 1 << 19;
const COMMAND: u64 = 1 << 20;

#[test]
fn letters_are_lowercase_key_positions() {
    let k = map_key(17, "t", "T", SHIFT).unwrap();
    assert_eq!(k.code, KeyCode::Char('t'));
    assert_eq!(
        k.mods,
        Mods {
            shift: true,
            ..Mods::default()
        }
    );
    assert_eq!(k.text.as_deref(), Some("T"));
}

#[test]
fn command_shortcut_has_logo() {
    let k = map_key(17, "t", "t", COMMAND).unwrap();
    assert_eq!(
        k.mods,
        Mods {
            logo: true,
            ..Mods::default()
        }
    );
}

#[test]
fn special_keys_by_key_code() {
    for (code, expect) in [
        (36, KeyCode::Enter),
        (48, KeyCode::Tab),
        (51, KeyCode::Backspace),
        (53, KeyCode::Escape),
        (123, KeyCode::Left),
        (126, KeyCode::Up),
        (117, KeyCode::Delete),
        (122, KeyCode::F(1)),
        (111, KeyCode::F(12)),
    ] {
        assert_eq!(
            map_key(code, "", "", 0).unwrap().code,
            expect,
            "keyCode {code}"
        );
    }
}

#[test]
fn control_characters_produce_no_text() {
    let k = map_key(8, "c", "\u{3}", CONTROL).unwrap();
    assert_eq!(k.code, KeyCode::Char('c'));
    assert_eq!(k.text, None);
    assert!(k.mods.ctrl);
}

#[test]
fn option_text_is_kept() {
    let k = map_key(0, "a", "å", OPTION).unwrap();
    assert_eq!(k.code, KeyCode::Char('a'));
    assert_eq!(k.text.as_deref(), Some("å"));
    assert!(k.mods.alt);
}

#[test]
fn function_key_private_use_chars_are_not_text() {
    let k = map_key(126, "\u{f700}", "\u{f700}", 0).unwrap();
    assert_eq!(k.code, KeyCode::Up);
    assert_eq!(k.text, None);
}
