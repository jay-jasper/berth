//! 光标、区域与编辑操作（S4a 规格 6.3）。每条测试注明它对应的 esctest2 用例或语料段；
//! 行为以 xterm 为准。

use term_core::{TermEngine, Terminal};

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    t.feed(s.as_bytes(), &mut Vec::new());
    t
}

/// 喂进去，取应答。
fn ask(t: &mut Terminal, s: &str) -> String {
    t.feed(s.as_bytes(), &mut Vec::new());
    String::from_utf8(t.take_replies()).unwrap()
}

/// 每行的文字（去掉行尾空白）。
fn lines(t: &Terminal) -> Vec<String> {
    let (_, rows) = t.size();
    (0..rows)
        .map(|y| t.row_text(y).trim_end().to_string())
        .collect()
}

/// 光标（列, 行），1 起——和转义序列里的写法一致，方便对着用例看。
fn at(t: &Terminal) -> (u16, u16) {
    let (x, y) = t.cursor();
    (x + 1, y + 1)
}

fn screen(cols: u16, rows: u16, s: &str) -> Vec<String> {
    lines(&term(cols, rows, s))
}

// ---- 相对移动与滚动区域 ----

// esctest2: CUUTests.test_CUU_StopsAtTopMarginInScrollRegion、test_CUU_StopsAtTopLine（区域之上起步）
#[test]
fn cursor_up_stops_at_the_top_margin_when_it_starts_inside() {
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[5;4H\x1b[9A")), (4, 3));
    // 从区域上面起步：一直到屏幕顶。
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[2;4H\x1b[9A")), (4, 1));
    // 从区域下面起步：同样停在上边距（xterm：起步行不在上边距之上就算）。
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[9;4H\x1b[99A")), (4, 3));
}

// esctest2: CUDTests.test_CUD_StopsAtBottomMarginInScrollRegion、test_CUD_StopsAtBottomLine
#[test]
fn cursor_down_stops_at_the_bottom_margin_when_it_starts_inside() {
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[4;4H\x1b[9B")), (4, 6));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[8;4H\x1b[9B")), (4, 10));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[1;4H\x1b[99B")), (4, 6));
}

// esctest2: CNLTests.test_CNL_DefaultParam / _ExplicitParam / _StopsAtBottomMarginInScrollRegion /
// _StopsAtBottomLineWhenBegunBelowScrollRegion；CPLTests 同名的几条
#[test]
fn next_and_previous_line() {
    assert_eq!(at(&term(10, 10, "\x1b[3;5H\x1b[E")), (1, 4));
    assert_eq!(at(&term(10, 10, "\x1b[3;5H\x1b[2E")), (1, 5));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[4;5H\x1b[9E")), (1, 6));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[8;5H\x1b[9E")), (1, 10));
    assert_eq!(at(&term(10, 10, "\x1b[6;5H\x1b[F")), (1, 5));
    assert_eq!(at(&term(10, 10, "\x1b[6;5H\x1b[2F")), (1, 4));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[5;5H\x1b[9F")), (1, 3));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[2;5H\x1b[9F")), (1, 1));
}

// esctest2: HPATests.test_HPA_DefaultParams / _StopsAtRightEdge / _DoesNotChangeRow、HPRTests、VPRTests
#[test]
fn absolute_and_relative_column_and_row() {
    assert_eq!(at(&term(10, 5, "\x1b[3;4H\x1b[`")), (1, 3));
    assert_eq!(at(&term(10, 5, "\x1b[3;4H\x1b[7`")), (7, 3));
    assert_eq!(at(&term(10, 5, "\x1b[3;4H\x1b[99`")), (10, 3));
    assert_eq!(at(&term(10, 5, "\x1b[3;4H\x1b[a")), (5, 3));
    assert_eq!(at(&term(10, 5, "\x1b[3;4H\x1b[3a")), (7, 3));
    assert_eq!(at(&term(10, 5, "\x1b[3;4H\x1b[99a")), (10, 3));
    assert_eq!(at(&term(10, 5, "\x1b[2;4H\x1b[e")), (4, 3));
    assert_eq!(at(&term(10, 5, "\x1b[2;4H\x1b[2e")), (4, 4));
    assert_eq!(at(&term(10, 5, "\x1b[2;4H\x1b[99e")), (4, 5));
}

// ---- 原点模式 ----

// esctest2: CUPTests.test_CUP_RespectsOriginMode、HVPTests.test_HVP_RespectsOriginMode、
// VPATests.test_VPA_RespectsOriginMode、DECSETTests / DECSET_DECOM_Tests.test_DECSET_DECOM
#[test]
fn origin_mode_makes_addressing_relative_to_the_region() {
    // 置位时光标回到区域的左上角。
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[9;9H\x1b[?6h")), (1, 3));
    // CUP / HVP / VPA 的行号从上边距算起，并且出不了区域。
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[?6h\x1b[2;4H")), (4, 4));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[?6h\x1b[2;4f")), (4, 4));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[?6h\x1b[99;4H")), (4, 6));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[?6h\x1b[3d")), (1, 5));
    assert_eq!(at(&term(10, 10, "\x1b[3;6r\x1b[?6h\x1b[99d")), (1, 6));
    // 复位时光标回到屏幕的左上角，之后的定位又是绝对的。
    assert_eq!(
        at(&term(10, 10, "\x1b[3;6r\x1b[?6h\x1b[2;4H\x1b[?6l")),
        (1, 1)
    );
    assert_eq!(
        at(&term(10, 10, "\x1b[3;6r\x1b[?6h\x1b[?6l\x1b[2;4H")),
        (4, 2)
    );
}

#[test]
fn origin_mode_reports_and_reads_relative_positions() {
    let mut t = term(10, 10, "\x1b[3;6r\x1b[?6h\x1b[2;4Hx");
    // 光标位置按区域内的坐标报。
    assert_eq!(ask(&mut t, "\x1b[6n"), "\x1b[2;5R");
    assert_eq!(ask(&mut t, "\x1b[?6n"), "\x1b[?2;5R");
    // esctest2: DECSET_DECOM_Tests.test_DECSET_DECOM_DECRQCRA——矩形的坐标也按区域算。
    assert_eq!(ask(&mut t, "\x1b[1;1;2;4;2;4*y"), "\x1bP1!~0078\x1b\\");
    assert_eq!(t.row_text(3).trim_end(), "   x");
}

// esctest2: DECSTBMTests.test_DECSTBM_CursorBelowRegionAtBottomTriesToScroll、_TopBelowBottom、
// _MovsCursorToOrigin、_DefaultRestores
#[test]
fn scroll_region_validity_and_home() {
    // 设区域把光标移到原点。
    assert_eq!(at(&term(10, 10, "\x1b[5;5H\x1b[3;6r")), (1, 1));
    assert_eq!(at(&term(10, 10, "\x1b[?6h\x1b[5;5H\x1b[3;6r")), (1, 3));
    // 上边距必须小于下边距：不合法的整条忽略（光标也不动）。
    let t = term(10, 4, "\x1b[2;2H\x1b[3;3r1\r\n2\r\n3\r\n4\r\n5");
    assert_eq!(lines(&t), ["2", "3", "4", "5"]);
    let t = term(10, 4, "\x1b[2;3H\x1b[3;2r");
    assert_eq!(at(&t), (3, 2));
    // 缺省参数恢复成整屏。
    let t = term(10, 4, "\x1b[2;3r\x1b[r1\r\n2\r\n3\r\n4\r\n5");
    assert_eq!(lines(&t), ["2", "3", "4", "5"]);
}

// ---- 换行类 ----

// esctest2: INDTests.test_IND_Scrolls / _ScrollsInTopBottomRegionStartingAbove / _StartingWithin /
// _MovesDoesNotScrollOutsideLeftRight（上下边距的部分）、LFTests、NELTests、RITests、VTTests、FFTests
#[test]
fn index_scrolls_only_at_the_bottom_margin() {
    // 整屏：到底就滚。
    assert_eq!(screen(5, 3, "a\r\nb\r\nc\x1bD"), ["b", "c", ""]);
    // 区域里：只滚区域。
    assert_eq!(
        screen(5, 5, "1\r\n2\r\n3\r\n4\r\n5\x1b[2;4r\x1b[4;1H\x1bD"),
        ["1", "3", "4", "", "5"]
    );
    // 区域下面的最后一行：不滚、不动。
    let t = term(5, 5, "1\r\n2\r\n3\r\n4\r\n5\x1b[2;4r\x1b[5;3H\x1bD");
    assert_eq!(lines(&t), ["1", "2", "3", "4", "5"]);
    assert_eq!(at(&t), (3, 5));
    // NEL = 回到行首再下移。
    assert_eq!(at(&term(5, 5, "\x1b[2;3H\x1bE")), (1, 3));
    // RI 在上边距处反向滚。
    assert_eq!(screen(5, 3, "a\r\nb\r\nc\x1b[H\x1bM"), ["", "a", "b"]);
    assert_eq!(at(&term(5, 5, "\x1b[2;4r\x1b[1;3H\x1bM")), (3, 1));
}

// esctest2: SMTests.test_SM_LNM、test_SM_LNM_TB
#[test]
fn newline_mode_adds_a_carriage_return() {
    assert_eq!(at(&term(10, 5, "abc\n")), (4, 2));
    assert_eq!(at(&term(10, 5, "\x1b[20habc\n")), (1, 2));
    assert_eq!(at(&term(10, 5, "\x1b[20habc\x0b")), (1, 2));
    assert_eq!(at(&term(10, 5, "\x1b[20habc\x0c")), (1, 2));
    // IND 不受它影响。
    assert_eq!(at(&term(10, 5, "\x1b[20habc\x1bD")), (4, 2));
    assert_eq!(at(&term(10, 5, "\x1b[20h\x1b[20labc\n")), (4, 2));
}

// ---- 写字 ----

// esctest2: SMTests.test_SM_IRM；语料 raw/05-insert-delete
#[test]
fn insert_mode_pushes_the_rest_of_the_line_right() {
    assert_eq!(screen(10, 2, "abcdef\x1b[1;3H\x1b[4hXY"), ["abXYcdef", ""]);
    // 推出行尾的字丢掉，不折到下一行。
    assert_eq!(screen(6, 2, "abcdef\x1b[1;3H\x1b[4hXY"), ["abXYcd", ""]);
    // 宽字符占两格。
    assert_eq!(screen(10, 2, "abcd\x1b[1;2H\x1b[4h中"), ["a中bcd", ""]);
    // 关掉之后又是覆盖。
    assert_eq!(
        screen(10, 2, "abcdef\x1b[1;3H\x1b[4h\x1b[4lXY"),
        ["abXYef", ""]
    );
}

// esctest2: DECSETTests / DECSET_DECAWM_Tests.test_DECSET_DECAWM；语料 raw/08-tabs-wrap
#[test]
fn autowrap_off_keeps_writing_in_the_last_column() {
    let t = term(5, 3, "\x1b[?7labcdefgh");
    assert_eq!(lines(&t), ["abcdh", "", ""]);
    assert_eq!(at(&t), (5, 1));
    // 再开：照常折行。
    assert_eq!(
        screen(5, 3, "\x1b[?7l\x1b[?7habcdefgh"),
        ["abcde", "fgh", ""]
    );
    // 关闭时清掉「待换行」：之后不会凭空折一行（DEC STD 070）。
    let t = term(5, 3, "abcde\x1b[?7lX");
    assert_eq!(lines(&t), ["abcdX", "", ""]);
    // 宽字符放不下最后一格时，写在最后两格上。
    assert_eq!(screen(5, 2, "\x1b[?7labcd中"), ["abc中", ""]);
}

// esctest2: REPTests.test_REP_DefaultParam / _ExplicitParam / _RespectsTopBottomMargins
#[test]
fn repeat_the_preceding_character() {
    assert_eq!(screen(10, 2, "a\x1b[b"), ["aa", ""]);
    assert_eq!(screen(10, 2, "a\x1b[2b"), ["aaa", ""]);
    assert_eq!(screen(10, 2, "中\x1b[2b"), ["中中中", ""]);
    // 折行、在下边距处滚动，都和连着写一样。
    assert_eq!(
        screen(5, 4, "\x1b[2;3r\x1b[3;3Ha\x1b[3b"),
        ["", "  aaa", "a", ""]
    );
    // 前面没有可重复的字：什么也不做。
    assert_eq!(screen(10, 2, "\x1b[5b"), ["", ""]);
    // 次数再大也只写一屏的量（之后屏幕上都是同一个字，再写也看不出区别），不卡住。
    assert_eq!(screen(3, 2, "z\x1b[65535b"), ["zzz", "z"]);
    assert_eq!(
        screen(3, 2, "z\x1b[65535b\x1b[65535b\x1b[65535b"),
        ["zzz", "z"]
    );
}

// esctest2: DECALNTests.test_DECALN_FillsScreen / _MovesCursorHome / _ClearsMargins
#[test]
fn screen_alignment_pattern() {
    let t = term(4, 3, "\x1b[1;31mxy\x1b[2;3r\x1b[3;3H\x1b#8");
    assert_eq!(lines(&t), ["EEEE", "EEEE", "EEEE"]);
    assert_eq!(at(&t), (1, 1));
    // 边距复位了：整屏滚动。
    let mut t = t;
    t.feed(b"\x1b[3;1H\n", &mut Vec::new());
    assert_eq!(lines(&t), ["EEEE", "EEEE", ""]);
}

// ---- 保存与恢复光标 ----

// esctest2: DECSCTests / DECRCTests / SCORCTests .test_SaveRestoreCursor_Basic / _MoveToHomeWhenNotSaved /
// _ResetsOriginMode / _AltVsMain / _Reset / _Wrap；语料 raw/02-cursor
#[test]
fn save_and_restore_cursor() {
    // DECSC / DECRC 与 SCOSC / SCORC 是同一个保存位置。
    assert_eq!(at(&term(10, 10, "\x1b[3;4H\x1b7\x1b[9;9H\x1b8")), (4, 3));
    assert_eq!(at(&term(10, 10, "\x1b[3;4H\x1b[s\x1b[9;9H\x1b[u")), (4, 3));
    assert_eq!(at(&term(10, 10, "\x1b[3;4H\x1b7\x1b[9;9H\x1b[u")), (4, 3));
    // 没保存过就恢复：回到左上角。
    assert_eq!(at(&term(10, 10, "\x1b[5;6H\x1b8")), (1, 1));
    assert_eq!(at(&term(10, 10, "\x1b[5;6H\x1b[u")), (1, 1));
    // 画笔跟着恢复。
    let t = term(10, 2, "\x1b[1m\x1b7\x1b[0m\x1b8x");
    assert!(t.snapshot().cell(0, 0).bold());
}

#[test]
fn restore_cursor_brings_back_origin_mode_but_not_autowrap() {
    // 保存时原点模式是关的：恢复之后定位又是绝对的。
    assert_eq!(
        at(&term(10, 10, "\x1b7\x1b[3;6r\x1b[?6h\x1b8\x1b[1;1H")),
        (1, 1)
    );
    // 保存时是开的：恢复之后又开了。
    let t = term(10, 10, "\x1b[3;6r\x1b[?6h\x1b7\x1b[?6l\x1b8\x1b[1;1H");
    assert_eq!(at(&t), (1, 3));
    assert!(t.modes().origin);
    // 自动换行不在保存的范围里（xterm）：关掉、恢复光标，仍然不折行。
    let t = term(5, 3, "\x1b7\x1b[?7l\x1b8\x1b[1;4Habcd");
    assert_eq!(at(&t), (5, 1));
    assert!(t.modes().autowrap_off);
}

#[test]
fn each_screen_has_its_own_saved_cursor() {
    let mut t = term(
        10,
        10,
        "\x1b[3;2H\x1b7\x1b[?47h\x1b[7;6H\x1b7\x1b[?47l\x1b8",
    );
    assert_eq!(at(&t), (2, 3));
    t.feed(b"\x1b[?47h\x1b8", &mut Vec::new());
    assert_eq!(at(&t), (6, 7));
}

// ---- 复位 ----

// esctest2: DECSTRTests.test_DECSTR_IRM / _DECOM / _DECAWM / _STBM / _DECSC / _CursorStaysPut；
// 以及每个用例开头的 reset()
#[test]
fn soft_reset() {
    let mut t = term(
        10,
        6,
        "abc\r\ndef\x1b[2;4r\x1b[?6h\x1b[4h\x1b[?1h\x1b=\x1b[?25l\x1b[1;31m\x1b[2;3H\x1b7",
    );
    let before = at(&t);
    assert_eq!(ask(&mut t, "\x1b[!p"), "");
    // 屏幕上的字、光标的位置都不动。
    assert_eq!(lines(&t)[..2], ["abc", "def"]);
    assert_eq!(at(&t), before);
    let m = t.modes();
    assert!(!m.origin && !m.insert && !m.app_cursor && !m.app_keypad && !m.cursor_hidden);
    assert!(!m.autowrap_off);
    // 边距整屏、画笔默认、保存的光标回到左上角。
    t.feed(b"\x1b[6;1H\nz", &mut Vec::new());
    assert_eq!(lines(&t)[0], "def");
    assert!(!t.snapshot().cell(0, 5).bold());
    t.feed(b"\x1b8", &mut Vec::new());
    assert_eq!(at(&t), (1, 1));
}

#[test]
fn soft_reset_leaves_what_it_does_not_own() {
    // 鼠标、括号粘贴、焦点、备用屏、Kitty 键盘标志都不归软复位管。
    let t = term(
        10,
        4,
        "\x1b[?1049h\x1b[?1002h\x1b[?1006h\x1b[?2004h\x1b[?1004h\x1b[>5u\x1b[!p",
    );
    let m = t.modes();
    assert!(m.alt_screen && m.bracketed_paste && m.focus_reporting);
    assert_eq!(m.kitty_flags, 5);
    assert_eq!(m.mouse, term_core::MouseTracking::Button);
    // 关掉自动换行之后软复位：回到默认（开）。
    assert!(!term(10, 4, "\x1b[?7l\x1b[!p").modes().autowrap_off);
}

// esctest2: reset() 里的 DECSCL；DECSCLTests.test_DSCSCL_Level2Supports7BitControls
#[test]
fn setting_the_conformance_level_soft_resets() {
    let t = term(10, 6, "\x1b[2;4r\x1b[?6h\x1b[4h\x1b[65;1\"p");
    assert!(!t.modes().origin && !t.modes().insert);
    assert_eq!(at(&term(10, 6, "\x1b[62;1\"p\x1b[2;2H")), (2, 2));
}

// ---- 编辑操作的边界 ----

// esctest2: ILTests.test_IL_RespectsScrollRegion / _RespectsScrollRegion_Over、DLTests 同名
#[test]
fn insert_and_delete_lines_stay_inside_the_region() {
    let fill = "1\r\n2\r\n3\r\n4\r\n5\r\n6";
    assert_eq!(
        screen(4, 6, &format!("{fill}\x1b[2;4r\x1b[3;2H\x1b[L")),
        ["1", "2", "", "3", "5", "6"]
    );
    assert_eq!(
        screen(4, 6, &format!("{fill}\x1b[2;4r\x1b[3;2H\x1b[99L")),
        ["1", "2", "", "", "5", "6"]
    );
    assert_eq!(
        screen(4, 6, &format!("{fill}\x1b[2;4r\x1b[3;2H\x1b[M")),
        ["1", "2", "4", "", "5", "6"]
    );
    assert_eq!(
        screen(4, 6, &format!("{fill}\x1b[2;4r\x1b[2;2H\x1b[99M")),
        ["1", "", "", "", "5", "6"]
    );
    // 光标在区域外：不动作。
    assert_eq!(
        screen(4, 6, &format!("{fill}\x1b[2;4r\x1b[5;2H\x1b[L")),
        ["1", "2", "3", "4", "5", "6"]
    );
    assert_eq!(
        screen(4, 6, &format!("{fill}\x1b[2;4r\x1b[1;2H\x1b[M")),
        ["1", "2", "3", "4", "5", "6"]
    );
    // 做完光标回到行首。
    assert_eq!(at(&term(4, 6, &format!("{fill}\x1b[3;3H\x1b[L"))), (1, 3));
}

// esctest2: SUTests.test_SU_RespectsTopBottomScrollRegion / _BigScrollTopBottomScrollRegion、SDTests 同名
#[test]
fn scroll_up_and_down_stay_inside_the_region() {
    let fill = "1\r\n2\r\n3\r\n4\r\n5";
    assert_eq!(
        screen(4, 5, &format!("{fill}\x1b[2;4r\x1b[S")),
        ["1", "3", "4", "", "5"]
    );
    assert_eq!(
        screen(4, 5, &format!("{fill}\x1b[2;4r\x1b[99S")),
        ["1", "", "", "", "5"]
    );
    assert_eq!(
        screen(4, 5, &format!("{fill}\x1b[2;4r\x1b[T")),
        ["1", "", "2", "3", "5"]
    );
    assert_eq!(
        screen(4, 5, &format!("{fill}\x1b[2;4r\x1b[99T")),
        ["1", "", "", "", "5"]
    );
}

// ---- 「待换行」状态 ----
// 写满最后一列之后光标停在最后一列，下一个字才折行。哪些操作会取消它（xterm）：

#[test]
fn pending_wrap_is_cancelled_by_cursor_movement_and_erasing() {
    // 不取消：SGR、设标题这类不碰光标的。
    assert_eq!(screen(3, 3, "abc\x1b[1mX"), ["abc", "X", ""]);
    // 取消：回车、退格、定位、相对移动、保存再恢复到别处。
    assert_eq!(screen(3, 3, "abc\rX"), ["Xbc", "", ""]);
    assert_eq!(screen(3, 3, "abc\x08X"), ["aXc", "", ""]);
    assert_eq!(screen(3, 3, "abc\x1b[1;3HX"), ["abX", "", ""]);
    assert_eq!(screen(3, 3, "abc\x1b[CX"), ["abX", "", ""]);
    assert_eq!(screen(3, 3, "abc\x1b[AX"), ["abX", "", ""]);
    // 换行：下移一行，列不变，不再多折一行。
    assert_eq!(screen(3, 3, "abc\nX"), ["abc", "  X", ""]);
    // 保存的光标带着这个状态：恢复之后接着写仍然折行。
    assert_eq!(screen(3, 3, "abc\x1b7\x1b[H\x1b8X"), ["abc", "X", ""]);
}

// xterm：擦除与字符编辑都取消「待换行」（util.c 里 ClearRight / ClearInLine / InsertChar / DeleteChar 都复位它）。
// shell 的行编辑在整行正好写满之后接 `CSI K` 很常见——不取消的话下一个字会跑到下一行。
#[test]
fn pending_wrap_is_cancelled_by_erasing_and_character_editing() {
    assert_eq!(screen(3, 2, "abc\x1b[KX"), ["abX", ""]);
    assert_eq!(screen(3, 2, "abc\x1b[1KX"), ["  X", ""]);
    assert_eq!(screen(3, 2, "abc\x1b[2KX"), ["  X", ""]);
    assert_eq!(screen(3, 2, "abc\x1b[JX"), ["abX", ""]);
    assert_eq!(screen(3, 2, "abc\x1b[1JX"), ["  X", ""]);
    assert_eq!(screen(3, 2, "abc\x1b[XX"), ["abX", ""]);
    assert_eq!(screen(3, 2, "abc\x1b[PX"), ["abX", ""]);
    assert_eq!(screen(3, 2, "abc\x1b[@X"), ["abX", ""]);
    // 选择性擦除同理。
    assert_eq!(screen(3, 2, "abc\x1b[?KX"), ["abX", ""]);
    assert_eq!(screen(3, 2, "abc\x1b[?JX"), ["abX", ""]);
    // 制表符在最后一列不动光标，也不取消待换行（xterm 的 TabToNextStop 只改列）。
    assert_eq!(screen(3, 2, "abc\tX"), ["abc", "X"]);
    // 插入 / 删除行把光标移到行首，自然也取消了。
    assert_eq!(screen(3, 2, "abc\x1b[LX"), ["X", "abc"]);
}

// xterm：`?1049h` 保存光标用的就是 DECSC 的那个位置（主屏的），不是另外一份。
#[test]
fn mode_1049_shares_the_saved_cursor_slot_with_decsc() {
    // 先 DECSC 在 (3,3)，再在 (5,5) 进备用屏：回来之后 DECRC 回到的是进备用屏时的位置。
    let t = term(
        10,
        10,
        "\x1b[3;3H\x1b7\x1b[5;5H\x1b[?1049h\x1b[1;1H\x1b[?1049l\x1b[9;9H\x1b8",
    );
    assert_eq!(at(&t), (5, 5));
    // 已经在备用屏（经 `?47`）时再 `?1049h`：照样保存光标、清屏。
    let t = term(10, 4, "\x1b[?47hjunk\x1b[2;3H\x1b[?1049h");
    assert_eq!(lines(&t), ["", "", "", ""]);
    let t = term(10, 4, "\x1b[?47h\x1b[2;3H\x1b[?1049h\x1b[4;4H\x1b8");
    assert_eq!(at(&t), (3, 2));
}

// xterm 的软复位也把光标样式复位（ReallyReset 调 InitCursorShape）。
#[test]
fn soft_reset_puts_the_cursor_style_back() {
    let m = term(10, 4, "\x1b[5 q\x1b[!p").modes();
    assert_eq!(m.cursor_shape, term_core::CursorShape::Block);
    assert!(!m.cursor_blink);
}
