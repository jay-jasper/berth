//! 书签跟着行走（过滤与书签规格 3.3）。
use term_core::{TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

/// 绝对行号 `at` 那一行的文字。
fn line(t: &Terminal, at: u64) -> String {
    let r = t.history_range();
    let cells = match at.checked_sub(r.end) {
        None => t.history_row((at - r.first) as usize).unwrap().cells,
        Some(y) => {
            let mut out = Vec::new();
            t.snapshot_row(y as u16, &mut out);
            out
        }
    };
    let text: String = cells.iter().map(|c| c.text()).collect();
    text.trim_end().to_string()
}

fn marked(t: &Terminal) -> Vec<String> {
    t.bookmarks().into_iter().map(|at| line(t, at)).collect()
}

fn mark(t: &mut Terminal, what: &str) {
    let r = t.history_range();
    let last = r.end + u64::from(t.size().1);
    let at = (r.first..last).find(|at| line(t, *at).starts_with(what));
    assert_eq!(t.toggle_bookmark(at.unwrap()), Some(true));
}

#[test]
fn bookmarks_stay_on_their_lines() {
    let mut t = Terminal::new(20, 6);
    for i in 0..50 {
        feed(&mut t, &format!("row {i} {}\r\n", "x".repeat(i % 30)));
    }
    mark(&mut t, "row 3 ");
    mark(&mut t, "row 20 ");
    mark(&mut t, "row 49 ");
    let heads = |t: &Terminal| -> Vec<String> {
        let words = |l: String| l.split(' ').take(2).collect::<Vec<_>>().join(" ");
        marked(t).into_iter().map(words).collect()
    };
    let want = ["row 3", "row 20", "row 49"];
    assert_eq!(heads(&t), want);
    // 滚走、改宽度（折行重排）、改高度（从历史里取回来再放回去）。
    feed(&mut t, &"more\r\n".repeat(20));
    assert_eq!(heads(&t), want);
    for (cols, rows) in [(9, 6), (40, 6), (13, 30), (20, 2), (20, 6)] {
        t.resize(cols, rows);
        assert_eq!(heads(&t), want, "{cols}x{rows}");
    }
    // 再按一次去掉。
    let second = t.bookmarks()[1];
    assert_eq!(t.toggle_bookmark(second), Some(false));
    assert_eq!(heads(&t), ["row 3", "row 49"]);
    // 备用屏里没有；回来还在。
    feed(&mut t, "\x1b[?1049h");
    assert!(t.bookmarks().is_empty());
    assert_eq!(t.toggle_bookmark(second), None);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(t.bookmarks().len(), 2);
    // 清空历史、清屏：跟着没。
    feed(&mut t, "\x1b[3J");
    assert!(t.bookmarks().is_empty());
    feed(&mut t, "here\r\n");
    mark(&mut t, "here");
    feed(&mut t, "\x1b[2J");
    assert!(t.bookmarks().is_empty());
}

#[test]
fn a_folded_line_has_one_bookmark() {
    let mut t = Terminal::new(10, 4);
    feed(&mut t, &format!("start{}\r\n", "y".repeat(40)));
    let first = t.history_range().first;
    // 点在中间一行：记在开头那行，再点哪一段都是去掉。
    assert_eq!(t.toggle_bookmark(first + 2), Some(true));
    assert_eq!(t.bookmarks(), [first]);
    assert_eq!(t.toggle_bookmark(first + 3), Some(false));
    assert!(t.bookmarks().is_empty());
    assert_eq!(t.toggle_bookmark(9999), None);
}

#[test]
fn evicted_lines_take_their_bookmarks_along() {
    let mut t = Terminal::with_scrollback(40, 4, 256 << 10);
    feed(&mut t, "first\r\n");
    mark(&mut t, "first");
    for i in 0..20_000 {
        feed(&mut t, &format!("line {i} with some text\r\n"));
    }
    assert!(t.history_range().first > 0);
    assert!(t.bookmarks().is_empty());
    // 有上限。
    let r = t.history_range();
    let marked = (r.first..r.end).filter(|at| t.toggle_bookmark(*at).is_some());
    assert_eq!(marked.count(), 1000);
}
