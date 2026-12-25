//! shell 集成标出的命令（S5c 计划 1）。

use term_core::commands::{CommandMark, Which};
use term_core::selection::Span;
use term_core::{TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

/// 屏幕上各个提示符：(行, 退出码, 在不在跑)。
fn prompts(t: &Terminal) -> Vec<(u16, Option<i32>, bool)> {
    (0..t.size().1)
        .filter_map(|y| t.row_command(y).map(|c| (y, c.exit, c.running)))
        .collect()
}

/// 像 zsh 那样：提示符之前报上一条结束、这一条开始，再擦到屏幕底、画提示符。
fn prompt(exit: Option<i32>) -> String {
    let done = exit.map_or(String::new(), |e| format!("\x1b]133;D;{e}\x07"));
    format!("{done}\x1b]133;A\x07\r\x1b[J$ ")
}

fn run(cmd: &str, output: &str) -> String {
    let code = cmd.replace(' ', "%20");
    format!("{cmd}\r\n\x1b]133;C;cmdline_url={code}\x07{output}")
}

#[test]
fn commands_remember_their_exit_text_and_output() {
    let mut t = Terminal::new(20, 10);
    feed(&mut t, &prompt(None));
    assert_eq!(prompts(&t), [(0, None, false)]);
    feed(&mut t, &run("make test", "one\r\ntwo\r\n"));
    assert_eq!(prompts(&t), [(0, None, true)]);
    feed(&mut t, &prompt(Some(2)));
    assert_eq!(prompts(&t), [(0, Some(2), false), (3, None, false)]);
    let id = t.row_command(0).unwrap().id;
    let c = t.command(id).unwrap();
    assert_eq!(c.text, "make test");
    assert_eq!((c.start, c.end), (Some((1, 0)), Some((3, 0))));
    // 空回车：没有 C 也没有 D，上一个提示符没有退出码。
    feed(&mut t, &format!("\r\n{}", prompt(None)));
    assert_eq!(prompts(&t)[1..], [(3, None, false), (4, None, false)]);
    // 输出没有换行结尾（bash）：提示符接在后面，终点停在那一列。
    feed(
        &mut t,
        &format!("{}\x1b]133;D;0\x07", run("printf x", "xyz")),
    );
    let id = t.row_command(4).unwrap().id;
    assert_eq!(t.command(id).unwrap().end, Some((5, 3)));
}

#[test]
fn marks_follow_their_rows_into_history_and_back() {
    let mut t = Terminal::new(20, 4);
    feed(&mut t, &prompt(None));
    feed(&mut t, &run("seq 9", &"n\r\n".repeat(9)));
    let id = t.history_row(0).unwrap().command.unwrap().id;
    assert!(prompts(&t).is_empty());
    let before = t.finished_commands();
    feed(&mut t, &prompt(Some(1)));
    // 提示符已经进了历史才结束：问得到是哪条。
    let got = t.finished_since(before);
    // 用时跟着真的时间走：照它比。
    let done = CommandMark {
        id,
        exit: Some(1),
        running: false,
        duration_ms: got.first().and_then(|c| c.duration_ms),
    };
    assert_eq!(got, [done]);
    assert_eq!(t.history_row(0).unwrap().command, Some(done));
    // 窗口变高取回来：还在那一行，绝对行号不变。
    t.resize(20, 12);
    assert_eq!(t.history_range().end, 0);
    assert_eq!(prompts(&t)[0], (0, Some(1), false));
    assert_eq!(t.command(id).unwrap().start, Some((1, 0)));
}

#[test]
fn clearing_the_screen_moves_the_open_prompt_and_drops_the_rest() {
    let mut t = Terminal::new(20, 6);
    feed(
        &mut t,
        &(prompt(None) + &run("a", "x\r\n") + &prompt(Some(1))),
    );
    assert_eq!(prompts(&t).len(), 2);
    // Ctrl+L：shell 清屏、在最上面重画提示符，不再报 A。
    feed(&mut t, "\x1b[H\x1b[2J$ ");
    assert_eq!(prompts(&t), [(0, None, false)]);
    feed(
        &mut t,
        &(run("b", "\x1b[H\x1b[2Jcleared\r\n") + &prompt(Some(3))),
    );
    // `clear` 之类的命令把自己的提示符也清掉了：只剩新的。
    assert_eq!(prompts(&t), [(1, None, false)]);
    // 局部擦除不动提示符。
    feed(&mut t, "\x1b[2K\x1b[1J");
    assert_eq!(prompts(&t).len(), 1);
}

#[test]
fn odd_marks_are_harmless() {
    let mut t = Terminal::new(20, 6);
    // 没有提示符的 C、D；备用屏里的；重复的 A 与 D（两个集成都在报）。
    feed(&mut t, "\x1b]133;D;1\x07\x1b]133;C\x07\x1b]133;D;1\x07");
    assert!(prompts(&t).is_empty());
    feed(&mut t, "\x1b[?1049h\x1b]133;A\x07\x1b[?1049l");
    assert!(prompts(&t).is_empty());
    feed(&mut t, "\x1b]133;A\x07\x1b]133;A;k=s\x07$ ");
    feed(
        &mut t,
        "\r\n\x1b]133;C\x07\x1b]133;C;cmdline_url=ls\x07out\r\n",
    );
    feed(&mut t, "\x1b]133;D;7\x07\x1b]133;D;0\x07");
    assert_eq!(prompts(&t), [(0, Some(7), false)]);
    let id = t.row_command(0).unwrap().id;
    assert_eq!(t.command(id).unwrap().text, "ls");
    // 退出码不是数、没有给：当作不知道。旧 bash 没有 C。
    for d in ["D", "D;", "D;x", "D;99999999999"] {
        feed(&mut t, &format!("\x1b]133;A\x07\x1b]133;{d}\x07\r\n"));
    }
    assert!(prompts(&t)[1..].iter().all(|p| p.1.is_none()));
    // 命令行里的控制字符、坏的编码、很长的。
    let text = |t: &mut Terminal, code: &str| {
        feed(
            t,
            &format!("\x1bc\x1b]133;A\x07\x1b]133;C;cmdline_url={code}\x07"),
        );
        let id = t.row_command(0).unwrap().id;
        t.command(id).unwrap().text.clone()
    };
    assert_eq!(text(&mut t, "a%1b%5b%0ab%E4%B8%AD%0a"), "a [\nb中");
    assert_eq!(text(&mut t, "a%zz"), "");
    assert_eq!(text(&mut t, "ok%ff%fe"), "ok");
    assert!(text(&mut t, &"x".repeat(4090)).len() <= 4096);
}

#[test]
fn the_table_is_bounded() {
    let mut t = Terminal::new(20, 4);
    let first = {
        feed(&mut t, &prompt(None));
        t.row_command(0).unwrap().id
    };
    let long = "y".repeat(3000);
    for _ in 0..11_000 {
        feed(&mut t, &(run(&long, "") + &prompt(Some(0))));
    }
    assert!(t.command(first).is_none(), "the oldest entry is gone");
    let kept: usize = (first..=first + 11_000)
        .filter_map(|id| t.command(id))
        .map(|c| c.text.len())
        .sum();
    assert!(kept <= 1 << 20, "{kept}");
}

/// (提示符行, 文字, 输出)。
fn find(t: &Terminal, which: Which) -> Option<(u64, String, Option<String>)> {
    let c = t.find_command(which)?;
    let output = c.output.map(|(start, end)| {
        let block = false;
        t.selection_text(Span { start, end, block }, 1 << 20).0
    });
    Some((c.row, c.text, output))
}

#[test]
fn commands_are_found_from_any_row() {
    let mut t = Terminal::new(20, 5);
    assert_eq!(t.find_command(Which::Last), None);
    let mut s = prompt(None);
    for i in 0..4 {
        s += &run(&format!("c{i}"), &format!("out {i}\r\n").repeat(3));
        s += &prompt(Some(i));
        // 空回车留下的提示符：跳过。
        s += &format!("\r\n{}", prompt(None));
    }
    feed(&mut t, &s);
    // 每条占 5 行：提示符、三行输出、空提示符。
    let hit = |i: u64| {
        let output = Some(format!("out {i}\n").repeat(3));
        Some((i * 5, format!("c{i}"), output))
    };
    let end = t.history_range().end;
    assert_eq!(find(&t, Which::Above(u64::MAX)), hit(3));
    assert_eq!(find(&t, Which::Last), hit(3));
    assert_eq!(find(&t, Which::Above(15)), hit(2));
    assert_eq!(find(&t, Which::Above(0)), None);
    assert_eq!(find(&t, Which::Below(0)), hit(1));
    assert_eq!(find(&t, Which::Below(15)), None);
    assert_eq!(
        find(&t, Which::Below(u64::MAX)),
        hit(0),
        "from the very top"
    );
    assert_eq!(find(&t, Which::At(5)), hit(1));
    for at in [4, 6, end + 4, end + 5, u64::MAX] {
        assert_eq!(find(&t, Which::At(at)), None, "{at}");
    }
    // 正在跑的：到光标为止；「最近跑完的」不是它。
    feed(&mut t, &run("top", "x\r\nyy"));
    let running = Some((20, "top".to_string(), Some("x\nyy".to_string())));
    assert_eq!(find(&t, Which::Above(u64::MAX)), running);
    assert_eq!(find(&t, Which::Last), hit(3));
    // 备用屏里没有命令。
    feed(&mut t, "\x1b[?1049h");
    assert_eq!(t.find_command(Which::Last), None);
}

#[test]
fn an_output_that_no_longer_lines_up_is_not_offered() {
    let mut t = Terminal::new(20, 8);
    let cmds = prompt(None) + &run("a", "1\r\n2\r\n") + &prompt(Some(0)) + &run("b", "3\r\n");
    feed(&mut t, &(cmds + &prompt(Some(0))));
    assert_eq!(find(&t, Which::At(0)).unwrap().2.as_deref(), Some("1\n2\n"));
    // 在上面插进两行：提示符跟着往下走，记下的起止还是老的。
    feed(&mut t, "\x1b[H\x1b[2L");
    let a = find(&t, Which::At(2)).unwrap();
    assert_eq!((a.1.as_str(), a.2), ("a", None));
}

#[test]
fn looking_through_a_long_history_is_quick() {
    let mut t = Terminal::new(80, 24);
    feed(
        &mut t,
        &(prompt(None) + &run("a", "") + &prompt(Some(0)) + "\r\n"),
    );
    for _ in 0..100 {
        feed(&mut t, &"some output\r\n".repeat(1000));
    }
    let at = std::time::Instant::now();
    assert!(t.find_command(Which::Last).is_some());
    // 发布版是毫秒级；调试版、忙的 CI 上放宽。
    assert!(
        at.elapsed() < std::time::Duration::from_secs(1),
        "{:?}",
        at.elapsed()
    );
    eprintln!("100k rows: {:?}", at.elapsed());
}
