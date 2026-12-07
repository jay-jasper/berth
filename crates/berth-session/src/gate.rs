//! 重放的历史字节产生的终端应答不写回 PTY（规格 2.4：当初的终端已经应答过了）。

use term_core::TermEngine;

pub struct ReplyGate {
    history_end: u64,
}

impl ReplyGate {
    pub fn new(history_end: u64) -> ReplyGate {
        ReplyGate { history_end }
    }

    /// 喂一段输出：`offset` 是 `bytes[0]` 的绝对偏移。返回要写回 PTY 的应答（可能为空）。
    pub fn feed(&mut self, term: &mut dyn TermEngine, offset: u64, bytes: &[u8]) -> Vec<u8> {
        let mut events = Vec::new();
        let _ = term.take_replies();
        let history = (self.history_end.saturating_sub(offset)).min(bytes.len() as u64) as usize;
        let (old, live) = bytes.split_at(history);
        if !old.is_empty() {
            term.feed(old, &mut events);
            let _ = term.take_replies();
        }
        if live.is_empty() {
            return Vec::new();
        }
        term.feed(live, &mut events);
        term.take_replies()
    }
}
