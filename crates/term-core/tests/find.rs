//! 在屏幕与历史里找（S5c 计划 3）。

use term_core::find::{Hit, Needle};
use term_core::selection::Span;
use term_core::{TermEngine, Terminal};

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    t.feed(s.as_bytes(), &mut Vec::new());
    t
}

fn all(t: &Terminal, what: &str, case: bool) -> Vec<Hit> {
    let Some(needle) = Needle::new(what, case) else {
        return Vec::new();
    };
    let (mut hits, mut end) = (Vec::new(), u64::MAX);
    loop {
        let (some, from) = t.find(&needle, 0, end, 7);
        assert!(from < end, "must make progress");
        hits.extend(some);
        if from <= t.history_range().first {
            break;
        }
        end = from;
    }
    hits.sort();
    hits
}

fn text(t: &Terminal, (start, end): Hit) -> String {
    let block = false;
    t.selection_text(Span { start, end, block }, 1 << 20).0
}

#[test]
fn hits_point_at_the_text() {
    let t = term(12, 3, "err: 中文 Err\r\nx\r\n错误 é 错误\r\nÉ\r\nend\r\n");
    assert_eq!(all(&t, "err", false).len(), 2);
    assert_eq!(all(&t, "Err", true).len(), 1);
    assert_eq!(all(&t, "中文", false), [((0, 5), (0, 9))]);
    assert_eq!(all(&t, "文", false), [((0, 7), (0, 9))]);
    assert_eq!(all(&t, "é", false).len(), 2, "folds beyond ASCII");
    assert_eq!(all(&t, "É", true).len(), 1);
    assert_eq!(all(&t, "没有", false), []);
    assert!(Needle::new("", false).is_none());
}

#[test]
fn wrapped_lines_are_joined() {
    // 宽字符放不下的空格不算；折行处真有空格的算。
    let t = term(5, 2, "ab中中cd\r\nabcd efg\r\n1234 567\r\nz\r\n");
    for what in ["中中", "中cd", "d ef", "4 5", "4 567"] {
        let hits = all(&t, what, false);
        assert_eq!(hits.len(), 1, "{what}");
        assert_eq!(text(&t, hits[0]), what);
    }
    // 组合字符：整格算进去。
    let t = term(20, 3, "e\u{301}x\r\n");
    assert_eq!(all(&t, "ex", false), []);
    assert_eq!(all(&t, "x", false), [((0, 1), (0, 2))]);
    assert_eq!(all(&t, "e", false), [((0, 0), (0, 1))]);
}

/// 随机内容：和「整段逻辑行的文本里直接找」的结果一样多，指到的文字也对。
#[test]
fn random_content_matches_a_plain_search() {
    let mut seed = 7u64;
    let mut next = |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    for round in 0..300 {
        let (cols, rows) = (3 + next(8) as u16, 2 + next(4) as u16);
        let words = ["a", "B", "b", "中", " ", "ab", "é"];
        let mut lines = Vec::new();
        for _ in 0..next(20) {
            let line: String = (0..next(25)).map(|_| words[next(7) as usize]).collect();
            lines.push(line);
        }
        let t = term(cols, rows, &(lines.join("\r\n") + "|"));
        for what in ["a", "ab", "b中", "中a", "B", " a", "é", "中中"] {
            let expect: usize = lines
                .iter()
                .map(|l| l.to_lowercase().matches(&what.to_lowercase()).count())
                .sum();
            let hits = all(&t, what, false);
            assert_eq!(
                hits.len(),
                expect,
                "round {round} {what:?} in {lines:?} at {cols}"
            );
            for h in hits {
                assert_eq!(text(&t, h).to_lowercase(), what.to_lowercase());
            }
        }
    }
}

#[test]
fn a_batch_is_bounded_and_quick() {
    let mut t = Terminal::with_scrollback(120, 24, 64 << 20);
    let line = "2026-12-15T10:00:00Z INFO server: request handled in 12 ms path=/api/v1/items\r\n";
    for _ in 0..100 {
        t.feed(line.repeat(1000).as_bytes(), &mut Vec::new());
    }
    let range = t.history_range();
    for what in ["nowhere", "没有", "Ünowhere"] {
        let needle = Needle::new(what, false).unwrap();
        let mut all = Vec::new();
        let (mut end, mut worst, mut n) = (u64::MAX, std::time::Duration::ZERO, 0);
        while end > range.first {
            let at = std::time::Instant::now();
            let (hits, from) = t.find(&needle, 0, end, 10_000);
            worst = worst.max(at.elapsed());
            all.push(at.elapsed());
            assert!(hits.is_empty());
            (end, n) = (from, n + 1);
        }
        assert!(n > 4, "split into batches");
        all.sort();
        eprintln!(
            "{what}: {n} batches, median {:?}, worst {worst:?}",
            all[all.len() / 2]
        );
    }
    // 没有换行的很长的输出：不会一直往上拼。
    let t = term(10, 3, &"x".repeat(50_000));
    let (_, from) = t.find(&Needle::new("y", false).unwrap(), 0, u64::MAX, 10);
    assert_eq!(from, 0);
    let (hits, from) = t.find(&Needle::new("x", false).unwrap(), 0, u64::MAX, 10);
    assert!(hits.len() <= 10_000 && from > 0);
}

/// 折行之后改了宽度：折行处不多出空格，找得到、复制的也对。
#[test]
fn resizing_does_not_tear_wrapped_words() {
    let mut t = term(10, 4, "abcdefghijKLMNO\r\nab 中中中中Z\r\n1\r\n2\r\n3\r\n");
    let mut check = |cols: u16| {
        t.resize(cols, 4);
        for what in ["ijKL", "中中中中Z"] {
            let hits = all(&t, what, false);
            assert_eq!(hits.len(), 1, "{what} at {cols}");
            assert_eq!(text(&t, hits[0]), what, "at {cols}");
        }
    };
    check(10);
    check(20);
    // 屏幕上的也一样。
    let mut t = term(10, 6, "abcdefghijKLMNO");
    t.resize(20, 6);
    let hits = all(&t, "ijKL", false);
    assert_eq!(hits.len(), 1);
    assert_eq!(text(&t, hits[0]), "ijKL");
    // 加宽之后又在折过的那一行后面写了字：写的不能丢。
    t.feed(b"\x1b[1;15Hmore", &mut Vec::new());
    assert_eq!(all(&t, "more", false).len(), 1);
}

#[test]
fn trailing_blanks_are_not_content() {
    let t = term(10, 3, "foo\r\nbar\r\n");
    assert!(all(&t, "foo ", false).is_empty());
    assert!(all(&t, " ", false).is_empty());
    assert!(Needle::new(&"a".repeat(257), false).is_none());
}

/// 改宽度重排之后：跨折行的字在屏幕上、历史里都找得到（S6b）。
#[test]
fn rewrapped_text_is_found_anywhere() {
    let mut t = term(10, 4, "abcdefghijKLMNO");
    for cols in [5, 12, 3] {
        t.resize(cols, 4);
        assert_eq!(all(&t, "ijKL", false).len(), 1, "on screen at {cols}");
    }
    t.resize(5, 4);
    t.feed(b"\x1b[4;1H\r\n1\r\n2\r\n3\r\n4", &mut Vec::new());
    assert!(t.history_range().end >= 2);
    assert_eq!(all(&t, "ijKL", false).len(), 1, "in history");
}

/// 别人给的办法（正则）在很长的一行里命中很多时，每一批花的力气有上限（终审 C1：曾经一批十几秒）。
#[test]
fn a_long_line_full_of_hits_does_not_take_one_batch_forever() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut t = Terminal::new(200, 10);
    t.feed("ab".repeat(100_000).as_bytes(), &mut Vec::new());
    let work = Arc::new(AtomicUsize::new(0));
    let seen = work.clone();
    // 每次都看到行尾，只认一个字：最坏的那种正则。
    let needle = Needle::custom(move |hay, from| {
        seen.fetch_add(hay.len() - from, Ordering::Relaxed);
        let at = hay[from..].find('a')? + from;
        Some(at..at + 1)
    });
    let (mut end, mut hits, mut batches) = (u64::MAX, 0, 0);
    loop {
        let (found, from) = t.find(&needle, 0, end, usize::MAX);
        hits += found.len();
        batches += 1;
        let one = work.swap(0, Ordering::Relaxed);
        assert!(one < 12 << 20, "{one} bytes in one batch");
        if from == 0 {
            break;
        }
        assert!(from < end);
        end = from;
    }
    assert_eq!(hits, 100_000);
    assert!(batches > 5);
}
