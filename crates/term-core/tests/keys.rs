use term_core::keys::{Key, KeyEvent, Modifiers, encode_legacy, encode_paste};

fn key(k: Key) -> KeyEvent {
    KeyEvent {
        key: k,
        mods: Modifiers::default(),
    }
}

fn with(k: Key, shift: bool, alt: bool, ctrl: bool) -> KeyEvent {
    KeyEvent {
        key: k,
        mods: Modifiers { shift, alt, ctrl },
    }
}

#[test]
fn plain_chars_are_utf8() {
    assert_eq!(encode_legacy(&key(Key::Char('a')), false), b"a");
    assert_eq!(encode_legacy(&key(Key::Char('é')), false), "é".as_bytes());
}

#[test]
fn ctrl_and_alt_chars() {
    assert_eq!(
        encode_legacy(&with(Key::Char('c'), false, false, true), false),
        [3]
    );
    assert_eq!(
        encode_legacy(&with(Key::Char('x'), false, true, false), false),
        [0x1b, b'x']
    );
    assert_eq!(
        encode_legacy(&with(Key::Char('a'), false, true, true), false),
        [0x1b, 1]
    );
    assert_eq!(
        encode_legacy(&with(Key::Char(' '), false, false, true), false),
        [0]
    );
}

#[test]
fn editing_keys() {
    assert_eq!(encode_legacy(&key(Key::Enter), false), b"\r");
    assert_eq!(encode_legacy(&key(Key::Tab), false), b"\t");
    assert_eq!(
        encode_legacy(&with(Key::Tab, true, false, false), false),
        b"\x1b[Z"
    );
    assert_eq!(encode_legacy(&key(Key::Backspace), false), [0x7f]);
    assert_eq!(
        encode_legacy(&with(Key::Backspace, false, false, true), false),
        [0x08]
    );
    assert_eq!(encode_legacy(&key(Key::Escape), false), [0x1b]);
}

#[test]
fn alt_prefixes_every_key_without_a_csi_modifier_form() {
    let alt = |k: Key, shift: bool| encode_legacy(&with(k, shift, true, false), false);
    assert_eq!(alt(Key::Enter, false), b"\x1b\r");
    assert_eq!(alt(Key::Backspace, false), b"\x1b\x7f");
    assert_eq!(alt(Key::Tab, false), b"\x1b\t");
    assert_eq!(alt(Key::Tab, true), b"\x1b\x1b[Z");
    assert_eq!(alt(Key::Escape, false), b"\x1b\x1b");
}

#[test]
fn cursor_keys_respect_app_mode_and_modifiers() {
    assert_eq!(encode_legacy(&key(Key::Up), false), b"\x1b[A");
    assert_eq!(encode_legacy(&key(Key::Up), true), b"\x1bOA");
    assert_eq!(
        encode_legacy(&with(Key::Up, false, false, true), true),
        b"\x1b[1;5A"
    );
    assert_eq!(
        encode_legacy(&with(Key::Left, true, true, false), false),
        b"\x1b[1;4D"
    );
    assert_eq!(encode_legacy(&key(Key::Home), false), b"\x1b[H");
    assert_eq!(encode_legacy(&key(Key::End), true), b"\x1bOF");
}

#[test]
fn tilde_keys() {
    assert_eq!(encode_legacy(&key(Key::Delete), false), b"\x1b[3~");
    assert_eq!(
        encode_legacy(&with(Key::Delete, true, false, false), false),
        b"\x1b[3;2~"
    );
    assert_eq!(encode_legacy(&key(Key::PageUp), false), b"\x1b[5~");
    assert_eq!(encode_legacy(&key(Key::Insert), false), b"\x1b[2~");
}

#[test]
fn function_keys() {
    assert_eq!(encode_legacy(&key(Key::F(1)), false), b"\x1bOP");
    assert_eq!(
        encode_legacy(&with(Key::F(4), false, false, true), false),
        b"\x1b[1;5S"
    );
    assert_eq!(encode_legacy(&key(Key::F(5)), false), b"\x1b[15~");
    assert_eq!(encode_legacy(&key(Key::F(12)), false), b"\x1b[24~");
    assert!(encode_legacy(&key(Key::F(13)), false).is_empty());
}

#[test]
fn bracketed_paste_strips_end_marker() {
    assert_eq!(encode_paste("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~");
}

#[test]
fn bracketed_paste_strips_end_marker_until_none_remains() {
    // 剥一次会把两段残片拼成新的结束标记。
    assert_eq!(
        encode_paste("a\x1b[20\x1b[201~1~b", true),
        b"\x1b[200~ab\x1b[201~"
    );
    assert_eq!(
        encode_paste("\x1b[\x1b[2\x1b[201~01~201~", true),
        b"\x1b[200~\x1b[201~"
    );
}

#[test]
fn plain_paste_converts_newlines() {
    assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc");
}
