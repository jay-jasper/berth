use berth_session::gate::ReplyGate;
use term_core::{TermEngine, Terminal};

const DSR: &[u8] = b"\x1b[6n";

#[test]
fn history_queries_are_not_answered() {
    let mut term = Terminal::new(80, 24);
    let mut gate = ReplyGate::new(100);
    assert!(gate.feed(&mut term, 0, DSR).is_empty());
    assert!(
        gate.feed(&mut term, 96, DSR).is_empty(),
        "ends exactly at history_end"
    );
}

#[test]
fn live_queries_are_answered() {
    let mut term = Terminal::new(80, 24);
    let mut gate = ReplyGate::new(0);
    assert_eq!(gate.feed(&mut term, 0, DSR), b"\x1b[1;1R");
}

#[test]
fn a_chunk_spanning_the_boundary_answers_only_its_live_part() {
    let mut term = Terminal::new(80, 24);
    let mut gate = ReplyGate::new(4);
    let mut bytes = DSR.to_vec();
    bytes.extend_from_slice(b"ab");
    bytes.extend_from_slice(DSR);
    // 0..4 是历史（第一个 DSR），4.. 是实时（"ab" 与第二个 DSR）。
    assert_eq!(gate.feed(&mut term, 0, &bytes), b"\x1b[1;3R");
}

#[test]
fn history_still_reaches_the_screen() {
    let mut term = Terminal::new(10, 2);
    let mut gate = ReplyGate::new(1000);
    gate.feed(&mut term, 0, b"hi");
    let grid = term.snapshot();
    assert_eq!(grid.cell(0, 0).text(), "h");
    assert_eq!(grid.cell(1, 0).text(), "i");
}

/// 重放历史时不再写一遍剪贴板：那会盖掉用户现在的内容。标题之类的照旧留着。
#[test]
fn replayed_clipboard_writes_are_dropped() {
    use term_core::TermEvent;
    let bytes = b"\x1b]2;title\x07\x1b]52;c;b2xk\x07\x1b]52;c;bmV3\x07";
    // 只有最后一条是新的（它有 12 个字节）。
    let mut gate = ReplyGate::new(bytes.len() as u64 - 12);
    let mut term = term_core::Terminal::new(20, 3);
    let mut events = Vec::new();
    gate.feed_events(&mut term, 0, bytes, &mut events);
    let clips: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            TermEvent::Clipboard { data, .. } => Some(data.as_slice()),
            _ => None,
        })
        .collect();
    assert_eq!(clips, [b"new"]);
    assert!(events.contains(&TermEvent::Title("title".into())));
}
