use term_core::{TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

#[test]
fn push_pop_and_set() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>1u");
    assert_eq!(t.modes().kitty_flags, 1);
    feed(&mut t, "\x1b[>5u\x1b[=2;2u");
    assert_eq!(t.modes().kitty_flags, 7);
    feed(&mut t, "\x1b[=4;3u");
    assert_eq!(t.modes().kitty_flags, 3);
    feed(&mut t, "\x1b[<u");
    assert_eq!(t.modes().kitty_flags, 1);
    feed(&mut t, "\x1b[<u");
    assert_eq!(t.modes().kitty_flags, 0);
}

#[test]
fn query_is_answered() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>5u\x1b[?u");
    assert_eq!(t.take_replies(), b"\x1b[?5u");
}

#[test]
fn main_and_alt_have_separate_stacks() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>1u\x1b[?1049h");
    assert_eq!(t.modes().kitty_flags, 0);
    feed(&mut t, "\x1b[>8u\x1b[?1049l");
    assert_eq!(t.modes().kitty_flags, 1);
}

#[test]
fn stack_is_bounded_and_pop_is_safe() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, &"\x1b[>3u".repeat(1000));
    feed(&mut t, "\x1b[<99u\x1b[<99u");
    assert_eq!(t.modes().kitty_flags, 0);
    feed(&mut t, &"\x1b[>1u".repeat(20));
    feed(&mut t, &"\x1b[<u".repeat(16));
    assert_eq!(t.modes().kitty_flags, 0, "at most 16 layers were kept");
}
