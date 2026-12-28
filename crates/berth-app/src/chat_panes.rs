//! 窗口里的 Chat pane（C4 第 9 项）：问 daemon 要卡片（`ChatRead`，只要上次之后变了的），拼成卡片视图交给 shell。
//! 卡片变了 daemon 会把它画进 pane 的终端：那个 pane 来了新的屏幕就再问一次（同一时间每个 pane 只问一个）。

use std::collections::HashMap;

use berth_shell::nsh::chat_view::{ChatCardView, ChatKind, ChatView};
use term_proto::msg::{ChatCard, ChatCardKind, ChatReply};

/// 窗口里最多显示几张卡片（更早的在 pane 的终端里照样能翻到）。
const SHOWN: usize = 300;

/// 一个 Chat pane 拿到的卡片。
#[derive(Default)]
pub struct Cache {
    seq: u64,
    cards: Vec<ChatCard>,
    /// 每张卡片转好的样子（只在卡片变了时重转；`None` = 不显示的）。
    views: Vec<Option<ChatCardView>>,
    busy: bool,
    ended: String,
    /// 正在问；问的时候又变了（回来之后再问一次）。
    pub asking: bool,
    pub again: bool,
}

impl Cache {
    pub fn after(&self) -> u64 {
        self.seq
    }

    /// 并进一次回答：按卡片的编号放（改过的卡片换掉）。
    pub fn merge(&mut self, r: ChatReply) {
        for c in r.cards {
            let i = usize::try_from(c.index).unwrap_or(usize::MAX);
            // 编号是 daemon 一张一张往后排的；跳得太远的不要（不让一个坏编号撑爆内存）。
            if i > self.cards.len() + 10_000 {
                continue;
            }
            if i >= self.cards.len() {
                self.cards.resize_with(i + 1, ChatCard::default);
                self.views.resize_with(i + 1, || None);
            }
            self.views[i] = (c.kind != ChatCardKind::Unknown as i32).then(|| card(&c));
            self.cards[i] = c;
        }
        self.seq = self.seq.max(r.seq);
        self.busy = r.busy;
        self.ended = r.ended;
    }

    /// 窗口里显示的：最近 `SHOWN` 张（很长的对话不每次都比较、重建全部卡片）。
    pub fn view(&self, pane: &str) -> ChatView {
        // 从后往前取最近的 SHOWN 张再拷贝（不拷全部）。
        let mut shown: Vec<ChatCardView> = self
            .views
            .iter()
            .rev()
            .flatten()
            .take(SHOWN)
            .cloned()
            .collect();
        shown.reverse();
        ChatView {
            pane: pane.to_string(),
            cards: shown,
            busy: self.busy,
            ended: clean(&self.ended),
        }
    }
}

/// 卡片状态的关键字（daemon 给的）显示成这样；别的照原样。
pub fn status_text(s: &str) -> String {
    match s {
        "allowed" => berth_i18n::tr!("已允许").to_string(),
        "rejected" => berth_i18n::tr!("已拒绝").to_string(),
        "cancelled" => berth_i18n::tr!("已取消").to_string(),
        "answered" => berth_i18n::tr!("已回答").to_string(),
        "declined" => berth_i18n::tr!("已谢绝").to_string(),
        other => other.to_string(),
    }
}

/// agent 给的字：去掉控制字符（留换行、制表）与改变方向的字符（不让它把危险的部分藏起来）。
fn clean(s: &str) -> String {
    let bidi = |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    s.chars()
        .filter(|c| (*c == '\n' || *c == '\t' || !c.is_control()) && !bidi(*c))
        .collect()
}

fn card(c: &ChatCard) -> ChatCardView {
    let kind = match ChatCardKind::try_from(c.kind).unwrap_or(ChatCardKind::Note) {
        ChatCardKind::User => ChatKind::User,
        ChatCardKind::Agent => ChatKind::Agent,
        ChatCardKind::Thought => ChatKind::Thought,
        ChatCardKind::Tool => ChatKind::Tool,
        ChatCardKind::Plan => ChatKind::Plan,
        ChatCardKind::Permission => ChatKind::Permission,
        ChatCardKind::Note | ChatCardKind::Unknown => ChatKind::Note,
    };
    ChatCardView {
        kind,
        title: clean(&c.title),
        text: clean(&c.text),
        status: status_text(&clean(&c.status)),
        feed: c.feed,
    }
}

/// 各 Chat pane 的卡片。
pub type Caches = HashMap<String, Cache>;

#[cfg(test)]
mod tests {
    use super::*;

    fn card(index: u64, seq: u64, kind: ChatCardKind, text: &str) -> ChatCard {
        ChatCard {
            index,
            seq,
            kind: kind as i32,
            text: text.into(),
            ..Default::default()
        }
    }

    /// 很长的对话：窗口里只放最近 SHOWN 张。
    #[test]
    fn long_chats_show_the_latest_cards() {
        let mut c = Cache::default();
        let cards = (0..SHOWN as u64 + 20)
            .map(|i| card(i, i + 1, ChatCardKind::Agent, &format!("m{i}")))
            .collect();
        c.merge(ChatReply {
            cards,
            seq: 999,
            ..Default::default()
        });
        let v = c.view("p");
        assert_eq!(v.cards.len(), SHOWN);
        assert_eq!(v.cards.last().unwrap().text, format!("m{}", SHOWN + 19));
    }

    #[test]
    fn replies_are_merged_by_card_index() {
        let mut c = Cache::default();
        c.merge(ChatReply {
            cards: vec![
                card(0, 1, ChatCardKind::User, "hi"),
                card(1, 2, ChatCardKind::Agent, "hel"),
            ],
            seq: 2,
            busy: true,
            ..Default::default()
        });
        assert_eq!(c.after(), 2);
        // 第二张接着长了；来了第三张。
        c.merge(ChatReply {
            cards: vec![
                card(1, 3, ChatCardKind::Agent, "hello\u{202e}"),
                card(2, 4, ChatCardKind::Tool, "ls"),
            ],
            seq: 4,
            ..Default::default()
        });
        let v = c.view("p1");
        let texts: Vec<_> = v.cards.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["hi", "hello", "ls"]);
        assert_eq!(v.cards[2].kind, ChatKind::Tool);
        assert!(!v.busy && c.after() == 4);
        // 坏编号不撑爆。
        c.merge(ChatReply {
            cards: vec![card(u64::MAX, 5, ChatCardKind::Agent, "x")],
            seq: 5,
            ..Default::default()
        });
        assert_eq!(c.view("p1").cards.len(), 3);
    }
}
