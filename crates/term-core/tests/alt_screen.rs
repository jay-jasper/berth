use term_core::{TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

#[test]
fn enter_1049_saves_main_and_restores_on_leave() {
    let mut t = Terminal::new(10, 3);
    feed(&mut t, "main\r\nline2");
    let cursor = t.cursor();
    feed(&mut t, "\x1b[?1049h");
    assert!(t.modes().alt_screen);
    assert_eq!(t.row_text(0), "", "alt screen starts blank");
    feed(&mut t, "ALT");
    feed(&mut t, "\x1b[?1049l");
    assert!(!t.modes().alt_screen);
    assert_eq!(
        (t.row_text(0), t.row_text(1)),
        ("main".into(), "line2".into())
    );
    assert_eq!(t.cursor(), cursor);
}

#[test]
fn mode_47_does_not_clear_and_1047_does() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[?47hX\x1b[?47l\x1b[?47h");
    assert_eq!(t.row_text(0), "X", "47 keeps the alt contents");
    feed(&mut t, "\x1b[?47l\x1b[?1047h");
    assert_eq!(t.row_text(0), "", "1047 clears on entry");
}

#[test]
fn resize_in_alt_keeps_main_screen() {
    let mut t = Terminal::new(10, 3);
    feed(&mut t, "keep\x1b[?1049h");
    t.resize(20, 5);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(t.size(), (20, 5));
    assert_eq!(t.row_text(0), "keep");
}

#[test]
fn double_enter_and_stray_leave_are_harmless() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[?1049lmain\x1b[?1049h\x1b[?1049hA\x1b[?1049l");
    assert_eq!(t.row_text(0), "main");
    assert!(!t.modes().alt_screen);
}

#[test]
fn ris_resets_modes_and_leaves_alt() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[?1049h\x1b[?2004h\x1b[?1003h\x1b[>1u\x1bc");
    assert_eq!(t.modes(), term_core::Modes::default());
}
