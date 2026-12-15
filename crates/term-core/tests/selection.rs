//! 选区的文本（S5a 计划 2）。

use term_core::selection::{Span, snap};
use term_core::{RenderCell, TermEngine, Terminal};

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    t.feed(s.as_bytes(), &mut Vec::new());
    t
}

fn text(t: &Terminal, start: (u64, u16), end: (u64, u16), block: bool) -> String {
    let (s, cut) = t.selection_text(Span { start, end, block }, 1 << 20);
    assert!(!cut);
    s
}

#[test]
fn lines_are_joined_where_they_wrapped() {
    // 10 列："abcdefghijKLM" 折成两行；然后是真的换行。
    let t = term(10, 5, "abcdefghijKLM  \r\nnext");
    assert_eq!(text(&t, (0, 0), (2, 10), false), "abcdefghijKLM\nnext");
    assert_eq!(text(&t, (0, 8), (1, 2), false), "ijKL");
    // 行中间停下：选到的空格留着；停在内容后面：不留。
    let t = term(20, 2, "a b  c   ");
    assert_eq!(text(&t, (0, 0), (0, 5), false), "a b  ");
    assert_eq!(text(&t, (0, 0), (0, 9), false), "a b  c");
    // 空行照样是一行。
    let t = term(20, 4, "a\r\n\r\nb");
    assert_eq!(text(&t, (0, 0), (2, 20), false), "a\n\nb");
}

#[test]
fn wide_characters_are_taken_whole_and_leave_no_hole() {
    let t = term(6, 3, "a中b");
    for (from, to) in [(1, 2), (2, 3), (1, 3)] {
        assert_eq!(text(&t, (0, from), (0, to), false), "中", "{from}..{to}");
    }
    // 最后一格放不下「文」，空着折到下一行。
    let t = term(5, 3, "ab中c文d");
    assert_eq!(text(&t, (0, 0), (1, 5), false), "ab中c文d");
    let t = term(6, 3, "ab中c文d");
    assert_eq!(text(&t, (0, 0), (1, 5), false), "ab中c文d");
}

#[test]
fn blocks_take_the_same_columns_of_every_row() {
    let t = term(10, 3, "abcdef\r\ngh\r\nijklmn");
    assert_eq!(text(&t, (0, 1), (2, 4), true), "bcd\nh\njkl");
    // 左右两边反着给也一样。
    assert_eq!(text(&t, (0, 4), (2, 1), true), "bcd\nh\njkl");
}

#[test]
fn rewritten_lines_are_not_glued_to_the_next_one() {
    // 折过行的行被擦到行尾、重写成短的：不再接着下一行。
    let t = term(5, 3, "abcdefg\x1b[1;1Hxy\x1b[K");
    assert_eq!(text(&t, (0, 0), (1, 5), false), "xy\nfg");
}

#[test]
fn history_and_screen_are_one_text_and_the_size_is_capped() {
    let lines: String = (0..50).map(|i| format!("line {i}\r\n")).collect();
    let t = term(20, 5, &lines);
    let end = t.history_range().end;
    assert_eq!(end, 46);
    let got = text(&t, (44, 0), (47, 20), false);
    assert_eq!(got, "line 44\nline 45\nline 46\nline 47");
    // 越界、反了、空的都不崩。
    assert_eq!(text(&t, (49, 0), (u64::MAX, u16::MAX), false), "line 49\n");
    assert_eq!(text(&t, (u64::MAX, 0), (0, 0), false), "");
    let all = Span {
        start: (0, 0),
        end: (60, 0),
        block: false,
    };
    let (s, cut) = t.selection_text(all, 10);
    assert_eq!((s.as_str(), cut), ("line 0\nlin", true));
    let t = term(4, 1, "中文");
    let (s, cut) = t.selection_text(all, 4);
    assert_eq!((s.as_str(), cut), ("中", true));
}

#[test]
fn snapping_stays_inside_the_row() {
    let cells = |s: &str| -> Vec<RenderCell> { term(4, 1, s).snapshot().cells };
    assert_eq!(snap(&cells("中文"), 1..2), 0..2);
    assert_eq!(snap(&cells("中文"), 1..3), 0..4);
    assert_eq!(snap(&cells("中文"), 2..2), 2..2);
    assert_eq!(snap(&cells("ab"), 0..99), 0..4);
    assert_eq!(snap(&[], 0..3), 0..0);
}

#[test]
fn real_spaces_at_a_wrap_are_kept() {
    // 最后一格是真的空格，下一行以宽字符开头；空格多到整行尾都是，也一样。
    let t = term(6, 4, "hello 中文");
    assert_eq!(text(&t, (0, 0), (1, 6), false), "hello 中文");
    let t = term(6, 4, "ab    cd");
    assert_eq!(text(&t, (0, 0), (1, 6), false), "ab    cd");
    // 同样的内容滚进历史（行尾的空白没有存）也一样。
    for (cols, s) in [
        (6, "hello 中文"),
        (6, "ab    cd"),
        (6, "ab中c文d"),
        (5, "a中文b"),
    ] {
        let t = term(cols, 2, &format!("{s}\r\n\r\n\r\n\r\n"));
        assert!(t.history_range().end >= 2);
        assert_eq!(text(&t, (0, 0), (1, cols), false), s, "{s}");
    }
}
