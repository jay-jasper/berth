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
