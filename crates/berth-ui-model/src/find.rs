//! 一个窗口里的查找（S5c 计划 3）。daemon 从下往上一批一批给出命中的位置；这里记着它们、数第几处、往前往后走。
//!
//! 已经进了历史的行不会变，那里的命中留着；屏幕上的每来一帧就重找。

use std::collections::BTreeSet;

use term_core::find::{Hit, MAX_NEEDLE};
use term_proto::msg::{FindFetch, FindHits, HistoryRange};

/// 最多记多少处。
const MAX_HITS: usize = 10_000;

type Point = (u64, u16);

#[derive(Debug)]
struct Asked {
    id: u64,
    first: u64,
    end: u64,
    /// 找的是底下新的那一段。
    tail: bool,
}

#[derive(Debug)]
pub(crate) struct Find {
    pane: String,
    text: String,
    range: HistoryRange,
    hits: BTreeSet<Hit>,
    /// 现在在哪一处（那一处可能已经被新的屏幕内容盖掉了：接着从那里往前后走）。
    at: Hit,
    /// 还没走到第一处：等着往上（true）、往下找到一处。
    want: Option<bool>,
    /// 底下要重找的：`[first, end)`。
    tail: Option<(u64, u64)>,
    /// 上面这一行之前的还没找。
    older: Option<u64>,
    asked: Option<Asked>,
    /// 上一个请求找的是底下那一段：两头都有活时轮着来，一直有新输出也不耽误往上找。
    was_tail: bool,
    /// 从头找以来，底下那一段找完过一次。
    searched: bool,
    /// 行号对不上了：等下一帧带来新的范围再问，不然问一次错一次。
    stalled: bool,
}

impl Find {
    /// `from`：从哪里往上找第一处。
    pub fn new(pane: &str, text: &str, range: HistoryRange, from: Point) -> Find {
        let mut f = Find {
            pane: pane.to_string(),
            text: String::new(),
            range,
            hits: BTreeSet::new(),
            at: (from, from),
            want: None,
            tail: None,
            older: None,
            asked: None,
            was_tail: false,
            searched: false,
            stalled: false,
        };
        f.set_text(text);
        f
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// 换了要找的：从现在这一处（含）重新往上找。
    pub fn set_text(&mut self, text: &str) {
        self.text = text.to_string();
        // 同一处多打了一个字，还算这一处。
        self.at.1 = self.at.0;
        self.restart();
        // 只有换了要找的才走过去：历史变了重找时，画面留在原处。
        self.want = self.searchable().then_some(true);
    }

    fn searchable(&self) -> bool {
        (1..=MAX_NEEDLE).contains(&self.text.len())
    }

    fn restart(&mut self) {
        self.hits.clear();
        self.asked = None;
        (self.was_tail, self.searched, self.stalled) = (false, false, false);
        let on = self.searchable();
        self.tail = on.then_some((self.range.end, u64::MAX));
        self.older = on.then_some(self.range.end);
    }

    /// 来了一帧：屏幕上的、和刚滚走的重找。
    pub fn on_frame(&mut self, range: HistoryRange) {
        let old = std::mem::replace(&mut self.range, range);
        self.stalled = false;
        // 行号作废了；从备用屏回来，历史又看得见了。
        if range.epoch != old.epoch || range.first < old.first {
            return self.restart();
        }
        if range.first > old.first {
            self.hits = self.hits.split_off(&((range.first, 0), (0, 0)));
        }
        if self.searchable() {
            let first = self.tail.map_or(old.end, |t| t.0.min(old.end));
            self.tail = Some((first, u64::MAX));
        }
    }

    /// 下一个要发的请求。一次只有一个在路上。
    pub fn next_fetch(&mut self, id: u64) -> Option<FindFetch> {
        if self.asked.is_some() || self.stalled {
            return None;
        }
        self.older = self.older.filter(|end| *end > self.range.first);
        let (first, end, tail) = match (self.tail, self.older) {
            (Some((first, end)), older) if older.is_none() || !self.was_tail => {
                self.tail = None;
                (first, end, true)
            }
            (_, Some(end)) => (self.range.first, end, false),
            _ => return None,
        };
        self.was_tail = tail;
        self.asked = Some(Asked {
            id,
            first,
            end,
            tail,
        });
        Some(FindFetch {
            pane: self.pane.clone(),
            id,
            epoch: self.range.epoch,
            text: self.text.clone(),
            // 输入里有大写字母才区分大小写。
            match_case: self.text.chars().any(char::is_uppercase),
            first,
            end,
        })
    }

    /// 收下一批。返回 false：不是给这一次查找的。
    pub fn on_hits(&mut self, h: &FindHits) -> bool {
        let Some(asked) = self.asked.take_if(|a| a.id == h.id) else {
            return false;
        };
        // 行号对不上：新的范围随下一帧来，到时从头找。
        if h.epoch != self.range.epoch {
            self.stalled = true;
            return true;
        }
        self.hits
            .retain(|hit| hit.0.0 < h.from || hit.0.0 >= asked.end);
        let col = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        self.hits.extend(
            h.hits
                .iter()
                .map(|r| ((r.start_row, col(r.start_col)), (r.end_row, col(r.end_col)))),
        );
        let left = (h.from > asked.first).then_some(h.from);
        if asked.tail {
            if let Some(end) = left {
                // 路上又来了一帧的话，那一帧要重找的更大。
                self.tail = Some(
                    self.tail
                        .map_or((asked.first, end), |t| (t.0.min(asked.first), t.1.max(end))),
                );
            } else {
                self.searched = true;
            }
            // 折行的往上多找了几行：上面的从那里接着找。
            self.older = self.older.map(|o| o.min(h.from));
        } else {
            self.older = left;
        }
        if self.hits.len() >= MAX_HITS {
            self.older = None;
        }
        true
    }

    /// 历史找完了（屏幕上的一直在重找，不算）。
    fn done(&self) -> bool {
        self.searched && self.older.is_none() && self.asked.as_ref().is_none_or(|a| a.tail)
    }

    /// 往上（更旧）或往下走一处。
    pub fn step(&mut self, up: bool) {
        if self.want.is_none() && self.searchable() {
            self.want = Some(up);
        }
    }

    /// 等着的那一步走得成就走。返回走到的那一处。
    pub fn advance(&mut self) -> Option<Hit> {
        let up = self.want?;
        // 刚打开、刚换了要找的：`at` 是一个点，正好在那里开始的也算。
        let fresh = self.at.0 == self.at.1;
        let next = match up {
            true if fresh => self
                .hits
                .range(..=(self.at.0, (u64::MAX, u16::MAX)))
                .next_back(),
            true => self.hits.range(..self.at).next_back(),
            false => self
                .hits
                .range((
                    std::ops::Bound::Excluded(self.at),
                    std::ops::Bound::Unbounded,
                ))
                .next(),
        };
        // 这一头没有了：全找完了才从另一头绕回来。
        let next = match next {
            Some(hit) => Some(*hit),
            None if !self.done() => return None,
            None if up => self.hits.last().copied(),
            None => self.hits.first().copied(),
        };
        // 一处也没有：不等了，免得以后冒出来一处时画面忽然跳走。
        self.want = None;
        self.at = next?;
        next
    }

    /// 现在这一处（还在的话）。
    pub fn current(&self) -> Option<Hit> {
        self.hits.get(&self.at).copied()
    }

    /// 起点在这些行里、或者折到这些行里的各处。
    pub fn within(&self, rows: std::ops::Range<u64>) -> impl Iterator<Item = &Hit> {
        // 一处可以折很多行，但不会比它的文字还多。
        let before = self.text.len() as u64;
        self.hits
            .range(((rows.start.saturating_sub(before), 0), (0, 0))..((rows.end, 0), (0, 0)))
            .filter(move |h| h.1.0 >= rows.start)
    }

    pub fn status(&self) -> String {
        if self.text.is_empty() {
            return String::new();
        }
        if !self.searchable() {
            return "要找的文字太长".into();
        }
        let n = self.hits.len();
        let more = if n >= MAX_HITS {
            "以上"
        } else if !self.done() {
            "，还在找"
        } else {
            ""
        };
        match self.current() {
            _ if n == 0 && more.is_empty() => "没有找到".into(),
            _ if n == 0 => "正在找".into(),
            // 从最新的数起：往上找着的时候编号不变。
            Some(hit) => {
                let nth = self.hits.range(hit..).count();
                format!("第 {nth} 处，共 {n} 处{more}")
            }
            None => format!("共 {n} 处{more}"),
        }
    }
}
