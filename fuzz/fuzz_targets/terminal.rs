//! 整个终端：任意的输出、改尺寸、取应答交替进行，不 panic，并且每一步之后屏幕都是自洽的
//!（和 crates/term-core/tests/robustness.rs 同一组不变量）。
#![no_main]

use libfuzzer_sys::fuzz_target;
use term_core::{CellWidth, RenderCell, RenderGrid, TermEngine, Terminal};

fn row(g: &RenderGrid, y: u16) -> &[RenderCell] {
    let cols = g.cols as usize;
    &g.cells[y as usize * cols..(y as usize + 1) * cols]
}

fn check(t: &mut Terminal, prev: &mut RenderGrid) {
    let g = t.snapshot();
    assert_eq!((g.cols, g.rows), t.size());
    let history = t.scrollback();
    assert!(history.bytes <= history.limit, "{history:?}");
    assert_eq!(g.cells.len(), g.cols as usize * g.rows as usize);
    let (cx, cy) = t.cursor();
    assert!(
        cx < g.cols && cy < g.rows,
        "cursor ({cx},{cy}) in {}x{}",
        g.cols,
        g.rows
    );
    for y in 0..g.rows {
        let cells = row(&g, y);
        for (x, cell) in cells.iter().enumerate() {
            let ok = match cell.width() {
                CellWidth::Narrow => true,
                CellWidth::WideHead => {
                    cells.get(x + 1).map(RenderCell::width) == Some(CellWidth::WideTail)
                }
                CellWidth::WideTail => x > 0 && cells[x - 1].width() == CellWidth::WideHead,
            };
            assert!(ok, "orphan wide half at ({x},{y})");
            assert!(
                cell.link() == 0 || t.link(cell.link()).is_some(),
                "dangling link at ({x},{y})"
            );
        }
    }
    let dirty = t.take_delta().map(|d| d.dirty_rows).unwrap_or_default();
    assert!(dirty.iter().all(|&y| y < g.rows));
    if (g.cols, g.rows) == (prev.cols, prev.rows) {
        for y in 0..g.rows {
            assert!(
                row(&g, y) == row(prev, y) || dirty.contains(&y),
                "row {y} changed, not dirty"
            );
        }
        assert!(
            g.cursor == prev.cursor || !dirty.is_empty(),
            "cursor moved, no delta"
        );
    } else {
        assert_eq!(dirty.len(), g.rows as usize, "resize marks every row");
    }
    *prev = g;
}

fuzz_target!(|data: &[u8]| {
    let mut t = Terminal::with_scrollback(20, 6, 4096);
    let mut events = Vec::new();
    let mut row_buf = Vec::new();
    let _ = t.take_delta();
    let mut prev = t.snapshot();
    let mut rest = data;
    // 输入是一串操作：0xFF c r = 改尺寸（包括 0 和很大的值），否则这个字节是接下来一块输出的长度。
    while let Some((&op, tail)) = rest.split_first() {
        rest = tail;
        if op == 0xFF {
            let Some((size, tail)) = rest.split_first_chunk::<2>() else {
                break;
            };
            rest = tail;
            // 大多数是小屏幕；最高的几个值放大，覆盖超过上限的尺寸。每一步都要整屏检查，
            // 所以宽和高不同时取大值（1024×512 的屏幕一步要 2 毫秒，模糊器会陷在里面）。
            let scale = |b: u8| match b {
                0..=0xF7 => u16::from(b % 62),
                _ => u16::from(b) * 40,
            };
            let (mut cols, mut rows) = (scale(size[0]), scale(size[1]));
            if cols > 64 {
                rows %= 9;
            } else if rows > 64 {
                cols %= 9;
            }
            t.resize(cols, rows);
        } else {
            let n = (usize::from(op) + 1).min(rest.len());
            let (chunk, tail) = rest.split_at(n);
            rest = tail;
            events.clear();
            t.feed(chunk, &mut events);
        }
        // 应答由程序的输出触发，不能无限长（一次最多喂 255 字节）。
        assert!(t.take_replies().len() <= 16 * 1024);
        check(&mut t, &mut prev);
        if prev.rows > 0 {
            let y = u16::from(op) % prev.rows;
            t.snapshot_row(y, &mut row_buf);
            assert!(row_buf == row(&prev, y));
        }
    }
});
