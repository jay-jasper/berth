//! 重放的历史字节产生的终端应答不写回 PTY（规格 2.4：当初的终端已经应答过了）。

use term_core::{TermEngine, TermEvent};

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
        self.feed_events(term, offset, bytes, &mut events)
    }

    /// 同 `feed`，另把终端事件（标题、响铃）追加到 `events`。历史部分的事件也保留：标题按最后一次为准。
    /// 只有写剪贴板（OSC 52）的不要：那是当时的事，重放一遍会盖掉用户现在剪贴板里的东西。
    pub fn feed_events(
        &mut self,
        term: &mut dyn TermEngine,
        offset: u64,
        bytes: &[u8],
        events: &mut Vec<TermEvent>,
    ) -> Vec<u8> {
        let _ = term.take_replies();
        let history = (self.history_end.saturating_sub(offset)).min(bytes.len() as u64) as usize;
        let (old, live) = bytes.split_at(history);
        if !old.is_empty() {
            let before = events.len();
            term.feed(old, events);
            let replayed = events.split_off(before);
            events.extend(
                replayed
                    .into_iter()
                    .filter(|e| !matches!(e, TermEvent::Clipboard { .. })),
            );
            let _ = term.take_replies();
        }
        if live.is_empty() {
            return Vec::new();
        }
        term.feed(live, events);
        term.take_replies()
    }
}
