//! 文本快照与回放（S4a 计划 1 Task 1）。

use berth_rec::replay::{replay, size_of};
use berth_rec::snapshot::{CellView, Col, Paint, Snap, resize_of, to_text};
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
        "# checkpoint 0 t=5ms 8x3 cursor=hidden\n\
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
    assert!(snaps[0].alt);
    assert_eq!(snaps[0].lines[0], "中a");
    assert_eq!(snaps[0].cursor, Some((3, 0)));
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
    let s = Snap::build(0, 0, (5, 1), Some((0, 0)), false, |x, _| CellView {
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
fn header_size_and_resize_payload() {
    let head: serde_json::Value = serde_json::from_str(r#"{"v":1,"cols":120,"rows":40}"#).unwrap();
    assert_eq!(size_of(&head), (120, 40));
    let none: serde_json::Value = serde_json::from_str(r#"{"v":1}"#).unwrap();
    assert_eq!(size_of(&none), (80, 24));
    assert_eq!(resize_of(&[100, 0, 30, 0]), Some((100, 30)));
    assert_eq!(resize_of(&[1, 2, 3]), None);
}
