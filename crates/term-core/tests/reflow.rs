//! 改宽度时重排（S6b）。

use term_core::commands::Which;
use term_core::selection::Span;
use term_core::{TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

/// 一行的文字连同样式（颜色、粗体），行尾的空白不算。
fn styled(cells: &[term_core::RenderCell]) -> String {
    let mut out = String::new();
    // 行尾的空格（打的、或按背景色擦出来的）不比：变窄时放不下的背景色空白丢掉（见计划），
    // 直接写出来的则可能铺满整行。宽字符的后半格跟着它的头。
    let used = cells
        .iter()
        .rposition(|c| !matches!(c.text(), "" | " "))
        .map_or(0, |i| {
            i + 1 + usize::from(cells.get(i + 1).is_some_and(|c| c.text().is_empty()))
        });
    for c in &cells[..used] {
        let style = (c.fg(), c.bg(), c.bold());
        if style == Default::default() {
            out.push_str(c.text());
        } else {
            out.push_str(&format!("{{{}:{:?}}}", c.text(), style));
        }
    }
    out
}

/// 历史与屏幕的每一行：(文字, 是不是折到下一行)。屏幕底下的空行不算。
fn all_rows(t: &Terminal) -> Vec<(String, bool)> {
    let range = t.history_range();
    let mut out: Vec<(String, bool)> = (0..range.end - range.first)
        .map(|i| {
            let row = t.history_row(i as usize).unwrap();
            (styled(&row.cells), row.wrapped)
        })
        .collect();
    let (cols, rows) = t.size();
    let screen = t.snapshot();
    for y in 0..rows {
        let row = &screen.cells[usize::from(y) * usize::from(cols)..][..usize::from(cols)];
        out.push((styled(row), t.row_wrapped(y)));
    }
    while out.last().is_some_and(|r| r.0.is_empty() && !r.1) {
        out.pop();
    }
    out
}

/// 比较两份行，不一样时只说第一处。
fn same(a: &[(String, bool)], b: &[(String, bool)], why: &str) {
    if let Some(i) = (0..a.len().max(b.len())).find(|i| a.get(*i) != b.get(*i)) {
        panic!(
            "{why}\nrow {i} of {}/{}:\n  reflowed: {:?}\n  direct:   {:?}",
            a.len(),
            b.len(),
            &a[i.saturating_sub(2)..(i + 3).min(a.len())],
            &b[i.saturating_sub(2)..(i + 3).min(b.len())]
        );
    }
}

#[test]
fn rewrapping_matches_writing_at_the_final_width() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = [
        "a",
        "b",
        "c",
        "中",
        "é",
        " ",
        "\r\n",
        "xyz",
        "文字",
        "\x1b[31m",
        "\x1b[1;44m",
        "\x1b[0m",
        "longer ascii run",
    ];
    for round in 0..400 {
        let n = pieces.len() as u64;
        let text: String = (0..next(80)).map(|_| pieces[next(n) as usize]).collect();
        // 行尾打的空格和没写过的空白分不出来（重排把它当作没写过）：对拍时行尾不放空格。
        let text = text
            .split("\r\n")
            .map(|line| {
                // 去掉行尾的空格，连同夹在中间的颜色序列（它们不占格子，留着）。
                let mut line = line;
                let mut codes = Vec::new();
                loop {
                    if let Some(rest) = line.strip_suffix(' ') {
                        line = rest;
                    } else if let Some(c) = ["\x1b[31m", "\x1b[1;44m", "\x1b[0m"]
                        .into_iter()
                        .find(|c| line.ends_with(c))
                    {
                        line = &line[..line.len() - c.len()];
                        codes.push(c);
                    } else {
                        break;
                    }
                }
                codes.reverse();
                format!("{line}{}", codes.concat())
            })
            .collect::<Vec<_>>()
            .join("\r\n");
        let rows = 3 + next(5) as u16;
        let widths: Vec<u16> = (0..1 + next(5)).map(|_| 2 + next(12) as u16).collect();
        let first = 2 + next(12) as u16;
        let mut a = Terminal::with_scrollback(first, rows, 1 << 20);
        feed(&mut a, &text);
        for w in &widths {
            a.resize(*w, rows);
        }
        let last = *widths.last().unwrap();
        let mut b = Terminal::with_scrollback(last, rows, 1 << 20);
        feed(&mut b, &text);
        let why = format!("round {round}: {text:?} at {first} then {widths:?}");
        same(&all_rows(&a), &all_rows(&b), &why);
        // 光标也在同一个地方：接着写出来一样。
        feed(&mut a, "Z\u{4e2d}Q");
        feed(&mut b, "Z\u{4e2d}Q");
        same(&all_rows(&a), &all_rows(&b), &format!("{why}, then more"));
    }
}

#[test]
fn going_back_to_the_first_width_restores_everything() {
    let text = "the quick brown fox 中文字 jumps\r\nover\r\n\r\nthe lazy dog";
    let mut t = Terminal::with_scrollback(12, 4, 1 << 20);
    feed(&mut t, text);
    let before = all_rows(&t);
    for w in [5, 3, 30, 7, 12] {
        t.resize(w, 4);
    }
    assert_eq!(all_rows(&t), before);
}

#[test]
fn the_saved_cursor_and_command_output_follow_the_text() {
    let mut t = Terminal::with_scrollback(10, 6, 1 << 20);
    // 保存光标在「Y」上，改宽度之后恢复，写的字落在同一个地方。
    feed(&mut t, "0123456789ABCDEFGHIJ\x1b[2;6H\x1b7\x1b[6;1H");
    t.resize(4, 6);
    feed(&mut t, "\x1b8*");
    t.resize(10, 6);
    assert_eq!(t.row_text(1).trim_end(), "ABCDE*GHIJ");
    // 命令的输出范围跟着走。
    let mut t = Terminal::with_scrollback(10, 6, 1 << 20);
    feed(
        &mut t,
        "\x1b]133;A\x07$ make\r\n\x1b]133;C\x07first line of output\r\nok\r\n\x1b]133;D;1\x07\x1b]133;A\x07$ ",
    );
    t.resize(6, 6);
    let c = t
        .find_command(Which::Last)
        .expect("the command is still there");
    let (start, end) = c.output.expect("its output is still known");
    let span = Span {
        start,
        end,
        block: false,
    };
    let text = t.selection_text(span, 1 << 20).0;
    assert_eq!(text, "first line of output\nok\n");
    assert_eq!(c.exit, Some(1));
}

#[test]
fn the_main_screen_rewraps_behind_a_full_screen_program() {
    let mut t = Terminal::with_scrollback(10, 4, 1 << 20);
    feed(&mut t, "0123456789abc\x1b[?1049h\x1b[Hvim");
    t.resize(5, 4);
    // 备用屏只夹紧，不重排。
    assert_eq!(t.row_text(0).trim_end(), "vim");
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(
        all_rows(&t),
        [
            ("01234".into(), true),
            ("56789".into(), true),
            ("abc".into(), false)
        ]
    );
    feed(&mut t, "Z");
    assert_eq!(t.row_text(2).trim_end(), "abcZ");
}

#[test]
fn a_long_history_rewraps_quickly() {
    let mut t = Terminal::with_scrollback(120, 40, 64 << 20);
    let line =
        "2026-12-18T10:00:00Z INFO server: request handled in 12 ms path=/api/v1/items/1234567\r\n";
    for _ in 0..100 {
        feed(&mut t, &line.repeat(1000));
    }
    let rows = t.history_range().end - t.history_range().first;
    assert!(rows > 99_000);
    for w in [80, 120] {
        let at = std::time::Instant::now();
        t.resize(w, 40);
        eprintln!("{rows} rows to {w} columns: {:?}", at.elapsed());
        // 调试版、忙的 CI 上放宽；发布版的数见基准。
        assert!(at.elapsed() < std::time::Duration::from_secs(20));
    }
    assert!(
        all_rows(&t)
            .first()
            .unwrap()
            .0
            .starts_with("2026-12-18T10:00:00Z INFO")
    );
}

#[test]
fn a_pending_saved_cursor_stays_after_the_last_char() {
    // 主屏保存的光标（DECSC）。
    let mut t = Terminal::with_scrollback(11, 3, 1 << 20);
    feed(&mut t, "abcdefghijk\x1b7");
    t.resize(15, 3);
    feed(&mut t, "\x1b8*");
    assert_eq!(t.row_text(0).trim_end(), "abcdefghijk*");
    // 进备用屏时存下的主屏光标（?1049h）。
    let mut t = Terminal::with_scrollback(5, 3, 1 << 20);
    feed(&mut t, "abcde\x1b[?1049h");
    t.resize(3, 3);
    feed(&mut t, "\x1b[?1049lZ");
    let rows: Vec<_> = (0..3)
        .map(|y| t.row_text(y).trim_end().to_string())
        .collect();
    assert_eq!(rows, ["abc", "deZ", ""]);
}

#[test]
fn without_history_the_saved_cursor_still_follows_its_text() {
    // 变窄后上面三行滚走（不留历史）：保存的光标在 D 上，D 落在屏幕第一行。
    let mut t = Terminal::with_scrollback(10, 3, 0);
    feed(&mut t, "0123456789ABCDEFGHIJ\x1b[2;4H\x1b7\x1b[3;1H");
    t.resize(4, 3);
    feed(&mut t, "\x1b8*");
    assert_eq!(t.row_text(0).trim_end(), "C*EF");
}

/// zsh 收到 SIGWINCH：按旧宽度算，光标在提示符下面几行就往上移几行，`\r`、`\e[J`，再把提示符和输入画一遍
///（2026-12-18 在真的 zsh 5.9 里看到的）。
fn zsh_redraw(t: &mut Terminal, line: &str, old_cols: usize) {
    let up = line.chars().count() / old_cols;
    let up = if up > 0 {
        format!("\x1b[{up}A")
    } else {
        String::new()
    };
    feed(t, &format!("{up}\r\x1b[J{line}"));
}

#[test]
fn a_redrawing_shell_leaves_exactly_one_prompt() {
    let prompt = "long-prompt-/some/where/deep/in/a/tree-abcdefghij> ";
    let line = format!("{prompt}echo some typed text");
    for redraw in [true, false] {
        let mut t = Terminal::with_scrollback(40, 6, 1 << 20);
        let mark = if redraw {
            "\x1b]133;A;redraw=1\x07"
        } else {
            "\x1b]133;A\x07"
        };
        feed(&mut t, &format!("out1\r\nout2\r\n{mark}{line}"));
        let mut old = 40;
        for cols in [20u16, 40, 15, 33] {
            t.resize(cols, 6);
            if redraw {
                zsh_redraw(&mut t, &line, old);
            }
            old = usize::from(cols);
            let text: Vec<String> = all_rows(&t).into_iter().map(|r| r.0).collect();
            let expect: Vec<String> = ["out1", "out2"]
                .into_iter()
                .map(String::from)
                .chain(
                    line.chars()
                        .collect::<Vec<_>>()
                        .chunks(old)
                        .map(|c| c.iter().collect()),
                )
                .collect();
            if redraw {
                assert_eq!(text, expect, "at {cols} columns");
            } else {
                // 没说会重画的 shell：不清，只重排。
                assert_eq!(text, expect, "at {cols} columns, nothing cleared");
            }
        }
    }
}

#[test]
fn a_prompt_reflowed_while_away_is_forgotten() {
    // 在备用屏里改了宽度：提示符的行号作废，回来后再改宽度不能清掉上面的输出。
    let a = "A".repeat(36);
    let b = "B".repeat(38);
    let line = "P> ".to_string() + &"x".repeat(41);
    let mut t = Terminal::with_scrollback(40, 8, 1 << 20);
    feed(
        &mut t,
        &format!("{a}\r\n{b}\r\n\x1b]133;A;redraw=1\x07{line}\x1b[?1049h"),
    );
    t.resize(20, 8);
    feed(&mut t, "\x1b[?1049l");
    t.resize(15, 8);
    let text: String = all_rows(&t).into_iter().map(|r| r.0).collect();
    assert_eq!(text, format!("{a}{b}{line}"));
}
