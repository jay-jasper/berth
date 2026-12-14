//! 文本快照与回放（S4a 计划 1 Task 1）。

use berth_rec::replay::{replay, size_of};
use berth_rec::snapshot::{CellView, Col, Head, Paint, Snap, resize_of, to_text};
use berth_rec::{DIR_INPUT, DIR_OUTPUT, DIR_RESIZE, Record};

fn out(t_ms: u32, s: &str) -> Record {
    Record {
        t_ms,
        dir: DIR_OUTPUT,
        bytes: s.as_bytes().to_vec(),
    }
}

fn input(t_ms: u32) -> Record {
    Record {
        t_ms,
        dir: DIR_INPUT,
        bytes: b"x".to_vec(),
    }
}

fn resize(t_ms: u32, cols: u16, rows: u16) -> Record {
    Record {
        t_ms,
        dir: DIR_RESIZE,
        bytes: [cols.to_le_bytes(), rows.to_le_bytes()].concat(),
    }
}

#[test]
fn checkpoints_fall_before_input_and_resize_and_at_the_end() {
    let recs = [
        out(10, "one"),
        input(20),
        input(25), // 两条输入之间没有新输出：不重复出检查点
        out(30, "\r\ntwo"),
        resize(40, 12, 3),
        out(50, "\r\nthree"),
    ];
    let snaps = replay((10, 4), &recs);
    let seen: Vec<(usize, u32, u16)> = snaps.iter().map(|s| (s.index, s.t_ms, s.cols)).collect();
    assert_eq!(seen, [(0, 20, 10), (1, 40, 10), (2, 50, 12)]);
    assert_eq!(snaps[0].lines[0], "one");
    assert_eq!(snaps[1].lines[..2], ["one", "two"]);
    assert_eq!(snaps[2].rows, 3);
    // 没有任何输出的录制也有一个（空屏的）检查点
    assert_eq!(replay((4, 2), &[]).len(), 1);
    // 结尾没有新输出时不多出一个
    assert_eq!(replay((4, 2), &[out(1, "a"), input(2)]).len(), 1);
    // 改了尺寸之后即使没有输出，结尾也看一眼
    assert_eq!(replay((4, 2), &[out(1, "a"), resize(2, 6, 2)]).len(), 2);
}

#[test]
fn snapshot_text_is_exact() {
    let recs = [out(
        5,
        "ab\x1b[1;31mcd\x1b[0m e\r\n\x1b[48;2;16;32;48m  \x1b[7mX\x1b[0m\x1b[?25l",
    )];
    let text = to_text(&replay((8, 3), &recs));
    assert_eq!(
        text,
        "# checkpoint 0 t=5ms 8x3 cursor=3,1 hidden\n\
         |abcd e|\n\
         |  X|\n\
         ||\n\
         @ 0: 2-3 fg=1 bold\n\
         @ 1: 0-1 bg=#102030; 2-2 bg=#102030 inverse\n"
    );
}

#[test]
fn wide_characters_and_alt_screen() {
    let recs = [out(1, "\x1b[?1049h中a"), input(2), out(3, "b")];
    let snaps = replay((6, 2), &recs);
    assert!(snaps[0].head.alt);
    assert_eq!(snaps[0].lines[0], "中a");
    assert_eq!(snaps[0].head.cursor, (3, 0));
    let text = to_text(&snaps);
    // 段之间空一行
    assert!(
        text.contains("\n\n# checkpoint 1 t=3ms 6x2 cursor=4,0 alt\n|中ab|\n"),
        "{text}"
    );
}

#[test]
fn builder_merges_equal_runs_and_trims() {
    let red = Paint {
        fg: Col::Indexed(1),
        ..Paint::DEFAULT
    };
    let s = Snap::build(0, 0, (5, 1), Head::default(), |x, _| CellView {
        text: if x < 2 { "x".into() } else { String::new() },
        skip: false,
        // 0-1 红，2 默认，3-4 红
        paint: if x == 2 { Paint::DEFAULT } else { red },
    });
    assert_eq!(s.lines, ["xx"]);
    assert_eq!(s.attrs, [(0, "0-1 fg=1; 3-4 fg=1".to_string())]);
    assert_eq!(Paint::DEFAULT.text(), "");
}

#[test]
fn attribute_words_come_in_a_fixed_order() {
    // 全部属性一起：词的顺序固定，新的属性排在 bold、inverse 后面。
    let all = "\x1b[1;2;3;4:3;5;7;8;9;53;31;42;58:5:9mA";
    let text = to_text(&replay((4, 1), &[out(1, all)]));
    assert_eq!(
        text,
        "# checkpoint 0 t=1ms 4x1 cursor=1,0\n|A|\n\
         @ 0: 0-0 fg=1 bg=2 bold inverse faint italic blink hidden strike overline ul=curly ulc=9\n"
    );
    // 每种下划线样式一个词；真彩的下划线颜色。
    let lines = "\x1b[4ma\x1b[21mb\x1b[4:4mc\x1b[4:5;58:2::1:2:3md";
    let text = to_text(&replay((6, 1), &[out(1, lines)]));
    assert!(
        text.ends_with(
            "@ 0: 0-0 ul=single; 1-1 ul=double; 2-2 ul=dotted; 3-3 ul=dashed ulc=#010203\n"
        ),
        "{text}"
    );
    // 只有粗体、反显的格子：和加新属性之前写出来的一模一样。
    let old = to_text(&replay((4, 1), &[out(1, "\x1b[1;7;31mA")]));
    assert!(old.ends_with("@ 0: 0-0 fg=1 bold inverse\n"), "{old}");
}

#[test]
fn header_lists_only_non_default_modes() {
    // 默认状态：表头里只有光标。
    let plain = to_text(&replay((4, 1), &[out(1, "a")]));
    assert_eq!(plain, "# checkpoint 0 t=1ms 4x1 cursor=1,0\n|a|\n");
    // 应用光标键、括号粘贴、鼠标（任意移动 + SGR 编码）、焦点、Kitty 键盘、modifyOtherKeys。
    let on = "\x1b[?1h\x1b[?2004h\x1b[?1003h\x1b[?1006h\x1b[?1004h\x1b[>5u\x1b[>4;2m";
    let text = to_text(&replay((4, 1), &[out(1, on)]));
    assert_eq!(
        text,
        "# checkpoint 0 t=1ms 4x1 cursor=0,0 \
         modes=app-cursor,paste,mouse=any,mouse-enc=sgr,focus,kitty=5,mok=2\n||\n"
    );
    // 关掉之后回到默认的表头；同步输出（2026）不进表头。
    let off = "\x1b[?1l\x1b[?2004l\x1b[?1003l\x1b[?1006l\x1b[?1004l\x1b[<u\x1b[>4m\x1b[?2026h";
    let text = to_text(&replay((4, 1), &[out(1, on), out(2, off)]));
    assert_eq!(text, "# checkpoint 0 t=2ms 4x1 cursor=0,0\n||\n");
}

#[test]
fn hidden_cursor_still_has_a_position() {
    let recs = [out(1, "\x1b[?25l\x1b[2;3H")];
    let snaps = replay((6, 3), &recs);
    assert!(snaps[0].head.cursor_hidden);
    assert_eq!(snaps[0].head.cursor, (2, 1));
    assert!(to_text(&snaps).starts_with("# checkpoint 0 t=1ms 6x3 cursor=2,1 hidden\n"));
}

#[test]
fn header_size_and_resize_payload() {
    let head: serde_json::Value = serde_json::from_str(r#"{"v":1,"cols":120,"rows":40}"#).unwrap();
    assert_eq!(size_of(&head), (120, 40));
    let none: serde_json::Value = serde_json::from_str(r#"{"v":1}"#).unwrap();
    assert_eq!(size_of(&none), (80, 24));
    assert_eq!(resize_of(&[100, 0, 30, 0]), Some((100, 30)));
    assert_eq!(resize_of(&[1, 2, 3]), None);
}
