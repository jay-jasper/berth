use term_core::{Modes, MouseEncoding, MouseTracking, TermEngine, Terminal};

fn fed(s: &str) -> Modes {
    let mut t = Terminal::new(20, 5);
    t.feed(s.as_bytes(), &mut Vec::new());
    t.modes()
}

#[test]
fn defaults_are_the_initial_state() {
    assert_eq!(Terminal::new(10, 3).modes(), Modes::default());
}

#[test]
fn simple_dec_modes() {
    let m = fed("\x1b[?1h\x1b[?25l\x1b[?2004h\x1b[?1004h");
    assert!(m.app_cursor && m.cursor_hidden && m.bracketed_paste && m.focus_reporting);
    assert_eq!(fed("\x1b[?1h\x1b[?1l\x1b[?25l\x1b[?25h"), Modes::default());
}

#[test]
fn mouse_levels_are_exclusive() {
    assert_eq!(fed("\x1b[?1000h\x1b[?1003h").mouse, MouseTracking::Any);
    // xterm、Ghostty、kitty：关闭任一级别都关掉鼠标上报。
    assert_eq!(fed("\x1b[?1003h\x1b[?1000l").mouse, MouseTracking::Off);
    assert_eq!(fed("\x1b[?1002h\x1b[?1002l").mouse, MouseTracking::Off);
    assert_eq!(
        fed("\x1b[?1006h\x1b[?1015h").mouse_encoding,
        MouseEncoding::Urxvt
    );
    assert_eq!(
        fed("\x1b[?1015h\x1b[?1006h").mouse_encoding,
        MouseEncoding::Sgr
    );
}

#[test]
fn modify_other_keys_is_not_sgr() {
    let m = fed("\x1b[>4;2m");
    assert_eq!(m.modify_other_keys, 2);
    assert_eq!(fed("\x1b[>4;2m\x1b[>4m").modify_other_keys, 0);
    // 不能被当成 SGR 4（下划线）或其他属性：屏幕属性不变
    let mut t = Terminal::new(5, 1);
    t.feed(b"\x1b[>4;2mA", &mut Vec::new());
    let g = t.snapshot();
    assert!(!g.cell(0, 0).bold() && !g.cell(0, 0).inverse());
}

#[test]
fn synchronized_output_is_tracked() {
    assert!(fed("\x1b[?2026h").synchronized_output);
    assert!(!fed("\x1b[?2026h\x1b[?2026l").synchronized_output);
}

#[test]
fn sync_ends_are_counted_even_when_sync_restarts_in_the_same_chunk() {
    let mut t = Terminal::new(20, 5);
    t.feed(b"\x1b[?2026hA\x1b[?2026l\x1b[?2026hB", &mut Vec::new());
    assert!(t.modes().synchronized_output);
    assert_eq!(t.sync_ends(), 1);
    // 没在同步时的 `l` 不算一次结束。
    t.feed(b"\x1b[?2026l\x1b[?2026l", &mut Vec::new());
    assert_eq!(t.sync_ends(), 2);
}
