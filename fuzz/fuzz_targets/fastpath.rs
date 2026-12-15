//! 整串 ASCII 的快路径与逐个字符的慢路径结果相同：一个终端整段喂，另一个逐字节喂（只有一个字符的串走慢路径）。
#![no_main]

use libfuzzer_sys::fuzz_target;
use term_core::attach::attach_sequence;
use term_core::{TermEngine, TermEvent, Terminal};

/// 让快路径走得到的开头：普通的字、会改变写字方式的模式。
const PIECES: &[&str] = &[
    "the quick brown fox jumps over the lazy dog, twice over",
    "\x1b[4h",
    "\x1b[4l",
    "\x1b[?7l",
    "\x1b[?7h",
    "\x1b[?2027h",
    "\x1b[?2027l",
    "\x1b(0",
    "\x1b(B",
    "\x1bN",
    "\x1b*0",
    "\x1b[?69h\x1b[3;9s",
    "\x1b[2;4r",
    "\x1b[3b",
    "中文e\u{301}",
    "\x1b[2;30H",
    "\x1b[1;32m",
    "\x1b[m",
    "\r\n",
];

fuzz_target!(|data: &[u8]| {
    let Some((&size, rest)) = data.split_first() else {
        return;
    };
    let (cols, rows) = (1 + u16::from(size & 31), 1 + u16::from(size >> 5));
    let mut input = Vec::new();
    for chunk in rest.chunks(8) {
        if chunk[0] >= 0xE0 {
            input.extend_from_slice(PIECES[usize::from(chunk[0]) % PIECES.len()].as_bytes());
        } else {
            input.extend_from_slice(chunk);
        }
    }
    let (mut fast, mut slow) = (Terminal::new(cols, rows), Terminal::new(cols, rows));
    let (mut a, mut b) = (Vec::new(), Vec::new());
    fast.feed(&input, &mut a);
    for byte in input.chunks(1) {
        slow.feed(byte, &mut b);
    }
    // 铃声、标题、状态、目录是「一次 feed 只留最后一个」：喂法不同，个数本来就不同。
    let each = |e: &TermEvent| {
        !matches!(
            e,
            TermEvent::Bell | TermEvent::Title(_) | TermEvent::Status | TermEvent::Cwd { .. }
        )
    };
    a.retain(each);
    b.retain(each);
    assert_eq!(a, b);
    assert_eq!(fast.snapshot(), slow.snapshot());
    assert_eq!(fast.take_replies(), slow.take_replies());
    assert_eq!(fast.take_delta(), slow.take_delta());
    let rows = fast.scrollback().rows;
    assert_eq!(rows, slow.scrollback().rows);
    for i in 0..rows {
        assert_eq!(fast.history_row(i), slow.history_row(i));
    }
    assert_eq!(attach_sequence(&fast), attach_sequence(&slow));
});
