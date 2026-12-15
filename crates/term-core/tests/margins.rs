//! 左右边距（DECLRMM `?69`、DECSLRM `CSI Pl ; Pr s`）。行为以 xterm 为准；每条注明 esctest2 的用例。

use term_core::{TermEngine, Terminal};

/// 开左右边距模式并设边距（1 起，闭区间）。
fn lr(left: u16, right: u16) -> String {
    format!("\x1b[?69h\x1b[{left};{right}s")
}

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    t.feed(s.as_bytes(), &mut Vec::new());
    t
}

fn ask(t: &mut Terminal, s: &str) -> String {
    t.feed(s.as_bytes(), &mut Vec::new());
    String::from_utf8(t.take_replies()).unwrap()
}

fn lines(t: &Terminal) -> Vec<String> {
    (0..t.size().1)
        .map(|y| t.row_text(y).trim_end().to_string())
        .collect()
}

/// 光标（列, 行），1 起。
fn at(t: &Terminal) -> (u16, u16) {
    let (x, y) = t.cursor();
    (x + 1, y + 1)
}

#[test]
fn csi_s_is_save_cursor_until_the_mode_is_on() {
    // 关着：`CSI s` 保存光标，带参数的不认。（SCORCTests）
    let t = term(10, 3, "ab\x1b[s\x1b[2;2Hx\x1b[uY");
    assert_eq!(lines(&t)[0], "abY");
    let t = term(10, 3, "\x1b[2;4sabcdefgh");
    assert_eq!(lines(&t)[0], "abcdefgh");
    // 开着：设边距，光标回到左上角。（DECSET_DECLRMM）
    let t = term(10, 4, &format!("xx{}abcdefgh", lr(2, 4)));
    assert_eq!(lines(&t), ["abcd", " efg", " h", ""]);
}

#[test]
fn margins_need_two_columns_and_reset_with_the_mode() {
    // 一列宽的边距不收。
    let t = term(10, 2, "\x1b[?69h\x1b[3;3sabcdefgh");
    assert_eq!(lines(&t)[0], "abcdefgh");
    // 关掉模式，边距回到整行；再开也是整行。（DECSET_DECLRMM）
    let t = term(10, 2, &format!("{}\x1b[?69l\x1b[?69habcdefgh", lr(2, 4)));
    assert_eq!(lines(&t)[0], "abcdefgh");
    // 软复位关掉模式（之后 `CSI 2;4 s` 不是 DECSLRM）；DECALN 复位边距。
    // （DECSET_DECLRMM_ModeResetByDECSTR、DECALN_ClearsMargins）
    let t = term(10, 2, &format!("{}\x1b[!p\x1b[2;4s\x1b[1;3Habc", lr(2, 4)));
    assert_eq!(at(&t), (6, 1));
    let t = term(10, 3, &format!("{}\x1b#8\x1b[2;3H\x1b[C", lr(2, 3)));
    assert_eq!(at(&t), (4, 2));
    // 改尺寸：边距回到整行。
    let mut t = term(10, 2, &lr(2, 4));
    t.resize(12, 2);
    t.feed(b"abcdefgh", &mut Vec::new());
    assert_eq!(lines(&t)[0], "abcdefgh");
}

#[test]
fn cursor_movement_stops_at_the_margins_only_from_inside() {
    let m = lr(5, 10);
    let pos = |seq: &str| at(&term(20, 4, &format!("{m}{seq}")));
    // CUB / CUF：从里面出发停在边距上，从外面出发到屏幕边。（CUB_*、CUF_*）
    assert_eq!(pos("\x1b[3;7H\x1b[99D"), (5, 3));
    assert_eq!(pos("\x1b[3;4H\x1b[99D"), (1, 3));
    assert_eq!(pos("\x1b[3;7H\x1b[99C"), (10, 3));
    assert_eq!(pos("\x1b[3;11H\x1b[99C"), (20, 3));
    // BS 同理。（BS_StopsAtLeftMargin、BS_MovesLeftWhenLeftOfLeftMargin）
    assert_eq!(pos("\x1b[1;5H\x08"), (5, 1));
    assert_eq!(pos("\x1b[1;4H\x08"), (3, 1));
    // CHA、CUP 是绝对定位，不受边距约束。（CHA_IgnoresScrollRegion）
    assert_eq!(pos("\x1b[3;5H\x1b[1G"), (1, 3));
    assert_eq!(pos("\x1b[2;18H"), (18, 2));
    // 回车回到第一列（xterm 默认的 marginOpts）。（CR_*）
    assert_eq!(pos("\x1b[1;6H\r"), (1, 1));
    // 制表停在右边距，哪怕是从左边距左边出发；反向制表不看边距。（CHT_IgnoresScrollingRegion、CBT_IgnoresRegion）
    let m = lr(5, 30);
    assert_eq!(at(&term(40, 2, &format!("{m}\x1b[1;7H\x1b[2I"))), (17, 1));
    assert_eq!(at(&term(40, 2, &format!("{m}\x1b[1;1H\x1b[9I"))), (30, 1));
    assert_eq!(at(&term(40, 2, &format!("{m}\x1b[1;7H\x1b[Z"))), (1, 1));
}

#[test]
fn origin_mode_counts_from_the_left_margin() {
    // 原点模式：行列都从边距算起，出不了边距；位置报告也按边距内的坐标。（DECSET_DECOM）
    let setup = format!("\x1b[5;7r{}\x1b[?6h", lr(5, 7));
    let mut t = term(20, 10, &format!("{setup}\x1b[1;1HX"));
    assert_eq!(t.cursor(), (5, 4));
    assert_eq!(ask(&mut t, "\x1b[6n"), "\x1b[1;2R");
    let t = term(20, 10, &format!("{setup}\x1b[9;9H"));
    assert_eq!(at(&t), (7, 7));
    let t = term(20, 10, &format!("{setup}\x1b[2G"));
    assert_eq!(at(&t).0, 6);
    // 回车在原点模式下回到左边距。（CR_MovesToLeftMarginWhenLeftOfLeftMarginInOriginMode）
    let t = term(20, 10, &format!("{setup}\x1b[1;2H\r"));
    assert_eq!(at(&t).0, 5);
}

/// 12×4 的屏幕，前两行写满 A 与 B，后面接 `seq`。
fn boxed(seq: &str) -> Terminal {
    term(
        12,
        4,
        &format!("AAAAAAAAAAAA\r\nBBBBBBBBBBBB\r\nCCCCCCCCCCCC{seq}"),
    )
}

#[test]
fn writing_wraps_at_the_right_margin_and_scrolls_only_the_box() {
    // 写到右边距折到下一行的左边距；到了下边距只滚这个矩形，矩形外的不动。
    // （DECSET_DECAWM_OnRespectsLeftRightMargin）
    let t = boxed(&format!("\x1b[1;2r{}\x1b[2;7Habcdef", lr(5, 9)));
    assert_eq!(
        lines(&t),
        ["AAAABBabcAAA", "BBBBdef  BBB", "CCCCCCCCCCCC", ""]
    );
    assert_eq!(at(&t), (8, 2));
    // 关了自动换行：停在右边距上覆盖。（DECSET_DECAWM_OffRespectsLeftRightMargin）
    let t = boxed(&format!("{}\x1b[?7l\x1b[1;8Habcdef", lr(5, 9)));
    assert_eq!(lines(&t)[0], "AAAAAAAafAAA");
    assert_eq!(at(&t), (9, 1));
    // 右边距右边的字按屏幕边界折行，折回左边距。
    let t = boxed(&format!("{}\x1b[1;11Hxyz", lr(5, 9)));
    assert_eq!(lines(&t)[0], "AAAAAAAAAAxy");
    assert_eq!(&lines(&t)[1][..6], "BBBBzB");
    // 宽字符在右边距上放不下：折行。
    let t = boxed(&format!("{}\x1b[1;9H中", lr(5, 9)));
    assert_eq!(lines(&t)[0], "AAAAAAAA AAA");
    assert_eq!(lines(&t)[1], "BBBB中BBBBBB");
}

#[test]
fn line_feeds_scroll_the_box_only_from_inside() {
    let m = format!("\x1b[1;2r{}", lr(5, 9));
    // 在边距里、到了下边距：滚矩形。（IND / LF / NEL / VT / FF 的 *LeftRight* 用例）
    let t = boxed(&format!("{m}\x1b[2;6H\n"));
    assert_eq!(lines(&t)[..2], ["AAAABBBBBAAA", "BBBB     BBB"]);
    assert_eq!(at(&t), (6, 2));
    // 在边距外：不滚也不动。
    let t = boxed(&format!("{m}\x1b[2;2H\n"));
    assert_eq!(lines(&t)[..2], ["AAAAAAAAAAAA", "BBBBBBBBBBBB"]);
    assert_eq!(at(&t), (2, 2));
    // RI 在上边距同理。（RI_*）
    let t = boxed(&format!("{m}\x1b[1;6H\x1bM"));
    assert_eq!(lines(&t)[..2], ["AAAA     AAA", "BBBBAAAAABBB"]);
    let t = boxed(&format!("{m}\x1b[1;2H\x1bM"));
    assert_eq!(lines(&t)[..2], ["AAAAAAAAAAAA", "BBBBBBBBBBBB"]);
    // SU / SD 不看光标在哪。（SU_*、SD_*）
    let t = boxed(&format!("{m}\x1b[4;1H\x1b[S"));
    assert_eq!(lines(&t)[..2], ["AAAABBBBBAAA", "BBBB     BBB"]);
    let t = boxed(&format!("{m}\x1b[4;1H\x1b[T"));
    assert_eq!(lines(&t)[..2], ["AAAA     AAA", "BBBBAAAAABBB"]);
}

#[test]
fn insert_and_delete_stay_inside_the_margins() {
    let m = lr(5, 9);
    // IL / DL：只动边距内的列，光标到左边距；光标在边距外时不做。（IL_*、DL_*）
    let t = boxed(&format!("{m}\x1b[1;7H\x1b[L"));
    assert_eq!(
        lines(&t)[..3],
        ["AAAA     AAA", "BBBBAAAAABBB", "CCCCBBBBBCCC"]
    );
    assert_eq!(at(&t), (5, 1));
    let t = boxed(&format!("{m}\x1b[1;7H\x1b[M"));
    assert_eq!(lines(&t)[..2], ["AAAABBBBBAAA", "BBBBCCCCCBBB"]);
    let t = boxed(&format!("{m}\x1b[1;2H\x1b[L\x1b[M"));
    assert_eq!(lines(&t)[0], "AAAAAAAAAAAA");
    // ICH / DCH：只挪到右边距为止。（ICH_*、DCH_*、SM_IRM_TruncatesAtRightMargin）
    let t = term(12, 1, &format!("abcdefghijkl{m}\x1b[1;6H\x1b[2@"));
    assert_eq!(lines(&t)[0], "abcde  fgjkl");
    let t = term(12, 1, &format!("abcdefghijkl{m}\x1b[1;6H\x1b[2P"));
    assert_eq!(lines(&t)[0], "abcdehi  jkl");
    let t = term(12, 1, &format!("abcdefghijkl{m}\x1b[1;2H\x1b[2@\x1b[2P"));
    assert_eq!(lines(&t)[0], "abcdefghijkl");
    // 插入模式：推到右边距为止。
    let t = term(12, 1, &format!("abcdefghijkl{m}\x1b[4h\x1b[1;6HXY"));
    assert_eq!(lines(&t)[0], "abcdeXYfgjkl");
}

#[test]
fn a_narrowed_scroll_does_not_feed_the_scrollback() {
    // 只有整行宽的上滚才进历史：左右边距收窄时滚出去的只是一块。
    let mut t = term(12, 2, &format!("{}\x1b[1;5Ha\r\n\n\n\n", lr(5, 9)));
    assert_eq!(t.scrollback().rows, 0);
    // 关掉边距之后恢复。
    t.feed(b"\x1b[?69l\x1b[2;1H\n\n", &mut Vec::new());
    assert_eq!(t.scrollback().rows, 2);
}

#[test]
fn a_wide_character_cut_by_the_box_edge_is_cleared_whole() {
    // 宽字符跨在右边距上：矩形滚动时不留下半个。
    let t = term(
        8,
        3,
        &format!("ab中de\r\nfghijk{}\x1b[1;2H\x1b[S", lr(2, 3)),
    );
    let g = t.snapshot();
    for y in 0..g.rows {
        for x in 0..g.cols {
            use term_core::CellWidth::*;
            match g.cell(x, y).width() {
                WideHead => assert_eq!(g.cell(x + 1, y).width(), WideTail),
                WideTail => assert_eq!(g.cell(x - 1, y).width(), WideHead),
                Narrow => {}
            }
        }
    }
    assert_eq!(lines(&t)[0], "agh de");
}

#[test]
fn columns_are_inserted_and_deleted_inside_the_region() {
    // DECIC / DECDC：光标所在的列起、到右边距为止，上下边距之内的每一行。
    // （DECIC_DefaultParam、DECIC_CursorWithinTopBottom、DECDC_*）
    let t = term(10, 3, "abcdefg\r\nABCDEFG\x1b[1;2H\x1b['}");
    assert_eq!(lines(&t)[..2], ["a bcdefg", "A BCDEFG"]);
    let t = term(10, 3, "abcdefg\r\nABCDEFG\x1b[1;2H\x1b[2'~");
    assert_eq!(lines(&t)[..2], ["adefg", "ADEFG"]);
    let t = term(
        10,
        4,
        "abcdefg\r\nABCDEFG\r\nzyxwvut\r\nZYXWVUT\x1b[2;3r\x1b[2;2H\x1b[2'}",
    );
    assert_eq!(lines(&t), ["abcdefg", "A  BCDEFG", "z  yxwvut", "ZYXWVUT"]);
    // 光标在左右边距之外：不做。（DECIC_IsNoOpWhenCursorBeginsOutsideScrollRegion）
    let t = term(10, 2, &format!("abcdefg{}\x1b[1;1H\x1b[10'}}", lr(2, 5)));
    assert_eq!(lines(&t)[0], "abcdefg");
    // 只挪到右边距为止。
    let t = term(10, 2, &format!("abcdefg{}\x1b[1;3H\x1b['}}", lr(2, 5)));
    assert_eq!(lines(&t)[0], "ab cdfg");
}

#[test]
fn forward_and_back_index_move_or_scroll_sideways() {
    // DECFI / DECBI：平时只是光标右 / 左移一格。（DECFI_Basic、DECBI_Basic）
    assert_eq!(at(&term(10, 3, "\x1b[2;5H\x1b9")), (6, 2));
    assert_eq!(at(&term(10, 3, "\x1b[2;5H\x1b6")), (4, 2));
    // 在右 / 左边距上：矩形左 / 右挪一列，光标不动。（DECFI_Scrolls、DECBI_Scrolls）
    let rows = "\x1b[1;2Habcde\x1b[2;2Hfghij\x1b[3;2Hklmno";
    let m = format!("{}\x1b[2;3r", lr(3, 5));
    let t = term(10, 3, &format!("{rows}{m}\x1b[2;5H\x1b9"));
    assert_eq!(lines(&t), [" abcde", " fhi j", " kmn o"]);
    assert_eq!(at(&t), (5, 2));
    let t = term(10, 3, &format!("{rows}{m}\x1b[2;3H\x1b6"));
    assert_eq!(lines(&t), [" abcde", " f ghj", " k lmo"]);
    // 在边距外面：照常移动；到了屏幕边不动。（DECFI_RightOfMargin、DECFI_NoWrapOnRightEdge）
    assert_eq!(
        at(&term(10, 3, &format!("{}\x1b[1;6H\x1b9", lr(3, 5)))),
        (7, 1)
    );
    assert_eq!(
        at(&term(10, 3, &format!("{}\x1b[1;10H\x1b9", lr(3, 5)))),
        (10, 1)
    );
    assert_eq!(
        at(&term(10, 3, &format!("{}\x1b[1;1H\x1b6", lr(3, 5)))),
        (1, 1)
    );
    // 没有边距时屏幕边就是边距：整屏横着挪。（DECFI_WholeScreenScrolls、DECBI_WholeScreenScrolls）
    let t = term(5, 2, "\x1b[1;5Hx\x1b9");
    assert_eq!(lines(&t)[0], "   x");
    let t = term(5, 2, "x\x1b[1;1H\x1b6");
    assert_eq!(lines(&t)[0], " x");
    // SL / SR：矩形整个挪。
    let t = term(10, 2, &format!("abcdefg{}\x1b[1;2H\x1b[2 @", lr(2, 5)));
    assert_eq!(lines(&t)[0], "ade  fg");
    let t = term(10, 2, &format!("abcdefg{}\x1b[1;2H\x1b[1 A", lr(2, 5)));
    assert_eq!(lines(&t)[0], "a bcdfg");
}

// ---- 反向折行（`?45` / `?1045`）----

#[test]
fn reverse_wrap_follows_wrapped_lines_only() {
    // `?45`：退格在行首回到上一行的行尾，只穿过折行折出来的行。（BS_AfterOneWrappedInline）
    let t = term(5, 4, "\x1b[?45habcdefg\x08\x08\x08");
    assert_eq!(at(&t), (5, 1));
    // 上一行不是折出来的：停在行首。（BS_InitialReverseWraparound、BS_AfterNoWrappedInlines）
    let t = term(5, 4, "\x1b[?45hab\r\ncd\x08\x08\x08\x08");
    assert_eq!(at(&t), (1, 2));
    // CUB 同理，步数照算。（CUB_AfterOneWrappedInline）
    let t = term(5, 4, "\x1b[?45habcdefg\x1b[99D");
    assert_eq!(at(&t), (1, 1));
    // 没开模式、或者关了自动换行：不折回去。（DECSET_ResetReverseWraparoundDisablesIt、
    // BS_ReverseWrapRequiresDECAWM）
    assert_eq!(at(&term(5, 4, "abcdefg\x08\x08\x08")), (1, 2));
    assert_eq!(
        at(&term(5, 4, "abcdefg\x1b[?45h\x1b[?7l\x08\x08\x08")),
        (1, 2)
    );
}

#[test]
fn extended_reverse_wrap_goes_around() {
    // `?1045`：不管上一行是不是折出来的。（DECSET_ReverseWraparound_BS、BS_WrapsInWraparoundMode）
    assert_eq!(at(&term(10, 4, "\x1b[?1045h\x1b[2;1H\x08")), (10, 1));
    // 到了上边距绕到下边距。（BS_ReverseWrapGoesToBottom）
    assert_eq!(
        at(&term(10, 6, "\x1b[?1045h\x1b[2;5r\x1b[2;1H\x08")),
        (10, 5)
    );
    // 有左右边距：回到上一行的右边距，哪怕是从左边距左边的屏幕边出发。
    // （BS_ReverseWrapWithLeftRight、BS_ReversewrapFromLeftEdgeToRightMargin）
    let m = format!("\x1b[?1045h{}", lr(5, 10));
    assert_eq!(at(&term(20, 4, &format!("{m}\x1b[3;5H\x08"))), (10, 2));
    assert_eq!(at(&term(20, 4, &format!("{m}\x1b[3;1H\x08"))), (10, 2));
    // 待换行算一步：退一格只是取消它。（DECSET_ReverseWraparoundLastCol_BS、
    // BS_ReverseWrapStartingInDoWrapPosition）
    let t = term(5, 2, "\x1b[?1045h\x1b[1;4Hab\x08X");
    assert_eq!(t.row_text(0), "   aX");
    // 没开时退格从待换行的位置左移一格。（BS_CursorStartsInDoWrapPosition）
    let t = term(5, 2, "\x1b[1;4Hab\x08X");
    assert_eq!(t.row_text(0), "   Xb");
    // 软复位关掉两个模式。
    let t = term(10, 4, "\x1b[?45;1045h\x1b[!p\x1b[2;1H\x08");
    assert_eq!(at(&t), (1, 2));
    // 两个模式都可以查询。
    let mut t = term(5, 2, "\x1b[?45h");
    assert_eq!(
        ask(&mut t, "\x1b[?45$p\x1b[?1045$p"),
        "\x1b[?45;1$y\x1b[?1045;2$y"
    );
}

// ---- 终审的修正 ----

#[test]
fn wide_characters_flush_with_the_box_edges_survive() {
    // 宽字符正好从左边距开始、或正好从右边距外面开始：没被切到，跟着滚或原样不动。
    let text = "\x1b[1;7H中文\x1b[2;7H汉字\x1b[3;7H终端\x1b[4;7H结束";
    let t = term(12, 4, &format!("{text}{}\x1b[4;7H\n", lr(7, 12)));
    assert_eq!(lines(&t), ["      汉字", "      终端", "      结束", ""]);
    let t = term(8, 2, &format!("abcd中{}\x1b[2;1H\n", lr(1, 4)));
    assert_eq!(lines(&t)[0], "    中");
    for (op, want) in [("\x1b[@", " abc中"), ("\x1b[P", "bcd 中")] {
        let t = term(8, 1, &format!("abcd中{}\x1b[1;1H{op}", lr(1, 4)));
        assert_eq!(lines(&t)[0], want, "{op:?}");
    }
    // 右移一列：左边距上的宽字符跟着移。（SR、DECBI）
    for op in ["\x1b[1 A", "\x1b6"] {
        let t = term(8, 1, &format!("a中b{}\x1b[1;2H{op}", lr(2, 6)));
        assert_eq!(lines(&t)[0], "a 中b", "{op:?}");
    }
}

#[test]
fn margins_survive_a_no_op_resize() {
    let mut t = term(10, 4, &lr(2, 5));
    t.resize(10, 4);
    assert_eq!(t.modes().lr_margins, Some((1, 4)));
}

#[test]
fn pending_wrap_at_the_right_margin_is_saved_and_restored() {
    let t = term(8, 2, &format!("{}abcd\x1b7\x1b8X", lr(1, 4)));
    assert_eq!(lines(&t), ["abcd", "X"]);
}

#[test]
fn repeat_inside_narrow_margins_is_bounded() {
    // 次数按边距里的格子封顶：结果和多写几遍一样。光标在边距右边出发也写得满。
    let t = term(6, 3, &format!("{}x\x1b[65535b", lr(1, 2)));
    assert_eq!(lines(&t), ["xx", "xx", "xx"]);
    let t = term(6, 3, &format!("{}\x1b[1;4Hx\x1b[65535b", lr(1, 2)));
    // 先在第一行用掉 3 个，剩下奇数个：最后一行只有一个。
    assert_eq!(lines(&t), ["xx xxx", "xx", "x"]);
}

#[test]
fn sideways_scrolls_need_the_cursor_inside() {
    let t = term(
        10,
        1,
        &format!("abcdefg{}\x1b[1;8H\x1b[2 @\x1b[2 A", lr(2, 5)),
    );
    assert_eq!(lines(&t)[0], "abcdefg");
}
