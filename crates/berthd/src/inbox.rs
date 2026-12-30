//! 收件箱（S2 规格 5.5、5.7）：最近 500 条注意力事件的环形表、去重、不可信文本的清洗与限速，
//! 以及由 agent 状态变化生成条目。纯逻辑；daemon 把 `Change` 写进状态补丁。

use berth_i18n::tr;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use term_proto::msg::{
    AgentBlockedKind, AgentState, AttentionItem, AttentionKind, AttentionOrigin, NotifyEvent,
    PaneStatus, StatusSource,
};

/// 环形表的容量。
pub const CAP: usize = 500;
/// 标题、正文的长度上限（字符）。
pub const TEXT_MAX: usize = 256;
/// 来自终端输出的通知：每个 pane 这么久至多一条。
pub const TERM_INTERVAL: Duration = Duration::from_secs(10);

/// 要加进收件箱的一条。
#[derive(Clone, Debug, PartialEq)]
pub struct NewItem {
    pub pane: String,
    pub kind: AttentionKind,
    pub title: String,
    pub body: String,
    pub origin: AttentionOrigin,
    pub turn: u64,
}

/// 收件箱的变化（写进状态补丁）。
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Upsert(AttentionItem),
    Remove(u64),
}

#[derive(Debug, Default)]
pub struct Inbox {
    items: VecDeque<AttentionItem>,
    next_id: u64,
    /// 状态条目的去重键：(pane, turn, kind)。
    seen: HashSet<(String, u64, i32)>,
    /// 每个 pane 上一条终端输出通知的时间。
    last_term: HashMap<String, Instant>,
}

/// 去掉控制字符（换行、制表符变空格），截到 `max` 个字符。
pub fn sanitize(s: &str, max: usize) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() => None,
            // 双向文字控制与零宽字符：能让显示出来的文字和实际内容不一样。
            '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}' => None,
            c => Some(c),
        })
        .take(max)
        .collect()
}

impl Inbox {
    pub fn push(&mut self, item: NewItem, now: Instant, wall_ms: u64) -> Vec<Change> {
        match item.kind {
            AttentionKind::Blocked | AttentionKind::TurnDone | AttentionKind::Error => {
                let key = (item.pane.clone(), item.turn, item.kind as i32);
                if !self.seen.insert(key) {
                    return Vec::new();
                }
            }
            _ => {}
        }
        // 来自终端输出的（通知与 OSC 7501 带来的状态条目）每 pane 10 秒至多一条（规格 5.7）。
        if item.origin == AttentionOrigin::TerminalOutput {
            if self
                .last_term
                .get(&item.pane)
                .is_some_and(|t| now.saturating_duration_since(*t) < TERM_INTERVAL)
            {
                return Vec::new();
            }
            self.last_term.insert(item.pane.clone(), now);
        }
        self.next_id += 1;
        let it = AttentionItem {
            id: self.next_id,
            pane: item.pane,
            kind: item.kind as i32,
            title: sanitize(&item.title, TEXT_MAX),
            body: sanitize(&item.body, TEXT_MAX),
            origin: item.origin as i32,
            created_unix_ms: wall_ms,
            read: false,
            turn: item.turn,
        };
        let mut out = Vec::new();
        while self.items.len() >= CAP {
            if let Some(old) = self.items.pop_front() {
                out.push(Change::Remove(old.id));
            }
        }
        self.items.push_back(it.clone());
        out.push(Change::Upsert(it));
        out
    }

    /// pane 换了进程，回合从头数：以前去过重的不算。
    pub fn forget_turns(&mut self, pane: &str) {
        self.seen.retain(|(p, ..)| p != pane);
    }

    pub fn mark(&mut self, ids: &[u64], read: bool) -> Vec<Change> {
        self.items
            .iter_mut()
            .filter(|i| ids.contains(&i.id) && i.read != read)
            .map(|i| {
                i.read = read;
                Change::Upsert(i.clone())
            })
            .collect()
    }

    /// read：该 pane 全部标已读；unread：该 pane 最新一条标未读。
    pub fn mark_pane(&mut self, pane: &str, read: bool) -> Vec<Change> {
        if read {
            return self
                .items
                .iter_mut()
                .filter(|i| i.pane == pane && !i.read)
                .map(|i| {
                    i.read = true;
                    Change::Upsert(i.clone())
                })
                .collect();
        }
        match self.items.iter_mut().rev().find(|i| i.pane == pane) {
            Some(i) if i.read => {
                i.read = false;
                vec![Change::Upsert(i.clone())]
            }
            _ => Vec::new(),
        }
    }

    pub fn remove_pane(&mut self, pane: &str) -> Vec<Change> {
        self.seen.retain(|(p, _, _)| p != pane);
        self.last_term.remove(pane);
        let mut out = Vec::new();
        self.items.retain(|i| {
            let keep = i.pane != pane;
            if !keep {
                out.push(Change::Remove(i.id));
            }
            keep
        });
        out
    }

    /// 旧到新。
    pub fn items(&self) -> impl Iterator<Item = &AttentionItem> {
        self.items.iter()
    }
    /// 存下来的样子（daemon 正常停下时写进数据目录，下一个 daemon 读回来）。
    pub fn saved(&self) -> Vec<u8> {
        use prost::Message;
        Saved {
            items: self.items.iter().cloned().collect(),
            next_id: self.next_id,
        }
        .encode_to_vec()
    }

    /// 读回存下的收件箱：只留 `keep` 认的 pane 的条目（没有 pane 的 `berth notify` 也留）；
    /// 返回要同步给客户端的变化。读不懂的当作没有。
    pub fn restore(&mut self, bytes: &[u8], keep: impl Fn(&str) -> bool) -> Vec<Change> {
        use prost::Message;
        let Ok(saved) = Saved::decode(bytes) else {
            return Vec::new();
        };
        self.next_id = self.next_id.max(saved.next_id);
        let mut out = Vec::new();
        for it in saved.items {
            if !it.pane.is_empty() && !keep(&it.pane) {
                continue;
            }
            self.next_id = self.next_id.max(it.id + 1);
            // 不记进去重表：新 daemon 里各 pane 的回合号从头数，读回来的不会和新的重复。
            out.push(Change::Upsert(it.clone()));
            self.items.push_back(it);
        }
        out
    }
}

/// 存盘格式。
#[derive(Clone, PartialEq, prost::Message)]
struct Saved {
    #[prost(message, repeated, tag = "1")]
    items: Vec<AttentionItem>,
    #[prost(uint64, tag = "2")]
    next_id: u64,
}

/// 通知规则（规格 5.7）：等待、出错、Feed 通知；一轮完成只在应用不在前台时；普通通知只进收件箱。
pub fn notice_for(item: &AttentionItem) -> Option<NotifyEvent> {
    let background_only = match AttentionKind::try_from(item.kind).ok()? {
        AttentionKind::Blocked | AttentionKind::Error | AttentionKind::FeedRequest => false,
        AttentionKind::TurnDone => true,
        AttentionKind::Notification | AttentionKind::Unspecified => return None,
    };
    let mut title = if item.title.is_empty() {
        "Berth".to_string()
    } else {
        item.title.clone()
    };
    if item.origin == AttentionOrigin::TerminalOutput as i32 {
        title = tr!("终端输出：{title}", title = title);
    }
    Some(NotifyEvent {
        item_id: item.id,
        pane: item.pane.clone(),
        title,
        body: item.body.clone(),
        background_only,
        unix_ms: item.created_unix_ms,
    })
}

/// 状态变化带来的收件箱动作。
#[derive(Debug, Default, PartialEq)]
pub struct StatusEvent {
    pub item: Option<NewItem>,
    /// 回到 working：该 pane 的条目撤掉（标为已读）。
    pub withdraw: bool,
}

fn state_of(s: &PaneStatus) -> AgentState {
    AgentState::try_from(s.state).unwrap_or(AgentState::None)
}

/// 状态文案（与窗口侧栏一致）。
fn state_text(state: AgentState, kind: i32) -> &'static str {
    match (state, AgentBlockedKind::try_from(kind).ok()) {
        (AgentState::Blocked, Some(AgentBlockedKind::Permission)) => tr!("等批准"),
        (AgentState::Blocked, Some(AgentBlockedKind::Question)) => tr!("等回答"),
        (AgentState::Blocked, Some(AgentBlockedKind::Auth)) => tr!("等登录"),
        (AgentState::Blocked, _) => tr!("等待"),
        (AgentState::Done, _) => tr!("完成"),
        (AgentState::Error, _) => tr!("出错"),
        (AgentState::Working, _) => tr!("在跑"),
        (AgentState::None | AgentState::Idle, _) => tr!("空闲"),
    }
}

/// 由一次状态变化得出收件箱动作。`name` 是 `app` 为空时用的名字（命令名）。
pub fn from_status(pane: &str, name: &str, before: &PaneStatus, after: &PaneStatus) -> StatusEvent {
    let (b, a) = (state_of(before), state_of(after));
    let kind = match a {
        AgentState::Blocked if b != AgentState::Blocked || before.kind != after.kind => {
            Some(AttentionKind::Blocked)
        }
        AgentState::Done if after.turn > before.turn => Some(AttentionKind::TurnDone),
        AgentState::Error if b != AgentState::Error => Some(AttentionKind::Error),
        _ => None,
    };
    let who = if after.app.is_empty() {
        name
    } else {
        &after.app
    };
    let origin = if after.source == StatusSource::Hook as i32 {
        AttentionOrigin::Hook
    } else {
        AttentionOrigin::TerminalOutput
    };
    StatusEvent {
        item: kind.map(|kind| NewItem {
            pane: pane.to_string(),
            kind,
            title: tr!("{who}：{v}", who = who, v = state_text(a, after.kind)),
            body: after.msg.clone(),
            origin,
            turn: after.turn,
        }),
        withdraw: a == AgentState::Working && b != AgentState::Working,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use term_proto::msg::{
        AgentBlockedKind, AgentState as S, AttentionKind as K, AttentionOrigin as O, PaneStatus,
        StatusSource,
    };

    /// daemon 停下时存下收件箱，下一个 daemon 读回来：条目、已读、编号都在；已经没了的 pane 的不要。
    #[test]
    fn inbox_survives_a_restart() {
        let mut a = Inbox::default();
        let now = Instant::now();
        a.push(new("p1", K::Notification, O::Cli, 0, "one"), now, 1);
        a.push(new("p2", K::Notification, O::Cli, 0, "two"), now, 2);
        let first = a.items().next().unwrap().id;
        a.mark(&[first], true);
        let bytes = a.saved();
        let mut b = Inbox::default();
        let changes = b.restore(&bytes, |pane| pane == "p1");
        assert_eq!(changes.len(), 1);
        let items: Vec<_> = b.items().collect();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].pane, "p1");
        assert!(items[0].read);
        // 编号接着往后排，不和读回来的撞。
        b.push(new("p1", K::Notification, O::Cli, 0, "three"), now, 3);
        assert!(b.items().last().unwrap().id > first);
        assert!(
            Inbox::default()
                .restore(b"not protobuf \xff", |_| true)
                .is_empty()
        );
        // 重启后回合号从头数：读回来的不拿来去重，新 daemon 的第 1 轮照样进收件箱。
        let mut c = Inbox::default();
        let mut d = Inbox::default();
        d.push(new("p1", K::TurnDone, O::Hook, 1, "old"), now, 1);
        c.restore(&d.saved(), |_| true);
        let added = c.push(new("p1", K::TurnDone, O::Hook, 1, "new"), now, 2);
        assert!(
            !added.is_empty(),
            "turn 1 after a restart is not a duplicate"
        );
    }

    fn new(pane: &str, kind: K, origin: O, turn: u64, body: &str) -> NewItem {
        NewItem {
            pane: pane.into(),
            kind,
            title: "t".into(),
            body: body.into(),
            origin,
            turn,
        }
    }

    fn upserts(c: &[Change]) -> usize {
        c.iter().filter(|c| matches!(c, Change::Upsert(_))).count()
    }

    #[test]
    fn ring_keeps_500_newest() {
        let mut ib = Inbox::default();
        let now = Instant::now();
        let mut last = Vec::new();
        for i in 0..=CAP {
            last = ib.push(
                new("p1", K::Notification, O::Cli, 0, &i.to_string()),
                now,
                0,
            );
        }
        assert_eq!(ib.items().count(), CAP);
        assert!(
            last.iter().any(|c| matches!(c, Change::Remove(1))),
            "{last:?}"
        );
        assert_eq!(ib.items().next().unwrap().id, 2);
    }

    #[test]
    fn status_items_dedupe_per_turn() {
        let mut ib = Inbox::default();
        let now = Instant::now();
        assert_eq!(
            upserts(&ib.push(new("p1", K::Blocked, O::Hook, 3, ""), now, 0)),
            1
        );
        assert!(
            ib.push(new("p1", K::Blocked, O::Hook, 3, ""), now, 0)
                .is_empty()
        );
        assert_eq!(
            upserts(&ib.push(new("p1", K::Blocked, O::Hook, 4, ""), now, 0)),
            1
        );
        assert_eq!(
            upserts(&ib.push(new("p2", K::Blocked, O::Hook, 3, ""), now, 0)),
            1
        );
        assert_eq!(ib.items().count(), 3);
    }

    #[test]
    fn terminal_notifications_are_rate_limited() {
        let mut ib = Inbox::default();
        let t0 = Instant::now();
        let n = |p: &str| new(p, K::Notification, O::TerminalOutput, 0, "x");
        assert_eq!(upserts(&ib.push(n("p1"), t0, 0)), 1);
        assert!(ib.push(n("p1"), t0 + Duration::from_secs(5), 0).is_empty());
        assert_eq!(
            upserts(&ib.push(n("p2"), t0 + Duration::from_secs(5), 0)),
            1
        );
        assert_eq!(
            upserts(&ib.push(n("p1"), t0 + Duration::from_secs(11), 0)),
            1
        );
        assert_eq!(ib.items().count(), 3);
    }

    #[test]
    fn terminal_status_items_are_rate_limited_too() {
        // OSC 7501 循环 working/done：每轮 turn 都加一，按 turn 去重挡不住（审查 I1）。
        let mut ib = Inbox::default();
        let t0 = Instant::now();
        for (i, turn) in (1..=20).enumerate() {
            let at = t0 + Duration::from_millis(100 * i as u64);
            ib.push(new("p1", K::TurnDone, O::TerminalOutput, turn, ""), at, 0);
        }
        assert_eq!(ib.items().count(), 1);
        // hook 来源的不受限
        for turn in 1..=3 {
            ib.push(new("p1", K::TurnDone, O::Hook, 100 + turn, ""), t0, 0);
        }
        assert_eq!(ib.items().count(), 4);
    }

    #[test]
    fn terminal_text_is_sanitized() {
        let mut ib = Inbox::default();
        let body = format!("a\x1b[31mb\nc\u{9b}{}", "x".repeat(300));
        for origin in [O::TerminalOutput, O::Cli] {
            ib.push(
                new(&format!("{origin:?}"), K::Notification, origin, 0, &body),
                Instant::now(),
                0,
            );
        }
        for it in ib.items() {
            assert!(!it.body.chars().any(|c| c.is_control()), "{:?}", it.body);
            assert!(it.body.starts_with("a[31mb c"), "{:?}", it.body);
            assert_eq!(it.body.chars().count(), TEXT_MAX);
        }
    }

    #[test]
    fn sanitize_drops_bidi_and_zero_width() {
        // RLO 之类能把命令显示成另一个样子（审查 I2）。
        let s = sanitize("rm\u{202e}fr-\u{200b} x\u{2066}y\u{2069}\u{feff}", 100);
        assert_eq!(s, "rmfr- xy");
    }

    #[test]
    fn notice_rules() {
        use term_proto::msg::AttentionItem;
        let it = |kind: K, origin: O| AttentionItem {
            id: 3,
            pane: "p1".into(),
            kind: kind as i32,
            title: "claude-code：等批准".into(),
            body: "b".into(),
            origin: origin as i32,
            ..Default::default()
        };
        let n = notice_for(&it(K::Blocked, O::Hook)).unwrap();
        assert_eq!(
            (n.item_id, n.pane.as_str(), n.background_only),
            (3, "p1", false)
        );
        assert_eq!(
            (n.title.as_str(), n.body.as_str()),
            ("claude-code：等批准", "b")
        );
        assert!(!notice_for(&it(K::Error, O::Hook)).unwrap().background_only);
        assert!(
            !notice_for(&it(K::FeedRequest, O::Hook))
                .unwrap()
                .background_only
        );
        assert!(
            notice_for(&it(K::TurnDone, O::Hook))
                .unwrap()
                .background_only
        );
        assert!(notice_for(&it(K::Notification, O::Cli)).is_none());
        let t = notice_for(&it(K::Blocked, O::TerminalOutput)).unwrap();
        assert!(t.title.starts_with("终端输出："), "{}", t.title);
        let mut empty = it(K::Error, O::Hook);
        empty.title = String::new();
        assert_eq!(notice_for(&empty).unwrap().title, "Berth");
    }

    #[test]
    fn mark_pane_read_and_unread() {
        let mut ib = Inbox::default();
        let now = Instant::now();
        ib.push(new("p1", K::Notification, O::Cli, 0, "a"), now, 0);
        ib.push(new("p1", K::Notification, O::Cli, 0, "b"), now, 0);
        ib.push(new("p2", K::Notification, O::Cli, 0, "c"), now, 0);
        assert_eq!(upserts(&ib.mark_pane("p1", true)), 2);
        assert!(ib.mark_pane("p1", true).is_empty());
        let c = ib.mark_pane("p1", false);
        assert_eq!(upserts(&c), 1);
        let unread: Vec<_> = ib
            .items()
            .filter(|i| !i.read)
            .map(|i| i.body.clone())
            .collect();
        assert_eq!(unread, ["b", "c"]);
        assert_eq!(upserts(&ib.mark(&[3], true)), 1);
        assert!(ib.mark(&[3, 99], true).is_empty());
    }

    #[test]
    fn removing_a_pane_drops_its_items() {
        let mut ib = Inbox::default();
        let now = Instant::now();
        ib.push(new("p1", K::Notification, O::Cli, 0, "a"), now, 0);
        ib.push(new("p2", K::Notification, O::Cli, 0, "b"), now, 0);
        let c = ib.remove_pane("p1");
        assert!(matches!(c.as_slice(), [Change::Remove(1)]), "{c:?}");
        assert_eq!(
            ib.items().map(|i| i.pane.as_str()).collect::<Vec<_>>(),
            ["p2"]
        );
    }

    fn st(state: S, kind: AgentBlockedKind, turn: u64, source: StatusSource) -> PaneStatus {
        PaneStatus {
            state: state as i32,
            kind: kind as i32,
            turn,
            source: source as i32,
            msg: "Bash: ls".into(),
            app: "claude-code".into(),
            ..Default::default()
        }
    }

    #[test]
    fn from_status_maps_transitions() {
        use AgentBlockedKind::{Permission, Unspecified as U};
        use StatusSource::{Hook, Osc7501};
        let ev = from_status(
            "p1",
            "zsh",
            &st(S::Working, U, 1, Hook),
            &st(S::Blocked, Permission, 1, Hook),
        );
        let it = ev.item.unwrap();
        assert_eq!((it.kind, it.origin, it.turn), (K::Blocked, O::Hook, 1));
        assert_eq!(
            (it.title.as_str(), it.body.as_str()),
            ("claude-code：等批准", "Bash: ls")
        );
        let ev = from_status(
            "p1",
            "zsh",
            &st(S::Working, U, 1, Hook),
            &st(S::Done, U, 2, Hook),
        );
        assert_eq!(ev.item.unwrap().kind, K::TurnDone);
        let ev = from_status(
            "p1",
            "zsh",
            &st(S::Done, U, 2, Hook),
            &st(S::Done, U, 2, Hook),
        );
        assert!(ev.item.is_none() && !ev.withdraw);
        let ev = from_status(
            "p1",
            "zsh",
            &st(S::Idle, U, 2, Hook),
            &st(S::Error, U, 2, Hook),
        );
        assert_eq!(ev.item.unwrap().kind, K::Error);
        let ev = from_status(
            "p1",
            "zsh",
            &st(S::Done, U, 2, Hook),
            &st(S::Working, U, 2, Hook),
        );
        assert!(ev.item.is_none() && ev.withdraw);
        let mut nameless = st(S::Done, U, 3, Osc7501);
        nameless.app = String::new();
        let it = from_status("p1", "zsh", &st(S::Working, U, 2, Osc7501), &nameless)
            .item
            .unwrap();
        assert_eq!(
            (it.origin, it.title.as_str()),
            (O::TerminalOutput, "zsh：完成")
        );
    }
}
