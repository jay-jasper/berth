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

// ---- 模式表与 DECRQM（S4a 规格 6.4）----

/// 喂进去，取应答。
fn ask(t: &mut Terminal, s: &str) -> String {
    t.feed(s.as_bytes(), &mut Vec::new());
    String::from_utf8(t.take_replies()).unwrap()
}

/// DECRQM 的应答里的状态：0 不认识、1 置位、2 复位、3 永久置位、4 永久复位。
fn state(t: &mut Terminal, dec: bool, n: u16) -> u8 {
    let q = if dec { "?" } else { "" };
    let reply = ask(t, &format!("\x1b[{q}{n}$p"));
    let body = reply
        .strip_prefix(&format!("\x1b[{q}{n};"))
        .and_then(|s| s.strip_suffix("$y"))
        .unwrap_or_else(|| panic!("mode {q}{n}: {reply:?}"));
    body.parse().unwrap()
}

fn switch(t: &mut Terminal, dec: bool, n: u16, on: bool) {
    let q = if dec { "?" } else { "" };
    let c = if on { 'h' } else { 'l' };
    assert_eq!(ask(t, &format!("\x1b[{q}{n}{c}")), "");
}

/// 可以切换的模式：(是不是 DEC 私有, 编号, 初始是否置位)。
const SWITCHABLE: &[(bool, u16, bool)] = &[
    (false, 4, false),  // IRM
    (false, 20, false), // LNM
    (true, 1, false),   // DECCKM
    (true, 5, false),   // DECSCNM
    (true, 6, false),   // DECOM
    (true, 7, true),    // DECAWM：xterm 默认开
    (true, 12, false),  // 光标闪烁
    (true, 25, true),   // DECTCEM
    (true, 47, false),
    (true, 66, false), // DECNKM
    (true, 67, false), // DECBKM
    (true, 1000, false),
    (true, 1002, false),
    (true, 1003, false),
    (true, 1004, false),
    (true, 1006, false),
    (true, 1015, false),
    (true, 1047, false),
    (true, 1049, false),
    (true, 2004, false),
    (true, 2026, false),
];

// esctest2: DECRQMTests.test_DECRQM_ANSI_IRM / _LNM、test_DECRQM_DEC_DECCKM / _DECSCNM / _DECOM / _DECAWM /
// _DECTCEM / _DECNKM 等（doModifiableAnsiTest / doModifiableDecTest）
#[test]
fn switchable_modes_report_their_state() {
    for &(dec, n, initially) in SWITCHABLE {
        let mut t = Terminal::new(20, 5);
        let name = format!("{}{n}", if dec { "?" } else { "" });
        assert_eq!(
            state(&mut t, dec, n),
            if initially { 1 } else { 2 },
            "{name} initial"
        );
        switch(&mut t, dec, n, true);
        assert_eq!(state(&mut t, dec, n), 1, "{name} after set");
        switch(&mut t, dec, n, false);
        assert_eq!(state(&mut t, dec, n), 2, "{name} after reset");
        // 置位两次、复位两次都稳定。
        switch(&mut t, dec, n, true);
        switch(&mut t, dec, n, true);
        assert_eq!(state(&mut t, dec, n), 1, "{name} set twice");
    }
}

// esctest2: DECRQMTests.test_DECRQM_ANSI_GATM / _SRTM / _VEM / _HEM / _PUM / _FEAM / _FETM / _MATM / _TTM /
// _SATM / _TSM / _EBM（doPermanentlyResetAnsiTest）
#[test]
fn modes_that_never_change_say_so() {
    let mut t = Terminal::new(20, 5);
    // 这些 ANSI 模式现代终端都不实现：永久复位。KAM（锁键盘）我们也从不置位。
    for n in [1, 2, 5, 7, 10, 11, 13, 14, 15, 16, 17, 18, 19] {
        assert_eq!(state(&mut t, false, n), 4, "ANSI {n}");
        switch(&mut t, false, n, true);
        assert_eq!(
            state(&mut t, false, n),
            4,
            "ANSI {n} after trying to set it"
        );
    }
    // SRM 置位 = 终端不做本地回显：我们一直如此。
    assert_eq!(state(&mut t, false, 12), 3);
    // DEC：3（80 / 132 列切换：尺寸由窗口定）、4（平滑滚动）、69（左右边距，不做）、
    // 9001（win32-input-mode）等永久复位；8（按键重复，系统管）永久置位。
    for n in [3, 4, 9001] {
        assert_eq!(state(&mut t, true, n), 4, "DEC {n}");
        switch(&mut t, true, n, true);
        assert_eq!(state(&mut t, true, n), 4, "DEC {n} after trying to set it");
    }
    assert_eq!(state(&mut t, true, 8), 3);
    // 试着切换这些模式没有副作用。
    assert_eq!(t.modes(), Modes::default());
    assert_eq!(t.size(), (20, 5));
}

#[test]
fn unknown_modes_are_reported_as_unrecognised() {
    let mut t = Terminal::new(20, 5);
    for (dec, n) in [
        (true, 2),
        (true, 9),
        (true, 1001),
        (true, 7777),
        (false, 3),
        (false, 99),
    ] {
        assert_eq!(state(&mut t, dec, n), 0, "{dec} {n}");
        switch(&mut t, dec, n, true);
        assert_eq!(state(&mut t, dec, n), 0, "{dec} {n}");
    }
    assert_eq!(t.modes(), Modes::default());
}

#[test]
fn ansi_and_dec_modes_are_separate_namespaces() {
    // `CSI 4 h` 是插入模式；`CSI ? 4 h` 是平滑滚动（永久关）。`CSI ? 20 h` 不是 LNM。
    let mut t = Terminal::new(20, 5);
    switch(&mut t, false, 4, true);
    assert!(t.modes().insert);
    assert_eq!(state(&mut t, true, 4), 4);
    switch(&mut t, true, 20, true);
    assert!(!t.modes().newline);
    assert_eq!(state(&mut t, false, 20), 2);
}

#[test]
fn several_modes_in_one_sequence() {
    let mut t = Terminal::new(20, 5);
    assert_eq!(ask(&mut t, "\x1b[?1;2004;7777;6h\x1b[4;20h"), "");
    let m = t.modes();
    assert!(m.app_cursor && m.bracketed_paste && m.origin && m.insert && m.newline);
    assert_eq!(ask(&mut t, "\x1b[?1;6l\x1b[4l"), "");
    let m = t.modes();
    assert!(!m.app_cursor && !m.origin && !m.insert && m.bracketed_paste && m.newline);
}

#[test]
fn new_modes_show_up_in_the_mode_summary() {
    let m = fed("\x1b[?6h\x1b[?7l\x1b[4h\x1b[20h\x1b[?66h\x1b[?5h\x1b[?12h");
    assert!(m.origin && m.autowrap_off && m.insert && m.newline);
    assert!(m.app_keypad && m.reverse_video && m.cursor_blink);
    let back = fed("\x1b[?6h\x1b[?7l\x1b[4h\x1b[20h\x1b[?66h\x1b[?5h\x1b[?12h\
                    \x1b[?6l\x1b[?7h\x1b[4l\x1b[20l\x1b[?66l\x1b[?5l\x1b[?12l");
    assert_eq!(back, Modes::default());
}

#[test]
fn keypad_mode_has_two_spellings() {
    // DECKPAM / DECKPNM（`ESC =` / `ESC >`）与 DECNKM（`?66`）是同一个开关。
    assert!(fed("\x1b=").app_keypad);
    assert!(!fed("\x1b=\x1b>").app_keypad);
    let mut t = Terminal::new(20, 5);
    assert_eq!(ask(&mut t, "\x1b="), "");
    assert_eq!(state(&mut t, true, 66), 1);
    switch(&mut t, true, 66, false);
    assert!(!t.modes().app_keypad);
}

#[test]
fn mode_1048_saves_and_restores_the_cursor() {
    // `?1048h` = DECSC、`?1048l` = DECRC（xterm）。它不是一个有状态的开关。
    let mut t = Terminal::new(20, 5);
    assert_eq!(
        ask(&mut t, "\x1b[3;7H\x1b[?1048h\x1b[1;1H\x1b[?1048l\x1b[6n"),
        "\x1b[3;7R"
    );
    // 和 ESC 7 / ESC 8 是同一个保存位置。
    assert_eq!(
        ask(&mut t, "\x1b[2;2H\x1b7\x1b[5;5H\x1b[?1048l\x1b[6n"),
        "\x1b[2;2R"
    );
    assert_eq!(state(&mut t, true, 1048), 2);
}

#[test]
fn full_reset_puts_every_mode_back() {
    let mut t = Terminal::new(20, 5);
    for &(dec, n, _) in SWITCHABLE {
        // 备用屏另有测试；这里只看开关本身。
        if !matches!(n, 47 | 1047 | 1049) {
            switch(&mut t, dec, n, true);
        }
    }
    assert_eq!(ask(&mut t, "\x1bc"), "");
    assert_eq!(t.modes(), Modes::default());
    for &(dec, n, initially) in SWITCHABLE {
        assert_eq!(
            state(&mut t, dec, n),
            if initially { 1 } else { 2 },
            "{dec} {n} after RIS"
        );
    }
}

#[test]
fn mode_queries_answer_in_order_and_change_nothing() {
    let mut t = Terminal::new(20, 5);
    assert_eq!(
        ask(&mut t, "\x1b[?25$p\x1b[4$p\x1b[?7777$p\x1b[?7$p"),
        "\x1b[?25;1$y\x1b[4;2$y\x1b[?7777;0$y\x1b[?7;1$y"
    );
    assert_eq!(t.modes(), Modes::default());
}

// esctest2: XtermSaveTests.test_XtermSave_SaveSetState / _SaveResetState。
// XTSAVE / XTRESTORE（`CSI ? Pm s` / `CSI ? Pm r`）：记下几个 DEC 模式当时的值，之后恢复成那样。
#[test]
fn private_mode_values_can_be_saved_and_restored() {
    // 保存时是开的 → 关掉 → 恢复 → 又开了。
    let mut t = Terminal::new(20, 5);
    assert_eq!(ask(&mut t, "\x1b[?7s\x1b[?7l"), "");
    assert_eq!(state(&mut t, true, 7), 2);
    assert_eq!(ask(&mut t, "\x1b[?7r"), "");
    assert_eq!(state(&mut t, true, 7), 1);
    // 保存时是关的 → 打开 → 恢复 → 又关了。
    assert_eq!(ask(&mut t, "\x1b[?7l\x1b[?7s\x1b[?7h\x1b[?7r"), "");
    assert_eq!(state(&mut t, true, 7), 2);
    // 一次保存、恢复几个；没保存过的模式恢复时不动。
    let mut t = Terminal::new(20, 5);
    assert_eq!(
        ask(
            &mut t,
            "\x1b[?1000h\x1b[?1000;2004s\x1b[?1000l\x1b[?2004h\x1b[?1h"
        ),
        ""
    );
    assert_eq!(ask(&mut t, "\x1b[?1000;2004;1r"), "");
    let m = t.modes();
    assert_eq!(m.mouse, MouseTracking::Normal);
    assert!(!m.bracketed_paste && m.app_cursor);
}

#[test]
fn saving_modes_does_not_touch_the_scroll_region_or_the_cursor() {
    // `CSI ? Pm r` 不是 DECSTBM，`CSI ? Pm s` 不是保存光标。
    let mut t = Terminal::new(20, 6);
    assert_eq!(
        ask(
            &mut t,
            "\x1b[2;4r\x1b[3;3H\x1b7\x1b[5;5H\x1b[?7s\x1b[?7r\x1b[6n"
        ),
        "\x1b[5;5R"
    );
    assert_eq!(ask(&mut t, "\x1b8\x1b[6n"), "\x1b[3;3R");
    // 区域还在：在下边距处换行只滚区域。
    t.feed(b"\x1b[1;1Htop\x1b[4;1H\n", &mut Vec::new());
    assert_eq!(t.row_text(0).trim_end(), "top");
    // 不认识的、固定不变的模式：保存、恢复都没有效果；软复位不清掉保存的值，全复位清掉。
    assert_eq!(ask(&mut t, "\x1b[?7777s\x1b[?7777r\x1b[?3s\x1b[?3r"), "");
    assert_eq!(state(&mut t, true, 3), 4);
    assert_eq!(ask(&mut t, "\x1b[?7l\x1b[?7s\x1bc\x1b[?7r"), "");
    assert_eq!(state(&mut t, true, 7), 1);
}

// xterm 对三个鼠标级别只存一个值：保存、恢复其中任何一个，动的都是整个级别。
#[test]
fn saving_a_mouse_mode_saves_the_tracking_level() {
    assert_eq!(
        fed("\x1b[?1002h\x1b[?1000s\x1b[?1000h\x1b[?1000r").mouse,
        MouseTracking::Button
    );
    assert_eq!(
        fed("\x1b[?1002h\x1b[?1002;1000s\x1b[?1003h\x1b[?1002;1000r").mouse,
        MouseTracking::Button
    );
    assert_eq!(
        fed("\x1b[?1000s\x1b[?1003h\x1b[?1003r").mouse,
        MouseTracking::Off
    );
    // 没保存过：恢复不动。
    assert_eq!(fed("\x1b[?1003h\x1b[?1000r").mouse, MouseTracking::Any);
}

/// DECSCUSR 0 是「回到默认」（照外观设置）；1–6 是程序明说的样式，1（闪烁方块）也算。
#[test]
fn an_explicit_cursor_style_is_told_apart_from_the_default() {
    assert!(!fed("").cursor_explicit);
    assert!(!fed("\x1b[0 q").cursor_explicit);
    let m = fed("\x1b[1 q");
    assert!(m.cursor_explicit && m.cursor_blink);
    assert!(fed("\x1b[2 q").cursor_explicit);
    assert!(!fed("\x1b[2 q\x1b[0 q").cursor_explicit);
    assert!(!fed("\x1b[5 q\x1bc").cursor_explicit, "RIS resets it");
    // `?12` 只开闪烁，不算设了样式。
    assert!(!fed("\x1b[?12h").cursor_explicit);
}
