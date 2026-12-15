//! 滚动历史（S4a 规格 6.9）：主屏滚出顶部的行留下来，按字节数封顶，能导出。
//! 窗口里翻看历史在 S5；这里只管存、取、上限。

use term_core::{Color, MarkKind, TermEngine, Terminal, Underline};

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    t.feed(s.as_bytes(), &mut Vec::new());
    t
}

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

/// 历史里的每一行文字（最旧的在前），去掉行尾空白。
fn history(t: &Terminal) -> Vec<String> {
    (0..t.scrollback().rows)
        .map(|i| {
            let row = t.history_row(i).unwrap();
            row.cells
                .iter()
                .map(|c| c.text())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

fn screen(t: &Terminal) -> Vec<String> {
    let (_, rows) = t.size();
    (0..rows)
        .map(|y| t.row_text(y).trim_end().to_string())
        .collect()
}

/// `n` 行 `line 1` … `line n`，每行后面换行（最后一行也换）。
fn lines(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\r\n")).collect()
}

#[test]
fn rows_scrolled_off_the_top_are_kept() {
    let t = term(10, 3, &lines(5));
    assert_eq!(history(&t), ["line 1", "line 2", "line 3"]);
    assert_eq!(screen(&t), ["line 4", "line 5", ""]);
    // 没滚过就没有历史。
    assert_eq!(term(10, 3, "a\r\nb").scrollback().rows, 0);
    // SU（`CSI S`）滚出去的也算。
    assert_eq!(history(&term(10, 3, "a\r\nb\r\nc\x1b[2S")), ["a", "b"]);
}

#[test]
fn only_scrolling_the_top_of_the_main_screen_makes_history() {
    // 滚动区域不从第一行开始：区域里滚走的行不进历史（那不是「滚出屏幕」）。
    let t = term(10, 4, &format!("top\r\n\x1b[2;4r\x1b[2;1H{}", lines(6)));
    assert_eq!(t.scrollback().rows, 0);
    assert_eq!(screen(&t)[0], "top");
    // 区域从第一行开始、不到底：滚走的进历史（xterm 也是看上边距）。
    let t = term(10, 4, &format!("\x1b[1;2r{}", lines(3)));
    assert_eq!(history(&t), ["line 1", "line 2"]);
    // 备用屏不产生历史。
    let t = term(10, 3, &format!("\x1b[?1049h{}", lines(9)));
    assert_eq!(t.scrollback().rows, 0);
    // 删除行、反向滚动、清屏都不是滚出屏幕。
    let t = term(
        10,
        3,
        "a\r\nb\r\nc\x1b[1;1H\x1b[2M\x1b[2J\x1b[3;1H\x1bM\x1b[T",
    );
    assert_eq!(t.scrollback().rows, 0);
}

#[test]
fn history_keeps_attributes_wide_characters_and_links() {
    let t = term(
        12,
        2,
        "\x1b[1;31;4:3;58:5:9mA\x1b[0m中\x1b]8;;http://x/\x1b\\L\x1b]8;;\x1b\\e\u{301}\r\n\r\n\r\n",
    );
    let row = t.history_row(0).unwrap();
    let cells = &row.cells;
    assert_eq!(cells.len(), 12);
    assert!(cells[0].bold());
    assert_eq!(cells[0].fg(), Color::Indexed(1));
    assert_eq!(cells[0].underline(), Underline::Curly);
    assert_eq!(cells[0].underline_color(), Color::Indexed(9));
    assert_eq!((cells[1].text(), cells[2].text()), ("中", ""));
    assert_eq!(cells[1].width(), term_core::CellWidth::WideHead);
    assert_eq!(cells[2].width(), term_core::CellWidth::WideTail);
    assert_eq!(t.link(cells[3].link()).unwrap().uri, "http://x/");
    assert_eq!(cells[4].text(), "e\u{301}");
    assert!(!cells[4].bold());
    // 行尾补成整行的空白。
    assert_eq!(cells[11].text(), " ");
    // 越界的行号没有。
    assert!(t.history_row(99).is_none());
}

#[test]
fn history_is_capped_by_bytes_and_drops_the_oldest() {
    // 上限 4 KiB：写一千行，留下最新的那些，总量不超上限。
    let mut t = Terminal::with_scrollback(20, 3, 4096);
    feed(&mut t, &lines(1000));
    let stats = t.scrollback();
    assert_eq!(stats.limit, 4096);
    assert!(stats.bytes <= 4096, "{}", stats.bytes);
    assert!(stats.rows > 10 && stats.rows < 1000, "{}", stats.rows);
    let h = history(&t);
    assert_eq!(h.last().unwrap(), "line 998");
    assert_eq!(h[0], format!("line {}", 998 - h.len() + 1));
    // 上限为 0：不留历史。
    let mut t = Terminal::with_scrollback(20, 3, 0);
    feed(&mut t, &lines(50));
    assert_eq!(t.scrollback().rows, 0);
    assert_eq!(t.scrollback().bytes, 0);
    // 默认上限是 16 MiB；短行很省——一万行远远用不完。
    let mut t = Terminal::new(80, 24);
    feed(&mut t, &lines(10_000));
    let stats = t.scrollback();
    assert_eq!(stats.limit, 16 * 1024 * 1024);
    assert_eq!(stats.rows, 10_000 - 23);
    assert!(stats.bytes < 2 * 1024 * 1024, "{}", stats.bytes);
}

#[test]
fn a_single_huge_row_cannot_blow_the_cap() {
    // 每格都换一种颜色的宽行（最费地方的行）：仍然守住上限。
    let mut t = Terminal::with_scrollback(1000, 2, 16 * 1024);
    let mut s = String::new();
    for _ in 0..20 {
        for x in 0..1000 {
            s.push_str(&format!("\x1b[38;2;{};{};{}mx", x % 256, x / 4, 7));
        }
        s.push_str("\r\n");
    }
    feed(&mut t, &s);
    assert!(
        t.scrollback().bytes <= 16 * 1024,
        "{}",
        t.scrollback().bytes
    );
}

#[test]
fn erase_scrollback() {
    // ED 3 清历史，不碰屏幕。
    let mut t = term(10, 3, &lines(6));
    assert!(t.scrollback().rows > 0);
    feed(&mut t, "\x1b[3J");
    assert_eq!(t.scrollback().rows, 0);
    assert_eq!(t.scrollback().bytes, 0);
    assert_eq!(screen(&t), ["line 5", "line 6", ""]);
    // 全复位也清；软复位不清。
    let mut t = term(10, 3, &lines(6));
    feed(&mut t, "\x1b[!p");
    assert!(t.scrollback().rows > 0);
    feed(&mut t, "\x1bc");
    assert_eq!(t.scrollback().rows, 0);
}

#[test]
fn shrinking_moves_rows_into_history_and_growing_brings_them_back() {
    let mut t = term(10, 5, "1\r\n2\r\n3\r\n4\r\n5");
    t.resize(10, 2);
    assert_eq!(history(&t), ["1", "2", "3"]);
    assert_eq!(screen(&t), ["4", "5"]);
    assert_eq!(t.cursor(), (1, 1));
    // 变高：历史里最近的行回到屏幕顶上，光标跟着下移。
    t.resize(10, 4);
    assert_eq!(history(&t), ["1"]);
    assert_eq!(screen(&t), ["2", "3", "4", "5"]);
    assert_eq!(t.cursor(), (1, 3));
    // 再高：历史取完了，底下补空行。
    t.resize(10, 7);
    assert_eq!(t.scrollback().rows, 0);
    assert_eq!(screen(&t), ["1", "2", "3", "4", "5", "", ""]);
    assert_eq!(t.cursor(), (1, 4));
    // 光标不在底部时变矮：从底下切，不进历史。
    let mut t = term(10, 5, "1\r\n2\r\n3\r\n4\r\n5\x1b[1;1H");
    t.resize(10, 2);
    assert_eq!(t.scrollback().rows, 0);
    assert_eq!(screen(&t), ["1", "2"]);
}

#[test]
fn resizing_on_the_alternate_screen_leaves_history_to_the_main_screen() {
    // 在备用屏时变矮：后面的主屏让出的行照样进历史；备用屏自己的内容不进。
    let mut t = term(
        10,
        5,
        "1\r\n2\r\n3\r\n4\r\n5\x1b[?1049hALT\r\nALT2\r\nALT3\r\nALT4\r\nALT5",
    );
    t.resize(10, 2);
    assert_eq!(history(&t), ["1", "2", "3"]);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(screen(&t), ["4", "5"]);
    // 在备用屏时变高：历史回到后面的主屏。
    feed(&mut t, "\x1b[?1049h");
    t.resize(10, 4);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(screen(&t), ["2", "3", "4", "5"]);
    assert_eq!(history(&t), ["1"]);
}

#[test]
fn width_changes_do_not_corrupt_history() {
    // 历史行按当时的宽度存；取的时候按现在的宽度给（短了补空、长了截断，不重排）。
    let mut t = term(10, 2, "abcdefghij\r\nx\r\ny\r\n");
    t.resize(4, 2);
    assert_eq!(t.history_row(0).unwrap().cells.len(), 4);
    assert_eq!(history(&t)[0], "abcd");
    t.resize(20, 2);
    assert_eq!(t.history_row(0).unwrap().cells.len(), 20);
    assert_eq!(history(&t)[0], "abcdefghij");
    // 截断切在宽字符中间：整个去掉，不留半个。
    let mut t = term(10, 2, "ab中\r\n\r\n\r\n");
    t.resize(3, 2);
    assert_eq!(history(&t)[0], "ab");
}

#[test]
fn rows_remember_soft_wraps_and_shell_marks() {
    // 写满折到下一行的行带「软换行」标记；自己换行的不带。
    let t = term(5, 2, "abcdefgh\r\nxy\r\n\r\n\r\n");
    assert!(t.history_row(0).unwrap().wrapped);
    assert!(!t.history_row(1).unwrap().wrapped);
    assert!(!t.history_row(2).unwrap().wrapped);
    // OSC 133 的标记记在当时光标所在的行上，跟着行走。
    let t = term(
        20,
        2,
        "\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07\r\n\r\n",
    );
    // 提示符那一行同时有「提示符开始」与「命令开始」。
    let marks = |i: usize| t.history_row(i).unwrap().marks;
    assert!(marks(0).contains(MarkKind::PromptStart) && marks(0).contains(MarkKind::CommandStart));
    assert!(!marks(0).contains(MarkKind::OutputStart));
    assert!(marks(1).contains(MarkKind::OutputStart) && !marks(1).contains(MarkKind::PromptStart));
    assert!(marks(2).contains(MarkKind::CommandEnd));
    // 没有标记的行是空集。
    assert!(
        term(5, 2, "a\r\n\r\n\r\n")
            .history_row(0)
            .unwrap()
            .marks
            .is_empty()
    );
}

#[test]
fn links_in_history_are_not_reclaimed() {
    // 链接滚进了历史：表满回收时不能把它收走。
    let mut t = Terminal::new(20, 2);
    feed(
        &mut t,
        "\x1b]8;;http://keep/\x1b\\k\x1b]8;;\x1b\\\r\n\r\n\r\n",
    );
    for i in 0..10_000 {
        feed(
            &mut t,
            &format!("\x1b]8;;http://tmp/{i}\x1b\\\x1b]8;;\x1b\\"),
        );
    }
    let row = t.history_row(0).unwrap();
    assert_eq!(t.link(row.cells[0].link()).unwrap().uri, "http://keep/");
}
