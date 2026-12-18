//! 改尺寸（S4a 规格 6.3；S6b 起改宽度时重排）：变窄把折到下一行的重新折，变宽拼回去；主屏变矮时保住光标所在的行；
//! 备用屏只夹紧光标；滚动区域回到整屏。（变矮时顶上去掉的行进滚动历史、变高时取回，在计划 4。）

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

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

const FIVE: &str = "one\r\ntwo\r\nthree\r\nfour\r\nfive";

#[test]
fn narrower_rewraps_and_wider_joins_back() {
    let mut t = term(10, 4, "0123456789\r\nabc");
    t.resize(4, 4);
    assert_eq!(lines(&t), ["0123", "4567", "89", "abc"]);
    t.resize(10, 4);
    assert_eq!(lines(&t), ["0123456789", "abc", "", ""]);
    // 屏幕放不下的进历史，变宽时又回来。
    t.resize(4, 2);
    assert_eq!(lines(&t), ["89", "abc"]);
    t.resize(10, 2);
    assert_eq!(lines(&t), ["0123456789", "abc"]);
}

#[test]
fn shorter_keeps_the_cursor_row_on_the_main_screen() {
    // 光标在最后一行：顶上的行让出来。
    let mut t = term(8, 5, FIVE);
    t.resize(8, 3);
    assert_eq!(lines(&t), ["three", "four", "five"]);
    assert_eq!(t.cursor(), (4, 2));
    // 光标在上面：从底下切，上面的行不动。
    let mut t = term(8, 5, &format!("{FIVE}\x1b[2;2H"));
    t.resize(8, 3);
    assert_eq!(lines(&t), ["one", "two", "three"]);
    assert_eq!(t.cursor(), (1, 1));
    // 刚好切到光标那一行。
    let mut t = term(8, 5, &format!("{FIVE}\x1b[4;1H"));
    t.resize(8, 3);
    assert_eq!(lines(&t), ["two", "three", "four"]);
    assert_eq!(t.cursor(), (0, 2));
}

#[test]
fn taller_adds_blank_rows_at_the_bottom() {
    let mut t = term(8, 3, "one\r\ntwo\r\nthree");
    t.resize(8, 5);
    assert_eq!(lines(&t), ["one", "two", "three", "", ""]);
    assert_eq!(t.cursor(), (5, 2));
}

#[test]
fn the_alternate_screen_only_clamps_the_cursor() {
    // 全屏程序收到尺寸变化会自己重画：内容不动，光标夹进屏幕。
    let mut t = term(8, 5, &format!("main\x1b[?1049h\x1b[H{FIVE}"));
    t.resize(8, 3);
    assert_eq!(lines(&t), ["one", "two", "three"]);
    assert_eq!(t.cursor(), (4, 2));
    // 主屏在后面照自己的规则保住（保存的）光标行，回去时还在。
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(lines(&t), ["main", "", ""]);
    assert_eq!(t.cursor(), (4, 0));
}

#[test]
fn the_main_screen_behind_the_alternate_screen_keeps_its_cursor_row() {
    let mut t = term(8, 5, &format!("{FIVE}\x1b[?1049hfull screen app"));
    t.resize(8, 3);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(lines(&t), ["three", "four", "five"]);
    assert_eq!(t.cursor(), (4, 2));
}

#[test]
fn the_scroll_region_goes_back_to_the_whole_screen() {
    let mut t = term(8, 5, "\x1b[2;3r\x1b[?6h");
    t.resize(8, 4);
    // 整屏滚动：在最后一行换行，第一行滚走。
    feed(&mut t, "\x1b[?6l\x1b[1;1Htop\x1b[4;1H\nx");
    assert_eq!(lines(&t), ["", "", "", "x"]);
    // 原点模式还开着的话，原点就是屏幕的左上角。
    let mut t = term(8, 5, "\x1b[2;3r\x1b[?6h");
    t.resize(8, 4);
    feed(&mut t, "\x1b[1;1Hx");
    assert_eq!(lines(&t)[0], "x");
}

#[test]
fn pending_wrap_is_reconsidered_at_the_new_width() {
    // 写满最后一列（待换行），然后变宽：光标落在那个字的后面，接着写不会盖住它。
    let mut t = term(4, 2, "abcd");
    t.resize(8, 2);
    feed(&mut t, "e");
    assert_eq!(lines(&t), ["abcde", ""]);
    // 变窄到正好还是最后一列：仍然待换行。
    let mut t = term(4, 2, "abcd");
    t.resize(4, 3);
    feed(&mut t, "e");
    assert_eq!(lines(&t), ["abcd", "e", ""]);
    // 变窄：写满的那一段重新折，光标仍在最后那个字后面，接着写换到下一行。
    let mut t = term(6, 2, "abcdef");
    t.resize(3, 2);
    feed(&mut t, "Z");
    assert_eq!(lines(&t), ["def", "Z"]);
}

#[test]
fn wide_characters_cut_by_the_edge_leave_no_half() {
    let mut t = term(6, 3, "ab中文");
    t.resize(5, 3);
    assert_eq!(lines(&t), ["ab中", "文", ""]);
    t.resize(3, 3);
    // 「中」放不下第 3 列：整个挪到下一行，那一格空着，不切开。
    assert_eq!(lines(&t), ["ab", "中", "文"]);
    t.resize(6, 3);
    assert_eq!(lines(&t), ["ab中文", "", ""]);
    t.resize(3, 1);
    feed(&mut t, "\x1b[1;1H\x1b[6n");
    assert_eq!(t.take_replies(), b"\x1b[1;1R");
}

#[test]
fn saved_cursors_land_inside_the_new_screen() {
    let mut t = term(10, 6, "\x1b[6;10H\x1b7\x1b[1;1H");
    t.resize(4, 3);
    feed(&mut t, "\x1b8\x1b[6n");
    assert_eq!(t.take_replies(), b"\x1b[3;4R");
}

#[test]
fn repeated_resizes_settle() {
    let mut t = term(8, 5, FIVE);
    for (c, r) in [(3, 2), (20, 9), (1, 1), (8, 5), (8, 5)] {
        t.resize(c, r);
        assert_eq!(t.size(), (c, r));
        let (x, y) = t.cursor();
        assert!(x < c && y < r);
    }
    feed(&mut t, "\x1b[2J\x1b[Hok");
    assert_eq!(lines(&t)[0], "ok");
    // 尺寸没变的 resize 不动任何东西（包括待换行与滚动区域以外的状态）。
    let mut t = term(4, 2, "abcd");
    t.resize(4, 2);
    feed(&mut t, "e");
    assert_eq!(lines(&t), ["abcd", "e"]);
}

#[test]
fn program_tab_stops_survive_a_narrow_moment() {
    // 窗口拖窄再拖回来，程序设的制表位还在（xterm 的制表位不随宽度截断）。
    let mut t = term(20, 2, "\x1b[3g\x1b[1;4H\x1bH\x1b[1;15H\x1bH");
    t.resize(2, 2);
    t.resize(20, 2);
    feed(&mut t, "\r\t\x1b[6n");
    assert_eq!(t.take_replies(), b"\x1b[1;4R");
    feed(&mut t, "\t\x1b[6n");
    assert_eq!(t.take_replies(), b"\x1b[1;15R");
}

#[test]
fn the_saved_cursor_moves_up_with_the_rows_that_make_room() {
    // 光标在第 3 行时保存，写到第 5 行，然后变矮到 2 行：让出 3 行，保存的位置也跟着上去（夹在屏幕顶）。
    let mut t = term(5, 5, "1\r\n2\r\n3\x1b7\r\n4\r\n5");
    t.resize(5, 2);
    assert_eq!(lines(&t), ["4", "5"]);
    feed(&mut t, "\x1b8X");
    assert_eq!(lines(&t), ["4X", "5"]);
    // 让出的行不多时，保存的位置仍然指着原来那一行。
    let mut t = term(5, 5, "1\r\n2\r\n3\x1b7\r\n4\r\n5");
    t.resize(5, 4);
    feed(&mut t, "\x1b8X");
    assert_eq!(lines(&t), ["2", "3X", "4", "5"]);
}

#[test]
fn saved_cursors_are_clamped_so_a_later_resize_cannot_panic() {
    // 终审 C2：主屏变矮时保存的光标没夹进屏幕，切到备用屏（`?47`）再变矮就拿它当行号越界。
    let mut t = Terminal::new(10, 6);
    t.feed(b"\x1b[6;1H\x1b7\x1b[1;1H", &mut Vec::new());
    t.resize(10, 4);
    t.feed(b"\x1b[?47h", &mut Vec::new());
    t.resize(10, 1);
    t.feed(b"\x1b[?47l\x1b8x", &mut Vec::new());
    assert_eq!(t.cursor(), (1, 0));
}
