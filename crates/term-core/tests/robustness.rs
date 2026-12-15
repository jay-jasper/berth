//! 确定性健壮性测试：固定种子的 xorshift 生成随机字节、转义片段与 resize，
//! 断言不 panic、没有落单的宽字符半边、变化的行都被报告为脏行。
//! 夜间的 cargo-fuzz 在 S4（docs/11 第 1 节）。

use term_core::{CellWidth, RenderGrid, TermEngine, TermEvent, Terminal};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

const FRAGMENTS: &[&[u8]] = &[
    b"\x1b[",
    b"\x1b[?",
    b"\x1b]2;",
    b"\x1bP",
    b"\x1b\\",
    b"\x07",
    b"\x18",
    b"\x1b[2J",
    b"\x1b[1J",
    b"\x1b[H",
    b"\x1b[K",
    b"\x1b[1K",
    b"\x1b[X",
    b"\x1b[@",
    b"\x1b[P",
    b"\x1b[L",
    b"\x1b[M",
    b"\x1b[S",
    b"\x1b[T",
    b"\x1b[2;4r",
    b"\x1b[r",
    b"\x1bM",
    b"\x1bD",
    b"\x1bE",
    b"\x1b7",
    b"\x1b8",
    b"\x1bc",
    b"\x1b[38:2::1:2:3m",
    b"\x1b[48;5;4m",
    b"\x1b[7m",
    b"\x1b[m",
    b"\x1b[?25l",
    b"\x1b[?25h",
    b"\x1b[6n",
    b"\x1b]8;;http://a/\x1b\\",
    b"\x1b]8;id=1;http://b/\x07",
    b"\x1b]8;;\x07",
    b"\x1b]4;1;?\x07",
    b"\x1b]133;D;1\x07",
    b"\x1b]52;c;aGk=\x07",
    "中".as_bytes(),
    "文字".as_bytes(),
    "😀".as_bytes(),
    "e\u{301}".as_bytes(),
    "\u{200D}".as_bytes(),
    "\u{FE0F}".as_bytes(),
    b"\r\n",
    b"\r",
    b"\n",
    b"\t",
    b"\x08",
    b"abc",
    b" ",
    b";",
    b":",
    b"0",
    b"1",
    b"7",
    b"65535",
    b"A",
    b"B",
    b"C",
    b"D",
    b"G",
    b"H",
    b"d",
    b"m",
];

const COLS: &[u16] = &[0, 1, 2, 3, 5, 8, 20, 80, 2000];
const ROWS: &[u16] = &[0, 1, 2, 3, 5, 10, 24];

fn row(g: &RenderGrid, y: u16) -> &[term_core::RenderCell] {
    let cols = g.cols as usize;
    &g.cells[y as usize * cols..(y as usize + 1) * cols]
}

/// 检查不变量，并把 `prev` 更新为当前快照。
fn check(t: &mut Terminal, prev: &mut RenderGrid, step: usize) {
    let g = t.snapshot();
    assert_eq!((g.cols, g.rows), t.size(), "step {step}");
    // 滚动历史守住上限。
    let history = t.scrollback();
    assert!(history.bytes <= history.limit, "step {step}: {history:?}");
    assert_eq!(g.cells.len(), g.cols as usize * g.rows as usize);
    let (cx, cy) = t.cursor();
    assert!(
        cx < g.cols && cy < g.rows,
        "step {step}: cursor ({cx},{cy})"
    );

    for y in 0..g.rows {
        let cells = row(&g, y);
        for (x, cell) in cells.iter().enumerate() {
            let ok = match cell.width() {
                CellWidth::Narrow => true,
                CellWidth::WideHead => {
                    cells.get(x + 1).map(|c| c.width()) == Some(CellWidth::WideTail)
                }
                CellWidth::WideTail => x > 0 && cells[x - 1].width() == CellWidth::WideHead,
            };
            assert!(ok, "step {step}: orphan wide half at ({x},{y})");
            // 格子里的链接编号要么是 0，要么在表里查得到。
            assert!(
                cell.link() == 0 || t.link(cell.link()).is_some(),
                "step {step}: dangling link {} at ({x},{y})",
                cell.link()
            );
        }
    }

    let dirty = t.take_delta().map(|d| d.dirty_rows).unwrap_or_default();
    assert!(dirty.iter().all(|&y| y < g.rows), "step {step}");
    if (g.cols, g.rows) == (prev.cols, prev.rows) {
        for y in 0..g.rows {
            if row(&g, y) != row(prev, y) {
                assert!(
                    dirty.contains(&y),
                    "step {step}: row {y} changed, not dirty"
                );
            }
        }
        if g.cursor != prev.cursor {
            assert!(!dirty.is_empty(), "step {step}: cursor moved, no delta");
        }
    } else {
        assert_eq!(dirty.len(), g.rows as usize, "step {step}: resize");
    }
    *prev = g;
}

#[test]
fn random_input_keeps_invariants() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    // 上限设小一点，让「放不下、丢最旧的」这条路也走到。
    let mut t = Terminal::with_scrollback(20, 5, 2048);
    let mut events = Vec::new();
    let mut chunk = Vec::new();
    let mut row_buf = Vec::new();
    let _ = t.take_delta();
    let mut prev = t.snapshot();
    let mut fed = 0;
    let mut step = 0;
    while fed < 300_000 {
        step += 1;
        if rng.below(40) == 0 {
            t.resize(rng.pick(COLS), rng.pick(ROWS));
        } else {
            chunk.clear();
            for _ in 0..1 + rng.below(24) {
                if rng.below(4) == 0 {
                    chunk.push(rng.next() as u8);
                } else {
                    chunk.extend_from_slice(rng.pick(FRAGMENTS));
                }
            }
            // 随机切成两次 feed，覆盖序列跨块的情况。
            let cut = rng.below(chunk.len() as u64 + 1) as usize;
            events.clear();
            t.feed(&chunk[..cut], &mut events);
            t.feed(&chunk[cut..], &mut events);
            // 铃声、标题、状态、目录是「一次 feed 只留最后一个」的：这里 feed 了两次，各至多两个。
            // 标记、通知、剪贴板逐条给，数量随输入增长——但不会比输入的字节还多。
            let count = |f: fn(&TermEvent) -> bool| events.iter().filter(|e| f(e)).count();
            assert!(count(|e| matches!(e, TermEvent::Bell)) <= 2, "step {step}");
            assert!(
                count(|e| matches!(e, TermEvent::Title(_))) <= 2,
                "step {step}"
            );
            assert!(
                count(|e| matches!(e, TermEvent::Status)) <= 2,
                "step {step}"
            );
            assert!(
                count(|e| matches!(e, TermEvent::Cwd { .. })) <= 2,
                "step {step}"
            );
            assert!(
                events.len() <= chunk.len(),
                "step {step}: {} events",
                events.len()
            );
            fed += chunk.len();
        }
        assert!(t.take_replies().len() <= 4096, "step {step}");
        check(&mut t, &mut prev, step);
        let y = rng.below(prev.rows as u64) as u16;
        t.snapshot_row(y, &mut row_buf);
        assert_eq!(row_buf, row(&prev, y), "step {step}");
    }
}

/// 整串 ASCII 的快路径与逐个字符的慢路径结果相同：一个终端整段喂，另一个逐字节喂
///（只有一个字符的串走慢路径）。
#[test]
fn runs_of_ascii_behave_like_single_characters() {
    const EXTRA: &[&[u8]] = &[
        b"hello, world",
        b"a line that is longer than any of the screens used here",
        b"xy",
        b"\x1b[4h",
        b"\x1b[4l",
        b"\x1b[?7l",
        b"\x1b[?7h",
        b"\x1b[?2027h",
        b"\x1b[?2027l",
        b"\x1b(0",
        b"\x1b(B",
        b"\x1b*0\x1bN",
        b"\x1b[?69h\x1b[3;9s",
        b"\x1b[?69l",
        b"\x1b[3b",
        b"\x1b[2;12H",
        "\u{4E2D}\u{6587}".as_bytes(),
        "e\u{301}".as_bytes(),
    ];
    let mut rng = Rng(0x51_7C_C1_B7_27_22_0A_95);
    for round in 0..400 {
        let (cols, rows) = (rng.pick(COLS), rng.pick(ROWS));
        let mut fast = Terminal::new(cols, rows);
        let mut slow = Terminal::new(cols, rows);
        let mut events = Vec::new();
        for step in 0..40 {
            let mut chunk = Vec::new();
            for _ in 0..1 + rng.below(8) {
                chunk.extend_from_slice(match rng.below(3) {
                    0 => rng.pick(FRAGMENTS),
                    _ => rng.pick(EXTRA),
                });
            }
            fast.feed(&chunk, &mut events);
            chunk.iter().for_each(|b| slow.feed(&[*b], &mut events));
            let at = format!(
                "round {round} step {step}: {:?}",
                String::from_utf8_lossy(&chunk)
            );
            assert_eq!(fast.snapshot(), slow.snapshot(), "{at}");
            assert_eq!(fast.take_replies(), slow.take_replies(), "{at}");
            assert_eq!(fast.take_delta(), slow.take_delta(), "{at}");
            assert_eq!(
                term_core::attach::attach_sequence(&fast),
                term_core::attach::attach_sequence(&slow),
                "{at}"
            );
        }
        let rows = fast.scrollback().rows;
        assert_eq!(rows, slow.scrollback().rows);
        assert!((0..rows).all(|i| fast.history_row(i) == slow.history_row(i)));
    }
}
