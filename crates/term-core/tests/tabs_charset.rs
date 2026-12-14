//! 制表位、字符集、保护属性与选择性擦除（S4a 规格 6.3）。每条注明对应的 esctest2 用例或语料段。

use term_core::{TermEngine, Terminal};

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    t.feed(s.as_bytes(), &mut Vec::new());
    t
}

fn lines(t: &Terminal) -> Vec<String> {
    let (_, rows) = t.size();
    (0..rows)
        .map(|y| t.row_text(y).trim_end().to_string())
        .collect()
}

fn screen(cols: u16, rows: u16, s: &str) -> Vec<String> {
    lines(&term(cols, rows, s))
}

/// 光标所在的列，1 起。
fn col(t: &Terminal) -> u16 {
    t.cursor().0 + 1
}

// ---- 制表位 ----

// esctest2: HTTests、CHTTests.test_CHT_OneTabStopByDefault / _ExplicitParameter、
// CBTTests.test_CBT_OneTabStopByDefault / _ExplicitParameter / _StopsAtLeftEdge
#[test]
fn default_tab_stops_are_every_eight_columns() {
    assert_eq!(col(&term(40, 2, "\t")), 9);
    assert_eq!(col(&term(40, 2, "ab\t\t")), 17);
    assert_eq!(col(&term(40, 2, "\x1b[I")), 9);
    assert_eq!(col(&term(40, 2, "\x1b[2I")), 17);
    assert_eq!(col(&term(40, 2, "\x1b[1;18H\x1b[Z")), 17);
    assert_eq!(col(&term(40, 2, "\x1b[1;17H\x1b[Z")), 9);
    assert_eq!(col(&term(40, 2, "\x1b[1;20H\x1b[2Z")), 9);
    // 到头就停：右边停在最后一列，左边停在第一列。
    assert_eq!(col(&term(20, 2, "\t\t\t\t\t")), 20);
    assert_eq!(col(&term(20, 2, "\x1b[99I")), 20);
    assert_eq!(col(&term(40, 2, "\x1b[1;20H\x1b[99Z")), 1);
    assert_eq!(col(&term(40, 2, "\x1b[1;5H\x1b[Z")), 1);
}

// esctest2: HTSTests.test_HTS_Basic、TBCTests.test_TBC_Default / _0 / _3；语料 raw/08-tabs-wrap
#[test]
fn tab_stops_can_be_set_and_cleared() {
    // 在第 20 列设一个：从行首按制表符，先到 9、17，再到 20。
    assert_eq!(col(&term(40, 2, "\x1b[1;20H\x1bH\r\t\t\t")), 20);
    // 清掉光标处的（`CSI g` 与 `CSI 0 g`）。
    assert_eq!(col(&term(40, 2, "\x1b[1;9H\x1b[g\r\t")), 17);
    assert_eq!(col(&term(40, 2, "\x1b[1;9H\x1b[0g\r\t")), 17);
    // 光标处没有制表位：清除不影响别的。
    assert_eq!(col(&term(40, 2, "\x1b[1;5H\x1b[g\r\t")), 9);
    // 全清之后只剩自己设的。
    assert_eq!(col(&term(40, 2, "\x1b[3g\x1b[1;30H\x1bH\r\t")), 30);
    assert_eq!(col(&term(40, 2, "\x1b[3g\r\t")), 40);
    assert_eq!(col(&term(40, 2, "\x1b[3g\x1b[1;30H\x1b[Z")), 1);
    // 别的参数不动作。
    assert_eq!(col(&term(40, 2, "\x1b[1;9H\x1b[2g\r\t")), 9);
}

#[test]
fn tab_stops_survive_what_they_should() {
    // 清屏、软复位不动制表位；全复位恢复默认。
    assert_eq!(col(&term(40, 2, "\x1b[3g\x1b[2J\x1b[!p\r\t")), 40);
    assert_eq!(col(&term(40, 2, "\x1b[3g\x1bc\t")), 9);
    // 主屏、备用屏共用一套（xterm）。
    assert_eq!(col(&term(40, 2, "\x1b[3g\x1b[?1049h\t")), 40);
    // 变宽：新出现的列按每 8 列补默认的制表位；原来的不变。
    let mut t = term(20, 2, "\x1b[3g\x1b[1;5H\x1bH");
    t.resize(40, 2);
    t.feed(b"\r\t", &mut Vec::new());
    assert_eq!(col(&t), 5);
    t.feed(b"\t", &mut Vec::new());
    assert_eq!(col(&t), 25);
    t.feed(b"\t", &mut Vec::new());
    assert_eq!(col(&t), 33);
    // 变窄再变宽：窄的时候被切掉的那几列回来时也是默认的。
    let mut t = term(40, 2, "\x1b[3g");
    t.resize(10, 2);
    t.resize(40, 2);
    t.feed(b"\r\t", &mut Vec::new());
    assert_eq!(col(&t), 17);
}

#[test]
fn tabbing_does_not_write_anything() {
    assert_eq!(screen(20, 2, "a\tb"), ["a       b", ""]);
    // 制表符跳过的格子保持原样（不擦）。
    assert_eq!(screen(20, 2, "xxxxxxxxxx\ra\tb"), ["axxxxxxxbx", ""]);
}

// ---- 字符集 ----

// 语料 raw/09-charset；ncurses 的画线字符（terminfo 的 acsc / smacs / rmacs）
#[test]
fn dec_special_graphics_draws_lines() {
    assert_eq!(screen(12, 2, "\x1b(0lqqk\x1b(B"), ["┌──┐", ""]);
    assert_eq!(screen(12, 2, "\x1b(0mqqj x\x1b(B x"), ["└──┘ │ x", ""]);
    assert_eq!(screen(12, 2, "\x1b(0tuvwn\x1b(B"), ["├┤┴┬┼", ""]);
    // 表的两头与几个容易错的：`_` 是空白，`` ` `` 是菱形，`~` 是间隔点，`a` 是棋盘格。
    assert_eq!(screen(12, 2, "\x1b(0`a~\x1b(B"), ["◆▒·", ""]);
    assert_eq!(screen(12, 2, "\x1b(0x_x\x1b(B"), ["│ │", ""]);
    assert_eq!(screen(12, 2, "\x1b(0fgyz{|}\x1b(B"), ["°±≤≥π≠£", ""]);
    // 0x5F 以下的字符不受影响；大写字母、数字照旧。
    assert_eq!(screen(12, 2, "\x1b(0ABC 123\x1b(B"), ["ABC 123", ""]);
    // 非 ASCII 的字符不经过字符集。
    assert_eq!(screen(12, 2, "\x1b(0中q\x1b(B"), ["中─", ""]);
}

#[test]
fn shift_out_and_shift_in_switch_between_g0_and_g1() {
    // G1 指定成画线字符，SO 切过去，SI 切回来。
    assert_eq!(screen(12, 2, "\x1b)0q\x0eq\x0fq"), ["q─q", ""]);
    // G0 是画线字符时，SO 切到（默认是 ASCII 的）G1 反而回到字母。
    assert_eq!(screen(12, 2, "\x1b(0q\x0eq\x0fq"), ["─q─", ""]);
    // G2 / G3：LS2（`ESC n`）、LS3（`ESC o`）锁定切换；SS2（`ESC N`）、SS3（`ESC O`）只管下一个字符。
    assert_eq!(screen(12, 2, "\x1b*0\x1bnq\x0fq"), ["─q", ""]);
    assert_eq!(screen(12, 2, "\x1b+0\x1boq\x0fq"), ["─q", ""]);
    assert_eq!(screen(12, 2, "\x1b*0q\x1bNqq"), ["q─q", ""]);
    assert_eq!(screen(12, 2, "\x1b+0q\x1bOqq"), ["q─q", ""]);
    // 不认识的字符集当 ASCII。
    assert_eq!(screen(12, 2, "\x1b(0\x1b(Aq\x1b(0\x1b(Kq"), ["qq", ""]);
}

#[test]
fn charset_state_is_saved_reset_and_repeated() {
    // DECSC / DECRC 带着字符集（恢复时位置也回去了，所以先右移一格再写）。
    assert_eq!(screen(12, 2, "\x1b(0\x1b7\x1b(Bq\x1b8\x1b[Cq"), ["q─", ""]);
    assert_eq!(screen(12, 2, "\x1b7\x1b(0q\x1b8\x1b[Cq"), ["─q", ""]);
    assert_eq!(
        screen(12, 2, "\x1b)0\x0e\x1b7\x0fq\x1b8\x1b[Cq"),
        ["q─", ""]
    );
    // 软复位、全复位回到 ASCII。
    assert_eq!(screen(12, 2, "\x1b(0\x1b[!pq"), ["q", ""]);
    assert_eq!(screen(12, 2, "\x1b)0\x0e\x1bcq"), ["q", ""]);
    // REP 重复的是画出来的那个字，不再过一遍字符集。
    assert_eq!(screen(12, 2, "\x1b(0q\x1b(B\x1b[2b"), ["───", ""]);
    assert_eq!(screen(12, 2, "q\x1b(0\x1b[2b"), ["qqq", ""]);
}

// ---- 保护属性与选择性擦除 ----

// esctest2: DECSELTests.test_DECSEL_Default / _0 / _1 / _2（不带保护时和 EL 一样）、
// _Default_Protection / _0_Protection / _1_Protection / _2_Protection
#[test]
fn selective_erase_in_line_skips_protected_cells() {
    // 不带保护：和 EL 一样。
    assert_eq!(screen(12, 2, "abcdef\x1b[1;4H\x1b[?K"), ["abc", ""]);
    assert_eq!(screen(12, 2, "abcdef\x1b[1;4H\x1b[?1K"), ["    ef", ""]);
    assert_eq!(screen(12, 2, "abcdef\x1b[1;4H\x1b[?2K"), ["", ""]);
    // `b`、`e` 带保护（DECSCA 1）：擦不掉。
    let prot = "a\x1b[1\"qb\x1b[0\"qcd\x1b[1\"qe\x1b[2\"qf\x1b[1;4H";
    assert_eq!(screen(12, 2, &format!("{prot}\x1b[?K")), ["abc e", ""]);
    assert_eq!(screen(12, 2, &format!("{prot}\x1b[?1K")), [" b  ef", ""]);
    assert_eq!(screen(12, 2, &format!("{prot}\x1b[?2K")), [" b  e", ""]);
    // 普通的 EL 不管 DEC 的保护。
    assert_eq!(screen(12, 2, &format!("{prot}\x1b[2K")), ["", ""]);
}

// esctest2: DECSEDTests.test_DECSED_Default / _0 / _1 / _2 / _3 及 _Protection 的几条
#[test]
fn selective_erase_in_display_skips_protected_cells() {
    let fill = "ab\r\n\x1b[1\"qcd\x1b[0\"q\r\nef\x1b[2;2H";
    assert_eq!(screen(4, 3, &format!("{fill}\x1b[?J")), ["ab", "cd", ""]);
    assert_eq!(screen(4, 3, &format!("{fill}\x1b[?1J")), ["", "cd", "ef"]);
    assert_eq!(screen(4, 3, &format!("{fill}\x1b[?2J")), ["", "cd", ""]);
    // 参数 3（连滚动历史一起擦）不碰屏幕。
    assert_eq!(screen(4, 3, &format!("{fill}\x1b[?3J")), ["ab", "cd", "ef"]);
    // 普通的 ED 全擦。
    assert_eq!(screen(4, 3, &format!("{fill}\x1b[2J")), ["", "", ""]);
}

// esctest2: EDTests.test_ED_respectsISOProtection、ELTests.test_EL_respectsISOProtection、
// ECHTests.test_ECH_respectsISOProtection、DECSEDTests.test_DECSED_doesNotRespectISOProtect、
// DECSELTests.test_DECSEL_doesNotRespectISOProtect
#[test]
fn iso_protected_areas_resist_ordinary_erasing() {
    // SPA（`ESC V`）…EPA（`ESC W`）之间写的字：普通的擦除擦不掉。
    let prot = "ab\x1bVc\x1bWd\x1b[1;1H";
    assert_eq!(screen(8, 2, &format!("{prot}\x1b[J")), ["  c", ""]);
    assert_eq!(screen(8, 2, &format!("{prot}\x1b[K")), ["  c", ""]);
    assert_eq!(screen(8, 2, &format!("{prot}\x1b[4X")), ["  c", ""]);
    // 选择性擦除只认 DEC 的保护，不认 ISO 的。
    assert_eq!(screen(8, 2, &format!("{prot}\x1b[?J")), ["", ""]);
    assert_eq!(screen(8, 2, &format!("{prot}\x1b[?K")), ["", ""]);
    // 反过来：用 DECSCA 保护的，普通擦除照擦（上面测过），即使之前开过 ISO 的保护区。
    assert_eq!(
        screen(8, 2, "\x1bVa\x1bW\x1b[1\"qb\x1b[0\"q\x1b[1;1H\x1b[K"),
        ["", ""]
    );
}

// esctest2: DECSTRTests.test_DECSTR_DECSCA
#[test]
fn protection_is_reset_and_does_not_leak() {
    // 软复位关掉保护：之后写的字可以被选择性擦除。
    assert_eq!(screen(8, 2, "\x1b[1\"q\x1b[!pa\x1b[1;1H\x1b[?K"), ["", ""]);
    // 软复位之后，屏幕上留着的保护格也挡不住擦除了（esctest2 的 reset() 靠 DECSTR + ED 2 清屏）。
    assert_eq!(screen(8, 2, "a\x1bVb\x1bWc\x1b[!p\x1b[2J"), ["", ""]);
    assert_eq!(
        screen(8, 2, "a\x1b[1\"qb\x1b[0\"qc\x1b[!p\x1b[?2J"),
        ["", ""]
    );
    // 重新打开保护之后，原来的保护格又生效。
    assert_eq!(
        screen(8, 2, "a\x1bVb\x1bWc\x1b[!p\x1bV\x1bW\x1b[2J"),
        [" b", ""]
    );
    // SGR 0 不关保护（它不是图形属性）。
    assert_eq!(screen(8, 2, "\x1b[1\"q\x1b[0ma\x1b[1;1H\x1b[?K"), ["a", ""]);
    // 擦出来的空白不带保护：再写、再擦都正常。
    assert_eq!(screen(8, 2, "\x1b[1\"q\x1b[2Kx\x1b[0\"q\x1b[2K"), ["", ""]);
    // 保护的字可以被覆盖、被删除、被滚走。
    assert_eq!(screen(8, 2, "\x1b[1\"qab\x1b[0\"q\x1b[1;1HX"), ["Xb", ""]);
    assert_eq!(
        screen(8, 2, "\x1b[1\"qab\x1b[0\"q\x1b[1;1H\x1b[P"),
        ["b", ""]
    );
    // DECSC / DECRC 带着保护属性。
    assert_eq!(
        screen(8, 2, "\x1b[1\"q\x1b7\x1b[0\"q\x1b8a\x1b[1;1H\x1b[?K"),
        ["a", ""]
    );
}
