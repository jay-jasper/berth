use berth_ui_model::mirror::{Applied, ScreenMirror};
use term_core::{RenderGrid, TermEngine, Terminal};
use term_proto::msg::{
    DeltaOp, GridSize, RowPatch, RowsOp, Run, ScreenCursor, ScreenDelta, ScreenSnapshot, delta_op,
};
use term_proto::screen::{Subscription, Update, next_update};

/// 每喂一块就取一次更新；第一块之前先取一份快照。
fn stream(chunks: &[&[u8]], cols: u16, rows: u16) -> (Terminal, Vec<Update>) {
    let mut t = Terminal::new(cols, rows);
    let mut sub = Subscription::new();
    let mut out: Vec<Update> = next_update("p", &t, &mut sub).into_iter().collect();
    for c in chunks {
        t.feed(c, &mut Vec::new());
        out.extend(next_update("p", &t, &mut sub));
    }
    (t, out)
}

fn apply(m: &mut ScreenMirror, u: &Update) -> Applied {
    match u {
        Update::Snapshot(s) => m.apply_snapshot(s),
        Update::Delta(d) => m.apply_delta(d),
    }
}

fn same(a: &RenderGrid, b: &RenderGrid) -> bool {
    assert_eq!((a.cols, a.rows), (b.cols, b.rows));
    for y in 0..a.rows {
        for x in 0..a.cols {
            let (p, q) = (a.cell(x, y), b.cell(x, y));
            assert_eq!(
                (p.text(), p.fg(), p.bg(), p.bold(), p.inverse(), p.width()),
                (q.text(), q.fg(), q.bg(), q.bold(), q.inverse(), q.width()),
                "cell ({x}, {y})"
            );
        }
    }
    assert_eq!(a.cursor, b.cursor);
    true
}

#[test]
fn mirror_matches_terminal_after_snapshot_and_deltas() {
    let chunks: [&[u8]; 4] = [
        b"plain \x1b[31mred\x1b[1mbold\x1b[0m\r\n",
        "中文 e\u{301} \u{1f642}\r\n".as_bytes(),
        b"\x1b[7minv\x1b[0m\x1b[48;2;1;2;3mrgb\x1b[0m\x1b[2;3H",
        b"\x1b[2J\x1b[?25lafter-clear",
    ];
    let (term, updates) = stream(&chunks, 20, 4);
    let mut m = ScreenMirror::new();
    for u in &updates {
        assert_eq!(apply(&mut m, u), Applied::Ok);
    }
    assert!(same(m.grid().unwrap(), &term.snapshot()));
}

#[test]
fn mirror_matches_terminal_before_clear() {
    let chunks: [&[u8]; 2] = [
        b"plain \x1b[31mred\x1b[1mbold\x1b[0m\r\n",
        "中文 e\u{301} \u{1f642}\x1b[7minv".as_bytes(),
    ];
    let (term, updates) = stream(&chunks, 20, 4);
    let mut m = ScreenMirror::new();
    for u in &updates {
        assert_eq!(apply(&mut m, u), Applied::Ok);
    }
    assert!(same(m.grid().unwrap(), &term.snapshot()));
}

#[test]
fn delta_with_a_gap_or_before_snapshot_needs_snapshot() {
    let (_, updates) = stream(&[b"a", b"b", b"c"], 10, 2); // 快照、增量 1、2、3
    let mut m = ScreenMirror::new();
    assert_eq!(apply(&mut m, &updates[1]), Applied::NeedSnapshot); // 还没有快照
    assert_eq!(apply(&mut m, &updates[0]), Applied::Ok);
    assert_eq!(apply(&mut m, &updates[2]), Applied::NeedSnapshot); // 跳过了 seq 1
}

fn snapshot_10x2() -> ScreenSnapshot {
    let t = Terminal::new(10, 2);
    match next_update("p", &t, &mut Subscription::new()) {
        Some(Update::Snapshot(s)) => s,
        _ => unreachable!(),
    }
}

fn delta(seq: u64, cols: u32, rows: u32, ops: Vec<DeltaOp>) -> ScreenDelta {
    ScreenDelta {
        pane: "p".into(),
        seq,
        size: Some(GridSize { cols, rows }),
        ops,
    }
}

#[test]
fn unknown_delta_op_needs_snapshot() {
    let mut m = ScreenMirror::new();
    m.apply_snapshot(&snapshot_10x2());
    let d = delta(1, 10, 2, vec![DeltaOp { op: None }]);
    assert_eq!(m.apply_delta(&d), Applied::NeedSnapshot);
}

#[test]
fn size_mismatch_needs_snapshot() {
    let mut m = ScreenMirror::new();
    m.apply_snapshot(&snapshot_10x2());
    let d = delta(1, 12, 2, vec![]);
    assert_eq!(m.apply_delta(&d), Applied::NeedSnapshot);
}

#[test]
fn out_of_range_rows_and_runs_are_clipped() {
    let mut m = ScreenMirror::new();
    m.apply_snapshot(&snapshot_10x2());
    let run = |x: u32, text: &str, clusters: Vec<term_proto::msg::Cluster>| Run {
        x,
        text: text.into(),
        clusters,
        ..Default::default()
    };
    let rows = vec![
        RowPatch {
            y: 5,
            runs: vec![run(0, "far", vec![])],
            ..Default::default()
        },
        RowPatch {
            y: 0,
            runs: vec![
                run(8, "abcde", vec![]),
                run(
                    9,
                    "中",
                    vec![term_proto::msg::Cluster { bytes: 3, cells: 2 }],
                ),
            ],
            ..Default::default()
        },
    ];
    let d = delta(
        1,
        10,
        2,
        vec![
            DeltaOp {
                op: Some(delta_op::Op::Rows(RowsOp { rows })),
            },
            DeltaOp {
                op: Some(delta_op::Op::Cursor(ScreenCursor {
                    x: 40,
                    y: 9,
                    visible: true,
                    ..Default::default()
                })),
            },
        ],
    );
    assert_eq!(m.apply_delta(&d), Applied::Ok);
    let g = m.grid().unwrap();
    assert_eq!((g.cols, g.rows), (10, 2));
    assert_eq!(g.cell(8, 0).text(), "a");
    // 放不下的宽字符不写（第 9 列保持前一个 run 写的 "b"）。
    assert_eq!(g.cell(9, 0).text(), "b");
    assert!(g.cursor.is_none_or(|(x, y)| x < 10 && y < 2));
}

#[test]
fn reset_keeps_the_last_grid_but_rejects_deltas_until_a_snapshot() {
    let (_, updates) = stream(&[b"kept"], 10, 2); // 快照、增量 1
    let mut m = ScreenMirror::new();
    apply(&mut m, &updates[0]);
    apply(&mut m, &updates[1]);
    m.reset();
    assert!(
        m.grid().is_some(),
        "last picture is kept while reconnecting"
    );
    assert!(m.is_stale());
    // 新流上的增量（seq 2 正好接得上旧 seq）也不接受
    let next = ScreenDelta {
        seq: 2,
        ..delta_like(&updates[1])
    };
    assert_ne!(m.apply_delta(&next), Applied::Ok);
    assert_eq!(apply(&mut m, &updates[0]), Applied::Ok);
    assert!(!m.is_stale());
}

#[test]
fn only_the_first_failure_asks_for_a_snapshot() {
    let (_, updates) = stream(&[b"a", b"b", b"c"], 10, 2);
    let mut m = ScreenMirror::new();
    apply(&mut m, &updates[0]);
    assert_eq!(apply(&mut m, &updates[2]), Applied::NeedSnapshot); // 跳号
    assert_eq!(apply(&mut m, &updates[3]), Applied::Ignored); // 已经要过了
    assert_eq!(apply(&mut m, &updates[0]), Applied::Ok); // 快照到了
    assert_eq!(apply(&mut m, &updates[3]), Applied::NeedSnapshot); // 新的一次错乱
}

fn delta_like(u: &Update) -> ScreenDelta {
    match u {
        Update::Delta(d) => d.clone(),
        Update::Snapshot(_) => panic!("expected a delta"),
    }
}
