use term_core::keys::{Key, KeyEvent, Modifiers};
use term_core::{CellWidth, Color, MAX_COLS, MAX_ROWS, TermEngine, TermEvent, Terminal};

fn feed(t: &mut Terminal, s: &str) -> Vec<TermEvent> {
    let mut ev = Vec::new();
    t.feed(s.as_bytes(), &mut ev);
    ev
}

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    feed(&mut t, s);
    t
}

fn rows(t: &Terminal) -> Vec<String> {
    (0..t.size().1).map(|y| t.row_text(y)).collect()
}

/// 一行里每个 cell 的宽度：n = 窄，H = 宽字符头，T = 宽字符尾。
fn widths(t: &Terminal, y: u16) -> String {
    let mut row = Vec::new();
    t.snapshot_row(y, &mut row);
    row.iter()
        .map(|c| match c.width() {
            CellWidth::Narrow => 'n',
            CellWidth::WideHead => 'H',
            CellWidth::WideTail => 'T',
        })
        .collect()
}

const FIVE_LINES: &str = "1\r\n2\r\n3\r\n4\r\n5";

#[test]
fn prints_and_wraps() {
    let t = term(4, 3, "abcde");
    assert_eq!(t.row_text(0), "abcd");
    assert_eq!(t.row_text(1), "e");
    assert_eq!(t.cursor(), (1, 1));
}

#[test]
fn wrap_pending_does_not_add_blank_line() {
    let mut t = term(4, 3, "abcd");
    assert_eq!(t.cursor(), (3, 0));
    feed(&mut t, "\r\nx");
    assert_eq!(t.row_text(1), "x");
    assert_eq!(t.row_text(2), "");
}

#[test]
fn linefeed_at_bottom_scrolls() {
    let t = term(5, 2, "a\r\nb\r\nc");
    assert_eq!(rows(&t), ["b", "c"]);
}

#[test]
fn cursor_position_and_erase_line() {
    let t = term(10, 2, "hello\x1b[1;3H\x1b[K");
    assert_eq!(t.row_text(0), "he");
    assert_eq!(t.cursor(), (2, 0));
}

#[test]
fn erase_display_clears_everything() {
    let t = term(5, 2, "ab\r\ncd\x1b[2J");
    assert_eq!(rows(&t), ["", ""]);
}

#[test]
fn insert_and_delete_chars() {
    let mut t = term(6, 1, "abcd\x1b[1;2H\x1b[P");
    assert_eq!(t.row_text(0), "acd");
    feed(&mut t, "\x1b[2@");
    assert_eq!(t.row_text(0), "a  cd");
}

#[test]
fn insert_and_delete_lines() {
    let mut t = term(3, 5, FIVE_LINES);
    feed(&mut t, "\x1b[2;2H\x1b[L");
    assert_eq!(rows(&t), ["1", "", "2", "3", "4"]);
    assert_eq!(t.cursor(), (0, 1));
    feed(&mut t, "\x1b[2M");
    assert_eq!(rows(&t), ["1", "3", "4", "", ""]);
}

#[test]
fn insert_and_delete_lines_respect_scroll_region() {
    let mut t = term(3, 5, FIVE_LINES);
    feed(&mut t, "\x1b[2;4r\x1b[2;1H\x1b[L");
    assert_eq!(rows(&t), ["1", "", "2", "3", "5"]);
    feed(&mut t, "\x1b[9M");
    assert_eq!(rows(&t), ["1", "", "", "", "5"]);
    feed(&mut t, "\x1b[5;1H\x1b[L\x1b[M");
    assert_eq!(rows(&t), ["1", "", "", "", "5"]);
}

#[test]
fn scroll_up_and_down() {
    let mut t = term(3, 5, FIVE_LINES);
    feed(&mut t, "\x1b[S");
    assert_eq!(rows(&t), ["2", "3", "4", "5", ""]);
    assert_eq!(t.cursor(), (1, 4));
    feed(&mut t, "\x1b[2T");
    assert_eq!(rows(&t), ["", "", "2", "3", "4"]);
    feed(&mut t, "\x1b[2;4r\x1b[S");
    assert_eq!(rows(&t), ["", "2", "3", "", "4"]);
}

#[test]
fn scroll_region_limits_linefeed_and_reverse_index() {
    let mut t = term(3, 5, FIVE_LINES);
    feed(&mut t, "\x1b[2;4r\x1b[4;1H\n");
    assert_eq!(rows(&t), ["1", "3", "4", "", "5"]);
    feed(&mut t, "\x1b[2;1H\x1bM");
    assert_eq!(rows(&t), ["1", "", "3", "4", "5"]);
}

#[test]
fn sgr_colors_and_attributes() {
    let t = term(
        10,
        1,
        "\x1b[31;1mX\x1b[0m\x1b[38;5;200mY\x1b[48;2;1;2;3mZ\x1b[7mW",
    );
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).fg(), Color::Indexed(1));
    assert!(g.cell(0, 0).bold());
    assert_eq!(g.cell(1, 0).fg(), Color::Indexed(200));
    assert!(!g.cell(1, 0).bold());
    assert_eq!(g.cell(2, 0).bg(), Color::Rgb(1, 2, 3));
    assert!(g.cell(3, 0).inverse());
}

#[test]
fn bright_colors() {
    let t = term(4, 1, "\x1b[91;104mA");
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).fg(), Color::Indexed(9));
    assert_eq!(g.cell(0, 0).bg(), Color::Indexed(12));
}

#[test]
fn sgr_colon_forms() {
    let t = term(
        10,
        1,
        "\x1b[38:2::10:20:30mA\x1b[38:5:200mB\x1b[48:2:1:2:3mC",
    );
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).fg(), Color::Rgb(10, 20, 30));
    assert!(!g.cell(0, 0).inverse());
    assert_eq!(g.cell(1, 0).fg(), Color::Indexed(200));
    assert_eq!(g.cell(2, 0).bg(), Color::Rgb(1, 2, 3));
}

#[test]
fn sgr_unsupported_groups_are_never_reinterpreted() {
    for seq in [
        "\x1b[4:0m",
        "\x1b[4:1m",
        "\x1b[4:7m",
        "\x1b[58:2::255:0:7m",
        "\x1b[58:5:7m",
        "\x1b[58;5;7m",
        "\x1b[58;2;255;0;7m",
        "\x1b[59m",
        "\x1b[38;7m",
        "\x1b[38;5m",
        "\x1b[38;2;1;2m",
        "\x1b[38:9:1m",
    ] {
        let t = term(4, 1, &format!("\x1b[32m{seq}X"));
        let g = t.snapshot();
        let c = g.cell(0, 0);
        assert_eq!(c.fg(), Color::Indexed(2), "{seq:?}");
        assert_eq!(c.bg(), Color::Default, "{seq:?}");
        assert!(!c.bold() && !c.inverse(), "{seq:?}");
    }
    let t = term(4, 1, "\x1b[58;5;1;7;38;2;1;2;3;1mX");
    let g = t.snapshot();
    assert!(g.cell(0, 0).inverse() && g.cell(0, 0).bold());
    assert_eq!(g.cell(0, 0).fg(), Color::Rgb(1, 2, 3));
}

#[test]
fn device_status_report() {
    let mut t = term(10, 5, "\x1b[2;3H\x1b[6n\x1b[5n");
    assert_eq!(t.take_replies(), b"\x1b[2;3R\x1b[0n");
    assert!(t.take_replies().is_empty());
}

#[test]
fn device_attributes() {
    let mut t = term(10, 5, "\x1b[c\x1b[>c\x1b[1c\x1b[>1c");
    assert_eq!(t.take_replies(), b"\x1b[?62;6;21;22;28c\x1b[>1;277;0c");
}

#[test]
fn replies_are_bounded() {
    let mut t = Terminal::new(10, 5);
    feed(&mut t, &"\x1b[6n".repeat(10_000));
    let replies = t.take_replies();
    assert_eq!(replies.len(), 4092);
    assert!(replies.ends_with(b"\x1b[1;1R"));
    feed(&mut t, "\x1b[5n");
    assert_eq!(t.take_replies(), b"\x1b[0n");
}

#[test]
fn wide_char_at_line_end_wraps() {
    let t = term(3, 2, "ab中");
    assert_eq!(rows(&t), ["ab", "中"]);
    assert_eq!(widths(&t, 1), "HTn");
    assert_eq!(t.snapshot().cell(1, 1).text(), "");
}

#[test]
fn overwriting_half_of_a_wide_char_leaves_no_orphan() {
    let t = term(4, 1, "中\x1b[1;2Ha");
    assert_eq!(widths(&t, 0), "nnnn");
    assert_eq!(t.row_text(0), " a");
    let t = term(4, 1, "中\x1b[1;1Ha");
    assert_eq!(widths(&t, 0), "nnnn");
    assert_eq!(t.row_text(0), "a");
    let t = term(6, 1, "中中\x1b[1;2H\x1b[K");
    assert_eq!(widths(&t, 0), "nnnnnn");
    let t = term(4, 1, "ab中\x1b[1;1H\x1b[@");
    assert_eq!(widths(&t, 0), "nnnn");
    assert_eq!(t.row_text(0), " ab");
    let t = term(6, 1, "中b\x1b[1;1H\x1b[P");
    assert_eq!(widths(&t, 0), "nnnnnn");
    assert_eq!(t.row_text(0), " b");
}

#[test]
fn resize_moves_a_wide_char_that_no_longer_fits() {
    // 重排（S6b）：放不下的宽字符整个挪到下一行，不切成半个、也不丢。
    let mut t = term(3, 2, "a中");
    t.resize(2, 2);
    assert_eq!(
        (widths(&t, 0), widths(&t, 1)),
        ("nn".to_string(), "HT".to_string())
    );
    assert_eq!(
        (t.row_text(0), t.row_text(1)),
        ("a".to_string(), "中".to_string())
    );
}

#[test]
fn zero_width_code_points_join_the_previous_cell() {
    let t = term(6, 2, "e\u{301}x\u{FE0F}");
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).text(), "e\u{301}");
    assert_eq!(g.cell(1, 0).text(), "x\u{FE0F}");
    assert_eq!(g.cell(1, 0).width(), CellWidth::Narrow);
    assert_eq!(g.cell(2, 0).text(), " ");
    assert_eq!(t.cursor(), (2, 0));

    // 行首没有前一个 cell：丢弃。
    let t = term(6, 2, "\u{301}a");
    assert_eq!(t.snapshot().cell(0, 0).text(), "a");

    // 待折行时并入最后一列的 cell，不触发折行。
    let t = term(2, 2, "ab\u{301}");
    assert_eq!(t.snapshot().cell(1, 0).text(), "b\u{301}");
    assert_eq!(t.cursor(), (1, 0));
    assert_eq!(t.row_text(1), "");
}

#[test]
fn zwj_sequence_keeps_one_cell_per_emoji() {
    // wcwidth 兼容：ZWJ 留在左边 cell 的文本里，后面的 emoji 仍按自己的宽度另占两格。
    let t = term(10, 1, "👨\u{200D}👩\u{200D}👧x");
    let g = t.snapshot();
    assert_eq!(widths(&t, 0), "HTHTHTnnnn");
    assert_eq!(g.cell(0, 0).text(), "👨\u{200D}");
    assert_eq!(g.cell(2, 0).text(), "👩\u{200D}");
    assert_eq!(g.cell(4, 0).text(), "👧");
    assert_eq!(g.cell(6, 0).text(), "x");
    assert_eq!(t.cursor(), (7, 0));
}

#[test]
fn cluster_length_is_capped() {
    let t = term(4, 1, &format!("a{}b", "\u{301}".repeat(40)));
    let g = t.snapshot();
    assert_eq!(g.cell(0, 0).text(), format!("a{}", "\u{301}".repeat(15)));
    assert_eq!(g.cell(1, 0).text(), "b");
}

#[test]
fn title_and_bell_events() {
    let mut t = Terminal::new(10, 2);
    let ev = feed(&mut t, "\x1b]2;hello\x07\x07");
    assert_eq!(ev, vec![TermEvent::Title("hello".into()), TermEvent::Bell]);
}

#[test]
fn title_control_characters_are_stripped() {
    let mut t = Terminal::new(10, 2);
    let ev = feed(&mut t, "\x1b]0;a\nb\x01\x7fc\u{9b}d\x07");
    assert_eq!(ev, vec![TermEvent::Title("abcd".into())]);
}

#[test]
fn bells_and_titles_are_coalesced_per_feed() {
    let mut t = Terminal::new(10, 2);
    let ev = feed(&mut t, &"\x07".repeat(1000));
    assert_eq!(ev, vec![TermEvent::Bell]);
    let ev = feed(&mut t, "\x1b]2;a\x07\x07\x1b]2;b\x07\x07");
    assert_eq!(ev, vec![TermEvent::Bell, TermEvent::Title("b".into())]);
}

#[test]
fn shrinking_keeps_cursor_row_visible() {
    let mut t = term(5, 3, "1\r\n2\r\n3");
    t.resize(5, 2);
    assert_eq!(rows(&t), ["2", "3"]);
    assert_eq!(t.cursor(), (1, 1));
}

#[test]
fn size_is_clamped() {
    let mut t = Terminal::new(0, 0);
    assert_eq!(t.size(), (1, 1));
    feed(
        &mut t,
        "中a\t\x1b[5;5H\x1b[2J\x1b[@\x1b[P\x1b[L\x1b[M\x1bM\n",
    );
    assert_eq!(t.cursor(), (0, 0));
    t.resize(u16::MAX, u16::MAX);
    assert_eq!(t.size(), (MAX_COLS, MAX_ROWS));
    feed(&mut t, "\x1b[1;65535H\t");
    assert_eq!(t.cursor(), (MAX_COLS - 1, 0));
    t.resize(80, 0);
    assert_eq!(t.size(), (80, 1));
}

#[test]
fn delta_reports_dirty_rows_once() {
    let mut t = Terminal::new(5, 3);
    let _ = t.take_delta();
    feed(&mut t, "\x1b[2;1Hx");
    let d = t.take_delta().expect("delta");
    assert!(d.dirty_rows.contains(&1));
    assert_eq!(d.cursor, Some((1, 1)));
    assert!(t.take_delta().is_none());
}

#[test]
fn snapshot_row_matches_snapshot() {
    let t = term(4, 3, "ab\r\n中\x1b[31mc");
    let g = t.snapshot();
    let mut row = Vec::new();
    for y in 0..3 {
        t.snapshot_row(y, &mut row);
        assert_eq!(row, g.cells[y as usize * 4..(y as usize + 1) * 4]);
    }
    t.snapshot_row(3, &mut row);
    assert!(row.is_empty());
}

#[test]
fn modes_affect_encoding() {
    let mut t = Terminal::new(5, 2);
    let up = KeyEvent::new(Key::Up, Modifiers::default());
    assert_eq!(t.encode_key(&up), b"\x1b[A");
    feed(&mut t, "\x1b[?1h\x1b[?2004h");
    assert_eq!(t.encode_key(&up), b"\x1bOA");
    assert_eq!(t.encode_paste("x"), b"\x1b[200~x\x1b[201~");
    feed(&mut t, "\x1b[?2004l");
    assert_eq!(t.encode_paste("x"), b"x");
}

#[test]
fn hidden_cursor_is_none_in_snapshot() {
    let t = term(5, 2, "\x1b[?25l");
    assert_eq!(t.snapshot().cursor, None);
}

#[test]
fn save_restore_cursor_and_reverse_index() {
    let mut t = term(5, 3, "\x1b[2;2H\x1b7\x1b[3;4H\x1b8");
    assert_eq!(t.cursor(), (1, 1));
    feed(&mut t, "\x1b[1;1Htop\x1bM");
    assert_eq!(rows(&t), ["", "top", ""]);
}

#[test]
fn reverse_index_clears_wrap_pending() {
    let t = term(4, 3, "abcd\x1bMX");
    assert_eq!(rows(&t), ["   X", "abcd", ""]);
}

#[test]
fn save_restore_cursor_keeps_wrap_pending() {
    let t = term(4, 3, "abcd\x1b7\x1b[2;1He\x1b8X");
    assert_eq!(rows(&t), ["abcd", "X", ""]);
    assert_eq!(t.cursor(), (1, 1));
}

/// 全局内存预算（daemon）：把一个 pane 的历史砍到给定字节数以下，从最旧的一端整块丢；新内容照常进来。
#[test]
fn scrollback_can_be_trimmed_to_a_budget() {
    let mut t = Terminal::with_scrollback(80, 24, 8 << 20);
    let text: String = (0..20_000)
        .map(|i| format!("line {i} with some text to fill it up\r\n"))
        .collect();
    t.feed(text.as_bytes(), &mut Vec::new());
    let before = t.scrollback();
    assert!(before.bytes > 256 * 1024, "{before:?}");
    t.trim_scrollback(before.bytes / 4);
    let after = t.scrollback();
    assert!(after.bytes <= before.bytes / 4, "{after:?}");
    assert!(after.rows < before.rows && after.rows > 0);
    assert_eq!(after.limit, before.limit, "the per-pane limit stays");
    t.feed(b"more\r\n", &mut Vec::new());
    assert!(t.scrollback().rows >= after.rows);
}
