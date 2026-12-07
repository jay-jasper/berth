//! 大量输出（`yes`、`cat` 大文件）时的吞吐：滚动不能随网格大小搬运全部 cell。

use std::time::{Duration, Instant};

use term_core::{TermEngine, Terminal};

#[test]
fn scrolling_200k_lines_is_fast() {
    let data = "y\r\n".repeat(200_000);
    let mut term = Terminal::new(200, 60);
    let mut events = Vec::new();
    let start = Instant::now();
    for chunk in data.as_bytes().chunks(4096) {
        term.feed(chunk, &mut events);
    }
    let took = start.elapsed();
    // 修正前：70×50 的网格在 debug 构建里要 13 秒。按行指针滚动后应在 1 秒以内（debug，CI 留余量）。
    assert!(took < Duration::from_secs(3), "took {took:?}");
    let grid = term.snapshot();
    assert_eq!(grid.cell(0, grid.rows - 2).text(), "y");
}
