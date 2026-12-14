//! attach 序列发给真实终端时的问题（计划 3 整体审查）。

use term_core::attach::{attach_sequence, detach_sequence};
use term_core::{MouseEncoding, TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

fn replay(a: &Terminal) -> Terminal {
    let (cols, rows) = a.size();
    let mut b = Terminal::new(cols, rows);
    b.feed(&attach_sequence(a), &mut Vec::new());
    b
}

fn assert_same(a: &Terminal, b: &Terminal) {
    assert_eq!(a.snapshot(), b.snapshot(), "screen differs");
    assert_eq!(a.modes(), b.modes(), "modes differ");
    assert_eq!(a.cursor(), b.cursor(), "cursor differs");
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn kitty_layers_do_not_leak_after_detach() {
    for pane in ["\x1b[>1u\x1b[?1049h", "\x1b[?1049h\x1b[>1u"] {
        let mut a = Terminal::new(10, 3);
        feed(&mut a, pane);
        let mut b = replay(&a);
        b.feed(&detach_sequence(&a.modes(), a.size().0), &mut Vec::new());
        assert_eq!(b.modes().kitty_flags, 0, "{pane:?}: main stack");
        feed(&mut b, "\x1b[?1049h");
        assert_eq!(b.modes().kitty_flags, 0, "{pane:?}: alt stack");
    }
}

#[test]
fn non_ascii_clusters_are_followed_by_cha() {
    // 真实终端对某些字符的宽度判断可能与 term-core 不同：之后的格子用 CHA 重新对齐。
    let mut a = Terminal::new(10, 2);
    feed(&mut a, "中x");
    assert!(contains(&attach_sequence(&a), "中\x1b[3Gx".as_bytes()));
    let mut a = Terminal::new(10, 2);
    feed(&mut a, "\u{26a0}\u{fe0f}ok");
    assert!(contains(&attach_sequence(&a), b"\x1b[2Go"));
}

#[test]
fn wrap_pending_on_wide_tail_round_trips() {
    let mut a = Terminal::new(4, 3);
    feed(&mut a, "ab中");
    let mut b = replay(&a);
    feed(&mut a, "Z");
    feed(&mut b, "Z");
    assert_same(&a, &b);
}

#[test]
fn decsc_slot_is_restored() {
    let mut a = Terminal::new(10, 3);
    feed(&mut a, "\x1b[2;5H\x1b7\x1b[H");
    let mut b = replay(&a);
    feed(&mut a, "\x1b8X");
    feed(&mut b, "\x1b8X");
    assert_same(&a, &b);
}

#[test]
fn mouse_encoding_last_one_wins_and_round_trips() {
    let mut a = Terminal::new(10, 2);
    feed(&mut a, "\x1b[?1000h\x1b[?1015h\x1b[?1006h");
    assert_eq!(a.modes().mouse_encoding, MouseEncoding::Sgr);
    assert_same(&a, &replay(&a));
    feed(&mut a, "\x1b[?1015l");
    assert_eq!(
        a.modes().mouse_encoding,
        MouseEncoding::Sgr,
        "resetting another encoding is a no-op"
    );
}

#[test]
fn shrinking_in_alt_keeps_main_screen_like_main_resize() {
    let mut a = Terminal::new(10, 4);
    let mut main_only = Terminal::new(10, 4);
    for t in [&mut a, &mut main_only] {
        feed(t, "l1\r\nl2\r\nl3\r\n$ ");
    }
    feed(&mut a, "\x1b[?1049h");
    a.resize(10, 3);
    a.resize(10, 4);
    feed(&mut a, "\x1b[?1049l");
    main_only.resize(10, 3);
    main_only.resize(10, 4);
    assert_eq!(a.snapshot(), main_only.snapshot());
    assert_eq!(a.cursor(), main_only.cursor());
}

#[test]
fn attach_in_the_middle_of_an_escape_sequence() {
    let mut a = Terminal::new(10, 2);
    feed(&mut a, "ab\x1b[3");
    let mut b = replay(&a);
    feed(&mut a, "1mX");
    feed(&mut b, "1mX");
    assert_same(&a, &b);
}
