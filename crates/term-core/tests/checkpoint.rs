//! 检查点（daemon 重启后的精确恢复）：喂给新终端，屏幕、历史、折行、标记、命令、书签都和原来一样；
//! 之后再来的字节两边也走得一样。
use term_core::attach::checkpoint;
use term_core::{TermEngine, Terminal};

const LIMIT: usize = 1 << 20;

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

fn restore(a: &Terminal) -> Terminal {
    restore_with(a, LIMIT)
}

fn restore_with(a: &Terminal, limit: usize) -> Terminal {
    let (cols, rows) = a.size();
    let (bytes, marks) = checkpoint(a);
    let mut b = Terminal::with_scrollback(cols, rows, limit);
    b.feed(&bytes, &mut Vec::new());
    b.restore_bookmarks(&marks);
    b
}

fn history(t: &Terminal) -> Vec<term_core::history::HistoryRow> {
    let range = t.stored_history();
    let n = (range.end - range.first) as usize;
    (0..n)
        .map(|i| {
            let mut r = t.history_row(i).unwrap();
            // 用时是按真时间量的：重放一遍不会一毫秒不差，不算在「原样回来」里。
            if let Some(c) = r.command.as_mut() {
                c.duration_ms = None;
            }
            r
        })
        .collect()
}

fn assert_same(a: &Terminal, b: &Terminal) {
    assert_eq!(a.snapshot(), b.snapshot(), "screen differs");
    let (ha, hb) = (history(a), history(b));
    let line = |r: &term_core::history::HistoryRow| -> String {
        let text: String = r.cells.iter().map(|c| c.text()).collect();
        format!(
            "{:?} wrapped={} marks={:?} cmd={:?}",
            text.trim_end(),
            r.wrapped,
            r.marks,
            r.command
        )
    };
    for (i, (x, y)) in ha.iter().zip(&hb).enumerate() {
        assert!(
            x == y,
            "history row {i} differs:\n  {}\n  {}",
            line(x),
            line(y)
        );
    }
    assert_eq!(ha.len(), hb.len(), "history length differs");
    assert_eq!(a.modes(), b.modes(), "modes differ");
    assert_eq!(a.cursor(), b.cursor(), "cursor differs");
    let rel = |t: &Terminal| -> Vec<u64> {
        let first = t.stored_history().first;
        t.bookmarks().into_iter().map(|r| r - first).collect()
    };
    assert_eq!(rel(a), rel(b), "bookmarks differ");
    let cmds = |t: &Terminal| -> Vec<(String, Option<i32>)> {
        (1..20)
            .filter_map(|id| t.command(id))
            .map(|c| (c.text.clone(), c.exit))
            .collect()
    };
    assert_eq!(cmds(a), cmds(b), "commands differ");
    let status = |t: &Terminal| {
        t.status().map(|r| {
            (
                r.id.clone(),
                r.state,
                r.app.clone(),
                r.title.clone(),
                r.msg.clone(),
            )
        })
    };
    assert_eq!(status(a), status(b), "status differs");
    assert_eq!(
        a.status_records(),
        b.status_records(),
        "status records differ"
    );
}

/// 一段像 shell 会话的输出：提示符、命令、带颜色与链接的输出、长到折行的行、宽字符。
fn session(t: &mut Terminal, n: usize) {
    for i in 0..n {
        feed(t, "\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\");
        feed(t, &format!("echo {i}\r\n"));
        feed(t, &format!("\x1b]133;C;cmdline_url=echo%20{i}\x1b\\"));
        feed(
            t,
            &format!(
                "\x1b[1;32mok\x1b[0m {i} 中文字 \x1b]8;;https://e.x/{i}\x1b\\link\x1b]8;;\x1b\\ {}\r\n",
                "long ".repeat(9)
            ),
        );
        feed(t, &format!("\x1b]133;D;{}\x1b\\", i % 3));
    }
}

#[test]
fn a_shell_session_comes_back_exactly() {
    let mut a = Terminal::with_scrollback(30, 6, LIMIT);
    session(&mut a, 12);
    feed(&mut a, "\x1b[44m tail \x1b[0m");
    // 状态：两条记录，标题与消息里有中文（base64）。
    feed(
        &mut a,
        "\x1b]7501;state=working:app=claude:title=5Lit5paH:msg=aGk=\x1b\\",
    );
    feed(
        &mut a,
        "\x1b]7501;id=sub:state=blocked:kind=question:progress=40:msg=5Lit\x1b\\",
    );
    assert!(a.stored_history().end > 10);
    assert_eq!(a.status_records(), 2);
    let row = a.stored_history().first + 3;
    a.toggle_bookmark(row).unwrap();
    let mut b = restore(&a);
    assert_same(&a, &b);
    // 之后来的字节两边一样。
    for t in [&mut a, &mut b] {
        session(t, 3);
    }
    assert_same(&a, &b);
}

#[test]
fn the_alternate_screen_and_modes_come_back() {
    let mut a = Terminal::with_scrollback(20, 5, LIMIT);
    session(&mut a, 4);
    feed(
        &mut a,
        "\x1b[?2004h\x1b[?1h\x1b[3;4r\x1b7\x1b[?1049h\x1b[2;2Hvim \x1b[7mbar\x1b[0m\x1b[?25l",
    );
    let mut b = restore(&a);
    assert_same(&a, &b);
    for t in [&mut a, &mut b] {
        feed(t, "\x1b[?1049l$ back\r\n");
    }
    assert_same(&a, &b);
}

#[test]
fn wrapped_rows_then_blank_or_overwritten_rows() {
    // 折行之后下一行被清空了。
    let mut a = Terminal::with_scrollback(10, 4, LIMIT);
    feed(&mut a, "0123456789abc\r\x1b[2K\r\nnext");
    assert_same(&a, &restore(&a));
    // 宽字符放不下空出来的一格，下一行开头后来被改成窄字。
    let mut a = Terminal::with_scrollback(9, 3, LIMIT);
    feed(&mut a, "12345678中文\x1b[2;1Hx");
    assert_same(&a, &restore(&a));
}

#[test]
fn bookmarks_survive_the_alternate_screen_and_a_smaller_history() {
    let mut a = Terminal::with_scrollback(20, 4, LIMIT);
    for i in 0..30_000 {
        feed(&mut a, &format!("row {i}\r\n"));
    }
    let end = a.stored_history().end;
    a.toggle_bookmark(end - 3).unwrap();
    feed(&mut a, "\x1b[?1049hvim");
    let b = restore(&a);
    assert_eq!(b.bookmarks().len(), 0, "alt screen hides them");
    let mut b = b;
    feed(&mut b, "\x1b[?1049l");
    let mut a = a;
    feed(&mut a, "\x1b[?1049l");
    let rel = |t: &Terminal| {
        t.bookmarks()
            .into_iter()
            .map(|r| t.stored_history().end - r)
            .collect::<Vec<_>>()
    };
    assert_eq!(rel(&a), rel(&b));
    assert_eq!(rel(&b), vec![3]);
    // 新终端的历史上限小：最旧的丢了，书签照样对。
    let small = restore_with(&a, 64 * 1024);
    assert!(
        small.stored_history().end - small.stored_history().first
            < a.stored_history().end - a.stored_history().first
    );
    assert_eq!(rel(&small), vec![3]);
}

#[test]
fn edges_wide_characters_and_an_empty_terminal() {
    // 宽字符正好在折行处放不下、写满一行停在待折行。
    let mut a = Terminal::with_scrollback(9, 3, LIMIT);
    feed(&mut a, "12345678中文\r\nabcdefghi");
    assert_same(&a, &restore(&a));
    let empty = Terminal::with_scrollback(9, 3, LIMIT);
    assert_same(&empty, &restore(&empty));
}

#[test]
#[ignore]
fn timing() {
    let mut a = Terminal::with_scrollback(120, 40, 16 << 20);
    for i in 0..200_000 {
        feed(
            &mut a,
            &format!(
                "\x1b[3{}mrow {i} 中文\x1b[0m ................................\r\n",
                i % 7
            ),
        );
    }
    let t = std::time::Instant::now();
    let (b, _) = checkpoint(&a);
    eprintln!(
        "checkpoint {:?} {} bytes rows {}",
        t.elapsed(),
        b.len(),
        a.stored_history().end - a.stored_history().first
    );
}
