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
