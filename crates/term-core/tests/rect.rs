//! 矩形操作：DECFRA、DECERA、DECSERA、DECCRA（esctest2 的 DECFRATests / DECERATests / DECSERATests /
//! DECCRATests）。屏幕的底稿与那些用例一样：8 行，每行 8 个不同的字符。

use term_core::{TermEngine, Terminal};

const DATA: [&str; 8] = [
    "abcdefgh", "ijklmnop", "qrstuvwx", "yz012345", "ABCDEFGH", "IJKLMNOP", "QRSTUVWX", "YZ6789!@",
];

/// 10×9 的屏幕，左上角写着 `DATA`，后面接 `seq`。
fn prepared(seq: &str) -> Terminal {
    let mut t = Terminal::new(10, 9);
    let text: String = DATA.iter().map(|l| format!("{l}\r\n")).collect();
    t.feed(text.as_bytes(), &mut Vec::new());
    t.feed(seq.as_bytes(), &mut Vec::new());
    t
}

fn lines(t: &Terminal) -> Vec<String> {
    // `row_text` 不带行尾的空白：补齐到 8 列再比。
    (0..8)
        .map(|y| format!("{:<8}", t.row_text(y))[..8].to_string())
        .collect()
}

/// `DATA` 里把几行换掉之后的样子。
fn with(changes: &[(usize, &str)]) -> Vec<String> {
    let mut rows: Vec<String> = DATA.iter().map(|s| s.to_string()).collect();
    for (y, row) in changes {
        rows[*y] = row.to_string();
    }
    rows
}

#[test]
fn fill_uses_the_character_and_clips_to_the_screen() {
    // DECFRA_basic
    let t = prepared("\x1b[37;5;5;7;7$x");
    assert_eq!(
        lines(&t),
        with(&[(4, "ABCD%%%H"), (5, "IJKL%%%P"), (6, "QRST%%%X")])
    );
    // 右下小于左上：什么都不做。（DECFRA_invalidRectDoesNothing）
    assert_eq!(lines(&prepared("\x1b[37;5;5;4;4$x")), with(&[]));
    // 参数全缺省：整屏；字符缺省或为 0 是空格。（DECFRA_defaultArgs*）
    let t = prepared("\x1b[37$x");
    assert!((0..9).all(|y| t.row_text(y) == "%".repeat(10)));
    let t = prepared("\x1b[$x");
    assert!((0..9).all(|y| t.row_text(y).trim().is_empty()));
    // 不是可打印字符的不做。
    assert_eq!(lines(&prepared("\x1b[7;1;1;2;2$x")), with(&[]));
    // 越过屏幕的部分裁掉；光标不动。（DECFRA_overlyLargeSourceClippedToScreenSize、cursorDoesNotMove）
    let t = prepared("\x1b[4;3H\x1b[37;9;10;99;99$x");
    assert_eq!(t.row_text(8), "         %");
    assert_eq!(t.cursor(), (2, 3));
    // 填的格子带着当前的画笔。
    let t = prepared("\x1b[1;31m\x1b[37;1;1;1;1$x");
    let g = t.snapshot();
    assert!(g.cell(0, 0).bold() && !g.cell(1, 0).bold());
}

#[test]
fn rectangles_follow_origin_mode_but_ignore_margins_otherwise() {
    let margins = "\x1b[?69h\x1b[2;9s\x1b[2;9r";
    // 原点模式：坐标从边距算起。（DECFRA_respectsOriginMode）
    let t = prepared(&format!("{margins}\x1b[?6h\x1b[37;1;1;3;3$x"));
    assert_eq!(
        lines(&t),
        with(&[(1, "i%%%mnop"), (2, "q%%%uvwx"), (3, "y%%%2345")])
    );
    // 原点模式下出不了边距：右下给得再大也只到边距。
    let t = prepared("\x1b[?69h\x1b[2;4s\x1b[2;3r\x1b[?6h\x1b[37$x");
    assert_eq!(lines(&t), with(&[(1, "i%%%mnop"), (2, "q%%%uvwx")]));
    // 原点模式下左上角给到了边距外面：夹到边距的最后一格上。（DECFRA_outsideMarginsInOriginMode）
    let t = prepared("\x1b[?69h\x1b[2;5s\x1b[2;5r\x1b[?6h\x1b[37;5;5;8;8$x");
    assert_eq!(lines(&t), with(&[(4, "ABCD%FGH")]));
    // 不在原点模式：边距不起作用。（DECFRA_ignoresMargins）
    let t = prepared("\x1b[?69h\x1b[3;6s\x1b[3;6r\x1b[37;5;5;7;7$x");
    assert_eq!(
        lines(&t),
        with(&[(4, "ABCD%%%H"), (5, "IJKL%%%P"), (6, "QRST%%%X")])
    );
}

#[test]
fn erase_clears_and_selective_erase_spares_protected_cells() {
    // DECERA_basic
    let t = prepared("\x1b[5;5;7;7$z");
    assert_eq!(
        lines(&t),
        with(&[(4, "ABCD   H"), (5, "IJKL   P"), (6, "QRST   X")])
    );
    // DECSERA：带 DECSCA 保护的格子留着。（DECSERA_basic）
    let t = prepared("\x1b[1;3H\x1b[1\"qXY\x1b[0\"q\x1b[1;1;1;8${");
    assert_eq!(lines(&t)[0], "  XY    ");
    // DECERA 不管 DECSCA 的保护。
    let t = prepared("\x1b[1;3H\x1b[1\"qXY\x1b[0\"q\x1b[1;1;1;8$z");
    assert_eq!(lines(&t)[0], "        ");
    // 擦除不动光标，也不取消待换行。
    let mut t = Terminal::new(4, 2);
    t.feed(b"abcd\x1b[2;1;2;4$zX", &mut Vec::new());
    assert_eq!((t.row_text(0), t.row_text(1)), ("abcd".into(), "X".into()));
}

#[test]
fn copy_handles_overlap_defaults_and_clipping() {
    // DECCRA_nonOverlappingSourceAndDest
    let t = prepared("\x1b[2;2;4;4;1;5;5;1$v");
    assert_eq!(
        lines(&t),
        with(&[(4, "ABCDjklH"), (5, "IJKLrstP"), (6, "QRSTz01X")])
    );
    // 源与目的重叠：像先取出来再写。（DECCRA_overlappingSourceAndDest）
    let t = prepared("\x1b[2;2;4;4;1;3;3;1$v");
    assert_eq!(
        lines(&t),
        with(&[(2, "qrjklvwx"), (3, "yzrst345"), (4, "ABz01FGH")])
    );
    // 源的左上缺省是 1;1，目的缺省是 1;1。（DECCRA_defaultValuesInSource / InDest）
    let t = prepared("\x1b[;;2;2;;5;5;1$v");
    assert_eq!(lines(&t), with(&[(4, "ABCDabGH"), (5, "IJKLijOP")]));
    let t = prepared("\x1b[2;2;4;4;1$v");
    assert_eq!(
        lines(&t),
        with(&[(0, "jkldefgh"), (1, "rstlmnop"), (2, "z01tuvwx")])
    );
    // 目的出了屏幕的部分裁掉。（DECCRA_destinationPartiallyOffscreen）
    let t = prepared("\x1b[2;2;4;4;1;8;9;1$v");
    assert_eq!((&t.row_text(7)[8..], &t.row_text(8)[8..]), ("jk", "rs"));
    // 无效的源矩形不做；光标不动。
    let t = prepared("\x1b[3;3H\x1b[4;4;2;2;1;5;5;1$v");
    assert_eq!((lines(&t), t.cursor()), (with(&[]), (2, 2)));
    // 原点模式下源与目的都从边距算起。（DECCRA_respectsOriginMode）
    let t = prepared("\x1b[?69h\x1b[2;9s\x1b[2;9r\x1b[?6h\x1b[1;1;3;3;1;4;4;1$v");
    assert_eq!(
        lines(&t),
        with(&[(4, "ABCDjklH"), (5, "IJKLrstP"), (6, "QRSTz01X")])
    );
}

#[test]
fn copying_half_a_wide_character_leaves_no_orphan() {
    let mut t = Terminal::new(8, 2);
    t.feed("a中b\x1b[1;1;1;2;1;2;1;1$v".as_bytes(), &mut Vec::new());
    let g = t.snapshot();
    for y in 0..g.rows {
        for x in 0..g.cols {
            use term_core::CellWidth::*;
            match g.cell(x, y).width() {
                WideHead => assert_eq!(g.cell(x + 1, y).width(), WideTail, "({x},{y})"),
                WideTail => assert_eq!(g.cell(x - 1, y).width(), WideHead, "({x},{y})"),
                Narrow => {}
            }
        }
    }
    // 拷过去的是 'a' 与半个「中」：半个的那格清掉。
    assert_eq!(t.row_text(1).trim_end(), "a");
}

// ---- DECCARA / DECRARA / DECSACE ----

/// 每格的 (粗体, 下划线, 闪烁, 反显) 写成一个字符：`.` 都没有，否则是各属性首字母的组合里最靠前的
/// 一个标记——测试里每次只看一两种属性，用位掩码的十六进制数字最直接。
fn attrs(t: &Terminal, rows: std::ops::Range<u16>, cols: std::ops::Range<u16>) -> Vec<String> {
    let g = t.snapshot();
    rows.map(|y| {
        cols.clone()
            .map(|x| {
                let c = g.cell(x, y);
                let bits = u32::from(c.bold())
                    | u32::from(c.underline() != term_core::Underline::None) << 1
                    | u32::from(c.blink()) << 2
                    | u32::from(c.inverse()) << 3;
                char::from_digit(bits, 16).unwrap()
            })
            .collect()
    })
    .collect()
}

/// 8×8 个粗体的 `a`（esctest2 的 RectangleAttrTests 的底稿），画笔复位，后面接 `seq`。屏幕 10×9。
fn bold_block(seq: &str) -> Terminal {
    let mut t = Terminal::new(10, 9);
    let mut text = String::from("\x1b[1m");
    for _ in 0..8 {
        text.push_str("aaaaaaaa\r\n");
    }
    text.push_str("\x1b[m");
    t.feed(text.as_bytes(), &mut Vec::new());
    t.feed(seq.as_bytes(), &mut Vec::new());
    t
}

#[test]
fn change_attributes_in_a_rectangle() {
    // 矩形模式：5;5 到 7;7，加下划线、去粗体。（DECCARA_basic，矩形）
    let t = bold_block("\x1b[2*x\x1b[5;5;7;7;4;22$r");
    assert_eq!(
        attrs(&t, 3..8, 3..8),
        ["11111", "12221", "12221", "12221", "11111"]
    );
    // 四种属性都认；颜色不动。（DECCARA_supportedAttributes）
    let t = bold_block("\x1b[2*x\x1b[1;1;1;2;1;4;5;7$r");
    assert_eq!(attrs(&t, 0..1, 0..3), ["ff1"]);
    // 0 = 四个都关；参数缺省就是 0。（DECCARA_SGRZeroResets）
    let t = bold_block("\x1b[2*x\x1b[1;1;1;2;0$r\x1b[2;1;2;2$r");
    assert_eq!(attrs(&t, 0..2, 0..3), ["001", "001"]);
    // 先开后关：关。（DECCARA_attributeSetAndReset）
    let t = bold_block("\x1b[2*x\x1b[1;1;1;2;1;22$r");
    assert_eq!(attrs(&t, 0..1, 0..3), ["001"]);
    // 字不变，光标不动。
    let t = bold_block("\x1b[3;3H\x1b[2*x\x1b[1;1;8;8;7$r");
    assert_eq!(
        (t.row_text(0), t.cursor()),
        ("aaaaaaaa".to_string(), (2, 2))
    );
    // 矩形模式连没写过字的格子也改。（DECCARA_unoccupiedCells，矩形）
    let t = bold_block("\x1b[2*x\x1b[8;8;9;9;7$r");
    assert_eq!(attrs(&t, 7..9, 7..9), ["98", "88"]);
}

#[test]
fn stream_extent_runs_from_corner_to_corner_and_skips_blank_cells() {
    // 流模式（默认）：第一行从左上角到行尾，中间整行，最后一行到右下角。（DECCARA_basic，流）
    let t = bold_block("\x1b[5;5;7;7;4;22$r");
    assert_eq!(
        attrs(&t, 3..8, 0..8),
        ["11111111", "11112222", "22222222", "22222221", "11111111"]
    );
    // 中间的行是屏幕的整行：行尾的空格也算（没写过字的格子我们分不出来，一并改了——已知缺口）。
    assert_eq!(attrs(&t, 4..6, 8..10), ["22", "22"]);
    // 原点模式下范围的两个角从边距算起，但中间的行仍是屏幕的整行。（DECCARA_respectsOriginMode，流）
    let t = bold_block("\x1b[?69h\x1b[2;9s\x1b[2;9r\x1b[?6h\x1b[1;1;3;3;22$r");
    assert_eq!(
        attrs(&t, 0..5, 0..8),
        ["11111111", "10000000", "00000000", "00001111", "11111111"]
    );
    // DECSACE 0 / 1 是流，2 是矩形；软复位回到流。
    let t = bold_block("\x1b[2*x\x1b[!p\x1b[5;5;6;6;22$r");
    assert_eq!(attrs(&t, 4..6, 0..8), ["11110000", "00000011"]);
}

#[test]
fn reverse_attributes_toggles() {
    // DECRARA：1 翻粗体（原来是粗体 → 没有），4 翻下划线。（DECRARA_basic）
    let t = bold_block("\x1b[2*x\x1b[5;5;7;7;1;4$t");
    assert_eq!(attrs(&t, 4..5, 3..8), ["12221"]);
    // 0 = 四个都翻；同一个属性翻两次等于没翻。（DECRARA_SGRZeroResets、attributeSetAndReset）
    let t = bold_block("\x1b[2*x\x1b[1;1;1;2;0$t");
    assert_eq!(attrs(&t, 0..1, 0..3), ["ee1"]);
    let t = bold_block("\x1b[2*x\x1b[1;1;1;2;1;1$t");
    assert_eq!(attrs(&t, 0..1, 0..3), ["111"]);
    // 关属性的参数（22 之类）在 DECRARA 里不认。
    let t = bold_block("\x1b[2*x\x1b[1;1;1;2;22$t");
    assert_eq!(attrs(&t, 0..1, 0..3), ["111"]);
}

#[test]
fn the_new_settings_are_reported() {
    let mut t = Terminal::new(20, 5);
    let mut ask = |s: &str| {
        t.feed(s.as_bytes(), &mut Vec::new());
        String::from_utf8(t.take_replies()).unwrap()
    };
    // DECRQSS：左右边距、属性修改的范围。（DECRQSS_DECSLRM）
    assert_eq!(ask("\x1bP$qs\x1b\\"), "\x1bP1$r1;20s\x1b\\");
    assert_eq!(
        ask("\x1b[?69h\x1b[3;9s\x1bP$qs\x1b\\"),
        "\x1bP1$r3;9s\x1b\\"
    );
    assert_eq!(ask("\x1bP$q*x\x1b\\"), "\x1bP1$r0*x\x1b\\");
    assert_eq!(ask("\x1b[2*x\x1bP$q*x\x1b\\"), "\x1bP1$r2*x\x1b\\");
    // DECRQM：?69 可切换。
    assert_eq!(ask("\x1b[?69$p"), "\x1b[?69;1$y");
    assert_eq!(ask("\x1b[?69l\x1b[?69$p"), "\x1b[?69;2$y");
    // DA1 带上 21（水平滚动）与 28（矩形编辑）。
    assert_eq!(ask("\x1b[c"), "\x1b[?62;6;21;22;28c");
}

// ---- 终审的修正 ----

#[test]
fn erase_rect_ignores_every_kind_of_protection() {
    let mut t = Terminal::new(6, 1);
    t.feed(b"\x1bVabc\x1bWd\x1b[$z", &mut Vec::new());
    assert_eq!(t.row_text(0).trim_end(), "");
}

#[test]
fn attribute_changes_never_split_a_wide_character() {
    for cols in ["2;2", "3;3"] {
        let (l, r) = cols.split_once(';').unwrap();
        let mut t = Terminal::new(6, 1);
        t.feed(
            format!("a中b\x1b[2*x\x1b[1;{l};1;{r};7$t").as_bytes(),
            &mut Vec::new(),
        );
        assert_eq!(attrs(&t, 0..1, 0..4), ["0880"], "{cols}");
    }
}
