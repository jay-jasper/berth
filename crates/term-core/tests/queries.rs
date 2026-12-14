//! 读回终端状态的查询（S4a 规格 6.4）。esctest2 的每个用例都靠这三个：文字区大小、光标位置、
//! 一块矩形的校验和（见 `tools/esctest/README.md`）。

use term_core::{TermEngine, Terminal};

/// 喂进去，取应答。
fn ask(t: &mut Terminal, s: &str) -> String {
    t.feed(s.as_bytes(), &mut Vec::new());
    String::from_utf8(t.take_replies()).unwrap()
}

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    assert_eq!(ask(&mut t, s), "");
    t
}

/// 单格的校验和（esctest2 的 `AssertScreenCharsInRectEqual` 就是这么读屏幕的）。
fn cell_sum(t: &mut Terminal, x: u16, y: u16) -> u32 {
    let (r, c) = (y + 1, x + 1);
    let reply = ask(t, &format!("\x1b[7;1;{r};{c};{r};{c}*y"));
    let hex = reply
        .strip_prefix("\x1bP7!~")
        .and_then(|s| s.strip_suffix("\x1b\\"))
        .unwrap_or_else(|| panic!("{reply:?}"));
    assert_eq!(hex.len(), 4, "{reply:?}");
    u32::from_str_radix(hex, 16).unwrap()
}

// esctest2: escutil.GetScreenSize（每个用例的 reset() 里）、XtermWinopsTests.test_XtermWinops_ReportTextAreaChars
#[test]
fn text_area_size_in_characters() {
    assert_eq!(ask(&mut Terminal::new(80, 25), "\x1b[18t"), "\x1b[8;25;80t");
    assert_eq!(ask(&mut Terminal::new(3, 1), "\x1b[18t"), "\x1b[8;1;3t");
    let mut t = Terminal::new(80, 24);
    t.resize(132, 50);
    assert_eq!(ask(&mut t, "\x1b[18t"), "\x1b[8;50;132t");
}

// 会动窗口的操作与还不会答的报告：不应答、不改状态。
#[test]
fn other_window_operations_are_ignored() {
    let mut t = Terminal::new(10, 3);
    for op in [
        "\x1b[8;40;100t",
        "\x1b[3;10;10t",
        "\x1b[1t",
        "\x1b[2t",
        "\x1b[t",
        "\x1b[14t",
    ] {
        assert_eq!(ask(&mut t, op), "", "{op:?}");
    }
    assert_eq!(t.size(), (10, 3));
}

// esctest2: DSRTests.test_DSR_DSRCPR、DECDSRTests.test_DECDSR_DECXCPR
#[test]
fn cursor_position_reports() {
    let mut t = term(20, 10, "\x1b[5;6H");
    assert_eq!(ask(&mut t, "\x1b[6n"), "\x1b[5;6R");
    // DECXCPR：带 `?`。VT400 起最后多一个页号——DA2 现在报的级别低于它，所以不带；
    // 计划 3 改 DA2 的时候两处一起改。
    assert_eq!(ask(&mut t, "\x1b[?6n"), "\x1b[?5;6R");
}

// esctest2: DECRQCRATests.test_DECRQCRA_*、escutil.GetChecksumOfRect
#[test]
fn checksum_of_single_cells_is_the_character() {
    let mut t = term(10, 3, "ab\r\n Z");
    assert_eq!(cell_sum(&mut t, 0, 0), u32::from(b'a'));
    assert_eq!(cell_sum(&mut t, 1, 0), u32::from(b'b'));
    assert_eq!(cell_sum(&mut t, 1, 1), u32::from(b'Z'));
    // 写过的空格、没写过的格、擦掉的格都算一个空格（xterm 334 起的算法）。
    assert_eq!(cell_sum(&mut t, 0, 1), 32);
    assert_eq!(cell_sum(&mut t, 5, 2), 32);
    let mut t = term(10, 3, "abc\x1b[1;2H\x1b[X");
    assert_eq!(cell_sum(&mut t, 1, 0), 32);
}

#[test]
fn checksum_ignores_attributes_and_is_not_negated() {
    let mut t = term(10, 2, "\x1b[1;4;7;31;42mQ\x1b[0mQ");
    assert_eq!(cell_sum(&mut t, 0, 0), u32::from(b'Q'));
    assert_eq!(cell_sum(&mut t, 0, 0), cell_sum(&mut t, 1, 0));
}

#[test]
fn checksum_of_a_rectangle_sums_every_cell() {
    let mut t = term(4, 3, "ab\r\ncd");
    // 整屏：4 个字母 + 8 个空白。
    let whole = u32::from(b'a') + u32::from(b'b') + u32::from(b'c') + u32::from(b'd') + 8 * 32;
    assert_eq!(
        ask(&mut t, "\x1b[1;1;1;1;3;4*y"),
        format!("\x1bP1!~{whole:04X}\x1b\\")
    );
    // 省略矩形 = 整屏；省略页号也行。
    assert_eq!(
        ask(&mut t, "\x1b[2*y"),
        format!("\x1bP2!~{whole:04X}\x1b\\")
    );
    assert_eq!(
        ask(&mut t, "\x1b[3;;1;1*y"),
        format!("\x1bP3!~{whole:04X}\x1b\\")
    );
    // 左上 2×2。
    let block = u32::from(b'a') + u32::from(b'b') + u32::from(b'c') + u32::from(b'd');
    assert_eq!(
        ask(&mut t, "\x1b[4;1;1;1;2;2*y"),
        format!("\x1bP4!~{block:04X}\x1b\\")
    );
    // 超出屏幕的边夹到屏幕上。
    assert_eq!(
        ask(&mut t, "\x1b[5;1;1;1;99;99*y"),
        format!("\x1bP5!~{whole:04X}\x1b\\")
    );
}

#[test]
fn checksum_of_an_empty_or_inverted_rectangle_is_zero() {
    let mut t = term(4, 3, "ab");
    // 上 > 下、左 > 右：没有格子。
    assert_eq!(ask(&mut t, "\x1b[1;1;3;1;2;4*y"), "\x1bP1!~0000\x1b\\");
    assert_eq!(ask(&mut t, "\x1b[1;1;1;3;3;2*y"), "\x1bP1!~0000\x1b\\");
    // 整个在屏幕外。
    assert_eq!(ask(&mut t, "\x1b[1;1;10;10;12;12*y"), "\x1bP1!~0000\x1b\\");
}

#[test]
fn checksum_counts_wide_and_combining_characters_once() {
    // 宽字符算在头一格；后半格不另算。组合字符的码点也加进去。
    let mut t = term(10, 2, "中e\u{301}");
    assert_eq!(cell_sum(&mut t, 0, 0), 0x4E2D);
    assert_eq!(cell_sum(&mut t, 1, 0), 0);
    assert_eq!(cell_sum(&mut t, 2, 0), u32::from(b'e') + 0x301);
    // 16 位回绕。
    let mut t = term(10, 1, "😀");
    assert_eq!(cell_sum(&mut t, 0, 0), 0x1F600 & 0xFFFF);
}

#[test]
fn checksum_reads_the_screen_that_is_showing() {
    let mut t = term(10, 2, "m\x1b[?1049h\x1b[Ha");
    assert_eq!(cell_sum(&mut t, 0, 0), u32::from(b'a'));
    assert_eq!(ask(&mut t, "\x1b[?1049l"), "");
    assert_eq!(cell_sum(&mut t, 0, 0), u32::from(b'm'));
}

#[test]
fn replies_come_back_in_the_order_asked() {
    let mut t = term(8, 4, "x");
    let reply = ask(&mut t, "\x1b[18t\x1b[6n\x1b[9;1;1;1;1;1*y\x1b[?6n");
    assert_eq!(reply, "\x1b[8;4;8t\x1b[1;2R\x1bP9!~0078\x1b\\\x1b[?1;2R");
}

#[test]
fn queries_do_not_disturb_the_screen() {
    let mut t = term(8, 2, "ab\x1b[1;31m");
    let before = t.snapshot();
    let _ = ask(&mut t, "\x1b[18t\x1b[1;1;1;1;2;8*y\x1b[?6n");
    assert_eq!(t.snapshot(), before);
    // 画笔也没变：接着写的字还是红的粗体。
    t.feed(b"c", &mut Vec::new());
    assert!(t.snapshot().cell(2, 0).bold());
}
