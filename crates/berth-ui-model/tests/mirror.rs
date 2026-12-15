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
            // 整格相等：文字、宽度、全部样式、链接编号。
            assert_eq!(p, q, "cell ({x}, {y})");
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
        ..Default::default()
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

// S4a：新的属性、超链接、光标样式都经协议到镜像。
#[test]
fn every_attribute_link_and_cursor_style_reaches_the_mirror() {
    let chunks: [&[u8]; 4] = [
        b"\x1b[2mf\x1b[0;3mi\x1b[0;5mb\x1b[0;8mh\x1b[0;9ms\x1b[0;53mo\x1b[0m",
        b"\x1b[4mu\x1b[21md\x1b[4:3;58:5:196mc\x1b[4:4;58:2::1:2:3mt\x1b[4:5ma\x1b[0m\r\n",
        b"\x1b]8;id=doc;https://example.com/a\x1b\\link\x1b]8;;\x1b\\ plain \x1b]8;;http://two/\x07two\x1b]8;;\x07",
        b"\x1b[5 q",
    ];
    let (term, updates) = stream(&chunks, 30, 3);
    let mut m = ScreenMirror::new();
    for u in &updates {
        assert_eq!(apply(&mut m, u), Applied::Ok);
    }
    let grid = m.grid().unwrap();
    assert!(same(grid, &term.snapshot()));
    // 属性确实到了（不只是两边都没有）。
    assert!(grid.cell(0, 0).faint() && grid.cell(1, 0).italic() && grid.cell(4, 0).strike());
    assert_eq!(grid.cell(8, 0).underline(), term_core::Underline::Curly);
    assert_eq!(
        grid.cell(8, 0).underline_color(),
        term_core::Color::Indexed(196)
    );
    // 链接：编号能查到地址；没有链接的格查不到。
    assert_eq!(
        m.link(grid.cell(0, 1).link()),
        Some("https://example.com/a")
    );
    assert_eq!(m.link(grid.cell(11, 1).link()), Some("http://two/"));
    assert_eq!(m.link(grid.cell(5, 1).link()), None);
    // 光标样式。
    assert_eq!(m.cursor_style(), (term_core::CursorShape::Bar, true));
}

#[test]
fn links_arrive_with_deltas_and_are_replaced_by_snapshots() {
    let mut t = Terminal::new(20, 2);
    let mut sub = Subscription::new();
    let mut m = ScreenMirror::new();
    let pump = |t: &Terminal, m: &mut ScreenMirror, sub: &mut Subscription| {
        if let Some(u) = next_update("p", t, sub) {
            assert_eq!(apply(m, &u), Applied::Ok);
        }
    };
    pump(&t, &mut m, &mut sub);
    // 增量里新出现的链接。
    t.feed(b"\x1b]8;;http://a/\x07A\x1b]8;;\x07", &mut Vec::new());
    pump(&t, &mut m, &mut sub);
    let id = m.grid().unwrap().cell(0, 0).link();
    assert_eq!(m.link(id), Some("http://a/"));
    // 没带链接的增量不清掉已知的链接。
    t.feed(b" more", &mut Vec::new());
    pump(&t, &mut m, &mut sub);
    assert_eq!(m.link(id), Some("http://a/"));
    // 屏幕清了之后的快照：链接表跟着换新。
    t.feed(b"\x1b[2J", &mut Vec::new());
    sub.force_snapshot();
    pump(&t, &mut m, &mut sub);
    assert_eq!(m.link(id), None);
}

#[test]
fn reverse_video_alone_makes_a_frame() {
    let (_, updates) = stream(&[b"x", b"\x1b[?5h", b"\x1b[?5h", b"\x1b[?5l"], 10, 2);
    // 快照、写字、开、（重复开：没有帧）、关。
    assert_eq!(updates.len(), 4);
    let mut m = ScreenMirror::new();
    let seen: Vec<bool> = updates
        .iter()
        .map(|u| {
            assert_eq!(apply(&mut m, u), Applied::Ok);
            m.reverse_video()
        })
        .collect();
    assert_eq!(seen, [false, false, true, false]);
}

#[test]
fn mouse_level_follows_the_program() {
    let (_, updates) = stream(&[b"\x1b[?1000h", b"\x1b[?1003h", b"\x1b[?1003l"], 10, 2);
    let mut m = ScreenMirror::new();
    let seen: Vec<u32> = updates
        .iter()
        .map(|u| {
            assert_eq!(apply(&mut m, u), Applied::Ok);
            m.mouse()
        })
        .collect();
    assert_eq!(seen, [0, 1, 3, 0]);
}

// ---- 终审的修正 ----

fn link_count(u: &Update) -> usize {
    match u {
        Update::Snapshot(s) => s.links.len(),
        Update::Delta(d) => d.links.len(),
    }
}

#[test]
fn a_link_is_sent_once_per_subscription_not_once_per_frame() {
    let mut t = Terminal::new(20, 2);
    let mut sub = Subscription::new();
    let mut m = ScreenMirror::new();
    fn step(t: &mut Terminal, sub: &mut Subscription, m: &mut ScreenMirror, bytes: &[u8]) -> usize {
        t.feed(bytes, &mut Vec::new());
        let u = next_update("p", t, sub).expect("a frame");
        assert_eq!(apply(m, &u), Applied::Ok);
        link_count(&u)
    }
    assert_eq!(
        step(
            &mut t,
            &mut sub,
            &mut m,
            b"\x1b]8;;http://a/\x07A\x1b]8;;\x07"
        ),
        1
    );
    // 带链接的那一行又变了：行重发，链接的定义不重发；镜像仍然查得到。
    assert_eq!(step(&mut t, &mut sub, &mut m, b"x"), 0);
    assert_eq!(step(&mut t, &mut sub, &mut m, b"y"), 0);
    let id = m.grid().unwrap().cell(0, 0).link();
    assert_eq!(m.link(id), Some("http://a/"));
    // 新的链接只发新的那一条。
    assert_eq!(
        step(
            &mut t,
            &mut sub,
            &mut m,
            b"\x1b]8;;http://b/\x07B\x1b]8;;\x07"
        ),
        1
    );
    // 快照重来：屏幕上用到的都带上。
    sub.force_snapshot();
    assert_eq!(step(&mut t, &mut sub, &mut m, b"z"), 2);
}

#[test]
fn a_recycled_link_id_is_sent_again_with_its_new_target() {
    // 链接表满了之后，没人用的编号会被回收给新的链接：同一个编号、不同的地址，必须重发。
    let mut t = Terminal::new(40, 2);
    let mut sub = Subscription::new();
    let mut m = ScreenMirror::new();
    let mut feed = |t: &mut Terminal, m: &mut ScreenMirror, bytes: &[u8]| {
        t.feed(bytes, &mut Vec::new());
        if let Some(u) = next_update("p", t, &mut sub) {
            assert_eq!(apply(m, &u), Applied::Ok);
        }
    };
    // 每次在同一格上换一个新链接（旧的就没人用了）。表满之后旧编号被回收：同一个编号、新的地址。
    let mut seen = std::collections::HashSet::new();
    for n in 0..20_000 {
        let bytes = format!("\x1b[H\x1b]8;;http://n/{n}\x07B\x1b]8;;\x07");
        feed(&mut t, &mut m, bytes.as_bytes());
        let id = m.grid().unwrap().cell(0, 0).link();
        let want = format!("http://n/{n}");
        assert_eq!(m.link(id), Some(want.as_str()), "link {n} (id {id})");
        if !seen.insert(id) {
            return; // 这个编号以前给过别的链接：镜像拿到的是新的地址
        }
    }
    panic!("no link id was ever recycled; the test no longer exercises reuse");
}

#[test]
fn program_colors_and_key_release_reach_the_mirror() {
    let chunks: [&[u8]; 5] = [
        b"\x1b]11;rgb:10/20/30\x07\x1b]4;1;#aabbcc\x07",
        b"\x1b]104\x07",
        b"\x1b]111\x07",
        b"\x1b[>3u",
        b"\x1b[<u",
    ];
    let (_, updates) = stream(&chunks, 10, 2);
    // 每一步都只改了颜色或键盘标志：也各有一帧。
    assert_eq!(updates.len(), 6);
    let mut m = ScreenMirror::new();
    let mut seen = Vec::new();
    for u in &updates {
        assert_eq!(apply(&mut m, u), Applied::Ok);
        let c = m.colors();
        seen.push((c.bg, c.palette.len(), m.key_release()));
    }
    assert_eq!(
        seen,
        [
            (None, 0, false),
            (Some(0x10_20_30), 1, false),
            (Some(0x10_20_30), 0, false),
            (None, 0, false),
            (None, 0, true),
            (None, 0, false),
        ]
    );
    // 快照也带着：新订阅一上来就是对的。
    let mut t = Terminal::new(10, 2);
    t.feed(b"\x1b]10;#010203\x07\x1b[>2u", &mut Vec::new());
    let Some(u) = next_update("p", &t, &mut Subscription::new()) else {
        panic!("snapshot");
    };
    let mut m = ScreenMirror::new();
    apply(&mut m, &u);
    assert_eq!((m.colors().fg, m.key_release()), (Some(0x01_02_03), true));
}

#[test]
fn a_color_delta_carries_only_what_changed() {
    // 终审：程序设满调色板之后每帧只改一项，增量里也只有那一项（不是整张表）。
    let mut t = Terminal::new(10, 2);
    let mut sub = Subscription::new();
    let mut m = ScreenMirror::new();
    let mut all = String::new();
    for n in 0..=255 {
        all.push_str(&format!("\x1b]4;{n};#0000{n:02x}\x07"));
    }
    all.push_str("\x1b]10;#111111\x07");
    let mut step = |bytes: &[u8], sub: &mut Subscription, m: &mut ScreenMirror| {
        t.feed(bytes, &mut Vec::new());
        let u = next_update("p", &t, sub).expect("a frame");
        assert_eq!(apply(m, &u), Applied::Ok);
        match u {
            Update::Delta(d) => d.colors.expect("colors changed"),
            Update::Snapshot(s) => s.colors.unwrap_or_default(),
        }
    };
    step(b"", &mut sub, &mut m);
    let first = step(all.as_bytes(), &mut sub, &mut m);
    assert_eq!((first.palette.len(), first.fg), (256, Some(0x11_11_11)));
    // 改一项。
    let one = step(b"\x1b]4;7;#abcdef\x07", &mut sub, &mut m);
    assert_eq!((one.palette.len(), one.cleared.len(), one.fg), (1, 0, None));
    assert_eq!(m.colors().palette.len(), 256);
    assert_eq!(m.colors().palette[7].rgb, 0xab_cd_ef);
    // 还原一项与前景：只列被还原的。
    let reset = step(b"\x1b]104;9\x07\x1b]110\x07", &mut sub, &mut m);
    assert_eq!(
        (reset.palette.len(), reset.cleared.clone()),
        (0, vec![256, 9])
    );
    assert_eq!((m.colors().palette.len(), m.colors().fg), (255, None));
    assert!(m.colors().palette.iter().all(|p| p.index != 9));
    // 镜像里的表一直按编号升序、没有越界的项。
    assert!(
        m.colors()
            .palette
            .windows(2)
            .all(|w| w[0].index < w[1].index)
    );
}

// ---- S4c：图片 ----

#[test]
fn image_placements_follow_the_terminal_and_are_not_repeated() {
    use term_core::graphics::{ImageError, ImageHost, LoadRequest, LoadedImage};
    struct Host;
    impl ImageHost for Host {
        fn load(&mut self, r: &LoadRequest<'_>) -> Result<LoadedImage, ImageError> {
            Ok(LoadedImage {
                handle: 5,
                width: r.width,
                height: r.height,
                bytes: 1,
            })
        }
        fn free(&mut self, _: u64) {}
    }
    let mut t = Terminal::new(10, 4);
    t.set_cell_pixels(10, 20);
    t.set_image_host(Some(Box::new(Host)), 1 << 20);
    let mut sub = Subscription::new();
    let mut m = ScreenMirror::new();
    let mut step = |t: &mut Terminal, m: &mut ScreenMirror, bytes: &[u8]| {
        t.feed(bytes, &mut Vec::new());
        let u = next_update("p", t, &mut sub).expect("a frame");
        assert_eq!(apply(m, &u), Applied::Ok);
        match u {
            Update::Snapshot(s) => s.images.is_some(),
            Update::Delta(d) => d.images.is_some(),
        }
    };
    assert!(!step(&mut t, &mut m, b""));
    assert!(step(
        &mut t,
        &mut m,
        b"\x1b[2;3H\x1b_Ga=T,s=10,v=40,f=24;\x1b\\"
    ));
    let at = |m: &ScreenMirror| {
        m.images()
            .iter()
            .map(|p| (p.handle, p.col, p.row))
            .collect::<Vec<_>>()
    };
    assert_eq!(at(&m), [(5, 2, 1)]);
    // 没动的不重发；滚动之后发新的位置；清掉之后发空的一份。
    assert!(!step(&mut t, &mut m, b"x"));
    assert!(step(&mut t, &mut m, b"\x1b[4;1H\n\n"));
    assert_eq!(at(&m), [(5, 2, -1)]);
    assert!(step(&mut t, &mut m, b"\x1b[2J"));
    assert!(m.images().is_empty());
}
